use phone_protocol::Command;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Volume {
    pub observed: Option<(u8, bool)>,
    pub draft: Option<u8>,
    pub unavailable: bool,
    pending: Option<Instant>,
    sent: Option<u8>,
    refreshed: Option<Instant>,
    wanted: Option<Command>,
}

impl Volume {
    pub fn receive(&mut self, state: Option<(u8, bool)>) {
        self.pending = None;
        self.sent = None;
        self.refreshed = Some(Instant::now());
        self.observed = state;
        self.unavailable = state.is_none();
    }
    pub fn queue(&mut self, cmd: Command) {
        self.wanted = Some(cmd);
    }
    pub fn level(&self) -> Option<u8> {
        self.draft.or_else(|| match self.wanted {
            Some(Command::SetVolume(n)) => Some(n),
            _ => self.sent.or_else(|| self.observed.map(|v| v.0)),
        })
    }
    fn waiting(&self, now: Instant) -> bool {
        self.pending
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(4))
    }
    fn due(&self, now: Instant) -> bool {
        self.draft.is_none()
            && self
                .refreshed
                .is_none_or(|t| now.duration_since(t) >= REFRESH)
    }
    pub fn next(&mut self, now: Instant) -> Option<Command> {
        if self.waiting(now) {
            return None;
        }
        let command = if let Some(cmd) = self.wanted.take() {
            cmd
        } else if self.due(now) {
            Command::ReadVolume
        } else {
            return None;
        };
        if let Command::SetVolume(n) = command {
            self.sent = Some(n);
        }
        self.pending = Some(now);
        Some(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_read_does_not_override_slider_or_drop_final_level() {
        let mut v = Volume::default();
        assert_eq!(v.next(Instant::now()), Some(Command::ReadVolume));
        v.draft = Some(68);
        v.receive(Some((21, false)));
        assert_eq!(v.level(), Some(68));
        v.draft = None;
        v.queue(Command::SetVolume(68));
        assert_eq!(v.next(Instant::now()), Some(Command::SetVolume(68)));
        v.receive(Some((68, false)));
        assert_eq!(v.level(), Some(68));
        assert_eq!(v.next(Instant::now() + REFRESH), Some(Command::ReadVolume));
        v.receive(Some((0, true)));
        assert_eq!(v.level(), Some(0));
        v.receive(None);
        assert!(v.unavailable);
        assert_eq!(v.level(), None);
    }
}
