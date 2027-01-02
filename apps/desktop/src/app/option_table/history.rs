//! A document owns one timeline. Workers prepare a change without taking
//! anything out of that timeline, including when an undo is cancelled.
use bineditor_tool_option_table::{Codec, Document, Error, Kind, Result, Table, edit::Edit};
use std::{collections::VecDeque, sync::Arc};

#[derive(Clone, Debug)]
pub(super) enum Action {
    Apply(Edit),
    Undo,
    Redo,
}

pub(super) struct History {
    entries: VecDeque<Arc<Delta>>,
    cursor: usize,
    latest: u64,
    revision: u64,
    generation: Arc<()>,
    checkpoint: Option<Arc<Table>>,
    matches_checkpoint: bool,
    used: usize,
    budget: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            cursor: 0,
            latest: 1,
            revision: 1,
            generation: Arc::new(()),
            checkpoint: None,
            matches_checkpoint: false,
            used: 0,
            budget: 64 << 20,
        }
    }
}

// The codec emits deterministic bytes. Keep only the replacement span for
// both directions, even if the edit changed several dependent collections.
struct Delta {
    from: u64,
    to: u64,
    start: usize,
    removed: Box<[u8]>,
    added: Box<[u8]>,
}

impl Delta {
    // Include reference counters and space for the deque slot and spare slots.
    const OVERHEAD: usize = size_of::<Self>() + 4 * size_of::<usize>();

    fn cost(&self) -> usize {
        Self::OVERHEAD + self.removed.len() + self.added.len()
    }

    fn replay(
        &self,
        mut bytes: Vec<u8>,
        undo: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Box<Table>> {
        let (old, new) = if undo {
            (&self.added, &self.removed)
        } else {
            (&self.removed, &self.added)
        };
        let range = self.start..self.start + old.len();
        if bytes.get(range.clone()) != Some(old) {
            return Err(Error::Invalid("history"));
        }
        bytes.splice(range, new.iter().copied());
        match Codec::default().read(&bytes, Kind::OptionTable, cancel)? {
            Document::Table(t) => Ok(t),
            _ => Err(Error::WrongKind),
        }
    }
}

enum Work {
    Apply(Edit, u64, u64),
    Replay(Arc<Delta>, bool),
}

pub(super) struct Command {
    generation: Arc<()>,
    checkpoint: Option<Arc<Table>>,
    work: Work,
    budget: usize,
    retained: usize,
    available: usize,
}

pub(super) struct Change {
    generation: Arc<()>,
    table: Box<Table>,
    matches_checkpoint: bool,
    movement: Movement,
}

enum Movement {
    Insert(Delta),
    Undo,
    Redo,
    Unchanged,
}

impl Command {
    pub(super) fn limit_shared(&mut self, retained: usize) {
        self.available = self.available.saturating_sub(retained);
    }
    pub(super) fn run(self, table: &Table, cancel: &dyn Fn() -> bool) -> Result<Change> {
        if cancel() {
            return Err(Error::Cancelled);
        }
        // Reserve the codec maxima before cloning. Estimate two models at
        // 96 bytes per node plus text, two encodings and a temporary delta.
        let codec = Codec::default();
        let work = 2 * 96 * codec.nodes + 6 * codec.bytes;
        // The working reserve already includes the candidate delta. Count
        // retained history, not fictitious unoccupied capacity. The full
        // history limit still applies to a committed delta and eviction.
        if self.retained.saturating_add(work) > self.available {
            return Err(Error::Limit("budget"));
        }
        let draft = Document::Table(Box::new(table.clone()));
        let old = codec.write(&draft, cancel)?;
        let (table, movement) = match self.work {
            Work::Apply(edit, from, to) => {
                let Document::Table(draft) = draft else {
                    unreachable!()
                };
                let (next, new) = edit.apply(draft, cancel)?;
                if old == new {
                    (next, Movement::Unchanged)
                } else {
                    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
                    let suffix = old[start..]
                        .iter()
                        .rev()
                        .zip(new[start..].iter().rev())
                        .take_while(|(a, b)| a == b)
                        .count();
                    let removed = &old[start..old.len() - suffix];
                    let added = &new[start..new.len() - suffix];
                    if Delta::OVERHEAD + removed.len() + added.len() > self.budget {
                        return Err(Error::Limit("history"));
                    }
                    let delta = Delta {
                        from,
                        to,
                        start,
                        removed: removed.into(),
                        added: added.into(),
                    };
                    (next, Movement::Insert(delta))
                }
            }
            Work::Replay(delta, undo) => {
                drop(draft);
                let next = delta.replay(old, undo, cancel)?;
                (next, if undo { Movement::Undo } else { Movement::Redo })
            }
        };
        if cancel() {
            return Err(Error::Cancelled);
        }
        Ok(Change {
            generation: self.generation,
            matches_checkpoint: self.checkpoint.as_deref() == Some(table.as_ref()),
            table,
            movement,
        })
    }
}

impl History {
    // Share one immutable snapshot within the reserved cache allowance
    // (96 bytes per node plus text). Compare on the worker, never per frame.
    pub(super) fn checkpoint(&mut self, table: Arc<Table>) {
        self.checkpoint = Some(table);
        self.matches_checkpoint = true;
        self.generation = Arc::new(());
    }

    pub(super) fn checkpoint_table(&self) -> Option<&Arc<Table>> {
        self.checkpoint.as_ref()
    }

    pub(super) fn matches_checkpoint(&self) -> bool {
        self.matches_checkpoint
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
    pub(super) fn can_undo(&self) -> bool {
        self.cursor != 0
    }
    pub(super) fn can_redo(&self) -> bool {
        self.cursor != self.entries.len()
    }

    pub(super) fn prepare(&self, action: Action) -> Option<Command> {
        let work = match action {
            Action::Apply(edit) => Work::Apply(edit, self.revision, self.latest.checked_add(1)?),
            Action::Undo => Work::Replay(self.entries[self.cursor.checked_sub(1)?].clone(), true),
            Action::Redo => Work::Replay(self.entries.get(self.cursor)?.clone(), false),
        };
        Some(Command {
            generation: self.generation.clone(),
            checkpoint: self.checkpoint.clone(),
            work,
            budget: self.budget,
            retained: self.used,
            // Keep room for caches and for validating and saving the draft.
            available: (256 - 32 - 64) << 20,
        })
    }

    pub(super) fn commit(&mut self, change: Change) -> Option<Box<Table>> {
        // Revision may return to a saved value. A worker ticket never does.
        if !Arc::ptr_eq(&change.generation, &self.generation) {
            return None;
        }
        match change.movement {
            Movement::Unchanged => return None,
            Movement::Undo => {
                self.cursor -= 1;
                self.revision = self.entries[self.cursor].from;
            }
            Movement::Redo => {
                self.revision = self.entries[self.cursor].to;
                self.cursor += 1;
            }
            Movement::Insert(delta) => {
                for stale in self.entries.drain(self.cursor..) {
                    self.used -= stale.cost();
                }
                while self.used + delta.cost() > self.budget {
                    self.used -= self.entries.pop_front().unwrap().cost();
                }
                self.used += delta.cost();
                self.latest = delta.to;
                self.revision = delta.to;
                self.entries.push_back(Arc::new(delta));
                self.cursor = self.entries.len();
            }
        }
        self.generation = Arc::new(());
        self.matches_checkpoint = change.matches_checkpoint;
        Some(change.table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bineditor_tool_option_table::{Baseline, Column, Key, SourceValue};

    fn rename(name: &str) -> Action {
        Action::Apply(Edit::TableName(name.into()))
    }

    fn step(h: &mut History, t: &mut Box<Table>, action: Action) {
        let change = h.prepare(action).unwrap().run(t, &|| false).unwrap();
        *t = h.commit(change).unwrap();
    }

    #[test]
    fn undo_restores_dependent_records_but_never_revives_old_work() {
        let Document::Table(mut t) = Codec::default()
            .read(
                include_bytes!(
                    "../../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json"
                ),
                Kind::OptionTable,
                &|| false,
            )
            .unwrap()
        else {
            panic!()
        };
        t.baselines.push(Baseline {
            target: "arc".into(),
            batch: "first".into(),
            column: Column::Name,
            value: SourceValue::Text("ARC_ROUTE".into()),
            key: Key {
                segments: t.features[0].segments.clone(),
                rule: None,
            },
        });
        let mut h = History::default();
        let original = t.clone();
        step(&mut h, &mut t, rename("北"));
        h.checkpoint(Arc::new(*t.clone()));
        let saved = h.revision();
        let late = h
            .prepare(rename("discarded"))
            .unwrap()
            .run(&t, &|| false)
            .unwrap();
        step(&mut h, &mut t, rename("南"));
        let before = t.clone();
        step(
            &mut h,
            &mut t,
            Action::Apply(Edit::RemoveFeature("arc".into())),
        );
        let removed = t.clone();
        assert!(t.reviews.is_empty() && t.evidence.is_empty() && t.baselines.is_empty());
        assert_eq!(t.removals.len(), 1);
        step(&mut h, &mut t, Action::Undo);
        assert_eq!(t, before);
        step(&mut h, &mut t, Action::Undo);
        assert_eq!(h.revision(), saved);
        assert!(h.matches_checkpoint());
        assert!(h.commit(late).is_none());
        assert_eq!(t.name, "北");
        step(&mut h, &mut t, Action::Undo);
        assert_eq!(t, original);
        assert!(!h.can_undo());
        for _ in 0..3 {
            step(&mut h, &mut t, Action::Redo);
        }
        assert_eq!(t, removed);
        assert!(!h.matches_checkpoint());
        let previous = h.revision();
        step(&mut h, &mut t, Action::Undo);
        step(&mut h, &mut t, rename("南站"));
        assert!(h.revision() > previous && !h.can_redo());
        step(&mut h, &mut t, rename("北"));
        assert!(h.revision() > previous && h.matches_checkpoint());
        step(
            &mut h,
            &mut t,
            Action::Apply(Edit::RemoveFeature("arc".into())),
        );
        assert_eq!(t.name, "北");
        assert!(!h.matches_checkpoint());
    }

    #[test]
    fn review_batch_is_one_revision_and_never_partially_published() {
        use bineditor_tool_option_table::{Candidate, review};
        let Document::Table(mut t) = Codec::default()
            .read(
                include_bytes!(
                    "../../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json"
                ),
                Kind::OptionTable,
                &|| false,
            )
            .unwrap()
        else {
            panic!()
        };
        let f = &mut t.features[0];
        f.width = Some(2);
        f.segments[0].source_bits = vec![4, 3];
        f.segments[0].target_bits = Some(vec![1, 0]);
        f.options[0].rule.bits = "01".into();
        let Some(Candidate::Option(c)) = &mut t.reviews[0].candidate else {
            panic!()
        };
        c.rule.bits = "00".into();
        let mut second = t.reviews[0].clone();
        second.id = "second".into();
        let Some(Candidate::Option(c)) = &mut second.candidate else {
            panic!()
        };
        c.id = "third".into();
        c.rule.bits = "10".into();
        t.reviews.push(second);
        t.validate(&|| false).unwrap();
        let original = t.clone();
        let decisions = t
            .reviews
            .iter()
            .map(|r| review::Resolution {
                id: r.id.clone(),
                outcome: review::Outcome::Adopt,
                sources: vec![],
            })
            .collect::<Vec<_>>();
        let action = Action::Apply(Edit::Review(decisions));
        let mut h = History::default();
        h.checkpoint(Arc::new(*t.clone()));
        let late = h
            .prepare(action.clone())
            .unwrap()
            .run(&t, &|| false)
            .unwrap();
        assert!(matches!(
            h.prepare(action.clone()).unwrap().run(&t, &|| true),
            Err(Error::Cancelled)
        ));
        let mut limited = h.prepare(action.clone()).unwrap();
        limited.budget = Delta::OVERHEAD;
        assert!(matches!(
            limited.run(&t, &|| false),
            Err(Error::Limit("history"))
        ));
        assert_eq!(t, original);
        assert!(!h.can_undo());
        step(&mut h, &mut t, action);
        let applied = t.clone();
        assert_eq!(applied.features[0].options.len(), 3);
        assert!(applied.reviews.is_empty());
        assert!(h.commit(late).is_none());
        step(&mut h, &mut t, Action::Undo);
        assert_eq!(t, original);
        assert!(!h.can_undo() && h.can_redo() && h.matches_checkpoint());
        step(&mut h, &mut t, Action::Redo);
        assert_eq!(t, applied);
    }

    #[test]
    fn shared_retained_bytes_leave_small_draft_editable_but_reject_exhaustion() {
        let mut h = History::default();
        let mut t = Box::new(Table::new("Original"));
        let mut cmd = h.prepare(rename("Revised")).unwrap();
        cmd.limit_shared(8 << 20);
        t = h.commit(cmd.run(&t, &|| false).unwrap()).unwrap();
        assert_eq!(t.name, "Revised");
        let revision = h.revision();
        let mut blocked = h.prepare(Action::Undo).unwrap();
        blocked.limit_shared(usize::MAX);
        assert!(matches!(
            blocked.run(&t, &|| false),
            Err(Error::Limit("budget"))
        ));
        assert_eq!(h.revision(), revision);
        assert!(h.can_undo());
        step(&mut h, &mut t, Action::Undo);
        assert_eq!(t.name, "Original");
    }

    #[test]
    fn one_byte_over_or_cancelled_keeps_both_sides_of_the_timeline() {
        let mut t = Box::new(Table::new("A"));
        let mut h = History {
            budget: 2 * (Delta::OVERHEAD + 2),
            ..History::default()
        };
        step(&mut h, &mut t, rename("B"));
        step(&mut h, &mut t, rename("C"));
        assert_eq!(h.used, h.budget);
        step(&mut h, &mut t, Action::Undo);
        let saved = h.revision();
        let oversized = rename(&"D".repeat(h.budget - Delta::OVERHEAD));
        assert!(matches!(
            h.prepare(oversized).unwrap().run(&t, &|| false),
            Err(Error::Limit("history"))
        ));
        assert!(matches!(
            h.prepare(Action::Redo).unwrap().run(&t, &|| true),
            Err(Error::Cancelled)
        ));
        let mut constrained = h.prepare(Action::Undo).unwrap();
        constrained.limit_shared(usize::MAX);
        assert!(matches!(
            constrained.run(&t, &|| false),
            Err(Error::Limit("budget"))
        ));
        let noop = h.prepare(rename("B")).unwrap().run(&t, &|| false).unwrap();
        assert!(h.commit(noop).is_none());
        assert_eq!(h.revision(), saved);
        assert!(h.can_undo() && h.can_redo());
        step(&mut h, &mut t, Action::Redo);
        assert_eq!(t.name, "C");
        step(&mut h, &mut t, rename("D"));
        step(&mut h, &mut t, Action::Undo);
        step(&mut h, &mut t, Action::Undo);
        assert!(!h.can_undo() && t.name == "B");
    }
}
