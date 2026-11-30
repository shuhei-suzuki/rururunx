use crate::cockpit::server::Refusal;
use rrx_process_tracker::{AutomationPermission, automation_permission};

pub(super) fn check(pid: u32) -> Result<(), Refusal> {
    match automation_permission(pid) {
        AutomationPermission::Granted => Ok(()),
        AutomationPermission::Denied | AutomationPermission::NotDetermined => {
            Err(Refusal::ConsentRequired)
        }
        AutomationPermission::TargetUnavailable => Err(Refusal::TargetStale),
        AutomationPermission::Unavailable => Err(Refusal::Unavailable),
    }
}
