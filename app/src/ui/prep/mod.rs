//! Prep, the Set screen's planning, at the step chosen on the steps bar,
//! see `steps`: Brief, Build, Check and Ready, each a view of its own, see
//! `brief`, `build`, `check` and `ready`, under a head with the set's name
//! and its checklist, see `checks`. The steps that show the set's night lay
//! it out against the clock, see `timeline`. A set without a slot, a former
//! saved mix, counts from 0:00 and has no curve to draft to until it is
//! given one.
//!
//! Prep edits the saved set, never what is playing: every change is one
//! `SetEdit` sent with the revision the set was read at, and a set changed
//! elsewhere meanwhile is reloaded rather than merged. Edits go one at a
//! time, each against the set as the one before left it, and each can be
//! undone, see `undo`. A draft is a job on the server, followed until it
//! is done. All of it goes through a `SetStore`, the server's sets in the
//! app and a fake in the tests.

mod brief;
mod build;
mod check;
pub mod checks;
mod crate_panel;
mod editor;
mod fixing;
pub mod layout;
mod ready;
pub mod steps;
mod timeline;
pub(crate) use timeline::{note_marks, Press, Timeline};
pub mod undo;

use crate::ui::icons;
use super::dj_shape::briefs_of;
use super::player::Player;
use crate::api::{MixBrief, SetEditRequest, TrackMeta};
use crate::backend::sets_client::{DraftState, DraftStatus, Edited};
use crate::backend::{backend, Remote};
use anyhow::Result;
use dioxus::prelude::*;
use dioxus::core::spawn_forever;
use layout::{first_zoom, layout, step_risky, Bar, Zoom, BARS_APART};
use std::collections::HashMap;
use stelly_core::api::{FixAt, FixRequest, SetSummary};
use stelly_core::mixing::Level;
use stelly_core::sets::{starts, Curve, SetDoc, SetEdit, Shape, Slot};
use undo::{edit_with_undo, undo_last, PrepUndo, UNDO};

pub use steps::{Step, StepsBar, STEP};

/// The open set, by its id: the one Prep shows, and every + in the app adds
/// to, see `working`. Kept from one start to the next.
pub static OPEN_SET: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// The set being built on the server, by name, and how far along, 0..1: for
/// the activity list, which is beside every screen, not only Prep's.
pub static BUILDING: GlobalSignal<Option<(String, f32)>> = Signal::global(|| None);

/// The transition chosen on the timeline, by the track it goes into; the
/// editor under the timeline works on it.
pub static CHOSEN: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// The track a swap just put in, while the transition into it is the one
/// chosen: the editor says what came of the swap.
pub static SWAPPED: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// Counted up to have the timeline scrolled to the chosen transition once
/// it is laid out, when stepping to it or swapping a track; `REVEALED` is
/// the count last tried, so each ask is tried once, shown or not.
static REVEAL: GlobalSignal<u64> = Signal::global(|| 0);
static REVEALED: GlobalSignal<u64> = Signal::global(|| 0);

/// Has the timeline scrolled to the chosen transition.
pub fn reveal() {
    *REVEAL.write() += 1;
}

/// Where to scroll the timeline to, the chosen transition at `x` when laid
/// out, with reveals `asked` and `tried` so far: only when one is asked
/// that was not tried.
fn to_reveal(x: Option<f32>, asked: u64, tried: u64) -> Option<f32> {
    x.filter(|_| asked != tried)
}

/// Chooses the transition into `to` from elsewhere than the timeline, and
/// has the timeline show it.
fn choose(to: i64) {
    *CHOSEN.write() = Some(to);
    *BLOCK.write() = None;
    *SWAPPED.write() = None;
    reveal();
}

/// A transition to choose once a set is open, by the set and the track it
/// goes into.
static CHOOSE_ON_OPEN: GlobalSignal<Option<(i64, i64)>> = Signal::global(|| None);

/// Opens set `set` in Check with the transition into `to` chosen on its
/// night.
pub fn check_transition(set: i64, to: i64) {
    *STEP.write() = Some(Step::Check);
    if *OPEN_SET.peek() == Some(set) {
        choose(to);
    } else {
        // Chosen once it is open, see `use_prepping`.
        *CHOOSE_ON_OPEN.write() = Some((set, to));
        *OPEN_SET.write() = Some(set);
    }
}

/// The track whose card shows under the timeline, clicked on it.
pub static BLOCK: GlobalSignal<Option<i64>> = Signal::global(|| None);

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
pub const CHANGED_ELSEWHERE: &str = "changed elsewhere — reloaded";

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

/// The count the risky stepper says beside its arrows: `risky_words`,
/// unless the checklist row of the set's `summary` already says how many
/// are risky.
pub fn stepper_count(bars: &[Bar], summary: Option<&SetSummary>) -> Option<String> {
    risky_words(bars).filter(|_| summary.is_none_or(|s| s.risky == 0))
}

/// How many of the transitions are risky and not fine as is, "2 risky", when any are: the
/// header's button that steps to the next.
pub fn risky_words(bars: &[Bar]) -> Option<String> {
    let risky = bars.iter().filter(|bar| bar.level == Level::Risky && !bar.fine).count();
    (risky > 0).then(|| format!("{risky} risky"))
}

/// The open set, what Prep says of it, how far its draft has got, and its
/// summary: shared by the steps bar, the timeline, the editor and the crate.
#[derive(Clone, Copy, PartialEq)]
pub struct Prepping {
    pub doc: Signal<Option<SetDoc>>,
    pub said: Signal<Option<String>>,
    /// The sets a draft runs of and how far each is, 0..1; read through
    /// `building`.
    drafting: Signal<HashMap<i64, f32>>,
    /// The open set's summary, as last asked of the server, with the
    /// revision of the set it was asked at; read through `summary_for`.
    pub summary: Signal<Option<(u64, SetSummary)>>,
    /// How many times the open set's summary has been asked for since it
    /// was opened, answered or not.
    pub summary_asked: Signal<u32>,
    /// The last draft that ended with the set drafted, and what it changed.
    pub built: Signal<Option<build::Built>>,
    /// How far *Fix all I can* is, while it runs, and what the last came to.
    pub fixing: Signal<Option<fixing::Under>>,
    pub came: Signal<Option<fixing::Came>>,
    /// A track is on its way to another time.
    pub moving: Signal<bool>,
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
    /// The app's one: a build, a move or *Fix all I can* goes on after its page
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
            summary_asked: Signal::new_in_scope(0, ScopeId::ROOT),
            built: Signal::new_in_scope(None, ScopeId::ROOT),
            fixing: Signal::new_in_scope(None, ScopeId::ROOT),
            came: Signal::new_in_scope(None, ScopeId::ROOT),
            moving: Signal::new_in_scope(false, ScopeId::ROOT),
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
        self.summary_asked.set(0);
    }

    /// Its page left, or another set opened: what was said there was read.
    fn left(mut self) {
        self.said.set(None);
        self.built.set(None);
        self.came.set(None);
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
        let (of, on) = (OfSet::of(doc), (doc.id, doc.revision));
        self.save_of(
            of.clone(),
            move |now| {
                // Pressed twice, it is there already.
                let there = is_there(&edits, now);
                let made = made_on(on, edits, now);
                if made.is_none() && !there {
                    self.tell(&of, CHANGED_SINCE);
                }
                made
            },
            then,
        );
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
                said if said == CHANGED_ELSEWHERE => "Your last change was not made: it had changed elsewhere.".into(),
                said if said.contains(undo::HALFWAY) => said,
                why => format!("Your last change was not made. {why}"),
            };
            self.tell(&OfSet::of(&doc), &words);
        }
    }

    /// Drafts the open set again, following the draft until it is done; the
    /// set before it is one undo step. Followed outside the step that asked,
    /// which may be left while it runs.
    pub fn draft(self) {
        let Some(doc) = self.doc.peek().clone() else { return };
        spawn_forever(async move {
            let started = backend().draft(doc.id, doc.revision).await;
            if matches!(started, Ok(None)) {
                let mut undo = undo_of(doc.id);
                undo.push(doc.clone());
                keep_undo(doc.id, undo);
            }
            self.follow(backend(), doc, started).await;
        });
    }

    /// Stops the open set's draft, if one runs.
    pub fn stop_draft(self) {
        let Some(of) = self.shown() else { return };
        spawn_forever(async move {
            if let Err(err) = stop_draft(backend(), of.id).await {
                self.tell(&of, &failure(&err));
            }
        });
    }

    /// How far the draft that runs of set `id` is, 0..1.
    pub fn building(self, id: i64) -> Option<f32> {
        self.drafting.read().get(&id).copied()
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
                self.said.set(Some(failure(&err)));
                return;
            }
            // Changed elsewhere since: reloaded, as a stale edit is.
            Ok(Some(current)) => {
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
        self.drafting.write().insert(id, 0.0);
        let name = before.name.clone();
        *BUILDING.write() = Some((name.clone(), 0.0));
        let mut drafting = self.drafting;
        let mut said = self.said;
        let drafted = follow_draft(
            store,
            id,
            |done| {
                drafting.write().insert(id, done);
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
                    self.built.set(Some(build::Built { id, revision: doc.revision, changed: build::what_changed(&before, &doc) }));
                }
                self.doc.set(Some(doc));
            }
            Ok(_) => {}
            Err(err) if open() => self.said.set(Some(failure(&err))),
            Err(_) => {}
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
/// and its summary, asked again on every edit and every `SUMMARY_POLL`;
/// once both are in, with no step chosen, Prep lands on the step with
/// something to do, see `steps::lands_on`. Provided to the Set screen, so the steps bar, Prep and
/// its parts share it.
pub fn use_prepping() -> Prepping {
    let prepping = use_context_provider(|| {
        let prepping = Prepping::of_app();
        prepping.opened();
        prepping
    });
    use_drop(move || prepping.left());
    let Prepping { doc, summary, summary_asked, .. } = prepping;
    use_effect(move || {
        let Some(id) = OPEN_SET() else { return };
        let _ = RELOAD();
        let mut prepping = prepping;
        let again = prepping.doc.peek().is_some();
        // Nothing chosen on a set just opened, but what was asked for from elsewhere.
        let asked = CHOOSE_ON_OPEN.peek().filter(|(set, _)| *set == id).map(|(_, to)| to);
        *CHOOSE_ON_OPEN.write() = None;
        // Read again, it keeps what is chosen on it.
        let another = prepping.doc.peek().as_ref().map(|doc| doc.id) != Some(id);
        if another || asked.is_some() {
            *CHOSEN.write() = asked;
            *BLOCK.write() = None;
        }
        if asked.is_some() {
            reveal();
        }
        // Another set: its summary is not in yet.
        if another {
            prepping.summary.set(None);
            prepping.summary_asked.set(0);
        }
        spawn(async move {
            match open_set(backend(), id).await {
                // An edit made while it was read left it newer than this.
                Ok(loaded) if prepping.doc.peek().as_ref().is_some_and(|held| held.id == id && held.revision > loaded.revision) => {}
                Ok(loaded) if *OPEN_SET.peek() == Some(id) => {
                    note_revision(&loaded, false);
                    prepping.doc.set(Some(loaded));
                    if again {
                        prepping.said.set(None);
                    }
                }
                Ok(_) => {}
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
                    *RELOAD.write() += 1;
                    return;
                }
                if let Some(asked) = asked.filter(|_| current) {
                    // The side bar's card says the same.
                    let mut card = working.summary;
                    card.set(Some(asked.clone()));
                    prepping.summary.set(Some((revision, asked)));
                }
                *prepping.summary_asked.write() += 1;
            }
        });
    });
    // Once the open set and its summary are in, with no step chosen, land
    // where there is something to do, see `steps::lands_on`.
    use_effect(move || {
        if STEP().is_some() {
            return;
        }
        let asked = summary_asked();
        let open = OPEN_SET();
        let doc = doc.read();
        let Some(doc) = doc.as_ref().filter(|doc| Some(doc.id) == open) else { return };
        let summary = summary_at(summary.read().as_ref(), doc);
        if let Some(step) = steps::lands_on(doc, summary.as_ref(), asked) {
            *STEP.write() = Some(step);
        }
    });
    prepping
}

/// Prep: the open set at the step chosen, each step's own view, see
/// `brief`, `build`, `check` and `ready`; "Loading…" until it lands on one.
/// Shown only with a set open, see `dj::DjScreen`.
#[component]
pub fn Prep() -> Element {
    let Prepping { doc, said, .. } = use_context::<Prepping>();
    let open = OPEN_SET();
    match doc() {
        Some(doc) if Some(doc.id) == open => match STEP() {
            Some(Step::Brief) => rsx! { brief::BriefStep { doc } },
            Some(Step::Build) => rsx! { build::BuildStep { doc } },
            Some(Step::Check) => rsx! { check::CheckStep { doc } },
            Some(Step::Ready) => rsx! { ready::ReadyStep { doc } },
            // Not landed yet: waiting on the summary.
            None => rsx! {
                div { class: "prep",
                    p { class: "muted prep-empty", "Loading…" }
                }
            },
        },
        _ => rsx! {
            div { class: "prep",
                if let Some(said) = said() {
                    p { class: "section-status error", "{said}" }
                } else {
                    p { class: "muted prep-empty", "Loading the set…" }
                }
            }
        },
    }
}

/// What a step showing the open set's night works from, see `use_night`.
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
    /// Whether the person has chosen a zoom, which Prep then keeps.
    pub zoom_chosen: Signal<bool>,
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

/// The open set `doc`'s night, for any step that shows it: its tracks'
/// energy, key and titles, asked for, when each starts, and the night laid
/// out at the zoom chosen and the width measured, which on a phone, for a
/// night whose bars would run together, opens an hour at a time until a
/// zoom is chosen, unless the step keeps the `whole_night` in view; with
/// its summary, the tracks that can't play, and a line at the clock time
/// while it is the set playing.
pub(crate) fn use_night(doc: &SetDoc, whole_night: bool) -> NightData {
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
    let mut zoom = use_signal(|| Zoom::Night);
    let zoom_chosen = use_signal(|| false);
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
    let laid = layout(doc, &starts, &energy, zoom(), width());
    // On a phone, a night whose bars would run together opens an hour at
    // a time, once the timeline's width is known, until a zoom is chosen.
    let opening = opens_on(whole_night, zoom(), width(), &laid.bars);
    use_effect(use_reactive!(|opening| {
        if let Some(first) = opening {
            if !*zoom_chosen.peek() {
                zoom.set(first);
            }
        }
    }));

    let summary = prepping.and_then(|prepping| prepping.summary_for(doc));
    let unplayable = steps::unplayables_in(doc, summary.as_ref()).into_iter().map(|unplayable| unplayable.track).collect();
    let playing = player.set.read().as_ref().is_some_and(|set| set.id == doc.id && !set.ended);
    let now_x = now_x_of(doc, &laid, now(), playing);
    NightData { briefs, titles, names, starts, laid, zoom, zoom_chosen, width, summary, unplayable, now_x }
}

/// The zoom a night at `zoom`, its bars laid out as `bars` at a measured
/// `width`, opens on instead: on a phone, a night whose bars would run
/// together an hour at a time; never for a step that keeps the
/// `whole_night` in view. `None` to stay.
fn opens_on(whole_night: bool, zoom: Zoom, width: f32, bars: &[Bar]) -> Option<Zoom> {
    if whole_night || zoom != Zoom::Night || width == FIRST_WIDTH {
        return None;
    }
    Some(first_zoom(bars, width)).filter(|first| *first != Zoom::Night)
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

/// The zooms of a step's night, `zoom`; choosing one is kept, see
/// `use_night`.
#[component]
pub(super) fn ZoomPicker(zoom: Signal<Zoom>, zoom_chosen: Signal<bool>) -> Element {
    let (mut zoom, mut zoom_chosen) = (zoom, zoom_chosen);
    rsx! {
        div { class: "segmented prep-zoom",
            for (each, name) in ZOOMS {
                button {
                    class: if zoom() == each { "active" } else { "" },
                    onclick: move |_| {
                        zoom_chosen.set(true);
                        zoom.set(each);
                    },
                    "{name}"
                }
            }
        }
    }
}

/// Chooses the transition into `to` from elsewhere than the timeline, as
/// `choose` does; on a night at `zoom` whose transitions `bars` run
/// together, an hour at a time first, so it can be told apart.
pub(super) fn go_to(mut zoom: Signal<Zoom>, bars: &[Bar], to: i64) {
    let crowded = bars.windows(2).any(|pair| (pair[1].x - pair[0].x).abs() < BARS_APART);
    if *zoom.peek() == Zoom::Night && crowded {
        zoom.set(Zoom::Minutes(60));
    }
    choose(to);
}

/// ‹ › to step through the risky transitions of `bars`, each chosen in
/// turn, see `go_to`, with how many there are between them unless the
/// checklist row of the set's `summary` says it, see `stepper_count`;
/// nothing while none are.
#[component]
pub(super) fn RiskyStepper(bars: Vec<Bar>, zoom: Signal<Zoom>, summary: Option<SetSummary>) -> Element {
    if risky_words(&bars).is_none() {
        return rsx! {};
    }
    let count = stepper_count(&bars, summary.as_ref());
    let step = move |bars: &[Bar], forward: bool| {
        if let Some(to) = step_risky(bars, CHOSEN(), forward) {
            go_to(zoom, bars, to);
        }
    };
    rsx! {
        span { class: "prep-risky",
            button {
                class: "chip prep-risky-step",
                title: "previous risky transition",
                onclick: {
                    let bars = bars.clone();
                    move |_| step(&bars, false)
                },
                span { class: "chev chev-left", {icons::chevron()} }
            }
            if let Some(count) = count {
                button {
                    class: "chip prep-risky-count",
                    onclick: {
                        let bars = bars.clone();
                        move |_| step(&bars, true)
                    },
                    "{count}"
                }
            }
            button {
                class: "chip prep-risky-step",
                title: "next risky transition",
                onclick: move |_| step(&bars, true),
                span { class: "chev chev-right", {icons::chevron()} }
            }
        }
    }
}

/// Once the chosen transition is laid out at `chosen_x` where it is asked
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

/// The head of every step: the set's name, what is done with it as a whole,
/// see `sets::SetMenu`, its checklist, see `checks::ChecklistRow`, what the
/// step puts beside them, undo, then `end`; and under it what Prep last said.
#[component]
pub(super) fn PrepHead(doc: SetDoc, children: Element, end: Option<Element>) -> Element {
    let prepping = use_context::<Prepping>();
    let drafting = prepping.building(doc.id).is_some();
    let undoable = UNDO.read().get(&doc.id).is_some_and(|undo| !undo.is_empty());
    let summary = prepping.summary_for(&doc);
    rsx! {
        div { class: "prep-head",
            h3 { class: "prep-name ellipsis", "{doc.name}" }
            crate::ui::sets::SetMenu { key: "{doc.id}", id: doc.id, name: doc.name.clone(), empty: doc.tracks.is_empty() }
            if let Some(words) = slot_line(&doc, summary.as_ref()) {
                span { class: "prep-slot", "{words}" }
            }
            checks::ChecklistRow { summary }
            {children}
            button {
                class: "chip prep-undo",
                disabled: !undoable || drafting,
                onclick: move |_| prepping.undo(),
                "undo"
            }
            {end}
        }
        if let Some(said) = (prepping.said)() {
            p { class: "section-status muted", "{said}" }
        }
    }
}

/// The line beside the set's name: its slot and, once known, its size and
/// length, "21:00–23:00 · 49 tracks · 2 h 05 min".
fn slot_line(doc: &SetDoc, summary: Option<&SetSummary>) -> Option<String> {
    let slot = doc.slot.as_ref().map(|slot| crate::ui::sets::slot_words(slot, None));
    let size = summary.map(crate::ui::sets::size_words);
    match (slot, size) {
        (None, None) => None,
        (Some(one), None) | (None, Some(one)) => Some(one),
        (Some(slot), Some(size)) => Some(format!("{slot} · {size}")),
    }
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
        let laid = layout(&doc, &starts(&doc), &|_| None, Zoom::Night, 1000.0);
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
            assert_eq!(said, "«Late»: Your last change stopped halfway, and Undo takes it back. The set was changed elsewhere.");
        })
        .await;
    }

    /// A move asked for behind another change goes on in its own set; *Fix all I
    /// can*, which stops once its set is left, says that it did not start.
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
    }

    impl Fake {
        pub fn new(doc: SetDoc) -> Self {
            Fake { doc: RefCell::new(doc), asked: RefCell::default(), edits: RefCell::default(), drafts: RefCell::default(), elsewhere: RefCell::default(), fixes: RefCell::default() }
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

    /// A crowded night on a phone opens an hour at a time, except on
    /// Brief, which keeps the whole night in view to shape it.
    #[test]
    fn brief_keeps_the_whole_night_in_view() {
        let bar = |x| Bar { from: 1, to: 2, x, level: Level::Ok, why: None, seam: false, fine: false };
        let crowded = [bar(0.0), bar(3.0)];
        assert_eq!(opens_on(false, Zoom::Night, 360.0, &crowded), Some(Zoom::Minutes(60)));
        assert_eq!(opens_on(true, Zoom::Night, 360.0, &crowded), None);
        assert_eq!(opens_on(false, Zoom::Night, FIRST_WIDTH, &crowded), None, "not measured yet");
        assert_eq!(opens_on(false, Zoom::Minutes(20), 360.0, &crowded), None, "a zoom already taken");
        assert_eq!(opens_on(false, Zoom::Night, 360.0, &[bar(0.0), bar(300.0)]), None);
    }

    /// The risky transitions are counted on Check's head, to step through;
    /// one called fine is not.
    #[test]
    fn the_risky_transitions_are_counted() {
        let bar = |level| Bar { from: 1, to: 2, x: 0.0, level, why: None, seam: false, fine: false };
        let fine = Bar { fine: true, ..bar(Level::Risky) };
        let bars = [bar(Level::Smooth), bar(Level::Risky), bar(Level::Ok), bar(Level::Risky), fine];
        assert_eq!(risky_words(&bars), Some("2 risky".to_string()), "one called fine is not counted");
        assert_eq!(risky_words(&bars[..1]), None);
        // Said once: not beside the arrows when the checklist row says it.
        let counted = SetSummary { risky: 2, ..SetSummary::default() };
        assert_eq!(stepper_count(&bars, Some(&counted)), None);
        assert_eq!(stepper_count(&bars, None), Some("2 risky".to_string()), "while the summary is checked");
        assert_eq!(stepper_count(&bars, Some(&SetSummary::default())), Some("2 risky".to_string()), "a summary from before the edit");
    }
}
