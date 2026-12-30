//! The open set's page, see `page`: its night on top, laid out against the
//! clock by `timeline`, and under it what is left to do, My tracks and Plan.
//! A set without a slot, a former saved mix, counts from 0:00 and has no
//! curve to draft to until it is given one.
//!
//! Prep edits the saved set, never what is playing: every change is one
//! `SetEdit` sent with the revision the set was read at, and a set changed
//! elsewhere meanwhile is reloaded rather than merged. Edits go one at a
//! time, each against the set as the one before left it, and each can be
//! undone, see `undo`. A draft is a job on the server, followed until it
//! is done. All of it goes through a `SetStore`, the server's sets in the
//! app and a fake in the tests.

mod crate_panel;
mod editor;
mod fixing;
pub mod layout;
mod left;
mod page;
mod place_sheet;
mod plan;
mod running;
mod timeline;
mod todo;
pub(crate) use timeline::{note_marks, Press, Timeline};
pub mod undo;

use super::dj_shape::briefs_of;
use super::player::Player;
use crate::api::{MixBrief, SetEditRequest, TrackMeta};
use crate::backend::sets_client::{DraftState, DraftStatus, Edited};
use crate::backend::{backend, Remote};
use anyhow::Result;
use dioxus::prelude::*;
use dioxus::core::spawn_forever;
use layout::{layout, Zoom};
use std::collections::HashMap;
use stelly_core::api::{FixAt, FixRequest, SetSummary};
use stelly_core::sets::{starts, Curve, SetDoc, SetEdit, Shape, Slot};
use undo::{edit_with_undo, undo_last, PrepUndo, UNDO};

pub use page::{Tab, TAB};
pub use place_sheet::{shut, Looked, LOOKED};

/// The open set, by its id: the one Prep shows, and every + in the app adds
/// to, see `working`. Kept from one start to the next.
pub static OPEN_SET: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// The set being built on the server, by name, and how far along, 0..1: for
/// the activity list, which is beside every screen, not only Prep's.
pub static BUILDING: GlobalSignal<Option<(String, f32)>> = Signal::global(|| None);

/// Counted up to have the timeline scrolled to what is looked at once it is
/// laid out; `REVEALED` is
/// the count last tried, so each ask is tried once, shown or not.
static REVEAL: GlobalSignal<u64> = Signal::global(|| 0);
static REVEALED: GlobalSignal<u64> = Signal::global(|| 0);

/// When a line last left To do. The next thing to do comes under the finger
/// that just pressed, with other buttons.
static LINE_LEFT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// How long after that a press on one of those is taken for the second of two
/// quick ones, and ignored.
const SETTLING: std::time::Duration = std::time::Duration::from_millis(400);

fn too_soon(left_at: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    left_at.is_some_and(|at| now.duration_since(at) < SETTLING)
}

/// Does what a button that comes under the finger does, see `LINE_LEFT`. Only
/// those: an edit is never dropped.
fn pressed(does: impl FnOnce()) {
    if !too_soon(*LINE_LEFT.lock().unwrap_or_else(|held| held.into_inner()), std::time::Instant::now()) {
        does();
    }
}

/// Whether a line of `was` is not in `now`.
fn line_left(was: &[left::ToCheck], now: &[left::ToCheck]) -> bool {
    was.iter().any(|item| !now.iter().any(|each| each.same(item)))
}

/// Notes that a line left To do.
fn note_line_left() {
    *LINE_LEFT.lock().unwrap_or_else(|held| held.into_inner()) = Some(std::time::Instant::now());
}

/// Has the timeline scrolled to what is looked at.
pub fn reveal() {
    *REVEAL.write() += 1;
}

/// Where to scroll the timeline to, what is looked at being at `x` when laid
/// out, with reveals `asked` and `tried` so far: only when one is asked
/// that was not tried.
fn to_reveal(x: Option<f32>, asked: u64, tried: u64) -> Option<f32> {
    x.filter(|_| asked != tried)
}

/// A transition to choose once a set is open, by the set and the track it
/// goes into.
static CHOOSE_ON_OPEN: GlobalSignal<Option<(i64, i64)>> = Signal::global(|| None);

/// Opens set `set` on the transition into `to`.
pub fn check_transition(set: i64, to: i64) {
    *TAB.write() = Some(Tab::Todo);
    *CHOOSE_ON_OPEN.write() = Some((set, to));
    if *OPEN_SET.peek() != Some(set) {
        *OPEN_SET.write() = Some(set);
    }
    // Open already, it is read again, which chooses it.
    *RELOAD.write() += 1;
}

/// A track dragged from a list and let go on a gap of the timeline: the
/// track, and the row it goes in before. Prep puts it there.
pub static DROPPED: GlobalSignal<Option<(i64, usize)>> = Signal::global(|| None);

/// Counted up when the open set was changed from elsewhere in the app, a
/// track's menu putting a track in its crate, to read it again.
pub static RELOAD: GlobalSignal<u64> = Signal::global(|| 0);

/// Has Prep read the set again if it is the one open.
pub fn reload_if_open(id: i64) {
    if *OPEN_SET.peek() == Some(id) {
        *RELOAD.write() += 1;
    }
}

/// Make `edit` to set `id`, which may be open or not, as Prep makes its own:
/// after those on their way, and undone there.
pub async fn edit_apart(id: i64, edit: SetEdit) -> Result<(), String> {
    let _saving = SAVING.lock().await;
    let doc = backend().set(id).await.map_err(|err| failure(&err))?;
    let mut undo = undo_of(id);
    undo.read_at(doc.revision);
    let (now, said) = edit_with_undo(backend(), &mut undo, &doc, vec![edit]).await;
    undo.shown_at(now.revision);
    keep_undo(id, undo);
    reload_if_open(id);
    said.map_or(Ok(()), Err)
}

/// Held while an edit is sent, so edits go one at a time, each against the
/// set as the one before left it.
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What Prep says when an edit was refused because the set had changed.
pub const CHANGED_ELSEWHERE: &str = "Changed on another device, so this is the new version.";

/// Said when what was chosen was worked out on the set before it changed.
const CHANGED_SINCE: &str = "The set has changed since. Look again and choose.";

/// `edits` when `now` is still the set, at the revision, they were worked out on.
fn made_on(on: (i64, u64), edits: Vec<SetEdit>, now: &SetDoc) -> Option<Vec<SetEdit>> {
    ((now.id, now.revision) == on).then_some(edits)
}

/// Why what was asked of a set failed, for a screen.
fn failure(err: &anyhow::Error) -> String {
    if crate::backend::is_not_found(err) {
        return "The set is deleted.".into();
    }
    super::generate::failure(err)
}

/// Whether what `edits` put in and take out of a set is so in `now`.
fn is_there(edits: &[SetEdit], now: &SetDoc) -> bool {
    edits.iter().all(|edit| match edit {
        SetEdit::Place { track, .. } => now.row_of(*track).is_some(),
        SetEdit::Remove { track } => now.row_of(*track).is_none(),
        _ => true,
    })
}

/// How often a running draft is asked how far it has got.
const DRAFT_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// The zooms offered: the whole night, an hour, and about twenty minutes.
const ZOOMS: [(Zoom, &str); 3] = [(Zoom::Night, "night"), (Zoom::Minutes(60), "1 h"), (Zoom::Minutes(20), "20 min")];

/// How often the open set's summary is asked again, besides on every edit.
const SUMMARY_POLL: std::time::Duration = std::time::Duration::from_secs(10);

/// The width the timeline lays out to until it has been measured.
const FIRST_WIDTH: f32 = 1000.0;

/// Where sets are read, edited and drafted.
#[allow(async_fn_in_trait)] // used generically, never boxed
pub trait SetStore {
    async fn load(&self, id: i64) -> Result<SetDoc>;
    async fn edit(&self, id: i64, revision: u64, edit: &SetEdit) -> Result<Edited>;
    /// Starts a draft of the set at `revision`; the set as it is now, not
    /// drafted, when that is older than the server's.
    async fn draft(&self, id: i64, revision: u64) -> Result<Option<SetDoc>>;
    async fn draft_status(&self, id: i64) -> Result<DraftStatus>;
    /// Stops the set's draft, if one runs.
    async fn stop_draft(&self, id: i64) -> Result<()>;
    /// Notes that the set was opened, which renders of sets nobody opens
    /// go before.
    async fn opened(&self, id: i64) -> Result<()>;
    /// What would fix a place of the set as it is at `revision`.
    async fn fixes(&self, id: i64, revision: u64, at: FixAt) -> Result<fixing::Answer>;
}

impl SetStore for Remote {
    async fn load(&self, id: i64) -> Result<SetDoc> {
        self.set(id).await
    }

    async fn edit(&self, id: i64, revision: u64, edit: &SetEdit) -> Result<Edited> {
        self.edit_set(id, &SetEditRequest { revision, edit: edit.clone() }).await
    }

    async fn draft(&self, id: i64, revision: u64) -> Result<Option<SetDoc>> {
        self.set_draft(id, revision).await
    }

    async fn draft_status(&self, id: i64) -> Result<DraftStatus> {
        self.set_draft_status(id).await
    }

    async fn stop_draft(&self, id: i64) -> Result<()> {
        self.set_draft_cancel(id).await
    }

    async fn opened(&self, id: i64) -> Result<()> {
        self.set_opened(id).await
    }

    async fn fixes(&self, id: i64, revision: u64, at: FixAt) -> Result<fixing::Answer> {
        Ok(match self.set_fixes(id, &FixRequest { revision, at }).await? {
            None => fixing::Answer::Unknown,
            Some(Err(now)) => fixing::Answer::Stale(Box::new(now)),
            Some(Ok(found)) => fixing::Answer::Found(found),
        })
    }
}

/// Opens set `id` in Prep: its document, and the server told it was
/// opened, which matters less than the set showing and is not waited on
/// for it.
pub async fn open_set<S: SetStore>(store: &S, id: i64) -> Result<SetDoc> {
    let (loaded, opened) = futures_util::future::join(store.load(id), store.opened(id)).await;
    if let Err(err) = opened {
        eprintln!("telling the server set {id} was opened: {err:#}");
    }
    loaded
}

/// What giving a set with no slot one sends: the slot, then the curve of
/// the shape chosen.
pub fn slot_edits(slot: Slot, shape: Shape) -> Vec<SetEdit> {
    vec![SetEdit::Slot { slot: Some(slot) }, SetEdit::Curve { curve: Some(Curve::preset(shape)) }]
}

/// Makes `edit` to `doc`: the set as it is now, and, when the edit was
/// refused because the set had changed meanwhile, what to say.
pub async fn send<S: SetStore>(store: &S, doc: &SetDoc, edit: SetEdit) -> Result<(SetDoc, Option<&'static str>)> {
    Ok(match store.edit(doc.id, doc.revision, &edit).await? {
        Edited::Done(doc) => (doc, None),
        Edited::Stale(doc) => (doc, Some(CHANGED_ELSEWHERE)),
    })
}

/// Whether the set has what a draft needs, a slot and a curve.
pub fn draftable(doc: &SetDoc) -> bool {
    doc.slot.is_some() && doc.curve.is_some()
}

/// Follows the set's draft until it ends, telling `progress` how far it
/// has got, and `told` what the server could not follow: the set as
/// drafted, or `None` when it was stopped.
pub async fn follow_draft<S: SetStore>(store: &S, id: i64, mut progress: impl FnMut(f32), mut told: impl FnMut(String)) -> Result<Option<SetDoc>> {
    loop {
        let status = store.draft_status(id).await?;
        match status.state {
            DraftState::Running => progress(status.progress),
            DraftState::Done => {
                if let Some(said) = status.said {
                    told(said);
                }
                return Ok(status.doc);
            }
            DraftState::Cancelled => return Ok(None),
            // Why, when the server says: a library it could not read, say.
            DraftState::Failed => match status.said {
                Some(why) => anyhow::bail!("the build failed: {why}"),
                None => anyhow::bail!("the build failed"),
            },
        }
        tokio::time::sleep(DRAFT_POLL).await;
    }
}

/// Stops set `id`'s draft: the draft followed then ends cancelled, and the
/// set is read again as it was, see `finish_draft`.
pub async fn stop_draft<S: SetStore>(store: &S, id: i64) -> Result<()> {
    store.stop_draft(id).await
}

/// A shape in words.
pub fn shape_words(shape: Shape) -> &'static str {
    match shape {
        Shape::WarmUp => "warm-up: low, slowly rising",
        Shape::PeakTime => "peak time: high all through",
        Shape::Closing => "closing: winding down",
        Shape::WarmUpPeakClose => "full night: warm-up → peak → close",
        Shape::Steady => "steady",
        Shape::BuildAllNight => "build all night",
        Shape::TwoPeaks => "two peaks",
    }
}

/// The shapes a curve starts from, in the order they are offered: the
/// slot's part of the night first, then the whole night's.
pub const SHAPES: [Shape; 7] =
    [Shape::WarmUp, Shape::PeakTime, Shape::Closing, Shape::WarmUpPeakClose, Shape::Steady, Shape::BuildAllNight, Shape::TwoPeaks];

/// The open set, what Prep says of it, how far its draft has got, and its
/// summary: shared by the parts of its page.
#[derive(Clone, Copy, PartialEq)]
pub struct Prepping {
    pub doc: Signal<Option<SetDoc>>,
    pub said: Signal<Option<String>>,
    /// The sets a draft is asked of and how far each is, 0..1, none while it
    /// waits its turn; read through `building`.
    drafting: Signal<HashMap<i64, Option<f32>>>,
    /// The open set's summary, as last asked of the server, with the
    /// revision of the set it was asked at; read through `summary_for`.
    pub summary: Signal<Option<(u64, SetSummary)>>,
    /// The last draft that ended with the set drafted, and what it changed.
    pub built: Signal<Option<running::Built>>,
    /// The last that failed.
    pub broke: Signal<Option<running::Broke>>,
    /// How far *Fix N for me* is, while it runs, and what the last came to.
    pub fixing: Signal<Option<fixing::Under>>,
    pub came: Signal<Option<fixing::Came>>,
    /// A track is on its way to another time.
    pub moving: Signal<bool>,
    /// Times typed in Plan but not saved yet, and the set they are for.
    typing: Signal<Option<(OfSet, Slot)>>,
}

/// The set a change was asked of: another may be open once it has its turn.
#[derive(Clone, Debug)]
struct OfSet {
    id: i64,
    name: String,
}

impl OfSet {
    fn of(doc: &SetDoc) -> Self {
        OfSet { id: doc.id, name: doc.name.clone() }
    }
}

/// The app's one `Prepping`, by another name than the page's: a night's player
/// has a timeline too, and tells by there being none that it edits no set.
#[derive(Clone, Copy)]
struct Kept(Prepping);

impl Prepping {
    /// The app's one: a build, a move or *Fix N for me* goes on after its page
    /// is left, and what it writes to must still be there.
    fn of_app() -> Self {
        if let Some(Kept(prepping)) = try_consume_context() {
            return prepping;
        }
        let prepping = Prepping {
            doc: Signal::new_in_scope(None, ScopeId::ROOT),
            said: Signal::new_in_scope(None, ScopeId::ROOT),
            drafting: Signal::new_in_scope(HashMap::new(), ScopeId::ROOT),
            summary: Signal::new_in_scope(None, ScopeId::ROOT),
            built: Signal::new_in_scope(None, ScopeId::ROOT),
            broke: Signal::new_in_scope(None, ScopeId::ROOT),
            fixing: Signal::new_in_scope(None, ScopeId::ROOT),
            came: Signal::new_in_scope(None, ScopeId::ROOT),
            moving: Signal::new_in_scope(false, ScopeId::ROOT),
            typing: Signal::new_in_scope(None, ScopeId::ROOT),
        };
        dioxus::core::provide_root_context(Kept(prepping));
        prepping
    }

    /// Its page opened again: read afresh, but for a set still worked on.
    fn opened(mut self) {
        let open = *OPEN_SET.peek();
        let working = self.fixing.peek().is_some() || open.is_some_and(|id| self.drafting.peek().contains_key(&id)) || *self.moving.peek();
        if working && self.doc.peek().as_ref().map(|doc| doc.id) == open {
            return;
        }
        // What was worked on ended meanwhile: what it came to is still to be read.
        if self.doc.peek().as_ref().map(|doc| doc.id) != open {
            self.left();
        }
        self.doc.set(None);
        self.summary.set(None);
    }

    /// Its page left, or another set opened: what was said there was read.
    fn left(mut self) {
        self.said.set(None);
        self.built.set(None);
        self.broke.set(None);
        self.came.set(None);
        shut();
    }
}

/// The summary `held` when it is of set `doc` as it is now, asked at its
/// revision: one asked before an edit, or of another set, is none, and the
/// set reads as being checked until its own is in. Readiness never lies.
pub fn summary_at(held: Option<&(u64, SetSummary)>, doc: &SetDoc) -> Option<SetSummary> {
    held.filter(|(revision, summary)| summary.id == doc.id && *revision == doc.revision).map(|(_, summary)| summary.clone())
}

/// What Prep holds of set `id`'s summary, for Live to say without asking
/// again: none when Prep does not hold set `id`, the `doc` it holds being
/// another or not in yet; else the summary of it as it is now, none while
/// it is being checked, see `summary_at`.
pub fn held_for(doc: Option<&SetDoc>, held: Option<&(u64, SetSummary)>, id: i64) -> Option<Option<SetSummary>> {
    let doc = doc.filter(|doc| doc.id == id)?;
    Some(summary_at(held, doc))
}

/// The open set's undo, taken out to be changed across an edit.
fn undo_of(id: i64) -> PrepUndo {
    UNDO.peek().get(&id).cloned().unwrap_or_default()
}

fn keep_undo(id: i64, undo: PrepUndo) {
    UNDO.write().insert(id, undo);
}

/// Notes the revision of the set as Prep shows it; `own` when Prep's own
/// edit or draft made it, else read, which forgets the undo of a set
/// changed elsewhere.
fn note_revision(doc: &SetDoc, own: bool) {
    let mut undo = undo_of(doc.id);
    if own {
        undo.shown_at(doc.revision);
    } else {
        undo.read_at(doc.revision);
    }
    keep_undo(doc.id, undo);
}

impl Prepping {
    /// Set `doc`'s summary, when the one in is of it as it is now, see
    /// `summary_at`.
    pub fn summary_for(&self, doc: &SetDoc) -> Option<SetSummary> {
        summary_at(self.summary.read().as_ref(), doc)
    }

    /// Set `doc`'s summary as last asked, maybe before its last edits: which of
    /// its tracks can't play is still so, and a list drawn without it would
    /// lose them for as long as it is asked again.
    pub fn last_summary(&self, doc: &SetDoc) -> Option<SetSummary> {
        self.summary.read().as_ref().filter(|(_, summary)| summary.id == doc.id).map(|(_, summary)| summary.clone())
    }

    /// Set `id`'s summary when Prep holds that set, see `held_for`.
    pub fn held(&self, id: i64) -> Option<Option<SetSummary>> {
        held_for(self.doc.read().as_ref(), self.summary.read().as_ref(), id)
    }

    /// Makes an edit to the open set, reloading it if it changed elsewhere.
    pub fn edit(self, edit: SetEdit) {
        self.edits(vec![edit]);
    }

    /// Makes edits to the open set one after the other as one undo step,
    /// reloading it if it changed elsewhere.
    /// Not the caller's own task: an edit often closes the very editor that
    /// asked for it, which would drop it unsaved.
    pub fn edits(self, edits: Vec<SetEdit>) {
        self.edits_then(edits, |_| {});
    }

    /// Makes `edits` as `edits` does, then `then` with the set as they left
    /// it, made or not, when it is still the one open.
    pub fn edits_then(self, edits: Vec<SetEdit>, then: impl FnOnce(&SetDoc) + 'static) {
        self.save(move |_| Some(edits), then);
    }

    /// Makes `edits`, worked out on `doc`, as `edits_then` does; none of them on
    /// that set changed since, nor on another, which they do not fit.
    pub fn edits_on(self, doc: &SetDoc, edits: Vec<SetEdit>, then: impl FnOnce(&SetDoc) + 'static) {
        self.save_of(OfSet::of(doc), self.worked_out_on(doc, edits), then);
    }

    /// `edits` while the set is still `doc`; none, said, once it has changed.
    fn worked_out_on(self, doc: &SetDoc, edits: Vec<SetEdit>) -> impl FnOnce(&SetDoc) -> Option<Vec<SetEdit>> {
        let (of, on) = (OfSet::of(doc), (doc.id, doc.revision));
        move |now| {
            // Pressed twice, it is there already.
            let there = is_there(&edits, now);
            let made = made_on(on, edits, now);
            if made.is_none() && !there {
                self.tell(&of, CHANGED_SINCE);
            }
            made
        }
    }

    /// Makes the edit `make` gives of the open set as it is when the edit is
    /// sent, after the ones before it are saved, so edits made quickly one
    /// after the other each keep the last; none when `make` gives none.
    pub fn edit_with(self, make: impl FnOnce(&SetDoc) -> Option<SetEdit> + 'static) {
        self.save(move |doc| make(doc).map(|edit| vec![edit]), |_| {});
    }

    /// Makes the edits `make` gives of the open set as it is once the edits
    /// before them are saved, as one undo step, then `then` as `edits_then`;
    /// nothing when `make` gives none.
    fn save(self, make: impl FnOnce(&SetDoc) -> Option<Vec<SetEdit>> + 'static, then: impl FnOnce(&SetDoc) + 'static) {
        let Some(of) = self.shown() else { return };
        self.save_of(of, make, then);
    }

    fn save_of(self, of: OfSet, make: impl FnOnce(&SetDoc) -> Option<Vec<SetEdit>> + 'static, then: impl FnOnce(&SetDoc) + 'static) {
        spawn_forever(self.saved(backend(), of, make, then));
    }

    /// Makes `edit` to the set `of` it was typed for, whatever is open by now.
    fn save_typed(self, of: OfSet, edit: SetEdit) {
        self.save_of(of, move |_| Some(vec![edit]), |_| {});
    }

    async fn saved<S: SetStore>(mut self, store: &S, of: OfSet, make: impl FnOnce(&SetDoc) -> Option<Vec<SetEdit>>, then: impl FnOnce(&SetDoc)) {
        let _saving = SAVING.lock().await;
        let Some(doc) = self.at_its_turn(store, &of).await else { return };
        let Some(edits) = make(&doc) else { return };
        let mut undo = undo_of(doc.id);
        let (now, said) = edit_with_undo(store, &mut undo, &doc, edits).await;
        keep_undo(doc.id, undo);
        let open = *OPEN_SET.peek() == Some(now.id);
        let shown = now.clone();
        self.settle(now, said);
        if open {
            then(&shown);
        }
    }

    /// Undoes the last edit to the open set.
    pub fn undo(self) {
        let Some(of) = self.shown() else { return };
        spawn_forever(self.undone(backend(), of));
    }

    async fn undone<S: SetStore>(mut self, store: &S, of: OfSet) {
        let _saving = SAVING.lock().await;
        let Some(doc) = self.at_its_turn(store, &of).await else { return };
        let mut undo = undo_of(doc.id);
        let undone = undo_last(store, &mut undo, &doc).await;
        keep_undo(doc.id, undo);
        if let Some((now, said)) = undone {
            self.settle(now, said);
        }
    }

    /// The set shown, which what is pressed now is about.
    fn shown(self) -> Option<OfSet> {
        self.doc.peek().as_ref().map(OfSet::of)
    }

    /// The set `of` as it is now that a change asked of it has its turn: the one
    /// shown, or, another opened meanwhile, read again. None, said, when it
    /// can't be.
    async fn at_its_turn<S: SetStore>(self, store: &S, of: &OfSet) -> Option<SetDoc> {
        if *OPEN_SET.peek() == Some(of.id) {
            if let Some(doc) = self.doc.peek().clone().filter(|doc| doc.id == of.id) {
                return Some(doc);
            }
        }
        match store.load(of.id).await {
            Ok(doc) => {
                note_revision(&doc, false);
                Some(doc)
            }
            Err(err) => {
                self.tell(of, &format!("Your last change was not made. {}", failure(&err)));
                None
            }
        }
    }

    /// Says `words` of the set `of`: under its head, or over the bar once
    /// another is open.
    fn tell(self, of: &OfSet, words: &str) {
        let mut said = self.said;
        if *OPEN_SET.peek() == Some(of.id) {
            said.set(Some(words.into()));
        } else {
            super::place::say_failed(format!("«{}»: {words}", of.name));
        }
    }

    /// Shows the set as an edit left it, when it is still the one open; else
    /// only why the edit was not made is said.
    fn settle(&mut self, doc: SetDoc, said: Option<String>) {
        note_revision(&doc, true);
        if *OPEN_SET.peek() == Some(doc.id) {
            self.doc.set(Some(doc));
            self.said.set(said);
        } else if let Some(said) = said {
            let words = match said {
                said if said == CHANGED_ELSEWHERE => "Your last change was not made: it had changed on another device.".into(),
                said if said.contains(undo::HALFWAY) => said,
                why => format!("Your last change was not made. {why}"),
            };
            self.tell(&OfSet::of(&doc), &words);
        }
    }

    /// Drafts the open set again once the changes under way are saved, and what
    /// is still typed in Plan, following the draft until it is done; the set
    /// before it is one undo step. Followed outside the page, which may be left
    /// while it runs.
    pub fn draft(self) {
        let Some(of) = self.shown() else { return };
        spawn_forever(self.drafted(backend(), of));
    }

    /// What is typed is taken at once, not when this is first polled: its form
    /// would save it too, after the build began, which stops it.
    fn drafted<S: SetStore>(mut self, store: &S, of: OfSet) -> impl std::future::Future<Output = ()> + '_ {
        let begins = !self.drafting.peek().contains_key(&of.id);
        let mut typed = None;
        if begins {
            self.drafting.write().insert(of.id, None);
            typed = self.typing.write().take_if(|(typed_for, _)| typed_for.id == of.id).map(|(_, slot)| slot);
        }
        async move {
            if begins {
                self.drafted_with(store, of, typed).await;
            }
        }
    }

    async fn drafted_with<S: SetStore>(mut self, store: &S, of: OfSet, typed: Option<Slot>) {
        if let Some(slot) = typed.clone() {
            self.saved(store, of.clone(), move |_| Some(vec![SetEdit::Slot { slot: Some(slot) }]), |_| {}).await;
        }
        let saving = SAVING.lock().await;
        // Cancelled while it waited, and maybe asked for again and begun.
        if self.drafting.peek().get(&of.id) != Some(&None) {
            return;
        }
        let Some(doc) = self.at_its_turn(store, &of).await else {
            self.drafting.write().remove(&of.id);
            return;
        };
        // The times were not saved, which is said: it would build on the old ones.
        if typed.is_some() && typed != doc.slot {
            self.drafting.write().remove(&of.id);
            return;
        }
        let started = store.draft(doc.id, doc.revision).await;
        // Cancelled while it was asked for: even with no answer it may run.
        if !self.drafting.peek().contains_key(&of.id) && !matches!(started, Ok(Some(_))) {
            if let Err(err) = store.stop_draft(doc.id).await {
                self.tell(&of, &failure(&err));
            }
            return;
        }
        if matches!(started, Ok(None)) {
            let mut undo = undo_of(doc.id);
            undo.push(doc.clone());
            keep_undo(doc.id, undo);
        }
        drop(saving);
        self.follow(store, doc, started).await;
    }

    /// Stops the open set's draft, if one runs or waits.
    pub fn stop_draft(mut self) {
        let Some(of) = self.shown() else { return };
        if self.drafting.peek().get(&of.id) == Some(&None) {
            self.drafting.write().remove(&of.id);
            return;
        }
        spawn_forever(async move {
            if let Err(err) = stop_draft(backend(), of.id).await {
                self.tell(&of, &failure(&err));
            }
        });
    }

    /// Says that the build of `before` failed: with the set while it is open,
    /// over the bar otherwise.
    fn build_failed(mut self, before: &SetDoc, err: &anyhow::Error) {
        let why = failure(err);
        let why = if why.starts_with("the build failed") { todo::capital(&why) } else { format!("The build failed. {why}") };
        if *OPEN_SET.peek() == Some(before.id) {
            self.broke.set(Some(running::Broke { id: before.id, revision: before.revision, why }));
        } else {
            self.tell(&OfSet::of(before), &why);
        }
    }

    /// How far the draft that runs of set `id` is, 0..1.
    pub fn building(self, id: i64) -> Option<f32> {
        self.drafting.read().get(&id).map(|done| done.unwrap_or(0.0))
    }

    /// Whether one runs of the set shown.
    pub fn is_building(self) -> bool {
        self.doc.read().as_ref().is_some_and(|doc| self.building(doc.id).is_some())
    }

    /// Follows the draft started of the set that was `before` it, or before
    /// the edit it drafts around; once drafted, notes what it changed.
    async fn follow<S: SetStore>(mut self, store: &S, before: SetDoc, started: Result<Option<SetDoc>>) {
        let id = before.id;
        match started {
            Err(err) => {
                self.drafting.write().remove(&id);
                self.build_failed(&before, &err);
                return;
            }
            // Changed elsewhere since: reloaded, as a stale edit is.
            Ok(Some(current)) => {
                self.drafting.write().remove(&id);
                let mut undo = undo_of(id);
                undo.forget();
                keep_undo(id, undo);
                self.settle(current, Some(CHANGED_ELSEWHERE.to_string()));
                return;
            }
            Ok(None) => {}
        }
        // Another set may be opened while it is built.
        let open = move || *OPEN_SET.peek() == Some(id);
        self.broke.set(None);
        self.drafting.write().insert(id, Some(0.0));
        let name = before.name.clone();
        *BUILDING.write() = Some((name.clone(), 0.0));
        let mut drafting = self.drafting;
        let mut said = self.said;
        let drafted = follow_draft(
            store,
            id,
            |done| {
                drafting.write().insert(id, Some(done));
                *BUILDING.write() = Some((name.clone(), done));
            },
            |words| {
                if open() {
                    said.set(Some(words));
                }
            },
        )
        .await;
        *BUILDING.write() = None;
        self.drafting.write().remove(&id);
        let built = matches!(drafted, Ok(Some(_)));
        let mut undo = undo_of(id);
        let drafted = finish_draft(store, id, drafted, &mut undo).await;
        keep_undo(id, undo);
        match drafted {
            Ok(Some(doc)) if *OPEN_SET.peek() == Some(doc.id) => {
                if built {
                    self.built.set(Some(running::Built { id, revision: doc.revision, changed: running::what_changed(&before, &doc) }));
                    // On to what is left to do.
                    if *TAB.peek() == Some(Tab::Plan) {
                        *TAB.write() = Some(Tab::Todo);
                    }
                }
                self.doc.set(Some(doc));
            }
            Ok(_) => {}
            Err(err) => self.build_failed(&before, &err),
        }
    }
}

/// The set as a draft left it: as drafted, Prep's own; or, a draft stopped
/// by a newer edit, here or elsewhere, read again as that edit made it,
/// which forgets the undo when the edit was not Prep's own.
pub async fn finish_draft<S: SetStore>(store: &S, id: i64, drafted: Result<Option<SetDoc>>, undo: &mut PrepUndo) -> Result<Option<SetDoc>> {
    match drafted? {
        Some(doc) => {
            undo.shown_at(doc.revision);
            Ok(Some(doc))
        }
        None => {
            let doc = store.load(id).await?;
            undo.read_at(doc.revision);
            Ok(Some(doc))
        }
    }
}

/// The edit a track let go on the gap before row `at` makes: put there, or,
/// one of the set's already, moved there, counting the gap as it is before
/// the row is taken out; `None` when it is dropped where it is.
pub fn drop_edit(doc: &SetDoc, track: i64, at: usize) -> Option<SetEdit> {
    match doc.tracks.iter().position(|row| row.id == track) {
        Some(from) if at == from || at == from + 1 => None,
        Some(from) if from < at => Some(SetEdit::Place { track, at: at - 1, stellys: false }),
        _ => Some(SetEdit::Place { track, at, stellys: false }),
    }
}

/// The gap of `now` that was the one before row `at` of `then`: after the track
/// that was before it, or before the one that was after.
fn gap_since(then: &SetDoc, now: &SetDoc, at: usize) -> usize {
    let before = then.tracks[..at.min(then.tracks.len())].iter().rev().enumerate().find_map(|(off, row)| Some((off, now.row_of(row.id)? + 1)));
    let after = then.tracks.iter().skip(at).enumerate().find_map(|(off, row)| Some((off, now.row_of(row.id)?)));
    match (before, after) {
        (Some((near, row)), Some((nearer, _))) if near <= nearer => row,
        (_, Some((_, row))) | (Some((_, row)), None) => row,
        (None, None) => now.tracks.len(),
    }
}

/// Set `id`'s summary: asked for on its own, or, from a server that does
/// not answer that, found among all the sets.
pub async fn summary_of(id: i64) -> Option<SetSummary> {
    match backend().set_summary(id).await {
        Ok(summary) => Some(summary),
        // Asked every `SUMMARY_POLL`, so an old server's refusal is not logged.
        Err(_) => backend().sets().await.ok()?.into_iter().find(|set| set.id == id),
    }
}

/// The open set, read whenever another is opened or it changed elsewhere,
/// and its summary, asked again on every edit and every `SUMMARY_POLL`.
/// Provided to the Set screen, so all its parts share it.
pub fn use_prepping() -> Prepping {
    let prepping = use_context_provider(|| {
        let prepping = Prepping::of_app();
        prepping.opened();
        prepping
    });
    use_drop(move || prepping.left());
    let Prepping { doc, .. } = prepping;
    // Read again once the server is back.
    let offline = use_context::<super::Space>().offline;
    let cut_off = use_memo(move || offline.read().is_some());
    // The summary told of an edit made on another device.
    let mut elsewhere = use_signal(|| false);
    use_effect(move || {
        let Some(id) = OPEN_SET() else {
            shut();
            return;
        };
        let _ = (RELOAD(), cut_off());
        let mut prepping = prepping;
        let again = prepping.doc.peek().is_some();
        // Nothing looked at in a set just opened, but what was asked for from elsewhere.
        let asked = CHOOSE_ON_OPEN.peek().filter(|(set, _)| *set == id).map(|(_, to)| to);
        *CHOOSE_ON_OPEN.write() = None;
        // Read again, it keeps what is looked at.
        let another = prepping.doc.peek().as_ref().map(|doc| doc.id) != Some(id);
        if another || asked.is_some() {
            *LOOKED.write() = asked.map(Looked::Between);
        }
        if asked.is_some() {
            reveal();
        }
        // Another set: its summary is not in yet.
        if another {
            prepping.summary.set(None);
        }
        spawn(async move {
            match open_set(backend(), id).await {
                // An edit made while it was read left it newer than this.
                Ok(loaded) if prepping.doc.peek().as_ref().is_some_and(|held| held.id == id && held.revision > loaded.revision) => {}
                Ok(loaded) if *OPEN_SET.peek() == Some(id) => {
                    note_revision(&loaded, false);
                    prepping.doc.set(Some(loaded));
                    let moved = std::mem::take(&mut *elsewhere.write());
                    if again {
                        prepping.said.set(moved.then(|| CHANGED_ELSEWHERE.into()));
                    }
                }
                Ok(_) => {}
                // Shown as last known, or as the copy kept here has it.
                Err(err) if crate::backend::is_unreachable(&err) && *OPEN_SET.peek() == Some(id) => {
                    if prepping.doc.peek().as_ref().is_some_and(|held| held.id == id) {
                        return;
                    }
                    match crate::offline::of(id) {
                        Some(kept) => prepping.doc.set(Some(kept.doc)),
                        None => prepping.said.set(Some(failure(&err))),
                    }
                }
                Err(err) => prepping.said.set(Some(failure(&err))),
            }
        });
    });
    // A track let go on a gap of the timeline goes in there.
    use_effect(move || {
        if let Some((track, at)) = DROPPED() {
            *DROPPED.write() = None;
            let Some(then) = prepping.doc.peek().clone() else { return };
            prepping.edit_with(move |now| drop_edit(now, track, gap_since(&then, now, at)));
        }
    });
    // The summary, asked again on every edit and every `SUMMARY_POLL`.
    let working = use_context::<crate::ui::working::WorkingSet>();
    let mut polled = use_signal(|| 0u64);
    use_future(move || async move {
        loop {
            tokio::time::sleep(SUMMARY_POLL).await;
            *polled.write() += 1;
        }
    });
    let shown = use_memo(move || doc.read().as_ref().map(|doc| (doc.id, doc.revision)));
    use_effect(move || {
        let _ = polled();
        let Some((id, revision)) = shown() else { return };
        let mut prepping = prepping;
        spawn(async move {
            let asked = summary_of(id).await;
            if *OPEN_SET.peek() == Some(id) {
                // An answer about a revision since edited is dropped: the
                // edit asks again.
                let current = prepping.doc.peek().as_ref().map(|doc| (doc.id, doc.revision)) == Some((id, revision));
                // Edited on another device: read again, unless an edit or a
                // build of this one is under way, which reads it itself.
                let moved = asked.as_ref().and_then(|asked| asked.revision).is_some_and(|now| now > revision);
                if current && moved && !prepping.drafting.peek().contains_key(&id) && SAVING.try_lock().is_ok() {
                    elsewhere.set(true);
                    *RELOAD.write() += 1;
                    return;
                }
                if let Some(asked) = asked.filter(|_| current) {
                    // The side bar's card says the same.
                    let mut card = working.summary;
                    card.set(Some(asked.clone()));
                    prepping.summary.set(Some((revision, asked)));
                }
            }
        });
    });
    // Kept while the set stays open, see `page::lands_on`.
    use_effect(move || {
        let open = OPEN_SET();
        if let Some(doc) = doc.read().as_ref().filter(|doc| Some(doc.id) == open && TAB().is_none()) {
            *TAB.write() = Some(page::lands_on(doc));
        }
    });
    prepping
}

/// The open set's page. Shown only with a set open, see `dj::DjScreen`.
#[component]
pub fn Prep() -> Element {
    let Prepping { doc, said, .. } = use_context::<Prepping>();
    let open = OPEN_SET();
    match doc() {
        Some(doc) if Some(doc.id) == open => rsx! { page::SetPage { doc } },
        _ => rsx! {
            div { class: "prep",
                if let Some(why) = said() {
                    p { class: "section-status error", "{why}" }
                    button {
                        onclick: move |_| {
                            let mut said = said;
                            said.set(None);
                            *RELOAD.write() += 1;
                        },
                        "Try again"
                    }
                } else {
                    div { class: "set-wait", role: "status", "aria-label": "Loading the set",
                        div { class: "set-wait-night", style: "height: {layout::HEIGHT}px" }
                        for line in 0..3 { div { key: "{line}", class: "set-wait-line" } }
                    }
                }
            }
        },
    }
}

/// What the open set's night is drawn from, see `use_night`.
pub(crate) struct NightData {
    /// The energy and key of the set's tracks and its crate's.
    pub briefs: Vec<MixBrief>,
    /// Their titles and artists, by track.
    pub titles: HashMap<i64, TrackMeta>,
    /// Their titles alone, as the timeline names its blocks.
    pub names: HashMap<i64, String>,
    /// Where each row starts, in seconds into the set.
    pub starts: Vec<f64>,
    pub laid: layout::Layout,
    pub zoom: Signal<Zoom>,
    /// The timeline's width, measured by `NightScroll`.
    pub width: Signal<f32>,
    /// The set's summary, when the one asked is this set's.
    pub summary: Option<SetSummary>,
    /// The tracks that can't be fetched to render, in row order.
    pub unplayable: Vec<i64>,
    /// Where the clock time is drawn, while the set is the one playing.
    pub now_x: Option<f32>,
}

/// Where set `doc`'s night, `laid` out, draws a line at the clock time
/// `now`, unix seconds: only while it is the set `playing` and the slot
/// holds `now`.
fn now_x_of(doc: &SetDoc, laid: &layout::Layout, now: Option<i64>, playing: bool) -> Option<f32> {
    let minute = doc.slot.as_ref().zip(now).and_then(|(slot, now)| slot.minute_now(now)).filter(|_| playing)?;
    Some(laid.x_at(f64::from(minute) * 60.0))
}

/// The open set `doc`'s night: its tracks' energy, key and titles, asked for,
/// when each starts, and the night laid out at the zoom chosen and the width
/// measured, on a floor at `plot_h`; with its summary, the tracks that can't play, and a line at the
/// clock time while it is the set playing.
pub(crate) fn use_night(doc: &SetDoc, plot_h: f32) -> NightData {
    // None in the player, which has no set open to ask about.
    let prepping = try_use_context::<Prepping>();
    let player = use_context::<Player>();
    // The clock, read now and every half minute after.
    let mut now = use_signal(|| None::<i64>);
    use_future(move || async move {
        loop {
            now.set(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|since| since.as_secs() as i64));
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    let zoom = use_signal(|| Zoom::Night);
    let width = use_signal(|| FIRST_WIDTH);

    let mut ids: Vec<i64> = doc.tracks.iter().map(|row| row.id).chain(doc.crate_tracks.iter().map(|entry| entry.track)).collect();
    ids.sort_unstable();
    ids.dedup();
    let known = use_resource(use_reactive!(|ids| async move {
        let (briefs, metas) = futures_util::future::join(briefs_of(ids.clone()), backend().space_tracks(ids)).await;
        (briefs, metas.unwrap_or_default())
    }));
    let (briefs, metas) = known.read().clone().unwrap_or_default();
    let titles: HashMap<i64, TrackMeta> = metas.into_iter().map(|meta| (meta.track_id, meta)).collect();
    let names: HashMap<i64, String> = titles.iter().map(|(id, meta)| (*id, meta.title.clone())).collect();

    let starts = starts(doc);
    let energy = |id: i64| briefs.iter().find(|brief| brief.track_id == id).and_then(|brief| brief.energy);
    let laid = layout(doc, &starts, &energy, zoom(), width(), plot_h);
    let summary = prepping.and_then(|prepping| prepping.summary_for(doc));
    let unplayable = left::unplayables_in(doc, summary.as_ref()).into_iter().map(|unplayable| unplayable.track).collect();
    let playing = player.set.read().as_ref().is_some_and(|set| set.id == doc.id && !set.ended);
    let now_x = now_x_of(doc, &laid, now(), playing);
    NightData { briefs, titles, names, starts, laid, zoom, width, summary, unplayable, now_x }
}

/// The timeline's scroller, which measures the width the night is laid out
/// to; it fits the whole night when `fit`, else scrolls.
#[component]
pub(crate) fn NightScroll(width: Signal<f32>, fit: bool, children: Element) -> Element {
    let mut width = width;
    rsx! {
        div {
            class: if fit { "prep-scroll fit" } else { "prep-scroll" },
            onresize: move |event| {
                // The page measures itself too.
                event.stop_propagation();
                if let Ok(size) = event.get_content_box_size() {
                    if size.width > 0.0 {
                        width.set(size.width as f32);
                    }
                }
            },
            {children}
        }
    }
}

/// The zooms of the night, `zoom`.
#[component]
pub(super) fn ZoomPicker(zoom: Signal<Zoom>) -> Element {
    let mut zoom = zoom;
    rsx! {
        div { class: "segmented prep-zoom",
            for (each, name) in ZOOMS {
                button {
                    class: if zoom() == each { "active" } else { "" },
                    onclick: move |_| zoom.set(each),
                    "{name}"
                }
            }
        }
    }
}

/// Looks at `looked` from elsewhere than the timeline, and has the timeline
/// show it.
pub(super) fn go_to(looked: Looked) {
    *LOOKED.write() = Some(looked);
    reveal();
}

/// Once what is looked at is laid out at `chosen_x` where it is asked
/// to be shown, see `reveal`, scrolls the timeline to have it in the
/// middle, once an ask.
pub(super) fn use_reveal(chosen_x: Option<f32>) {
    let asked = REVEAL();
    use_effect(use_reactive!(|chosen_x, asked| {
        let tried = *REVEALED.peek();
        if asked == tried {
            return;
        }
        *REVEALED.write() = asked;
        if let Some(x) = to_reveal(chosen_x, asked, tried) {
            document::eval(&format!("const s = document.querySelector('.prep-scroll'); if (s) s.scrollTo({{ left: {x} - s.clientWidth / 2, behavior: 'smooth' }});"));
        }
    }));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::cell::RefCell;
    use stelly_core::sets::SetTrack;

    /// The timeline scrolls to the chosen transition once an ask: not on a
    /// later click once it was tried, shown or not.
    #[test]
    fn a_reveal_is_tried_once() {
        assert_eq!(to_reveal(Some(40.0), 1, 0), Some(40.0));
        assert_eq!(to_reveal(Some(40.0), 1, 1), None, "tried: a click elsewhere does not scroll");
        assert_eq!(to_reveal(None, 2, 1), None, "not laid out");
        assert_eq!(to_reveal(Some(40.0), 3, 2), Some(40.0), "asked again for the same bar");
    }

    /// A press right after a line left To do is the second of two quick ones.
    #[test]
    fn a_press_just_after_a_line_left_changes_nothing() {
        use left::ToCheck;
        let now = std::time::Instant::now();
        let ago = |millis| now.checked_sub(std::time::Duration::from_millis(millis));
        assert!(!too_soon(None, now));
        assert!(too_soon(ago(0), now) && too_soon(ago(399), now) && !too_soon(ago(400), now));
        let both = [ToCheck::Risky { from: 1, to: 2 }, ToCheck::Risky { from: 2, to: 3 }];
        assert!(line_left(&both, &both[1..]));
        assert!(line_left(&both[..1], &both[1..]), "one in its place");
        assert!(!line_left(&both[..1], &both), "one more takes no other's place");
    }

    /// Only the buttons that come under the finger wait: what is typed, dragged
    /// or switched just after a line left is saved.
    #[tokio::test]
    async fn an_edit_just_after_a_line_left_is_made() {
        in_app(async {
            let store = Fake::new(set());
            let mut prepping = Prepping::of_app();
            *OPEN_SET.write() = Some(3);
            prepping.doc.set(Some(set()));
            note_line_left();
            let mut kept = false;
            pressed(|| kept = true);
            assert!(!kept, "a second press on Keep");
            let rename = SetEdit::Rename { name: "Late".into() };
            prepping.saved(&store, prepping.shown().unwrap(), move |_| Some(vec![rename]), |_| {}).await;
            assert_eq!(store.doc.borrow().name, "Late");
        })
        .await;
    }

    /// A summary asked before the set was edited, or of another set, is
    /// not the set's: it reads as being checked until its own is in.
    #[test]
    fn a_summary_counts_only_for_the_revision_it_was_asked_at() {
        let doc = set();
        let summary = SetSummary { id: doc.id, tracks: 3, render: Some(1.0), ..SetSummary::default() };
        assert_eq!(summary_at(Some(&(doc.revision, summary.clone())), &doc), Some(summary.clone()));
        let edited = SetDoc { revision: doc.revision + 1, ..doc.clone() };
        assert_eq!(summary_at(Some(&(doc.revision, summary.clone())), &edited), None);
        let other = SetSummary { id: doc.id + 1, ..summary };
        assert_eq!(summary_at(Some(&(doc.revision, other)), &doc), None);
        assert_eq!(summary_at(None, &doc), None);
    }

    /// Live reads the summary of the set open in Prep from Prep, being
    /// checked included, and asks itself only of a set Prep does not hold.
    #[test]
    fn live_reads_the_open_sets_summary_from_prep() {
        let doc = set();
        let summary = SetSummary { id: doc.id, tracks: 3, render: Some(1.0), ..SetSummary::default() };
        let held = (doc.revision, summary.clone());
        assert_eq!(held_for(Some(&doc), Some(&held), doc.id), Some(Some(summary)));
        assert_eq!(held_for(Some(&doc), None, doc.id), Some(None), "being checked");
        assert_eq!(held_for(Some(&doc), Some(&held), doc.id + 1), None, "another set");
        assert_eq!(held_for(None, None, doc.id), None, "not in yet");
    }

    /// The night draws the clock time only while it is the set playing and
    /// its slot holds the time.
    #[test]
    fn the_now_line_is_drawn_only_while_the_set_plays() {
        let doc = set();
        let slot = doc.slot.clone().expect("a slot");
        let laid = layout(&doc, &starts(&doc), &|_| None, Zoom::Night, 1000.0, layout::PLOT_H);
        // Ten minutes into the slot, which starts on 19 Dec 2026.
        let dec_19 = 1_797_638_400;
        let unix = (dec_19..dec_19 + 2 * 86_400).step_by(60).find(|&unix| slot.minute_now(unix) == Some(10)).expect("a minute of the slot");
        assert_eq!(now_x_of(&doc, &laid, Some(unix), true), Some(laid.x_at(600.0)));
        assert_eq!(now_x_of(&doc, &laid, Some(unix), false), None, "not the set playing");
        assert_eq!(now_x_of(&doc, &laid, None, true), None, "the clock not read yet");
        assert_eq!(now_x_of(&SetDoc { slot: None, ..doc }, &laid, Some(unix), true), None, "no slot to place it in");
    }

    /// What was worked out on the set before a move or a fix changed it is not
    /// made on it as it is now, and a track let go between two goes between them.
    #[test]
    fn an_edit_is_made_on_the_set_it_was_worked_out_on() {
        let then = SetDoc { tracks: (1..=6).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(), ..set() };
        let mut now = then.clone();
        let on = (then.id, then.revision);
        assert!(made_on(on, vec![], &now).is_some());
        assert!(made_on(on, vec![], &SetDoc { id: then.id + 1, ..now.clone() }).is_none(), "another set at the same revision");
        assert_eq!(gap_since(&then, &now, 4), 4);
        now.apply(SetEdit::Remove { track: 1 }).unwrap();
        now.revision += 1;
        assert!(made_on(on, vec![], &now).is_none());
        assert!(is_there(&[SetEdit::Remove { track: 1 }], &now) && !is_there(&[SetEdit::Remove { track: 2 }], &now));
        assert_eq!(gap_since(&then, &now, 4), 3, "between 4 and 5 still");
        now.apply(SetEdit::Remove { track: 4 }).unwrap();
        assert_eq!(gap_since(&then, &now, 4), 2, "before 5");
        assert_eq!(gap_since(&then, &now, 0), 0);
        assert_eq!(gap_since(&then, &now, 6), 4);
    }

    /// What works on the set goes on with its page gone, and is still shown when
    /// it is back; nowhere else is there a set to edit.
    #[test]
    fn what_works_on_a_set_outlives_its_page() {
        static OPEN: GlobalSignal<bool> = Signal::global(|| true);
        thread_local!(static PAGE: std::cell::Cell<Option<Prepping>> = const { std::cell::Cell::new(None) });
        #[component]
        fn Page() -> Element {
            let prepping = use_context_provider(|| {
                let prepping = Prepping::of_app();
                prepping.opened();
                prepping
            });
            use_drop(move || prepping.left());
            PAGE.set(Some(prepping));
            rsx! {}
        }
        fn app() -> Element {
            assert!(try_consume_context::<Prepping>().is_none());
            rsx! { if OPEN() { Page {} } }
        }
        let mut dom = VirtualDom::new(app);
        dom.rebuild_in_place();
        dom.in_scope(ScopeId::ROOT, || *OPEN_SET.write() = Some(set().id));
        let mut shows = |open: bool| {
            dom.in_scope(ScopeId::ROOT, || *OPEN.write() = open);
            dom.render_immediate(&mut dioxus::core::NoOpMutations);
        };
        let mut first = PAGE.take().unwrap();
        shows(false);
        first.fixing.set(Some(fixing::Under { id: 3, at: 2, of: 5, stop: false }));
        first.doc.set(Some(set()));
        shows(true);
        let again = PAGE.take().unwrap();
        assert!(again == first && again.doc.peek().is_some());
        // Ended with the page gone, it is said once, on that set alone.
        shows(false);
        first.fixing.set(None);
        first.came.set(Some(fixing::Came::default()));
        shows(true);
        assert!(first.came.peek().is_some());
        shows(false);
        shows(true);
        assert!(first.came.peek().is_none());
    }

    /// Runs `work` to its end in an app of its own.
    pub(in crate::ui::prep) async fn in_app(work: impl std::future::Future<Output = ()> + 'static) {
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let mut dom = VirtualDom::new(|| rsx! {});
        dom.rebuild_in_place();
        let ended = done.clone();
        dom.in_scope(ScopeId::ROOT, || {
            spawn_forever(async move {
                work.await;
                ended.set(true);
            })
        });
        while !done.get() {
            tokio::select! {
                _ = dom.wait_for_work() => dom.render_immediate(&mut dioxus::core::NoOpMutations),
                _ = tokio::time::sleep(std::time::Duration::from_millis(5)) => {}
            }
        }
    }

    /// Set 3 shown, `change` asked of it while another works, then set 4 opened
    /// before its turn.
    async fn opened_meanwhile<F: std::future::Future<Output = ()>>(change: impl FnOnce(Prepping, OfSet) -> F) -> Prepping {
        let mut prepping = Prepping::of_app();
        *OPEN_SET.write() = Some(3);
        prepping.doc.set(Some(set()));
        let working = SAVING.lock().await;
        let change = change(prepping, prepping.shown().unwrap());
        *OPEN_SET.write() = Some(4);
        prepping.doc.set(Some(SetDoc { id: 4, name: "Sunday".into(), ..set() }));
        drop(working);
        change.await;
        prepping
    }

    /// Another set opened before a change has its turn, the change is still made
    /// to the one it was asked of, and undone there.
    #[tokio::test]
    async fn a_change_that_waits_is_made_to_its_own_set() {
        in_app(async {
            let store = Fake::new(set());
            let rename = |name: &str| SetEdit::Rename { name: name.into() };
            let prepping = opened_meanwhile(|prepping, of| prepping.saved(&store, of, |_| Some(vec![rename("Late")]), |_| panic!("not shown"))).await;
            assert_eq!(*store.edits.borrow(), [rename("Late")]);
            assert_eq!(prepping.doc.peek().as_ref().unwrap().name, "Sunday", "the one open stays");
            assert!(UNDO.peek().get(&4).is_none());
            opened_meanwhile(|prepping, of| {
                // As the change left it.
                let mut doc = prepping.doc;
                doc.set(Some(store.doc.borrow().clone()));
                prepping.undone(&store, of)
            })
            .await;
            assert_eq!(store.doc.borrow().name, "Saturday");
        })
        .await;
    }

    /// One that can't be made to its set once another is open says so.
    #[tokio::test]
    async fn a_change_that_waits_is_never_lost_in_silence() {
        in_app(async {
            let store = Fake::new(SetDoc { id: 9, ..set() });
            opened_meanwhile(|prepping, of| prepping.saved(&store, of, |_| Some(vec![]), |_| {})).await;
            let said = crate::ui::place::last_said().expect("said");
            assert_eq!(said, "«Saturday»: Your last change was not made. The set is deleted.");
            // Nor is one that was half made called not made.
            let edits = vec![SetEdit::CrateOnly { on: true }, SetEdit::NoLyrics { on: true }];
            let store = Fake::new(set());
            *store.elsewhere.borrow_mut() = Some((1, SetEdit::Rename { name: "Late".into() }));
            opened_meanwhile(|prepping, of| prepping.saved(&store, of, |_| Some(edits), |_| {})).await;
            let said = crate::ui::place::last_said().expect("said");
            assert_eq!(said, "«Late»: Your last change stopped halfway, and Undo takes it back. The set was changed on another device.");
        })
        .await;
    }

    /// A move asked for behind another change goes on in its own set; *Fix N for
    /// me*, which stops once its set is left, says that it did not start.
    #[tokio::test]
    async fn a_move_and_a_fix_of_all_that_wait_stay_with_their_set() {
        in_app(async {
            let mut night = set();
            night.tracks = (1..=4).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
            night.lengths = vec![Some(240.0); 4];
            let store = Fake::new(night);
            let prepping = opened_meanwhile(|prepping, of| prepping.moved(&store, of, 1, 60)).await;
            assert_eq!(store.doc.borrow().row_of(1), Some(3));
            assert_eq!((prepping.doc.peek().as_ref().unwrap().id, *prepping.moving.peek()), (4, false));
            let made = store.edits.borrow().len();
            let prepping = opened_meanwhile(|prepping, of| prepping.fixed_all(&store, of)).await;
            assert!(prepping.fixing.peek().is_none() && prepping.came.peek().is_none());
            assert_eq!(store.edits.borrow().len(), made);
            let said = crate::ui::place::last_said().expect("said");
            assert!(said.contains("«Saturday»"), "{said}");
        })
        .await;
    }

    /// A store holding one set, refusing edits made against an older
    /// revision as the server does, and noting what it was asked.
    pub(in crate::ui::prep) struct Fake {
        pub doc: RefCell<SetDoc>,
        pub asked: RefCell<Vec<String>>,
        /// The edits made, in order.
        pub edits: RefCell<Vec<SetEdit>>,
        pub drafts: RefCell<Vec<DraftStatus>>,
        /// An edit from elsewhere, made once this many are in.
        pub elsewhere: RefCell<Option<(usize, SetEdit)>>,
        /// What it finds for each place, nothing for the others.
        pub fixes: RefCell<HashMap<FixAt, stelly_core::api::Fixes>>,
        /// How many of the places it is asked about next get no answer.
        pub failing: std::cell::Cell<usize>,
        /// How many places it is asked about now, and the most at once.
        pub asked_about: std::cell::Cell<usize>,
        pub most_at_once: std::cell::Cell<usize>,
    }

    impl Fake {
        pub fn new(doc: SetDoc) -> Self {
            Fake { doc: RefCell::new(doc), asked: RefCell::default(), edits: RefCell::default(), drafts: RefCell::default(), elsewhere: RefCell::default(), fixes: RefCell::default(), failing: Default::default(), asked_about: Default::default(), most_at_once: Default::default() }
        }
    }

    impl SetStore for Fake {
        async fn load(&self, id: i64) -> Result<SetDoc> {
            if id != self.doc.borrow().id {
                return Err(crate::backend::not_found(format!("you have no set {id}")));
            }
            Ok(self.doc.borrow().clone())
        }

        async fn edit(&self, id: i64, revision: u64, edit: &SetEdit) -> Result<Edited> {
            if id != self.doc.borrow().id {
                return Err(crate::backend::not_found(format!("you have no set {id}")));
            }
            self.asked.borrow_mut().push(format!("edit at {revision}"));
            let mut doc = self.doc.borrow_mut();
            if let Some((_, other)) = self.elsewhere.borrow_mut().take_if(|(after, _)| *after == self.edits.borrow().len()) {
                doc.apply(other).map_err(anyhow::Error::msg)?;
            }
            if revision != doc.revision {
                return Ok(Edited::Stale(doc.clone()));
            }
            doc.apply(edit.clone()).map_err(anyhow::Error::msg)?;
            self.edits.borrow_mut().push(edit.clone());
            Ok(Edited::Done(doc.clone()))
        }

        async fn draft(&self, _: i64, revision: u64) -> Result<Option<SetDoc>> {
            self.asked.borrow_mut().push(format!("draft at {revision}"));
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let doc = self.doc.borrow();
            Ok((revision != doc.revision).then(|| doc.clone()))
        }

        async fn draft_status(&self, _: i64) -> Result<DraftStatus> {
            Ok(self.drafts.borrow_mut().remove(0))
        }

        async fn stop_draft(&self, id: i64) -> Result<()> {
            self.asked.borrow_mut().push(format!("stop draft of {id}"));
            Ok(())
        }

        async fn opened(&self, id: i64) -> Result<()> {
            self.asked.borrow_mut().push(format!("opened {id}"));
            Ok(())
        }

        async fn fixes(&self, _: i64, revision: u64, at: FixAt) -> Result<fixing::Answer> {
            self.asked.borrow_mut().push(format!("fixes of {at:?}"));
            self.asked_about.set(self.asked_about.get() + 1);
            self.most_at_once.set(self.most_at_once.get().max(self.asked_about.get()));
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            self.asked_about.set(self.asked_about.get() - 1);
            if self.failing.get() > 0 {
                self.failing.set(self.failing.get() - 1);
                anyhow::bail!("no answer");
            }
            if revision != self.doc.borrow().revision {
                return Ok(fixing::Answer::Stale(Box::new(self.doc.borrow().clone())));
            }
            Ok(fixing::Answer::Found(self.fixes.borrow().get(&at).cloned().unwrap_or_default()))
        }
    }

    pub(in crate::ui::prep) fn set() -> SetDoc {
        SetDoc {
            id: 3,
            name: "Saturday".into(),
            revision: 5,
            slot: Some(Slot { date: Some("2026-12-19".into()), start: 23 * 60, end: 2 * 60, utc_offset: 60 }),
            curve: Some(Curve::preset(Shape::WarmUpPeakClose)),
            ..SetDoc::default()
        }
    }

    #[tokio::test]
    async fn opening_a_set_tells_the_server() {
        let store = Fake::new(set());
        let doc = open_set(&store, 3).await.unwrap();
        assert_eq!(doc.id, 3);
        assert_eq!(*store.asked.borrow(), ["opened 3"]);
    }

    /// A set with no slot, a former mix, is given one from Prep's header:
    /// the slot, then a curve of the shape chosen, which it can be drafted
    /// along.
    #[tokio::test]
    async fn a_set_with_no_slot_is_given_one_and_a_curve() {
        let bare = SetDoc { slot: None, curve: None, ..set() };
        let store = Fake::new(bare.clone());
        let slot = Slot { date: None, start: 22 * 60, end: 2 * 60, utc_offset: 60 };
        let (doc, said) = edit_with_undo(&store, &mut PrepUndo::default(), &bare, slot_edits(slot.clone(), Shape::TwoPeaks)).await;
        assert_eq!(said, None);
        assert_eq!((doc.slot, doc.curve), (Some(slot), Some(Curve::preset(Shape::TwoPeaks))));
        assert!(draftable(&store.doc.borrow()));
    }

    #[tokio::test]
    async fn a_draft_is_followed_until_it_is_done() {
        let store = Fake::new(set());
        let drafted = SetDoc { revision: 6, ..set() };
        *store.drafts.borrow_mut() = vec![
            DraftStatus { state: DraftState::Running, progress: 0.4, doc: None, said: None },
            DraftStatus { state: DraftState::Done, progress: 1.0, doc: Some(drafted.clone()), said: None },
        ];
        let mut seen = Vec::new();
        let got = follow_draft(&store, 3, |done| seen.push(done), |_| {}).await.unwrap();
        assert_eq!((got, seen), (Some(drafted), vec![0.4]));
        *store.drafts.borrow_mut() = vec![DraftStatus { state: DraftState::Cancelled, ..DraftStatus::default() }];
        assert_eq!(follow_draft(&store, 3, |_| {}, |_| {}).await.unwrap(), None);
    }

    /// A set closed while it is built is no longer shown as building once that
    /// ends, however it ends, and another set opened meanwhile never was.
    #[tokio::test]
    async fn a_build_is_marked_on_its_own_set_until_it_ends() {
        in_app(async {
            let running = DraftStatus { state: DraftState::Running, progress: 0.4, doc: None, said: None };
            for ends in [DraftState::Done, DraftState::Failed, DraftState::Cancelled] {
                let store = Fake::new(set());
                *store.drafts.borrow_mut() = vec![running.clone(), DraftStatus { state: ends, doc: Some(set()), ..DraftStatus::default() }];
                let mut prepping = Prepping::of_app();
                *OPEN_SET.write() = Some(3);
                prepping.doc.set(Some(set()));
                let meanwhile = async {
                    tokio::time::sleep(DRAFT_POLL / 4).await;
                    assert_eq!(prepping.building(3), Some(0.4));
                    assert_eq!(prepping.building(4), None);
                    *OPEN_SET.write() = None;
                    prepping.left();
                };
                futures_util::future::join(prepping.follow(&store, set(), Ok(None)), meanwhile).await;
                *OPEN_SET.write() = Some(3);
                prepping.opened();
                assert_eq!(prepping.building(3), None, "{ends:?}");
            }
        })
        .await;
    }

    /// Two changes asked of set 3 open, as `doc`, the second while the first runs.
    async fn one_after_the_other<A, B>(doc: SetDoc, first: impl FnOnce(Prepping, OfSet) -> A, second: impl FnOnce(Prepping, OfSet) -> B) -> Prepping
    where
        A: std::future::Future<Output = ()>,
        B: std::future::Future<Output = ()>,
    {
        let mut prepping = Prepping::of_app();
        *OPEN_SET.write() = Some(3);
        prepping.doc.set(Some(doc));
        let of = || prepping.shown().unwrap();
        futures_util::future::join(first(prepping, of()), second(prepping, of())).await;
        prepping
    }

    /// Asked for while a track is moved, a build runs after it, on the set as the
    /// move left it.
    #[tokio::test]
    async fn a_build_waits_for_a_move_under_way() {
        in_app(async {
            let night = SetDoc { tracks: (1..=4).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(), lengths: vec![Some(240.0); 4], ..set() };
            let store = Fake::new(night.clone());
            *store.drafts.borrow_mut() = vec![DraftStatus { state: DraftState::Done, doc: Some(SetDoc { revision: 90, ..night.clone() }), ..DraftStatus::default() }];
            let prepping = one_after_the_other(night, |prepping, of| prepping.moved(&store, of, 1, 60), |prepping, of| prepping.drafted(&store, of)).await;
            let moved = store.doc.borrow().clone();
            assert_eq!(moved.row_of(1), Some(3));
            assert_eq!(store.asked.borrow().last(), Some(&format!("draft at {}", moved.revision)));
            assert_eq!(prepping.doc.peek().as_ref().unwrap().revision, 90);
            assert_eq!(UNDO.peek()[&3].len(), 2, "the move, then the build");
            assert_eq!((prepping.building(3), prepping.said.peek().clone()), (None, None));
        })
        .await;
    }

    /// Times typed and a build pressed at once, from anywhere: they are saved
    /// first, and nothing is left for their form to save.
    #[tokio::test]
    async fn a_build_saves_the_times_typed_and_builds_on_them() {
        in_app(async {
            let later = Slot { end: 4 * 60, ..set().slot.unwrap() };
            let store = Fake::new(set());
            *store.drafts.borrow_mut() = vec![DraftStatus { state: DraftState::Done, doc: Some(SetDoc { revision: 90, slot: Some(later.clone()), ..set() }), ..DraftStatus::default() }];
            let typed = |mut prepping: Prepping, of: OfSet| {
                prepping.typing.set(Some((of.clone(), later.clone())));
                let built = prepping.drafted(&store, of);
                assert!(prepping.typing.peek().is_none());
                built
            };
            let prepping = one_after_the_other(set(), typed, |prepping, of| prepping.drafted(&store, of)).await;
            assert_eq!(*store.asked.borrow(), ["edit at 5", "draft at 6"]);
            assert_eq!(store.doc.borrow().slot, Some(later.clone()));
            assert_eq!(UNDO.peek()[&3].len(), 2, "the times, then the build");
            assert_eq!((prepping.building(3), prepping.said.peek().clone()), (None, None));
        })
        .await;
    }

    /// Times that can't be saved are not built without, and those of another set
    /// are left to it.
    #[tokio::test]
    async fn a_build_never_runs_on_times_that_were_not_saved() {
        in_app(async {
            let later = Slot { end: 4 * 60, ..set().slot.unwrap() };
            let store = Fake::new(SetDoc { revision: 7, ..set() });
            let typed = |mut prepping: Prepping, of: OfSet| {
                prepping.typing.set(Some((of.clone(), later.clone())));
                prepping.drafted(&store, of)
            };
            let mut prepping = one_after_the_other(set(), typed, |_, _| async {}).await;
            assert_eq!(*store.asked.borrow(), ["edit at 5"]);
            assert_eq!((prepping.building(3), prepping.said.peek().as_deref()), (None, Some(CHANGED_ELSEWHERE)));

            *store.drafts.borrow_mut() = vec![DraftStatus { state: DraftState::Done, doc: Some(SetDoc { revision: 90, ..set() }), ..DraftStatus::default() }];
            prepping.typing.set(Some((OfSet { id: 8, name: "Friday".into() }, later.clone())));
            prepping.drafted(&store, prepping.shown().unwrap()).await;
            assert_eq!(*store.asked.borrow(), ["edit at 5", "draft at 7"]);
            assert!(prepping.typing.peek().is_some());
        })
        .await;
    }

    #[tokio::test]
    async fn a_build_cancelled_while_it_waits_never_starts() {
        in_app(async {
            let store = Fake::new(set());
            let working = SAVING.lock().await;
            let cancel = |prepping: Prepping, _| async move {
                assert_eq!(prepping.building(3), Some(0.0));
                prepping.stop_draft();
                drop(working);
            };
            let prepping = one_after_the_other(set(), |prepping, of| prepping.drafted(&store, of), cancel).await;
            assert_eq!(prepping.building(3), None);
            assert!(store.asked.borrow().is_empty());
        })
        .await;
    }

    /// Cancelled before the server has answered, a build is stopped there as soon
    /// as it has, and never shown as going on again.
    #[tokio::test]
    async fn a_build_cancelled_while_it_is_asked_for_is_stopped() {
        in_app(async {
            let store = Fake::new(set());
            *store.drafts.borrow_mut() = vec![DraftStatus { state: DraftState::Done, doc: Some(SetDoc { revision: 90, ..set() }), ..DraftStatus::default() }];
            let asked = &store.asked;
            let cancel = |prepping: Prepping, _| async move {
                while asked.borrow().is_empty() {
                    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
                }
                prepping.stop_draft();
            };
            let prepping = one_after_the_other(set(), |prepping, of| prepping.drafted(&store, of), cancel).await;
            assert_eq!(*store.asked.borrow(), ["draft at 5", "stop draft of 3"]);
            assert_eq!((prepping.building(3), prepping.doc.peek().as_ref().unwrap().revision), (None, 5));
            assert!(UNDO.peek().get(&3).is_none_or(PrepUndo::is_empty), "nothing to undo");
        })
        .await;
    }

    /// A build that fails says why with its set, or over the bar once that is
    /// closed.
    #[tokio::test]
    async fn a_build_that_fails_is_never_lost_in_silence() {
        in_app(async {
            let failed = || vec![DraftStatus { state: DraftState::Failed, said: Some("the disk is full".into()), ..DraftStatus::default() }];
            let store = Fake::new(set());
            *store.drafts.borrow_mut() = failed();
            let prepping = one_after_the_other(set(), |prepping, of| prepping.drafted(&store, of), |_, _| async {}).await;
            let why = "The build failed: the disk is full".to_string();
            assert_eq!(*prepping.broke.peek(), Some(running::Broke { id: 3, revision: 5, why }));
            *store.drafts.borrow_mut() = failed();
            opened_meanwhile(|prepping, of| prepping.drafted(&store, of)).await;
            assert_eq!(crate::ui::place::last_said().as_deref(), Some("«Saturday»: The build failed: the disk is full"));
        })
        .await;
    }

    #[tokio::test]
    async fn a_build_says_what_the_server_could_not_follow() {
        let store = Fake::new(set());
        *store.drafts.borrow_mut() = vec![DraftStatus { state: DraftState::Done, progress: 1.0, doc: Some(set()), said: Some("vibe not available on this server".into()) }];
        let mut told = Vec::new();
        follow_draft(&store, 3, |_| {}, |words| told.push(words)).await.unwrap();
        assert_eq!(told, ["vibe not available on this server"]);
    }

    /// *Stop* asks the server to stop the draft; following it then ends
    /// with the set as it was.
    #[tokio::test]
    async fn a_running_draft_can_be_stopped() {
        let store = Fake::new(set());
        stop_draft(&store, 3).await.unwrap();
        assert_eq!(*store.asked.borrow(), ["stop draft of 3"]);
    }

    #[tokio::test]
    async fn a_draft_cancelled_from_elsewhere_forgets_the_undo() {
        // Prep showed the set at 6, with an edit to undo; another device's
        // edit at 9 cancelled the draft.
        let store = Fake::new(SetDoc { revision: 9, name: "Saturday, moved".into(), ..set() });
        let mut undo = PrepUndo::default();
        undo.push(set());
        undo.shown_at(6);
        let got = finish_draft(&store, 3, Ok(None), &mut undo).await.unwrap().unwrap();
        assert_eq!(got.revision, 9);
        assert!(undo.is_empty(), "undoing would throw the other device's edit away");
        // A draft cancelled by Prep's own edit keeps it.
        let mut undo = PrepUndo::default();
        undo.push(set());
        undo.shown_at(9);
        finish_draft(&store, 3, Ok(None), &mut undo).await.unwrap();
        assert_eq!(undo.len(), 1);
        // A draft done is Prep's own: kept, and the next read agrees.
        let drafted = SetDoc { revision: 10, ..set() };
        finish_draft(&store, 3, Ok(Some(drafted)), &mut undo).await.unwrap();
        undo.read_at(10);
        assert_eq!(undo.len(), 1);
    }

    #[test]
    fn a_row_dropped_on_a_gap_lands_there() {
        let mut doc = set();
        doc.tracks = (1..=5).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
        let order = |doc: &SetDoc| doc.tracks.iter().map(|row| row.id).collect::<Vec<_>>();
        let dropped = |at: usize, track: i64| {
            let mut moved = doc.clone();
            moved.apply(drop_edit(&doc, track, at).unwrap()).unwrap();
            order(&moved)
        };
        // Forward: 2 dropped on the gap before 5.
        assert_eq!(dropped(4, 2), vec![1, 3, 4, 2, 5]);
        // To the end, after 5.
        assert_eq!(dropped(5, 2), vec![1, 3, 4, 5, 2]);
        // Backward: 4 dropped on the gap before 2.
        assert_eq!(dropped(1, 4), vec![1, 4, 2, 3, 5]);
        // Either side of itself: nothing to do.
        assert_eq!(drop_edit(&doc, 3, 2), None);
        assert_eq!(drop_edit(&doc, 3, 3), None);
        // A track from outside goes in at the gap.
        assert_eq!(dropped(2, 9), vec![1, 2, 9, 3, 4, 5]);
    }
}
