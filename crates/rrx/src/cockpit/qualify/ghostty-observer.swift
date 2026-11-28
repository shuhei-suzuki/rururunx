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

final class Observer {
    let identifier = "com.mitchellh.ghostty"
    var watches: [pid_t: AXObserver] = [:]
    var active = false
    var launches = 0
    var activations = 0
    var focusEvents = 0
    var unobservable = false
    var tokens: [NSObjectProtocol] = []
    let app = NSApplication.shared
    let fixture: NSWindow

    init() {
        app.setActivationPolicy(.accessory)
        fixture = NSWindow(
            contentRect: NSRect(x: 40, y: 40, width: 160, height: 90),
            styleMask: [.titled], backing: .buffered, defer: false
        )
        fixture.title = "RRX observation fixture"
        fixture.isReleasedWhenClosed = false
        fixture.orderFrontRegardless()
        let center = NSWorkspace.shared.notificationCenter
        tokens.append(center.addObserver(forName: NSWorkspace.didLaunchApplicationNotification,
                                         object: nil, queue: .main) { [weak self] note in
            guard let self, let launched = note.userInfo?[NSWorkspace.applicationUserInfoKey]
                as? NSRunningApplication else { return }
            if self.active { self.launches += 1 }
            if launched.bundleIdentifier == self.identifier && self.active {
                self.watch(launched.processIdentifier)
            }
        })
        tokens.append(center.addObserver(forName: NSWorkspace.didActivateApplicationNotification,
                                         object: nil, queue: .main) { [weak self] _ in
            guard let self, self.active else { return }
            self.activations += 1
        })
        tokens.append(center.addObserver(forName: NSWorkspace.didTerminateApplicationNotification,
                                         object: nil, queue: .main) { [weak self] note in
            guard let self, let terminated = note.userInfo?[NSWorkspace.applicationUserInfoKey]
                as? NSRunningApplication else { return }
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

    func removeWatch(_ pid: pid_t) {
        if let observer = watches.removeValue(forKey: pid) {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), AXObserverGetRunLoopSource(observer), .commonModes)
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

    func handle(_ line: String) {
        let args = line.split(separator: " ")
        switch args.first {
        case "begin":
            Array(watches.keys).forEach(removeWatch)
            unobservable = !AXIsProcessTrusted()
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
            let own = ProcessInfo.processInfo.processIdentifier
            let frontmost = NSWorkspace.shared.frontmostApplication?.processIdentifier ?? 0
            if frontmost > 0 && frontmost != own {
                required.append(frontmost)
            }
            let missing = required.filter { !watch($0) }
            active = true
            reply(["ready": !unobservable && missing.isEmpty,
                   "watched": watches.keys.map { Int($0) }.sorted(),
                   "frontmost": Int(frontmost)])
        case "end":
            // Drain notifications already queued by the observed call.
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(150)) {
                self.active = false
                reply(["launches": self.launches, "activations": self.activations,
                       "focus": self.focusEvents, "complete": !self.unobservable])
            }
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
reply(["started": true])
DispatchQueue.global().async {
    while let line = readLine() {
        DispatchQueue.main.async { observer.handle(line) }
    }
    DispatchQueue.main.async { exit(0) }
}
NSApplication.shared.run()
