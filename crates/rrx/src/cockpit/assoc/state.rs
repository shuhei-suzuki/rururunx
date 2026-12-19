use crate::{
    cockpit::{limits::*, sanitize},
    runtime::control::{CockpitPhase, Shown},
};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub(in crate::cockpit) enum Source<T> {
    Runtime {
        value: T,
    },
    OperatorConfirmed {
        value: T,
    },
    Inferred {
        value: T,
        rule_id: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        observed_at_ms: Option<i64>,
    },
    Unknown {
        reason: &'static str,
    },
    Unavailable {
        reason: &'static str,
    },
    /// Several candidates. The count is always present; the candidates are
    /// listed here, or the reason says why and where they are not.
    Ambiguous {
        count: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        candidates: Option<Vec<T>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<&'static str>,
    },
    Unregistered {},
}

impl<T> Source<T> {
    pub(in crate::cockpit) const fn unknown(reason: &'static str) -> Self {
        Self::Unknown { reason }
    }

    pub(in crate::cockpit) fn unavailable(reason: &'static str) -> Self {
        Self::Unavailable { reason }
    }

    pub(in crate::cockpit) fn inferred(value: T, rule_id: &'static str) -> Self {
        Self::Inferred {
            value,
            rule_id,
            observed_at_ms: None,
        }
    }

    pub(super) fn confirmed(value: Option<T>) -> Self {
        value.map_or(Self::unknown("no_verifying_binding"), |value| {
            Self::OperatorConfirmed { value }
        })
    }

    pub(super) fn ambiguous(candidates: Vec<T>) -> Self {
        Self::Ambiguous {
            count: candidates.len(),
            candidates: Some(candidates),
            reason: None,
        }
    }

    /// `count` candidates whose list is not carried here, for `reason`.
    pub(super) fn ambiguous_count(count: usize, reason: &'static str) -> Self {
        Self::Ambiguous {
            count,
            candidates: None,
            reason: Some(reason),
        }
    }

    pub(super) fn candidates(values: impl IntoIterator<Item = T>) -> Self {
        let mut values = values.into_iter();
        let Some(first) = values.next() else {
            return Self::unknown("no_projected_task");
        };
        match values.next() {
            None => Self::Runtime { value: first },
            Some(second) => Self::ambiguous([first, second].into_iter().chain(values).collect()),
        }
    }

    /// The same label without values, so its size does not depend on them.
    /// An ambiguous field keeps its count.
    pub(super) fn summary(self, reason: &'static str) -> Self {
        match self {
            Self::Runtime { .. } | Self::OperatorConfirmed { .. } | Self::Inferred { .. } => {
                Self::unavailable(reason)
            }
            Self::Ambiguous {
                count,
                candidates: Some(_),
                ..
            } => Self::ambiguous_count(count, reason),
            source => source,
        }
    }

    fn observed(value: T, rule_id: &'static str, at: i64) -> Self {
        Self::Inferred {
            value,
            rule_id,
            observed_at_ms: Some(at),
        }
    }
}

pub(in crate::cockpit) fn agent(command: &str) -> Option<&'static str> {
    match command {
        "claude" => Some("claude"),
        "codex" => Some("codex"),
        _ => None,
    }
}

pub(in crate::cockpit) struct InferredWait {
    rule_id: &'static str,
    observed_at_ms: i64,
}

impl InferredWait {
    pub(in crate::cockpit) fn from_screen(command: &str, visible: &[u8], at: i64) -> Option<Self> {
        infer(command, visible).map(|rule_id| Self {
            rule_id,
            observed_at_ms: at,
        })
    }
}

pub(in crate::cockpit) fn infer(command: &str, visible: &[u8]) -> Option<&'static str> {
    if visible.len() > COCKPIT_TAIL_BYTES {
        return None;
    }
    let (prompt, footers, id): (&str, &[&str], &str) = match agent(command)? {
        "codex" => (
            "Would you like to run the following command?",
            &["Press enter to confirm or esc to cancel"],
            "codex_command_confirmation",
        ),
        "claude" => (
            "Do you want to proceed?",
            &["Esc to cancel", "Esc to cancel · Tab to amend"],
            "claude_confirmation",
        ),
        _ => return None,
    };
    let visible = sanitize::plain(visible);
    let mut lines = visible
        .lines()
        .rev()
        .map(|line| line.trim().trim_matches('│').trim())
        .filter(|line| !line.is_empty())
        .take(COCKPIT_TAIL_LINES);
    let last = lines.next()?;
    (last == prompt || (footers.contains(&last) && lines.any(|line| line == prompt))).then_some(id)
}

pub(in crate::cockpit) struct PaneState<'a> {
    pub dead: bool,
    pub dead_status: Option<u32>,
    pub last_output: Option<u64>,
    pub session_created: u64,
    pub wait: Option<&'a InferredWait>,
    pub observed_at_ms: i64,
}

impl PaneState<'_> {
    pub fn state(&self, now: Option<u64>) -> Source<&'static str> {
        if self.dead {
            return match self.dead_status {
                Some(code) => Source::observed(
                    if code == 0 { "stopped" } else { "failed" },
                    "pane_dead_status",
                    self.observed_at_ms,
                ),
                None => Source::unknown("exit_status_unavailable"),
            };
        }
        if let Some(wait) = self.wait {
            return Source::observed("waiting_for_human", wait.rule_id, wait.observed_at_ms);
        }
        if self.last_output.zip(now).is_some_and(|(output, now)| {
            now.checked_sub(output)
                .is_some_and(|age| age < COCKPIT_ACTIVE_WINDOW.as_secs())
        }) {
            return Source::observed("active", "pane_last_output_time", self.observed_at_ms);
        }
        Source::unknown("no_current_evidence")
    }

    pub fn last_activity(&self) -> Source<u64> {
        self.last_output.map_or_else(
            || Source::unavailable("pane_last_output_time_unproven_or_missing"),
            |output| Source::observed(output, "pane_last_output_time", self.observed_at_ms),
        )
    }

    pub fn elapsed(&self, now: Option<u64>) -> Source<u64> {
        now.and_then(|now| now.checked_sub(self.session_created))
            .map_or_else(
                || Source::unknown("session_created_unusable"),
                |elapsed| Source::observed(elapsed, "session_created", self.observed_at_ms),
            )
    }
}

pub(super) fn phase(phase: &Shown<CockpitPhase>) -> Source<&CockpitPhase> {
    match phase {
        Shown::Value { value } => Source::Runtime { value },
        Shown::Withheld { .. } => Source::unknown("projected_phase_withheld"),
        Shown::Absent {} => Source::unknown("projected_phase_absent"),
    }
}
