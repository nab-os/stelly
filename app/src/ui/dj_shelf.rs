//! The DJ view's shelf of candidates: the tracks that mix best out of one
//! track of the queue, the one playing unless a gap further on is chosen in
//! the timeline, when it is the track before that gap. Each with its cover,
//! title and artist, how far its tempo moves to meet that track, how far the
//! key moves, and the way's score; the way to hear, see `mix_preview`; and
//! one click to put it in that gap. Right after the track playing that is
//! putting it next, see `mix_edit::put_next`: into its mix when it is a track
//! of one, else a plain play next, which joins the segment playing and which
//! a mixed queue then mixes in. Further on it goes in as a track dragged
//! there would, see `mix_edit::drop_at`. Any tile can also be dragged onto
//! any gap of the timeline or of the queue, see `mix_drag`.
//!
//! The shelf follows the track before the gap rather than the two either
//! side of it: a DJ looks for where to go from the track they are on, and
//! the server's ranking out of one track is one request kept per track,
//! where the ranking between two, the picker's, is one per gap and is there
//! too, a click away, for a gap that has a track after it to mix out into.
//!
//! The ranking is the server's, `/api/mix/next`, asked once per track and
//! kept for the last few, so the shelf costs a request when the track
//! changes and nothing when the queue does. What the queue holds already is
//! left out of it as the queue changes, from the same answer. For a track
//! with no mix analysis the shelf says so.

// Unmounted from Prep for now: what only it uses is marked as kept for
// Prep, part 2.

use super::dj_ways::tempo_track;
use super::generate::Generator;
use super::mix_edit::{drop_at, put_next};
use super::mix_next::{key_move, level_class, level_words, tempo_change};
use super::mix_preview::{Hear, HearLine};
use super::onward::{onward_words, use_onward_at};
use super::player::Player;
use super::{icons, Cover};
use crate::api::{MixBrief, MixSpot, MixWay, TrackMeta};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use dioxus::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// How many tracks the shelf shows: a page of them, not a list to scroll.
#[allow(dead_code)] // kept for Prep, part 2
const SHOWN: usize = 12;

/// How many ways out are asked for, so that what the queue holds can be left
/// out and the shelf still be full.
#[allow(dead_code)] // kept for Prep, part 2
const ASKED: usize = 40;

/// How many tracks' answers are kept: going back and forth between a few
/// tracks asks nothing again.
#[allow(dead_code)] // kept for Prep, part 2
const KEPT: usize = 8;

/// One way out of a track, with what the shelf shows of the track it goes
/// into.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub way: MixWay,
    pub track: Option<TrackMeta>,
    pub camelot: Option<String>,
}

/// What the server said of a track's ways out: its key and the ways, `None`
/// when it has no mix analysis.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // kept for Prep, part 2
struct Ways {
    camelot: Option<String>,
    choices: Vec<Choice>,
}

#[allow(dead_code)] // kept for Prep, part 2
type Answer = Result<Option<Ways>, String>;

/// The last few tracks' answers, newest last.
#[allow(dead_code)] // kept for Prep, part 2
static CACHE: Mutex<Vec<(i64, Answer)>> = Mutex::new(Vec::new());

#[allow(dead_code)] // kept for Prep, part 2
fn cached(track_id: i64) -> Option<Answer> {
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.iter().find(|(id, _)| *id == track_id).map(|(_, answer)| answer.clone())
}

#[allow(dead_code)] // kept for Prep, part 2
fn keep(track_id: i64, answer: &Answer) {
    // A failure is asked again the next time rather than kept.
    if answer.is_err() {
        return;
    }
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|(id, _)| *id != track_id);
    cache.push((track_id, answer.clone()));
    let over = cache.len().saturating_sub(KEPT);
    cache.drain(..over);
}

/// The ways out of `track_id`, from the cache or the server: the ways, then
/// the rows and keys of the tracks they go into and its own key, at once.
#[allow(dead_code)] // kept for Prep, part 2
async fn ways_out(track_id: i64) -> Answer {
    if let Some(answer) = cached(track_id) {
        return answer;
    }
    let answer = asked(track_id).await;
    keep(track_id, &answer);
    answer
}

#[allow(dead_code)] // kept for Prep, part 2
async fn asked(track_id: i64) -> Answer {
    let Some(ways) = backend().mix_next(track_id, ASKED).await.map_err(|err| format!("{err:#}"))? else {
        return Ok(None);
    };
    let ids: Vec<i64> = ways.iter().map(|way| way.to).collect();
    let mut keyed = ids.clone();
    keyed.push(track_id);
    let (rows, briefs) = futures_util::future::join(backend().space_tracks(ids), backend().mix_briefs(keyed)).await;
    let rows = rows.unwrap_or_default();
    super::remember(&rows);
    let briefs = briefs.unwrap_or_default();
    let camelot = briefs.iter().find(|brief| brief.track_id == track_id).and_then(|brief| brief.camelot.clone());
    Ok(Some(Ways { camelot, choices: joined(ways, rows, briefs) }))
}

/// Each way with its track's row and key, in the server's order.
#[allow(dead_code)] // kept for Prep, part 2
fn joined(ways: Vec<MixWay>, rows: Vec<TrackMeta>, briefs: Vec<MixBrief>) -> Vec<Choice> {
    let mut rows: HashMap<i64, TrackMeta> = rows.into_iter().map(|row| (row.track_id, row)).collect();
    let mut keys: HashMap<i64, Option<String>> = briefs.into_iter().map(|brief| (brief.track_id, brief.camelot)).collect();
    ways.into_iter()
        .map(|way| Choice { track: rows.remove(&way.to), camelot: keys.remove(&way.to).flatten(), way })
        .collect()
}

/// What the shelf shows of `choices`: in the server's order, the best
/// `SHOWN` that the queue does not hold, by id or as another release of the
/// same recording, and that the space can name, so they can be queued.
#[allow(dead_code)] // kept for Prep, part 2
pub fn shown(choices: &[Choice], queue: &[RemoteTrack]) -> Vec<Choice> {
    let ids: HashSet<i64> = queue.iter().map(|track| track.id).collect();
    let isrcs: HashSet<&str> = queue.iter().filter_map(|track| track.isrc.as_deref()).collect();
    choices
        .iter()
        .filter(|choice| !ids.contains(&choice.way.to))
        .filter(|choice| {
            choice.track.as_ref().is_some_and(|track| track.isrc.as_deref().is_none_or(|isrc| !isrcs.contains(isrc)))
        })
        .take(SHOWN)
        .cloned()
        .collect()
}

/// Put `track` in the gap after track `from`: next, when `from` is the track
/// playing, see `put_next`; further on as a track dropped there, weighed
/// there first so that it goes into a mix by its ways, see `drop_at`. The
/// row is found again once the server has answered, the queue having maybe
/// moved meanwhile.
pub(super) fn put_after(player: Player, generator: Generator, from: i64, track: RemoteTrack) {
    let row = player.queue.peek().iter().position(|queued| queued.id == from);
    let Some(row) = row else { return };
    if row == *player.index.peek() {
        put_next(player, generator, track);
        return;
    }
    let to = player.queue.peek().get(row + 1).map(|next| next.id);
    spawn(async move {
        let spot = MixSpot { from: Some(from), to };
        let fit = backend().mix_fits(track.id, vec![spot]).await.ok().flatten().and_then(|fits| fits.into_iter().next());
        let row = player.queue.peek().iter().position(|queued| queued.id == from);
        if let Some(row) = row {
            drop_at(player, generator, row + 1, track, fit);
        }
    });
}

/// The shelf: the best ways out of track `from`, named `title`, each to put
/// in the gap after it. `next` says that gap is right after the track
/// playing. Keyed by `from` where it is drawn, so another track is another
/// shelf, asking for its own ways.
#[component]
pub fn Shelf(from: i64, title: String, next: bool) -> Element {
    let player = use_context::<Player>();
    let ways = use_resource(move || async move { ways_out(from).await });
    let answer = ways.read().clone();
    // How many ways lead on from each tile, at the tempo of the run the
    // track is in, asked for the tiles shown only.
    let session = player.session();
    let anchor = session.queue.iter().position(|track| track.id == from).and_then(|row| tempo_track(&session, row));
    let shown_ids: Vec<i64> = match &answer {
        Some(Ok(Some(found))) => shown(&found.choices, &session.queue).iter().map(|choice| choice.way.to).collect(),
        _ => Vec::new(),
    };
    let onward = use_onward_at(shown_ids, anchor);
    let where_to = if next { "next" } else { "in after it" };

    let body = match answer {
        None => rsx! { p { class: "muted dj-shelf-note", "weighing what mixes out of it…" } },
        Some(Err(err)) => rsx! { p { class: "muted dj-shelf-note", "{err}" } },
        Some(Ok(None)) => rsx! {
            p { class: "muted dj-shelf-note", "{title} has no mix analysis: analyse it under “For mixing” on its page to see what mixes out of it" }
        },
        Some(Ok(Some(found))) => {
            let choices = shown(&found.choices, &session.queue);
            if choices.is_empty() {
                rsx! { p { class: "muted dj-shelf-note", "nothing in reach that is not queued already" } }
            } else {
                rsx! {
                    div { class: "dj-shelf-list",
                        for choice in choices {
                            ShelfTile { key: "{choice.way.to}", from, from_key: found.camelot.clone(), onward: onward.get(&choice.way.to).copied().flatten(), choice, next }
                        }
                    }
                }
            }
        }
    };
    rsx! {
        section { class: "dj-shelf",
            div { class: "dj-section-head",
                h3 { "Out of " span { class: "title", "{title}" } }
                span { class: "muted ellipsis", "the best ways out of it, to put {where_to} or drag onto a gap" }
            }
            {body}
        }
    }
}

/// One track of the shelf: its cover, title and artist, the tempo change
/// and key move into it, how many ways lead on from it, the way's score, to hear it, and to put it in the
/// gap the shelf is for. Dragged, it goes where it is dropped, see
/// `mix_drag`.
#[component]
fn ShelfTile(from: i64, from_key: Option<String>, choice: Choice, next: bool, onward: Option<u32>) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let Choice { way, track, camelot } = choice;
    let Some(track) = track else {
        return rsx! {};
    };
    let id = way.to;
    let detail = [tempo_change(way.ratio), key_move(from_key.as_deref(), camelot.as_deref(), way.key_steps)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let queued = track.as_remote();
    let onward = onward_words(onward);
    rsx! {
        div {
            class: "dj-tile",
            "data-mix-drag": "",
            "data-track": "{id}",
            title: "{track.title} — {track.artist}: drag it onto a gap, or put it in",
            Cover { url: track.image.clone(), class: "dj-tile-cover" }
            div { class: "dj-tile-text",
                span { class: "title ellipsis", "{track.title}" }
                span { class: "muted ellipsis", "{track.artist}" }
                span { class: "muted ellipsis dj-tile-detail", "{detail}" }
                if !onward.is_empty() {
                    span { class: "muted ellipsis dj-tile-detail", title: "how many tracks mix well out of it", "{onward}" }
                }
                HearLine { to: id }
            }
            div { class: "dj-tile-foot",
                span { class: "mix-next-score {level_class(stelly_core::mixing::level_of_score(way.score))}", title: "how well the two mix", "{level_words(stelly_core::mixing::level_of_score(way.score))}" }
                Hear { from, way: way.clone() }
                button {
                    class: "icon-btn",
                    title: if next { "put it next, mixed in after the track playing" } else { "put it in after this track" },
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        put_after(player, generator, from, queued.clone());
                    },
                    {icons::queue()}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(to: i64, isrc: Option<&str>, known: bool) -> Choice {
        let track = known.then(|| TrackMeta { track_id: to, title: format!("t{to}"), isrc: isrc.map(str::to_string), ..TrackMeta::default() });
        Choice { way: MixWay { to, score: 1.0 - to as f64 / 100.0, ..MixWay::default() }, track, camelot: None }
    }

    fn queued(id: i64, isrc: Option<&str>) -> RemoteTrack {
        RemoteTrack { id, isrc: isrc.map(str::to_string), ..RemoteTrack::default() }
    }

    #[test]
    fn the_shelf_leaves_out_what_is_queued_and_keeps_the_servers_order() {
        let choices: Vec<Choice> = (1..=20).map(|id| choice(id, Some(&format!("I{id}")), id != 4)).collect();
        // 2 is queued, 3 is another release of a queued recording, 4 the
        // space cannot name.
        let queue = vec![queued(2, None), queued(50, Some("I3")), queued(99, None)];
        let got: Vec<i64> = shown(&choices, &queue).iter().map(|c| c.way.to).collect();
        let expected: Vec<i64> = [1].into_iter().chain(5..).take(SHOWN).collect();
        assert_eq!(got, expected);
        assert!(shown(&choices[..1], &[queued(1, None)]).is_empty());
    }

    #[test]
    fn the_ways_keep_their_order_with_what_is_known() {
        let ways: Vec<MixWay> = [3, 1, 2].into_iter().map(|to| MixWay { to, ..MixWay::default() }).collect();
        let rows = vec![TrackMeta { track_id: 1, ..TrackMeta::default() }];
        let briefs = vec![MixBrief { track_id: 2, bpm: None, camelot: Some("8A".into()), energy: None }];
        let got = joined(ways, rows, briefs);
        assert_eq!(got.iter().map(|c| c.way.to).collect::<Vec<_>>(), vec![3, 1, 2]);
        assert!(got[1].track.is_some() && got[0].track.is_none());
        assert_eq!(got[2].camelot.as_deref(), Some("8A"));
    }

    #[test]
    fn the_last_few_answers_are_kept_and_failures_are_not() {
        let answer = |n: usize| -> Answer { Ok(Some(Ways { camelot: None, choices: vec![choice(n as i64, None, true)] })) };
        for id in 1000..1000 + KEPT as i64 + 2 {
            keep(id, &answer(id as usize));
        }
        assert!(cached(1000).is_none(), "the oldest went");
        assert_eq!(cached(1000 + KEPT as i64 + 1), Some(answer(1000 + KEPT + 1)));
        keep(2000, &Err("down".into()));
        assert!(cached(2000).is_none());
    }
}
