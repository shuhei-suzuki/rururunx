// Test fixture only. Workspace and Accessibility notifications observe the
// interval independently of JXA. This process sends no Apple Events.
import AppKit
import ApplicationServices
import Foundation

func reply(_ value: [String: Any]) {
    guard let bytes = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]),
          let line = String(data: bytes, encoding: .utf8) else { exit(2) }
    print(line)
    fflush(stdout)
}

// The neutral window never becomes key or main, and clicking it does not
// activate this process. The harness still treats this process being
// frontmost as unobservable, since its own focus is not watched.
final class InertPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

struct Close {
    let mark: String
    let responsive: Bool
    let changed: Bool
}

final class Observer {
    let identifier = "com.mitchellh.ghostty"
    var watches: [pid_t: AXObserver] = [:]
    var active = false
    // The applications watched when the interval opened, with the focus
    // state each one reported then.
    var interval: Set<pid_t> = []
    var baseline: [pid_t: [CFTypeRef?]] = [:]
    var lost = false
    var launches = 0
    var activations = 0
    var focusEvents = 0
    // Every notification delivered to this process, inside an interval or
    // not. The collection window after the close mark watches this count.
    var deliveries = 0
    var unobservable = false
    var tokens: [NSObjectProtocol] = []
    let app = NSApplication.shared
    let fixture: NSPanel

    init() {
        app.setActivationPolicy(.accessory)
        fixture = InertPanel(
            contentRect: NSRect(x: 40, y: 40, width: 160, height: 90),
            styleMask: [.titled, .nonactivatingPanel], backing: .buffered, defer: false
        )
        fixture.title = "RRX observation fixture"
        fixture.isReleasedWhenClosed = false
        fixture.orderFrontRegardless()
        let center = NSWorkspace.shared.notificationCenter
        tokens.append(center.addObserver(forName: NSWorkspace.didLaunchApplicationNotification,
                                         object: nil, queue: .main) { [weak self] note in
            guard let self, let launched = note.userInfo?[NSWorkspace.applicationUserInfoKey]
                as? NSRunningApplication else { return }
            self.deliveries += 1
            if self.active { self.launches += 1 }
            if launched.bundleIdentifier == self.identifier && self.active {
                self.watch(launched.processIdentifier)
            }
        })
        tokens.append(center.addObserver(forName: NSWorkspace.didActivateApplicationNotification,
                                         object: nil, queue: .main) { [weak self] _ in
            guard let self else { return }
            self.deliveries += 1
            if self.active { self.activations += 1 }
        })
        tokens.append(center.addObserver(forName: NSWorkspace.didTerminateApplicationNotification,
                                         object: nil, queue: .main) { [weak self] note in
            guard let self, let terminated = note.userInfo?[NSWorkspace.applicationUserInfoKey]
                as? NSRunningApplication else { return }
            self.deliveries += 1
            if self.active && terminated.bundleIdentifier == self.identifier {
                self.unobservable = true
            }
            self.removeWatch(terminated.processIdentifier)
        })
    }

    // Every focus notification counts, so a change that reverts before the
    // call ends is still seen. Any watch that fails makes the case unobservable.
    @discardableResult
    func watch(_ pid: pid_t) -> Bool {
        if watches[pid] != nil { return true }
        var value: AXObserver?
        let callback: AXObserverCallback = { _, _, _, context in
            guard let context else { return }
            let observer = Unmanaged<Observer>.fromOpaque(context).takeUnretainedValue()
            observer.deliveries += 1
            if observer.active { observer.focusEvents += 1 }
        }
        guard AXObserverCreate(pid, callback, &value) == .success,
              let observer = value else {
            unobservable = true
            return false
        }
        let application = AXUIElementCreateApplication(pid)
        let context = Unmanaged.passUnretained(self).toOpaque()
        for notification in [kAXFocusedWindowChangedNotification, kAXMainWindowChangedNotification,
                             kAXFocusedUIElementChangedNotification] {
            if AXObserverAddNotification(observer, application, notification as CFString, context) != .success {
                unobservable = true
                return false
            }
        }
        watches[pid] = observer
        CFRunLoopAddSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .commonModes)
        return true
    }

    // A watch of the open interval that goes away (its application quit, or
    // anything else removed it) leaves the rest of the interval unobserved.
    func removeWatch(_ pid: pid_t) {
        if let observer = watches.removeValue(forKey: pid) {
            if active && interval.contains(pid) { lost = true }
            CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .commonModes)
        }
    }

    // A synchronous Accessibility round trip to the application. It answers
    // on its main thread, after the events it handled before this request,
    // so a reply both proves the channel is live and serves as the close
    // mark for that application. Any failure other than "no value" is nil.
    func focusState(_ pid: pid_t) -> [CFTypeRef?]? {
        let element = AXUIElementCreateApplication(pid)
        AXUIElementSetMessagingTimeout(element, 1.0)
        var state: [CFTypeRef?] = []
        for attribute in [kAXFocusedWindowAttribute, kAXMainWindowAttribute,
                          kAXFocusedUIElementAttribute] {
            var value: CFTypeRef?
            let error = AXUIElementCopyAttributeValue(element, attribute as CFString, &value)
            guard error == .success || error == .noValue else { return nil }
            state.append(error == .success ? value : nil)
        }
        return state
    }

    func same(_ left: [CFTypeRef?], _ right: [CFTypeRef?]) -> Bool {
        left.count == right.count && zip(left, right).allSatisfy { pair in
            switch pair {
            case (nil, nil): return true
            case let (first?, second?): return CFEqual(first, second)
            default: return false
            }
        }
    }

    func window(_ pid: pid_t) -> Int? {
        if pid == 0 { return fixture.windowNumber > 0 ? fixture.windowNumber : nil }
        guard let rows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID)
                    as? [[String: Any]] else { return nil }
        return rows.first {
            ($0[kCGWindowOwnerPID as String] as? Int32) == pid
                && ($0[kCGWindowLayer as String] as? Int) == 0
        }?[kCGWindowNumber as String] as? Int
    }

    // A collection window only: each step yields the main queue, so queued
    // workspace notifications and Accessibility run-loop sources are handled
    // between steps, and the window ends after five quiet steps or 2 s.
    // macOS does not order notifications against replies, so a notification
    // can still arrive later. The counts are evidence that something moved;
    // their absence proves nothing, and the harness never passes a negative
    // case on them alone.
    func settle(_ close: Close, deadline: DispatchTime, quiet: Int, seen: Int) {
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(20)) {
            let quiet = self.deliveries == seen ? quiet + 1 : 0
            if quiet >= 5 || DispatchTime.now() >= deadline {
                self.finish(close)
            } else {
                self.settle(close, deadline: deadline, quiet: quiet, seen: self.deliveries)
            }
        }
    }

    // The reply always echoes the mark. `intact` is false when a watch of
    // the interval went away or a watch could not be added during it.
    func finish(_ close: Close) {
        let frontmost = NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0
        let intact = !lost && !unobservable && interval.allSatisfy { watches[$0] != nil }
        active = false
        reply(["mark": close.mark, "launches": launches, "activations": activations,
               "focus": focusEvents, "state_changed": close.changed, "intact": intact,
               "responsive": close.responsive, "frontmost": Int(frontmost)])
    }

    func handle(_ line: String) {
        let args = line.split(separator: " ")
        switch args.first {
        case "begin":
            active = false
            Array(watches.keys).forEach(removeWatch)
            unobservable = !AXIsProcessTrusted()
            lost = false
            launches = 0
            activations = 0
            focusEvents = 0
            // The caller names every Ghostty generation it found through
            // libproc, so one missing from the workspace list is still watched.
            var required: [pid_t] = []
            for arg in args.dropFirst() {
                guard let pid = Int32(arg), pid > 0 else { exit(2) }
                required.append(pid)
            }
            required += NSRunningApplication.runningApplications(withBundleIdentifier: identifier)
                .map { $0.processIdentifier }
            // A focus change inside the frontmost application that reverts
            // before the call ends raises no activation, so watch it as well.
            // This process's own focus is not watched, so it being frontmost
            // makes the case unobservable.
            let own = ProcessInfo.processInfo.processIdentifier
            let frontmost = NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0
            if frontmost > 0 && frontmost != own {
                required.append(frontmost)
            } else {
                unobservable = true
            }
            let missing = required.filter { !watch($0) }
            interval = Set(watches.keys)
            baseline = [:]
            var unread: [pid_t] = []
            for pid in interval {
                if let state = focusState(pid) {
                    baseline[pid] = state
                } else {
                    unobservable = true
                    unread.append(pid)
                }
            }
            active = true
            // Diagnostic fields name why a begin was not ready; they carry
            // process IDs and a trust flag only, never screen content.
            reply(["ready": !unobservable && missing.isEmpty,
                   "watched": watches.keys.map { Int($0) }.sorted(),
                   "frontmost": Int(frontmost),
                   "trusted": AXIsProcessTrusted(),
                   "missing": missing.map { Int($0) }.sorted(),
                   "unread": unread.map { Int($0) }.sorted()])
        case "end":
            // The harness sends the close mark after the script child has
            // exited. Every watched application must answer a round trip and
            // report its focus state; a state that differs from the opening
            // one counts even if its notification never arrived.
            guard args.count == 2, !args[1].isEmpty, args[1].allSatisfy({ $0.isHexDigit }) else {
                exit(2)
            }
            var responsive = true
            var changed = false
            for pid in interval {
                guard watches[pid] != nil, let before = baseline[pid],
                      let after = focusState(pid) else {
                    responsive = false
                    continue
                }
                if !same(before, after) { changed = true }
            }
            settle(Close(mark: String(args[1]), responsive: responsive, changed: changed),
                   deadline: .now() + .seconds(2), quiet: 0, seen: deliveries)
        case "state":
            guard args.count == 2, let pid = Int32(args[1]), let win = window(pid) else {
                reply(["available": false])
                return
            }
            reply(["available": true, "window": win,
                   "frontmost": NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0])
        default:
            exit(2)
        }
    }
}

let observer = Observer()
// When untrusted, ask macOS to show its Accessibility prompt, which also
// adds the responsible app (the terminal) to the Accessibility list.
let trustPrompt = [kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String: true] as CFDictionary
reply(["started": true, "trusted": AXIsProcessTrustedWithOptions(trustPrompt)])
DispatchQueue.global().async {
    while let line = readLine() {
        DispatchQueue.main.async { observer.handle(line) }
    }
    DispatchQueue.main.async { exit(0) }
}
NSApplication.shared.run()
