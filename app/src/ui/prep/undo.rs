//! Prep's undo: the documents the open set was before each of the last
//! hundred edits, kept in the app per set while it runs. An edit made of
//! several, a swapped track's *place* and *remove*, is one step, and so is
//! a draft. Undoing sends the document kept as a whole, `SetEdit::Replace`,
//! against the set's revision now, so it is one more edit to the server and
//! a set changed elsewhere meanwhile is refused and reloaded as any edit
//! is. A set changed elsewhere forgets what it could undo: the documents
//! kept are from before that change, and restoring one would throw it away.

use super::{failure, gap_since, send, SetStore, CHANGED_ELSEWHERE};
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
    let moved = moved_by(&edits);
    let mut made = Made::from(doc);
    made.makes(store, edits).await;
    made.kept(undo, doc, &moved, "Your last change")
}

/// Edits of one step as they are made: the set they were asked of as they alone
/// left it, the set as it is, which differs once it was changed elsewhere, and
/// why they stopped.
pub struct Made {
    own: SetDoc,
    pub now: SetDoc,
    pub said: Option<String>,
}

impl Made {
    pub fn from(doc: &SetDoc) -> Self {
        Made { own: doc.clone(), now: doc.clone(), said: None }
    }

    pub async fn makes<S: SetStore>(&mut self, store: &S, edits: Vec<SetEdit>) {
        for edit in edits {
            match send(store, &self.now, edit).await {
                Ok((edited, None)) => {
                    self.own = edited.clone();
                    self.now = edited;
                }
                Ok((current, Some(_))) => return self.changed_elsewhere(current),
                Err(err) => {
                    self.said = Some(failure(&err));
                    return;
                }
            }
        }
    }

    pub fn changed_elsewhere(&mut self, current: SetDoc) {
        self.now = current;
        self.said = Some(CHANGED_ELSEWHERE.into());
    }

    /// Whether any was made to `doc`.
    pub fn any(&self, doc: &SetDoc) -> bool {
        self.own.revision != doc.revision
    }

    /// Keeps what was made to `doc`, by `what`, as one step of `undo`; `moved`
    /// are the tracks it put elsewhere.
    pub fn kept(self, undo: &mut PrepUndo, doc: &SetDoc, moved: &[i64], what: &str) -> Outcome {
        let any = self.any(doc);
        let elsewhere = self.said.as_deref() == Some(CHANGED_ELSEWHERE);
        if elsewhere {
            undo.forget();
        }
        if any {
            undo.push(if elsewhere { put_back(doc, &self.own, &self.now, moved) } else { doc.clone() });
        }
        let said = match self.said {
            Some(why) if any => {
                let why = if elsewhere { ELSEWHERE } else { &why };
                Some(format!("{what}{HALFWAY}, and Undo takes it back. {why}"))
            }
            said => said,
        };
        (self.now, said)
    }
}

/// Why such a step stopped, when that is why.
const ELSEWHERE: &str = "The set was changed on another device.";

/// Keeps one step that takes back all that made `own` out of `start`, several
/// steps cut short by an edit from elsewhere, which forgot them: `now` is the
/// set since, `moved` the tracks they put elsewhere, and `said` why they
/// stopped.
pub fn cut_short(undo: &mut PrepUndo, start: &SetDoc, own: &SetDoc, now: &SetDoc, moved: &[i64], said: &str) {
    let elsewhere = said == CHANGED_ELSEWHERE || said.ends_with(ELSEWHERE);
    if elsewhere && own.revision != start.revision {
        // What the last one did before it stopped halfway is taken back in the
        // step it kept.
        let now = undo.pop().unwrap_or_else(|| now.clone());
        undo.forget();
        undo.push(put_back(start, own, &now, moved));
    }
}

/// The tracks `edits` put elsewhere.
pub fn moved_by(edits: &[SetEdit]) -> Vec<i64> {
    let moved = |edit: &SetEdit| match edit {
        SetEdit::Place { track, .. } | SetEdit::Move { track, .. } => Some(*track),
        _ => None,
    };
    edits.iter().filter_map(moved).collect()
}

/// In what is said of a step of which only some edits were made.
pub const HALFWAY: &str = " stopped halfway";

/// `now` without what made `own` out of `before`, the rest of it kept: what a
/// step cut short by an edit from elsewhere is undone to. `moved` are the
/// tracks the step put elsewhere.
fn put_back(before: &SetDoc, own: &SetDoc, now: &SetDoc, moved: &[i64]) -> SetDoc {
    let mut back = now.clone();
    let asked = |doc: &SetDoc, id: i64| doc.crate_tracks.iter().find(|entry| entry.track == id).cloned();
    for &id in moved.iter().filter(|&&id| asked(now, id) == asked(own, id)) {
        match (asked(before, id), back.crate_tracks.iter().position(|entry| entry.track == id)) {
            (Some(entry), Some(at)) => back.crate_tracks[at] = entry,
            (None, Some(at)) => drop(back.crate_tracks.remove(at)),
            _ => {}
        }
    }
    for id in own.tracks.iter().map(|row| row.id).filter(|id| before.row_of(*id).is_none() || moved.contains(id)) {
        // Refused for one taken out elsewhere already.
        let _ = back.apply(SetEdit::Remove { track: id });
    }
    for (at, row) in before.tracks.iter().enumerate() {
        // One of these gone from `now` was taken out elsewhere, and stays out.
        let ours = own.row_of(row.id).is_none() || (moved.contains(&row.id) && now.row_of(row.id).is_some());
        if ours && back.row_of(row.id).is_none() {
            let to = gap_since(before, &back, at);
            let _ = back.apply(SetEdit::Place { track: row.id, at: to, stellys: true });
            back.tracks[to] = row.clone();
            if let (Some(length), Some(was)) = (back.lengths.get_mut(to), before.lengths.get(at)) {
                *length = *was;
            }
        }
    }
    let ways = before.tracks.windows(2).filter_map(|pair| {
        let way = before.plan.ways.iter().find(|way| way.to == pair[1].id)?;
        Some((pair[0].id, way.clone()))
    });
    for (from, way) in ways {
        let beside = back.tracks.windows(2).any(|pair| (pair[0].id, pair[1].id) == (from, way.to));
        if beside && !back.plan.ways.iter().any(|held| held.to == way.to) {
            back.set_way(way);
        }
    }
    back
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
            (doc.clone(), Some(failure(&err)))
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
