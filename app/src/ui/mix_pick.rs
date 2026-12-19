//! Picking a track for a spot of the queue: in place of a track still to
//! come, or after one, between it and the next. In the queue it opens under
//! a row of an opened card, from the row's menu, *Replace…* and *Insert
//! after…*.
//!
//! The picker lists the tracks the server finds going best between the
//! spot's neighbours, `/api/mix/between`: each with its cover, its title and
//! artist, how its tempo and key move on the way in and the way out, each
//! weighed at the tempo of the run it would play in and rated as the
//! timeline rates it once the track is in, the track rated by the weaker,
//! and the way in to hear, see `mix_preview`. Under them, a search over the space by title, each track
//! found weighed there too, or said not to mix there. In a mix, choosing one
//! puts it in by its two ways, the rest of the mix as it was, rendered and
//! landed as every edit of a mix is, see `mix_edit::fill`. Anywhere else the
//! picker weighs the same between the rows either side, those of them
//! analysed for mixing, but any track not queued can be chosen, mixing or
//! not: it goes in as a plain row and joins the segment where it lands, see
//! `mix_edit::place`, and a mixed queue mixes it in where it can.
//!
//! One picker is open at a time, `PICKING`, by segment and by the track it
//! is under, so it stays with its row while rows move.
//!
//! Prep's transition editor opens the same picker for a set, see
//! `SetPick`: weighed as a spot outside a mix is, any track not in the set
//! chosen, handed back to the editor to put in.

use super::generate::Generator;
use super::dj_ways::tempo_track;
use super::mix_edit::{fill, opening, place, Opening, Spot};
use super::mix_next::{drops_note, key_move, level_class, level_words, tempo_change};
use super::mix_preview::{use_previews, Hear, HearLine};
use super::onward::{onward_words, use_onward_at};
use super::player::Player;
use super::{icons, Cover};
use crate::api::{MixBrief, MixBridge, MixWay, SpaceSort, TrackMeta};
use crate::backend::backend;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::mixing::{bridge_level, level, level_why, Level};

/// Where a track picked goes: into the queue at a spot of a segment, or
/// handed to whoever opened the picker, Prep's editor.
#[derive(Clone, PartialEq)]
enum Put {
    Queue { group: u64, spot: Spot },
    Chosen(EventHandler<Picked>),
}

/// A track picked for a set's spot, with the ways the picker weighed it
/// by, into it and out of it, where it mixes there.
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub id: i64,
    pub into: Option<MixWay>,
    pub out: Option<MixWay>,
}

/// The spot a track is being picked for, and its segment: one at a time.
pub static PICKING: GlobalSignal<Option<(u64, Spot)>> = Signal::global(|| None);

/// Close the picker.
fn close_pickers() {
    *PICKING.write() = None;
}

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
    /// Where its energy sits among the space's, 0..1, when known.
    energy: Option<f32>,
}

/// The keys of the spot's neighbours, for the key moves, and whether
/// neither has a mix analysis to weigh anything against, which only a spot
/// outside a mix can have.
#[derive(Clone, Debug, Default, PartialEq)]
struct Ends {
    from: Option<String>,
    to: Option<String>,
    unweighed: bool,
}

/// The picker, under the row of `track_id` in mix `group`, when it is the
/// one open; nothing otherwise.
#[component]
pub fn PickUnder(group: u64, track_id: i64) -> Element {
    let picking = *PICKING.read();
    match picking {
        Some((open, spot)) if open == group && spot.track() == track_id => rsx! {
            for (group, spot) in std::iter::once((group, spot)) {
                Picker { key: "{group}-{spot:?}", group, spot }
            }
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
    let opened = use_hook(move || opening(player, group, spot));
    let close = move |event: Event<MouseData>| {
        event.stop_propagation();
        close_pickers();
    };
    let Some(opened) = opened else {
        return rsx! {
            div { class: "mix-pick clickable", onclick: move |event: Event<MouseData>| event.stop_propagation(),
                div { class: "mix-pick-head",
                    span { class: "muted", "this part of the queue is playing, or has played: it can no longer change" }
                    button { class: "icon-btn", title: "close", onclick: close, {icons::close()} }
                }
            }
        };
    };
    // How many ways lead on from each candidate listed, at the tempo of the
    // run the track before the spot is in.
    let session = player.session();
    let anchor = opened
        .from
        .and_then(|from| session.queue.iter().position(|track| track.id == from))
        .and_then(|row| tempo_track(&session, row));
    let title = |id: i64| known_title(player, id);
    let (heading, place) = headings(spot, &opened, title);
    rsx! {
        PickBody { opened, heading, place, anchor, curve: None, vibe_of: None, put: Put::Queue { group, spot }, close: move |_| close_pickers() }
    }
}

/// The picker for a spot of a set, Prep's: the bridges ranked between
/// `opened`'s two tracks, and a search, any track not in `opened.except`
/// handed to `chosen`. `anchor` is the track whose tempo the run plays at.
/// `curve` is the set's energy curve at the spot: each candidate says where
/// it sits against it, those near it first. `vibe_of` is the set whose vibe
/// breaks ties after that.
#[component]
pub fn SetPick(
    opened: Opening,
    heading: String,
    place: String,
    anchor: Option<i64>,
    curve: Option<f32>,
    #[props(default)] vibe_of: Option<i64>,
    chosen: EventHandler<Picked>,
    close: EventHandler<()>,
) -> Element {
    rsx! {
        PickBody { opened, heading, place, anchor, curve, vibe_of, put: Put::Chosen(chosen), close }
    }
}

/// The list and search of a picker for `opened`, under `heading` and
/// `place`, each track picked going where `put` says; in a set, ranked
/// against the `curve` there.
#[component]
fn PickBody(opened: Opening, heading: String, place: String, anchor: Option<i64>, curve: Option<f32>, #[props(default)] vibe_of: Option<i64>, put: Put, close: EventHandler<()>) -> Element {
    let generator = use_context::<Generator>();
    use_previews();
    let mut query = use_signal(String::new);

    let asked = opened.clone();
    let ranked = use_resource(use_reactive!(|asked, anchor| async move { ranked(&asked, anchor).await }));
    let asked = opened.clone();
    let found = use_resource(use_reactive!(|asked, anchor| {
        let text = query.read().trim().to_string();
        async move {
            if text.chars().count() < 2 {
                return Ok(None);
            }
            tokio::time::sleep(super::DEBOUNCE).await;
            searched(&asked, &text, anchor).await.map(Some)
        }
    }));

    // How close each ranked track is to the set's vibe, with the tracks it
    // was asked of; empty when the set has none, or the server cannot say
    // in time.
    let mut vibed: Vec<i64> = Vec::new();
    if let Some(Ok((list, _))) = &*ranked.read() {
        vibed.extend(list.iter().map(|candidate| candidate.id));
    }
    let asking = vibed.clone();
    let closeness = use_resource(use_reactive!(|asking, vibe_of| async move {
        let closeness = match vibe_of {
            Some(set) if !asking.is_empty() => tokio::time::timeout(VIBE_WAIT, backend().set_vibe(set, Some(&asking)))
                .await
                .ok()
                .and_then(Result::ok)
                .map(|vibe| vibe.closeness)
                .unwrap_or_default(),
            _ => HashMap::new(),
        };
        (asking, closeness)
    }));
    let (vibed_for, closeness): (Vec<i64>, HashMap<i64, f32>) = closeness.read().clone().unwrap_or_default();
    // The list waits for the vibe's closeness rather than reorder under the
    // pointer once it comes.
    let ordering = vibe_of.is_some() && curve.is_some() && vibed_for != vibed;

    // How many ways lead on from each candidate listed, asked for those
    // listed only.
    let mut listed: Vec<i64> = Vec::new();
    if let Some(Ok((list, _))) = &*ranked.read() {
        listed.extend(list.iter().map(|candidate| candidate.id));
    }
    if let Some(Ok(Some((list, _)))) = &*found.read() {
        listed.extend(list.iter().map(|candidate| candidate.id));
    }
    let onward = use_onward_at(listed, anchor);
    let busy = *generator.busy.read();
    let set = matches!(put, Put::Chosen(_));
    let row = |candidate: Candidate| if set { in_the_set(candidate) } else { candidate };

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
                button {
                    class: "icon-btn",
                    title: "close",
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        close.call(());
                    },
                    {icons::close()}
                }
            }
            match &*ranked.read() {
                None => rsx! { p { class: "muted mix-pick-note", "weighing what goes here…" } },
                Some(Err(err)) => rsx! { p { class: "muted mix-pick-note", "{err}" } },
                Some(Ok((list, ends))) if list.is_empty() && ends.unweighed => rsx! {
                    p { class: "muted mix-pick-note", "neither track either side is analysed for mixing: search for one to put here below" }
                },
                Some(Ok((list, _))) if list.is_empty() => rsx! {
                    p { class: "muted mix-pick-note", "nothing analysed for mixing goes well here: search for one below" }
                },
                Some(Ok(_)) if ordering => rsx! { p { class: "muted mix-pick-note", "ordering by the vibe…" } },
                Some(Ok((list, ends))) => {
                    let mut list: Vec<Candidate> = list.iter().cloned().map(row).collect();
                    if let Some(curve) = curve {
                        by_curve(&mut list, curve, &opened, &closeness);
                    }
                    rsx! {
                        ul { class: "mix-pick-list",
                            for candidate in list {
                                CandidateRow { key: "{candidate.id}", put: put.clone(), opened: opened.clone(), ends: ends.clone(), onward: onward.get(&candidate.id).copied().flatten(), curve, candidate, busy }
                            }
                        }
                    }
                }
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
                        for candidate in list.iter().cloned().map(row) {
                            CandidateRow { key: "found-{candidate.id}", put: put.clone(), opened: opened.clone(), ends: ends.clone(), onward: onward.get(&candidate.id).copied().flatten(), curve, candidate, busy }
                        }
                    }
                },
            }
        }
    }
}

/// A candidate as a set's picker says it: one of the queue's tracks there
/// is one of the set's.
fn in_the_set(candidate: Candidate) -> Candidate {
    let refused = candidate.refused.map(|refused| if refused == QUEUED { IN_THE_SET.to_string() } else { refused });
    Candidate { refused, ..candidate }
}

/// Why a track already queued cannot be picked, outside a mix.
const QUEUED: &str = "in the queue already";
/// Why a track already in the set cannot be picked for it.
const IN_THE_SET: &str = "in the set already";

/// One track offered: its cover, title and artist, how it goes in and out,
/// and its score, or why it does not go there; the way in to hear, and a
/// button to put it in.
#[component]
fn CandidateRow(put: Put, opened: Opening, ends: Ends, candidate: Candidate, busy: bool, onward: Option<u32>, curve: Option<f32>) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let Candidate { id, track, camelot, bridge, refused, energy } = candidate;
    let against = curve.and_then(|curve| against_curve(energy, curve));
    let (title, artist, image) = match &track {
        Some(track) => (track.title.clone(), track.artist.clone(), track.image.clone()),
        None => (super::side::title_for(id), String::new(), super::side::cover_for(id)),
    };
    let fits = refused.is_none() && bridge.is_some();
    // Outside a mix any track not queued goes in, mixing there or not.
    let plain = opened.gap.is_none();
    let (queue, handed) = match put {
        Put::Queue { group, spot } => (Some((group, spot)), None),
        Put::Chosen(chosen) => (None, Some(chosen)),
    };
    let choosable = if plain { !opened.except.contains(&id) } else { fits };
    let chosen = track.as_ref().map(super::generate::as_remote).or_else(|| super::space_track(id));
    let into = bridge.as_ref().and_then(|bridge| bridge.into.clone());
    let out = bridge.as_ref().and_then(|bridge| bridge.out.clone());
    let into_line = into.as_ref().map(|way| way_line("in", way, ends.from.as_deref(), camelot.as_deref()));
    let out_line = out.as_ref().map(|way| way_line("out", way, camelot.as_deref(), ends.to.as_deref()));
    let lost = [&into, &out].into_iter().flatten().any(|way| drops_note(way.drop_lands, way.cuts_drop).is_some_and(|(_, lost)| lost));
    let level = rated(bridge.as_ref(), &opened);
    let from = opened.from;
    let onward = onward_words(onward);

    rsx! {
        li { class: if choosable { "mix-pick-row" } else { "mix-pick-row refused" },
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
                    if !onward.is_empty() {
                        span { class: "mix-pick-detail muted", title: "how many tracks mix well out of it", "{onward}" }
                    }
                    if let Some(against) = against {
                        span { class: "mix-pick-detail muted", title: "its energy against the set's curve here", "{against}" }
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
                span { class: "mix-next-score {level_class(level)}", title: "how it goes here, as the weaker of its way in and its way out", "{level_words(level)}" }
            }
            div { class: "row-actions",
                if let (Some(from), Some(way)) = (from, into.clone().filter(|_| fits)) {
                    Hear { from, way }
                }
                if let (Some(chosen), true) = (handed, choosable) {
                    button {
                        class: "mix-pick-choose",
                        title: if fits { "put it in the set here" } else { "put it in the set here, cut rather than mixed" },
                        onclick: move |event: Event<MouseData>| {
                            event.stop_propagation();
                            let (into, out) = if fits { (into.clone(), out.clone()) } else { (None, None) };
                            chosen.call(Picked { id, into, out });
                        },
                        "choose"
                    }
                }
                if let (Some((group, spot)), false, Some(bridge)) = (queue, plain, bridge.filter(|_| fits)) {
                    button {
                        class: "mix-pick-choose",
                        title: "put it in the mix here",
                        disabled: busy,
                        onclick: {
                            let opened = opened.clone();
                            move |event: Event<MouseData>| {
                                event.stop_propagation();
                                close_pickers();
                                fill(player, generator, group, spot, &opened, bridge.clone());
                            }
                        },
                        "choose"
                    }
                }
                if let (Some((group, spot)), true, Some(chosen)) = (queue, plain && choosable, chosen) {
                    button {
                        class: "mix-pick-choose",
                        title: if fits { "put it in the queue here" } else { "put it in the queue here, cut rather than mixed" },
                        onclick: move |event: Event<MouseData>| {
                            event.stop_propagation();
                            close_pickers();
                            place(player, generator, group, spot, &opened, chosen.clone());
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
    if opened.gap.is_none() {
        let place = match (opened.from, opened.to) {
            (Some(from), Some(to)) => format!("between {} and {}", title(from), title(to)),
            (Some(from), None) => format!("after {}, at the end of the queue", title(from)),
            (None, Some(to)) => format!("before {}", title(to)),
            (None, None) => String::new(),
        };
        return (heading, place);
    }
    (heading, place)
}

/// One way as a line: "in · -2.0% tempo · 5A → 6A (1 step)", and how the
/// timeline will rate it once the track is in when not smooth, "· ok" or
/// "· risky: key clash".
fn way_line(side: &str, way: &MixWay, from: Option<&str>, to: Option<&str>) -> String {
    let rated = match (level(Some(way), None), level_why(Some(way), None)) {
        (Level::Smooth, _) => None,
        (rating, Some(why)) => Some(format!("{}: {why}", level_words(rating))),
        (rating, None) => Some(level_words(rating).to_string()),
    };
    [Some(side.to_string()), tempo_change(way.ratio), key_move(from, to, way.key_steps), rated]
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

/// The spot as it is weighed: in a mix as it is, both sides analysed; outside
/// one, only its sides that have a mix analysis, asked once, `None` when
/// neither has. The server refuses a side it has no analysis of.
async fn weighed(opened: &Opening) -> Option<Opening> {
    if opened.gap.is_some() {
        return Some(opened.clone());
    }
    let sides: Vec<i64> = opened.from.into_iter().chain(opened.to).collect();
    let analysed: Vec<i64> = backend().mix_briefs(sides).await.unwrap_or_default().into_iter().map(|brief| brief.track_id).collect();
    weighed_sides(opened, &analysed)
}

/// `opened` with only its sides in `analysed`, `None` when that is neither.
fn weighed_sides(opened: &Opening, analysed: &[i64]) -> Option<Opening> {
    let keep = |side: Option<i64>| side.filter(|id| analysed.contains(id));
    let (from, to) = (keep(opened.from), keep(opened.to));
    (from.is_some() || to.is_some()).then(|| Opening { from, to, ..opened.clone() })
}

/// The tempo a track put in the spot plays at, which both its ways are
/// weighed at, as the set or mix plans them once it is in: that of
/// `anchor`, the first track of the run the track before is in, else that
/// track's own. None when neither is known, each way then weighed at the
/// tempo of the track it leaves.
async fn run_tempo(opened: &Opening, anchor: Option<i64>) -> Option<f64> {
    let id = anchor.or(opened.from)?;
    backend().mix_briefs(vec![id]).await.ok()?.into_iter().find(|brief| brief.track_id == id)?.bpm
}

/// The best bridges for the spot, at the tempo of the run there, see
/// `run_tempo`, with the rows and keys of their tracks and the neighbours'
/// keys.
async fn ranked(opened: &Opening, anchor: Option<i64>) -> Result<(Vec<Candidate>, Ends), String> {
    let Some(weighing) = weighed(opened).await else {
        return Ok((Vec::new(), Ends { unweighed: true, ..Ends::default() }));
    };
    let tempo = run_tempo(opened, anchor).await;
    let bridges = backend()
        .mix_between(weighing.from, weighing.to, tempo, SHOWN, &weighing.except, None)
        .await
        .map_err(|err| format!("{err:#}"))?;
    let ids: Vec<i64> = bridges.iter().map(|bridge| bridge.track_id).collect();
    let (rows, keys) = described(&weighing, ids.clone()).await;
    let bridges: HashMap<i64, MixBridge> = bridges.into_iter().map(|bridge| (bridge.track_id, bridge)).collect();
    Ok((candidates(&ids, rows, &keys, bridges, &weighing), ends(&weighing, &keys)))
}

/// The tracks a search of the space finds, each weighed at the spot as
/// `ranked` weighs them, when there is anything either side to weigh it
/// against.
async fn searched(opened: &Opening, text: &str, anchor: Option<i64>) -> Result<(Vec<Candidate>, Ends), String> {
    let found = backend().space_search(text, SpaceSort::Rank, false, FOUND).await.map_err(|err| format!("{err:#}"))?;
    super::remember(&found.tracks);
    let ids: Vec<i64> = found.tracks.iter().map(|track| track.track_id).collect();
    if ids.is_empty() {
        return Ok((Vec::new(), Ends::default()));
    }
    let Some(weighing) = weighed(opened).await else {
        // Nothing either side to weigh against: each is only said to be
        // queued already or not.
        let unweighed = ids
            .iter()
            .zip(found.tracks)
            .map(|(&id, track)| Candidate {
                id,
                track: Some(track),
                camelot: None,
                bridge: None,
                refused: opened.except.contains(&id).then(|| "in the queue already".to_string()),
                energy: None,
            })
            .collect();
        return Ok((unweighed, Ends { unweighed: true, ..Ends::default() }));
    };
    let tempo = run_tempo(opened, anchor).await;
    let asked = backend().mix_between(weighing.from, weighing.to, tempo, ids.len(), &[], Some(&ids));
    let (asked, keys) = futures_util::future::join(asked, briefs(&weighing, ids.clone())).await;
    let bridges: HashMap<i64, MixBridge> =
        asked.map_err(|err| format!("{err:#}"))?.into_iter().map(|bridge| (bridge.track_id, bridge)).collect();
    let keys = keyed(keys);
    Ok((candidates(&ids, found.tracks, &keys, bridges, &weighing), ends(&weighing, &keys)))
}

/// The rows of `ids` in the space, remembered, and the keys of those and of
/// the spot's neighbours, asked at once.
async fn described(opened: &Opening, ids: Vec<i64>) -> (Vec<TrackMeta>, HashMap<i64, MixBrief>) {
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

/// The briefs asked for, by track.
fn keyed(briefs: anyhow::Result<Vec<MixBrief>>) -> HashMap<i64, MixBrief> {
    briefs.unwrap_or_default().into_iter().map(|brief| (brief.track_id, brief)).collect()
}

fn ends(opened: &Opening, keys: &HashMap<i64, MixBrief>) -> Ends {
    let key = |id: Option<i64>| id.and_then(|id| keys.get(&id)?.camelot.clone());
    Ends { from: key(opened.from), to: key(opened.to), unweighed: false }
}

/// Each of `ids`, in order, with its row, key and bridge, and why it cannot
/// go there when it cannot: already in the mix or played, not analysed for
/// mixing, or not mixing in from the track before or out into the one after.
fn candidates(
    ids: &[i64],
    rows: Vec<TrackMeta>,
    keys: &HashMap<i64, MixBrief>,
    mut bridges: HashMap<i64, MixBridge>,
    opened: &Opening,
) -> Vec<Candidate> {
    let mut rows: HashMap<i64, TrackMeta> = rows.into_iter().map(|row| (row.track_id, row)).collect();
    ids.iter()
        .map(|&id| {
            let bridge = bridges.remove(&id);
            let refused = refusal(id, bridge.as_ref(), opened);
            let brief = keys.get(&id);
            let (camelot, energy) = (brief.and_then(|brief| brief.camelot.clone()), brief.and_then(|brief| brief.energy));
            Candidate { id, track: rows.remove(&id), camelot, bridge, refused, energy }
        })
        .collect()
}

/// How far either side of the curve a track's energy is near it, as a
/// set's draft takes tracks from (`draft::BAND`).
const NEAR_CURVE: f32 = 0.08;

/// The longest the swap list waits for the vibe's closeness before it is
/// shown without it.
const VIBE_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Where a track's `energy` sits against the curve's there, `curve`, in
/// words; none when its energy is not known.
fn against_curve(energy: Option<f32>, curve: f32) -> Option<&'static str> {
    let energy = energy?;
    Some(if (energy - curve).abs() <= NEAR_CURVE {
        "near the curve"
    } else if energy > curve {
        "above the curve"
    } else {
        "below the curve"
    })
}

/// How a candidate is rated, as the timeline rates its two transitions
/// once it is in, see `mixing::bridge_level`; risky with no way at all,
/// or with none to a track either side of the spot `opened`.
fn rated(bridge: Option<&MixBridge>, opened: &Opening) -> Level {
    bridge.map_or(Level::Risky, |bridge| bridge_level(bridge, opened.from.is_some(), opened.to.is_some()))
}

/// `list` by how it is rated, then with the tracks near the curve's energy
/// `curve` first, then by the bridge's score in tenths, best first, then by
/// how close each is to the set's vibe (`closeness`, the middle when
/// unknown): a clearly better mix always comes before a closer vibe, which
/// only breaks near-ties. The rest stay in the order they were in. `opened`
/// is the spot they are weighed for.
fn by_curve(list: &mut [Candidate], curve: f32, opened: &Opening, closeness: &HashMap<i64, f32>) {
    let tenths = |candidate: &Candidate| candidate.bridge.as_ref().map_or(0, |bridge| (bridge.score * 10.0).round() as i64);
    let close = |candidate: &Candidate| closeness.get(&candidate.id).copied().unwrap_or(0.5);
    list.sort_by(|a, b| {
        rated(a.bridge.as_ref(), opened)
            .cmp(&rated(b.bridge.as_ref(), opened))
            .then_with(|| (against_curve(a.energy, curve) != Some("near the curve")).cmp(&(against_curve(b.energy, curve) != Some("near the curve"))))
            .then_with(|| tenths(b).cmp(&tenths(a)))
            .then_with(|| close(b).total_cmp(&close(a)))
    });
}

/// Why track `id` cannot go in the spot, weighed there as `bridge`; `None`
/// when it can.
fn refusal(id: i64, bridge: Option<&MixBridge>, opened: &Opening) -> Option<String> {
    if opened.except.contains(&id) {
        return Some(if opened.gap.is_some() { "in the mix already, or played" } else { QUEUED }.into());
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
        Opening { gap: Some(Gap::After(0)), from, to, except: vec![1, 2, 3] }
    }

    fn way(to: i64) -> MixWay {
        MixWay { to, score: 0.71, ratio: 1.02, key_steps: Some(1), ..MixWay::default() }
    }

    #[test]
    fn a_way_reads_in_one_line() {
        assert_eq!(way_line("in", &way(5), Some("5A"), Some("6A")), "in · -2.0% tempo · 5A → 6A (1 step)");
        let bare = MixWay { ratio: 1.0, key_steps: None, ..way(5) };
        assert_eq!(way_line("out", &bare, None, None), "out · same tempo");
    }

    /// Each way says how the timeline will rate it once the track is in,
    /// when not smooth, and the row is rated by the weaker: the real case,
    /// a way in at the same tempo and a risky way out made one "ok".
    #[test]
    fn a_candidate_is_rated_as_the_timeline_rates_its_two_transitions() {
        let out = MixWay { score: 0.25, ratio: 1.0 / 0.947, key_steps: Some(2), ..way(2) };
        assert_eq!(way_line("out", &out, Some("7B"), Some("9B")), "out · -5.3% tempo · 7B → 9B (2 steps) · risky: tempo \u{2212}5%");
        let ok = MixWay { score: 0.4, ..way(2) };
        assert_eq!(way_line("in", &ok, Some("5A"), Some("6A")), "in · -2.0% tempo · 5A → 6A (1 step) · ok");
        let into = MixWay { score: 0.6, ratio: 1.0, ..way(7) };
        let bridge = MixBridge { track_id: 7, into: Some(into), out: Some(out), score: (0.6f64 * 0.25).sqrt() };
        let both = opened(Some(1), Some(2));
        assert_eq!(rated(Some(&bridge), &both), Level::Risky);
        assert_eq!(rated(None, &both), Level::Risky);
    }

    /// Weighed at a run's tempo a track may not mix in from the track
    /// before: it is cut in once there, risky, however well it mixes out.
    #[test]
    fn a_candidate_with_no_way_to_a_neighbour_is_risky() {
        let smooth = MixWay { score: 0.7, ..way(2) };
        let no_in = MixBridge { track_id: 7, into: None, out: Some(smooth.clone()), score: 0.0 };
        assert_eq!(rated(Some(&no_in), &opened(Some(1), Some(2))), Level::Risky);
        assert_eq!(rated(Some(&no_in), &opened(None, Some(2))), Level::Smooth, "at the start there is no way in to want");
        let fits = MixBridge { track_id: 8, into: Some(MixWay { score: 0.4, ..way(8) }), out: Some(smooth), score: 0.5 };
        let candidate = |bridge: MixBridge| Candidate { id: bridge.track_id, track: None, camelot: None, bridge: Some(bridge), refused: None, energy: Some(0.5) };
        let mut list = vec![candidate(no_in), candidate(fits)];
        by_curve(&mut list, 0.5, &opened(Some(1), Some(2)), &HashMap::new());
        assert_eq!(list.iter().map(|c| c.id).collect::<Vec<_>>(), vec![8, 7]);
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
        let brief = |id: i64, camelot: &str, energy: Option<f32>| MixBrief { track_id: id, bpm: None, camelot: Some(camelot.into()), energy };
        let keys = keyed(Ok(vec![brief(9, "6A", Some(0.7)), brief(1, "5A", None)]));
        let asked = opened(Some(1), Some(2));
        let got = candidates(&[8, 9], vec![row(9)], &keys, bridges, &asked);
        assert_eq!(got.iter().map(|c| c.id).collect::<Vec<_>>(), vec![8, 9]);
        assert_eq!(got[0].refused.as_deref(), Some("not analysed for mixing"));
        assert!(got[0].track.is_none());
        assert_eq!((got[1].refused.clone(), got[1].camelot.as_deref(), got[1].energy), (None, Some("6A"), Some(0.7)));
        assert_eq!(ends(&asked, &keys), Ends { from: Some("5A".into()), to: None, unweighed: false });
    }

    /// In a set, each candidate says where its energy sits against the
    /// curve's there, and those near it come first, the rest in the order
    /// they mix.
    #[test]
    fn a_sets_candidates_rank_near_the_curve_first() {
        assert_eq!(against_curve(Some(0.6), 0.55), Some("near the curve"));
        assert_eq!(against_curve(Some(0.8), 0.55), Some("above the curve"));
        assert_eq!(against_curve(Some(0.3), 0.55), Some("below the curve"));
        assert_eq!(against_curve(None, 0.55), None);
        let bridge = |id: i64, score: f64| MixBridge { track_id: id, into: Some(MixWay { score, ..way(id) }), out: Some(MixWay { score, ..way(2) }), score };
        let candidate = |id: i64, energy: Option<f32>| Candidate { id, track: None, camelot: None, bridge: Some(bridge(id, 0.6)), refused: None, energy };
        let mut list = vec![candidate(1, Some(0.9)), candidate(2, Some(0.55)), candidate(3, None), candidate(4, Some(0.45))];
        by_curve(&mut list, 0.5, &opened(Some(1), Some(2)), &HashMap::new());
        assert_eq!(list.iter().map(|c| c.id).collect::<Vec<_>>(), vec![2, 4, 1, 3]);
        // The rating comes first: near the curve does not lift a risky one
        // over one that mixes.
        let risky = Candidate { bridge: Some(bridge(5, 0.2)), ..candidate(5, Some(0.5)) };
        let ok = Candidate { bridge: Some(bridge(6, 0.4)), ..candidate(6, Some(0.9)) };
        let mut list = vec![risky, ok, candidate(7, Some(0.1))];
        by_curve(&mut list, 0.5, &opened(Some(1), Some(2)), &HashMap::new());
        assert_eq!(list.iter().map(|c| c.id).collect::<Vec<_>>(), vec![7, 6, 5]);
    }

    /// After the rating and the curve, a clearly better bridge still comes
    /// first; the vibe only orders bridges within a tenth of each other.
    #[test]
    fn a_sets_candidates_lean_to_the_vibe_after_the_rating_and_the_curve() {
        let bridge = |id: i64, score: f64| MixBridge { track_id: id, into: Some(MixWay { score, ..way(id) }), out: Some(MixWay { score, ..way(2) }), score };
        let candidate = |id: i64, energy: Option<f32>, score: f64| Candidate { id, track: None, camelot: None, bridge: Some(bridge(id, score)), refused: None, energy };
        let ids = |list: &[Candidate]| list.iter().map(|c| c.id).collect::<Vec<_>>();
        let both = opened(Some(1), Some(2));
        let mut list = vec![candidate(1, Some(0.5), 0.6), candidate(2, Some(0.5), 0.6), candidate(3, Some(0.9), 0.6), candidate(4, Some(0.5), 0.6)];
        let closeness = HashMap::from([(1, 0.2), (2, 0.9), (3, 1.0)]);
        by_curve(&mut list, 0.5, &both, &closeness);
        assert_eq!(ids(&list), vec![2, 4, 1, 3], "near the curve first, then closer to the vibe; unknown is the middle");
        let mut list = vec![candidate(5, Some(0.5), 0.2), candidate(6, Some(0.5), 0.4)];
        by_curve(&mut list, 0.5, &both, &HashMap::from([(5, 1.0), (6, 0.0)]));
        assert_eq!(ids(&list), vec![6, 5], "the rating comes first");
        let mut list = vec![candidate(7, Some(0.5), 0.7), candidate(8, Some(0.5), 0.9)];
        by_curve(&mut list, 0.5, &both, &HashMap::from([(7, 1.0), (8, 0.0)]));
        assert_eq!(ids(&list), vec![8, 7], "a clearly better bridge beats a closer vibe");
        let mut list = vec![candidate(9, Some(0.5), 0.84), candidate(10, Some(0.5), 0.82)];
        by_curve(&mut list, 0.5, &both, &HashMap::from([(9, 0.1), (10, 0.9)]));
        assert_eq!(ids(&list), vec![10, 9], "near-equal bridges are ordered by the vibe");
    }

    #[test]
    fn a_plain_spot_is_weighed_against_its_analysed_sides_only() {
        let plain = Opening { gap: None, ..opened(Some(1), Some(2)) };
        assert_eq!(weighed_sides(&plain, &[1, 2]), Some(plain.clone()));
        assert_eq!(weighed_sides(&plain, &[2]).map(|o| (o.from, o.to)), Some((None, Some(2))));
        assert_eq!(weighed_sides(&plain, &[7]), None);
        // Queued already, outside a mix, is said so.
        assert_eq!(refusal(3, None, &plain).as_deref(), Some("in the queue already"));
        let title = |id: i64| format!("t{id}");
        assert_eq!(headings(Spot::After(1), &Opening { to: None, ..plain.clone() }, title).1, "after t1, at the end of the queue");
    }

    #[test]
    fn the_heading_says_where() {
        let title = |id: i64| format!("t{id}");
        assert_eq!(headings(Spot::Replace(5), &opened(Some(4), Some(6)), title), ("In place of t5".into(), "between t4 and t6".into()));
        assert_eq!(headings(Spot::After(4), &opened(Some(4), None), title).1, "after t4, at the end of the mix");
        assert_eq!(headings(Spot::Replace(4), &opened(None, Some(6)), title).1, "at the start of the mix, before t6");
    }
}
