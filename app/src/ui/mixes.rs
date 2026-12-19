//! Saved mixes: a mix in the queue kept by its card's "save", listed under
//! Library beside the playlists, and opened to its tracks and the
//! transitions between them, to play again, export to the provider as a
//! playlist or for DJ software (see `dj_export`), rename or delete.
//!
//! The server keeps a mix's plan, not its render, see `server/src/mixes.rs`.
//! Played again, the plan goes to `/api/mix/render` as a mix made now does,
//! which finds the render if the server still has it and renders it again if
//! not. A plan whose tracks have been analysed again since may not render:
//! the page says so, and offers to plan a mix of as many tracks again from
//! its first one.

use super::dj_export::{DjExport, DjExports};
use super::generate::{failure, is_stale_plan, Generator};
use super::library::{Library, Scope, View};
use stelly_core::mixing::level_of_score;
use super::mix_next::{detail, drops_note, level_class, level_words};
use super::player::Player;
use super::{Cover, Provider, Selection};
use crate::api::{MixBrief, MixPlan, SaveMix, SavedMix, TrackMeta};
use crate::backend::backend;
use crate::session::GroupKind;
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::{HashMap, HashSet};

/// What became of the last thing done to or with a mix: what to say, and
/// whether it failed.
type Note = (String, bool);

/// The saved mixes, kept for the life of the window, so that what is asked of
/// the server lands somewhere still there whatever was opened meanwhile.
#[derive(Clone, Copy)]
pub struct Mixes {
    /// This account's, the newest first: `None` until they have been asked
    /// for.
    list: Signal<Option<Vec<SavedMix>>>,
    /// Why they could not be listed.
    error: Signal<Option<String>>,
    /// The saved mixes whose plans the render refused, the tracks' analyses
    /// having moved on from them.
    stale: Signal<HashSet<i64>>,
    /// The last word on each saved mix, by its id: exported, failed to play.
    notes: Signal<HashMap<i64, Note>>,
    /// The last word on saving each mix in the queue, by its group.
    saving: Signal<HashMap<u64, Note>>,
    /// The exports for DJ software, going or done.
    pub(super) dj: DjExports,
}

impl Mixes {
    pub fn new() -> Self {
        Self {
            list: Signal::new(None),
            error: Signal::new(None),
            stale: Signal::new(HashSet::new()),
            notes: Signal::new(HashMap::new()),
            saving: Signal::new(HashMap::new()),
            dj: DjExports::new(),
        }
    }

    /// Ask for the list again. What was listed stays up until it comes.
    fn refresh(self) {
        let mut list = self.list;
        let mut error = self.error;
        spawn_forever(async move {
            match backend().saved_mixes().await {
                Ok(mixes) => {
                    list.set(Some(mixes));
                    error.set(None);
                }
                Err(err) => error.set(Some(failure(&err))),
            }
        });
    }

    fn note(self, id: i64, note: Option<Note>) {
        let mut notes = self.notes;
        match note {
            Some(note) => notes.write().insert(id, note),
            None => notes.write().remove(&id),
        };
    }

    /// Change the listed copy of a saved mix, if it is listed.
    fn listed(self, id: i64, change: impl FnOnce(&mut Vec<SavedMix>, usize)) {
        let mut list = self.list;
        let mut list = list.write();
        if let Some(mixes) = list.as_mut() {
            if let Some(at) = mixes.iter().position(|mix| mix.id == id) {
                change(mixes, at);
            }
        }
    }

    /// Keep the mix queued as `group` under `name`.
    fn save(self, group: u64, name: String, mix: SaveMix) {
        let mut saving = self.saving;
        let mut list = self.list;
        saving.write().insert(group, ("saving…".into(), false));
        spawn_forever(async move {
            let note = match backend().save_mix(&SaveMix { name, ..mix }).await {
                Ok(saved) => {
                    let said = format!("saved as “{}”, under mixes in Library", saved.name);
                    if let Some(mixes) = list.write().as_mut() {
                        mixes.insert(0, saved);
                    }
                    (said, false)
                }
                Err(err) => (failure(&err), true),
            };
            saving.write().insert(group, note);
        });
    }
}

impl Default for Mixes {
    fn default() -> Self {
        Self::new()
    }
}

/// "Mix from X", what a mix is saved as unless it is named otherwise.
fn default_name(from: &str) -> String {
    format!("Mix from {from}")
}

/// A mix's length, "54 min", or "1 h 12 min" past the hour.
pub(super) fn length(seconds: f64) -> String {
    let minutes = if seconds.is_finite() { (seconds.max(0.0) / 60.0).round() as u64 } else { 0 };
    match minutes {
        0..=59 => format!("{minutes} min"),
        _ => format!("{} h {:02} min", minutes / 60, minutes % 60),
    }
}

/// The day of a Unix time, "6 Dec 2026", in UTC: a day is all a list of
/// mixes needs, and the app has no time zone to hand.
fn day(unix: i64) -> String {
    // Howard Hinnant's days-to-civil.
    let days = unix.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{day} {} {year}", MONTHS[(month - 1) as usize])
}

/// "save" in a mix card's actions: asks for a name, "Mix from X" unless
/// another is typed, and keeps the mix's plan under it. Draws nothing for a
/// group that is not a mix.
#[component]
pub fn SaveMixAction(group: u64) -> Element {
    let player = use_context::<Player>();
    let mixes = use_context::<Mixes>();
    let mut naming = use_signal(|| None::<String>);

    let mix = player.groups.read().iter().find(|g| g.id == group).and_then(|g| match &g.kind {
        GroupKind::Mix(mix) => Some(mix.clone()),
        _ => None,
    });
    let Some(mix) = mix else { return rsx! {} };
    let note = mixes.saving.read().get(&group).cloned();
    let from = mix.from.clone();
    let mut save = move |name: String| {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let plan = MixPlan { tracks: mix.tracks(), ways: mix.ways.clone(), ..Default::default() };
        mixes.save(group, name.clone(), SaveMix { name, like: mix.like.clone(), plan, seconds: mix.seconds });
        naming.set(None);
    };

    rsx! {
        match naming() {
            None => rsx! {
                button {
                    class: "link",
                    title: "keep it under mixes in Library, to play again or export",
                    onclick: move |_| naming.set(Some(default_name(&from))),
                    "save"
                }
                if let Some((message, failed)) = note {
                    span { class: if failed { "error" } else { "muted" }, "{message}" }
                }
            },
            Some(name) => rsx! {
                span { class: "save-mix",
                    input {
                        class: "search",
                        value: "{name}",
                        autofocus: true,
                        placeholder: "its name",
                        oninput: move |event| naming.set(Some(event.value())),
                        onkeydown: {
                            let mut save = save.clone();
                            move |event: KeyboardEvent| {
                                if event.key() == Key::Enter {
                                    save(naming.peek().clone().unwrap_or_default());
                                } else if event.key() == Key::Escape {
                                    naming.set(None);
                                }
                            }
                        },
                    }
                    button {
                        class: "link",
                        disabled: name.trim().is_empty(),
                        onclick: move |_| save(naming.peek().clone().unwrap_or_default()),
                        "keep"
                    }
                    button { class: "link", title: "never mind", onclick: move |_| naming.set(None), "×" }
                }
            },
        }
    }
}

/// The chips that go from one part of Library to another, the saved mixes
/// or the sets lit: the same row as the favourites' and playlists'.
#[component]
pub(super) fn LibraryChips(#[props(default)] sets: bool) -> Element {
    let library = use_context::<Library>();
    rsx! {
        div { class: "toolbar",
            div { class: "filters",
                for (label, chip) in [("tracks", Scope::Tracks), ("albums", Scope::Albums), ("artists", Scope::Artists)] {
                    button { class: "chip", onclick: move |_| library.filter(chip), "{label}" }
                }
                button { class: "chip", onclick: move |_| library.go(View::Playlists), "playlists" }
                button { class: if sets { "chip" } else { "chip active" }, onclick: move |_| library.go(View::Mixes), "mixes" }
                button { class: if sets { "chip active" } else { "chip" }, onclick: move |_| library.go(View::Sets), "sets" }
            }
        }
    }
}

/// The saved mixes, the newest first: each its name, length, tracks and the
/// day it was saved, opened to its page.
#[component]
pub fn MixesScreen() -> Element {
    let library = use_context::<Library>();
    let mixes = use_context::<Mixes>();
    // Each time the list is opened: another device may have saved one.
    use_hook(move || mixes.refresh());

    let list = mixes.list.read().clone();
    let error = mixes.error.read().clone();

    rsx! {
        LibraryChips {}
        match (list, error) {
            (_, Some(message)) => rsx! { p { class: "muted error", "{message}" } },
            (None, None) => rsx! { p { class: "muted", "loading…" } },
            (Some(list), None) if list.is_empty() => rsx! {
                p { class: "muted", "No saved mixes yet. Open a mix's card in the queue and save it to keep it here." }
            },
            (Some(list), None) => rsx! {
                div { class: "shelf",
                    ul { class: "list",
                        for mix in list {
                            li {
                                key: "{mix.id}",
                                class: "row",
                                onclick: {
                                    let name = mix.name.clone();
                                    move |_| library.go(View::SavedMix { id: mix.id, name: name.clone() })
                                },
                                span { class: "title ellipsis", "{mix.name}" }
                                span { class: "muted",
                                    "{mix.tracks} tracks · {length(mix.seconds)} · {day(mix.created_at)}"
                                }
                            }
                        }
                    }
                }
            },
        }
    }
}

/// A saved mix as its page shows it: the mix with its plan, and the rows and
/// keys of its tracks, for their names and the transitions' key steps.
#[derive(Clone, PartialEq)]
struct Opened {
    mix: SavedMix,
    plan: MixPlan,
    rows: HashMap<i64, TrackMeta>,
    keys: HashMap<i64, String>,
}

async fn open(id: i64) -> Result<Opened, String> {
    let mix = backend().saved_mix(id).await.map_err(|err| failure(&err))?;
    let plan = mix.plan.clone().unwrap_or_default();
    let (rows, briefs) = futures_util::future::join(backend().space_tracks(plan.tracks.clone()), backend().mix_briefs(plan.tracks.clone())).await;
    let rows = rows.unwrap_or_default();
    super::remember(&rows);
    let briefs: Vec<MixBrief> = briefs.unwrap_or_default();
    Ok(Opened {
        mix,
        plan,
        rows: rows.into_iter().map(|row| (row.track_id, row)).collect(),
        keys: briefs.into_iter().filter_map(|brief| Some((brief.track_id, brief.camelot?))).collect(),
    })
}

/// One saved mix: what it is, what can be done with it, and its tracks in
/// order, each after the first under the transition into it.
#[component]
pub fn SavedMixScreen(id: i64) -> Element {
    let opened = use_resource(move || async move { open(id).await });
    rsx! {
        LibraryChips {}
        match &*opened.read() {
            None => rsx! { p { class: "muted", "loading…" } },
            Some(Err(message)) => rsx! { p { class: "muted error", "{message}" } },
            Some(Ok(opened)) => rsx! { SavedMixPage { opened: opened.clone() } },
        }
    }
}

/// What the page is asking before it does it.
#[derive(Clone, PartialEq)]
enum Asking {
    Rename(String),
    Delete,
}

#[component]
fn SavedMixPage(opened: Opened) -> Element {
    let library = use_context::<Library>();
    let mixes = use_context::<Mixes>();
    let generator = use_context::<Generator>();
    let provider = use_context::<Provider>();
    let mut name = use_signal(|| opened.mix.name.clone());
    let mut asking = use_signal(|| None::<Asking>);
    // Whether a mix planned again from here is the generator's last word, so
    // that its failure is said here too.
    let mut replanning = use_signal(|| false);

    let Opened { mix, plan, rows, keys } = opened;
    let id = mix.id;
    let first = mix.first;
    let count = mix.tracks.max(2);
    let like = mix.like.clone();
    let stale = mixes.stale.read().contains(&id);
    let note = mixes.notes.read().get(&id).cloned();
    let busy = *generator.busy.read();
    let replan_failed = replanning() && *generator.failed.read();
    let first_title = rows.get(&first).map_or_else(|| super::side::title_for(first), |row| row.title.clone());

    let play = {
        let plan = plan.clone();
        let like = like.clone();
        move |_| {
            let mut stale = mixes.stale;
            stale.write().remove(&id);
            mixes.note(id, None);
            replanning.set(false);
            generator.replay(name.peek().clone(), plan.clone(), like.clone(), move |err| match err {
                None => {}
                Some(err) if is_stale_plan(&err) => {
                    stale.write().insert(id);
                }
                Some(err) => mixes.note(id, Some((failure(&err), true))),
            });
        }
    };
    let replan = {
        let like = like.clone();
        move |_| {
            replanning.set(true);
            generator.mix_of(first, like.clone(), count);
        }
    };
    let export = {
        let tracks = plan.tracks.clone();
        let title = provider.title();
        move |_| {
            let tracks = tracks.clone();
            let title = title.clone();
            let name = name.peek().clone();
            mixes.note(id, Some((format!("exporting to {title}…"), false)));
            spawn_forever(async move {
                let note = match backend().export_playlist(&name, &tracks).await {
                    Ok(playlist) => (format!("exported to {title} as playlist {playlist}"), false),
                    Err(err) => (failure(&err), true),
                };
                mixes.note(id, Some(note));
            });
        }
    };
    let mut rename = move |to: String| {
        let to = to.trim().to_string();
        if to.is_empty() {
            return;
        }
        asking.set(None);
        spawn_forever(async move {
            match backend().rename_mix(id, &to).await {
                Ok(()) => {
                    // The page may have been left meanwhile, and its signals with it.
                    if let Ok(mut name) = name.try_write() {
                        *name = to.clone();
                    }
                    mixes.listed(id, |mixes, at| mixes[at].name = to.clone());
                    mixes.note(id, None);
                    // The bar names the page by its view.
                    let mut view = library.view;
                    if matches!(&*view.peek(), View::SavedMix { id: shown, .. } if *shown == id) {
                        view.set(View::SavedMix { id, name: to });
                    }
                }
                Err(err) => mixes.note(id, Some((failure(&err), true))),
            }
        });
    };
    let delete = move |_| {
        asking.set(None);
        spawn_forever(async move {
            match backend().delete_mix(id).await {
                Ok(()) => {
                    mixes.listed(id, |mixes, at| {
                        mixes.remove(at);
                    });
                    if matches!(&*library.view.peek(), View::SavedMix { id: shown, .. } if *shown == id) {
                        library.back();
                    }
                }
                Err(err) => mixes.note(id, Some((failure(&err), true))),
            }
        });
    };

    rsx! {
        div { class: "shelf saved-mix",
            h3 { class: "shelf-head", "{name}" }
            p { class: "muted",
                "{mix.tracks} tracks · {length(mix.seconds)} · saved {day(mix.created_at)}"
                if let Some(like) = &like {
                    " · sounding like “{like}”"
                }
            }

            match asking() {
                None => rsx! {
                    div { class: "actions",
                        button {
                            class: "chip",
                            title: "queue it as a mix, rendered by the server as one stream",
                            disabled: busy,
                            onclick: play,
                            "play"
                        }
                        if provider.exports() {
                            button {
                                class: "chip",
                                title: "its tracks as a playlist of your own there, without the transitions",
                                onclick: export,
                                "export to {provider.title()}"
                            }
                        }
                        button {
                            class: "chip",
                            onclick: move |_| asking.set(Some(Asking::Rename(name.peek().clone()))),
                            "rename"
                        }
                        button { class: "chip", onclick: move |_| asking.set(Some(Asking::Delete)), "delete" }
                    }
                },
                Some(Asking::Rename(to)) => rsx! {
                    div { class: "actions",
                        input {
                            class: "search",
                            value: "{to}",
                            autofocus: true,
                            oninput: move |event| asking.set(Some(Asking::Rename(event.value()))),
                            onkeydown: move |event: KeyboardEvent| {
                                if event.key() == Key::Enter {
                                    if let Some(Asking::Rename(to)) = asking.peek().clone() {
                                        rename(to);
                                    }
                                } else if event.key() == Key::Escape {
                                    asking.set(None);
                                }
                            },
                        }
                        button {
                            class: "primary",
                            disabled: to.trim().is_empty(),
                            onclick: move |_| rename(to.clone()),
                            "Rename"
                        }
                        button { onclick: move |_| asking.set(None), "Cancel" }
                    }
                },
                Some(Asking::Delete) => rsx! {
                    div { class: "actions",
                        span { class: "muted", "Delete “{name}”? The tracks stay where they are; only the mix goes." }
                        button { class: "primary", onclick: delete, "Delete" }
                        button { onclick: move |_| asking.set(None), "Keep it" }
                    }
                },
            }

            DjExport { id }

            if stale {
                div { class: "actions",
                    span { class: "error",
                        "Its tracks have been analysed again since it was planned, so it no longer plays as it was saved."
                    }
                    button {
                        class: "chip",
                        title: "a mix of {count} tracks planned now from {first_title}, landing in the queue to save again",
                        disabled: busy,
                        onclick: replan,
                        "plan it again from {first_title}"
                    }
                }
            }
            if replan_failed {
                if let Some(message) = generator.status.read().clone() {
                    p { class: "error", "{message}" }
                }
            }
            if let Some((message, failed)) = note {
                p { class: if failed { "error" } else { "muted" }, "{message}" }
            }

            ul { class: "list",
                for (index, track_id) in plan.tracks.iter().copied().enumerate() {
                    SavedMixRow {
                        key: "{index}",
                        index,
                        track: rows.get(&track_id).cloned(),
                        track_id,
                        // The way into it from the one before, and the two keys.
                        way: index.checked_sub(1).and_then(|before| {
                            let way = plan.ways.get(before)?;
                            let from = plan.tracks.get(before).and_then(|id| keys.get(id));
                            Some(Transition {
                                line: detail(way, from.map(String::as_str), keys.get(&track_id).map(String::as_str)),
                                drop: drops_note(way.drop_lands, way.cuts_drop),
                                score: way.score,
                            })
                        }),
                    }
                }
            }
        }
    }
}

/// The transition into a track from the one before, as its row shows it:
/// in a line, what it does with the drops, and how well the two mix.
#[derive(Clone, PartialEq)]
struct Transition {
    line: String,
    drop: Option<Note>,
    score: f64,
}

/// One track of a saved mix: its place, the track, opened to its page when
/// the space holds it, and the transition into it in a line under it.
#[component]
fn SavedMixRow(index: usize, track_id: i64, track: Option<TrackMeta>, way: Option<Transition>) -> Element {
    let library = use_context::<Library>();
    let selection = use_context::<Selection>().0;
    let known = track.is_some();
    let (title, artist, image) = match &track {
        Some(track) => (track.title.clone(), track.artist.clone(), track.image.clone()),
        None => (super::side::title_for(track_id), String::new(), None),
    };
    let place = index + 1;

    rsx! {
        li {
            class: if known { "row mix-next-row" } else { "row mix-next-row unknown" },
            title: if known { "open its page" } else { "not in your space" },
            onclick: move |_| {
                if known {
                    super::open_track(library, selection, track_id);
                }
            },
            span { class: "muted", "{place}" }
            Cover { url: image, class: "thumb" }
            div { class: "mix-next-main",
                span { class: "title",
                    "{title}"
                    if !artist.is_empty() {
                        span { class: "muted", " — {artist}" }
                    }
                }
                if let Some(Transition { line, drop, .. }) = &way {
                    span { class: "mix-next-detail muted",
                        "{line}"
                        if let Some((note, lost)) = drop {
                            " · "
                            span { class: if *lost { "mix-next-drop lost" } else { "mix-next-drop" }, "{note}" }
                        }
                    }
                } else {
                    span { class: "mix-next-detail muted", "starts the mix" }
                }
            }
            if let Some(Transition { score, .. }) = way {
                span {
                    class: "mix-next-score {level_class(level_of_score(score))}",
                    title: "how well it mixes in from the one before",
                    "{level_words(level_of_score(score))}"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_reads_as_a_date() {
        assert_eq!(day(0), "1 Jan 1970");
        assert_eq!(day(951_782_400), "29 Feb 2000");
        // 2026-12-06 12:00 UTC.
        assert_eq!(day(1_796_558_400), "6 Dec 2026");
        assert_eq!(day(-86_400), "31 Dec 1969");
    }

    #[test]
    fn a_length_reads_in_minutes_then_hours() {
        assert_eq!(length(0.0), "0 min");
        assert_eq!(length(54.0 * 60.0 + 20.0), "54 min");
        assert_eq!(length(72.0 * 60.0), "1 h 12 min");
        assert_eq!(length(f64::NAN), "0 min");
    }

    #[test]
    fn a_mix_is_named_for_where_it_starts() {
        assert_eq!(default_name("Lune"), "Mix from Lune");
    }
}
