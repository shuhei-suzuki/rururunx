use std::{ffi::OsString, path::Path};

use super::process::Generation;

pub(crate) const OSASCRIPT: &str = "/usr/bin/osascript";
const LIST: &str = include_str!("list.js");
const FOCUS: &str = include_str!("focus.js");

#[derive(Clone, Copy)]
pub(crate) enum Script<'a> {
    List,
    Focus(&'a str),
}

impl Script<'_> {
    pub(crate) fn source(self) -> &'static str {
        match self {
            Self::List => LIST,
            Self::Focus(_) => FOCUS,
        }
    }

    pub(crate) fn argv(self, script_file: &Path, pid: u32) -> Option<Vec<OsString>> {
        if pid == 0 || i32::try_from(pid).is_err() || !script_file.is_absolute() {
            return None;
        }
        let mut argv = vec![
            "-l".into(),
            "JavaScript".into(),
            script_file.into(),
            pid.to_string().into(),
        ];
        if let Self::Focus(id) = self {
            if !(1..=64).contains(&id.len())
                || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            argv.push(id.into());
        }
        Some(argv)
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
        // either count test, or focus a terminal other than matches[0].
        let focus = Script::Focus("TERM-1").source();
        let tokens = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let guarded = tokens(
            "const matches = app.terminals().filter(terminal => terminal.id() === argv[1]);
             if (matches.length === 0) { return JSON.stringify({status: \"stale\"}); }
             if (matches.length !== 1) { return JSON.stringify({status: \"ambiguous\"}); }
             matches[0].focus();
             return JSON.stringify({status: \"ok\"});",
        );
        assert!(tokens(focus).contains(&guarded));
        assert_eq!(focus.matches(".focus(").count(), 1);
        assert_eq!(focus.matches("matches[").count(), 1);
        assert!(!Script::List.source().contains(".focus("));
        let file = Path::new("/private/tmp/scripts/focus.js");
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
            assert!(Script::Focus(bad).argv(file, 42).is_none());
        }
        assert!(Script::Focus(&"x".repeat(65)).argv(file, 42).is_none());
        assert!(Script::List.argv(file, 0).is_none());
        assert!(Script::List.argv(file, u32::MAX).is_none());
        assert!(Script::List.argv(Path::new("list.js"), 42).is_none());
        assert_eq!(
            Script::Focus("TERM-1").argv(file, 42).unwrap(),
            [
                "-l",
                "JavaScript",
                "/private/tmp/scripts/focus.js",
                "42",
                "TERM-1"
            ]
            .map(OsString::from)
        );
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
