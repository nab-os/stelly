//! Where to go next from a mix-analysed track, on its page under the
//! waveform, as the server's `/api/mix/next` ranks it: the best few tracks
//! to mix into, each with where the mix leaves this one and enters the next,
//! how far the next one's tempo moves to meet it, how far the key moves, the
//! step in loudness, and whether a drop is lost in it. Each can be heard,
//! see `mix_preview`.

use super::icons;
use stelly_core::mixing::Level;
use super::library::Library;
use super::mix_preview::{use_previews, Hear, HearLine};
use super::generate::Generator;
use super::mix_edit::put_next;
use super::player::Player;
use super::{Cover, Selection};
use crate::api::{MixBrief, MixWay, TrackMeta};
use crate::backend::backend;
use dioxus::prelude::*;
use std::collections::HashMap;

/// How many ways are shown: enough to choose from, few enough to read.
const SHOWN: usize = 8;

/// One way out, with what the page shows of the track it goes into: its row
/// in the space, `None` for a track the space does not hold, and its key.
#[derive(Clone, PartialEq)]
struct Next {
    way: MixWay,
    track: Option<TrackMeta>,
    camelot: Option<String>,
}

/// The ways out of `track_id`, `camelot` its own key, for the key steps. The
/// track page is keyed by its track, so another track asks afresh.
#[component]
pub fn MixNext(track_id: i64, camelot: Option<String>) -> Element {
    let next = use_resource(move || async move { ways_out(track_id).await });
    use_previews();

    rsx! {
        div { class: "mix-next",
            h3 { class: "shelf-head", "Where to go next" }
            match &*next.read() {
                None => rsx! { p { class: "muted", "weighing the ways out…" } },
                Some(Err(err)) => rsx! { p { class: "muted", "{err}" } },
                Some(Ok(None)) => rsx! { p { class: "muted", "no mix analysis on the server for this track" } },
                Some(Ok(Some(ways))) if ways.is_empty() => rsx! {
                    p { class: "muted", "nothing analysed for mixing is within reach of this tempo" }
                },
                Some(Ok(Some(ways))) => rsx! {
                    ul { class: "list mix-next-list",
                        for next in ways.iter().cloned() {
                            WayOut { key: "{next.way.to}", track_id, from: camelot.clone(), next }
                        }
                    }
                },
            }
        }
    }
}

/// The best ways out, with the rows and keys of the tracks they go into,
/// both asked at once. The rows are remembered, so that opening one finds it
/// without asking again; a track whose row or key could not be had is still
/// listed, by its id.
async fn ways_out(track_id: i64) -> Result<Option<Vec<Next>>, String> {
    let Some(ways) = backend().mix_next(track_id, SHOWN).await.map_err(|err| format!("{err:#}"))? else {
        return Ok(None);
    };
    let ids: Vec<i64> = ways.iter().map(|way| way.to).collect();
    let (rows, briefs) = futures_util::future::join(backend().space_tracks(ids.clone()), backend().mix_briefs(ids)).await;
    let rows = rows.unwrap_or_default();
    super::remember(&rows);
    Ok(Some(joined(ways, rows, briefs.unwrap_or_default())))
}

/// Each way with its track's row and key, in the server's order, the best
/// `SHOWN` of them.
fn joined(ways: Vec<MixWay>, rows: Vec<TrackMeta>, briefs: Vec<MixBrief>) -> Vec<Next> {
    let mut rows: HashMap<i64, TrackMeta> = rows.into_iter().map(|row| (row.track_id, row)).collect();
    let mut keys: HashMap<i64, Option<String>> = briefs.into_iter().map(|brief| (brief.track_id, brief.camelot)).collect();
    ways.into_iter()
        .take(SHOWN)
        .map(|way| Next {
            track: rows.remove(&way.to),
            camelot: keys.remove(&way.to).flatten(),
            way,
        })
        .collect()
}

/// One way out of `track_id` as a row: the track, clickable to its page, the
/// transition in a line under it, how hearing it is going, its score, and
/// what can be done with it.
#[component]
fn WayOut(track_id: i64, from: Option<String>, next: Next) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let library = use_context::<Library>();
    let selection = use_context::<Selection>().0;
    let Next { way, track, camelot } = next;

    let id = way.to;
    let known = track.is_some();
    let (title, artist, image) = match &track {
        Some(track) => (track.title.clone(), track.artist.clone(), track.image.clone()),
        None => (format!("track {id}"), String::new(), None),
    };
    let line = detail(&way, from.as_deref(), camelot.as_deref());
    let heard = way.clone();
    let drop = drops_note(way.drop_lands, way.cuts_drop);

    rsx! {
        li {
            class: if known { "row mix-next-row" } else { "row mix-next-row unknown" },
            title: if known { "open its page" } else { "not in your space" },
            onclick: move |_| {
                if known {
                    super::open_track(library, selection, id);
                }
            },
            Cover { url: image, class: "thumb" }
            div { class: "mix-next-main",
                span { class: "title",
                    "{title}"
                    if !artist.is_empty() {
                        span { class: "muted", " — {artist}" }
                    }
                }
                span { class: "mix-next-detail muted",
                    "{line}"
                    if let Some((note, lost)) = drop {
                        " · "
                        span { class: if lost { "mix-next-drop lost" } else { "mix-next-drop" }, "{note}" }
                    }
                }
                HearLine { to: id }
            }
            span {
                class: "mix-next-score {score_class(way.score)}",
                title: "how well the two mix, from 0 to 1",
                "{way.score:.2}"
            }
            div { class: "row-actions",
                Hear { from: track_id, way: heard }
                button {
                    class: "icon-btn",
                    title: "play next",
                    disabled: !known,
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        if let Some(track) = &track {
                            put_next(player, generator, super::generate::as_remote(track));
                        }
                    },
                    {icons::queue()}
                }
            }
        }
    }
}

/// The transition in one line: "out at 4:12 → in at 0:36 · -2.9% tempo ·
/// 5A → 6A (1 step) · +1.5 LU". What is not known is left out.
pub(super) fn detail(way: &MixWay, from: Option<&str>, to: Option<&str>) -> String {
    let at = format!("out at {} → in at {}", minutes(way.out_at.0), minutes(way.into_at.0));
    [Some(at), tempo_change(way.ratio), key_move(from, to, way.key_steps), way.energy.map(|lu| format!("{lu:+.1} LU"))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Whole seconds, "4:12".
fn minutes(seconds: f64) -> String {
    let seconds = if seconds.is_finite() { seconds.max(0.0).round() as u64 } else { 0 };
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// How much the next track is sped up or slowed down to meet this one, in
/// percent of its own tempo. `ratio` is its tempo over the one it plays at,
/// so a ratio over 1 is a slow down.
pub(super) fn tempo_change(ratio: f64) -> Option<String> {
    if !ratio.is_finite() || ratio <= 0.0 {
        return None;
    }
    let percent = (1.0 / ratio - 1.0) * 100.0;
    Some(if percent.abs() < 0.05 { "same tempo".into() } else { format!("{percent:+.1}% tempo") })
}

/// How far the key moves round the Camelot wheel, "5A → 6A (1 step)", or
/// only the steps when either key is unknown.
pub(super) fn key_move(from: Option<&str>, to: Option<&str>, steps: Option<u32>) -> Option<String> {
    let steps = steps.map(|n| match n {
        0 => "same key".to_string(),
        1 => "1 step".to_string(),
        n => format!("{n} steps"),
    });
    match (from, to, steps) {
        (Some(from), Some(to), Some(steps)) => Some(format!("{from} → {to} ({steps})")),
        (Some(from), Some(to), None) => Some(format!("{from} → {to}")),
        (_, _, Some(steps)) if steps == "same key" => Some(steps),
        (_, _, Some(steps)) => Some(format!("key {steps} away")),
        _ => None,
    }
}

/// What the mix does with the drops, as stelly-mix words it, and whether one
/// is lost: a drop that falls inside the mix is the thing to avoid, one that
/// lands just after the hand-over the thing to look for.
pub(super) fn drops_note(drop_lands: Option<f64>, cuts_drop: bool) -> Option<(String, bool)> {
    match (drop_lands, cuts_drop) {
        (_, true) => Some(("mixes over a drop".into(), true)),
        (Some(at), false) => Some((format!("drops {at:.0}s in"), false)),
        (None, false) => None,
    }
}

/// A level in words: *smooth*, *ok* or *risky*.
pub(super) fn level_words(level: Level) -> &'static str {
    match level {
        Level::Smooth => "smooth",
        Level::Ok => "ok",
        Level::Risky => "risky",
    }
}

/// The class a level is drawn with, the colours of `score_class`'s bands.
pub(super) fn level_class(level: Level) -> &'static str {
    match level {
        Level::Smooth => "high",
        Level::Ok => "mid",
        Level::Risky => "low",
    }
}

/// stelly-mix's three bands of score.
pub(super) fn score_class(score: f64) -> &'static str {
    if score >= 0.6 {
        "high"
    } else if score >= 0.4 {
        "mid"
    } else {
        "low"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn way(to: i64) -> MixWay {
        MixWay {
            to,
            score: 0.71,
            ratio: 1.03,
            key_steps: Some(1),
            energy: Some(1.5),
            out_at: (252.4, 267.0),
            into_at: (36.0, 51.0),
            ..Default::default()
        }
    }

    #[test]
    fn times_read_as_minutes_and_seconds() {
        assert_eq!(minutes(0.0), "0:00");
        assert_eq!(minutes(252.4), "4:12");
        assert_eq!(minutes(59.6), "1:00");
        assert_eq!(minutes(-3.0), "0:00");
        assert_eq!(minutes(f64::NAN), "0:00");
    }

    #[test]
    fn the_tempo_change_is_the_next_tracks() {
        // Its tempo over the one it plays at: faster than this one, slowed.
        assert_eq!(tempo_change(1.03).as_deref(), Some("-2.9% tempo"));
        assert_eq!(tempo_change(0.98).as_deref(), Some("+2.0% tempo"));
        assert_eq!(tempo_change(1.0).as_deref(), Some("same tempo"));
        assert_eq!(tempo_change(0.0), None);
    }

    #[test]
    fn the_key_move_says_what_is_known() {
        assert_eq!(key_move(Some("5A"), Some("6A"), Some(1)).as_deref(), Some("5A → 6A (1 step)"));
        assert_eq!(key_move(Some("5A"), Some("5A"), Some(0)).as_deref(), Some("5A → 5A (same key)"));
        assert_eq!(key_move(Some("5A"), Some("8A"), None).as_deref(), Some("5A → 8A"));
        assert_eq!(key_move(None, Some("6A"), Some(2)).as_deref(), Some("key 2 steps away"));
        assert_eq!(key_move(None, None, Some(0)).as_deref(), Some("same key"));
        assert_eq!(key_move(Some("5A"), None, None), None);
    }

    #[test]
    fn a_way_reads_in_one_line() {
        assert_eq!(
            detail(&way(1), Some("5A"), Some("6A")),
            "out at 4:12 → in at 0:36 · -2.9% tempo · 5A → 6A (1 step) · +1.5 LU"
        );
        let bare = MixWay { key_steps: None, energy: None, ratio: 1.0, ..way(1) };
        assert_eq!(detail(&bare, None, None), "out at 4:12 → in at 0:36 · same tempo");
    }

    #[test]
    fn a_lost_drop_is_flagged_over_a_landing_one() {
        assert_eq!(drops_note(Some(16.2), true), Some(("mixes over a drop".into(), true)));
        assert_eq!(drops_note(Some(16.2), false), Some(("drops 16s in".into(), false)));
        assert_eq!(drops_note(None, false), None);
    }

    #[test]
    fn ways_keep_the_servers_order_with_what_is_known_of_each() {
        let row = |id: i64| TrackMeta { track_id: id, title: format!("t{id}"), ..Default::default() };
        let brief = |id: i64, key: &str| MixBrief { track_id: id, bpm: Some(124.0), camelot: Some(key.into()), energy: None };
        let ways: Vec<MixWay> = (1..=10).map(way).collect();
        let got = joined(ways, vec![row(3), row(1)], vec![brief(1, "6A"), brief(2, "7B")]);
        assert_eq!(got.len(), SHOWN);
        assert_eq!(got.iter().map(|n| n.way.to).collect::<Vec<_>>(), (1..=8).collect::<Vec<_>>());
        assert_eq!(got[0].track.as_ref().map(|t| t.title.as_str()), Some("t1"));
        assert_eq!(got[0].camelot.as_deref(), Some("6A"));
        assert!(got[1].track.is_none());
        assert_eq!(got[1].camelot.as_deref(), Some("7B"));
        assert_eq!(got[2].track.as_ref().map(|t| t.title.as_str()), Some("t3"));
        assert_eq!(got[2].camelot, None);
    }
}
