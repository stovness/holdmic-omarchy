//! Pure push-to-talk policy.
//!
//! Which microphones are live is a function of the enabled switch, the set of
//! held shortcuts and each shortcut's microphone selection. Release delays are
//! tracked per source, so letting go of one shortcut does not cut a microphone
//! that another held shortcut still needs.

use std::collections::{HashMap, HashSet};

use crate::config::Bind;

/// Default hold-off after the key is released, in milliseconds.
pub const DEFAULT_RELEASE_DELAY_MS: u32 = 150;
/// Upper bound for the release delay.
pub const MAX_RELEASE_DELAY_MS: u32 = 1000;

/// True when the source should be live right now.
///
/// A source is live while push-to-talk is off, or while any held shortcut
/// covers it.
pub fn source_is_live(
    enabled: bool,
    held: &HashSet<String>,
    binds: &[Bind],
    source: &str,
) -> bool {
    if !enabled {
        return true;
    }
    binds
        .iter()
        .any(|bind| held.contains(&bind.id) && bind.mics.covers(source))
}

/// Per-source release deadlines.
#[derive(Debug, Default, Clone)]
pub struct ReleaseTimers {
    deadlines: HashMap<String, u64>,
}

impl ReleaseTimers {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mute this source at `at_ms` unless something holds it again first.
    pub fn schedule(&mut self, source: &str, at_ms: u64) {
        self.deadlines.insert(source.to_string(), at_ms);
    }

    pub fn cancel(&mut self, source: &str) {
        self.deadlines.remove(source);
    }

    pub fn has(&self, source: &str) -> bool {
        self.deadlines.contains_key(source)
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.deadlines.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.deadlines.len()
    }

    /// Earliest pending deadline, for the engine's timer.
    pub fn next_deadline(&self) -> Option<u64> {
        self.deadlines.values().copied().min()
    }

    /// Sources whose deadline has passed; they are removed from the timer.
    pub fn due(&mut self, now_ms: u64) -> Vec<String> {
        let due: Vec<String> = self
            .deadlines
            .iter()
            .filter(|(_, at)| **at <= now_ms)
            .map(|(source, _)| source.clone())
            .collect();
        for source in &due {
            self.deadlines.remove(source);
        }
        due
    }

    /// Forget sources that are gone from the server.
    pub fn retain(&mut self, keep: &HashSet<String>) {
        self.deadlines.retain(|source, _| keep.contains(source));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::MicSelection;

    fn bind(id: &str, mics: MicSelection) -> Bind {
        Bind {
            id: id.to_string(),
            mics,
            ..Bind::default()
        }
    }

    fn held(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn disabled_means_every_source_is_live() {
        let binds = vec![bind("b1", MicSelection::List(vec!["mic-a".into()]))];
        assert!(source_is_live(false, &held(&[]), &binds, "mic-a"));
        assert!(source_is_live(false, &held(&[]), &binds, "mic-b"));
    }

    #[test]
    fn all_mics_covers_every_source_while_held() {
        let binds = vec![bind("b1", MicSelection::All)];
        assert!(source_is_live(true, &held(&["b1"]), &binds, "mic-a"));
        assert!(source_is_live(true, &held(&["b1"]), &binds, "hushmic_source"));
        assert!(!source_is_live(true, &held(&[]), &binds, "mic-a"));
    }

    #[test]
    fn explicit_mics_cover_only_their_sources() {
        let binds = vec![bind("b1", MicSelection::List(vec!["mic-a".into()]))];
        assert!(source_is_live(true, &held(&["b1"]), &binds, "mic-a"));
        assert!(!source_is_live(true, &held(&["b1"]), &binds, "mic-b"));
    }

    #[test]
    fn any_held_bind_keeps_a_source_live() {
        let binds = vec![
            bind("b1", MicSelection::List(vec!["mic-a".into()])),
            bind("b2", MicSelection::List(vec!["mic-a".into(), "mic-b".into()])),
        ];
        // b1 held: only mic-a.
        assert!(source_is_live(true, &held(&["b1"]), &binds, "mic-a"));
        assert!(!source_is_live(true, &held(&["b1"]), &binds, "mic-b"));
        // Both held: mic-a still live through either bind, mic-b through b2.
        assert!(source_is_live(true, &held(&["b1", "b2"]), &binds, "mic-a"));
        assert!(source_is_live(true, &held(&["b1", "b2"]), &binds, "mic-b"));
        // Only b2 held: both live.
        assert!(source_is_live(true, &held(&["b2"]), &binds, "mic-a"));
        assert!(source_is_live(true, &held(&["b2"]), &binds, "mic-b"));
    }

    #[test]
    fn timers_fire_once_and_cancel() {
        let mut timers = ReleaseTimers::new();
        assert!(timers.is_empty());
        timers.schedule("mic-a", 1_000);
        timers.schedule("mic-b", 1_200);
        assert!(timers.has("mic-a"));
        assert_eq!(timers.len(), 2);
        assert_eq!(timers.next_deadline(), Some(1_000));
        assert!(timers.due(999).is_empty());
        assert_eq!(timers.due(1_000), vec!["mic-a"]);
        assert!(!timers.has("mic-a"));
        assert!(timers.due(1_000).is_empty());
        assert_eq!(timers.due(1_500), vec!["mic-b"]);
        assert!(timers.is_empty());

        timers.schedule("mic-a", 2_000);
        timers.cancel("mic-a");
        assert!(!timers.has("mic-a"));
    }

    #[test]
    fn timers_are_pruned_to_existing_sources() {
        let mut timers = ReleaseTimers::new();
        timers.schedule("mic-a", 1_000);
        timers.schedule("mic-b", 1_000);
        timers.retain(&held(&["mic-a"]));
        assert!(timers.has("mic-a"));
        assert!(!timers.has("mic-b"));
    }
}
