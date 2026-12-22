//! What `u` takes back and `U` puts again: the steps, and the states
//! they restore.

use std::collections::VecDeque;

use super::scope::MessageScope;

/// The message actions `u` can take back, oldest first, and the ones it
/// took back that `U` can put again.
#[derive(Default)]
pub(crate) struct UndoStack {
    steps: VecDeque<UndoStep>,
    /// Emptied by every new action: a redo replays a state, and after a
    /// new action that state is no longer the one `u` left behind.
    redone: VecDeque<UndoStep>,
    /// Set while the digit after `m f` is being answered. That recolor is
    /// the same gesture as the flag before it, so it keeps the state that
    /// gesture already recorded instead of stacking a second step the user
    /// would have to press `u` twice to get past.
    coalesce: bool,
}

impl UndoStack {
    /// Puts one step on the stack, dropping the oldest once the stack is
    /// as deep as it goes.
    pub(crate) fn push(&mut self, step: UndoStep) {
        self.redone.clear();
        bounded_push(&mut self.steps, step);
    }

    /// The newest step, taken off the stack.
    pub(crate) fn pop(&mut self) -> Option<UndoStep> {
        self.steps.pop_back()
    }

    /// Keeps the state an undo took the messages out of, for `U`.
    pub(crate) fn push_redo(&mut self, step: UndoStep) {
        bounded_push(&mut self.redone, step);
    }

    /// The newest undone step, taken off the redo stack.
    pub(crate) fn pop_redo(&mut self) -> Option<UndoStep> {
        self.redone.pop_back()
    }

    /// Keeps the state a redo took the messages out of, for `u`, without
    /// forgetting the other steps `U` can still put again.
    pub(crate) fn push_after_redo(&mut self, step: UndoStep) {
        bounded_push(&mut self.steps, step);
    }

    /// Makes the next action part of the gesture before it: it records
    /// no step of its own.
    pub(crate) fn coalesce_next(&mut self) {
        self.coalesce = true;
    }

    /// Whether the action now being recorded belongs to the step before
    /// it. Asking spends the answer.
    pub(crate) fn take_coalesce(&mut self) -> bool {
        std::mem::take(&mut self.coalesce)
    }
}

fn bounded_push(steps: &mut VecDeque<UndoStep>, step: UndoStep) {
    if steps.len() == UNDO_DEPTH {
        steps.pop_front();
    }
    steps.push_back(step);
}

/// How far back `u` can reach. Deep enough to walk out of a run of marks
/// made by mistake, shallow enough that the stack is a few hundred ids
/// rather than a second copy of the view.
pub(crate) const UNDO_DEPTH: usize = 32;

/// One message action: the state it took the messages out of, and the
/// view it was made in, which an undo returns to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct UndoStep {
    pub(crate) prior: Prior,
    pub(crate) place: Place,
}

/// Where an action was made: the list it was made in and the message the
/// selection is put back on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Place {
    pub(crate) scope: MessageScope,
    pub(crate) focus: i64,
}

/// The state a message action took the messages out of. Undoing replays
/// that state through the same mark worker the action went through, so an
/// undo is written, pushed and refreshed like any other mark.
///
/// Each variant groups the ids that shared a state, because the writes
/// underneath take one state for a set of messages: a mixed selection
/// costs one command per distinct state, not one per message.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Prior {
    /// Read and flag state, from the rows on screen at the time.
    Flags(Vec<PriorFlags>),
    /// The folder each message was stored in before it was moved, trashed
    /// or archived.
    Location(Vec<PriorLocation>),
    /// The manual tag edits each message carried.
    Tags(Vec<PriorTags>),
}

impl Prior {
    /// Every message the step restores.
    pub(crate) fn ids(&self) -> Vec<i64> {
        match self {
            Prior::Flags(groups) => groups.iter().flat_map(|group| group.ids.clone()).collect(),
            Prior::Location(groups) => groups.iter().flat_map(|group| group.ids.clone()).collect(),
            Prior::Tags(groups) => groups.iter().flat_map(|group| group.ids.clone()).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct FlagState {
    pub(crate) read: bool,
    pub(crate) flagged: bool,
    pub(crate) color: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PriorFlags {
    pub(crate) ids: Vec<i64>,
    pub(crate) state: FlagState,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PriorLocation {
    pub(crate) ids: Vec<i64>,
    pub(crate) account: String,
    pub(crate) folder: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PriorTags {
    pub(crate) ids: Vec<i64>,
    pub(crate) add: Vec<String>,
    pub(crate) remove: Vec<String>,
}

/// Collects `(id, state)` pairs into one group per distinct state, in the
/// order the states were first seen so an undo is reproducible.
pub(crate) fn group_by_state<S: Clone + PartialEq, T>(
    states: impl IntoIterator<Item = (i64, S)>,
    build: impl Fn(Vec<i64>, S) -> T,
) -> Vec<T> {
    let mut groups: Vec<(S, Vec<i64>)> = Vec::new();
    for (id, state) in states {
        match groups.iter_mut().find(|(seen, _)| *seen == state) {
            Some((_, ids)) => ids.push(id),
            None => groups.push((state, vec![id])),
        }
    }
    groups.into_iter().map(|(state, ids)| build(ids, state)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: i64) -> UndoStep {
        UndoStep {
            prior: Prior::Flags(vec![PriorFlags {
                ids: vec![id],
                state: FlagState { read: true, flagged: false, color: 0 },
            }]),
            place: Place { scope: MessageScope::Recent, focus: id },
        }
    }

    #[test]
    fn an_undone_action_costs_one_write_per_distinct_state() {
        // Messages that shared a state are restored together; the order is
        // the order the states were met, so the undo is reproducible.
        let states = vec![
            (7, "seen"),
            (3, "unseen"),
            (5, "seen"),
            (1, "flagged"),
            (2, "unseen"),
        ];
        let groups = group_by_state(states, |ids, state| (state, ids));
        assert_eq!(
            groups,
            vec![("seen", vec![7, 5]), ("unseen", vec![3, 2]), ("flagged", vec![1])]
        );
        assert!(group_by_state(Vec::<(i64, &str)>::new(), |ids, state| (state, ids)).is_empty());
    }

    #[test]
    fn the_undo_stack_forgets_its_oldest_step_rather_than_growing() {
        let mut stack = UndoStack::default();
        for id in 0..(UNDO_DEPTH as i64 + 5) {
            stack.push(step(id));
        }
        // The newest step is on top and the oldest five are gone.
        let taken: Vec<UndoStep> = std::iter::from_fn(|| stack.pop()).collect();
        assert_eq!(taken.len(), UNDO_DEPTH);
        assert_eq!(taken.first(), Some(&step(UNDO_DEPTH as i64 + 4)));
        assert_eq!(taken.last(), Some(&step(5)));
    }

    #[test]
    fn an_undone_step_can_be_redone_until_a_new_action_is_made() {
        let mut stack = UndoStack::default();
        stack.push(step(1));
        stack.push(step(2));
        let undone = stack.pop().unwrap();
        stack.push_redo(undone.clone());
        stack.push_redo(step(9));
        assert_eq!(stack.pop_redo(), Some(step(9)));
        // A redo leaves the other undone steps for the next `U`.
        stack.push_after_redo(step(3));
        assert_eq!(stack.pop(), Some(step(3)));
        assert_eq!(stack.pop_redo(), Some(undone));
        stack.push_redo(step(8));
        // A new action forgets them.
        stack.push(step(4));
        assert_eq!(stack.pop_redo(), None);
        assert_eq!(stack.pop(), Some(step(4)));
        assert_eq!(stack.pop(), Some(step(1)));
    }

    #[test]
    fn a_step_names_every_message_it_restores() {
        let prior = Prior::Location(vec![
            PriorLocation { ids: vec![4, 2], account: "a".into(), folder: "INBOX".into() },
            PriorLocation { ids: vec![7], account: "a".into(), folder: "Work".into() },
        ]);
        assert_eq!(prior.ids(), vec![4, 2, 7]);
    }
}
