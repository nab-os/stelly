//! Keep: a track that caught one's ear, for a set. It goes in the set being
//! worked on when one is and the map holds the track, else in Kept, the list
//! on top of Sets, from which it leaves as it is put in one.

use super::generate::failure;
use super::library::Library;
use super::place::{say, say_failed, say_undo};
use super::player::{play_list, Player};
use super::working::WorkingSet;
use super::{icons, open_remote_track, Cover, LocalIds, Selection};
use crate::api::Kept;
use crate::backend::{backend, is_no_route};
use crate::catalogue::RemoteTrack;
use crate::session::{Kind, What};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashSet;
use std::rc::Rc;
use stelly_core::api::{NewSet, SetEditRequest};
use stelly_core::sets::SetEdit;

/// What is kept, the last first. None until the server has said, and for good
/// against one older than Kept.
static KEPT: GlobalSignal<Option<Vec<Kept>>> = Signal::global(|| None);

/// Whether the server knows Kept.
pub fn offered() -> bool {
    KEPT.read().is_some()
}

/// How many show before all are asked for.
const SHOWN: usize = 6;

/// Another person's, or another server's, from now on.
pub fn forget() {
    *KEPT.write() = None;
}

/// How soon a server that did not answer is asked again.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(10);

/// Read what is kept. Whether there is an answer: a server with no Kept has
/// given its own.
async fn read() -> bool {
    match backend().kept().await {
        Ok(found) => {
            *KEPT.write() = Some(found);
            true
        }
        Err(err) => is_no_route(&err),
    }
}

/// Reads what is kept once the server is there, until it says.
#[component]
pub fn KeptKeeper() -> Element {
    let me = use_context::<Player>().me;
    let mut reading = use_hook(|| CopyValue::new(None::<dioxus::core::Task>));
    use_effect(move || {
        if let Some(task) = reading.write().take() {
            task.cancel();
        }
        if me.read().is_some() {
            reading.set(Some(spawn(async move {
                while !read().await {
                    tokio::time::sleep(AGAIN).await;
                }
            })));
        }
    });
    rsx! {}
}

/// Where a track is, as far as keeping it goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// In the set being worked on, of this name.
    InSet(String),
    Kept,
    /// Nowhere yet: it would go in this set, or in Kept.
    ToSet(String),
    ToKept,
    /// The server knows no Kept, and no set is open.
    Nowhere,
}

/// Where `track` is or would go: `set` is the one being worked on and whether
/// it holds it, `mapped` whether the map holds the track, which a set needs.
fn placed(track: i64, set: Option<(String, bool)>, mapped: bool, kept: Option<&[Kept]>) -> Place {
    match (set, kept) {
        (Some((name, true)), _) => Place::InSet(name),
        (_, Some(kept)) if kept.iter().any(|one| one.track.id == track) => Place::Kept,
        (Some((name, _)), _) if mapped => Place::ToSet(name),
        (_, Some(_)) => Place::ToKept,
        _ => Place::Nowhere,
    }
}

/// Whether the map holds `track`: listed there, or found on it by the server.
/// Taken to while there is no list, as after a start: the server knows.
fn mapped(track: i64, list: &HashSet<i64>) -> bool {
    list.is_empty() || list.contains(&track) || super::space_track(track).is_some()
}

/// `placed`, read, so that what asks is drawn again as it changes.
pub fn place_of(track: i64, working: WorkingSet, local: LocalIds) -> Place {
    let name = working.id.read().and(working.summary.read().as_ref().map(|set| set.name.clone()));
    placed(track, name.map(|name| (name, working.holds_track(track))), mapped(track, &local.0.read()), KEPT.read().as_deref())
}

/// Keep `track`, or let it go again when it is kept already. `from` is what
/// played as it was.
pub fn keep(working: WorkingSet, local: LocalIds, track: RemoteTrack, from: String) {
    let place = {
        let name = working.id.peek().and(working.summary.peek().as_ref().map(|set| set.name.clone()));
        placed(track.id, name.map(|name| (name, working.holds.peek().contains(&track.id))), mapped(track.id, &local.0.peek()), KEPT.peek().as_deref())
    };
    let title = track.title.clone();
    match place {
        Place::ToSet(_) => working.add(track.id, title),
        Place::ToKept => {
            let one = Kept { track, at: crate::ui::sets::now_unix(), from };
            put(one.clone());
            say_undo(format!("“{title}” is in Kept, for a set to come"), Rc::new(move || drop(take(one.track.id))));
        }
        Place::Kept => {
            if let Some(one) = take(track.id) {
                say_undo(format!("“{title}” is out of Kept"), Rc::new(move || put(one.clone())));
            }
        }
        Place::InSet(_) | Place::Nowhere => {}
    }
}

/// Put `one` in Kept: here now, on the server as soon as it is told.
fn put(one: Kept) {
    if let Some(kept) = KEPT.write().as_mut() {
        kept.retain(|other| other.track.id != one.track.id);
        kept.push(one.clone());
        kept.sort_by_key(|one| std::cmp::Reverse(one.at));
    }
    tell(async move { backend().keep(&one).await });
}

/// Take `track` out of Kept, and what it was there.
fn take(track: i64) -> Option<Kept> {
    let one = KEPT.peek().as_ref()?.iter().find(|one| one.track.id == track).cloned()?;
    if let Some(kept) = KEPT.write().as_mut() {
        kept.retain(|one| one.track.id != track);
    }
    tell(async move { backend().drop_kept(track).await });
    Some(one)
}

/// What left Kept for a set, last.
static PLACED: GlobalSignal<Option<Kept>> = Signal::global(|| None);

/// `track` was put in a set: it waits for one no more.
pub fn placed_in_a_set(track: i64) {
    if let Some(one) = take(track) {
        *PLACED.write() = Some(one);
    }
}

/// And taken back out of it.
pub fn out_of_the_set(track: i64) {
    if let Some(one) = PLACED.write().take_if(|one| one.track.id == track) {
        put(one);
    }
}

fn tell(asked: impl std::future::Future<Output = anyhow::Result<()>> + 'static) {
    spawn_forever(async move {
        if let Err(err) = asked.await {
            say_failed(failure(&err));
            // What it has stands.
            read().await;
        }
    });
}

/// Keep, as the player has it.
#[component]
pub fn KeepButton(track: RemoteTrack, #[props(default)] key_shown: bool) -> Element {
    let player = use_context::<Player>();
    let working = use_context::<WorkingSet>();
    let local = use_context::<LocalIds>();
    let place = place_of(track.id, working, local);
    if place == Place::Nowhere {
        return rsx! {};
    }
    let fixed = matches!(place, Place::InSet(_));
    let on = fixed || place == Place::Kept;
    rsx! {
        button {
            class: if on { "on" } else { "" },
            "data-key": key_shown.then_some("k a"),
            "aria-pressed": "{on}",
            disabled: fixed,
            onclick: move |_| {
                let from = player.peek_session().what_plays().map(|what| what.name).unwrap_or_default();
                keep(working, local, track.clone(), from);
            },
            if on { {icons::check()} } else { {icons::plus()} }
            span { class: "ellipsis",
                match place {
                    Place::InSet(set) => format!("In {set}"),
                    Place::Kept => "Kept".into(),
                    _ => "Keep".into(),
                }
            }
            if key_shown { super::playing::KeyName { name: "K" } }
        }
    }
}

/// When something was kept, `ago` seconds before now.
fn ago_words(ago: i64) -> String {
    match ago {
        ..60 => "just now".into(),
        60..3_600 => format!("{} min ago", ago / 60),
        3_600..86_400 => format!("{} h ago", ago / 3_600),
        86_400..172_800 => "yesterday".into(),
        _ => format!("{} days ago", ago / 86_400),
    }
}

/// Kept, on top of the sets.
#[component]
pub fn KeptList() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let mut all = use_signal(|| false);
    let mut making = use_signal(|| false);
    let now = super::sets::now_unix();
    // Another device may have kept some since.
    use_hook(|| spawn_forever(async { let _ = read().await; }));
    let Some(kept) = KEPT() else { return rsx! {} };
    if kept.is_empty() {
        return rsx! {
            section { class: "kept",
                div { class: "kept-head",
                    h3 { "Kept" }
                    span { class: "muted", "Nothing yet. Keep, in the player and in a track's menu, puts it here when no set is open." }
                }
            }
        };
    }
    let count = kept.len();
    let tracks: Vec<RemoteTrack> = kept.iter().map(|one| one.track.clone()).collect();
    let hear = {
        let tracks = tracks.clone();
        move |index: usize| play_list(player, tracks.clone(), index, What::new(Kind::List, "Kept"))
    };
    let shown = if all() { count } else { SHOWN };
    rsx! {
        section { class: "kept",
            div { class: "kept-head",
                h3 { "Kept" }
                span { class: "muted", "{count}, for no set yet" }
                span { class: "spacer" }
                button { onclick: { let hear = hear.clone(); move |_| hear(0) }, {icons::play()} "Hear them" }
                button {
                    disabled: making(),
                    onclick: move |_| {
                        making.set(true);
                        let ids = tracks.iter().map(|track| track.id).collect();
                        spawn_forever(async move {
                            match make_set(ids).await {
                                Ok((id, stay)) => {
                                    if let Some(id) = id {
                                        super::sets::open_in_prep(library, id);
                                    }
                                    if let Some(words) = stay_words(stay, id.is_some()) {
                                        say(player, words);
                                    }
                                }
                                Err(err) => say(player, failure(&err)),
                            }
                            let _ = making.try_write().map(|mut making| *making = false);
                        });
                    },
                    if making() { "Making it…" } else { "Make a set of them" }
                }
            }
            ul { class: "kept-rows",
                for (row, one) in kept.into_iter().enumerate().take(shown) {
                    KeptRow { key: "{one.track.id}", one, now, hear: { let hear = hear.clone(); move |_| hear(row) } }
                }
            }
            if count > SHOWN {
                button { class: "link", onclick: move |_| all.toggle(), if all() { "Show fewer" } else { "Show all {count}" } }
            }
        }
    }
}

#[component]
fn KeptRow(one: Kept, now: i64, hear: EventHandler<()>) -> Element {
    let player = use_context::<Player>();
    let working = use_context::<WorkingSet>();
    let local = use_context::<LocalIds>();
    let library = use_context::<Library>();
    let selection = use_context::<Selection>().0;
    let mut picking = use_signal(|| None::<(f64, f64)>);
    let Kept { track, at, from } = one;
    let id = track.id;
    let mapped = mapped(id, &local.0.read());
    let set = working.id.read().and(working.summary.read().as_ref().map(|set| set.name.clone()));
    let when = ago_words(now - at);
    let playing = player.current().is_some_and(|current| current.id == id);
    rsx! {
        li { class: if playing { "kept-row playing" } else { "kept-row" }, "data-track": "{id}",
            button { class: "kept-open", "aria-label": "Play {track.title}, {track.artist}", onclick: move |_| hear.call(()),
                Cover { url: track.image.clone(), class: "thumb" }
                span { class: "kept-text",
                    span { class: "title ellipsis", "{track.title}" }
                    span { class: "muted ellipsis", "{track.artist} · {when}" if !from.is_empty() { ", from {from}" } }
                }
            }
            if mapped {
                button {
                    class: "kept-set",
                    "aria-label": match &set { Some(set) => format!("Put {} in {set}", track.title), None => format!("Put {} in a set", track.title) },
                    onclick: {
                        let title = track.title.clone();
                        let set = set.clone();
                        move |event: Event<MouseData>| {
                            if set.is_some() {
                                working.add(id, title.clone());
                            } else {
                                let point = event.client_coordinates();
                                picking.set(Some((point.x, point.y)));
                            }
                        }
                    },
                    {icons::plus()}
                    span { class: "kept-where ellipsis", if let Some(set) = &set { "{set}" } else { "Set" } }
                }
            } else {
                button {
                    class: "kept-set",
                    onclick: {
                        let track = track.clone();
                        move |_| open_remote_track(library, selection, &local, track.clone())
                    },
                    "Not on the map yet"
                }
            }
            button { class: "icon-btn", "aria-label": "Take {track.title} out of Kept",
                onclick: {
                    let track = track.clone();
                    move |_| keep(working, local, track.clone(), String::new())
                },
                {icons::close()}
            }
            if let Some((x, y)) = picking() {
                div { class: "menu-backdrop", onclick: move |_| picking.set(None) }
                div { class: "context-menu row-set-menu", style: "left: {x}px; top: {y}px;",
                    super::sets::AddToSet { track_id: id, opened: true }
                }
            }
        }
    }
}

/// A new set of those of `ids` the map holds, which leave Kept, and how many
/// stay in it: what the map does not hold can't be mixed. No set when it holds
/// none.
async fn make_set(ids: Vec<i64>) -> anyhow::Result<(Option<i64>, usize)> {
    let held: HashSet<i64> = backend().space_tracks(ids.clone()).await?.iter().map(|track| track.track_id).collect();
    if held.is_empty() {
        return Ok((None, ids.len()));
    }
    let made = backend().new_set(&NewSet { name: "From Kept".into(), slot: None, ..NewSet::default() }).await?;
    let mut revision = made.revision;
    let mut stay = 0;
    for &track in &ids {
        if !held.contains(&track) {
            stay += 1;
            continue;
        }
        let edit = SetEditRequest { revision, edit: SetEdit::CrateAdd { track, anchor: None } };
        revision = backend().edit_set(made.id, &edit).await?.done()?.revision;
        take(track);
    }
    Ok((Some(made.id), stay))
}

/// What is said of the tracks that `stay` in Kept as a set is made of the
/// others; `made`, whether one was.
fn stay_words(stay: usize, made: bool) -> Option<String> {
    match (stay, made) {
        (0, _) => None,
        (_, false) => Some("None of them is on the map yet, so there is nothing to make a set of".into()),
        (1, _) => Some("1 is not on the map yet, and stays in Kept".into()),
        (stay, _) => Some(format!("{stay} are not on the map yet, and stay in Kept")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_goes_in_the_open_set_when_the_map_holds_it_else_in_kept() {
        let one = Kept { track: RemoteTrack { id: 7, ..Default::default() }, at: 0, from: String::new() };
        let kept = [one];
        let set = |holds| Some(("Friday".to_string(), holds));
        assert_eq!(placed(8, set(false), true, Some(&kept)), Place::ToSet("Friday".into()));
        assert_eq!(placed(8, set(false), false, Some(&kept)), Place::ToKept);
        assert_eq!(placed(8, set(true), true, Some(&kept)), Place::InSet("Friday".into()));
        assert_eq!(placed(8, None, true, Some(&kept)), Place::ToKept);
        assert_eq!(placed(7, None, true, Some(&kept)), Place::Kept);
        // A server older than Kept.
        assert_eq!(placed(8, None, true, None), Place::Nowhere);
        assert_eq!(placed(8, set(false), true, None), Place::ToSet("Friday".into()));
    }

    #[test]
    fn what_stays_in_kept_is_said() {
        assert_eq!(stay_words(0, true), None);
        assert_eq!(stay_words(2, true).unwrap(), "2 are not on the map yet, and stay in Kept");
        assert!(stay_words(2, false).unwrap().starts_with("None of them"));
    }

    #[test]
    fn when_it_was_kept_is_said_in_words() {
        assert_eq!([0, 130, 7_300, 90_000, 400_000].map(ago_words), ["just now", "2 min ago", "2 h ago", "yesterday", "4 days ago"]);
    }
}
