//! A running set is not ended by a stray press: whatever would replace the
//! queue while one plays is held here, and asked about first. Every such
//! gesture goes through `player`'s `play_list`, `play_album` and
//! `clear_queue`, so a new button is guarded without knowing of it.
//!
//! What is asked is what the person likely meant: with a track pressed, a
//! request, put in the set where it mixes best, as the night's own does; and
//! while another device plays the night, to hear it on this one alone.

use super::dj::local_seconds;
use super::place::ONLY_HERE;
use super::player::{go_alone, may_go_alone, replace_queue, request, Player};
use crate::catalogue::RemoteTrack;
use crate::session::{GroupKind, Kind, Op, Playing, Session};
use dioxus::prelude::*;

/// Why something is asked about first.
#[derive(Clone, Debug, PartialEq)]
pub enum Over {
    /// It would end this set.
    Set(String),
    /// It is a dig or a rehearsal, and everyone in this room would hear it.
    Room(String),
    /// This set is someone else's to run: it can't be ended.
    Theirs(String),
}

/// What is held until answered: the op, and why.
#[derive(Clone, PartialEq)]
pub struct Held {
    pub over: Over,
    pub op: Op,
    /// What goes with it, once it is made.
    pub then: Vec<Op>,
}

/// The gesture waiting for its answer, one at a time: the last one.
pub static HELD: GlobalSignal<Option<Held>> = Signal::global(|| None);

/// Whether a request is being placed for it, which is waited for.
static ASKING: GlobalSignal<bool> = Signal::global(|| false);

/// Keep the set, and let go of what is held.
pub fn keep() {
    if !*ASKING.peek() {
        *HELD.write() = None;
    }
}

/// How long where a request went stays said.
const SAID_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// The set `op` would end, if there is one playing: it has not ended, paused
/// or not. Only for the ops that replace the whole queue.
pub fn would_end<'a>(set: Option<&'a Playing>, op: &Op) -> Option<&'a str> {
    matches!(op, Op::Load { .. } | Op::Dig { .. } | Op::Rehearse { .. } | Op::Clear).then_some(set?).filter(|set| !set.ended).map(|set| set.name.as_str())
}

/// What `op`, on `session`, is to be asked about for: a set it would end, or
/// a room where a dig or a rehearsal starts. One after the other of either is
/// asked about once.
pub fn over(session: &Session, op: &Op) -> Option<Over> {
    if let Some(set) = would_end(session.set.as_ref(), op) {
        return Some(Over::Set(set.to_string()));
    }
    let kind = session.what.as_ref().map(|what| &what.kind);
    let asks = match op {
        Op::Dig { .. } => !matches!(kind, Some(Kind::Dig)),
        Op::Rehearse { .. } => !matches!(kind, Some(Kind::Rehearsal { .. })),
        _ => false,
    };
    let room = session.room.as_ref().filter(|_| asks)?;
    Some(Over::Room(room.name.clone()))
}

/// What `op` would put on that nobody chose a track of, by its name: a radio,
/// a mix.
fn made(op: &Op) -> Option<&str> {
    match op {
        Op::Dig { name, .. } | Op::Rehearse { name, .. } => Some(name),
        Op::Load { group: Some(GroupKind::Generated { .. } | GroupKind::Mix(_)), what: Some(what), .. } => Some(&what.name),
        _ => None,
    }
}

/// The track pressed, for a request: the one `op` would start. None for what
/// is made, whose first track nobody chose.
fn pressed(op: &Op) -> Option<&RemoteTrack> {
    match op {
        _ if made(op).is_some() => None,
        Op::Load { tracks, index, .. } => tracks.get(*index),
        _ => None,
    }
}

/// The question, over everything while something is held.
#[component]
pub fn SetGuard() -> Element {
    let player = use_context::<Player>();
    let mut said = use_signal(|| None::<Result<String, String>>);

    if let Some(outcome) = said() {
        let failed = outcome.is_err();
        let words = outcome.unwrap_or_else(|why| format!("It could not go in the set: {why}"));
        return rsx! {
            div { class: if failed { "added-line failed" } else { "added-line" }, role: "status", span { "{words}" } }
        };
    }
    let Some(held) = HELD() else {
        return rsx! {};
    };
    let asking = ASKING();
    let track = pressed(&held.op).cloned();
    let room = matches!(held.over, Over::Room(_));
    let theirs = matches!(held.over, Over::Theirs(_));
    let alone = may_go_alone(player) && !matches!(held.op, Op::Clear);
    let clearing = matches!(held.op, Op::Clear);
    let rehearsing = matches!(held.op, Op::Rehearse { .. });

    rsx! {
        div {
            class: "guard",
            onclick: move |_| keep(),
            onkeydown: move |event| {
                if event.key() == Key::Escape {
                    event.stop_propagation();
                    keep();
                }
            },
            div {
                class: "guard-card",
                role: "alertdialog",
                "aria-modal": "true",
                "aria-label": match held.over { Over::Set(_) | Over::Theirs(_) => "A set is on", Over::Room(_) => "Everyone would hear it" },
                onclick: move |event| event.stop_propagation(),
                h2 {
                    match &held.over {
                        Over::Set(set) | Over::Theirs(set) if *player.playing.read() => format!("“{set}” is playing"),
                        Over::Set(set) | Over::Theirs(set) => format!("“{set}” is paused"),
                        Over::Room(room) => format!("Everyone in {room} would hear it"),
                    }
                }
                p {
                    match track.as_ref().map(|track| track.title.as_str()).or(made(&held.op)) {
                        _ if theirs => "It is someone else's to run.".to_string(),
                        _ if room && rehearsing => "A rehearsal tries a set out before its night.".to_string(),
                        _ if room => "A dig plays the best 30 seconds of one track after the other.".to_string(),
                        Some(name) if rehearsing => format!("Rehearsing “{name}” now would end the set."),
                        Some(name) => format!("Playing “{name}” now would end the set."),
                        None if clearing => "Emptying the queue would end the set and stop the music.".to_string(),
                        None => "This would end the set.".to_string(),
                    }
                }
                div { class: "guard-actions",
                    // First, and focused: Enter, Escape and a press outside
                    // all leave the set playing.
                    button {
                        class: "primary",
                        disabled: asking,
                        onmounted: move |button| async move {
                            let _ = button.set_focus(true).await;
                        },
                        onclick: move |_| keep(),
                        if room { "Leave the room as it is" } else { "Keep the set" }
                    }
                    if alone {
                        button {
                            disabled: asking,
                            onclick: move |_| {
                                if let Some(held) = HELD.write().take() {
                                    go_alone(player, std::iter::once(held.op).chain(held.then).collect());
                                }
                            },
                            "Play it {ONLY_HERE.to_lowercase()}"
                        }
                    }
                    if let Some(track) = track {
                        button {
                            disabled: asking,
                            onclick: move |_| {
                                let track = track.clone();
                                *ASKING.write() = true;
                                spawn(async move {
                                    let now = local_seconds().await;
                                    let outcome = request(player, track, now).await;
                                    *ASKING.write() = false;
                                    *HELD.write() = None;
                                    said.set(Some(outcome));
                                    tokio::time::sleep(SAID_FOR).await;
                                    said.set(None);
                                });
                            },
                            if asking { "Finding its place…" } else { "Add as a request" }
                        }
                    }
                    if !theirs {
                    button {
                        class: if room { "" } else { "danger" },
                        disabled: asking,
                        onclick: move |_| {
                            let held = HELD.write().take();
                            for op in held.into_iter().flat_map(|held| std::iter::once(held.op).chain(held.then)) {
                                replace_queue(player, op);
                            }
                        },
                        match (room, rehearsing) {
                            (true, true) => "Rehearse there",
                            (true, false) => "Dig there",
                            (false, true) => "End the set and rehearse",
                            _ if clearing => "End the set and clear",
                            _ => "End the set and play",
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
    use crate::api::Recipe;
    use crate::session::What;

    fn load() -> Op {
        Op::Load { tracks: Vec::new(), index: 0, group: None, what: None, on: false }
    }

    #[test]
    fn what_is_made_is_named_and_is_no_request() {
        let recipe = Recipe::Station { name: "Trance".into(), styles: Vec::new(), phrase: None, new: 0.5, energy: 0.0, seed: None, skip: 0 };
        let of = |group: Option<GroupKind>| Op::Load { tracks: vec![RemoteTrack::default()], index: 0, what: group.as_ref().and_then(|kind| What::made(kind, |_| None)), group, on: false };
        let op = of(Some(GroupKind::Generated { recipe }));
        assert_eq!((made(&op), pressed(&op)), (Some("Trance radio"), None));
        assert!(made(&of(None)).is_none() && pressed(&of(None)).is_some());
    }

    #[test]
    fn a_dig_is_asked_about_in_a_room_and_over_a_set() {
        let dig = || Op::Dig { tracks: vec![RemoteTrack::default()], parts: vec![], name: "New to you".into(), recipe: Recipe::Other };
        let room = Session { room: Some(crate::session::InRoom { name: "Salon".into(), ..Default::default() }), ..Session::default() };
        assert_eq!(over(&room, &dig()), Some(Over::Room("Salon".into())));
        assert_eq!(over(&room, &load()), None);
        assert_eq!(over(&Session { what: Some(What::new(Kind::Dig, "Just out")), ..room.clone() }, &dig()), None);
        let live = Session { set: Some(Playing { name: "Friday".into(), ..Playing::default() }), ..room.clone() };
        assert_eq!(over(&live, &dig()), Some(Over::Set("Friday".into())));
        assert_eq!((made(&dig()), pressed(&dig())), (Some("New to you"), None));
        assert_eq!(over(&Session::default(), &dig()), None);
        let rehearse = || Op::Rehearse { rehearsal: Default::default(), name: "Saturday".into(), pieces: vec![], parts: vec![], second: 0.0, into: None };
        assert_eq!((over(&live, &rehearse()), over(&room, &rehearse())), (Some(Over::Set("Friday".into())), Some(Over::Room("Salon".into()))));
        let rehearsing = Session { what: Some(What::new(Kind::Rehearsal { set: None }, "One into Two")), ..room };
        assert_eq!(over(&rehearsing, &rehearse()), None);
    }

    #[test]
    fn only_what_replaces_the_queue_of_a_running_set_is_held() {
        let running = Playing { name: "Friday".into(), ..Playing::default() };
        assert_eq!(would_end(Some(&running), &load()), Some("Friday"));
        assert_eq!(would_end(Some(&running), &Op::Clear), Some("Friday"));
        // What leaves the set playing is never asked about.
        assert_eq!(would_end(Some(&running), &Op::Append { tracks: Vec::new(), group: None }), None);
        assert_eq!(would_end(Some(&running), &Op::PlayNext { tracks: Vec::new(), group: None }), None);
        assert_eq!(would_end(Some(&running), &Op::EndSet), None);
        // Nor anything with no set, or one that has ended.
        assert_eq!(would_end(None, &load()), None);
        let ended = Playing { ended: true, ..running };
        assert_eq!(would_end(Some(&ended), &load()), None);
    }
}
