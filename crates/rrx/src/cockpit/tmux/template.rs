//! Closed, side-effect-free construction and interpretation of cockpit tmux commands.

use std::fmt::Write as _;

use super::super::limits::{
    COCKPIT_FRAME_BYTES, COCKPIT_INPUT_FRAME_BYTES, COCKPIT_LIST_BYTES, COCKPIT_TAIL_BYTES,
};

pub(crate) const GENFMT: &str = "#{socket_path}\t#{pid}\t#{start_time}\t#{version}";
pub(crate) const PANEFMT: &str = concat!(
    "#{session_id}\t#{window_id}\t#{pane_id}\t#{pane_pid}\t",
    "#{pane_dead}\t#{pane_dead_status}\t#{pane_last_output_time}\t#{session_created}\t",
    "#{session_name}\t#{window_name}\t#{pane_title}\t#{pane_current_command}\t#{pane_current_path}",
);
pub(crate) const SIZEFMT: &str =
    "#{pane_width}\t#{pane_height}\t#{cursor_x}\t#{cursor_y}\t#{alternate_on}\t#{pane_in_mode}";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ServerGeneration {
    pub socket_path: String,
    pub server_pid: String,
    pub start_time: String,
    pub version: String,
}

impl ServerGeneration {
    pub(crate) fn parse(line: &str, socket_path: &str) -> Result<Self, InvalidValue> {
        let fields: Vec<_> = line
            .strip_suffix('\n')
            .unwrap_or(line)
            .split('\t')
            .collect();
        let [path, pid, start, version] = fields.as_slice() else {
            return Err(InvalidValue);
        };
        let generation = Self {
            socket_path: (*path).into(),
            server_pid: (*pid).into(),
            start_time: (*start).into(),
            version: (*version).into(),
        };
        require(*path == socket_path)?;
        generation.validate()?;
        Ok(generation)
    }

    fn validate(&self) -> Result<(), InvalidValue> {
        require(
            canonical_socket(&self.socket_path)
                && decimal(&self.server_pid)
                && decimal(&self.start_time)
                && self
                    .version
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_digit)
                && self
                    .version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.'),
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PaneIdentity {
    pub generation: ServerGeneration,
    pub session_id: String,
    pub window_id: String,
    pub pane_id: String,
    pub pane_pid: String,
}

impl PaneIdentity {
    fn validate(&self) -> Result<(), InvalidValue> {
        self.generation.validate()?;
        require(
            tagged_decimal(&self.session_id, '$')
                && tagged_decimal(&self.window_id, '@')
                && tagged_decimal(&self.pane_id, '%')
                && decimal(&self.pane_pid),
        )
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) struct InvalidValue;

fn require(valid: bool) -> Result<(), InvalidValue> {
    valid.then_some(()).ok_or(InvalidValue)
}

fn decimal(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

fn tagged_decimal(value: &str, tag: char) -> bool {
    value.strip_prefix(tag).is_some_and(decimal)
}

// The caller supplies the filesystem canonical path established at admission.
// Recheck its spelling here without filesystem access.
fn canonical_socket(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|suffix| {
        suffix
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
    })
}

#[derive(Clone)]
pub(crate) struct Nonce([u8; 16]);

impl Nonce {
    pub(crate) fn random() -> Self {
        let mut bytes = *uuid::Uuid::new_v4().as_bytes();
        let extra = uuid::Uuid::new_v4();
        // Replace the UUID's version and variant bytes with independent randomness.
        bytes[6] = extra.as_bytes()[0];
        bytes[8] = extra.as_bytes()[1];
        Self(bytes)
    }

    fn markers(&self) -> Markers {
        let mut prefix = String::from("rrx ");
        for byte in self.0 {
            write!(prefix, "{byte:02x}").expect("write to String");
        }
        Markers {
            begin: format!("{prefix} begin"),
            end: format!("{prefix} end"),
            refused: format!("{prefix} refused"),
        }
    }
}

pub(crate) enum Template<'a> {
    FirstContact(&'a str),
    List(&'a ServerGeneration),
    // Snapshot and tail already prove identity in their own command.
    #[cfg_attr(not(test), allow(dead_code))]
    Identity(&'a PaneIdentity),
    Snapshot(&'a PaneIdentity),
    Tail(&'a PaneIdentity),
    Input(&'a PaneIdentity, &'a [u8]),
}

/// Only `Template::build` constructs or changes the argv. Callers read it and
/// pass a copy to the child, so the closed command set holds by type.
pub(crate) struct Invocation {
    argv: Vec<String>,
    pub stdout_limit: usize,
    markers: Option<Markers>,
}

struct Markers {
    begin: String,
    end: String,
    refused: String,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum GuardResult<'a> {
    Proven(&'a [u8]),
    Refused,
    Unknown,
}

impl Invocation {
    pub(crate) fn argv(&self) -> &[String] {
        &self.argv
    }

    /// Pass success only if the child exited 0 and stdout reached EOF within bounds.
    pub(crate) fn classify<'a>(&self, success: bool, stdout: &'a [u8]) -> GuardResult<'a> {
        let Some(markers) = &self.markers else {
            return GuardResult::Unknown;
        };
        if !success || stdout.len() > self.stdout_limit {
            return GuardResult::Unknown;
        }
        let output = stdout.strip_suffix(b"\n").unwrap_or(stdout);
        if output == markers.refused.as_bytes() {
            return GuardResult::Refused;
        }
        let Some(rest) = output
            .strip_prefix(markers.begin.as_bytes())
            .and_then(|rest| rest.strip_prefix(b"\n"))
        else {
            return GuardResult::Unknown;
        };
        let Some(payload) = rest.strip_suffix(markers.end.as_bytes()) else {
            return GuardResult::Unknown;
        };
        if (!payload.is_empty() && !payload.ends_with(b"\n"))
            || payload
                .split(|byte| *byte == b'\n')
                .any(|line| line == markers.begin.as_bytes() || line == markers.end.as_bytes())
        {
            return GuardResult::Unknown;
        }
        GuardResult::Proven(payload)
    }
}

impl Template<'_> {
    pub(crate) fn build(&self, nonce: &Nonce) -> Result<Invocation, InvalidValue> {
        let (generation, pane) = match *self {
            Self::FirstContact(socket) => {
                require(canonical_socket(socket))?;
                return Ok(Invocation {
                    argv: ["-N", "-S", socket, "display-message", "-p", GENFMT]
                        .map(str::to_owned)
                        .into(),
                    stdout_limit: COCKPIT_LIST_BYTES,
                    markers: None,
                });
            }
            Self::List(generation) => {
                generation.validate()?;
                (generation, None)
            }
            Self::Identity(pane)
            | Self::Snapshot(pane)
            | Self::Tail(pane)
            | Self::Input(pane, _) => {
                pane.validate()?;
                (&pane.generation, Some(pane))
            }
        };
        if let Self::Input(_, bytes) = self {
            require(!bytes.is_empty() && bytes.len() <= COCKPIT_INPUT_FRAME_BYTES)?;
        }

        let mut argv: Vec<_> = ["-N", "-S", &generation.socket_path, "if-shell", "-F"]
            .map(str::to_owned)
            .into();
        let mut terms = vec![
            ("version", generation.version.as_str()),
            ("socket_path", generation.socket_path.as_str()),
            ("pid", generation.server_pid.as_str()),
            ("start_time", generation.start_time.as_str()),
        ];
        if let Some(pane) = pane {
            argv.extend(["-t".into(), pane.pane_id.clone()]);
            terms.extend([
                ("session_id", pane.session_id.as_str()),
                ("window_id", pane.window_id.as_str()),
                ("pane_id", pane.pane_id.as_str()),
                ("pane_pid", pane.pane_pid.as_str()),
                ("pane_dead", "0"),
            ]);
        }
        if matches!(self, Self::Input(..)) {
            terms.extend([
                ("synchronize-panes", "0"),
                ("pane_synchronized", "0"),
                ("pane_in_mode", "0"),
                ("pane_input_off", "0"),
            ]);
        }
        let condition = terms
            .into_iter()
            .rev()
            .map(|(key, value)| format!("#{{==:#{{{key}}},{value}}}"))
            .reduce(|right, left| format!("#{{&&:{left},{right}}}"))
            .expect("generation contains guard terms");

        let (operation, stdout_limit) = match *self {
            Self::FirstContact(_) => unreachable!(),
            Self::List(_) => (format!("list-panes -a -F '{PANEFMT}'"), COCKPIT_LIST_BYTES),
            Self::Identity(_) => (String::new(), COCKPIT_LIST_BYTES),
            Self::Snapshot(pane) => (
                format!(
                    "display-message -t {id} -p '{SIZEFMT}' ; capture-pane -p -e -M -t {id}",
                    id = pane.pane_id,
                ),
                COCKPIT_FRAME_BYTES,
            ),
            Self::Tail(pane) => (
                format!("capture-pane -p -t {}", pane.pane_id),
                COCKPIT_TAIL_BYTES,
            ),
            Self::Input(pane, bytes) => {
                let mut command = format!("send-keys -H -t {}", pane.pane_id);
                for byte in bytes {
                    write!(command, " {byte:02x}").expect("write to String");
                }
                (command, COCKPIT_LIST_BYTES)
            }
        };
        let markers = nonce.markers();
        let mut on_true = display(&markers.begin);
        if !operation.is_empty() {
            on_true.push_str(" ; ");
            on_true.push_str(&operation);
        }
        on_true.push_str(" ; ");
        on_true.push_str(&display(&markers.end));
        argv.extend([condition, on_true, display(&markers.refused)]);
        Ok(Invocation {
            argv,
            stdout_limit,
            markers: Some(markers),
        })
    }
}

fn display(marker: &str) -> String {
    format!("display-message -p \"{marker}\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOCKET: &str = "/private/tmp/rrx-test/s";
    const NONCE: Nonce = Nonce([0xab; 16]);
    const BEGIN: &str = "rrx abababababababababababababababab begin";
    const END: &str = "rrx abababababababababababababababab end";
    const REFUSED: &str = "rrx abababababababababababababababab refused";

    fn pane() -> PaneIdentity {
        PaneIdentity {
            generation: ServerGeneration::parse(&format!("{SOCKET}\t123\t456\t3.8a\n"), SOCKET)
                .unwrap(),
            session_id: "$7".into(),
            window_id: "@8".into(),
            pane_id: "%9".into(),
            pane_pid: "789".into(),
        }
    }

    const GENERATION: &[&str] = &[
        "#{==:#{version},3.8a}",
        "#{==:#{socket_path},/private/tmp/rrx-test/s}",
        "#{==:#{pid},123}",
        "#{==:#{start_time},456}",
    ];
    const PANE: &[&str] = &[
        "#{==:#{session_id},$7}",
        "#{==:#{window_id},@8}",
        "#{==:#{pane_id},%9}",
        "#{==:#{pane_pid},789}",
        "#{==:#{pane_dead},0}",
    ];
    const INPUT: &[&str] = &[
        "#{==:#{synchronize-panes},0}",
        "#{==:#{pane_synchronized},0}",
        "#{==:#{pane_in_mode},0}",
        "#{==:#{pane_input_off},0}",
    ];

    // The required output fields, spelled out independently of GENFMT,
    // PANEFMT and SIZEFMT so that dropping a field from a constant fails.
    const GENERATION_FIELDS: &str = "#{socket_path}\t#{pid}\t#{start_time}\t#{version}";
    const PANE_FIELDS: &str = "#{session_id}\t#{window_id}\t#{pane_id}\t#{pane_pid}\t\
        #{pane_dead}\t#{pane_dead_status}\t#{pane_last_output_time}\t#{session_created}\t\
        #{session_name}\t#{window_name}\t#{pane_title}\t#{pane_current_command}\t\
        #{pane_current_path}";
    const SIZE_FIELDS: &str =
        "#{pane_width}\t#{pane_height}\t#{cursor_x}\t#{cursor_y}\t#{alternate_on}\t#{pane_in_mode}";

    #[test]
    fn t_tmux_cmdset() {
        // Mutations: drop -F, a guard term or the end marker, add an argument,
        // or drop a required field from GENFMT, PANEFMT or SIZEFMT.
        let pane = pane();
        let first = Template::FirstContact(SOCKET).build(&NONCE).unwrap();
        assert_eq!(
            first.argv(),
            [
                "-N",
                "-S",
                SOCKET,
                "display-message",
                "-p",
                GENERATION_FIELDS
            ]
        );
        assert_eq!(first.stdout_limit, COCKPIT_LIST_BYTES);

        let cases = [
            (
                Template::List(&pane.generation),
                format!("list-panes -a -F '{PANE_FIELDS}'"),
                COCKPIT_LIST_BYTES,
            ),
            (Template::Identity(&pane), String::new(), COCKPIT_LIST_BYTES),
            (
                Template::Snapshot(&pane),
                format!("display-message -t %9 -p '{SIZE_FIELDS}' ; capture-pane -p -e -M -t %9"),
                COCKPIT_FRAME_BYTES,
            ),
            (
                Template::Tail(&pane),
                "capture-pane -p -t %9".into(),
                COCKPIT_TAIL_BYTES,
            ),
            (
                Template::Input(&pane, &[0, 65, 255]),
                "send-keys -H -t %9 00 41 ff".into(),
                COCKPIT_LIST_BYTES,
            ),
        ];
        for (template, operation, limit) in cases {
            let argv = template.build(&NONCE).unwrap();
            let mut expected = vec!["-N", "-S", SOCKET, "if-shell", "-F"];
            let mut terms = GENERATION.to_vec();
            if !matches!(template, Template::List(_)) {
                expected.extend(["-t", "%9"]);
                terms.extend(PANE);
            }
            if matches!(template, Template::Input(..)) {
                terms.extend(INPUT);
            }
            let prefixes = terms[..terms.len() - 1]
                .iter()
                .map(|term| format!("#{{&&:{term},"))
                .collect::<String>();
            let condition = format!(
                "{prefixes}{}{}",
                terms.last().unwrap(),
                "}".repeat(terms.len() - 1)
            );
            let start = format!("display-message -p \"{BEGIN}\"");
            let end = format!("display-message -p \"{END}\"");
            let refuse = format!("display-message -p \"{REFUSED}\"");
            let mut commands = vec![start.as_str()];
            if !operation.is_empty() {
                commands.push(&operation);
            }
            commands.push(&end);
            let commands = commands.join(" ; ");
            expected.extend([condition.as_str(), commands.as_str(), refuse.as_str()]);
            assert_eq!(argv.argv(), expected);
            assert_eq!(argv.stdout_limit, limit);
        }
    }

    #[test]
    fn t_tmux_guard() {
        // Mutation: remove any conjunct, or permit metacharacters or path aliases.
        let pane = pane();
        let built = Template::Input(&pane, b"input").build(&NONCE).unwrap();
        let condition = &built.argv()[7];
        for term in GENERATION.iter().chain(PANE).chain(INPUT) {
            assert_eq!(condition.matches(term).count(), 1, "{term}");
        }
        for bad in ["$", "\"", "'", ";", "#", " ", ",", "}", "\n"] {
            let mut altered = pane.clone();
            altered.generation.version.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
            altered = pane.clone();
            altered.generation.socket_path.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
            altered = pane.clone();
            altered.generation.server_pid.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
            altered = pane.clone();
            altered.generation.start_time.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
            altered = pane.clone();
            altered.session_id.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
            altered = pane.clone();
            altered.window_id.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
            altered = pane.clone();
            altered.pane_id.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
            altered = pane.clone();
            altered.pane_pid.push_str(bad);
            assert!(Template::Input(&altered, b"x").build(&NONCE).is_err());
        }
        for path in [
            "relative/s",
            "/tmp/../tmp/s",
            "/tmp/./s",
            "/tmp//s",
            "/tmp/s/",
            "/",
        ] {
            assert!(Template::FirstContact(path).build(&NONCE).is_err());
        }
        assert!(Template::Input(&pane, b"").build(&NONCE).is_err());
        assert!(
            Template::Input(&pane, &[1; COCKPIT_INPUT_FRAME_BYTES])
                .build(&NONCE)
                .is_ok()
        );
        assert!(
            Template::Input(&pane, &[1; COCKPIT_INPUT_FRAME_BYTES + 1])
                .build(&NONCE)
                .is_err()
        );
        assert!(ServerGeneration::parse(&format!("{SOCKET}\t123\t456\t3.8a"), "/tmp/s").is_err());
    }

    #[test]
    fn t_tmux_result() {
        // Mutation: trust the begin marker alone.
        let pane = pane();
        let argv = Template::Tail(&pane).build(&NONCE).unwrap();
        let full = format!("{BEGIN}\nbody\n{END}\n");
        assert_eq!(
            argv.classify(true, full.as_bytes()),
            GuardResult::Proven(b"body\n")
        );
        assert_eq!(
            argv.classify(true, format!("{BEGIN}\n{END}").as_bytes()),
            GuardResult::Proven(b"")
        );
        assert_eq!(
            argv.classify(true, format!("{REFUSED}\n").as_bytes()),
            GuardResult::Refused
        );
        for (success, invalid) in [
            (true, format!("{BEGIN}\n")),
            (false, full),
            (false, format!("{REFUSED}\n")),
            (true, format!("{BEGIN}\n{BEGIN}\n{END}\n")),
            (true, format!("{BEGIN}\n{END}\n{END}\n")),
            (true, format!("{BEGIN}\nbody{END}\n")),
            (true, format!("{BEGIN}\n{END}\n\n")),
            (true, format!("{REFUSED}\nextra")),
            (
                true,
                format!("{BEGIN}\n{}\n{END}", "x".repeat(COCKPIT_TAIL_BYTES)),
            ),
        ] {
            assert_eq!(
                argv.classify(success, invalid.as_bytes()),
                GuardResult::Unknown
            );
        }
    }
}
