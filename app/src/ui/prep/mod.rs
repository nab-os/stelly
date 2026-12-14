//! Prep, the Set screen's planning tab: the open set's night laid out
//! against the clock, see `timeline`, under a header that sums it up
//! ("23:00–02:00 · 41 tracks · 2 risky"), with its shape, *Draft the set*
//! or *Draft again* and *crate only*, and the zoom. Under the timeline, the
//! transition chosen on it; beside it, the set's crate. A set without a
//! slot, a former saved mix, counts from 0:00 and has no curve to draft to
//! until it is given one.
//!
//! Prep edits the saved set, never what is playing: every change is one
//! `SetEdit` sent with the revision the set was read at, and a set changed
//! elsewhere meanwhile is reloaded rather than merged. A draft is a job on
//! the server, followed until it is done. All of it goes through a
//! `SetStore`, the server's sets in the app and a fake in the tests.

pub mod layout;
mod timeline;

use super::dj_shape::briefs_of;
use super::player::Player;
use crate::api::{SetEditRequest, TrackMeta};
use crate::backend::sets_client::{DraftState, DraftStatus, Edited};
use crate::backend::{backend, Remote};
use anyhow::Result;
use dioxus::prelude::*;
use layout::{clock, layout, shape_of, Bar, Zoom};
use std::collections::HashMap;
use stelly_core::mixing::Level;
use stelly_core::sets::{starts, Curve, SetDoc, SetEdit, Shape};
use timeline::Timeline;

/// The set Prep shows, by its id; Library → Sets opens one here.
pub static OPEN_SET: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// The transition chosen on the timeline, by the track it goes into; the
/// editor under the timeline works on it.
pub static CHOSEN: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// What Prep says when an edit was refused because the set had changed.
pub const CHANGED_ELSEWHERE: &str = "changed elsewhere — reloaded";

/// How often a running draft is asked how far it has got.
const DRAFT_POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// The zooms offered: the whole night, an hour, and about twenty minutes.
const ZOOMS: [(Zoom, &str); 3] = [(Zoom::Night, "night"), (Zoom::Minutes(60), "1 h"), (Zoom::Minutes(20), "20 min")];

/// The width the timeline lays out to until it has been measured.
const FIRST_WIDTH: f32 = 1000.0;

/// Where sets are read, edited and drafted.
#[allow(async_fn_in_trait)] // used generically, never boxed
pub trait SetStore {
    async fn load(&self, id: i64) -> Result<SetDoc>;
    async fn edit(&self, id: i64, revision: u64, edit: &SetEdit) -> Result<Edited>;
    async fn draft(&self, id: i64, revision: u64) -> Result<()>;
    async fn draft_status(&self, id: i64) -> Result<DraftStatus>;
}

impl SetStore for Remote {
    async fn load(&self, id: i64) -> Result<SetDoc> {
        self.set(id).await
    }

    async fn edit(&self, id: i64, revision: u64, edit: &SetEdit) -> Result<Edited> {
        self.edit_set(id, &SetEditRequest { revision, edit: edit.clone() }).await
    }

    async fn draft(&self, id: i64, revision: u64) -> Result<()> {
        self.set_draft(id, revision).await
    }

    async fn draft_status(&self, id: i64) -> Result<DraftStatus> {
        self.set_draft_status(id).await
    }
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
    let (doc, said) = send(store, doc, SetEdit::Curve { curve: Some(curve) }).await?;
    if said.is_none() {
        store.draft(doc.id, doc.revision).await?;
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

/// A shape in words.
pub fn shape_words(shape: Shape) -> &'static str {
    match shape {
        Shape::WarmUpPeakClose => "warm-up → peak → close",
        Shape::Steady => "steady",
        Shape::BuildAllNight => "build all night",
        Shape::TwoPeaks => "two peaks",
    }
}

const SHAPES: [Shape; 4] = [Shape::WarmUpPeakClose, Shape::Steady, Shape::BuildAllNight, Shape::TwoPeaks];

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
/// tracks, how many risky transitions, and how far it is rendered when
/// that is known (`rendered`, 0..1 of the set); for a set that falls short
/// of its slot, where it ends and by how much: "23:00–02:00 · 41 tracks ·
/// 2 risky · rendered to 23:48".
pub fn header_words(doc: &SetDoc, starts: &[f64], bars: &[Bar], rendered: Option<f32>) -> String {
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
    let risky = bars.iter().filter(|bar| bar.level == Level::Risky).count();
    if risky > 0 {
        parts.push(format!("{risky} risky"));
    }
    if let (Some(slot), Some(short)) = (&doc.slot, doc.short_by) {
        parts.push(format!("ends {} · {short} min short", clock(u32::from(slot.end) + 24 * 60 - short)));
    }
    match rendered {
        Some(done) if done >= 1.0 => parts.push("rendered".into()),
        Some(done) if !doc.tracks.is_empty() => parts.push(format!("rendered to {}", at(f64::from(done.max(0.0)) * length))),
        _ => {}
    }
    parts.join(" · ")
}

/// The open set, what Prep says of it, and how far its draft has got:
/// shared by the timeline, the editor and the crate.
#[derive(Clone, Copy, PartialEq)]
pub struct Prepping {
    pub doc: Signal<Option<SetDoc>>,
    pub said: Signal<Option<String>>,
    /// 0..1 while a draft runs.
    pub drafting: Signal<Option<f32>>,
}

impl Prepping {
    /// Makes an edit to the open set, reloading it if it changed elsewhere.
    pub fn edit(self, edit: SetEdit) {
        let Some(doc) = self.doc.peek().clone() else { return };
        let mut this = self;
        spawn(async move {
            match send(backend(), &doc, edit).await {
                Ok((doc, said)) => {
                    this.doc.set(Some(doc));
                    this.said.set(said.map(str::to_string));
                }
                Err(err) => this.said.set(Some(format!("{err:#}"))),
            }
        });
    }

    /// Drafts the open set again, following the draft until it is done.
    pub fn draft(self) {
        let Some(doc) = self.doc.peek().clone() else { return };
        spawn(async move {
            let started = backend().draft(doc.id, doc.revision).await;
            self.follow(doc.id, started).await;
        });
    }

    /// Gives the open set a new curve, then drafts it to follow it.
    pub fn reshape(self, curve: Curve) {
        let Some(doc) = self.doc.peek().clone() else { return };
        let mut this = self;
        spawn(async move {
            match reshape(backend(), &doc, curve).await {
                Ok((doc, None)) => {
                    let id = doc.id;
                    this.doc.set(Some(doc));
                    this.said.set(None);
                    this.follow(id, Ok(())).await;
                }
                Ok((doc, Some(said))) => {
                    this.doc.set(Some(doc));
                    this.said.set(Some(said.into()));
                }
                Err(err) => this.said.set(Some(format!("{err:#}"))),
            }
        });
    }

    async fn follow(mut self, id: i64, started: Result<()>) {
        if let Err(err) = started {
            self.said.set(Some(format!("{err:#}")));
            return;
        }
        self.drafting.set(Some(0.0));
        let mut drafting = self.drafting;
        let drafted = follow_draft(backend(), id, |done| drafting.set(Some(done))).await;
        self.drafting.set(None);
        // A draft stopped by a newer edit, here or elsewhere, leaves the set
        // as that edit made it: read it again.
        let drafted = match drafted {
            Ok(None) => backend().load(id).await.map(Some),
            other => other,
        };
        match drafted {
            Ok(Some(doc)) if *OPEN_SET.peek() == Some(doc.id) => self.doc.set(Some(doc)),
            Ok(_) => {}
            Err(err) => self.said.set(Some(format!("{err:#}"))),
        }
    }
}

/// The Prep tab: the open set's night, or how to open one.
#[component]
pub fn Prep() -> Element {
    let doc = use_signal(|| None::<SetDoc>);
    let said = use_signal(|| None::<String>);
    let drafting = use_signal(|| None::<f32>);
    let prepping = use_context_provider(|| Prepping { doc, said, drafting });
    let open = OPEN_SET();
    use_effect(move || {
        let Some(id) = OPEN_SET() else { return };
        let mut prepping = prepping;
        *CHOSEN.write() = None;
        spawn(async move {
            match backend().load(id).await {
                Ok(loaded) if *OPEN_SET.peek() == Some(id) => {
                    prepping.doc.set(Some(loaded));
                    prepping.said.set(None);
                }
                Ok(_) => {}
                Err(err) => prepping.said.set(Some(format!("{err:#}"))),
            }
        });
    });
    let mut creating = use_signal(|| false);
    let Some(_) = open else {
        return rsx! {
            div { class: "prep",
                p { class: "muted prep-empty", "Open a set from Library → Sets, or start one." }
                div { class: "actions",
                    button { class: if creating() { "chip active" } else { "chip" }, onclick: move |_| creating.toggle(), "New set" }
                }
                // Making one opens it here, see `sets::open_in_prep`.
                if creating() {
                    super::sets::NewSetForm { done: move |_| creating.set(false) }
                }
            }
        };
    };
    match doc() {
        Some(doc) if Some(doc.id) == open => rsx! { Night { doc } },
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

/// The open set's header, timeline, editor and crate.
#[component]
fn Night(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    let player = use_context::<Player>();
    let mut zoom = use_signal(|| Zoom::Night);
    let mut width = use_signal(|| FIRST_WIDTH);

    // The tracks' energy and key, and their titles, for the set's tracks
    // and its crate.
    let mut ids: Vec<i64> = doc.tracks.iter().map(|row| row.id).chain(doc.crate_tracks.iter().map(|entry| entry.track)).collect();
    ids.sort_unstable();
    ids.dedup();
    let known = use_resource(use_reactive!(|ids| async move {
        let (briefs, metas) = futures_util::future::join(briefs_of(ids.clone()), backend().space_tracks(ids)).await;
        (briefs, metas.unwrap_or_default())
    }));
    let (briefs, metas) = known.read().clone().unwrap_or_default();
    let titles: HashMap<i64, TrackMeta> = metas.into_iter().map(|meta| (meta.track_id, meta)).collect();
    let brief = |id: i64| briefs.iter().find(|brief| brief.track_id == id);

    let starts = starts(&doc);
    let laid = layout(&doc, &starts, &|id| brief(id).and_then(|brief| brief.energy), &|id| brief(id).and_then(|brief| brief.camelot.clone()), zoom(), width());

    // A line at the clock time, while the night is on and one of its tracks
    // is playing.
    let playing = player.session().current().map(|track| track.id);
    let mut now = use_signal(|| None::<i64>);
    use_future(move || async move {
        loop {
            now.set(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().map(|since| since.as_secs() as i64));
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    // How far the server has rendered the set, asked again as the clock is.
    let rendered = use_resource(move || async move {
        let _ = now();
        let id = OPEN_SET()?;
        backend().sets().await.ok()?.into_iter().find(|set| set.id == id)?.render
    });
    let summary = header_words(&doc, &starts, &laid.bars, rendered.read().flatten());
    let now_x = doc
        .slot
        .as_ref()
        .zip(now())
        .and_then(|(slot, now)| slot.minute_now(now))
        .filter(|_| playing.is_some_and(|id| doc.tracks.iter().any(|row| row.id == id)))
        .map(|minute| laid.x_at(f64::from(minute) * 60.0));

    let shape = doc.curve.as_ref().and_then(shape_of);
    let drafting = (prepping.drafting)();
    let crate_only = doc.crate_only;
    let chosen = CHOSEN().and_then(|to| laid.bars.iter().find(|bar| bar.to == to).cloned());
    let title = |id: i64| titles.get(&id).map(|meta| meta.title.clone()).unwrap_or_else(|| "…".into());
    let chosen_words = chosen.as_ref().map(|bar| {
        let level = super::mix_next::level_words(bar.level);
        let why = bar.why.as_ref().map(|why| format!(": {why}")).unwrap_or_default();
        (format!("{} → {}", title(bar.from), title(bar.to)), format!("{level}{why}"), super::mix_next::level_class(bar.level))
    });
    let names: HashMap<i64, String> = titles.iter().map(|(id, meta)| (*id, meta.title.clone())).collect();
    let crate_rows: Vec<(i64, String, Option<String>)> = doc
        .crate_tracks
        .iter()
        .map(|entry| {
            let at = entry.anchor.map(|minute| match &doc.slot {
                Some(slot) => clock(u32::from(slot.start) + minute),
                None => format!("{}:{:02}", minute / 60, minute % 60),
            });
            (entry.track, title(entry.track), at)
        })
        .collect();

    rsx! {
        div { class: "prep",
            div { class: "prep-head",
                h3 { class: "prep-name ellipsis", "{doc.name}" }
                span { class: "prep-summary muted", "{summary}" }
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
                    button {
                        class: if crate_only { "chip active" } else { "chip" },
                        title: if crate_only { "drafting from the crate alone: click to draft from the whole space too" } else { "draft from the crate alone, not the whole space" },
                        onclick: move |_| prepping.edit(SetEdit::CrateOnly { on: !crate_only }),
                        "crate only"
                    }
                } else {
                    span { class: "muted prep-no-slot", "Give it a slot to draft" }
                }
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
            if let Some(said) = (prepping.said)() {
                p { class: "section-status muted", "{said}" }
            }
            div { class: "prep-body",
                div { class: "prep-main",
                    div {
                        class: if zoom() == Zoom::Night { "prep-scroll fit" } else { "prep-scroll" },
                        onresize: move |event| {
                            if let Ok(size) = event.get_content_box_size() {
                                if size.width > 0.0 {
                                    width.set(size.width as f32);
                                }
                            }
                        },
                        Timeline { laid: laid.clone(), names, now_x, chosen: chosen.as_ref().map(|bar| bar.to), curve: doc.curve.clone() }
                    }
                    // The editor of the chosen transition.
                    div { class: "prep-editor",
                        if let Some((pair, level, band)) = chosen_words {
                            div { class: "prep-editor-head",
                                span { class: "prep-dot {band}" }
                                b { "{pair}" }
                                span { class: "muted", "{level}" }
                            }
                        } else {
                            p { class: "muted", "Click a transition to see how it goes." }
                        }
                    }
                }
                aside { class: "prep-crate",
                    h4 { class: "muted", "Crate" }
                    if crate_rows.is_empty() {
                        p { class: "muted", "Nothing in the crate yet." }
                    }
                    ul {
                        for (track, name, at) in crate_rows {
                            li { key: "{track}", class: "prep-crate-row",
                                span { class: "ellipsis", "{name}" }
                                if let Some(at) = at {
                                    span { class: "muted", "{at}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use stelly_core::sets::{SetTrack, Slot};

    /// A store holding one set, refusing edits made against an older
    /// revision as the server does, and noting what it was asked.
    struct Fake {
        doc: RefCell<SetDoc>,
        asked: RefCell<Vec<String>>,
        drafts: RefCell<Vec<DraftStatus>>,
    }

    impl Fake {
        fn new(doc: SetDoc) -> Self {
            Fake { doc: RefCell::new(doc), asked: RefCell::default(), drafts: RefCell::default() }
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
            Ok(Edited::Done(doc.clone()))
        }

        async fn draft(&self, _: i64, revision: u64) -> Result<()> {
            self.asked.borrow_mut().push(format!("draft at {revision}"));
            Ok(())
        }

        async fn draft_status(&self, _: i64) -> Result<DraftStatus> {
            Ok(self.drafts.borrow_mut().remove(0))
        }
    }

    fn set() -> SetDoc {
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

    #[test]
    fn the_header_sums_the_night_up() {
        let mut doc = set();
        doc.tracks = (1..=41).map(|id| SetTrack { id, ..SetTrack::default() }).collect();
        doc.lengths = vec![Some(240.0); 41];
        let starts: Vec<f64> = (0..41).map(|i| f64::from(i) * 240.0).collect();
        let bar = |level| Bar { from: 1, to: 2, x: 0.0, level, why: None, seam: false };
        let bars = [bar(Level::Smooth), bar(Level::Risky), bar(Level::Ok), bar(Level::Risky)];
        assert_eq!(header_words(&doc, &starts, &bars, None), "23:00–02:00 · 41 tracks · 2 risky");
        // 41 four-minute tracks play 164 minutes; half of it is to 00:22.
        assert_eq!(header_words(&doc, &starts, &bars[..1], Some(0.5)), "23:00–02:00 · 41 tracks · rendered to 00:22");
        doc.short_by = Some(40);
        assert_eq!(header_words(&doc, &starts, &[], Some(1.0)), "23:00–02:00 · 41 tracks · ends 01:20 · 40 min short · rendered");
        // Without a slot, its length.
        let doc = SetDoc { slot: None, curve: None, short_by: None, ..doc };
        assert_eq!(header_words(&doc, &starts, &[], None), "2 h 44 min · 41 tracks");
    }
}
