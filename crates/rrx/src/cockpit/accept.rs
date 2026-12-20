use rustix::io::Errno;
use std::{io, io::Write as _, time::Duration};

const RETRY_DELAY: Duration = Duration::from_millis(100);

fn retry_delay(error: &io::Error) -> Option<Duration> {
    match error.raw_os_error().map(Errno::from_raw_os_error) {
        Some(Errno::CONNABORTED | Errno::INTR) => Some(Duration::ZERO),
        Some(Errno::MFILE | Errno::NFILE | Errno::NOBUFS | Errno::NOMEM) => Some(RETRY_DELAY),
        _ => None,
    }
}

pub(super) async fn recover<T>(accepted: io::Result<T>) -> io::Result<Option<T>> {
    let error = match accepted {
        Ok(connection) => return Ok(Some(connection)),
        Err(error) => error,
    };
    let Some(delay) = retry_delay(&error) else {
        return Err(error);
    };
    if !delay.is_zero() {
        let _ = writeln!(
            io::stderr(),
            "cockpit accept temporarily unavailable: {error}"
        );
        tokio::time::sleep(delay).await;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    // L1 mutations: classify a transient errno as fatal, retry a fatal errno,
    // or give resource exhaustion a zero delay.
    #[test]
    fn classifies_transient_and_fatal_accept_errors() {
        for errno in [Errno::CONNABORTED, Errno::INTR] {
            assert_eq!(retry_delay(&errno.into()), Some(Duration::ZERO));
        }
        for errno in [Errno::MFILE, Errno::NFILE, Errno::NOBUFS, Errno::NOMEM] {
            assert!(retry_delay(&errno.into()).is_some_and(|delay| !delay.is_zero()));
        }
        assert_eq!(retry_delay(&Errno::BADF.into()), None);
    }
}
