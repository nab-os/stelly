//! The set being worked on: picked once, kept on this device, and the place
//! every "+" in the app puts a track, as a crate track of that set ("My
//! tracks" in Prep), with a line to undo it.
//!
//! What is in the set already, its tracks and its crate, is asked once per
//! pick and kept up as tracks are added here, so a row can say "in the set"
//! instead of offering to add it again.

use super::generate::failure;
use super::icons;
use super::library::{Library, View};
use super::prefs;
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

    /// Work on set `id` from now on, here and in later sessions.
    pub fn pick(self, id: i64) {
        let mut this = self;
        this.id.set(Some(id));
        this.recent.set(Vec::new());
        prefs::update(|prefs| prefs.working_set = Some(id));
        this.refresh();
    }

    /// Work on none.
    pub fn clear(self) {
        let mut this = self;
        this.id.set(None);
        this.summary.set(None);
        this.holds.set(HashSet::new());
        this.sources.set(HashSet::new());
        prefs::update(|prefs| prefs.working_set = None);
    }

    /// Ask again what the set is and holds. A set deleted since is let go.
    pub fn refresh(self) {
        let Some(id) = *self.id.peek() else { return };
        let mut this = self;
        spawn_forever(async move {
            if let Ok(sets) = backend().sets().await {
                match sets.into_iter().find(|set| set.id == id) {
                    Some(set) => this.summary.set(Some(set)),
                    None => {
                        this.clear();
                        return;
                    }
                }
            }
            if let Ok(doc) = backend().set(id).await {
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

/// Every track a set holds: its tracks and its crate.
fn held(doc: &SetDoc) -> HashSet<i64> {
    doc.tracks.iter().map(|track| track.id).chain(doc.crate_tracks.iter().map(|entry| entry.track)).collect()
}

/// How full the set is against its slot: "3 h 05 of 4 h · 55 min to fill",
/// "4 h 07 of 4 h · 7 min over", or its length alone with no slot.
pub fn fill_words(seconds: f64, slot_minutes: Option<u32>) -> String {
    let have = (seconds.max(0.0) / 60.0).round() as i64;
    let Some(slot) = slot_minutes.map(i64::from) else { return hours(have) };
    let gap = slot - have;
    let rest = match gap {
        0 => "full".to_string(),
        gap if gap > 0 => format!("{} to fill", hours(gap)),
        gap => format!("{} over", hours(-gap)),
    };
    format!("{} of {} · {rest}", hours(have), hours(slot))
}

/// 185 as "3 h 05", 55 as "55 min", 240 as "4 h".
fn hours(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

/// The card in the sidebar: the set worked on, how full it is, what was
/// last put in it, and the way to Prep; with none picked, the way to pick.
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
            section { class: "working-card empty", "aria-label": "The set you are working on",
                span { class: "working-label", "Working on" }
                p { class: "muted", "No set picked. Pick one and every + adds to it." }
                button { onclick: move |_| library.go(View::Sets), "Pick a set" }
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
                set.tracks,
                fill_words(set.seconds, slot),
                share,
            )
        }
        None => ("…".to_string(), None, 0, String::new(), None),
    };

    rsx! {
        section { class: "working-card", "aria-label": "The set you are working on",
            div { class: "working-head",
                span { class: "working-label", "Working on" }
                button { class: "link", onclick: move |_| library.go(View::Sets), "Change" }
            }
            div {
                div { class: "working-name ellipsis", "{name}" }
                div { class: "muted working-when",
                    if let Some(when) = when { "{when} · " }
                    "{count} tracks"
                }
            }
            if !fill.is_empty() {
                div {
                    if let Some(share) = share {
                        div { class: "working-bar", div { style: "width: {share * 100.0:.0}%" } }
                    }
                    div { class: "muted working-fill", "{fill}" }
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
            button {
                onclick: move |_| super::sets::open_in_prep(library, id),
                "Open in Prep"
            }
        }
    }
}

/// The one-click add: "in the set" for a track it holds, else a "+" that
/// puts it there, naming the set when `named`. With no set picked, it opens
/// the list of sets to add to and pick from.
#[component]
pub fn AddToWorking(track: i64, title: String, #[props(default)] named: bool, #[props(default = true)] enabled: bool) -> Element {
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
            class: if named { "add-working named" } else { "add-working" },
            disabled: !enabled,
            title: match (enabled, has_set) {
                (false, _) => "only a track in your space can go in a set".to_string(),
                (true, true) => format!("add it to {name}"),
                (true, false) => "add it to a set".to_string(),
            },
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
            if named && has_set { "{name}" }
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
/// does; with no set picked, the way to pick one.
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
            class: "add-working named",
            title: if has_set { format!("{set} takes a few {what}, those that fit the night best") } else { "pick a set first".to_string() },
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
        Some(set) => (set.name.clone(), fill_words(set.seconds, set.slot.as_ref().map(|slot| slot.length()))),
        None => ("…".to_string(), String::new()),
    };
    rsx! {
        button { class: "working-pill phone-only", onclick: move |_| library.go(View::Sets),
            span { class: "working-pill-text",
                span { class: "working-label", "Working on" }
                span { class: "ellipsis", b { "{name}" } if !fill.is_empty() { span { class: "muted", " · {fill}" } } }
            }
            span { class: "working-pill-change", "Change" }
        }
    }
}

/// A track row's own actions, the same on every list: play it, and put it in
/// the set being worked on. The row's ⋯ follows them, for everything else.
/// Dimmed until the row is pointed at, as the album's were.
#[component]
pub fn RowActions(track: i64, title: String, in_space: bool, play: EventHandler<()>, #[props(default = true)] playable: bool) -> Element {
    rsx! {
        div { class: "row-actions",
            button {
                class: "icon-btn",
                title: "play now",
                "aria-label": "play {title} now",
                disabled: !playable,
                onclick: move |event: Event<MouseData>| {
                    event.stop_propagation();
                    play.call(());
                },
                {icons::play()}
            }
            AddToWorking { track, title: title.clone(), enabled: in_space }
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
    use super::fill_words;

    #[test]
    fn fill_is_said_against_the_slot() {
        assert_eq!(fill_words(185.0 * 60.0, Some(240)), "3 h 05 of 4 h · 55 min to fill");
        assert_eq!(fill_words(247.0 * 60.0, Some(240)), "4 h 07 of 4 h · 7 min over");
        assert_eq!(fill_words(240.0 * 60.0, Some(240)), "4 h of 4 h · full");
        assert_eq!(fill_words(31.0 * 60.0, None), "31 min");
    }
}
