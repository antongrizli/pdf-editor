//! Byte-bounded snapshot undo stack (pure; no PDFium).

use std::collections::VecDeque;

/// Default total undo+redo memory budget.
pub const DEFAULT_UNDO_BUDGET_BYTES: usize = 256 * 1024 * 1024;

/// A serialized document state plus its opaque state counter.
pub(crate) struct Snapshot {
    pub bytes: Vec<u8>,
    pub state: u64,
}

pub(crate) struct UndoStack {
    undo: VecDeque<Snapshot>,
    redo: Vec<Snapshot>,
    budget_bytes: usize,
    total: usize,
}

impl UndoStack {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            budget_bytes,
            total: 0,
        }
    }

    /// Push the pre-edit snapshot; invalidates redo, then evicts.
    pub fn record(&mut self, before: Snapshot) {
        for s in self.redo.drain(..) {
            self.total -= s.bytes.len();
        }
        self.total += before.bytes.len();
        self.undo.push_back(before);
        self.evict();
    }

    /// Pops the newest undo entry, pushing `current` onto redo.
    pub fn undo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let prev = self.undo.pop_back()?;
        self.total += current.bytes.len();
        self.total -= prev.bytes.len();
        self.redo.push(current);
        self.evict();
        Some(prev)
    }

    /// Mirror of [`Self::undo`].
    pub fn redo(&mut self, current: Snapshot) -> Option<Snapshot> {
        let next = self.redo.pop()?;
        self.total += current.bytes.len();
        self.total -= next.bytes.len();
        self.undo.push_back(current);
        self.evict();
        Some(next)
    }

    /// The snapshot [`Self::undo`] would return, without changing anything.
    pub fn peek_undo(&self) -> Option<&Snapshot> {
        self.undo.back()
    }

    /// The snapshot [`Self::redo`] would return, without changing anything.
    pub fn peek_redo(&self) -> Option<&Snapshot> {
        self.redo.last()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.total
    }

    pub fn set_budget(&mut self, budget_bytes: usize) {
        self.budget_bytes = budget_bytes;
        self.evict();
    }

    fn evict(&mut self) {
        while self.total > self.budget_bytes && self.undo.len() > 1 {
            if let Some(old) = self.undo.pop_front() {
                self.total -= old.bytes.len();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(n: usize, state: u64) -> Snapshot {
        Snapshot {
            bytes: vec![0; n],
            state,
        }
    }

    #[test]
    fn undo_then_redo_round_trips() {
        let mut h = UndoStack::new(1 << 20);
        h.record(snap(4, 0));
        assert!(h.can_undo() && !h.can_redo());
        let prev = h.undo(snap(4, 1)).unwrap();
        assert_eq!(prev.state, 0);
        assert!(!h.can_undo() && h.can_redo());
        assert_eq!(h.redo(snap(4, 0)).unwrap().state, 1);
    }

    #[test]
    fn peek_matches_what_undo_and_redo_return() {
        let mut h = UndoStack::new(1 << 20);
        assert!(h.peek_undo().is_none() && h.peek_redo().is_none());
        h.record(snap(4, 0));
        h.record(snap(4, 1));
        assert_eq!(h.peek_undo().unwrap().state, 1);
        assert_eq!(h.undo(snap(4, 2)).unwrap().state, 1);
        assert_eq!(h.peek_redo().unwrap().state, 2);
        assert_eq!(h.redo(snap(4, 1)).unwrap().state, 2);
    }

    #[test]
    fn record_clears_redo() {
        let mut h = UndoStack::new(1 << 20);
        h.record(snap(4, 0));
        h.undo(snap(4, 1)).unwrap();
        assert!(h.can_redo());
        h.record(snap(4, 0));
        assert!(!h.can_redo());
    }

    #[test]
    fn empty_undo_returns_none_and_changes_nothing() {
        let mut h = UndoStack::new(10);
        assert!(h.undo(snap(4, 9)).is_none());
        assert!(!h.can_redo());
        assert_eq!(h.total_bytes(), 0);
    }

    #[test]
    fn budget_evicts_oldest_first() {
        let mut h = UndoStack::new(10);
        for s in 0..3 {
            h.record(snap(4, s));
        }
        assert_eq!(h.total_bytes(), 8);
        assert_eq!(h.undo(snap(4, 3)).unwrap().state, 2);
        assert_eq!(h.undo(snap(4, 2)).unwrap().state, 1);
        assert!(h.undo(snap(4, 1)).is_none());
    }

    #[test]
    fn single_oversize_snapshot_is_kept() {
        let mut h = UndoStack::new(1);
        h.record(snap(100, 0));
        assert!(h.can_undo());
    }

    #[test]
    fn shrinking_budget_evicts_now() {
        let mut h = UndoStack::new(100);
        for s in 0..3 {
            h.record(snap(4, s));
        }
        h.set_budget(4);
        assert_eq!(h.total_bytes(), 4);
        assert!(h.undo(snap(0, 3)).is_some());
        assert!(h.undo(snap(0, 2)).is_none());
    }
}
