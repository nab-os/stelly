//! The strip at the top of the queue: the tracks that mix best out of the
//! one playing now, so where it can go is in sight without opening its
//! page. Each with its cover, title and artist, how far its tempo moves to
//! meet the track playing, how far the key moves, and the way's score; the
//! way to hear, see `mix_preview`; and one click to put it next. Next is
//! right after the track playing: into its mix, after it, when it is a track
//! of one, see `mix_edit::put_next`, else as a plain play next, which a
//! mixed queue then mixes in. A track of the strip can also be dragged onto
//! the queue, see `mix_drag`.
//!
//! The ranking is the server's, `/api/mix/next`, asked once per track played
//! and kept for the last few, so the strip costs a request when the track
//! changes and nothing when the queue does. What the queue holds already is
//! left out of it as the queue changes, from the same answer. Folded to a
//! line, it stays folded on every track; for a track with no mix analysis
//! the line says so and the strip is otherwise not there.

use super::generate::Generator;
use super::mix_edit::put_next;
use super::mix_next::{key_move, score_class, tempo_change};
use super::mix_preview::{use_previews, Hear, HearLine};
use super::player::Player;
use super::{icons, Cover};
use crate::api::{MixBrief, MixWay, TrackMeta};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use dioxus::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// How many tracks the strip shows: a row to scroll through, not a list.
const SHOWN: usize = 6;

/// How many ways out are asked for, so that what the queue holds can be left
/// out and the strip still be full.
const ASKED: usize = 30;

/// How many tracks' answers are kept: going back and forth between a few
/// tracks asks nothing again.
const KEPT: usize = 8;

/// Whether the strip is open, for every track, while the app runs.
static OPEN: GlobalSignal<bool> = Signal::global(|| true);

/// One way out of the track playing, with what the strip shows of the track
/// it goes into.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub way: MixWay,
    pub track: Option<TrackMeta>,
    pub camelot: Option<String>,
}

/// What the server said of a track's ways out: its key and the ways, `None`
/// when it has no mix analysis.
#[derive(Clone, Debug, PartialEq)]
struct Ways {
    camelot: Option<String>,
    choices: Vec<Choice>,
}

type Answer = Result<Option<Ways>, String>;

/// The last few tracks' answers, newest last.
static CACHE: Mutex<Vec<(i64, Answer)>> = Mutex::new(Vec::new());

fn cached(track_id: i64) -> Option<Answer> {
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.iter().find(|(id, _)| *id == track_id).map(|(_, answer)| answer.clone())
}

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
async fn ways_out(track_id: i64) -> Answer {
    if let Some(answer) = cached(track_id) {
        return answer;
    }
    let answer = asked(track_id).await;
    keep(track_id, &answer);
    answer
}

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
fn joined(ways: Vec<MixWay>, rows: Vec<TrackMeta>, briefs: Vec<MixBrief>) -> Vec<Choice> {
    let mut rows: HashMap<i64, TrackMeta> = rows.into_iter().map(|row| (row.track_id, row)).collect();
    let mut keys: HashMap<i64, Option<String>> = briefs.into_iter().map(|brief| (brief.track_id, brief.camelot)).collect();
    ways.into_iter()
        .map(|way| Choice { track: rows.remove(&way.to), camelot: keys.remove(&way.to).flatten(), way })
        .collect()
}

/// What the strip shows of `choices`: in the server's order, the best
/// `SHOWN` that the queue does not hold, by id or as another release of the
/// same recording, and that the space can name, so they can be queued.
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

/// The strip, at the top of the queue.
#[component]
pub fn MixStrip() -> Element {
    let player = use_context::<Player>();
    use_previews();
    let playing = use_memo(move || player.queue.read().get(*player.index.read()).map(|track| (track.id, track.title.clone())));
    let ways = use_resource(move || async move {
        let (id, _) = playing()?;
        Some((id, ways_out(id).await))
    });

    let Some((playing_id, title)) = playing() else {
        return rsx! {};
    };
    let open = OPEN();
    let answer = ways.read().clone().flatten().filter(|(id, _)| *id == playing_id).map(|(_, answer)| answer);
    let toggle = move |_| {
        let now = *OPEN.peek();
        *OPEN.write() = !now;
    };
    let head = |note: Option<String>| {
        rsx! {
            div {
                class: if open { "mix-strip-head open" } else { "mix-strip-head" },
                title: if open { "fold the tracks to mix into next" } else { "show the tracks to mix into next" },
                onclick: toggle,
                span { class: "chevron", {icons::chevron()} }
                span { class: "ellipsis",
                    "Mix next from "
                    span { class: "title", "{title}" }
                }
                if let Some(note) = note {
                    span { class: "muted ellipsis mix-strip-note", "{note}" }
                }
            }
        }
    };

    match answer {
        None => rsx! { div { class: "mix-strip", {head(Some("weighing…".into()))} } },
        Some(Err(err)) => rsx! { div { class: "mix-strip", {head(Some(err))} } },
        Some(Ok(None)) => rsx! {
            div { class: "mix-strip", p { class: "muted mix-strip-none", "{title} has no mix analysis" } }
        },
        Some(Ok(Some(ways))) => {
            let choices = shown(&ways.choices, &player.queue.read());
            let note = choices.is_empty().then(|| "nothing in reach that is not queued".to_string());
            rsx! {
                div { class: "mix-strip",
                    {head(note)}
                    if open && !choices.is_empty() {
                        div { class: "mix-strip-list",
                            for choice in choices {
                                StripTile { key: "{choice.way.to}", from: playing_id, from_key: ways.camelot.clone(), choice }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// One track of the strip: its cover, title and artist, the tempo change
/// and key move into it, the way's score, to hear it, and to put it next.
/// Dragged, it goes where it is dropped in the queue, see `mix_drag`.
#[component]
fn StripTile(from: i64, from_key: Option<String>, choice: Choice) -> Element {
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
    rsx! {
        div {
            class: "mix-strip-tile",
            "data-mix-drag": "",
            "data-track": "{id}",
            title: "{track.title} — {track.artist}: drag it into the queue, or put it next",
            Cover { url: track.image.clone(), class: "thumb" }
            div { class: "mix-strip-text",
                span { class: "title ellipsis", "{track.title}" }
                span { class: "muted ellipsis", "{track.artist}" }
                span { class: "muted ellipsis mix-strip-detail", "{detail}" }
                HearLine { to: id }
            }
            div { class: "mix-strip-foot",
                span { class: "mix-next-score {score_class(way.score)}", title: "how well the two mix, from 0 to 1", "{way.score:.2}" }
                Hear { from, way: way.clone() }
                button {
                    class: "icon-btn",
                    title: "put it next, mixed in after the track playing",
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        put_next(player, generator, queued.clone());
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
    fn the_strip_leaves_out_what_is_queued_and_keeps_the_servers_order() {
        let choices: Vec<Choice> = (1..=10).map(|id| choice(id, Some(&format!("I{id}")), id != 4)).collect();
        // 2 is queued, 3 is another release of a queued recording, 4 the
        // space cannot name.
        let queue = vec![queued(2, None), queued(50, Some("I3")), queued(99, None)];
        let got: Vec<i64> = shown(&choices, &queue).iter().map(|c| c.way.to).collect();
        assert_eq!(got, vec![1, 5, 6, 7, 8, 9]);
        assert!(shown(&choices[..1], &[queued(1, None)]).is_empty());
    }

    #[test]
    fn the_ways_keep_their_order_with_what_is_known() {
        let ways: Vec<MixWay> = [3, 1, 2].into_iter().map(|to| MixWay { to, ..MixWay::default() }).collect();
        let rows = vec![TrackMeta { track_id: 1, ..TrackMeta::default() }];
        let briefs = vec![MixBrief { track_id: 2, bpm: None, camelot: Some("8A".into()) }];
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
