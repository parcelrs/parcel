//! Tracks edits independently of asynchronous saves.
#[derive(Default)]
pub struct SaveState {
    pub revision: u64,
    saved: u64,
    in_flight: Option<u64>,
    queued: bool,
}

impl SaveState {
    pub fn edit(&mut self) { self.revision += 1; }
    pub fn dirty(&self) -> bool { self.revision != self.saved }
    pub fn saving(&self) -> bool { self.in_flight.is_some() }
    pub fn begin(&mut self) -> Option<u64> {
        if self.saving() { self.queued = true; return None; }
        self.in_flight = Some(self.revision);
        Some(self.revision)
    }
    pub fn finish(&mut self, revision: u64, success: bool) -> bool {
        if self.in_flight != Some(revision) { return false; }
        self.in_flight = None;
        if success { self.saved = revision; }
        let again = success && self.queued && self.dirty();
        self.queued = false;
        again
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edits_during_a_save_remain_dirty_and_saves_are_serialized() {
        let mut s = SaveState::default();
        s.edit(); let first = s.begin().unwrap();
        s.edit(); assert_eq!(s.begin(), None);
        assert!(s.finish(first, true)); assert!(s.dirty());
        let second = s.begin().unwrap();
        assert!(!s.finish(first, true)); assert!(s.saving());
        assert!(!s.finish(second, true)); assert!(!s.dirty());
    }
    #[test]
    fn failed_saves_keep_changes_and_do_not_loop() {
        let mut s = SaveState::default(); s.edit();
        let revision = s.begin().unwrap(); s.begin();
        assert!(!s.finish(revision, false)); assert!(s.dirty()); assert!(!s.saving());
        let retry = s.begin().unwrap(); s.finish(retry, true); assert!(!s.dirty());
    }
}
