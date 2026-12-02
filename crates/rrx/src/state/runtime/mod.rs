//! Runtime integration; routing observations carry no executable authority.
mod cockpit;
pub(crate) mod driver;
pub(in crate::state) mod goals;
mod issue;
mod proposals;
mod publication;
pub(crate) mod read;
mod recorded;
mod routing;
mod service;
mod terminal_bindings;
mod waiting;

#[cfg(test)]
pub(crate) use terminal_bindings::TERMINAL_BINDING_SET_BYTES;
pub(in crate::state) use terminal_bindings::clear_removed_project;

use super::Store;
use crate::domain::{GoalId, ProjectId};
use crate::runtime::control::{
    COCKPIT_PAGE_MAXIMUM, CockpitCursor, CockpitTaskCursor, HumanIngress,
};
use read::ReadAnswer;

impl Store {
    pub(crate) fn runtime_cockpit_projects(
        &self,
        ingress: &HumanIngress,
        after: Option<&CockpitCursor>,
        maximum: usize,
    ) -> anyhow::Result<ReadAnswer> {
        self.cockpit_read(ingress, maximum, |tx, epoch| {
            cockpit::projects(tx, epoch, after, maximum)
        })
    }

    pub(crate) fn runtime_cockpit_goals(
        &self,
        ingress: &HumanIngress,
        project: ProjectId,
        after: Option<&CockpitCursor>,
        maximum: usize,
    ) -> anyhow::Result<ReadAnswer> {
        self.cockpit_read(ingress, maximum, |tx, epoch| {
            cockpit::goals(tx, epoch, project, after, maximum)
        })
    }

    pub(crate) fn runtime_cockpit_tasks(
        &self,
        ingress: &HumanIngress,
        project: ProjectId,
        goal: GoalId,
        after: Option<&CockpitTaskCursor>,
        maximum: usize,
    ) -> anyhow::Result<ReadAnswer> {
        self.cockpit_read(ingress, maximum, |tx, epoch| {
            cockpit::tasks(tx, epoch, project, goal, after, maximum)
        })
    }

    fn cockpit_read(
        &self,
        ingress: &HumanIngress,
        maximum: usize,
        read: impl FnOnce(&rusqlite::Transaction<'_>, u64) -> anyhow::Result<ReadAnswer>,
    ) -> anyhow::Result<ReadAnswer> {
        anyhow::ensure!(
            (1..=COCKPIT_PAGE_MAXIMUM).contains(&maximum),
            "cockpit page maximum outside supported range"
        );
        let tx = self.connection.unchecked_transaction()?;
        goals::owner_current(&tx, ingress)?;
        let answer = read(&tx, ingress.identity().1)?;
        read::finish(tx, answer)
    }
}

pub(super) const TABLES: &[&str] = &[
    "goal_authority",
    "runtime_control_acks",
    "scheduler_clock",
    "scheduler_projects",
    "scheduler_goals",
    "scheduler_tasks",
    "task_drivers",
    "goal_observations",
];
pub(super) fn install_schema(tx: &rusqlite::Transaction<'_>) -> anyhow::Result<()> {
    tx.execute_batch(include_str!("schema.sql"))?;
    Ok(())
}
pub(super) fn install_terminal_binding_schema(
    tx: &rusqlite::Transaction<'_>,
    version: i64,
) -> anyhow::Result<()> {
    tx.execute_batch(include_str!("terminal_bindings.sql"))?;
    super::execution::install_table_writer_guards(tx, version, &["terminal_bindings"])
}

pub(super) fn validate_legacy_namespace(tx: &rusqlite::Transaction<'_>) -> anyhow::Result<()> {
    let reserved:u64=tx.query_row("SELECT count(*) FROM sqlite_schema WHERE name IN ('runtime_goal_no_replace','runtime_goal_definition','runtime_goal_no_delete')",[],|r|r.get(0))?;
    anyhow::ensure!(
        reserved == 0,
        "legacy Runtime trigger namespace is not empty"
    );
    for name in TABLES {
        let count: u64 = tx.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name=?1 OR (type='trigger' AND tbl_name=?1)",
            [name],
            |r| r.get(0),
        )?;
        anyhow::ensure!(count == 0, "legacy Runtime namespace is not empty");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
