use std::time::Duration;

const BACKOFF_SCHEDULE_SECS: [u64; 6] = [1, 2, 4, 8, 16, 30];
const STABLE_CONNECTION_RESET: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionState {
    Idle,
    Connected,
    Reconnecting { attempt: u32, delay_secs: u64 },
    Disconnected { exit_code: Option<i32> },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExitDisposition {
    /// Clean exit (e.g. user ran `exit` or detached tmux) — stay disconnected
    /// until user presses Enter / clicks reconnect.
    StayDisconnected,
    /// SSH transport dropped (exit 255) — retry after backoff delay.
    ReconnectAfter(Duration),
}

#[derive(Clone, Debug, Default)]
pub struct ReconnectTracker {
    attempts: u32,
}

impl ReconnectTracker {
    pub fn reset(&mut self) {
        self.attempts = 0;
    }

    /// Decide what to do when a remote SSH process exits after `uptime`.
    pub fn on_exit(&mut self, exit_code: Option<i32>, uptime: Duration) -> ExitDisposition {
        if uptime >= STABLE_CONNECTION_RESET {
            self.attempts = 0;
        }
        match exit_code {
            // OpenSSH returns 255 for transport/network/connection failures.
            Some(255) => {
                let idx = (self.attempts as usize).min(BACKOFF_SCHEDULE_SECS.len() - 1);
                let secs = BACKOFF_SCHEDULE_SECS[idx];
                self.attempts = self.attempts.saturating_add(1);
                ExitDisposition::ReconnectAfter(Duration::from_secs(secs))
            }
            _ => {
                self.attempts = 0;
                ExitDisposition::StayDisconnected
            }
        }
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_exponentially_on_ssh_255_and_resets_after_stable_session() {
        let mut tracker = ReconnectTracker::default();
        assert_eq!(
            tracker.on_exit(Some(255), Duration::from_secs(2)),
            ExitDisposition::ReconnectAfter(Duration::from_secs(1))
        );
        assert_eq!(
            tracker.on_exit(Some(255), Duration::from_secs(2)),
            ExitDisposition::ReconnectAfter(Duration::from_secs(2))
        );
        assert_eq!(
            tracker.on_exit(Some(255), Duration::from_secs(2)),
            ExitDisposition::ReconnectAfter(Duration::from_secs(4))
        );
        // Stable session resets backoff.
        assert_eq!(
            tracker.on_exit(Some(255), Duration::from_secs(90)),
            ExitDisposition::ReconnectAfter(Duration::from_secs(1))
        );
        // Clean exit stops retries.
        assert_eq!(
            tracker.on_exit(Some(0), Duration::from_secs(5)),
            ExitDisposition::StayDisconnected
        );
    }
}
