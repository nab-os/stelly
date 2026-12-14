//! The DJ view's crate: tracks to play at some point, kept in the session
//! for every device, see `Session::crate_tracks`, put there from a track's
//! menu and taken out of it there or here. A track leaves it once it is
//! queued to come or plays, so what is in it is always still to place.
//!
//! Each track shows the gap it fits best among those the timeline shows,
//! and its score there: the server is asked how it goes in at each of
//! them, `/api/mix/fits`, as a drag asks, see `mix_drag`. That is one
//! request a track, so only the first few are weighed, and each answer is
//! kept by the track and the gaps it was asked about, so the panel asks
//! again only when the gaps shown change. *Put in best gap* places it as the
//! shelf does, see `dj_shelf::put_after`, and a tile drags onto any gap of
//! the timeline or the queue, see `mix_drag`.

use super::dj::shown_rows;
use super::dj_shelf::put_after;
use super::generate::Generator;
use super::mix_next::{level_class, level_words};
use super::player::{uncrate, Player};
use super::{icons, Cover};
use crate::api::{MixBridge, MixSpot};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::Session;
use dioxus::prelude::*;
use std::sync::Mutex;

/// How many of the crate's tracks are weighed against the gaps shown at
/// once, the first in it: a request each.
const WEIGHED: usize = 8;

/// How many answers are kept.
const KEPT: usize = 64;

/// Whether the crate is folded to its head.
static FOLDED: GlobalSignal<bool> = Signal::global(|| false);

/// How a track goes in at each gap asked about, in their order; `None` when
/// it has no mix analysis.
type Fits = Result<Option<Vec<MixBridge>>, String>;

/// A track and the gaps asked about.
type Asked = (i64, Vec<MixSpot>);

/// The answers known, by track and the gaps asked about, newest last.
static CACHE: Mutex<Vec<(Asked, Fits)>> = Mutex::new(Vec::new());

fn cached(track_id: i64, spots: &[MixSpot]) -> Option<Fits> {
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.iter().find(|((id, asked), _)| *id == track_id && asked == spots).map(|(_, fits)| fits.clone())
}

fn keep(track_id: i64, spots: Vec<MixSpot>, fits: &Fits) {
    // A failure is asked again the next time rather than kept.
    if fits.is_err() {
        return;
    }
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|((id, asked), _)| !(*id == track_id && *asked == spots));
    cache.push(((track_id, spots), fits.clone()));
    let over = cache.len().saturating_sub(KEPT);
    cache.drain(..over);
}

/// Ask how each of `ids` goes in at `spots`, those not known yet, all at
/// once.
async fn weigh(ids: Vec<i64>, spots: Vec<MixSpot>) {
    if spots.is_empty() {
        return;
    }
    let asked = ids.into_iter().filter(|id| cached(*id, &spots).is_none()).map(|id| {
        let spots = spots.clone();
        async move {
            let fits = backend().mix_fits(id, spots.clone()).await.map_err(|err| format!("{err:#}"));
            keep(id, spots, &fits);
        }
    });
    futures_util::future::join_all(asked).await;
}

/// The gaps the timeline shows, each named by the tracks either side of it.
fn spots_shown(session: &Session, end: usize) -> Vec<MixSpot> {
    (session.index..end.min(session.queue.len()))
        .map(|row| MixSpot { from: Some(session.queue[row].id), to: session.queue.get(row + 1).map(|next| next.id) })
        .collect()
}

/// Which of `spots` a track goes in at best, by `fits`, given in their
/// order, and its score there: of those it mixes into and out of, as far as
/// there are tracks either side, the highest, the first of equals. `None`
/// when it fits nowhere.
pub fn best_spot(fits: &[MixBridge], spots: &[MixSpot]) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64)> = None;
    for (at, (fit, spot)) in fits.iter().zip(spots).enumerate() {
        if fit.score <= 0.0 || !fit.fits(spot.from.is_some(), spot.to.is_some()) {
            continue;
        }
        if best.is_none_or(|(_, score)| fit.score > score) {
            best = Some((at, fit.score));
        }
    }
    best
}

/// What a crate track's tile says of where it fits.
#[derive(Clone, Debug, PartialEq)]
enum Fit {
    /// Past the first few, which are all that are weighed.
    NotWeighed,
    Asking,
    Failed(String),
    Unanalysed,
    Nowhere,
    /// Best after track `from`, at `score`.
    Best { from: i64, score: f64 },
}

fn fit_of(track_id: i64, weighed: bool, spots: &[MixSpot]) -> Fit {
    if !weighed {
        return Fit::NotWeighed;
    }
    match cached(track_id, spots) {
        None => Fit::Asking,
        Some(Err(err)) => Fit::Failed(err),
        Some(Ok(None)) => Fit::Unanalysed,
        Some(Ok(Some(fits))) => match best_spot(&fits, spots).and_then(|(at, score)| Some((spots[at].from?, score))) {
            Some((from, score)) => Fit::Best { from, score },
            None => Fit::Nowhere,
        },
    }
}

/// What a tile says of `fit`, against `session`, and the gap it fits best,
/// by the track before it, with its score.
fn fit_words(fit: &Fit, session: &Session) -> (String, Option<(i64, f64)>) {
    match fit {
        Fit::NotWeighed => (format!("only the first {WEIGHED} are weighed"), None),
        Fit::Asking => ("weighing where it fits…".to_string(), None),
        Fit::Failed(err) => (err.clone(), None),
        Fit::Unanalysed => ("no mix analysis: it goes in cut, not mixed".to_string(), None),
        Fit::Nowhere => ("mixes into none of the gaps shown".to_string(), None),
        // Weighed at the gaps `session` shows, so `from` is a row of it.
        Fit::Best { from, score } => {
            let playing = session.queue.get(session.index).is_some_and(|track| track.id == *from);
            let title = session.queue.iter().find(|queued| queued.id == *from).map_or("", |track| track.title.as_str());
            let words = if playing { "best next".to_string() } else { format!("best after {title}") };
            (words, Some((*from, *score)))
        }
    }
}

/// The crate, under the shelf: each track with where it fits best among the
/// gaps shown, to put it there, drag it onto a gap, or take it out.
#[component]
pub fn Crate() -> Element {
    let player = use_context::<Player>();
    let tracks = player.crate_tracks.read().clone();
    let session = player.session();
    let spots = spots_shown(&session, shown_rows(&session).end);
    let folded = FOLDED();
    // Folded, nothing is asked.
    let ids: Vec<i64> = if folded { Vec::new() } else { tracks.iter().take(WEIGHED).map(|track| track.id).collect() };
    let asked = spots.clone();
    let done = use_resource(use_reactive!(|ids, asked| async move { weigh(ids, asked).await }));
    // Reading it is what draws again once the answers are in.
    let _ = done.read();
    let count = tracks.len();

    rsx! {
        section { class: "dj-crate",
            div { class: "dj-section-head",
                h3 { "Crate" }
                span { class: "muted ellipsis",
                    if count == 0 { "tracks to play at some point" } else { "{count} to play at some point, each where it fits best in what is coming up" }
                }
                button {
                    class: "link",
                    title: if folded { "show the crate" } else { "fold the crate away" },
                    onclick: move |_| *FOLDED.write() = !folded,
                    if folded { "show" } else { "fold" }
                }
            }
            if !folded {
                if tracks.is_empty() {
                    p { class: "muted dj-shelf-note", "Nothing in it yet: put a track in from its menu, “To the crate”, to keep it for later here." }
                } else {
                    div { class: "dj-shelf-list",
                        for (n, track) in tracks.into_iter().enumerate() {
                            {
                                let (said, best) = fit_words(&fit_of(track.id, n < WEIGHED, &spots), &session);
                                rsx! { CrateTile { key: "{track.id}", said, best, track } }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One track of the crate: its cover, title and artist, where it fits best
/// and how well, to put it there, and to take it out. Dragged, it goes where
/// it is dropped, see `mix_drag`.
#[component]
fn CrateTile(track: RemoteTrack, said: String, best: Option<(i64, f64)>) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let id = track.id;
    let title = format!("{} — {}: drag it onto a gap, or put it in its best one", track.title, track.artist);
    let queued = track.clone();
    let level = best.map(|(_, score)| stelly_core::mixing::level_of_score(score));
    rsx! {
        div {
            class: "dj-tile",
            "data-mix-drag": "",
            "data-track": "{id}",
            title,
            Cover { url: track.image.clone(), class: "dj-tile-cover" }
            div { class: "dj-tile-text",
                span { class: "title ellipsis", "{track.title}" }
                span { class: "muted ellipsis", "{track.artist}" }
                span { class: "muted ellipsis dj-tile-detail", "{said}" }
            }
            div { class: "dj-tile-foot",
                if let Some(level) = level {
                    span { class: "mix-next-score {level_class(level)}", title: "how well it goes in there", "{level_words(level)}" }
                }
                if let Some((from, _)) = best {
                    button {
                        class: "icon-btn",
                        title: "put it in the gap it fits best",
                        onclick: move |event: Event<MouseData>| {
                            event.stop_propagation();
                            put_after(player, generator, from, queued.clone());
                        },
                        {icons::queue()}
                    }
                }
                button {
                    class: "icon-btn",
                    title: "take it out of the crate",
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        uncrate(player, id);
                    },
                    {icons::close()}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MixWay;

    fn fit(into: Option<f64>, out: Option<f64>, score: f64) -> MixBridge {
        let way = |score| MixWay { score, ..MixWay::default() };
        MixBridge { track_id: 9, into: into.map(way), out: out.map(way), score }
    }

    fn spot(from: i64, to: Option<i64>) -> MixSpot {
        MixSpot { from: Some(from), to }
    }

    #[test]
    fn the_best_spot_is_the_highest_fit() {
        let spots = vec![spot(1, Some(2)), spot(2, Some(3)), spot(3, Some(4)), spot(4, None)];
        // Into 4 it scores highest but does not mix out of 3 into it.
        let fits = vec![fit(Some(0.5), Some(0.5), 0.5), fit(Some(0.8), Some(0.7), 0.75), fit(Some(0.9), None, 0.9), fit(Some(0.6), None, 0.6)];
        assert_eq!(best_spot(&fits, &spots), Some((1, 0.75)));
        // Of equals, the first; at the queue's end a way in is enough.
        let even = vec![fit(Some(0.6), Some(0.6), 0.6), fit(Some(0.6), Some(0.6), 0.6), fit(None, None, 0.0), fit(Some(0.7), None, 0.7)];
        assert_eq!(best_spot(&even, &spots), Some((3, 0.7)));
        assert_eq!(best_spot(&even[..2], &spots), Some((0, 0.6)));
    }

    #[test]
    fn no_fit_anywhere_has_no_best_spot() {
        let spots = vec![spot(1, Some(2)), spot(2, None)];
        let fits = vec![fit(Some(0.9), None, 0.0), fit(None, None, 0.0)];
        assert_eq!(best_spot(&fits, &spots), None);
        assert_eq!(best_spot(&[], &spots), None);
        assert_eq!(best_spot(&fits, &[]), None);
    }

    #[test]
    fn a_best_gap_is_named_by_the_track_before_it() {
        let queue: Vec<RemoteTrack> = [1, 2, 3].into_iter().map(|id| RemoteTrack { id, title: format!("t{id}"), ..RemoteTrack::default() }).collect();
        let session = Session { queue, index: 1, ..Session::default() };
        let words = |from| fit_words(&Fit::Best { from, score: 0.6 }, &session);
        assert_eq!(words(2), ("best next".to_string(), Some((2, 0.6))));
        assert_eq!(words(3), ("best after t3".to_string(), Some((3, 0.6))));
        assert_eq!(fit_words(&Fit::Nowhere, &session).1, None);
    }

    #[test]
    fn the_gaps_weighed_are_those_shown() {
        let queue: Vec<RemoteTrack> = [1, 2, 3, 4].into_iter().map(|id| RemoteTrack { id, ..RemoteTrack::default() }).collect();
        let session = Session { queue, index: 1, ..Session::default() };
        assert_eq!(spots_shown(&session, 3), vec![spot(2, Some(3)), spot(3, Some(4))]);
        assert_eq!(spots_shown(&session, 4), vec![spot(2, Some(3)), spot(3, Some(4)), spot(4, None)]);
    }

    #[test]
    fn answers_are_kept_by_track_and_gaps_and_failures_are_not() {
        let spots = vec![spot(7001, Some(7002))];
        let other = vec![spot(7002, None)];
        keep(7100, spots.clone(), &Ok(Some(vec![fit(Some(0.5), Some(0.5), 0.5)])));
        assert!(cached(7100, &spots).is_some());
        assert!(cached(7100, &other).is_none(), "other gaps are asked again");
        keep(7101, spots.clone(), &Err("down".into()));
        assert!(cached(7101, &spots).is_none());
        assert_eq!(fit_of(7100, true, &spots), Fit::Best { from: 7001, score: 0.5 });
        assert_eq!(fit_of(7100, false, &spots), Fit::NotWeighed);
        assert_eq!(fit_of(7102, true, &spots), Fit::Asking);
    }
}
