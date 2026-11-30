use std::{ffi::c_void, ptr};

// The public AEDataModel.h declares AEDesc inside a two-byte packing region.
#[repr(C, packed(2))]
struct AeDesc {
    descriptor_type: u32,
    data: *mut c_void,
}

// AEDataModel.h and AEInteraction.h use OSErr (i16), OSStatus (i32),
// Size (isize on macOS) and Boolean (u8).
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn AECreateDesc(
        descriptor_type: u32,
        data: *const c_void,
        size: isize,
        result: *mut AeDesc,
    ) -> i16;
    fn AEDisposeDesc(desc: *mut AeDesc) -> i16;
    fn AEDeterminePermissionToAutomateTarget(
        target: *const AeDesc,
        event_class: u32,
        event_id: u32,
        ask_user_if_needed: u8,
    ) -> i32;
}

/// Point-in-time Apple Events automation permission for a target process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationPermission {
    Granted,
    Denied,
    NotDetermined,
    TargetUnavailable,
    Unavailable,
}

/// Query the current process's automation permission for `pid` without prompting.
pub fn automation_permission(pid: u32) -> AutomationPermission {
    let Ok(pid) = i32::try_from(pid) else {
        return AutomationPermission::TargetUnavailable;
    };
    if pid == 0 {
        return AutomationPermission::TargetUnavailable;
    }
    const KERNEL_PID: u32 = u32::from_be_bytes(*b"kpid");
    const WILDCARD: u32 = u32::from_be_bytes(*b"****");
    let mut address = AeDesc {
        descriptor_type: u32::from_be_bytes(*b"null"),
        data: ptr::null_mut(),
    };
    // SAFETY: AECreateDesc copies the initialized pid_t and writes to a full
    // AEDesc. On success, the descriptor stays live through the query and is
    // disposed of exactly once before returning.
    let status = unsafe {
        if AECreateDesc(
            KERNEL_PID,
            (&raw const pid).cast(),
            size_of::<i32>() as isize,
            &mut address,
        ) != 0
        {
            return AutomationPermission::Unavailable;
        }
        // askUserIfNeeded is false so the query cannot show a consent dialog.
        let status = AEDeterminePermissionToAutomateTarget(&address, WILDCARD, WILDCARD, 0);
        AEDisposeDesc(&mut address);
        status
    };
    permission_from_status(status)
}

fn permission_from_status(status: i32) -> AutomationPermission {
    match status {
        0 => AutomationPermission::Granted,
        -1743 => AutomationPermission::Denied, // errAEEventNotPermitted
        -1744 => AutomationPermission::NotDetermined, // errAEEventWouldRequireUserConsent
        -600 | -609 => AutomationPermission::TargetUnavailable, // procNotFound, connectionInvalid
        _ => AutomationPermission::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::{AutomationPermission, permission_from_status};

    // Mutation: map -1744 to Denied or an unknown status to Granted.
    #[test]
    fn automation_permission_status_mapping() {
        for (status, expected) in [
            (0, AutomationPermission::Granted),
            (-1743, AutomationPermission::Denied),
            (-1744, AutomationPermission::NotDetermined),
            (-600, AutomationPermission::TargetUnavailable),
            (-609, AutomationPermission::TargetUnavailable),
            (-50, AutomationPermission::Unavailable),
        ] {
            assert_eq!(
                permission_from_status(status),
                expected,
                "OSStatus {status}"
            );
        }
    }
}
