//! Picking a track for a spot in a mix, opened under a row of an opened mix
//! card: in place of a track still to come ("replace…" on its row, or its
//! menu), or between two of them ("insert…" on the line that joins them),
//! or after the last ("add…" under it).
//!
//! The picker lists the tracks the server finds going best between the
//! spot's neighbours, `/api/mix/between`: each with its cover, its title and
//! artist, how its tempo and key move on the way in and the way out, the
//! score of each way and the two as one, and the way in to hear, see
//! `mix_preview`. Under them, a search over the space by title, each track
//! found weighed there too, or said not to mix there. Choosing one puts it
//! in by its two ways, the rest of the mix as it was, rendered and landed
//! as every edit of a mix is, see `mix_edit::fill`.
//!
//! One picker is open at a time, across the queue: `PICKING`, by mix and by
//! the track it is under, so it stays with its row while rows move.

use super::generate::Generator;
use super::mix_edit::{fill, opening, Opening, Spot};
use super::mix_next::{drops_note, key_move, score_class, tempo_change};
use super::mix_preview::{use_previews, Hear, HearLine};
use super::player::Player;
use super::{icons, Cover};
use crate::api::{MixBrief, MixBridge, MixWay, SpaceSort, TrackMeta};
use crate::backend::backend;
use dioxus::prelude::*;
use std::collections::HashMap;

/// The spot a track is being picked for, and its mix: one at a time.
pub static PICKING: GlobalSignal<Option<(u64, Spot)>> = Signal::global(|| None);

/// How many of the best bridges are listed: enough to choose from, few
/// enough to read in a queue's column.
const SHOWN: usize = 10;

/// How many tracks a search finds to weigh.
const FOUND: usize = 8;

/// A track offered for the spot: what is known of it, how it goes there,
/// and why it cannot when it cannot.
#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    id: i64,
    track: Option<TrackMeta>,
    camelot: Option<String>,
    bridge: Option<MixBridge>,
    refused: Option<String>,
}

/// The keys of the spot's neighbours, for the key moves.
#[derive(Clone, Debug, Default, PartialEq)]
struct Ends {
    from: Option<String>,
    to: Option<String>,
}

/// A link that opens the picker for `spot`, or closes it when it is open.
#[component]
pub fn PickLink(group: u64, spot: Spot, label: &'static str, hint: &'static str) -> Element {
    let open = *PICKING.read() == Some((group, spot));
    rsx! {
        button {
            class: if open { "link picking" } else { "link" },
            title: "{hint}",
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                *PICKING.write() = if open { None } else { Some((group, spot)) };
            },
            "{label}"
        }
    }
}

/// Under the last row of a mix that can still go on: a line to pick a track
/// to add after it, at the end of the mix.
#[component]
pub fn EndLine(group: u64, track_id: i64) -> Element {
    rsx! {
        div {
            class: "way-line clickable",
            onclick: move |event: Event<MouseData>| event.stop_propagation(),
            span { class: "way-mark", "↘" }
            span { class: "muted ellipsis", "the end of the mix" }
            PickLink { group, spot: Spot::After(track_id), label: "add…", hint: "pick a track to mix in after this one" }
        }
    }
}

/// The picker, under the row of `track_id` in mix `group`, when it is the
/// one open; nothing otherwise.
#[component]
pub fn PickUnder(group: u64, track_id: i64) -> Element {
    let picking = *PICKING.read();
    match picking {
        Some((open, spot)) if open == group && spot.track() == track_id => rsx! {
            Picker { key: "{group}-{spot:?}", group, spot }
        },
        _ => rsx! {},
    }
}

/// The picker itself. What it asks is fixed when it opens, the mix as it
/// was then; choosing checks the mix still has the same tracks around the
/// spot, see `mix_edit::fill`.
#[component]
fn Picker(group: u64, spot: Spot) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    use_previews();
    let opened = use_hook(move || opening(player, group, spot));
    let mut query = use_signal(String::new);

    let asked = opened.clone();
    let ranked = use_resource(move || {
        let asked = asked.clone();
        async move {
            match asked {
                Some(asked) => ranked(&asked).await,
                None => Ok((Vec::new(), Ends::default())),
            }
        }
    });
    let asked = opened.clone();
    let found = use_resource(move || {
        let text = query.read().trim().to_string();
        let asked = asked.clone();
        async move {
            let Some(asked) = asked.filter(|_| text.chars().count() >= 2) else {
                return Ok(None);
            };
            tokio::time::sleep(super::DEBOUNCE).await;
            searched(&asked, &text).await.map(Some)
        }
    });

    let close = move |event: Event<MouseData>| {
        event.stop_propagation();
        *PICKING.write() = None;
    };
    let Some(opened) = opened else {
        return rsx! {
            div { class: "mix-pick clickable", onclick: move |event: Event<MouseData>| event.stop_propagation(),
                div { class: "mix-pick-head",
                    span { class: "muted", "this part of the mix is playing, or has played: it can no longer change" }
                    button { class: "icon-btn", title: "close", onclick: close, {icons::close()} }
                }
            }
        };
    };
    let title = |id: i64| known_title(player, id);
    let (heading, place) = headings(spot, &opened, title);
    let busy = *generator.busy.read();

    rsx! {
        div {
            class: "mix-pick clickable",
            onclick: move |event: Event<MouseData>| event.stop_propagation(),
            oncontextmenu: move |event: Event<MouseData>| event.stop_propagation(),
            div { class: "mix-pick-head",
                div { class: "mix-pick-title",
                    span { class: "title ellipsis", "{heading}" }
                    span { class: "muted ellipsis", "{place}" }
                }
                button { class: "icon-btn", title: "close", onclick: close, {icons::close()} }
            }
            match &*ranked.read() {
                None => rsx! { p { class: "muted mix-pick-note", "weighing what goes here…" } },
                Some(Err(err)) => rsx! { p { class: "muted mix-pick-note", "{err}" } },
                Some(Ok((list, _))) if list.is_empty() => rsx! {
                    p { class: "muted mix-pick-note", "nothing analysed for mixing goes well here: search for one below" }
                },
                Some(Ok((list, ends))) => rsx! {
                    ul { class: "mix-pick-list",
                        for candidate in list.iter().cloned() {
                            CandidateRow { key: "{candidate.id}", group, spot, opened: opened.clone(), ends: ends.clone(), candidate, busy }
                        }
                    }
                },
            }
            div { class: "mix-pick-search",
                span { class: "mix-pick-search-icon", {icons::search()} }
                input {
                    r#type: "search",
                    placeholder: "or search the space by title",
                    value: "{query}",
                    oninput: move |event: Event<FormData>| query.set(event.value()),
                }
            }
            match &*found.read() {
                Some(Ok(None)) | None => rsx! {},
                Some(Err(err)) => rsx! { p { class: "muted mix-pick-note", "{err}" } },
                Some(Ok(Some((list, _)))) if list.is_empty() => rsx! { p { class: "muted mix-pick-note", "no title in the space has that" } },
                Some(Ok(Some((list, ends)))) => rsx! {
                    ul { class: "mix-pick-list",
                        for candidate in list.iter().cloned() {
                            CandidateRow { key: "found-{candidate.id}", group, spot, opened: opened.clone(), ends: ends.clone(), candidate, busy }
                        }
                    }
                },
            }
        }
    }
}

/// One track offered: its cover, title and artist, how it goes in and out,
/// and its score, or why it does not go there; the way in to hear, and a
/// button to put it in.
#[component]
fn CandidateRow(group: u64, spot: Spot, opened: Opening, ends: Ends, candidate: Candidate, busy: bool) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let Candidate { id, track, camelot, bridge, refused } = candidate;
    let (title, artist, image) = match &track {
        Some(track) => (track.title.clone(), track.artist.clone(), track.image.clone()),
        None => (super::side::title_for(id), String::new(), super::side::cover_for(id)),
    };
    let fits = refused.is_none() && bridge.is_some();
    let into = bridge.as_ref().and_then(|bridge| bridge.into.clone());
    let out = bridge.as_ref().and_then(|bridge| bridge.out.clone());
    let into_line = into.as_ref().map(|way| way_line("in", way, ends.from.as_deref(), camelot.as_deref()));
    let out_line = out.as_ref().map(|way| way_line("out", way, camelot.as_deref(), ends.to.as_deref()));
    let lost = [&into, &out].into_iter().flatten().any(|way| drops_note(way.drop_lands, way.cuts_drop).is_some_and(|(_, lost)| lost));
    let score = bridge.as_ref().map_or(0.0, |bridge| bridge.score);
    let from = opened.from;

    rsx! {
        li { class: if fits { "mix-pick-row" } else { "mix-pick-row refused" },
            Cover { url: image, class: "thumb" }
            div { class: "mix-pick-main",
                span { class: "title ellipsis",
                    "{title}"
                    if !artist.is_empty() {
                        span { class: "muted", " — {artist}" }
                    }
                }
                if let Some(refused) = &refused {
                    span { class: "mix-pick-detail muted", "{refused}" }
                } else {
                    if let Some(line) = &into_line {
                        span { class: "mix-pick-detail muted ellipsis", "{line}" }
                    }
                    if let Some(line) = &out_line {
                        span { class: "mix-pick-detail muted ellipsis", "{line}" }
                    }
                    if lost {
                        span { class: "mix-pick-detail mix-next-drop lost", "mixes over a drop" }
                    }
                }
                if into.is_some() {
                    HearLine { to: id }
                }
            }
            if fits {
                span { class: "mix-next-score {score_class(score)}", title: "how well it goes here, both ways as one, from 0 to 1", "{score:.2}" }
            }
            div { class: "row-actions",
                if let (Some(from), Some(way)) = (from, into.clone().filter(|_| fits)) {
                    Hear { from, way }
                }
                if let Some(bridge) = bridge.filter(|_| fits) {
                    button {
                        class: "mix-pick-choose",
                        title: "put it in the mix here",
                        disabled: busy,
                        onclick: move |event: Event<MouseData>| {
                            event.stop_propagation();
                            *PICKING.write() = None;
                            fill(player, generator, group, spot, &opened, bridge.clone());
                        },
                        "choose"
                    }
                }
            }
        }
    }
}

/// The picker's heading and where it is, in words.
fn headings(spot: Spot, opened: &Opening, title: impl Fn(i64) -> String) -> (String, String) {
    let place = match (opened.from, opened.to) {
        (Some(from), Some(to)) => format!("between {} and {}", title(from), title(to)),
        (Some(from), None) => format!("after {}, at the end of the mix", title(from)),
        (None, Some(to)) => format!("at the start of the mix, before {}", title(to)),
        (None, None) => "the mix's only track".to_string(),
    };
    let heading = match spot {
        Spot::Replace(id) => format!("In place of {}", title(id)),
        Spot::After(_) => "A track to put in".to_string(),
    };
    (heading, place)
}

/// One way as a line: "in · -2.0% tempo · 5A → 6A (1 step) · 0.71".
fn way_line(side: &str, way: &MixWay, from: Option<&str>, to: Option<&str>) -> String {
    [Some(side.to_string()), tempo_change(way.ratio), key_move(from, to, way.key_steps), Some(format!("{:.2}", way.score))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A track's title as the queue has it, else as the space does.
fn known_title(player: Player, id: i64) -> String {
    let queue = player.queue.peek();
    queue.iter().find(|track| track.id == id).map_or_else(|| super::side::title_for(id), |track| track.title.clone())
}

/// The best bridges for the spot, with the rows and keys of their tracks
/// and the neighbours' keys.
async fn ranked(opened: &Opening) -> Result<(Vec<Candidate>, Ends), String> {
    let bridges = backend()
        .mix_between(opened.from, opened.to, SHOWN, &opened.except, None)
        .await
        .map_err(|err| format!("{err:#}"))?;
    let ids: Vec<i64> = bridges.iter().map(|bridge| bridge.track_id).collect();
    let (rows, keys) = described(opened, ids.clone()).await;
    let bridges: HashMap<i64, MixBridge> = bridges.into_iter().map(|bridge| (bridge.track_id, bridge)).collect();
    Ok((candidates(&ids, rows, &keys, bridges, opened), ends(opened, &keys)))
}

/// The tracks a search of the space finds, each weighed at the spot.
async fn searched(opened: &Opening, text: &str) -> Result<(Vec<Candidate>, Ends), String> {
    let found = backend().space_search(text, SpaceSort::Rank, false, FOUND).await.map_err(|err| format!("{err:#}"))?;
    super::remember(&found.tracks);
    let ids: Vec<i64> = found.tracks.iter().map(|track| track.track_id).collect();
    if ids.is_empty() {
        return Ok((Vec::new(), Ends::default()));
    }
    let weighed = backend().mix_between(opened.from, opened.to, ids.len(), &[], Some(&ids));
    let (weighed, keys) = futures_util::future::join(weighed, briefs(opened, ids.clone())).await;
    let bridges: HashMap<i64, MixBridge> =
        weighed.map_err(|err| format!("{err:#}"))?.into_iter().map(|bridge| (bridge.track_id, bridge)).collect();
    let keys = keyed(keys);
    Ok((candidates(&ids, found.tracks, &keys, bridges, opened), ends(opened, &keys)))
}

/// The rows of `ids` in the space, remembered, and the keys of those and of
/// the spot's neighbours, asked at once.
async fn described(opened: &Opening, ids: Vec<i64>) -> (Vec<TrackMeta>, HashMap<i64, Option<String>>) {
    let (rows, keys) = futures_util::future::join(backend().space_tracks(ids.clone()), briefs(opened, ids)).await;
    let rows = rows.unwrap_or_default();
    super::remember(&rows);
    (rows, keyed(keys))
}

/// The keys of `ids` and of the spot's neighbours.
async fn briefs(opened: &Opening, mut ids: Vec<i64>) -> anyhow::Result<Vec<MixBrief>> {
    ids.extend(opened.from.into_iter().chain(opened.to));
    backend().mix_briefs(ids).await
}

fn keyed(briefs: anyhow::Result<Vec<MixBrief>>) -> HashMap<i64, Option<String>> {
    briefs.unwrap_or_default().into_iter().map(|brief| (brief.track_id, brief.camelot)).collect()
}

fn ends(opened: &Opening, keys: &HashMap<i64, Option<String>>) -> Ends {
    let key = |id: Option<i64>| id.and_then(|id| keys.get(&id).cloned().flatten());
    Ends { from: key(opened.from), to: key(opened.to) }
}

/// Each of `ids`, in order, with its row, key and bridge, and why it cannot
/// go there when it cannot: already in the mix or played, not analysed for
/// mixing, or not mixing in from the track before or out into the one after.
fn candidates(
    ids: &[i64],
    rows: Vec<TrackMeta>,
    keys: &HashMap<i64, Option<String>>,
    mut bridges: HashMap<i64, MixBridge>,
    opened: &Opening,
) -> Vec<Candidate> {
    let mut rows: HashMap<i64, TrackMeta> = rows.into_iter().map(|row| (row.track_id, row)).collect();
    ids.iter()
        .map(|&id| {
            let bridge = bridges.remove(&id);
            let refused = refusal(id, bridge.as_ref(), opened);
            Candidate { id, track: rows.remove(&id), camelot: keys.get(&id).cloned().flatten(), bridge, refused }
        })
        .collect()
}

/// Why track `id` cannot go in the spot, weighed there as `bridge`; `None`
/// when it can.
fn refusal(id: i64, bridge: Option<&MixBridge>, opened: &Opening) -> Option<String> {
    if opened.except.contains(&id) {
        return Some("in the mix already, or played".into());
    }
    let Some(bridge) = bridge else {
        return Some("not analysed for mixing".into());
    };
    match (opened.from.is_some() && bridge.into.is_none(), opened.to.is_some() && bridge.out.is_none()) {
        (true, true) => Some("doesn't mix here, in or out".into()),
        (true, false) => Some("doesn't mix in here".into()),
        (false, true) => Some("doesn't mix out into the next".into()),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::mix_edit::Gap;

    fn opened(from: Option<i64>, to: Option<i64>) -> Opening {
        Opening { gap: Gap::After(0), from, to, except: vec![1, 2, 3] }
    }

    fn way(to: i64) -> MixWay {
        MixWay { to, score: 0.71, ratio: 1.02, key_steps: Some(1), ..MixWay::default() }
    }

    #[test]
    fn a_way_reads_in_one_line() {
        assert_eq!(way_line("in", &way(5), Some("5A"), Some("6A")), "in · -2.0% tempo · 5A → 6A (1 step) · 0.71");
        let bare = MixWay { ratio: 1.0, key_steps: None, ..way(5) };
        assert_eq!(way_line("out", &bare, None, None), "out · same tempo · 0.71");
    }

    #[test]
    fn a_track_that_cannot_go_there_says_why() {
        let both = opened(Some(1), Some(2));
        let fitting = MixBridge { track_id: 7, into: Some(way(7)), out: Some(way(2)), score: 0.7 };
        assert_eq!(refusal(7, Some(&fitting), &both), None);
        assert_eq!(refusal(3, Some(&fitting), &both).as_deref(), Some("in the mix already, or played"));
        assert_eq!(refusal(7, None, &both).as_deref(), Some("not analysed for mixing"));
        let no_out = MixBridge { out: None, ..fitting.clone() };
        assert_eq!(refusal(7, Some(&no_out), &both).as_deref(), Some("doesn't mix out into the next"));
        let neither = MixBridge { into: None, out: None, ..fitting.clone() };
        assert_eq!(refusal(7, Some(&neither), &both).as_deref(), Some("doesn't mix here, in or out"));
        // At the end of the mix there is no way out to want.
        assert_eq!(refusal(7, Some(&no_out), &opened(Some(1), None)), None);
    }

    #[test]
    fn the_candidates_keep_their_order_with_what_is_known() {
        let row = |id: i64| TrackMeta { track_id: id, title: format!("t{id}"), ..TrackMeta::default() };
        let bridges: HashMap<i64, MixBridge> =
            [(9, MixBridge { track_id: 9, into: Some(way(9)), out: Some(way(2)), score: 0.6 })].into();
        let keys: HashMap<i64, Option<String>> = [(9, Some("6A".to_string())), (1, Some("5A".to_string()))].into();
        let asked = opened(Some(1), Some(2));
        let got = candidates(&[8, 9], vec![row(9)], &keys, bridges, &asked);
        assert_eq!(got.iter().map(|c| c.id).collect::<Vec<_>>(), vec![8, 9]);
        assert_eq!(got[0].refused.as_deref(), Some("not analysed for mixing"));
        assert!(got[0].track.is_none());
        assert_eq!((got[1].refused.clone(), got[1].camelot.as_deref()), (None, Some("6A")));
        assert_eq!(ends(&asked, &keys), Ends { from: Some("5A".into()), to: None });
    }

    #[test]
    fn the_heading_says_where() {
        let title = |id: i64| format!("t{id}");
        assert_eq!(headings(Spot::Replace(5), &opened(Some(4), Some(6)), title), ("In place of t5".into(), "between t4 and t6".into()));
        assert_eq!(headings(Spot::After(4), &opened(Some(4), None), title).1, "after t4, at the end of the mix");
        assert_eq!(headings(Spot::Replace(4), &opened(None, Some(6)), title).1, "at the start of the mix, before t6");
    }
}
