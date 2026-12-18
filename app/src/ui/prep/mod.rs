//! Prep, the Set screen's planning, at the step chosen on the steps bar,
//! see `steps`: the open set's night laid out
//! against the clock, see `timeline`, under a header that sums it up
//! ("23:00–02:00 · 41 tracks"), the risky transitions counted with ‹ ›
//! to step through them, its shape, *Draft the set* or *Draft again* and
//! *crate only*, and the zoom. Under the timeline, the
//! transition chosen on it; beside it, the set's crate. A set without a
//! slot, a former saved mix, counts from 0:00 and has no curve to draft to
//! until it is given one.
//!
//! Prep edits the saved set, never what is playing: every change is one
//! `SetEdit` sent with the revision the set was read at, and a set changed
//! elsewhere meanwhile is reloaded rather than merged. Edits go one at a
//! time, each against the set as the one before left it, and each can be
//! undone, see `undo`. A draft is a job on the server, followed until it
//! is done. All of it goes through a `SetStore`, the server's sets in the
//! app and a fake in the tests.

mod brief;
mod crate_panel;
mod editor;
pub mod layout;
pub mod steps;
mod timeline;
pub mod undo;

use super::dj_shape::briefs_of;
use super::player::Player;
use crate::api::{MixBrief, SetEditRequest, TrackMeta};
use crate::backend::sets_client::{DraftState, DraftStatus, Edited};
use crate::backend::{backend, Remote};
use anyhow::Result;
use dioxus::prelude::*;
use dioxus::core::spawn_forever;
use layout::{clock, first_zoom, layout, shape_of, step_risky, Bar, Zoom, BARS_APART};
use std::collections::HashMap;
use stelly_core::api::SetSummary;
use stelly_core::mixing::Level;
use stelly_core::sets::{starts, Curve, SetDoc, SetEdit, Shape, Slot};
use timeline::Timeline;
use undo::{edit_with_undo, undo_last, PrepUndo, UNDO};

pub use steps::{Step, StepsBar, STEP};

/// The set Prep shows, by its id; Library → Sets opens one here.
pub static OPEN_SET: GlobalSignal<Option<i64>> = Signal::global(|| None);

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

/// Held while an edit is sent, so edits go one at a time, each against the
/// set as the one before left it.
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What Prep says when an edit was refused because the set had changed.
pub const CHANGED_ELSEWHERE: &str = "changed elsewhere — reloaded";

/// How often a running draft is asked how far it has got.
const DRAFT_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// The zooms offered: the whole night, an hour, and about twenty minutes.
const ZOOMS: [(Zoom, &str); 3] = [(Zoom::Night, "night"), (Zoom::Minutes(60), "1 h"), (Zoom::Minutes(20), "20 min")];

/// How often the open set's summary is asked again, besides on every edit.
const SUMMARY_POLL: std::time::Duration = std::time::Duration::from_secs(30);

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

/// Gives the set a new curve and, once that is saved, drafts it again to
/// follow it; a set changed meanwhile is reloaded and not drafted.
pub async fn reshape<S: SetStore>(store: &S, doc: &SetDoc, curve: Curve) -> Result<(SetDoc, Option<&'static str>)> {
    edit_then_draft(store, doc, SetEdit::Curve { curve: Some(curve) }).await
}

/// Whether the set has what a draft needs, a slot and a curve.
pub fn draftable(doc: &SetDoc) -> bool {
    doc.slot.is_some() && doc.curve.is_some()
}

/// Makes `edit` and, once it is saved, drafts the set again around it, as
/// a curve reshaped or a track moved to a time asks; a set changed
/// meanwhile is reloaded and not drafted, nor one with no slot to draft.
pub async fn edit_then_draft<S: SetStore>(store: &S, doc: &SetDoc, edit: SetEdit) -> Result<(SetDoc, Option<&'static str>)> {
    let (doc, said) = send(store, doc, edit).await?;
    if said.is_none() && draftable(&doc) {
        if let Some(current) = store.draft(doc.id, doc.revision).await? {
            return Ok((current, Some(CHANGED_ELSEWHERE)));
        }
    }
    Ok((doc, said))
}

/// Follows the set's draft until it ends, telling `progress` how far it
/// has got: the set as drafted, or `None` when it was stopped.
pub async fn follow_draft<S: SetStore>(store: &S, id: i64, mut progress: impl FnMut(f32)) -> Result<Option<SetDoc>> {
    loop {
        let status = store.draft_status(id).await?;
        match status.state {
            DraftState::Running => progress(status.progress),
            DraftState::Done => return Ok(status.doc),
            DraftState::Cancelled => return Ok(None),
            DraftState::Failed => anyhow::bail!("the draft failed"),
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

/// A length of time, "1 h 10 min" or "40 min".
fn span_words(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// The header's summary of the set: its slot or its length, how many
/// tracks, and how far it is rendered when that is known (`rendered`, 0..1
/// of the set); for a set that falls short of its slot, where it ends and
/// by how much: "23:00–02:00 · 41 tracks · rendered to 23:48". The risky
/// transitions are counted beside it, see `risky_words`.
pub fn header_words(doc: &SetDoc, starts: &[f64], rendered: Option<f32>) -> String {
    let length = match (starts.last(), doc.lengths.last()) {
        (Some(start), Some(Some(last))) if doc.lengths.len() == doc.tracks.len() => start + last,
        (Some(start), _) => start + stelly_core::mixing::UNKNOWN_LENGTH,
        (None, _) => 0.0,
    };
    let at = |seconds: f64| match &doc.slot {
        Some(slot) => clock(u32::from(slot.start) + (seconds / 60.0).round() as u32),
        None => {
            let minutes = (seconds / 60.0).round() as u32;
            format!("{}:{:02}", minutes / 60, minutes % 60)
        }
    };
    let mut parts = vec![match &doc.slot {
        Some(slot) => format!("{}–{}", clock(u32::from(slot.start)), clock(u32::from(slot.end))),
        None => span_words(length),
    }];
    parts.push(match doc.tracks.len() {
        1 => "1 track".into(),
        count => format!("{count} tracks"),
    });
    if let (Some(slot), Some(short)) = (&doc.slot, doc.short_by) {
        parts.push(format!("ends {} · {short} min short", clock(u32::from(slot.end) + 24 * 60 - short)));
    }
    match rendered {
        _ if doc.tracks.is_empty() => {}
        Some(done) if done >= 1.0 => parts.push("rendered".into()),
        Some(done) if done > 0.0 => parts.push(format!("rendered to {}", at(f64::from(done) * length))),
        Some(_) => parts.push("waiting to render".into()),
        None => {}
    }
    parts.join(" · ")
}

/// How many of the transitions are risky and not fine as is, "2 risky", when any are: the
/// header's button that steps to the next.
pub fn risky_words(bars: &[Bar]) -> Option<String> {
    let risky = bars.iter().filter(|bar| bar.level == Level::Risky && !bar.fine).count();
    (risky > 0).then(|| format!("{risky} risky"))
}

/// What the space under the timeline says while nothing is chosen on it:
/// for a set with no tracks yet, how to fill it.
pub fn editor_hint(doc: &SetDoc) -> &'static str {
    match (doc.tracks.is_empty(), draftable(doc)) {
        (false, _) => "Click a transition to edit how it goes, or a track for its card.",
        (true, true) => "No tracks yet: add your picks to the crate, then Draft the set to plan the night around them.",
        (true, false) => "No tracks yet: add your picks to the crate, and give the set a slot to draft it.",
    }
}

/// The open set, what Prep says of it, how far its draft has got, and its
/// summary: shared by the steps bar, the timeline, the editor and the crate.
#[derive(Clone, Copy, PartialEq)]
pub struct Prepping {
    pub doc: Signal<Option<SetDoc>>,
    pub said: Signal<Option<String>>,
    /// 0..1 while a draft runs.
    pub drafting: Signal<Option<f32>>,
    /// The open set's summary, as last asked of the server.
    pub summary: Signal<Option<SetSummary>>,
    /// Whether the open set's summary has been asked for, answered or not.
    pub summary_in: Signal<bool>,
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
        let mut this = self;
        spawn_forever(async move {
            let _saving = SAVING.lock().await;
            let Some(doc) = this.doc.peek().clone() else { return };
            let mut undo = undo_of(doc.id);
            let (now, said) = edit_with_undo(backend(), &mut undo, &doc, edits).await;
            keep_undo(doc.id, undo);
            let open = *OPEN_SET.peek() == Some(now.id);
            let shown = now.clone();
            this.settle(now, said);
            if open {
                then(&shown);
            }
        });
    }

    /// Undoes the last edit to the open set.
    pub fn undo(self) {
        let mut this = self;
        spawn_forever(async move {
            let _saving = SAVING.lock().await;
            let Some(doc) = this.doc.peek().clone() else { return };
            let mut undo = undo_of(doc.id);
            let undone = undo_last(backend(), &mut undo, &doc).await;
            keep_undo(doc.id, undo);
            if let Some((now, said)) = undone {
                this.settle(now, said);
            }
        });
    }

    /// Shows the set as an edit left it, when it is still the one open.
    fn settle(&mut self, doc: SetDoc, said: Option<String>) {
        note_revision(&doc, true);
        if *OPEN_SET.peek() == Some(doc.id) {
            self.doc.set(Some(doc));
            self.said.set(said);
        }
    }

    /// Drafts the open set again, following the draft until it is done; the
    /// set before it is one undo step.
    pub fn draft(self) {
        spawn(async move {
            let Some(doc) = self.doc.peek().clone() else { return };
            let started = backend().draft(doc.id, doc.revision).await;
            if matches!(started, Ok(None)) {
                let mut undo = undo_of(doc.id);
                undo.push(doc.clone());
                keep_undo(doc.id, undo);
            }
            self.follow(doc.id, started).await;
        });
    }

    /// Gives the open set a new curve, then drafts it to follow it, the two
    /// one undo step.
    pub fn reshape(self, curve: Curve) {
        self.edit_then_draft(SetEdit::Curve { curve: Some(curve) });
    }

    /// Makes `edit` to the open set, then drafts it again around it, the
    /// two one undo step: see `edit_then_draft`.
    pub fn edit_then_draft(self, edit: SetEdit) {
        let mut this = self;
        spawn(async move {
            let saving = SAVING.lock().await;
            let Some(doc) = this.doc.peek().clone() else { return };
            let mut undo = undo_of(doc.id);
            let (now, said) = edit_with_undo(backend(), &mut undo, &doc, vec![edit]).await;
            keep_undo(doc.id, undo);
            let reshaped = said.is_none() && draftable(&now);
            let (id, revision) = (now.id, now.revision);
            this.settle(now, said);
            drop(saving);
            if reshaped {
                let started = backend().draft(id, revision).await;
                this.follow(id, started).await;
            }
        });
    }

    /// Stops the open set's draft, if one runs.
    pub fn stop_draft(self) {
        let mut said = self.said;
        spawn(async move {
            let Some(id) = self.doc.peek().as_ref().map(|doc| doc.id) else { return };
            if let Err(err) = stop_draft(backend(), id).await {
                said.set(Some(format!("{err:#}")));
            }
        });
    }

    async fn follow(mut self, id: i64, started: Result<Option<SetDoc>>) {
        match started {
            Err(err) => {
                self.said.set(Some(format!("{err:#}")));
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
        self.drafting.set(Some(0.0));
        let mut drafting = self.drafting;
        let drafted = follow_draft(backend(), id, |done| drafting.set(Some(done))).await;
        self.drafting.set(None);
        let mut undo = undo_of(id);
        let drafted = finish_draft(backend(), id, drafted, &mut undo).await;
        keep_undo(id, undo);
        match drafted {
            Ok(Some(doc)) if *OPEN_SET.peek() == Some(doc.id) => self.doc.set(Some(doc)),
            Ok(_) => {}
            Err(err) => self.said.set(Some(format!("{err:#}"))),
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
/// something to do. Provided to the Set screen, so the steps bar, Prep and
/// its parts share it.
pub fn use_prepping() -> Prepping {
    let doc = use_signal(|| None::<SetDoc>);
    let said = use_signal(|| None::<String>);
    let drafting = use_signal(|| None::<f32>);
    let summary = use_signal(|| None::<SetSummary>);
    let summary_in = use_signal(|| false);
    let prepping = use_context_provider(|| Prepping { doc, said, drafting, summary, summary_in });
    use_effect(move || {
        let Some(id) = OPEN_SET() else { return };
        let _ = RELOAD();
        let mut prepping = prepping;
        *CHOSEN.write() = None;
        *BLOCK.write() = None;
        // Another set: its summary is not in yet.
        if prepping.doc.peek().as_ref().map(|doc| doc.id) != Some(id) {
            prepping.summary.set(None);
            prepping.summary_in.set(false);
        }
        spawn(async move {
            match open_set(backend(), id).await {
                Ok(loaded) if *OPEN_SET.peek() == Some(id) => {
                    note_revision(&loaded, false);
                    prepping.doc.set(Some(loaded));
                    prepping.said.set(None);
                }
                Ok(_) => {}
                Err(err) => prepping.said.set(Some(format!("{err:#}"))),
            }
        });
    });
    // A track let go on a gap of the timeline goes in there.
    use_effect(move || {
        if let Some((track, at)) = DROPPED() {
            *DROPPED.write() = None;
            let edit = prepping.doc.peek().as_ref().and_then(|doc| drop_edit(doc, track, at));
            if let Some(edit) = edit {
                prepping.edit(edit);
            }
        }
    });
    // The summary, asked again on every edit and every `SUMMARY_POLL`.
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
        let Some((id, _)) = shown() else { return };
        let mut prepping = prepping;
        spawn(async move {
            let asked = summary_of(id).await;
            if *OPEN_SET.peek() == Some(id) {
                if asked.is_some() {
                    prepping.summary.set(asked);
                }
                prepping.summary_in.set(true);
            }
        });
    });
    // Once the open set and its summary are in, with no step chosen, land
    // where there is something to do.
    use_effect(move || {
        if STEP().is_some() || !summary_in() {
            return;
        }
        let open = OPEN_SET();
        let doc = doc.read();
        let Some(doc) = doc.as_ref().filter(|doc| Some(doc.id) == open) else { return };
        let summary = summary.read();
        let left = steps::to_check(doc, summary.as_ref().filter(|summary| summary.id == doc.id));
        *STEP.write() = Some(steps::landing(doc, &left));
    });
    prepping
}

/// Prep: the open set at the step chosen, Brief's own view, see `brief`, or
/// the whole night for the steps not yet given one. Shown only with a set
/// open, see `dj::DjScreen`.
#[component]
pub fn Prep() -> Element {
    let Prepping { doc, said, .. } = use_context::<Prepping>();
    let open = OPEN_SET();
    match doc() {
        Some(doc) if Some(doc.id) == open => match STEP() {
            Some(Step::Brief) => rsx! { brief::BriefStep { doc } },
            _ => rsx! { Night { doc } },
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
pub(super) struct NightData {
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
}

impl NightData {
    pub fn brief(&self, id: i64) -> Option<&MixBrief> {
        self.briefs.iter().find(|brief| brief.track_id == id)
    }

    /// A track's title, "…" until it is known.
    pub fn title(&self, id: i64) -> String {
        self.titles.get(&id).map(|meta| meta.title.clone()).unwrap_or_else(|| "…".into())
    }
}

/// The open set `doc`'s night, for any step that shows it: its tracks'
/// energy, key and titles, asked for, when each starts, and the night laid
/// out at the zoom chosen and the width measured, which on a phone, for a
/// night whose bars would run together, opens an hour at a time until a
/// zoom is chosen; with its summary and the tracks that can't play.
pub(super) fn use_night(doc: &SetDoc) -> NightData {
    let prepping = use_context::<Prepping>();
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
    let opens_on = (zoom() == Zoom::Night && width() != FIRST_WIDTH).then(|| first_zoom(&laid.bars, width()));
    use_effect(use_reactive!(|opens_on| {
        if let Some(first) = opens_on.filter(|first| *first != Zoom::Night) {
            if !*zoom_chosen.peek() {
                zoom.set(first);
            }
        }
    }));

    let summary = (prepping.summary)().filter(|summary| summary.id == doc.id);
    let unplayable = steps::unplayables_in(doc, summary.as_ref()).into_iter().map(|unplayable| unplayable.track).collect();
    NightData { briefs, titles, names, starts, laid, zoom, zoom_chosen, width, summary, unplayable }
}

/// The timeline's scroller, which measures the width the night is laid out
/// to; it fits the whole night when `fit`, else scrolls.
#[component]
pub(super) fn NightScroll(width: Signal<f32>, fit: bool, children: Element) -> Element {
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

/// The head of every step: the set's name, what the step puts beside it,
/// undo, then `end`; and under it what Prep last said.
#[component]
pub(super) fn PrepHead(doc: SetDoc, children: Element, end: Option<Element>) -> Element {
    let prepping = use_context::<Prepping>();
    let drafting = (prepping.drafting)().is_some();
    let undoable = UNDO.read().get(&doc.id).is_some_and(|undo| !undo.is_empty());
    rsx! {
        div { class: "prep-head",
            h3 { class: "prep-name ellipsis", "{doc.name}" }
            {children}
            button {
                class: "chip prep-undo",
                disabled: !undoable || drafting,
                title: "undo the last edit",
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

/// The open set's header, timeline, editor and crate.
#[component]
fn Night(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    let player = use_context::<Player>();
    let mut giving = use_signal(|| false);
    let night = use_night(&doc);
    let (mut zoom, mut zoom_chosen) = (night.zoom, night.zoom_chosen);
    let (titles, starts, laid, unplayable) = (&night.titles, &night.starts, &night.laid, &night.unplayable);

    // A line at the clock time, while the night is on and this set is the
    // one started and playing.
    let started = player.set.read().as_ref().is_some_and(|set| set.id == doc.id && !set.ended);
    let mut now = use_signal(|| None::<i64>);
    use_future(move || async move {
        loop {
            now.set(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|since| since.as_secs() as i64));
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    // How far the server has rendered the set, from its summary, asked
    // again every so often and whenever the set changes.
    let listed = night.summary.clone();
    let summary = header_words(&doc, starts, listed.as_ref().and_then(|set| set.render));
    // Why it can't be rendered, a track that can't be fetched named, to
    // choose it on the timeline and swap it.
    let failed = listed.as_ref().and_then(|set| {
        let named = set.unplayable.and_then(|unplayable| titles.get(&unplayable.track)).map(|meta| (meta.title.clone(), meta.artist.clone()));
        super::sets::failure_line(set, named.as_ref())
    });
    let now_x = doc
        .slot
        .as_ref()
        .zip(now())
        .and_then(|(slot, now)| slot.minute_now(now))
        .filter(|_| started)
        .map(|minute| laid.x_at(f64::from(minute) * 60.0));

    let shape = doc.curve.as_ref().and_then(shape_of);
    let drafting = (prepping.drafting)();
    let crate_only = doc.crate_only;
    let chosen = CHOSEN().and_then(|to| laid.bars.iter().find(|bar| bar.to == to).cloned());
    let title = |id: i64| night.title(id);
    // The card of the track clicked, while it is still in the set.
    let picked = BLOCK().filter(|id| doc.tracks.iter().any(|row| row.id == *id));
    let card = picked.and_then(|id| {
        let row = doc.tracks.iter().position(|row| row.id == id)?;
        let at = editor::at_words(&doc, (starts.get(row).copied().unwrap_or(0.0) / 60.0).round() as u32);
        Some((id, doc.tracks[row].open, at, titles.get(&id).cloned(), night.brief(id).cloned()))
    });
    // What a swap just came to, while the track it put in is chosen.
    let swapped_note = SWAPPED().filter(|track| CHOSEN() == Some(*track)).map(|track| editor::swap_note(&title(track), &laid.bars, track));

    // Stepping to a risky transition chooses it; on a night whose
    // transitions run together, an hour at a time, so it can be told apart.
    let crowded = laid.bars.windows(2).any(|pair| (pair[1].x - pair[0].x).abs() < BARS_APART);
    let mut go_to = move |to: i64| {
        if zoom() == Zoom::Night && crowded {
            zoom.set(Zoom::Minutes(60));
        }
        choose(to);
    };
    let mut step = move |bars: &[Bar], forward: bool| {
        if let Some(to) = step_risky(bars, CHOSEN(), forward) {
            go_to(to);
        }
    };
    // Once the chosen transition is laid out where it is asked to be shown,
    // the timeline is scrolled to have it in the middle, once an ask.
    let chosen_x = chosen.as_ref().map(|bar| bar.x);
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

    rsx! {
        div { class: "prep",
            PrepHead {
                doc: doc.clone(),
                end: rsx! {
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
                },
                span { class: "prep-summary muted", "{summary}" }
                if let Some(risky) = risky_words(&laid.bars) {
                    span { class: "prep-risky",
                        button {
                            class: "chip prep-risky-step",
                            title: "the risky transition before",
                            onclick: {
                                let bars = laid.bars.clone();
                                move |_| step(&bars, false)
                            },
                            "‹"
                        }
                        button {
                            class: "chip prep-risky-count",
                            title: "go to the next risky transition",
                            onclick: {
                                let bars = laid.bars.clone();
                                move |_| step(&bars, true)
                            },
                            "{risky}"
                        }
                        button {
                            class: "chip prep-risky-step",
                            title: "the next risky transition",
                            onclick: {
                                let bars = laid.bars.clone();
                                move |_| step(&bars, true)
                            },
                            "›"
                        }
                    }
                }
                if doc.slot.is_some() {
                    select {
                        class: "source-select prep-shape",
                        title: "the shape of the night's energy: choosing one drafts the set again to follow it",
                        disabled: drafting.is_some(),
                        onchange: move |event| {
                            if let Some(shape) = SHAPES.into_iter().find(|shape| shape_words(*shape) == event.value()) {
                                prepping.reshape(Curve::preset(shape));
                            }
                        },
                        if shape.is_none() {
                            option { selected: true, disabled: true, "drawn by hand" }
                        }
                        for each in SHAPES {
                            option { selected: shape == Some(each), value: shape_words(each), "{shape_words(each)}" }
                        }
                    }
                    button {
                        class: "chip primary prep-draft",
                        disabled: drafting.is_some(),
                        title: "plan the night from the crate and the space, following the curve; your own and locked tracks stay",
                        onclick: move |_| prepping.draft(),
                        match drafting {
                            Some(done) => format!("drafting {}%", (done * 100.0).round() as u32),
                            None if doc.tracks.is_empty() => "Draft the set".to_string(),
                            None => "Draft again".to_string(),
                        }
                    }
                    if drafting.is_some() {
                        button {
                            class: "chip",
                            title: "stop drafting; the tracks stay as they were",
                            onclick: move |_| prepping.stop_draft(),
                            "cancel"
                        }
                    }
                    button {
                        class: if crate_only { "chip active" } else { "chip" },
                        title: if crate_only { "drafting from the crate alone: click to draft from the whole space too" } else { "draft from the crate alone, not the whole space" },
                        onclick: move |_| prepping.edit(SetEdit::CrateOnly { on: !crate_only }),
                        "crate only"
                    }
                } else if giving() {
                    super::sets::SlotForm {
                        chosen: move |(slot, shape): (Slot, Shape)| {
                            giving.set(false);
                            prepping.edits(slot_edits(slot, shape));
                        },
                        close: move |_| giving.set(false),
                    }
                } else {
                    span { class: "muted prep-no-slot", "No slot yet: give it one to draft" }
                    button { class: "chip", onclick: move |_| giving.set(true), "Give it a slot" }
                }
            }
            if let Some(failed) = failed {
                if let Some(track) = unplayable.first().copied() {
                    button {
                        class: "prep-unplayable ellipsis",
                        title: "choose it on the timeline, to swap it",
                        onclick: {
                            let doc = doc.clone();
                            move |_| match layout::focus_on(&doc, track) {
                                layout::Focus::Transition(to) => go_to(to),
                                layout::Focus::Card(track) => *BLOCK.write() = Some(track),
                                layout::Focus::Nothing => {}
                            }
                        },
                        "{failed}"
                    }
                } else {
                    p { class: "prep-unplayable ellipsis", "{failed}" }
                }
            }
            div { class: "prep-body",
                div { class: "prep-main",
                    NightScroll { width: night.width, fit: zoom() == Zoom::Night,
                        Timeline { laid: laid.clone(), names: night.names.clone(), now_x, chosen: chosen.as_ref().map(|bar| bar.to), picked, curve: doc.curve.clone(), unplayable: unplayable.clone(), shaping: true }
                    }
                    // The editor of the chosen transition, or the card of
                    // the track clicked.
                    div { class: "prep-editor",
                        if let Some((track, open, at, meta, brief)) = card {
                            editor::BlockCard { key: "{track}", track, open, at, meta, brief }
                        } else if let Some(bar) = chosen {
                            editor::Editor {
                                swapped: swapped_note,
                                key: "{bar.from}-{bar.to}",
                                from_title: title(bar.from),
                                to_title: title(bar.to),
                                next_title: doc.tracks.iter().position(|row| row.id == bar.to).and_then(|at| doc.tracks.get(at + 1)).map(|row| title(row.id)),
                                bar,
                                doc: doc.clone(),
                            }
                        } else {
                            p { class: "muted", "{editor_hint(&doc)}" }
                        }
                    }
                }
                aside { class: "prep-crate",
                    crate_panel::MyTracks { doc: doc.clone(), starts: starts.clone(), titles: titles.clone() }
                }
            }
        }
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

    /// A store holding one set, refusing edits made against an older
    /// revision as the server does, and noting what it was asked.
    pub(in crate::ui::prep) struct Fake {
        pub doc: RefCell<SetDoc>,
        pub asked: RefCell<Vec<String>>,
        /// The edits made, in order.
        pub edits: RefCell<Vec<SetEdit>>,
        pub drafts: RefCell<Vec<DraftStatus>>,
    }

    impl Fake {
        pub fn new(doc: SetDoc) -> Self {
            Fake { doc: RefCell::new(doc), asked: RefCell::default(), edits: RefCell::default(), drafts: RefCell::default() }
        }
    }

    impl SetStore for Fake {
        async fn load(&self, _: i64) -> Result<SetDoc> {
            Ok(self.doc.borrow().clone())
        }

        async fn edit(&self, _: i64, revision: u64, edit: &SetEdit) -> Result<Edited> {
            self.asked.borrow_mut().push(format!("edit at {revision}"));
            let mut doc = self.doc.borrow_mut();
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
    async fn releasing_a_handle_saves_the_curve_then_drafts() {
        let store = Fake::new(set());
        let mut curve = Curve::preset(Shape::WarmUpPeakClose);
        curve.set_point(2, 0.6, 1.0);
        let (doc, said) = reshape(&store, &set(), curve.clone()).await.unwrap();
        assert_eq!((doc.curve, doc.revision, said), (Some(curve), 6, None));
        assert_eq!(*store.asked.borrow(), ["edit at 5", "draft at 6"]);
    }

    /// A block dragged to a new time is an anchor there, and the night is
    /// drafted again around it, so it moves rather than snapping back
    /// with a cut either side.
    #[tokio::test]
    async fn moving_a_track_drafts_the_set_around_it() {
        let tracks = (1..=3).map(|id| stelly_core::sets::SetTrack { id, open: true, ..Default::default() }).collect();
        let doc = SetDoc { tracks, ..set() };
        let store = Fake::new(doc.clone());
        let (moved, said) = edit_then_draft(&store, &doc, SetEdit::Move { track: 2, to_minute: 40 }).await.unwrap();
        assert_eq!((moved.revision, said), (6, None));
        assert_eq!(*store.asked.borrow(), ["edit at 5", "draft at 6"]);
        // Without a slot there is nothing to draft towards.
        let unslotted = SetDoc { slot: None, ..doc };
        let store = Fake::new(unslotted.clone());
        edit_then_draft(&store, &unslotted, SetEdit::Move { track: 2, to_minute: 40 }).await.unwrap();
        assert_eq!(*store.asked.borrow(), ["edit at 5"]);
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
    async fn a_curve_on_a_set_changed_elsewhere_reloads_and_does_not_draft() {
        let store = Fake::new(SetDoc { revision: 8, name: "Saturday, moved".into(), ..set() });
        let (doc, said) = reshape(&store, &set(), Curve::preset(Shape::Steady)).await.unwrap();
        assert_eq!((doc.name.as_str(), doc.revision, said), ("Saturday, moved", 8, Some(CHANGED_ELSEWHERE)));
        assert_eq!(*store.asked.borrow(), ["edit at 5"]);
    }

    #[tokio::test]
    async fn a_draft_is_followed_until_it_is_done() {
        let store = Fake::new(set());
        let drafted = SetDoc { revision: 6, ..set() };
        *store.drafts.borrow_mut() = vec![
            DraftStatus { state: DraftState::Running, progress: 0.4, doc: None },
            DraftStatus { state: DraftState::Done, progress: 1.0, doc: Some(drafted.clone()) },
        ];
        let mut seen = Vec::new();
        let got = follow_draft(&store, 3, |done| seen.push(done)).await.unwrap();
        assert_eq!((got, seen), (Some(drafted), vec![0.4]));
        *store.drafts.borrow_mut() = vec![DraftStatus { state: DraftState::Cancelled, ..DraftStatus::default() }];
        assert_eq!(follow_draft(&store, 3, |_| {}).await.unwrap(), None);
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

    /// An empty set's hint says how to fill it, not how to edit what is
    /// not there.
    #[test]
    fn an_empty_set_says_how_to_fill_it() {
        let empty = set();
        assert_eq!(editor_hint(&empty), "No tracks yet: add your picks to the crate, then Draft the set to plan the night around them.");
        assert_eq!(editor_hint(&SetDoc { slot: None, curve: None, ..set() }), "No tracks yet: add your picks to the crate, and give the set a slot to draft it.");
        let filled = SetDoc { tracks: vec![SetTrack { id: 1, ..SetTrack::default() }], ..set() };
        assert_eq!(editor_hint(&filled), "Click a transition to edit how it goes, or a track for its card.");
    }

    #[test]
    fn the_header_sums_the_night_up() {
        let mut doc = set();
        doc.tracks = (1..=41).map(|id| SetTrack { id, ..SetTrack::default() }).collect();
        doc.lengths = vec![Some(240.0); 41];
        let starts: Vec<f64> = (0..41).map(|i| f64::from(i) * 240.0).collect();
        let bar = |level| Bar { from: 1, to: 2, x: 0.0, level, why: None, seam: false, fine: false };
        let fine = Bar { fine: true, ..bar(Level::Risky) };
        let bars = [bar(Level::Smooth), bar(Level::Risky), bar(Level::Ok), bar(Level::Risky), fine];
        // The risky ones are counted beside it, to step through.
        assert_eq!(header_words(&doc, &starts, None), "23:00–02:00 · 41 tracks");
        assert_eq!(risky_words(&bars), Some("2 risky".to_string()), "one called fine is not counted");
        assert_eq!(risky_words(&bars[..1]), None);
        // 41 four-minute tracks play 164 minutes; half of it is to 00:22.
        assert_eq!(header_words(&doc, &starts, Some(0.5)), "23:00–02:00 · 41 tracks · rendered to 00:22");
        // Nothing rendered yet is not "rendered to" the start.
        assert_eq!(header_words(&doc, &starts, Some(0.0)), "23:00–02:00 · 41 tracks · waiting to render");
        // An empty set has no render state.
        let empty = SetDoc { tracks: Vec::new(), lengths: Vec::new(), ..doc.clone() };
        assert_eq!(header_words(&empty, &[], Some(1.0)), "23:00–02:00 · 0 tracks");
        doc.short_by = Some(40);
        assert_eq!(header_words(&doc, &starts, Some(1.0)), "23:00–02:00 · 41 tracks · ends 01:20 · 40 min short · rendered");
        // Without a slot, its length.
        let doc = SetDoc { slot: None, curve: None, short_by: None, ..doc };
        assert_eq!(header_words(&doc, &starts, None), "2 h 44 min · 41 tracks");
    }
}
