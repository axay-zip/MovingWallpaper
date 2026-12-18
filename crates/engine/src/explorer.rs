//! Explorer, the program that draws the taskbar and desktop: when to give up
//! on the part loaded into it, and when to start it again.

/// An Explorer loss this soon after attaching counts against the Explorer part.
pub const STRIKE_WINDOW_MS: u64 = 60_000;
/// Two strikes within this time turn the Explorer part off.
pub const STRIKE_MEMORY_MS: u64 = 10 * 60_000;
/// How long Explorer may be missing before the app starts it.
pub const SHELL_GRACE_MS: u64 = 10_000;
/// How long to wait before starting it again if it still has not appeared.
pub const SHELL_RETRY_MS: u64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardStep {
    /// Attach again once Explorer is back.
    Attach,
    /// Explorer failed twice soon after attaching: stop using the Explorer part.
    TurnOff,
}

/// Remembers attaches and the losses that followed them closely.
#[derive(Debug, Default, Clone)]
pub struct Guard {
    last_attach: Option<u64>,
    strikes: Vec<u64>,
}

impl Guard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attached(&mut self, now_ms: u64) {
        self.last_attach = Some(now_ms);
    }

    pub fn explorer_lost(&mut self, now_ms: u64) -> GuardStep {
        // Each attach can count against the Explorer part only once.
        if let Some(at) = self.last_attach.take()
            && now_ms.saturating_sub(at) <= STRIKE_WINDOW_MS
        {
            self.strikes.push(now_ms);
        }
        self.strikes
            .retain(|&t| now_ms.saturating_sub(t) <= STRIKE_MEMORY_MS);
        if self.strikes.len() >= 2 {
            GuardStep::TurnOff
        } else {
            GuardStep::Attach
        }
    }
}

/// Decides when to start Explorer because it has not come back by itself.
#[derive(Debug, Default, Clone)]
pub struct Watchdog {
    missing_since: Option<u64>,
    started_at: Option<u64>,
}

impl Watchdog {
    pub fn new() -> Self {
        Self::default()
    }

    /// `present`: the taskbar window exists. True means: start Explorer now.
    pub fn shell(&mut self, present: bool, now_ms: u64) -> bool {
        if present {
            *self = Self::default();
            return false;
        }
        let since = *self.missing_since.get_or_insert(now_ms);
        let due = match self.started_at {
            None => now_ms.saturating_sub(since) >= SHELL_GRACE_MS,
            Some(at) => now_ms.saturating_sub(at) >= SHELL_RETRY_MS,
        };
        if due {
            self.started_at = Some(now_ms);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1000;

    #[test]
    fn one_loss_reattaches() {
        let mut g = Guard::new();
        g.attached(0);
        assert_eq!(g.explorer_lost(5 * S), GuardStep::Attach);
    }

    #[test]
    fn two_quick_losses_turn_off() {
        let mut g = Guard::new();
        g.attached(0);
        assert_eq!(g.explorer_lost(5 * S), GuardStep::Attach);
        g.attached(20 * S);
        assert_eq!(g.explorer_lost(30 * S), GuardStep::TurnOff);
    }

    #[test]
    fn losses_far_apart_reattach() {
        let mut g = Guard::new();
        g.attached(0);
        assert_eq!(g.explorer_lost(5 * S), GuardStep::Attach);
        g.attached(11 * 60 * S);
        assert_eq!(g.explorer_lost(11 * 60 * S + 5 * S), GuardStep::Attach);
    }

    #[test]
    fn loss_long_after_attach_is_no_strike() {
        let mut g = Guard::new();
        g.attached(0);
        assert_eq!(g.explorer_lost(61 * S), GuardStep::Attach);
        g.attached(70 * S);
        assert_eq!(g.explorer_lost(75 * S), GuardStep::Attach);
        g.attached(80 * S);
        assert_eq!(g.explorer_lost(85 * S), GuardStep::TurnOff);
    }

    #[test]
    fn loss_without_attach_is_no_strike() {
        let mut g = Guard::new();
        assert_eq!(g.explorer_lost(S), GuardStep::Attach);
        assert_eq!(g.explorer_lost(2 * S), GuardStep::Attach);
    }

    #[test]
    fn one_attach_counts_once() {
        let mut g = Guard::new();
        g.attached(0);
        assert_eq!(g.explorer_lost(S), GuardStep::Attach);
        assert_eq!(g.explorer_lost(2 * S), GuardStep::Attach);
    }

    #[test]
    fn watchdog_waits_ten_seconds() {
        let mut w = Watchdog::new();
        assert!(!w.shell(true, 0));
        assert!(!w.shell(false, S));
        assert!(!w.shell(false, 10 * S));
        assert!(w.shell(false, 11 * S));
    }

    #[test]
    fn watchdog_does_not_repeat_quickly() {
        let mut w = Watchdog::new();
        w.shell(false, 0);
        assert!(w.shell(false, 10 * S));
        assert!(!w.shell(false, 11 * S));
        assert!(!w.shell(false, 39 * S));
        assert!(w.shell(false, 40 * S));
    }

    #[test]
    fn watchdog_resets_when_shell_returns() {
        let mut w = Watchdog::new();
        w.shell(false, 0);
        assert!(w.shell(false, 10 * S));
        assert!(!w.shell(true, 12 * S));
        assert!(!w.shell(false, 100 * S));
        assert!(!w.shell(false, 109 * S));
        assert!(w.shell(false, 110 * S));
    }
}
