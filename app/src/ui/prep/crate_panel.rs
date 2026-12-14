//! Beside Prep's timeline, the set's crate: the tracks it is drafted from,
//! each saying where it is in the night. One pinned to a time says the
//! time, and whether the draft could use it; one the draft put in says
//! when it plays; a loose one the draft found no place for, or that mixes
//! into none of the set's gaps, says it doesn't fit; any other loose one
//! says where it would fit best, the gap of the set it mixes into and out
//! of best, asked as a drag asks, `/api/mix/fits`. That is a request a
//! track, so only the first few loose ones are weighed, and each answer is
//! kept by the track and the gaps asked about.
//!
//! A track is pinned to a time, or let loose, and taken out of the crate
//! here; dragged onto the timeline it goes in at the gap it is let go on.
//! Tracks come in from the search box under the crate, and from any
//! track's menu, *Add to set …*.

use super::editor::at_words;
use super::Prepping;
use crate::api::{MixBridge, MixBrief, MixSpot, SpaceSort, TrackMeta};
use crate::backend::backend;
use crate::ui::{icons, Cover};
use dioxus::prelude::*;
use std::collections::HashMap;
use std::sync::Mutex;
use stelly_core::mixing::UNKNOWN_LENGTH;
use stelly_core::sets::{CrateEntry, SetDoc, SetEdit};

/// How many loose tracks are weighed against the set's gaps, the first in
/// the crate: a request each.
const WEIGHED: usize = 8;

/// How many answers are kept.
const KEPT: usize = 64;

/// How many tracks a search finds.
const FOUND: usize = 8;

/// How a track goes in at each gap asked about, in their order; `None` when
/// it has no mix analysis.
pub type Fits = Result<Option<Vec<MixBridge>>, String>;

/// A track and the gaps asked about.
type Asked = (i64, Vec<MixSpot>);

/// The answers known, by track and the gaps asked about, newest last.
static CACHE: Mutex<Vec<(Asked, Fits)>> = Mutex::new(Vec::new());

fn cached(track_id: i64, spots: &[MixSpot]) -> Option<Fits> {
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.iter().find(|((id, asked), _)| *id == track_id && asked == spots).map(|(_, fits)| fits.clone())
}

/// Whether `track_id` is to be asked about at `spots`: not known yet, or
/// asking failed last time.
fn to_ask(track_id: i64, spots: &[MixSpot]) -> bool {
    !matches!(cached(track_id, spots), Some(Ok(_)))
}

/// Keeps an answer; a failure is kept to be said, and asked again the
/// next time the crate is weighed.
fn keep(track_id: i64, spots: Vec<MixSpot>, fits: &Fits) {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|((id, asked), _)| !(*id == track_id && *asked == spots));
    cache.push(((track_id, spots), fits.clone()));
    let over = cache.len().saturating_sub(KEPT);
    cache.drain(..over);
}

/// Asks how each of `ids` goes in at `spots`, those not known yet, all at
/// once.
async fn weigh(ids: Vec<i64>, spots: Vec<MixSpot>) {
    if spots.is_empty() {
        return;
    }
    let asked = ids.into_iter().filter(|id| to_ask(*id, &spots)).map(|id| {
        let spots = spots.clone();
        async move {
            let fits = backend().mix_fits(id, spots.clone()).await.map_err(|err| format!("{err:#}"));
            keep(id, spots, &fits);
        }
    });
    futures_util::future::join_all(asked).await;
}

/// The set's gaps a loose track could go in, after each of its tracks,
/// each named by the tracks either side.
pub fn gaps(doc: &SetDoc) -> Vec<MixSpot> {
    (0..doc.tracks.len())
        .map(|row| MixSpot { from: Some(doc.tracks[row].id), to: doc.tracks.get(row + 1).map(|next| next.id) })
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

/// Where a crate track is in the night.
#[derive(Clone, Debug, PartialEq)]
pub enum Where {
    /// Pinned to a minute into the set, and whether the draft used it.
    Pinned { minute: u32, used: bool },
    /// Put in loose by the draft, playing from this minute.
    Plays(u32),
    /// Loose, best at the gap that comes at this minute.
    Fits(u32),
    DoesntFit,
    Unanalysed,
    Weighing,
    /// Past the first few loose ones, which are all that are weighed.
    NotWeighed,
    Failed(String),
}

/// Where `entry` is in `doc`, whose tracks start at `starts` (seconds),
/// weighed against the set's `gaps` as `fits` when it was.
pub fn where_of(entry: &CrateEntry, doc: &SetDoc, starts: &[f64], fits: Option<&Fits>) -> Where {
    let minute = |seconds: f64| (seconds / 60.0).round().max(0.0) as u32;
    let row = doc.tracks.iter().position(|row| row.id == entry.track);
    match (entry.anchor, row) {
        (Some(minute), row) => return Where::Pinned { minute, used: row.is_some() },
        (None, Some(row)) => return Where::Plays(minute(starts.get(row).copied().unwrap_or(0.0))),
        (None, None) => {}
    }
    if doc.doesnt_fit.contains(&entry.track) {
        return Where::DoesntFit;
    }
    let Some(fits) = fits else { return Where::NotWeighed };
    match fits {
        Err(err) => Where::Failed(err.clone()),
        Ok(None) => Where::Unanalysed,
        Ok(Some(fits)) => match best_spot(fits, &gaps(doc)) {
            // Into the gap after row `at`: where the next track starts now.
            Some((at, _)) => {
                let end = starts.get(at).copied().unwrap_or(0.0) + doc.lengths.get(at).copied().flatten().unwrap_or(UNKNOWN_LENGTH);
                Where::Fits(minute(starts.get(at + 1).copied().unwrap_or(end)))
            }
            None => Where::DoesntFit,
        },
    }
}

/// What a crate track says of where it is.
pub fn where_words(place: &Where, doc: &SetDoc) -> String {
    match place {
        Where::Pinned { minute, used: true } => format!("pinned {}", at_words(doc, *minute)),
        Where::Pinned { minute, used: false } => format!("pinned {} · not in the set", at_words(doc, *minute)),
        Where::Plays(minute) => format!("plays {}", at_words(doc, *minute)),
        Where::Fits(minute) => format!("not in the set · fits ~{}", at_words(doc, *minute)),
        Where::DoesntFit => "doesn't fit".into(),
        Where::Unanalysed => "not analysed for mixing".into(),
        Where::Weighing => "weighing where it fits…".into(),
        Where::NotWeighed => "loose · not in the set".into(),
        Where::Failed(err) => err.clone(),
    }
}

/// The minute of the day a time input's value stands for: "HH:MM", with
/// seconds ("HH:MM:SS", "HH:MM:SS.sss") when it has them, or the 12-hour
/// "h:MM AM" / "h:MM:SS PM" a webview may give in some locales.
fn day_minute(text: &str) -> Option<u32> {
    let text = text.trim().to_ascii_lowercase();
    let (time, half) = match text.strip_suffix("am").or_else(|| text.strip_suffix("a.m.")) {
        Some(time) => (time.trim_end(), Some(0)),
        None => match text.strip_suffix("pm").or_else(|| text.strip_suffix("p.m.")) {
            Some(time) => (time.trim_end(), Some(12)),
            None => (text.as_str(), None),
        },
    };
    let mut parts = time.split(':');
    let two = |part: &str| (!part.is_empty() && part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit())).then(|| part.parse::<u32>().ok()).flatten();
    let hours = two(parts.next()?)?;
    let minutes = parts.next().filter(|part| part.len() == 2).and_then(two)?;
    if let Some(seconds) = parts.next() {
        let whole = seconds.split_once('.').map_or(seconds, |(whole, _)| whole);
        if whole.len() != 2 || two(whole)? >= 60 {
            return None;
        }
    }
    if parts.next().is_some() || minutes >= 60 {
        return None;
    }
    let hours = match half {
        None if hours < 24 => hours,
        Some(add) if (1..=12).contains(&hours) => hours % 12 + add,
        _ => return None,
    };
    Some(hours * 60 + minutes)
}

/// The minute into the set a clock time stands for, as `day_minute` reads
/// it: after the slot's start, the next day's past midnight; from 0:00
/// without a slot.
pub fn minute_of_clock(doc: &SetDoc, text: &str) -> Option<u32> {
    let time = day_minute(text)?;
    Some(match &doc.slot {
        Some(slot) => (time + 24 * 60 - u32::from(slot.start)) % (24 * 60),
        None => time,
    })
}

/// The crate: each track with where it is in the night, to pin, unpin or
/// take out, and to drag onto the timeline; under it, a search to add more.
#[component]
pub(super) fn CratePanel(doc: SetDoc, starts: Vec<f64>, titles: HashMap<i64, TrackMeta>) -> Element {
    let prepping = use_context::<Prepping>();
    let spots = gaps(&doc);
    let loose: Vec<i64> = doc
        .crate_tracks
        .iter()
        .filter(|entry| entry.anchor.is_none() && !doc.doesnt_fit.contains(&entry.track) && !doc.tracks.iter().any(|row| row.id == entry.track))
        .map(|entry| entry.track)
        .take(WEIGHED)
        .collect();
    let asked = spots.clone();
    let weighed = loose.clone();
    let done = use_resource(use_reactive!(|weighed, asked| async move { weigh(weighed, asked).await }));
    // Reading it is what draws again once the answers are in.
    let _ = done.read();
    let rows: Vec<(CrateEntry, String)> = doc
        .crate_tracks
        .iter()
        .map(|entry| {
            let place = match loose.contains(&entry.track).then(|| cached(entry.track, &spots)) {
                Some(None) => Where::Weighing,
                Some(fits) => where_of(entry, &doc, &starts, fits.as_ref()),
                None => where_of(entry, &doc, &starts, None),
            };
            (entry.clone(), where_words(&place, &doc))
        })
        .collect();
    let mut query = use_signal(String::new);
    let found = use_resource(move || {
        let text = query.read().trim().to_string();
        async move {
            if text.chars().count() < 2 {
                return Ok(Vec::new());
            }
            tokio::time::sleep(crate::ui::DEBOUNCE).await;
            let found = backend().space_search(&text, SpaceSort::Rank, false, FOUND).await.map_err(|err| format!("{err:#}"))?;
            crate::ui::remember(&found.tracks);
            let tracks = found_once(found.tracks);
            let briefs = backend().mix_briefs(tracks.iter().map(|track| track.track_id).collect()).await.unwrap_or_default();
            let briefs: HashMap<i64, MixBrief> = briefs.into_iter().map(|brief| (brief.track_id, brief)).collect();
            Ok::<_, String>(tracks.into_iter().map(|track| {
                let brief = briefs.get(&track.track_id).cloned();
                (track, brief)
            }).collect::<Vec<_>>())
        }
    });
    let in_crate: Vec<i64> = doc.crate_tracks.iter().map(|entry| entry.track).collect();

    rsx! {
        h4 { class: "muted", "Crate · drag onto the night" }
        // The search first, its results above the crate, so adding one
        // grows the crate below them rather than moving them.
        div { class: "prep-crate-search",
            span { class: "mix-pick-search-icon", {icons::search()} }
            input {
                r#type: "search",
                placeholder: "add a track: search by title",
                value: "{query}",
                oninput: move |event: Event<FormData>| query.set(event.value()),
            }
        }
        match &*found.read() {
            Some(Err(err)) => rsx! { p { class: "muted", "{err}" } },
            Some(Ok(tracks)) if !tracks.is_empty() => rsx! {
                ul { class: "prep-crate-found",
                    for (track, brief) in tracks.clone() {
                        li { key: "found-{track.track_id}", class: "prep-crate-row", "data-mix-drag": "", "data-track": "{track.track_id}",
                            title: "drag it onto the night, or add it to the crate",
                            span { class: "prep-crate-name",
                                span { class: "title ellipsis", "{track.title}" }
                                span { class: "muted ellipsis", "{track.artist}" }
                                span { class: "prep-crate-where muted",
                                    "{found_facts(brief.as_ref())}"
                                    if let Some(energy) = brief.as_ref().and_then(|brief| brief.energy) {
                                        span { class: "prep-energy", title: "its energy among the space's tracks",
                                            span { class: "prep-energy-bar", span { style: "width: {energy.clamp(0.0, 1.0) * 100.0:.0}%" } }
                                        }
                                    }
                                }
                            }
                            if in_crate.contains(&track.track_id) {
                                span { class: "muted", "in the crate" }
                            } else {
                                button {
                                    class: "chip",
                                    title: "put it in the crate, loose",
                                    onclick: move |_| prepping.edit(SetEdit::CrateAdd { track: track.track_id, anchor: None }),
                                    "add"
                                }
                            }
                        }
                    }
                }
            },
            _ => rsx! {},
        }
        if rows.is_empty() {
            p { class: "muted", "Nothing in the crate yet: search above, or “Add to set …” from a track's menu." }
        }
        ul {
            for (entry, said) in rows {
                CrateRow { key: "{entry.track}", entry: entry.clone(), said, meta: titles.get(&entry.track).cloned(), doc: doc.clone(), starts: starts.clone() }
            }
        }
    }
}

/// What a search found, each song once: the first release of it, as a
/// draft never plays two of one song either.
pub fn found_once(tracks: Vec<TrackMeta>) -> Vec<TrackMeta> {
    stelly_core::recording::first_of_each(tracks, |track| track)
}

/// A found track's tempo and key, as its card says them: "124 BPM · 8A".
pub fn found_facts(brief: Option<&MixBrief>) -> String {
    let bpm = brief.and_then(|brief| brief.bpm).map(|bpm| format!("{bpm:.0} BPM"));
    let key = brief.and_then(|brief| brief.camelot.clone());
    [bpm, key].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The minute a crate track is pinned to at the clock time `text`, or why
/// not: a time that doesn't read, or one outside the slot, which says
/// which time and which slot ("22:50 is outside 23:00–02:00").
pub fn pin_minute(doc: &SetDoc, text: &str) -> Result<u32, String> {
    let minute = minute_of_clock(doc, text).ok_or("give a time as HH:MM")?;
    match &doc.slot {
        Some(slot) if minute > slot.length() => {
            let clock = super::layout::clock;
            let asked = day_minute(text).map(clock).unwrap_or_default();
            Err(format!("{asked} is outside {}–{}", clock(u32::from(slot.start)), clock(u32::from(slot.end))))
        }
        _ => Ok(minute),
    }
}

/// One crate track: its cover, title and where it is in the night, to pin
/// it to a time or let it loose, and to take it out. It drags onto the
/// timeline.
#[component]
fn CrateRow(entry: CrateEntry, said: String, meta: Option<TrackMeta>, doc: SetDoc, starts: Vec<f64>) -> Element {
    let prepping = use_context::<Prepping>();
    let mut pinning = use_signal(|| false);
    let track = entry.track;
    let (title, artist, image) = match &meta {
        Some(meta) => (meta.title.clone(), meta.artist.clone(), meta.image.clone()),
        None => ("…".to_string(), String::new(), None),
    };
    let doesnt = said == "doesn't fit";
    // Pinning offers the time it plays at now, else the slot's start.
    let now = doc.tracks.iter().position(|row| row.id == track).and_then(|row| starts.get(row)).map_or(0, |seconds| (seconds / 60.0).round() as u32);
    let offered = at_words(&doc, entry.anchor.unwrap_or(now));
    let offered = if offered.len() == 4 { format!("0{offered}") } else { offered };
    rsx! {
        li { class: "prep-crate-row", "data-mix-drag": "", "data-track": "{track}", title: "{title} — {artist}: drag it onto the night",
            Cover { url: image, class: "prep-crate-cover" }
            span { class: "prep-crate-name",
                span { class: "title ellipsis", "{title}" }
                span { class: if doesnt { "prep-crate-where risky" } else { "prep-crate-where muted" }, "{said}" }
            }
            if pinning() {
                input {
                    r#type: "time",
                    class: "prep-crate-time",
                    value: "{offered}",
                    onchange: {
                        let doc = doc.clone();
                        move |event: Event<FormData>| {
                            pinning.set(false);
                            // What an earlier try said is over, either way.
                            let mut said = prepping.said;
                            match pin_minute(&doc, &event.value()) {
                                Ok(minute) => {
                                    said.set(None);
                                    prepping.edit(SetEdit::CratePin { track, anchor: Some(minute) });
                                }
                                Err(why) => said.set(Some(why)),
                            }
                        }
                    },
                }
            } else if entry.anchor.is_some() {
                button { class: "chip", title: "let it loose: the draft places it where it fits best", onclick: move |_| prepping.edit(SetEdit::CratePin { track, anchor: None }), "unpin" }
            } else {
                button {
                    class: "chip",
                    title: "pin it to a time of the night",
                    onclick: move |_| {
                        let mut said = prepping.said;
                        said.set(None);
                        pinning.set(true);
                    },
                    "pin"
                }
            }
            button { class: "icon-btn", title: "take it out of the crate", onclick: move |_| prepping.edit(SetEdit::CrateRemove { track }), {icons::close()} }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::set;
    use super::*;
    use crate::api::{MixPlan, MixWay};
    use stelly_core::sets::{starts, SetTrack};

    fn fit(into: Option<f64>, out: Option<f64>, score: f64) -> MixBridge {
        let way = |score| MixWay { score, ..MixWay::default() };
        MixBridge { track_id: 9, into: into.map(way), out: out.map(way), score }
    }

    /// Three four-minute tracks cut into each other from 23:00, a crate of
    /// a pinned track in the set, one the draft put in, one it found no
    /// place for and two loose.
    fn doc() -> SetDoc {
        let tracks = vec![
            SetTrack { id: 1, ..SetTrack::default() },
            SetTrack { id: 2, asked_at: Some(4), ..SetTrack::default() },
            SetTrack { id: 3, ..SetTrack::default() },
        ];
        SetDoc {
            tracks,
            plan: MixPlan { tracks: vec![1, 2, 3], ..MixPlan::default() },
            lengths: vec![Some(240.0); 3],
            crate_tracks: vec![
                CrateEntry { track: 2, anchor: Some(4) },
                CrateEntry { track: 3, anchor: None },
                CrateEntry { track: 7, anchor: None },
                CrateEntry { track: 8, anchor: None },
                CrateEntry { track: 9, anchor: Some(90) },
            ],
            doesnt_fit: vec![7],
            ..set()
        }
    }

    #[test]
    fn a_crate_entry_says_where_it_fits_or_that_it_doesnt() {
        let doc = doc();
        let starts = starts(&doc);
        let said = |entry: usize, fits: Option<&Fits>| where_words(&where_of(&doc.crate_tracks[entry], &doc, &starts, fits), &doc);
        assert_eq!(said(0, None), "pinned 23:04");
        assert_eq!(said(1, None), "plays 23:08");
        assert_eq!(said(2, None), "doesn't fit", "the draft found no place for it");
        assert_eq!(said(4, None), "pinned 00:30 · not in the set");
        // Loose: best between 2 and 3, which comes in at 23:08.
        let spots = gaps(&doc);
        assert_eq!(spots.len(), 3);
        let fits: Fits = Ok(Some(vec![fit(Some(0.5), Some(0.5), 0.5), fit(Some(0.8), Some(0.7), 0.75), fit(Some(0.9), None, 0.6)]));
        assert_eq!(said(3, Some(&fits)), "not in the set · fits ~23:08");
        // At the end there is nothing to mix out into: after 3, at 23:12.
        let end: Fits = Ok(Some(vec![fit(Some(0.5), None, 0.0), fit(None, None, 0.0), fit(Some(0.6), None, 0.6)]));
        assert_eq!(said(3, Some(&end)), "not in the set · fits ~23:12");
        // Mixing into none of the gaps, or not analysed.
        let nowhere: Fits = Ok(Some(vec![fit(Some(0.9), None, 0.0), fit(None, Some(0.9), 0.0), fit(None, None, 0.0)]));
        assert_eq!(said(3, Some(&nowhere)), "doesn't fit");
        assert_eq!(said(3, Some(&Ok(None))), "not analysed for mixing");
        assert_eq!(said(3, None), "loose · not in the set");
    }

    #[test]
    fn a_pinned_time_counts_from_the_slot_past_midnight() {
        let doc = doc();
        assert_eq!(minute_of_clock(&doc, "23:30"), Some(30));
        assert_eq!(minute_of_clock(&doc, "00:50"), Some(110));
        assert_eq!(minute_of_clock(&doc, "nonsense"), None);
        // Before the start is nearly a day in: outside the slot, which says
        // which time and which slot.
        assert_eq!(pin_minute(&doc, "22:50"), Err("22:50 is outside 23:00–02:00".to_string()));
        assert_eq!(pin_minute(&doc, "01:30"), Ok(150));
        assert_eq!(pin_minute(&doc, "nonsense"), Err("give a time as HH:MM".to_string()));
        let unslotted = SetDoc { slot: None, ..doc };
        assert_eq!(minute_of_clock(&unslotted, "01:10"), Some(70));
        assert_eq!(pin_minute(&unslotted, "22:50"), Ok(22 * 60 + 50));
    }

    /// A time input gives its value as "HH:MM", with seconds when it has
    /// a step under a minute; a 12-hour form is read too, in case a webview
    /// gives what it shows.
    #[test]
    fn a_pinned_time_reads_in_every_form_a_time_input_gives() {
        let doc = doc();
        for (text, minute) in [
            ("00:45", 105),
            ("00:45:00", 105),
            ("00:45:00.000", 105),
            ("12:45 AM", 105),
            ("12:45 am", 105),
            ("12:45:00 AM", 105),
            ("1:30 AM", 150),
            ("11:30 PM", 30),
            ("23:30", 30),
            (" 23:30 ", 30),
        ] {
            assert_eq!(pin_minute(&doc, text), Ok(minute), "{text}");
        }
        for text in ["24:00", "12:60", "13:00 PM", "0:30 AM", "", "1230", "00:45:99", "00:4"] {
            assert!(pin_minute(&doc, text).is_err(), "{text}");
        }
    }

    /// A search lists each song once, the first release of it found, and
    /// says each one's tempo and key where they are known.
    #[test]
    fn a_crate_search_lists_each_song_once_with_its_tempo_and_key() {
        let meta = |id: i64, title: &str| TrackMeta { track_id: id, title: title.into(), artist: "A".into(), artist_id: 1, ..TrackMeta::default() };
        let found = vec![meta(1, "Song"), meta(2, "Song (Remastered 2011)"), meta(3, "Other"), meta(4, "Song - Single Version")];
        assert_eq!(found_once(found).iter().map(|t| t.track_id).collect::<Vec<_>>(), vec![1, 3]);
        let brief = |bpm: Option<f64>, camelot: Option<&str>| MixBrief { track_id: 1, bpm, camelot: camelot.map(String::from), energy: None };
        assert_eq!(found_facts(Some(&brief(Some(123.6), Some("8A")))), "124 BPM · 8A");
        assert_eq!(found_facts(Some(&brief(None, Some("8A")))), "8A");
        assert_eq!(found_facts(None), "");
    }

    #[test]
    fn answers_are_kept_by_track_and_gaps_and_failures_asked_again() {
        let spots = vec![MixSpot { from: Some(7001), to: Some(7002) }];
        let other = vec![MixSpot { from: Some(7002), to: None }];
        keep(7100, spots.clone(), &Ok(Some(vec![fit(Some(0.5), Some(0.5), 0.5)])));
        assert!(cached(7100, &spots).is_some());
        assert!(cached(7100, &other).is_none(), "other gaps are asked again");
        assert!(!to_ask(7100, &spots));
        keep(7101, spots.clone(), &Err("down".into()));
        assert_eq!(cached(7101, &spots), Some(Err("down".into())), "said");
        assert!(to_ask(7101, &spots), "and asked again");
    }
}
