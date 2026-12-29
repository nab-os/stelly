//! Prep's undo: the documents the open set was before each of the last
//! hundred edits, kept in the app per set while it runs. An edit made of
//! several, a swapped track's *place* and *remove*, is one step, and so is
//! a draft. Undoing sends the document kept as a whole, `SetEdit::Replace`,
//! against the set's revision now, so it is one more edit to the server and
//! a set changed elsewhere meanwhile is refused and reloaded as any edit
//! is. A set changed elsewhere forgets what it could undo: the documents
//! kept are from before that change, and restoring one would throw it away.

use super::{send, SetStore, CHANGED_ELSEWHERE};
use crate::backend::sets_client::Edited;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::sets::{SetDoc, SetEdit};

/// How many edits Prep can undo.
pub const UNDO_STEPS: usize = 100;

/// The documents a set was before its last edits, the newest last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrepUndo {
    stack: Vec<SetDoc>,
    /// The revision of the set as Prep last showed it.
    revision: Option<u64>,
}

impl PrepUndo {
    /// Notes the revision Prep shows the set at; read again at another
    /// one, the set changed elsewhere meanwhile and everything is
    /// forgotten.
    pub fn read_at(&mut self, revision: u64) {
        if self.revision.is_some_and(|seen| seen != revision) {
            self.forget();
        }
        self.shown_at(revision);
    }

    /// Notes the revision of the set as Prep's own edit or draft left it.
    pub fn shown_at(&mut self, revision: u64) {
        self.revision = Some(revision);
    }

    /// Keeps the document as it was before an edit, the oldest going past
    /// `UNDO_STEPS`.
    pub fn push(&mut self, doc: SetDoc) {
        self.stack.push(doc);
        let over = self.stack.len().saturating_sub(UNDO_STEPS);
        self.stack.drain(..over);
    }

    pub fn pop(&mut self) -> Option<SetDoc> {
        self.stack.pop()
    }

    /// Forgets everything, for a set changed elsewhere.
    pub fn forget(&mut self) {
        self.stack.clear();
    }

    pub fn len(&self) -> usize {
        self.stack.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }
}

/// Each set's undo, by its id.
pub static UNDO: GlobalSignal<HashMap<i64, PrepUndo>> = Signal::global(HashMap::new);

/// What an edit or an undo left: the set as it is now, and what to say,
/// when anything.
pub type Outcome = (SetDoc, Option<String>);

/// Makes `edits` to `doc` one after the other as one undo step. A refusal
/// because the set changed elsewhere stops there, with the set as it is
/// now, saying so; any other failure stops there too, with the set as far
/// as the edits got.
pub async fn edit_with_undo<S: SetStore>(store: &S, undo: &mut PrepUndo, doc: &SetDoc, edits: Vec<SetEdit>) -> Outcome {
    let mut now = doc.clone();
    let mut made = false;
    for edit in edits {
        match send(store, &now, edit).await {
            Ok((edited, None)) => {
                if !made {
                    undo.push(doc.clone());
                    made = true;
                }
                now = edited;
            }
            Ok((current, Some(said))) => {
                undo.forget();
                return (current, Some(said.to_string()));
            }
            Err(err) => return (now, Some(crate::ui::generate::failure(&err))),
        }
    }
    (now, None)
}

/// Undoes the last edit to `doc`: the document before it, sent whole at
/// `doc`'s revision. `None` when there is nothing to undo.
pub async fn undo_last<S: SetStore>(store: &S, undo: &mut PrepUndo, doc: &SetDoc) -> Option<Outcome> {
    let before = undo.pop()?;
    Some(match store.edit(doc.id, doc.revision, &SetEdit::Replace { doc: Box::new(before.clone()), whole: true }).await {
        Ok(Edited::Done(now)) => (now, None),
        Ok(Edited::Stale(now)) => {
            undo.forget();
            (now, Some(CHANGED_ELSEWHERE.to_string()))
        }
        Err(err) => {
            undo.push(before);
            (doc.clone(), Some(crate::ui::generate::failure(&err)))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{set, Fake};
    use super::*;
    use stelly_core::sets::SetTrack;

    #[tokio::test]
    async fn undo_keeps_a_hundred_and_restores_the_document() {
        let mut doc = set();
        doc.tracks = (1..=110).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
        let store = Fake::new(doc.clone());
        let mut undo = PrepUndo::default();
        let first = doc.clone();
        // A hundred and five edits, each a step: only the last hundred are kept.
        assert_eq!(UNDO_STEPS, 100);
        for id in 1..=105 {
            doc = edit_with_undo(&store, &mut undo, &doc, vec![SetEdit::Remove { track: id }]).await.0;
        }
        assert_eq!(undo.len(), UNDO_STEPS);
        assert_eq!(doc.tracks.len(), 5);
        // A swap is two edits and one step.
        let before_swap = doc.clone();
        let (swapped, said) =
            edit_with_undo(&store, &mut undo, &doc, vec![SetEdit::Place { track: 99, at: 0, stellys: false }, SetEdit::Remove { track: 106 }]).await;
        assert_eq!(said, None);
        assert_eq!(swapped.tracks[0].id, 99);
        assert_eq!(undo.len(), UNDO_STEPS);
        // Undo sends the whole document before, at the revision now.
        let (back, said) = undo_last(&store, &mut undo, &swapped).await.unwrap();
        assert_eq!(said, None);
        assert_eq!(back.tracks, before_swap.tracks);
        assert_eq!(back.revision, swapped.revision + 1);
        assert_eq!(store.edits.borrow().last(), Some(&SetEdit::Replace { doc: Box::new(before_swap), whole: true }));
        // Undone to the oldest kept, a hundred and one steps back being too far:
        // the six removed first are not back.
        let mut doc = back;
        while let Some((undone, _)) = undo_last(&store, &mut undo, &doc).await {
            doc = undone;
        }
        assert_eq!(doc.tracks.len(), first.tracks.len() - 6);
        assert_eq!(doc.tracks[0].id, 7);
        assert!(undo.is_empty());
    }

    #[test]
    fn a_set_read_again_changed_forgets() {
        let mut undo = PrepUndo::default();
        undo.read_at(5);
        undo.push(set());
        undo.shown_at(6);
        undo.read_at(6);
        assert_eq!(undo.len(), 1, "as Prep left it");
        undo.read_at(9);
        assert!(undo.is_empty(), "changed elsewhere");
    }

    #[tokio::test]
    async fn an_undo_refused_reloads_and_forgets() {
        let doc = set();
        let store = Fake::new(doc.clone());
        let mut undo = PrepUndo::default();
        let edited = edit_with_undo(&store, &mut undo, &doc, vec![SetEdit::Rename { name: "Sunday".into() }]).await.0;
        store.doc.borrow_mut().revision += 3;
        let (now, said) = undo_last(&store, &mut undo, &edited).await.unwrap();
        assert_eq!(said.as_deref(), Some(CHANGED_ELSEWHERE));
        assert_eq!(now.revision, edited.revision + 3);
        assert!(undo.is_empty());
    }
}
