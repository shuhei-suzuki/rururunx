use crate::domain::{BindingId, GoalId, ProjectId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::Shown;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalBindingGoal {
    pub id: GoalId,
    pub expected_version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalBindingExpected {
    Absent {},
    Record { id: BindingId, version: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeKey {
    pub common_dir: PathBuf,
    pub git_dir: PathBuf,
    pub worktree_root: PathBuf,
    pub root_dev: u64,
    pub root_ino: u64,
    pub base_root_commits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TmuxServerGeneration {
    pub socket_path: String,
    pub server_pid: String,
    pub start_time: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GhosttyGeneration {
    pub pid: u32,
    pub start_time: (u64, u64),
    pub executable_path: PathBuf,
    pub version: String,
}

/// Data from a cockpit identity observation. It carries no input or launch authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalBindingTarget {
    Tmux {
        generation: TmuxServerGeneration,
        session_id: String,
        window_id: String,
        pane_id: String,
        pane_pid: String,
    },
    Ghostty {
        generation: GhosttyGeneration,
        terminal_id: String,
    },
}

impl TerminalBindingTarget {
    /// Fixed field order and typed values give a single JSON key for each identity.
    pub fn target_key(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalBindingState {
    Live,
    Cleared,
}

impl TerminalBindingState {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Cleared => "cleared",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalBinding {
    pub id: BindingId,
    pub version: u64,
    pub project_id: ProjectId,
    pub goal: Option<GoalId>,
    pub issue: Option<u64>,
    pub target: TerminalBindingTarget,
    pub worktree: WorktreeKey,
    pub confirmed_at: i64,
    pub updated_at: i64,
    pub state: TerminalBindingState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalBindingRow {
    pub id: BindingId,
    pub version: u64,
    pub body: Shown<TerminalBinding>,
}
