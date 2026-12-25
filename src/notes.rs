//! Short messages from the launch path, for the status line.
//!
//! The steps that make a build runnable happen away from the interface - a thread, a spawn, a
//! wait for a port - and most of them report something worth saying: a crash fix that was
//! skipped, a service that had to be started, a file that was supplied from another build.
//! None of it is an error, so none of it can be returned from a function whose failure the
//! interface already handles.
//!
//! So they are parked here and drained into the status line, which is the one place a message
//! can be read.

use std::sync::Mutex;

/// How many messages are kept.
///
/// Three is what the status line can usefully show, and a longer tail is history rather than
/// news: everything here describes the launch that has just happened.
const KEEP: usize = 3;

/// The messages waiting to be shown.
///
/// A [`Store`] behind a mutex rather than a bare `Vec`, so the list's own behaviour can be
/// tested without every test in the program contending for the same allocation. The sharing is
/// the part that cannot be avoided - there is one interface - but it does not have to be the
/// part that is under test.
static MESSAGES: Mutex<Store> = Mutex::new(Store::new());

/// The waiting messages.
struct Store {
    entries: Vec<String>,
}

impl Store {
    const fn new() -> Self {
        Self { entries: Vec::new() }
    }

    /// Records a message, and returns whether there was anything to record.
    ///
    /// An empty message is refused rather than stored. It is a formatting slip rather than
    /// information, and storing it would blank the status line - which is the one place these
    /// are read, and the last place to spend it on nothing.
    fn push(&mut self, message: String) -> bool {
        let message = collapse(&message);
        if message.is_empty() {
            return false;
        }
        self.entries.push(message);
        // Trimmed from the front, so the newest is always last and the list cannot grow without
        // bound across a long session of repeated launches.
        if self.entries.len() > KEEP {
            let excess = self.entries.len() - KEEP;
            self.entries.drain(..excess);
        }
        true
    }

    /// Takes everything recorded so far, leaving the store empty.
    ///
    /// Drained rather than read, so the next launch's messages do not sit underneath this
    /// one's in the same line. A caller that only wants to look may not; this is for the one
    /// that is about to overwrite the status.
    fn take(&mut self) -> Vec<String> {
        std::mem::take(&mut self.entries)
    }
}

/// Records a message to show in the interface.
pub fn note(message: impl Into<String>) {
    let message = message.into();
    crate::applog::info("status", &message);
    if let Ok(mut store) = MESSAGES.lock() {
        store.push(message);
    }
}

/// Takes everything recorded so far, leaving nothing behind.
pub fn take() -> Vec<String> {
    MESSAGES.lock().map(|mut s| s.take()).unwrap_or_default()
}

/// One message per line, on one line.
///
/// The status line is a single line, so a message carrying newlines would push whatever the
/// interface had drawn next to it off the end. Collapsed to the first line rather than
/// truncated, because the part that matters in a multi-line message is the first one and the
/// rest is detail.
fn collapse(message: &str) -> String {
    let line = message.lines().next().unwrap_or("").trim();
    line.chars().take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::new()
    }

    #[test]
    fn a_message_is_kept() {
        let mut s = store();
        assert!(s.push("services are up on port 8443".into()));
        assert_eq!(s.take(), vec!["services are up on port 8443".to_string()]);
    }

    /// Drained, not read: the same message must not appear on the next launch's status line.
    #[test]
    fn taking_empties_the_store() {
        let mut s = store();
        s.push("one".into());
        assert_eq!(s.take().len(), 1);
        assert!(s.take().is_empty(), "the store was not emptied");
    }

    #[test]
    fn only_the_newest_survives() {
        let mut s = store();
        for word in ["one", "two", "three", "four"] {
            s.push(word.into());
        }
        // The oldest is dropped, not the newest: the most recent messages are the ones that
        // explain what just happened. Four in, three out - the limit is three, not four.
        assert_eq!(
            s.take(),
            vec!["two".to_string(), "three".to_string(), "four".to_string()]
        );
    }

    /// A message exactly on the limit is kept, so the common case is not quietly shortened.
    #[test]
    fn a_message_exactly_on_the_limit_is_kept() {
        let mut s = store();
        for word in ["one", "two", "three"] {
            s.push(word.into());
        }
        assert_eq!(s.take().len(), KEEP);
    }

    /// The status line is one line, so a message must not be able to break it.
    #[test]
    fn a_multi_line_message_becomes_one() {
        let mut s = store();
        s.push("first line\nsecond line\nthird".into());
        assert_eq!(s.take(), vec!["first line".to_string()]);
    }

    #[test]
    fn a_very_long_message_is_cut_rather_than_pushed_off_the_line() {
        let mut s = store();
        s.push("x".repeat(400).into());
        assert_eq!(s.take()[0].chars().count(), 160);
    }

    /// An empty message is a formatting slip, and it would blank the status line - the one
    /// place these are read, and the last place to spend it on nothing.
    #[test]
    fn an_empty_message_is_dropped() {
        let mut s = store();
        assert!(!s.push("   \n  ".into()), "an empty message was accepted");
        assert!(s.take().is_empty());
    }

    /// Dropping the empty one must not have dropped a real one either.
    #[test]
    fn an_empty_message_does_not_displace_a_real_one() {
        let mut s = store();
        s.push("real".into());
        s.push("  ".into());
        assert_eq!(s.take(), vec!["real".to_string()]);
    }

    /// The global store is shared by the whole program, so this checks the plumbing rather
    /// than the list logic - that a note put in comes back out through the public functions.
    #[test]
    fn the_public_functions_round_trip() {
        let _ = take(); // start from a known state, whatever ran before
        note("round trip");
        assert!(take().iter().any(|m| m == "round trip"));
    }
}
