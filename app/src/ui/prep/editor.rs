//! Under Prep's timeline, what was chosen on it: a transition, edited on
//! its two waveforms, or a track's card.
//!
//! A transition shows the track going out over its whole length and,
//! under it, the one coming in, lined up where the chosen way mixes them,
//! both at the run's tempo. The ways between the two, the chosen one and
//! the best few others, are mix points on the waveforms: where each mixes
//! out of the first, and where it comes into the second, the two marks of
//! a way in one colour and the chosen one drawn bolder. A click on one
//! chooses it. Under the waveforms, the blend, to hear the transition, to
//! swap the track coming in for another that goes between its neighbours,
//! see `mix_pick`, to call a risky one fine as is, and to make the track
//! coming in the person's, when it is Stelly's pick, see `make_mine`.
//!
//! Nothing chosen, it says how to choose one, see `ChosenEditor`.
//!
//! A track's card shows its cover, title and artist, its tempo, key and
//! energy and when it plays, to remove it or make it the person's.

use super::layout::{clock, Bar};
use super::listen::blocked;
use super::listen_bar::play_here;
use super::listen_player::Listening;
use super::{Prepping, BLOCK, CHOSEN, SWAPPED};
use crate::api::{Blend, MixBrief, MixState, MixWay, TrackMeta};
use crate::ui::dj_ways::ranked;
use crate::ui::mix_edit::Opening;
use crate::ui::mix_next::{level_class, level_words};
use crate::ui::mix_pick::{Picked, SetPick};
use crate::ui::mix_preview::{use_previews, Hear, HearLine};
use crate::ui::player::Player;
use crate::ui::screens::use_mix_state;
use crate::ui::waveform::{Coming, Incoming, MixWave, WavePoint};
use crate::ui::Cover;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::mixing::Level;
use stelly_core::sets::{SetDoc, SetEdit};

/// How many ways besides the chosen one are offered as mix points.
const POINTS: usize = 3;

/// The blends offered, in words.
const BLENDS: [(Blend, &str); 3] = [(Blend::BassSwap, "bass swap"), (Blend::Crossfade, "crossfade"), (Blend::Cut, "cut")];

/// A way offered as a mix point, and whether it is the one chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub way: MixWay,
    pub chosen: bool,
}

/// Two ways that mix at the same places, one point.
fn same(a: &MixWay, b: &MixWay) -> bool {
    a.out_at == b.out_at && a.into_at == b.into_at
}

/// The mix points of a transition: the way chosen, when there is one,
/// then the best of `ranked` that mix elsewhere, `POINTS` of them.
pub fn points(chosen: Option<&MixWay>, ranked: &[MixWay]) -> Vec<Point> {
    let mut points: Vec<Point> = chosen.map(|way| Point { way: way.clone(), chosen: true }).into_iter().collect();
    for way in ranked {
        if points.len() > POINTS {
            break;
        }
        if !points.iter().any(|point| same(&point.way, way)) {
            points.push(Point { way: way.clone(), chosen: false });
        }
    }
    points
}

/// The edit choosing the way `picked` out of `from`, keeping the blend
/// chosen for the transition, if one was.
pub fn choose_point(from: i64, chosen: Option<&MixWay>, picked: &MixWay) -> SetEdit {
    let way = MixWay { blend: chosen.and_then(|way| way.blend), ..picked.clone() };
    SetEdit::Way { from, to: way.to, way }
}

/// The edit blending the chosen way out of `from` by `blend`.
pub fn blend_edit(from: i64, way: &MixWay, blend: Blend) -> SetEdit {
    SetEdit::Way { from, to: way.to, way: MixWay { blend: Some(blend), ..way.clone() } }
}

/// The first track of the run the row `row` is in, whose tempo the run
/// plays at: back from the row while a way leads into it and no seam
/// splits the set there.
pub fn run_first(doc: &SetDoc, row: usize) -> Option<i64> {
    doc.run_first(row)
}

/// The edits that swap `to`, at row `at` after `from`, for the track
/// `picked`, with `after` the row after it: the new one put in and the old
/// one taken out, then the picker's ways into and out of it, those it was
/// weighed by, in place of the best ones the server plans there.
pub fn swap_edits(from: i64, to: i64, at: usize, after: Option<i64>, picked: Picked) -> Vec<SetEdit> {
    let track = picked.id;
    let mut edits = vec![SetEdit::Place { track, at, stellys: false }, SetEdit::Remove { track: to }];
    if let Some(way) = picked.into {
        edits.push(SetEdit::Way { from, to: track, way: MixWay { to: track, ..way } });
    }
    if let (Some(after), Some(way)) = (after, picked.out) {
        edits.push(SetEdit::Way { from: track, to: after, way: MixWay { to: after, ..way } });
    }
    edits
}

/// The edits making Stelly's pick `track` of `doc` the person's, where it
/// plays and as it mixes: asked to play at the minute it starts now, then
/// the ways into and out of it, which the move drops, put back as they
/// were. One starting past what the slot holds, which can't be asked to
/// play there, is locked where it is instead, which makes it the person's
/// too and keeps its ways. None when it is the person's already or not in
/// the set.
pub fn make_mine(doc: &SetDoc, track: i64) -> Vec<SetEdit> {
    let Some(at) = doc.tracks.iter().position(|row| row.id == track) else { return Vec::new() };
    if doc.is_mine(track) {
        return Vec::new();
    }
    let start = stelly_core::sets::starts(doc).get(at).copied().unwrap_or(0.0);
    let to_minute = (start / 60.0).round() as u32;
    if !doc.holds(to_minute) {
        return vec![SetEdit::Lock { track, open: false }];
    }
    let mut edits = vec![SetEdit::Move { track, to_minute }];
    let way_into = |to: i64| doc.plan.ways.iter().find(|way| way.to == to).cloned();
    if let (Some(before), Some(way)) = (at.checked_sub(1).and_then(|before| doc.tracks.get(before)), way_into(track)) {
        edits.push(SetEdit::Way { from: before.id, to: track, way });
    }
    if let Some(after) = doc.tracks.get(at + 1) {
        if let Some(way) = way_into(after.id) {
            edits.push(SetEdit::Way { from: track, to: after.id, way });
        }
    }
    edits
}

/// The edit calling the transition `bar` of `doc` fine as is, for a risky
/// one, or no longer, for one called so, whatever it is now.
pub fn fine_edit(doc: &SetDoc, bar: &Bar) -> Option<SetEdit> {
    let (from, to) = (bar.from, bar.to);
    if doc.is_fine(from, to) {
        Some(SetEdit::Fine { from, to, fine: false })
    } else {
        (bar.level == Level::Risky).then_some(SetEdit::Fine { from, to, fine: true })
    }
}

/// The transition to choose once a swap for `track` settled as `doc`: the
/// one into it when it went in, none when the swap was refused.
pub fn swapped_in(doc: &SetDoc, track: i64) -> Option<i64> {
    doc.tracks.iter().any(|row| row.id == track).then_some(track)
}

/// A time into the set, as a clock time with a slot, else from 0:00.
pub fn at_words(doc: &SetDoc, minute: u32) -> String {
    match &doc.slot {
        Some(slot) => clock(u32::from(slot.start) + minute),
        None => format!("{}:{:02}", minute / 60, minute % 60),
    }
}

/// The set's curve where row `at` of `doc` starts, by its clock over the
/// slot; none without a slot or a curve.
pub fn curve_at_row(doc: &SetDoc, at: usize) -> Option<f32> {
    let (slot, curve) = (doc.slot.as_ref()?, doc.curve.as_ref()?);
    let start = *stelly_core::sets::starts(doc).get(at)?;
    let length = f64::from(slot.length()).max(1.0) * 60.0;
    Some(curve.at((start / length).clamp(0.0, 1.0) as f32))
}

/// The swap picker's heading for the track `to` of `doc`, called
/// `title`: one of the person's own picks says it is theirs and where it
/// goes when swapped out, back to the crate or out of the set.
pub fn swap_heading(doc: &SetDoc, to: i64, title: &str) -> String {
    let mine = doc.tracks.iter().any(|row| row.id == to && row.mine);
    let crated = doc.crate_tracks.iter().any(|entry| entry.track == to);
    match (mine || crated, crated) {
        (false, _) => format!("In place of {title}"),
        (true, true) => format!("Replacing your pick {title} — it stays in My tracks"),
        (true, false) => format!("Replacing your pick {title} — it leaves the set"),
    }
}

/// The note under a transition's waveforms: while other ways are looked
/// for, that; with a way `chosen` and others among the `offered` points,
/// how to choose one; with none chosen, that the two cut, and how to mix
/// them when a colour is there to click, or, with none, what is left.
pub fn ways_hint(asking: Option<String>, chosen: bool, offered: usize) -> Option<String> {
    let words = match (asking, chosen, offered) {
        (Some(asking), _, _) => return Some(asking),
        (None, true, 0 | 1) => return None,
        (None, true, _) => "Each colour is a way to mix them: click one to mix there.",
        (None, false, 0) => "No way to mix these two: they cut here. Swap one of the tracks, or call it fine as is.",
        (None, false, _) => "They cut here for now: click a colour to mix them there instead, or swap one of the tracks.",
    };
    Some(words.to_string())
}

/// What a swap came to, the track `track` called `title` put in: "swapped
/// in Tune · in: smooth · out: risky", by the transitions into it and out
/// of it among `bars`.
pub fn swap_note(title: &str, bars: &[Bar], track: i64) -> String {
    let mut words = format!("swapped in {title}");
    if let Some(bar) = bars.iter().find(|bar| bar.to == track) {
        words.push_str(&format!(" · in: {}", level_words(bar.level)));
    }
    if let Some(bar) = bars.iter().find(|bar| bar.from == track) {
        words.push_str(&format!(" · out: {}", level_words(bar.level)));
    }
    words
}

/// The transition `bar` of `doc`, with its two waveforms, blend, hearing,
/// swapping, fine as is and making the track coming in the person's; over
/// it, what a swap just came to, `swapped`.
#[component]
pub(super) fn Editor(bar: Bar, doc: SetDoc, from_title: String, to_title: String, next_title: Option<String>, swapped: Option<String>) -> Element {
    let prepping = use_context::<Prepping>();
    use_previews();
    let Bar { from, to, level, .. } = bar;
    let why = bar.why.clone();
    let row = doc.tracks.iter().position(|row| row.id == from).unwrap_or(0);
    let tempo = run_first(&doc, row).filter(|first| *first != from);
    let chosen = doc.plan.ways.iter().find(|way| way.to == to).cloned();
    let ways = use_resource(use_reactive!(|from, to, tempo| async move { ranked(from, to, tempo, None, false, POINTS + 1).await.map(|(ways, _)| ways) }));
    let offered = match &*ways.read() {
        Some(Ok(ways)) => points(chosen.as_ref(), ways),
        _ => points(chosen.as_ref(), &[]),
    };
    let asking = match &*ways.read() {
        None => Some("finding other mix points…".to_string()),
        Some(Err(err)) => Some(err.clone()),
        Some(Ok(_)) => None,
    };
    let hint = ways_hint(asking, chosen.is_some(), offered.len());
    let fine = fine_edit(&doc, &bar);
    let called_fine = doc.is_fine(from, to);
    let mine = make_mine(&doc, to);
    let mut swapping = use_signal(|| false);
    let why = why.map(|why| format!(": {why}")).unwrap_or_default();

    // The picker for the track coming in: between the one before it and
    // the one after, none of the set's tracks.
    let after = doc.tracks.iter().position(|row| row.id == to).and_then(|at| doc.tracks.get(at + 1)).map(|row| row.id);
    let opened = Opening { gap: None, from: Some(from), to: after, except: doc.tracks.iter().map(|row| row.id).collect() };
    let at = doc.tracks.iter().position(|row| row.id == to).unwrap_or(0);
    let place = match next_title {
        Some(next) => format!("between {from_title} and {next}"),
        None => format!("after {from_title}, at the end of the set"),
    };
    let anchor = run_first(&doc, row);

    rsx! {
        if let Some(swapped) = swapped {
            p { class: "prep-swapped", "{swapped}" }
        }
        div { class: "prep-editor-head",
            span { class: "prep-dot {level_class(level)}" }
            b { class: "ellipsis", "{from_title} → {to_title}" }
            span { class: "muted", "{level_words(level)}{why}" }
        }
        Waves { from, to, points: offered.clone() }
        if let Some(hint) = hint {
            p { class: "muted prep-editor-note", "{hint}" }
        }
        div { class: "prep-editor-actions",
            // How the two blend: one of three, a choice, not an action.
            div { class: "segmented prep-blend",
            for (blend, words) in BLENDS {
                button {
                    // With no way chosen the two cut: cut is lit, as what happens.
                    class: if chosen.as_ref().and_then(|way| way.blend) == Some(blend) || (chosen.is_none() && blend == Blend::Cut) { "active" } else { "" },
                    disabled: chosen.is_none(),
                    title: if chosen.is_none() { "a cut has no blend: choose a mix point first" } else { "blend the two this way" },
                    onclick: {
                        let chosen = chosen.clone();
                        move |_| {
                            if let Some(way) = &chosen {
                                prepping.edit(blend_edit(from, way, blend));
                            }
                        }
                    },
                    "{words}"
                }
            }
            }
            if let Some(way) = chosen.clone() {
                span { class: "prep-hear", title: "hear the transition, about thirty seconds", Hear { from, way } "hear 30 s" }
            }
            button {
                class: match (swapping(), level == Level::Risky) {
                    (true, _) => "on",
                    (false, true) => "primary",
                    (false, false) => "",
                },
                title: "put another track in its place, one that goes between its neighbours",
                onclick: move |_| swapping.toggle(),
                "Swap the track…"
            }
            if let Some(edit) = fine {
                button {
                    class: if called_fine { "on" } else { "" },
                    title: if called_fine { "called fine as is: not counted as risky. Click to count it again" } else { "it sounds fine to you: stop counting it as risky" },
                    onclick: move |_| prepping.edit(edit.clone()),
                    "Fine as is"
                }
            }
            if !mine.is_empty() {
                button {
                    title: "make it one of your tracks, where it plays and as it mixes: a new build keeps it",
                    onclick: move |_| prepping.edits(mine.clone()),
                    "Make it mine"
                }
            }
        }
        HearLine { to }
        if swapping() {
            SetPick {
                opened,
                heading: swap_heading(&doc, to, &to_title),
                place,
                anchor,
                curve: curve_at_row(&doc, at),
                vibe_of: doc.vibe.is_some().then_some(doc.id),
                chosen: move |picked: Picked| {
                    swapping.set(false);
                    // Once in, the transition into the new track is chosen,
                    // shown on the timeline, with a note of what came of
                    // it; refused, the one chosen stays.
                    let track = picked.id;
                    prepping.edits_then(swap_edits(from, to, at, after, picked), move |now| {
                        if let Some(chosen) = swapped_in(now, track) {
                            *super::CHOSEN.write() = Some(chosen);
                            *super::SWAPPED.write() = Some(chosen);
                            super::reveal();
                        }
                    });
                },
                close: move |_| swapping.set(false),
            }
        }
    }
}

/// The two waveforms of a transition, lined up by the chosen way, or by
/// the first offered while there is none, with the mix points on them.
#[component]
fn Waves(from: i64, to: i64, points: Vec<Point>) -> Element {
    let prepping = use_context::<Prepping>();
    let out = use_mix_state(from);
    let into = use_mix_state(to);
    let lined = points.first().map(|point| point.way.clone());
    let incoming_seconds = match &*into.read() {
        Some(Ok(MixState::Analysed { summary })) => Some(summary.seconds),
        _ => None,
    };
    let marks: Vec<WavePoint> = points.iter().map(|point| WavePoint { out: point.way.out_at.0, into: point.way.into_at.0, chosen: point.chosen }).collect();
    let chosen = points.iter().find(|point| point.chosen).map(|point| point.way.clone());
    let picked = points.clone();
    let choose = move |i: usize| {
        if let Some(point) = picked.get(i).filter(|point| !point.chosen) {
            prepping.edit(choose_point(from, chosen.as_ref(), &point.way));
        }
    };
    let state = out.read().clone();
    match state {
        Some(Ok(MixState::Analysed { summary })) => {
            let coming = lined.as_ref().map(|way| Coming { window: Some(way.out_at), swap: None, came: None });
            let incoming = lined
                .as_ref()
                .zip(incoming_seconds)
                .map(|(way, seconds)| Incoming { track_id: to, into_at: way.into_at, ratio: way.ratio, out_at: way.out_at, seconds });
            rsx! {
                div { class: "prep-waves",
                    MixWave { track_id: from, summary: *summary, coming, incoming, points: marks, on_point: choose }
                }
            }
        }
        Some(Ok(_)) => rsx! { p { class: "muted prep-editor-note", "not analysed for mixing yet: its waveform comes once it is" } },
        Some(Err(err)) => rsx! { p { class: "muted prep-editor-note", "{err}" } },
        None => rsx! { p { class: "muted prep-editor-note", "…" } },
    }
}

/// A track's card: cover, title and artist, tempo, key and energy, when it
/// plays, and to remove it; one of Stelly's picks, to make it the
/// person's, see `make_mine`; theirs, saying so.
#[component]
pub(super) fn BlockCard(track: i64, mine: bool, at: String, start: f64, meta: Option<TrackMeta>, brief: Option<MixBrief>) -> Element {
    let prepping = use_context::<Prepping>();
    let listening = use_context::<Listening>();
    // Listening is off while a set is live: nothing to play from here.
    let blocked = blocked(use_context::<Player>().set.read().as_ref()).is_some();
    let (title, artist, image) = match &meta {
        Some(meta) => (meta.title.clone(), meta.artist.clone(), meta.image.clone()),
        None => ("…".to_string(), String::new(), None),
    };
    let bpm = brief.as_ref().and_then(|brief| brief.bpm).map(|bpm| format!("{bpm:.0} BPM"));
    let key = brief.as_ref().and_then(|brief| brief.camelot.clone());
    let facts = [bpm, key].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let energy = brief.as_ref().and_then(|brief| brief.energy);
    rsx! {
        div { class: "prep-card",
            Cover { url: image, class: "prep-card-cover" }
            div { class: "prep-card-text",
                span { class: "title ellipsis", "{title}" }
                span { class: "muted ellipsis", "{artist}" }
                span { class: "muted", "plays {at}" if !facts.is_empty() { " · {facts}" } }
                if let Some(energy) = energy {
                    span { class: "prep-energy", title: "its energy among the space's tracks",
                        span { class: "muted", "energy" }
                        span { class: "prep-energy-bar", span { style: "width: {energy.clamp(0.0, 1.0) * 100.0:.0}%" } }
                    }
                }
            }
            div { class: "prep-card-actions",
                if !blocked {
                    button {
                        class: "chip",
                        title: "listen to the set from where this track starts",
                        onclick: move |_| {
                            let doc = prepping.doc.peek().clone();
                            if let Some(doc) = doc {
                                play_here(listening, &doc, start);
                            }
                        },
                        "play from here"
                    }
                }
                if mine {
                    span { class: "muted prep-card-yours", title: "one of your tracks: a new build keeps it", "yours" }
                } else {
                    button {
                        title: "make it one of your tracks, where it plays and as it mixes: a new build keeps it",
                        onclick: move |_| {
                            let edits = prepping.doc.peek().as_ref().map(|doc| make_mine(doc, track)).unwrap_or_default();
                            if !edits.is_empty() {
                                prepping.edits(edits);
                            }
                        },
                        "Make it mine"
                    }
                }
                button {
                    class: "danger",
                    title: "take it out of the set",
                    onclick: move |_| {
                        *super::BLOCK.write() = None;
                        prepping.edit(SetEdit::Remove { track });
                    },
                    "Remove"
                }
            }
        }
    }
}

/// Under the night, what is chosen on it: the card of the track clicked,
/// while it is still in the set, or the editor of the transition chosen,
/// with what a swap just came to; else `hint`, how to choose one.
#[component]
pub(super) fn ChosenEditor(doc: SetDoc, bars: Vec<Bar>, starts: Vec<f64>, titles: HashMap<i64, TrackMeta>, briefs: Vec<MixBrief>, hint: String) -> Element {
    let title = |id: i64| titles.get(&id).map(|meta| meta.title.clone()).unwrap_or_else(|| "…".into());
    let chosen = CHOSEN().and_then(|to| bars.iter().find(|bar| bar.to == to).cloned());
    let picked = BLOCK().filter(|id| doc.tracks.iter().any(|row| row.id == *id));
    let card = picked.and_then(|id| {
        let row = doc.tracks.iter().position(|row| row.id == id)?;
        let start = starts.get(row).copied().unwrap_or(0.0);
        let at = at_words(&doc, (start / 60.0).round() as u32);
        let brief = briefs.iter().find(|brief| brief.track_id == id).cloned();
        Some((id, doc.is_mine(id), at, start, titles.get(&id).cloned(), brief))
    });
    // What a swap just came to, while the track it put in is chosen.
    let swapped = SWAPPED().filter(|track| CHOSEN() == Some(*track)).map(|track| swap_note(&title(track), &bars, track));
    rsx! {
        div { class: "prep-editor",
            if let Some((track, mine, at, start, meta, brief)) = card {
                BlockCard { key: "{track}", track, mine, at, start, meta, brief }
            } else if let Some(bar) = chosen {
                Editor {
                    swapped,
                    key: "{bar.from}-{bar.to}",
                    from_title: title(bar.from),
                    to_title: title(bar.to),
                    next_title: doc.tracks.iter().position(|row| row.id == bar.to).and_then(|at| doc.tracks.get(at + 1)).map(|row| title(row.id)),
                    bar,
                    doc: doc.clone(),
                }
            } else {
                p { class: "muted", "{hint}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{set, Fake};
    use super::super::undo::{edit_with_undo, PrepUndo};
    use super::super::CHANGED_ELSEWHERE;
    use super::*;
    use crate::api::MixPlan;
    use stelly_core::sets::SetTrack;

    fn way(to: i64, out: f64, into: f64, score: f64) -> MixWay {
        MixWay { to, score, ratio: 1.0, out_at: (out, out + 30.0), into_at: (into, into + 30.0), ..MixWay::default() }
    }

    fn three() -> SetDoc {
        let tracks = (1..=3).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
        let mut chosen = way(2, 180.0, 0.0, 0.6);
        chosen.blend = Some(Blend::Crossfade);
        SetDoc { tracks, plan: MixPlan { tracks: vec![1, 2, 3], ways: vec![chosen, way(3, 200.0, 16.0, 0.7)], ..MixPlan::default() }, ..set() }
    }

    /// Swapping out one of the person's own picks says so, and where it
    /// goes; a drafted track is simply replaced.
    #[test]
    fn swapping_a_pick_says_it_stays_in_my_tracks() {
        use stelly_core::sets::{CrateEntry, SetTrack};
        let doc = SetDoc {
            tracks: vec![
                SetTrack { id: 1, ..SetTrack::default() },
                SetTrack { id: 2, mine: true, ..SetTrack::default() },
                SetTrack { id: 3, mine: true, ..SetTrack::default() },
            ],
            crate_tracks: vec![CrateEntry { track: 2, anchor: None }],
            ..SetDoc::default()
        };
        assert_eq!(swap_heading(&doc, 1, "Intro"), "In place of Intro");
        assert_eq!(swap_heading(&doc, 2, "Tune"), "Replacing your pick Tune — it stays in My tracks");
        assert_eq!(swap_heading(&doc, 3, "Other"), "Replacing your pick Other — it leaves the set");
    }

    /// The curve's energy where row `at` starts, what the swap picker
    /// weighs its candidates against.
    #[test]
    fn the_curve_is_read_where_the_swapped_track_starts() {
        use stelly_core::sets::{Curve, SetTrack, Shape, Slot};
        let doc = SetDoc {
            tracks: (1..=3).map(|id| SetTrack { id, ..SetTrack::default() }).collect(),
            lengths: vec![Some(1800.0); 3],
            slot: Some(Slot { start: 22 * 60, end: 23 * 60 + 30, ..Slot::default() }),
            curve: Some(Curve::preset(Shape::BuildAllNight)),
            ..SetDoc::default()
        };
        let curve = doc.curve.clone().unwrap();
        // Rows start at 0, 30 and 60 minutes of 90, cut into each other.
        assert_eq!(curve_at_row(&doc, 1), Some(curve.at(1.0 / 3.0)));
        assert_eq!(curve_at_row(&doc, 2), Some(curve.at(2.0 / 3.0)));
        assert_eq!(curve_at_row(&SetDoc { curve: None, ..doc }, 1), None);
    }

    /// The note under the waveforms says what can be done: with no way to
    /// mix the two, not to click a colour that is not there.
    #[test]
    fn the_hint_says_what_there_is_to_click() {
        assert_eq!(ways_hint(Some("finding other mix points…".into()), true, 0).as_deref(), Some("finding other mix points…"));
        assert_eq!(ways_hint(None, true, 3).as_deref(), Some("Each colour is a way to mix them: click one to mix there."));
        assert_eq!(ways_hint(None, true, 1), None, "the one chosen alone");
        assert_eq!(ways_hint(None, false, 0).as_deref(), Some("No way to mix these two: they cut here. Swap one of the tracks, or call it fine as is."));
        assert_eq!(ways_hint(None, false, 2).as_deref(), Some("They cut here for now: click a colour to mix them there instead, or swap one of the tracks."));
    }

    /// After a swap, what came of it: the track swapped in and how it mixes
    /// either side.
    #[test]
    fn a_swap_says_how_the_new_track_mixes() {
        use super::super::layout::Bar;
        use stelly_core::mixing::Level;
        let bar = |from, to, level| Bar { from, to, x: 0.0, level, why: None, seam: false, fine: false };
        let bars = [bar(1, 9, Level::Smooth), bar(9, 3, Level::Risky)];
        assert_eq!(swap_note("Tune", &bars, 9), "swapped in Tune · in: smooth · out: risky");
        assert_eq!(swap_note("Tune", &bars[..1], 9), "swapped in Tune · in: smooth", "at the end, nothing after it");
        assert_eq!(swap_note("Tune", &[], 9), "swapped in Tune");
    }

    #[test]
    fn a_swap_sends_the_pickers_ways_in_and_out() {
        let mut doc = three();
        let (into, out) = (way(0, 170.0, 8.0, 0.7), way(0, 190.0, 24.0, 0.65));
        let edits = swap_edits(1, 2, 1, Some(3), Picked { id: 9, into: Some(into.clone()), out: Some(out.clone()) });
        for edit in edits {
            doc.apply(edit).unwrap();
        }
        assert_eq!(doc.plan.tracks, vec![1, 9, 3]);
        assert_eq!(doc.plan.ways, vec![MixWay { to: 9, ..into }, MixWay { to: 3, ..out }]);
        // One that doesn't mix there goes in as a cut either side, for the
        // server to plan what it can.
        let edits = swap_edits(1, 2, 1, Some(3), Picked { id: 9, into: None, out: None });
        assert_eq!(edits, vec![SetEdit::Place { track: 9, at: 1, stellys: false }, SetEdit::Remove { track: 2 }]);
    }

    /// A swap the server made chooses the new track's transition; one it
    /// refused, the set changed meanwhile, keeps the one chosen, as the
    /// new track is not in the set.
    #[tokio::test]
    async fn a_refused_swap_keeps_the_choice() {
        let picked = || Picked { id: 9, into: None, out: None };
        let fake = Fake::new(three());
        let (now, _) = edit_with_undo(&fake, &mut PrepUndo::default(), &three(), swap_edits(1, 2, 1, Some(3), picked())).await;
        assert_eq!(swapped_in(&now, 9), Some(9));
        let moved_on = SetDoc { revision: three().revision + 1, ..three() };
        let fake = Fake::new(moved_on);
        let (now, said) = edit_with_undo(&fake, &mut PrepUndo::default(), &three(), swap_edits(1, 2, 1, Some(3), picked())).await;
        assert!(said.is_some(), "refused: {now:?}");
        assert_eq!(swapped_in(&now, 9), None);
    }

    #[tokio::test]
    async fn choosing_a_mix_point_sends_the_way() {
        let doc = three();
        let chosen = doc.plan.ways[0].clone();
        // The ranked ways: the chosen one again, and three that mix elsewhere.
        let ranked = vec![way(2, 150.0, 32.0, 0.8), way(2, 180.0, 0.0, 0.6), way(2, 120.0, 0.0, 0.5), way(2, 210.0, 64.0, 0.4), way(2, 60.0, 0.0, 0.3)];
        let offered = points(Some(&chosen), &ranked);
        assert_eq!(offered.len(), 1 + POINTS);
        assert!(offered[0].chosen && offered[0].way == chosen);
        assert_eq!(offered.iter().filter(|point| same(&point.way, &chosen)).count(), 1, "the chosen way is one point");
        assert_eq!(offered[1].way.out_at.0, 150.0);

        // Clicking the second point sends that way, the blend kept.
        let store = Fake::new(doc.clone());
        let edit = choose_point(1, Some(&chosen), &offered[1].way);
        let (edited, said) = edit_with_undo(&store, &mut PrepUndo::default(), &doc, vec![edit]).await;
        assert_eq!(said, None);
        let sent = MixWay { blend: Some(Blend::Crossfade), ..offered[1].way.clone() };
        assert_eq!(*store.edits.borrow(), vec![SetEdit::Way { from: 1, to: 2, way: sent.clone() }]);
        assert_eq!(edited.plan.ways.iter().find(|way| way.to == 2), Some(&sent));
        // A blend chip sends the chosen way blended so.
        assert_eq!(blend_edit(1, &sent, Blend::Cut), SetEdit::Way { from: 1, to: 2, way: MixWay { blend: Some(Blend::Cut), ..sent } });
        // Without a way, a cut, the points are the ranked ones alone.
        assert!(points(None, &ranked).iter().all(|point| !point.chosen));
    }

    #[tokio::test]
    async fn a_refused_edit_reloads_and_says_so() {
        let doc = three();
        // Another device has edited the set meanwhile.
        let elsewhere = SetDoc { revision: doc.revision + 2, name: "Saturday, moved".into(), ..doc.clone() };
        let store = Fake::new(elsewhere.clone());
        let mut undo = PrepUndo::default();
        undo.push(set());
        let (now, said) = edit_with_undo(&store, &mut undo, &doc, vec![SetEdit::Lock { track: 2, open: false }]).await;
        assert_eq!(said.as_deref(), Some(CHANGED_ELSEWHERE));
        assert_eq!(now, elsewhere, "the set as it is now, nothing merged");
        assert!(store.edits.borrow().is_empty());
        assert!(undo.is_empty(), "what came before the other edit is not restored");
    }

    #[test]
    fn making_a_pick_mine_keeps_it_where_it_plays_and_how_it_mixes() {
        let doc = three();
        let start = (stelly_core::sets::starts(&doc)[1] / 60.0).round() as u32;
        let edits = make_mine(&doc, 2);
        assert_eq!(edits[0], SetEdit::Move { track: 2, to_minute: start });
        let mut mine = doc.clone();
        for edit in edits {
            mine.apply(edit).unwrap();
        }
        assert_eq!(mine.plan.ways, doc.plan.ways, "the ways in and out are put back, blend and all");
        assert!(mine.is_mine(2));
        assert_eq!(mine.crate_tracks, vec![stelly_core::sets::CrateEntry { track: 2, anchor: Some(start) }]);
        assert!(make_mine(&mine, 2).is_empty(), "mine already");
        assert!(make_mine(&doc, 9).is_empty(), "not in the set");
    }

    /// A pick starting past what the slot holds can't be asked to play
    /// there: it is locked where it is, which makes it the person's.
    #[test]
    fn a_pick_past_the_slot_is_locked_where_it_is() {
        // Mixed out of the first half an hour in, so the second starts
        // well into the night.
        let mut doc = three();
        doc.plan.ways[0].out_at = (1800.0, 1830.0);
        let start = (stelly_core::sets::starts(&doc)[1] / 60.0).round() as u32;
        assert!(start > 10, "the second track starts well into the set");
        let slot = doc.slot.clone().expect("a slot");
        // A slot shorter than the minute the pick starts at, slack and all.
        doc.slot = Some(stelly_core::sets::Slot { end: ((u32::from(slot.start) + 1) % (24 * 60)) as u16, ..slot });
        assert!(!doc.holds(start));
        let edits = make_mine(&doc, 2);
        assert_eq!(edits, vec![SetEdit::Lock { track: 2, open: false }]);
        let mut mine = doc.clone();
        for edit in edits {
            mine.apply(edit).unwrap();
        }
        assert!(mine.is_mine(2));
        assert_eq!(mine.plan.ways, doc.plan.ways, "where and how it plays unchanged");
    }

    #[test]
    fn a_risky_transition_can_be_called_fine_and_back() {
        use stelly_core::mixing::Level;
        let mut doc = three();
        doc.plan.ways[1].score = 0.2;
        let bar = |level| Bar { from: 2, to: 3, x: 0.0, level, why: None, seam: false, fine: false };
        assert_eq!(fine_edit(&doc, &bar(Level::Smooth)), None);
        let edit = fine_edit(&doc, &bar(Level::Risky)).unwrap();
        assert_eq!(edit, SetEdit::Fine { from: 2, to: 3, fine: true });
        doc.apply(edit).unwrap();
        assert_eq!(fine_edit(&doc, &bar(Level::Risky)), Some(SetEdit::Fine { from: 2, to: 3, fine: false }));
    }

    #[test]
    fn a_run_plays_at_its_first_tracks_tempo() {
        let mut doc = three();
        assert_eq!(run_first(&doc, 2), Some(1));
        doc.plan.ways.retain(|way| way.to != 2);
        assert_eq!(run_first(&doc, 2), Some(2), "a cut starts a run");
        doc.seams = vec![2];
        assert_eq!(run_first(&doc, 2), Some(3));
        assert_eq!(run_first(&SetDoc::default(), 0), None);
        assert_eq!(at_words(&doc, 75), "00:15");
        assert_eq!(at_words(&SetDoc::default(), 75), "1:15");
    }
}
