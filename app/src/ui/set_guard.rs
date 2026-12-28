//! A running set is not ended by a stray press: whatever would replace the
//! queue while one plays is held here, and asked about first. Every such
//! gesture goes through `player`'s `play_list`, `play_album` and
//! `clear_queue`, so a new button is guarded without knowing of it.
//!
//! What is asked is what the person likely meant: with a track pressed, a
//! request, put in the set where it mixes best, as Live's own does.

use super::dj::local_seconds;
use super::player::{replace_queue, request, Player};
use crate::catalogue::RemoteTrack;
use crate::session::{GroupKind, Op, Playing};
use dioxus::prelude::*;

/// What is held until answered: the op, and the set it would end.
#[derive(Clone, PartialEq)]
pub struct Held {
    pub set: String,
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
    matches!(op, Op::Load { .. } | Op::Clear).then_some(set?).filter(|set| !set.ended).map(|set| set.name.as_str())
}

/// What `op` would put on that nobody chose a track of, by its name: a radio,
/// a mix.
fn made(op: &Op) -> Option<&str> {
    match op {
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
    let clearing = matches!(held.op, Op::Clear);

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
                "aria-label": "A set is on",
                onclick: move |event| event.stop_propagation(),
                h2 { if *player.playing.read() { "“{held.set}” is playing" } else { "“{held.set}” is paused" } }
                p {
                    match track.as_ref().map(|track| track.title.as_str()).or(made(&held.op)) {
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
                        "Keep the set"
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
                    button {
                        class: "danger",
                        disabled: asking,
                        onclick: move |_| {
                            let held = HELD.write().take();
                            for op in held.into_iter().flat_map(|held| std::iter::once(held.op).chain(held.then)) {
                                replace_queue(player, op);
                            }
                        },
                        if clearing { "End the set and clear" } else { "End the set and play" }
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
