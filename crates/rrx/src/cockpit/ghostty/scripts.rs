use std::{
    ffi::OsString,
    io::{self, Write},
    process::{Command, Stdio},
};

use super::process::Generation;

pub(crate) const OSASCRIPT: &str = "/usr/bin/osascript";
const LIST: &str = include_str!("list.js");
const FOCUS: &str = include_str!("focus.js");

pub(super) fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[derive(Clone, Copy)]
pub(crate) enum Script<'a> {
    List,
    Focus(&'a str),
}

impl Script<'_> {
    fn source(self) -> &'static str {
        match self {
            Self::List => LIST,
            Self::Focus(_) => FOCUS,
        }
    }

    pub(crate) fn invocation(self, pid: u32) -> Option<Invocation> {
        if pid == 0 || i32::try_from(pid).is_err() {
            return None;
        }
        let mut argv = vec![
            "-l".into(),
            "JavaScript".into(),
            "-".into(),
            pid.to_string().into(),
        ];
        if let Self::Focus(id) = self {
            if !valid_id(id) {
                return None;
            }
            argv.push(id.into());
        }
        Some(Invocation {
            argv,
            source: self.source(),
        })
    }
}

/// The only way to build an invocation is to select one of the embedded scripts.
pub(crate) struct Invocation {
    argv: Vec<OsString>,
    source: &'static str,
}

impl Invocation {
    pub(crate) fn command(&self) -> io::Result<Command> {
        self.confined(OSASCRIPT, &self.argv)
    }

    /// `program` with `args` and the confinement of every invocation: the
    /// root directory, two variables, the embedded script on stdin and no
    /// stderr. Tests run a harmless program here to observe the stdin.
    fn confined(&self, program: &str, args: &[OsString]) -> io::Result<Command> {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir("/")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "en_US.UTF-8")
            .stdin(self.stdin()?)
            .stderr(Stdio::null());
        Ok(command)
    }

    pub(super) fn stdin(&self) -> io::Result<io::PipeReader> {
        let (reader, mut writer) = io::pipe()?;
        // Feed the small embedded script and close the write end before
        // spawning. A script too large for the pipe fails before dispatch.
        let flags = rustix::fs::fcntl_getfl(&writer)?;
        rustix::fs::fcntl_setfl(&writer, flags | rustix::fs::OFlags::NONBLOCK)?;
        writer.write_all(self.source.as_bytes())?;
        drop(writer);
        Ok(reader)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Stale;

/// The runner owns the closed invocation and its result. A changed generation
/// invalidates that result even if the script returned success.
pub(crate) fn checked_call<T>(
    expected: &Generation,
    mut read_generation: impl FnMut() -> Option<Generation>,
    run: impl FnOnce() -> T,
) -> Result<T, Stale> {
    if read_generation().as_ref() != Some(expected) {
        return Err(Stale);
    }
    let result = run();
    if read_generation().as_ref() != Some(expected) {
        return Err(Stale);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cockpit::ghostty::process::{DiscoveryError, select};

    enum Step {
        Next,
        Return(&'static str),
    }

    const MATCHES: &str =
        "const matches = app.terminals().filter(terminal => terminal.id() === argv[1]);";

    /// One simple statement of the `focus.js` try block. Any statement
    /// outside this closed set fails the test.
    fn step(line: &str, defined: &mut bool, calls: &mut usize) -> Step {
        match line {
            // The application is addressed by pid only (§12).
            "const app = Application(pid);" | "addressed = true;" => Step::Next,
            MATCHES => {
                assert!(!*defined, "matches defined twice");
                *defined = true;
                Step::Next
            }
            "matches[0].focus();" => {
                assert!(*defined, "focus before matches");
                // With no match this would throw; it still counts as a call.
                *calls += 1;
                Step::Next
            }
            "return JSON.stringify({status: \"stale\"});" => Step::Return("stale"),
            "return JSON.stringify({status: \"ambiguous\"});" => Step::Return("ambiguous"),
            "return JSON.stringify({status: \"ok\"});" => Step::Return("ok"),
            other => panic!("unexpected statement in focus.js: {other}"),
        }
    }

    const INVALID: &str = "return JSON.stringify({status: \"invalid\"});";

    /// The index of the first statement of the `try` block that `run`
    /// reaches with valid arguments. Before it, `run` may only bind `pid`
    /// and hold argument guards whose whole body returns `invalid` (their
    /// conditions are not evaluated). After the block, only its `catch`
    /// follows, with no `ok` status and no focus call, and then the end of
    /// `run`. Any other statement or nesting fails the test.
    fn try_entry(lines: &[&str]) -> usize {
        assert_eq!(lines.first(), Some(&"function run(argv) {"), "entry");
        assert_eq!(lines.last(), Some(&"}"), "end of run");
        let mut index = 1;
        loop {
            let line = lines[index];
            index += 1;
            match line {
                "try {" => break,
                "const pid = Number(argv[0]);" | "let addressed = false;" => {}
                _ if line.starts_with("if (") => {
                    let mut head = line;
                    while !head.ends_with(") {") {
                        assert!(!head.contains(';'), "guard condition: {head}");
                        head = lines[index];
                        index += 1;
                    }
                    assert_eq!(lines[index], INVALID, "guard body after {line}");
                    assert_eq!(lines[index + 1], "}", "guard end after {line}");
                    index += 2;
                }
                other => panic!("unexpected statement in run before try: {other}"),
            }
        }
        let catch = index
            + lines[index..]
                .iter()
                .position(|line| *line == "} catch (error) {")
                .expect("catch block");
        let mut depth = 1usize;
        for (offset, line) in lines[catch + 1..].iter().enumerate() {
            assert!(
                !line.contains("status: \"ok\"") && !line.contains(".focus("),
                "catch: {line}"
            );
            depth += line.matches('{').count();
            depth = depth
                .checked_sub(line.matches('}').count())
                .expect("catch braces");
            if depth == 0 {
                assert_eq!(catch + 1 + offset, lines.len() - 2, "statement after catch");
                return index;
            }
        }
        panic!("unterminated catch block in focus.js");
    }

    /// Run `focus.js` from its `run` entry with valid arguments, for a
    /// terminal list holding `matches` terminals with the requested id, and
    /// return the number of focus calls and the returned status. No
    /// JavaScript engine is available to the tests, so this interprets a
    /// closed grammar (see `try_entry`, then one statement per line and two
    /// known count branches in the try block); any other statement, branch
    /// condition or nesting fails the test.
    fn focus_calls(source: &str, matches: usize) -> (usize, &'static str) {
        let lines: Vec<&str> = source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let start = try_entry(&lines);
        let end = start
            + lines[start..]
                .iter()
                .position(|line| *line == "} catch (error) {")
                .expect("catch block");
        let mut defined = false;
        let mut calls = 0;
        let mut index = start;
        while index < end {
            let line = lines[index];
            index += 1;
            let taken = match line {
                "if (matches.length === 0) {" => matches == 0,
                "if (matches.length !== 1) {" => matches != 1,
                _ => {
                    assert!(
                        !line.ends_with('{') && line != "}",
                        "unexpected block in focus.js: {line}"
                    );
                    if let Step::Return(status) = step(line, &mut defined, &mut calls) {
                        return (calls, status);
                    }
                    continue;
                }
            };
            assert!(defined, "branch before matches");
            while lines[index] != "}" {
                assert!(index < end, "unterminated branch in focus.js");
                let body = lines[index];
                index += 1;
                if taken {
                    if let Step::Return(status) = step(body, &mut defined, &mut calls) {
                        return (calls, status);
                    }
                } else {
                    // An untaken body must still use the closed grammar.
                    step(body, &mut defined.clone(), &mut 0);
                }
            }
            index += 1;
        }
        panic!("focus.js fell through its try block");
    }

    #[test]
    fn t_ghostty_closed() {
        // Mutations: add a variant or forbidden verb, name an application in
        // Application(), or remove focus's exact-match count.
        fn closed(script: Script<'_>) -> &'static str {
            match script {
                Script::List => "list",
                Script::Focus(_) => "focus",
            }
        }
        for script in [Script::List, Script::Focus("TERM-1")] {
            let source = script.source();
            assert_eq!(source.matches("Application(").count(), 1);
            assert!(source.contains("const app = Application(pid);"));
            assert!(source.contains("const pid = Number(argv[0]);"));
            let lower = source.to_ascii_lowercase();
            for forbidden in [
                "ghostty",
                "/applications/",
                "com.mitchellh",
                "perform action",
                "performaction",
                "doshellscript",
                "objc",
                "$.",
                "application.currentapplication",
                "input text",
                "inputtext",
                "keystroke",
                "do script",
                "doscript",
                "write",
                "sendkey",
                "system events",
                "accessibility",
                ".activate(",
                ".launch(",
                "app[",
                "terminal[",
                "eval(",
                "function(",
            ] {
                assert!(
                    !lower.contains(forbidden),
                    "{}: {forbidden}",
                    closed(script)
                );
            }
            // The scripts use only the fixed queries, one dedicated verb,
            // and JavaScript collection and serialization helpers.
            for tail in source.split('.').skip(1).map(str::trim_start) {
                let method = tail
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .unwrap_or_default();
                if !method.is_empty() && tail[method.len()..].trim_start().starts_with('(') {
                    assert!(
                        [
                            "terminals",
                            "id",
                            "name",
                            "workingDirectory",
                            "frontWindow",
                            "selectedTab",
                            "focusedTerminal",
                            "focus",
                            "map",
                            "filter",
                            "match",
                            "test",
                            "stringify",
                        ]
                        .contains(&method),
                        "{}: unexpected method {method}",
                        closed(script)
                    );
                }
            }
        }
        // The only focus call follows two returning branches: zero matches
        // and more than one match return before it, so it runs exactly once
        // and only on the single terminal whose id equals argv[1].
        // Mutations: drop the `return` in the zero or duplicate branch, widen
        // either count test, focus a terminal other than matches[0], move
        // the guard into a branch that does not run, or wrap the whole
        // try/catch in `if (false) { … }` and return `ok` after it.
        let focus = Script::Focus("TERM-1").source();
        for (matches, calls, status) in [(0, 0, "stale"), (1, 1, "ok"), (2, 0, "ambiguous")] {
            assert_eq!(
                focus_calls(focus, matches),
                (calls, status),
                "{matches} matches"
            );
        }
        assert_eq!(focus.matches(".focus(").count(), 1);
        assert_eq!(focus.matches("matches[").count(), 1);
        assert!(!Script::List.source().contains(".focus("));
        for bad in [
            "",
            "-- abc",
            "bad;id",
            "bad\n",
            "bad'\"",
            "bad_id",
            "$bad",
            "x#y",
            "not/ascii",
            "日本語",
        ] {
            assert!(Script::Focus(bad).invocation(42).is_none());
        }
        assert!(Script::Focus(&"x".repeat(65)).invocation(42).is_none());
        assert!(Script::List.invocation(0).is_none());
        assert!(Script::List.invocation(u32::MAX).is_none());
        assert_eq!(
            Script::Focus("TERM-1").invocation(42).unwrap().argv,
            ["-l", "JavaScript", "-", "42", "TERM-1"].map(OsString::from)
        );
    }

    /// No application process at the pid reads as `process_gone` only from
    /// the address step, which sends no event; a -2700 from a later query
    /// stays a script error. The catch body is pinned whole, so its error
    /// table (consent, unavailable, gone) cannot drift either.
    // Mutations: set `addressed` after the first query, reset it in the
    // catch, map -2700 in the switch or in an inner catch, rethrow a query
    // error under another code from an inner catch, return
    // `process_gone` for every error before addressing, drop
    // `errorNumber`, or remap a consent code.
    #[test]
    fn t_ghostty_gone_pid_only_at_address() {
        const HEAD: [&str; 5] = [
            "const code = String(error).match(/\\((-\\d+)\\)$/);",
            // JXA puts the number in `errorNumber` with no suffix in the text.
            "const number = Number(error.errorNumber || error.number || (code && code[1]));",
            "if (!addressed) {",
            "return JSON.stringify({status: number === -2700 ? \"process_gone\" : \"script_error\"});",
            "}",
        ];
        const GONE: [&str; 3] = [
            "switch (number) {",
            "case -600:",
            "case -609: return JSON.stringify({status: \"process_gone\"});",
        ];
        const UNAVAILABLE: [&str; 2] = [
            "case -1708:",
            "case -1728: return JSON.stringify({status: \"unavailable\"});",
        ];
        const TAIL: [&str; 6] = [
            "case -1743:",
            "case -1744: return JSON.stringify({status: \"consent_required\"});",
            "default: return JSON.stringify({status: \"script_error\"});",
            "}",
            "}",
            "}",
        ];
        for script in [Script::List, Script::Focus("TERM-1")] {
            let lines: Vec<&str> = script
                .source()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with("//"))
                .collect();
            let at = |wanted: &str| {
                lines
                    .iter()
                    .position(|line| *line == wanted)
                    .unwrap_or_else(|| panic!("missing: {wanted}"))
            };
            let app = at("const app = Application(pid);");
            assert_eq!(lines[app - 2..app], ["let addressed = false;", "try {"]);
            assert_eq!(lines[app + 1], "addressed = true;");
            // Counted over the whole script: one try and one catch, no throw,
            // so no inner catch or rethrow can reshape an error before the
            // pinned catch, and no other branch can add a gone mapping.
            for (word, count) in [
                ("try", 1),
                ("catch", 1),
                ("throw", 0),
                ("addressed", 3),
                ("-2700", 1),
                ("process_gone", 2),
            ] {
                assert_eq!(
                    lines.iter().filter(|line| line.contains(word)).count(),
                    count,
                    "{word}"
                );
            }
            let mut expected = [HEAD.as_slice(), GONE.as_slice()].concat();
            if matches!(script, Script::Focus(_)) {
                expected.extend(UNAVAILABLE);
            }
            expected.extend(TAIL);
            assert_eq!(lines[at("} catch (error) {") + 1..], expected);
        }
    }

    // L3 mutations: give the child `Stdio::null()` (or any other stdin) in
    // `confined`, write only part of the script to the pipe, or build the
    // product command without `confined`.
    #[test]
    fn t_ghostty_l3_child_reads_the_whole_script_on_stdin() {
        use crate::cockpit::{limits::COCKPIT_LIST_BYTES, tmux::BoundedChild};
        use std::{
            collections::BTreeMap,
            ffi::OsStr,
            path::Path,
            sync::atomic::AtomicBool,
            time::{Duration, Instant},
        };

        for script in [Script::List, Script::Focus("TERM-1")] {
            let invocation = script.invocation(42).unwrap();
            let product = invocation.command().unwrap();
            assert_eq!(product.get_program(), OsStr::new(OSASCRIPT));
            assert_eq!(product.get_current_dir(), Some(Path::new("/")));
            assert_eq!(
                product.get_envs().collect::<BTreeMap<_, _>>(),
                BTreeMap::from([
                    (OsStr::new("LANG"), Some(OsStr::new("en_US.UTF-8"))),
                    (OsStr::new("PATH"), Some(OsStr::new("/usr/bin:/bin"))),
                ])
            );
            assert!(format!("{product:?}").contains("env -i "));

            // The same confinement around a child that echoes its stdin.
            let cat = invocation.confined("/bin/cat", &[]).unwrap();
            let output = BoundedChild::piped(cat)
                .unwrap()
                .collect(
                    COCKPIT_LIST_BYTES,
                    Instant::now() + Duration::from_secs(10),
                    &AtomicBool::new(false),
                )
                .unwrap();
            assert!(output.success);
            assert_eq!(output.stdout, script.source().as_bytes());
        }
    }

    #[test]
    fn t_ghostty_gen() {
        // Mutation: skip the after-read or accept a changed pre-call generation.
        let generation = Generation {
            pid: 42,
            start_time: (5, 4),
            executable_path: "/fixture/one".into(),
            version: "1.4.0".into(),
        };
        let mut restarted = generation.clone();
        restarted.start_time.1 += 1;
        assert_eq!(
            checked_call(
                &generation,
                || Some(restarted.clone()),
                || panic!("stale spawn")
            ),
            Err(Stale)
        );
        let mut reads = [generation.clone(), restarted.clone()].into_iter();
        assert_eq!(
            checked_call(&generation, || reads.next(), || "script success"),
            Err(Stale)
        );
        assert_eq!(
            checked_call(
                &generation,
                || Some(generation.clone()),
                || "script success"
            ),
            Ok("script success")
        );
        assert_eq!(
            select([generation.clone(), restarted], &["1.4.0"]),
            Err(DiscoveryError::AmbiguousInstances)
        );
        assert_eq!(
            select([generation], &[]),
            Err(DiscoveryError::UnsupportedVersion)
        );
    }
}
