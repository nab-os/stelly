//! Dragging a track onto the queue, from any list of tracks: search results,
//! album and playlist pages, favourites, the track page; or onto Prep's
//! night, see `prep::timeline`, which weighs the set's gaps itself. While it is
//! dragged, every gap still to come in the queue shows whether the track
//! would mix in there: a marker, green, amber or red, with the score of the way in from the row before and the way out
//! into the row after as one, see `bridges::combined` on the server. Let go
//! on a gap, it goes in there: into a mix by those ways when the row before
//! is a track of one, see `mix_edit::drop_at`, else as a plain row, which
//! joins the segment where it lands and which a mixed queue mixes in.
//!
//! The pointer is followed in `mix-drag.js`, a mouse's only: on a touch
//! screen a track goes in from the queue row's menu. The server is asked
//! once a drag, for every gap still to come at once, `/api/mix/fits`, so
//! nothing is asked while the pointer moves. A gap is named by the tracks
//! either side of it, so a marker keeps its answer while rows move.

use super::library::Library;
use super::mix_edit::drop_at;
use super::generate::Generator;
use super::menu::MenuTarget;
use super::mix_next::{level_class, level_words};
use stelly_core::mixing::level_of_score;
use super::player::Player;
use super::Blocklist;
use crate::api::{MixBridge, MixSpot};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use dioxus::prelude::*;
use std::collections::HashMap;

/// The track being dragged, while one is.
pub static DRAG: GlobalSignal<Option<Drag>> = Signal::global(|| None);

/// The most gaps asked about: more than a queue's column shows.
const SPOTS: usize = 200;

/// A track being dragged over the queue: which, what it is when it has been
/// found, and how it goes in at each gap.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    /// Counted up a drag at a time, so a late answer for one drag is not
    /// taken for the next one's.
    pub id: u64,
    pub track_id: i64,
    pub track: Option<RemoteTrack>,
    /// Whether the queue holds it already, so it goes in nowhere.
    pub queued: bool,
    pub fits: Fits,
    /// Whether the queue was shut when the drag started, to shut it again
    /// when the drag comes to nothing.
    pub opened_queue: bool,
}

/// How the dragged track goes in at the queue's gaps, as far as is known.
#[derive(Clone, Debug, PartialEq)]
pub enum Fits {
    Asking,
    /// It has no mix analysis: it goes in anywhere but a mix, plainly.
    Unanalysed,
    /// The server could not be asked.
    Failed,
    Known(HashMap<MixSpot, MixBridge>),
}

/// The marker at one gap: its class and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub class: &'static str,
    pub label: String,
    pub hint: String,
}

/// A score in words.
fn said(score: f64) -> &'static str {
    level_words(level_of_score(score))
}

/// The marker for gap `spot` while `drag` is dragged; `in_mix` when the row
/// before it is a track of a mix, where only a track that mixes goes in.
pub fn marker(drag: &Drag, spot: MixSpot, in_mix: bool) -> Marker {
    let made = |class: &'static str, label: &str, hint: &str| Marker { class, label: label.to_string(), hint: hint.to_string() };
    if drag.queued {
        return made("queued", "queued", "in the queue already");
    }
    let fit = match &drag.fits {
        Fits::Asking => return made("waiting", "…", "weighing how it goes in here"),
        Fits::Failed => return made("waiting", "?", "the server could not be asked how it goes in"),
        Fits::Unanalysed if in_mix => return made("none", "no mix", "not analysed for mixing: it cannot go into a mix"),
        Fits::Unanalysed => return made("plain", "cut", "not analysed for mixing: it goes in cut, not mixed"),
        Fits::Known(fits) => fits.get(&spot),
    };
    match fit.filter(|fit| fit.fits(spot.from.is_some(), spot.to.is_some())) {
        Some(fit) => {
            let class = match level_class(level_of_score(fit.score)) {
                "high" => "good",
                "mid" => "fair",
                _ => "poor",
            };
            let hint = match (&fit.into, &fit.out) {
                (Some(into), Some(out)) => format!("mixes in {} and out {}, {} as one", said(into.score), said(out.score), said(fit.score)),
                (Some(into), None) => format!("mixes in {}", said(into.score)),
                (None, Some(out)) => format!("mixes out {}", said(out.score)),
                (None, None) => String::new(),
            };
            Marker { class, label: said(fit.score).to_string(), hint }
        }
        None if in_mix => made("none", "no mix", "does not mix in here: it cannot go into the mix"),
        None => made("none", "cut", "does not mix in or out here: it goes in cut"),
    }
}

/// The gaps still to come, each named by the tracks either side, once each:
/// what a drag asks the server about.
pub fn spots(queue: &[RemoteTrack], index: usize) -> Vec<MixSpot> {
    let mut seen = std::collections::HashSet::new();
    (index + 1..=queue.len())
        .map(|at| MixSpot { from: Some(queue[at - 1].id), to: queue.get(at).map(|track| track.id) })
        .filter(|spot| seen.insert(*spot))
        .take(SPOTS)
        .collect()
}

/// A marker at the gap before row `at`, between tracks `from` and `to`,
/// while a track is dragged; nothing otherwise.
#[component]
pub fn DropGap(at: usize, from: i64, to: Option<i64>, in_mix: bool) -> Element {
    let Some(drag) = DRAG.read().clone() else {
        return rsx! {};
    };
    let Marker { class, label, hint } = marker(&drag, MixSpot { from: Some(from), to }, in_mix);
    rsx! {
        span { class: "drop-gap {class}", "data-at": "{at}", "aria-label": "{hint}", "{label}" }
    }
}

/// The track whose page is open, which the page's cover drags: it may be
/// one the space does not hold, which nothing else here could name.
static PAGE: std::sync::Mutex<Option<RemoteTrack>> = std::sync::Mutex::new(None);

/// Offer the track of the page shown, for a drag of its cover.
pub fn offer(track: &RemoteTrack) {
    let mut page = PAGE.lock().unwrap_or_else(|e| e.into_inner());
    if page.as_ref() != Some(track) {
        *page = Some(track.clone());
    }
}

fn offered(id: i64) -> Option<RemoteTrack> {
    PAGE.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|track| track.id == id)
}

/// What the drag's script says, in `mix-drag.js`.
fn track_of(message: &serde_json::Value) -> (Option<i64>, Option<MenuTarget>) {
    let id = message.get("track").and_then(|v| v.as_i64());
    let menu = message.get("menu").and_then(|v| v.as_str()).and_then(MenuTarget::parse);
    (id, menu)
}

/// The track a drag picked up, as far as can be told without asking: the
/// shelf's row its menu tag names, when it is the same track, or a space
/// track seen already.
fn known_track(library: Library, blocklist: &Blocklist, id: Option<i64>, menu: Option<&MenuTarget>) -> (Option<i64>, Option<RemoteTrack>) {
    let shelf = match menu {
        Some(MenuTarget::ShelfTrack(index)) => library.shelf.peek().visible_tracks(blocklist).get(*index).cloned(),
        _ => None,
    };
    let id = id.or(match menu {
        Some(MenuTarget::SpaceTrack(id)) => Some(*id),
        _ => shelf.as_ref().map(|track| track.id),
    });
    let Some(id) = id else { return (None, None) };
    let track = shelf.filter(|track| track.id == id).or_else(|| offered(id)).or_else(|| super::space_track(id));
    (Some(id), track)
}

/// Follow the drags `mix-drag.js` reports, onto the queue or the DJ view's
/// timeline alike. Called once, by the queue's drawer, which stays mounted.
pub fn use_mix_drag() {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let library = use_context::<Library>();
    let blocklist = use_context::<Blocklist>();
    let mut count = use_signal(|| 0u64);

    use_future(move || async move {
        let mut handle = document::eval(include_str!("../../assets/mix-drag.js"));
        while let Ok(message) = handle.recv::<serde_json::Value>().await {
            match message.get("type").and_then(|v| v.as_str()) {
                Some("start") => {
                    let (id, menu) = track_of(&message);
                    let (Some(track_id), track) = known_track(library, &blocklist, id, menu.as_ref()) else { continue };
                    // A crate's track may be none the space holds.
                    let track = track.or_else(|| player.crate_tracks.peek().iter().find(|kept| kept.id == track_id).cloned());
                    let next = *count.peek() + 1;
                    count.set(next);
                    let in_dj = *library.view.peek() == super::library::View::Dj;
                    start(player, next, track_id, track, in_dj);
                }
                Some("drop") => {
                    let Some(at) = message.get("at").and_then(|v| v.as_u64()) else { continue };
                    let Some(drag) = DRAG.write().take() else { continue };
                    // Let go on Prep's night: into the set, not the queue.
                    if message.get("prep").and_then(|v| v.as_bool()) == Some(true) {
                        *super::prep::DROPPED.write() = Some((drag.track_id, at as usize));
                        continue;
                    }
                    dropped(player, generator, drag, at as usize);
                }
                Some("cancel") => {
                    if let Some(drag) = DRAG.write().take() {
                        if drag.opened_queue {
                            let mut queue_open = player.queue_open;
                            queue_open.set(false);
                        }
                    }
                }
                _ => {}
            }
        }
    });
}

/// A drag has started: shown at once, the queue opened if it was shut, unless
/// the DJ view is showing, whose timeline takes the track too, and
/// the server asked how the track goes in at every gap still to come.
fn start(player: Player, id: u64, track_id: i64, track: Option<RemoteTrack>, in_dj: bool) {
    let queue = player.queue.peek().clone();
    let index = *player.index.peek();
    let queued = queue.iter().any(|row| row.id == track_id);
    let opened_queue = !in_dj && !*player.queue_open.peek();
    if opened_queue {
        let mut queue_open = player.queue_open;
        queue_open.set(true);
    }
    *DRAG.write() = Some(Drag { id, track_id, track: track.clone(), queued, fits: Fits::Asking, opened_queue });
    let asked = spots(&queue, index);
    spawn(async move {
        let track = match track {
            Some(track) => Some(track),
            None => super::space_meta(track_id).await.map(|meta| meta.as_remote()),
        };
        let fits = if queued || asked.is_empty() {
            Fits::Known(HashMap::new())
        } else {
            match backend().mix_fits(track_id, asked.clone()).await {
                Ok(Some(found)) => Fits::Known(asked.into_iter().zip(found).collect()),
                Ok(None) => Fits::Unanalysed,
                Err(_) => Fits::Failed,
            }
        };
        let mut held = DRAG.write();
        if let Some(drag) = held.as_mut().filter(|drag| drag.id == id) {
            drag.fits = fits;
            drag.track = drag.track.take().or(track);
        }
    });
}

/// The drag let go at the gap before row `at`: the track goes in there, see
/// `mix_edit::drop_at`, once it is known what it is.
fn dropped(player: Player, generator: Generator, drag: Drag, at: usize) {
    let fit = match &drag.fits {
        Fits::Known(fits) => {
            let queue = player.queue.peek();
            let spot = at.checked_sub(1).and_then(|before| queue.get(before)).map(|before| MixSpot {
                from: Some(before.id),
                to: queue.get(at).map(|track| track.id),
            });
            spot.and_then(|spot| fits.get(&spot).cloned())
        }
        _ => None,
    };
    match drag.track {
        Some(track) => drop_at(player, generator, at, track, fit),
        None => {
            spawn(async move {
                match super::space_meta(drag.track_id).await {
                    Some(meta) => drop_at(player, generator, at, meta.as_remote(), fit),
                    None => {
                        let mut status = player.status;
                        status.set(Some("that track could not be found to queue: use its menu instead".into()));
                    }
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MixWay;

    fn drag(fits: Fits) -> Drag {
        Drag { id: 1, track_id: 9, track: None, queued: false, fits, opened_queue: false }
    }

    fn fit(into: Option<f64>, out: Option<f64>, score: f64) -> MixBridge {
        let way = |score| MixWay { score, ..MixWay::default() };
        MixBridge { track_id: 9, into: into.map(way), out: out.map(way), score }
    }

    #[test]
    fn a_marker_is_coloured_by_how_well_it_goes_in() {
        let spot = |from, to| MixSpot { from: Some(from), to };
        let fits: HashMap<MixSpot, MixBridge> = [
            (spot(1, Some(2)), fit(Some(0.81), Some(0.49), 0.63)),
            (spot(2, Some(3)), fit(Some(0.5), Some(0.4), 0.45)),
            (spot(3, Some(4)), fit(Some(0.3), Some(0.2), 0.24)),
            (spot(4, Some(5)), fit(Some(0.9), None, 0.0)),
            (spot(5, None), fit(Some(0.7), None, 0.7)),
        ]
        .into();
        let known = drag(Fits::Known(fits));
        let class = |from, to, in_mix| marker(&known, spot(from, to), in_mix).class;
        assert_eq!(class(1, Some(2), false), "good");
        assert_eq!(marker(&known, spot(1, Some(2)), false).label, "smooth");
        assert_eq!(class(2, Some(3), false), "fair");
        assert_eq!(class(3, Some(4), false), "poor");
        // Into 5 it does not mix out: cut, or refused in a mix.
        assert_eq!(marker(&known, spot(4, Some(5)), false).label, "cut");
        assert_eq!(marker(&known, spot(4, Some(5)), true).label, "no mix");
        assert_eq!(class(4, Some(5), true), "none");
        // At the end there is nothing to mix out into.
        assert_eq!(class(5, None, false), "good");
        // A gap not asked about, the queue having changed meanwhile.
        assert_eq!(class(8, Some(9), false), "none");
    }

    #[test]
    fn a_marker_says_what_is_not_known_yet() {
        let spot = MixSpot { from: Some(1), to: Some(2) };
        assert_eq!(marker(&drag(Fits::Asking), spot, false).class, "waiting");
        assert_eq!(marker(&drag(Fits::Failed), spot, false).class, "waiting");
        assert_eq!(marker(&drag(Fits::Unanalysed), spot, false).class, "plain");
        assert_eq!(marker(&drag(Fits::Unanalysed), spot, true).class, "none");
        let queued = Drag { queued: true, ..drag(Fits::Asking) };
        assert_eq!(marker(&queued, spot, false).class, "queued");
    }

    #[test]
    fn the_gaps_asked_about_are_those_still_to_come_once_each() {
        let queue: Vec<RemoteTrack> = [1, 2, 3, 4].into_iter().map(|id| RemoteTrack { id, ..RemoteTrack::default() }).collect();
        let got = spots(&queue, 1);
        assert_eq!(
            got,
            vec![
                MixSpot { from: Some(2), to: Some(3) },
                MixSpot { from: Some(3), to: Some(4) },
                MixSpot { from: Some(4), to: None },
            ]
        );
        assert!(spots(&queue, 3).iter().all(|spot| spot.to.is_none()));
        assert!(spots(&[], 0).is_empty());
    }
}
