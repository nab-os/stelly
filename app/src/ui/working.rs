//! The set being worked on, which is the one open, see `prep::OPEN_SET`: the
//! place every "+" in the app puts a track, as a crate track of that set ("My
//! tracks" on its steps), with a line to undo it. Kept on this device.
//!
//! What is in the set already, its tracks and its crate, is asked as it opens
//! and kept up as tracks are added here, so a row can say "in the set"
//! instead of offering to add it again.

use super::generate::failure;
use super::icons;
use super::library::{Library, View};
use super::prefs;
use super::prep::OPEN_SET;
use crate::api::SetSummary;
use crate::backend::backend;
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashSet;
use stelly_core::api::SetEditRequest;
use stelly_core::sets::{SetDoc, SetEdit, Source, SourceKind};

/// How long the line saying what was added stays.
const SAID_FOR: std::time::Duration = std::time::Duration::from_secs(8);

/// How often the set is asked about again.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);

/// How many of the last tracks added the card shows.
const RECENT: usize = 3;

/// What was put in the set: a track, or an artist or album to take a few from.
#[derive(Clone, PartialEq)]
pub enum Put {
    Track(i64),
    Source(SourceKind, String),
}

impl Put {
    fn edit(&self, title: &str) -> SetEdit {
        match self {
            Put::Track(track) => SetEdit::CrateAdd { track: *track, anchor: None },
            Put::Source(kind, id) => SetEdit::SourceAdd {
                source: Source { kind: *kind, id: id.clone(), name: title.to_string(), count: stelly_core::sets::SOURCE_COUNT },
            },
        }
    }

    fn undo(&self) -> SetEdit {
        match self {
            Put::Track(track) => SetEdit::CrateRemove { track: *track },
            Put::Source(kind, id) => SetEdit::SourceRemove { kind: *kind, id: id.clone() },
        }
    }
}

/// The last thing added, to say and to undo.
#[derive(Clone, PartialEq)]
pub struct Added {
    pub set: i64,
    pub put: Put,
    pub title: String,
    /// Said as failed, with nothing to undo.
    pub failed: Option<String>,
    stamp: u64,
}

#[derive(Clone, Copy)]
pub struct WorkingSet {
    pub id: Signal<Option<i64>>,
    pub summary: Signal<Option<SetSummary>>,
    /// Its tracks and crate tracks.
    pub holds: Signal<HashSet<i64>>,
    /// Its artists and albums.
    pub sources: Signal<HashSet<(SourceKind, String)>>,
    /// The last added here, newest first, with their titles.
    pub recent: Signal<Vec<(i64, String, Option<String>)>>,
    pub added: Signal<Option<Added>>,
    stamp: Signal<u64>,
}

impl Default for WorkingSet {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkingSet {
    pub fn new() -> Self {
        Self {
            id: Signal::new(prefs::Prefs::load().working_set),
            summary: Signal::new(None),
            holds: Signal::new(HashSet::new()),
            sources: Signal::new(HashSet::new()),
            recent: Signal::new(Vec::new()),
            added: Signal::new(None),
            stamp: Signal::new(0),
        }
    }

    /// Work on `open`, the set that is, or on none.
    fn follow(self, open: Option<i64>) {
        let mut this = self;
        if *this.id.peek() == open {
            return;
        }
        this.id.set(open);
        this.summary.set(None);
        this.holds.set(HashSet::new());
        this.sources.set(HashSet::new());
        this.recent.set(Vec::new());
        prefs::update(|prefs| prefs.working_set = open);
        this.refresh();
    }

    /// Ask again what the set is and holds. A set deleted since is let go. An
    /// answer that comes once another set is open is not about that one.
    pub fn refresh(self) {
        let Some(id) = *self.id.peek() else { return };
        let mut this = self;
        spawn_forever(async move {
            let sets = backend().sets().await;
            if *this.id.peek() != Some(id) {
                return;
            }
            if let Ok(sets) = sets {
                match sets.into_iter().find(|set| set.id == id) {
                    Some(set) => this.summary.set(Some(set)),
                    None => {
                        close(id);
                        return;
                    }
                }
            }
            let doc = backend().set(id).await;
            if *this.id.peek() != Some(id) {
                return;
            }
            if let Ok(doc) = doc {
                this.holds.set(held(&doc));
                this.sources.set(doc.sources.iter().map(|source| (source.kind, source.id.clone())).collect());
            }
        });
    }

    pub fn holds_track(&self, track: i64) -> bool {
        self.holds.read().contains(&track)
    }

    pub fn holds_source(&self, kind: SourceKind, id: &str) -> bool {
        self.sources.read().contains(&(kind, id.to_string()))
    }

    /// Put `track` in the set's crate, and say so with a way back.
    pub fn add(self, track: i64, title: String) {
        self.put(Put::Track(track), title);
    }

    /// Have the set take a few of an artist's or an album's tracks, and say
    /// so with a way back.
    pub fn add_source(self, kind: SourceKind, id: String, name: String) {
        self.put(Put::Source(kind, id), name);
    }

    fn put(self, put: Put, title: String) {
        let Some(set) = *self.id.peek() else { return };
        let mut this = self;
        this.hold(&put, true);
        spawn_forever(async move {
            let done = async {
                let doc = backend().set(set).await?;
                backend().edit_set(set, &SetEditRequest { revision: doc.revision, edit: put.edit(&title) }).await?.done()
            }
            .await;
            let failed = done.err().map(|err| failure(&err));
            if failed.is_some() {
                this.hold(&put, false);
            } else {
                super::prep::reload_if_open(set);
                if let Put::Track(track) = put {
                    super::kept::placed_in_a_set(track);
                    let mut recent = this.recent.write();
                    recent.retain(|(id, _, _)| *id != track);
                    recent.insert(0, (track, title.clone(), None));
                    recent.truncate(RECENT);
                }
            }
            this.say(Added { set, put, title, failed, stamp: 0 });
            this.refresh();
        });
    }

    /// Say at once that the set holds `put`, or no longer does.
    fn hold(self, put: &Put, held: bool) {
        let mut this = self;
        match put {
            Put::Track(track) if held => drop(this.holds.write().insert(*track)),
            Put::Track(track) => drop(this.holds.write().remove(track)),
            Put::Source(kind, id) if held => drop(this.sources.write().insert((*kind, id.clone()))),
            Put::Source(kind, id) => drop(this.sources.write().remove(&(*kind, id.clone()))),
        }
    }

    /// Take the last added back out.
    pub fn undo(self) {
        let Some(added) = self.added.peek().clone().filter(|added| added.failed.is_none()) else { return };
        let mut this = self;
        this.added.set(None);
        this.hold(&added.put, false);
        if let Put::Track(track) = added.put {
            this.recent.write().retain(|(id, _, _)| *id != track);
            super::kept::out_of_the_set(track);
        }
        spawn_forever(async move {
            let done = async {
                let doc = backend().set(added.set).await?;
                backend().edit_set(added.set, &SetEditRequest { revision: doc.revision, edit: added.put.undo() }).await?.done()
            }
            .await;
            if done.is_ok() {
                super::prep::reload_if_open(added.set);
            }
            this.refresh();
        });
    }

    fn say(self, mut added: Added) {
        let mut this = self;
        let stamp = *this.stamp.peek() + 1;
        this.stamp.set(stamp);
        added.stamp = stamp;
        this.added.set(Some(added));
        spawn_forever(async move {
            tokio::time::sleep(SAID_FOR).await;
            if this.added.peek().as_ref().is_some_and(|shown| shown.stamp == stamp) {
                this.added.set(None);
            }
        });
    }
}

/// Close set `id`, if it is the one open.
fn close(id: i64) {
    if *OPEN_SET.peek() == Some(id) {
        *OPEN_SET.write() = None;
    }
}

/// The set last open is open again, and what is worked on goes by the one open
/// from then on. For as long as the app runs, whatever it shows.
pub fn use_open_set() {
    let working = use_context_provider(WorkingSet::new);
    use_hook(|| *OPEN_SET.write() = *working.id.peek());
    use_effect(move || working.follow(OPEN_SET()));
}

/// Every track a set holds: its tracks and its crate.
fn held(doc: &SetDoc) -> HashSet<i64> {
    doc.tracks.iter().map(|track| track.id).chain(doc.crate_tracks.iter().map(|entry| entry.track)).collect()
}

/// How full the set is against its slot: "3 h 05 of 4 h · 55 min to fill",
/// "4 h 07 of 4 h · 7 min over", or its length alone with no slot. How far off
/// is the set's own word, as everywhere: its last track may play past the end.
pub fn fill_words(set: &SetSummary) -> String {
    let have = hours((set.seconds.max(0.0) / 60.0).round() as u32);
    let Some(slot) = &set.slot else { return have };
    let rest = match (set.short_by, set.over_by) {
        (Some(short), _) => format!("{} to fill", hours(short)),
        (None, Some(over)) => format!("{} over", hours(over)),
        (None, None) if set.tracks == 0 => "nothing in it yet".to_string(),
        (None, None) => "fits".to_string(),
    };
    format!("{have} of {} · {rest}", hours(slot.length()))
}

/// 185 as "3 h 05", 55 as "55 min", 240 as "4 h".
pub fn hours(minutes: u32) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

/// The card in the sidebar: the open set, how full it is, what was last put in
/// it; pressed, it shows the set. With none open, the way to them.
#[component]
pub fn WorkingCard() -> Element {
    let working = use_context::<WorkingSet>();
    let library = use_context::<Library>();
    // Kept up with edits made elsewhere, in Prep or on another device; the
    // card is always mounted, hidden on a phone, so this runs everywhere.
    use_future(move || async move {
        loop {
            working.refresh();
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    });

    let Some(id) = *working.id.read() else {
        return rsx! {
            section { class: "working-card empty", "aria-label": "The open set",
                span { class: "working-label", "No set open" }
                p { class: "muted",
                    if super::kept::offered() { "Keep puts a track in Kept, over your sets. Open a set, and it goes there." } else { "Open a set, and each track gets a + that puts it there." }
                }
                button { onclick: move |_| library.go(View::Sets), "Open a set" }
            }
        };
    };
    let summary = working.summary.read().clone().filter(|set| set.id == id);
    let recent = working.recent.read().clone();
    let (name, when, count, fill, share) = match &summary {
        Some(set) => {
            let slot = set.slot.as_ref().map(|slot| slot.length());
            let share = slot.filter(|m| *m > 0).map(|m| (set.seconds / 60.0 / f64::from(m)).clamp(0.0, 1.0));
            (
                set.name.clone(),
                set.slot.as_ref().map(|slot| super::sets::slot_words(slot, None)),
                super::sets::size_words(&SetSummary { seconds: 0.0, ..set.clone() }),
                if set.tracks > 0 { fill_words(set) } else { String::new() },
                share.filter(|_| set.tracks > 0),
            )
        }
        None => ("…".to_string(), None, String::new(), String::new(), None),
    };

    rsx! {
        section { class: "working-card", "aria-label": "The open set",
            div { class: "working-head",
                span { class: "working-label", "Open set" }
                button { class: "link", onclick: move |_| close(id), "Close" }
            }
            button { class: "working-open", onclick: move |_| super::sets::open_set(library, id),
                span { class: "working-name ellipsis", "{name}" }
                span { class: "muted working-when",
                    if let Some(when) = when { "{when} · " }
                    "{count}"
                }
                if !fill.is_empty() {
                    if let Some(share) = share {
                        span { class: "working-bar", span { style: "width: {share * 100.0:.0}%" } }
                    }
                    span { class: "muted working-fill", "{fill}" }
                }
            }
            if !recent.is_empty() {
                div { class: "working-recent",
                    span { class: "muted", "Just added" }
                    for (track, title, _) in recent {
                        span { key: "{track}", class: "ellipsis", "{title}" }
                    }
                }
            }
        }
    }
}

/// A row's or, with `tile`, a cover's way into the set being worked on: there
/// only while one is.
#[component]
pub fn RowAdd(track: i64, title: String, #[props(default = true)] in_space: bool, #[props(default)] tile: bool) -> Element {
    let working = use_context::<WorkingSet>();
    rsx! {
        div { class: if tile { "tile-add" } else { "row-actions" },
            if in_space && working.id.read().is_some() {
                AddToWorking { track, title }
            }
        }
    }
}

/// The one-click add: "in the set" for a track it holds, else a "+" that
/// puts it there, naming the set when `named`. With no set open, it opens
/// the list of sets to add to.
#[component]
pub fn AddToWorking(track: i64, title: String, #[props(default)] named: bool) -> Element {
    let working = use_context::<WorkingSet>();
    let mut picking = use_signal(|| None::<(f64, f64)>);
    let name = working.summary.read().as_ref().map(|set| set.name.clone()).unwrap_or_default();

    if working.id.read().is_some() && working.holds_track(track) {
        return rsx! {
            span { class: "in-working", title: "in {name}", {icons::check()} if named { "in the set" } }
        };
    }
    let has_set = working.id.read().is_some();
    rsx! {
        button {
            class: match (named, has_set) {
                (true, true) => "add-working named",
                (true, false) => "add-working named unset",
                _ => "add-working",
            },
            title: if has_set && !named { format!("add it to {name}") } else { String::new() },
            "aria-label": if has_set { "add {title} to {name}" } else { "add {title} to a set" },
            onclick: {
                let title = title.clone();
                move |event: Event<MouseData>| {
                    event.stop_propagation();
                    if has_set {
                        working.add(track, title.clone());
                    } else {
                        let point = event.client_coordinates();
                        picking.set(Some((point.x, point.y)));
                    }
                }
            },
            {icons::plus()}
            if named { if has_set { "{name}" } else { "Add to a set" } }
        }
        if let Some((x, y)) = picking() {
            div {
                class: "menu-backdrop",
                onclick: move |event: Event<MouseData>| {
                    event.stop_propagation();
                    picking.set(None);
                },
            }
            div {
                class: "context-menu row-set-menu",
                style: "left: {x}px; top: {y}px;",
                onclick: move |event: Event<MouseData>| event.stop_propagation(),
                super::sets::AddToSet { track_id: track, opened: true }
            }
        }
    }
}

/// An artist's or album's way into the set worked on: the set then takes a
/// few of its tracks, those that fit the night best. "in the set" once it
/// does; with none open, the way to them.
#[component]
pub fn AddSourceToWorking(kind: SourceKind, id: String, name: String) -> Element {
    let working = use_context::<WorkingSet>();
    let library = use_context::<Library>();
    let set = working.summary.read().as_ref().map(|set| set.name.clone()).unwrap_or_default();
    let what = match kind {
        SourceKind::Artist => "of theirs",
        SourceKind::Album => "from it",
    };
    if working.id.read().is_some() && working.holds_source(kind, &id) {
        return rsx! {
            span { class: "in-working named", title: "{set} takes a few {what}", {icons::check()} "in the set" }
        };
    }
    let has_set = working.id.read().is_some();
    rsx! {
        button {
            class: if has_set { "add-working named" } else { "add-working named unset" },
            onclick: move |_| {
                if has_set {
                    working.add_source(kind, id.clone(), name.clone());
                } else {
                    library.go(View::Sets);
                }
            },
            {icons::plus()}
            if has_set { "{set}" } else { "Add to a set" }
        }
    }
}

/// On a phone, the card folded to one line under the top bar.
#[component]
pub fn WorkingPill() -> Element {
    let working = use_context::<WorkingSet>();
    let library = use_context::<Library>();
    let Some(id) = *working.id.read() else {
        return rsx! {};
    };
    let summary = working.summary.read().clone().filter(|set| set.id == id);
    let (name, fill) = match &summary {
        Some(set) => (set.name.clone(), fill_words(set)),
        None => ("…".to_string(), String::new()),
    };
    rsx! {
        div { class: "working-pill phone-only",
            button { class: "working-pill-text", onclick: move |_| super::sets::open_set(library, id),
                span { class: "working-label", "Open set" }
                span { class: "ellipsis", b { "{name}" } if !fill.is_empty() { span { class: "muted", " · {fill}" } } }
            }
            button { class: "link working-pill-change", onclick: move |_| close(id), "Close" }
        }
    }
}

/// What was just added, at the foot of the window, with Undo.
#[component]
pub fn AddedLine() -> Element {
    let working = use_context::<WorkingSet>();
    let Some(added) = working.added.read().clone() else {
        return rsx! {};
    };
    let name = working.summary.read().as_ref().filter(|set| set.id == added.set).map(|set| set.name.clone()).unwrap_or_else(|| "the set".into());
    rsx! {
        div { class: if added.failed.is_some() { "added-line failed" } else { "added-line" }, role: "status",
            match &added.failed {
                Some(why) => rsx! { span { "{added.title} could not go in {name}: {why}" } },
                None => rsx! {
                    {icons::check()}
                    if matches!(added.put, Put::Source(..)) {
                        span { "{name} takes a few of {added.title}" }
                    } else {
                        span { "{added.title} added to {name}" }
                    }
                    button { class: "link", onclick: move |_| working.undo(), "Undo" }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fill_words, SetSummary};
    use stelly_core::sets::Slot;

    #[test]
    fn fill_is_said_against_the_slot() {
        let set = |minutes: f64, short_by, over_by| SetSummary {
            slot: Some(Slot { start: 22 * 60, end: 2 * 60, ..Slot::default() }),
            tracks: 60,
            seconds: minutes * 60.0,
            short_by,
            over_by,
            ..SetSummary::default()
        };
        assert_eq!(fill_words(&set(185.0, Some(55), None)), "3 h 05 of 4 h · 55 min to fill");
        assert_eq!(fill_words(&set(247.0, None, Some(7))), "4 h 07 of 4 h · 7 min over");
        assert_eq!(fill_words(&set(243.0, None, None)), "4 h 03 of 4 h · fits", "one track past the end is no fault");
        assert_eq!(fill_words(&SetSummary { tracks: 0, ..set(0.0, None, None) }), "0 min of 4 h · nothing in it yet");
        assert_eq!(fill_words(&SetSummary { slot: None, ..set(31.0, None, None) }), "31 min");
    }
}
