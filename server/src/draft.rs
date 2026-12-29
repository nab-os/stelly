//! Drafting a set: its night laid out along the slot from what the person
//! asked for. The tracks they put there or locked stay, the anchors go as
//! near their times as whole tracks land them, the loose crate tracks go
//! where the curve's energy is nearest theirs, spread out, and the space
//! fills the rest, each stretch planned from the tracks whose energy sits
//! within a band around the curve there.
//!
//! Every stretch is planned at its first track's tempo, as stelly-mix plans
//! a run, so the night moves tempo at the tracks the draft keeps, or by a
//! cut. A stretch that no run lands on a kept track arrives through a
//! track that mixes into it, so a cut, if any, falls on a drafted track
//! rather than on the person's. A stretch nothing mixes across is walked as far as it goes and cut
//! into on time: the draft as a whole never fails, short of being cancelled.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use stelly_core::api::{MixFillRequest, MixPlan, MixWay, SET_STRETCH, VIBE_UNAVAILABLE};
use stelly_core::mixing::{level_of_score, LONGEST_PICK, OK_FROM, RUN_UP_TO, SMOOTH_FROM, UNKNOWN_LENGTH};
use stelly_core::sets::{played_seconds, starts, Curve, SetDoc, SetTrack};
use stelly_core::styles::{groups, mask, Mask, Style};
use stelly_mix::library::Track;
use stelly_mix::mix::Mix;
use stelly_mix::set;
use stelly_mix::transitions::{self, fold, same_recording, same_song, PairCache, SoundScale};

use crate::bridges;

/// How far either side of the curve a drafted track's energy may sit.
const BAND: f32 = 0.08;
/// How much the band widens at a time while too few tracks fit in it.
const BAND_STEP: f32 = 0.04;
/// The widest the band gets, however few fit.
const BAND_MOST: f32 = 0.2;
/// The tracks a band holds at least, where it can.
const BAND_ENOUGH: usize = 20;
/// Minutes a track plays for, about, until the night has a few of its own
/// to go by: a stretch to an anchor is tried with its length over this
/// many tracks between, and a few either side.
const MINUTES_A_TRACK: f64 = 4.0;
const COUNTS_AROUND: usize = 3;
/// Counts that found no run into an anchor before the search gives up.
const GIVE_UP: usize = 2;
/// A stretch is planned this many minutes at a time, each piece from the
/// band at its middle, so a long one follows the curve, not its middle.
const CHUNK_MINUTES: f64 = 10.0;
/// The minutes before an anchor from which the last step into it is
/// searched for: enough tracks to land it within a minute or two.
const HAND_OVER_MINUTES: f64 = 25.0;
/// The end of the slot is planned in one go from this many minutes out.
const ONE_GO_MINUTES: f64 = 15.0;
/// An anchor asked for this early in the slot opens the set.
const OPENS_BY: f64 = 2.0;
/// Seconds a cut into a track may come before its time: earlier, the
/// stretch is walked on from a fresh track first.
const EARLY: f64 = 120.0;
/// Seconds of a cut's better timing a way into the track is still worth.
const PREFER_WAY: f64 = 60.0;
/// How many tracks of an artist or album are tried at each place, those
/// nearest the curve's energy.
const SOURCE_TRIED: usize = 40;
/// Where none goes in the place of one track: how many of them are tried with
/// others leading there and back, from how many rows either side of where it is
/// wanted, and how many may lead each way.
const SOURCE_LED: usize = 6;
const SOURCE_ROWS: usize = 5;
const SOURCE_AROUND: usize = 2;
/// Seconds off its time a way into a track lands it near enough, however
/// near a cut would.
const NEAR_ENOUGH: f64 = 120.0;
/// The least minutes between two loose crate tracks' places, where the
/// slot has room.
const CRATE_SPACING: f64 = 8.0;
/// stelly-mix counts a plan's length at the tempo the tracks play at, the
/// set's own at their written one: a run to a time is planned a little long
/// and cut back.
const OVERSHOOT: f64 = 1.1;
/// The tracks that mix best into a kept one a stretch tries arriving
/// through, before it cuts into the kept track itself.
const THROUGH: usize = 2;
/// The transition score a whole closeness scale is worth at full strength:
/// a lean among ways that already mix ok, never past a clearly better one.
const VIBE_SWING: f64 = 0.1;
/// The energy off the curve a whole closeness scale is worth at full
/// strength, under `BAND`, among the tracks already in it.
const VIBE_REACH: f32 = 0.06;

/// How close each track sounds to the set's vibe, 0..1, and how much that
/// counts: what Stelly's picks lean by. A track not in `closeness` is
/// neither for nor against.
struct Lean<'a> {
    closeness: &'a HashMap<i64, f32>,
    strength: f32,
}

impl Lean<'_> {
    fn of(&self, id: i64) -> Option<f32> {
        self.closeness.get(&id).copied()
    }
}

/// `score` leaned towards the vibe: up to `VIBE_SWING` times `strength`
/// over the whole closeness scale, none for a track of unknown closeness.
fn leaned_score(score: f64, closeness: Option<f32>, strength: f32) -> f64 {
    score + f64::from(strength) * VIBE_SWING * f64::from(closeness.unwrap_or(0.5) - 0.5)
}

/// `off`, a track's energy off the curve, leaned towards the vibe: up to
/// `VIBE_REACH` times `strength` over the whole closeness scale.
fn leaned_off(off: f32, closeness: Option<f32>, strength: f32) -> f32 {
    off - strength * VIBE_REACH * (closeness.unwrap_or(0.5) - 0.5)
}

/// How much of `VIBE_SWING` the planner's like of a track may add to a
/// step's score: at the whole of it, a vibe set against how well tracks
/// mix cost a build two cuts (`a_vibe_against_the_mixing_never_costs_the_mixing`).
const VIBE_LIKE_SHARE: f64 = 0.5;

/// The planner's like of a track for a vibe: from `LIKE_FLOOR`, which leaves
/// none out, up to what adds `VIBE_LIKE_SHARE` of `VIBE_SWING` times
/// `strength` to a step's score.
fn like_of(closeness: Option<f32>, strength: f32) -> f64 {
    let closeness = f64::from(closeness.unwrap_or(0.5));
    let most = VIBE_LIKE_SHARE * VIBE_SWING / bridges::LIKE_WEIGHT;
    (bridges::LIKE_FLOOR + f64::from(strength) * most * closeness).max(bridges::LIKE_FLOOR)
}

/// The ways of `found` that mix at least ok, on their own score, the last
/// draft's tracks last, and among the rest the smooth before the ok and
/// the best way first within each, leaned by the vibe when there is one:
/// the vibe never puts an ok way ahead of a smooth one.
fn rank_ways_in(found: Vec<(i64, MixWay)>, stale: &HashSet<i64>, lean: Option<&Lean>) -> Vec<(i64, MixWay)> {
    let score = |(id, way): &(i64, MixWay)| match lean {
        Some(lean) => leaned_score(way.score, lean.of(*id), lean.strength),
        None => way.score,
    };
    let level = |(_, way): &(i64, MixWay)| level_of_score(way.score);
    let mut found: Vec<(i64, MixWay)> = found.into_iter().filter(|(_, way)| way.score >= OK_FROM).collect();
    found.sort_by(|a, b| {
        (stale.contains(&a.0).cmp(&stale.contains(&b.0)))
            .then(level(a).cmp(&level(b)))
            .then(score(b).total_cmp(&score(a)))
            .then(a.0.cmp(&b.0))
    });
    found
}

/// What the draft says it could not follow of `doc`'s vibe: that the server
/// cannot hear it, when it counts (`SetDoc::vibe_counts`) and nothing's
/// closeness is known.
pub fn vibe_said(doc: &SetDoc, closeness: Option<&HashMap<i64, f32>>) -> Option<&'static str> {
    (doc.vibe_counts() && closeness.is_none_or(HashMap::is_empty)).then_some(VIBE_UNAVAILABLE)
}

/// Why a draft gave nothing back.
#[derive(Debug, PartialEq)]
pub enum Drafted {
    /// A newer edit cancelled it.
    Cancelled,
    /// What it needs could not be had: the mix library, the space.
    Failed(String),
}

fn check(cancel: &AtomicBool) -> Result<(), Drafted> {
    if cancel.load(Ordering::Relaxed) {
        Err(Drafted::Cancelled)
    } else {
        Ok(())
    }
}

/// The styles a draft keeps to, none for anything, and every track's.
pub struct Styled<'a> {
    pub styles: &'a [Style],
    pub tracks: &'a HashMap<i64, Mask>,
}

/// What a draft is asked for of artists: a few tracks of some, and how many
/// tracks each may have.
#[derive(Default)]
pub struct Asked<'a> {
    /// Of each artist or album asked for, how many tracks, and which there are.
    pub sources: &'a [(u8, Vec<i64>)],
    /// Whose each track is, none where that is not known.
    pub artists: Option<&'a HashMap<i64, i64>>,
    /// The artists asked for, who may fill the night.
    pub welcome: HashSet<i64>,
    /// Of whom fewer went in than were asked for, as the rest mix nowhere in
    /// the night: by name, how many did, and how many were wanted. The
    /// draft's own.
    pub missed: std::cell::RefCell<Vec<(String, usize, usize)>>,
}

/// What is said of those a draft `missed`: "nothing from Traum und Existenz
/// fits the tempo here", "1 of 3 from Gesaffelstein fits".
pub fn missed_words(missed: &[(String, usize, usize)]) -> Option<String> {
    let each = missed.iter().map(|(name, went, count)| match went {
        0 => format!("nothing from {name} mixes anywhere in this night"),
        1 => format!("1 of {count} from {name} mixes in"),
        went => format!("{went} of {count} from {name} mix in"),
    });
    let words = each.collect::<Vec<_>>().join("; ");
    let mut letters = words.chars();
    Some(letters.next()?.to_uppercase().chain(letters).collect())
}

/// What is said of a night that goes on past its end because the person's own
/// tracks do.
pub fn over_words(doc: &SetDoc) -> Option<String> {
    let (last, end) = (doc.tracks.last()?, f64::from(doc.slot.as_ref()?.length()) * 60.0);
    let theirs = doc.is_mine(last.id) || last.asked_at.is_some();
    let over = ((played_seconds(doc) - end) / 60.0).round();
    (theirs && *starts(doc).last()? >= end).then(|| format!("Your tracks go on for {over} min past the end of the night"))
}

/// How many tracks of an artist nobody asked for play within `ARTIST_WITHIN`
/// minutes, those of the person's counted: past it Stelly picks another's. In
/// a night of a style one artist has much of, a third of it was his.
pub const ARTIST_MOST: usize = 3;
pub const ARTIST_WITHIN: f64 = 60.0;

/// The artists with `ARTIST_MOST` tracks or more near minute `at`, of those
/// `playing`: when each starts, in minutes, and whose it is.
pub fn crowding(playing: impl Iterator<Item = (f64, i64)>, at: f64, welcome: &HashSet<i64>) -> HashSet<i64> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for (minute, artist) in playing {
        if (minute - at).abs() < ARTIST_WITHIN && !welcome.contains(&artist) {
            *counts.entry(artist).or_default() += 1;
        }
    }
    counts.retain(|_, count| *count >= ARTIST_MOST);
    counts.into_keys().collect()
}

/// A part of the night in styles that go together, to minute `until`.
#[derive(Clone, Debug, PartialEq)]
struct Block {
    until: f64,
    styles: Mask,
}

/// The least part of the night a block is, whatever the others weigh.
const BLOCK_LEAST: f64 = 0.15;
/// Within so many minutes of where two blocks meet, tracks of either play
/// where those of the one alone don't mix.
const CROSSING: f64 = 8.0;
/// The fewest minutes worth filling up to where two blocks meet.
const TO_CROSSING: f64 = 4.0;
/// Up to how many blocks every order of them is tried.
const ORDERED: usize = 6;

/// The night in blocks, one for each of `groups`: as long as the person has
/// `own` tracks for it, in the order that has their tracks set at a time in
/// a block of their style, then the energies of each block's tracks nearest
/// the curve. `own` are the person's tracks' styles and the minute each is
/// set at, `near` how well a group's tracks do at a minute, 0..1.
fn blocks(groups: &[Mask], own: &[(Mask, Option<f64>)], minutes: f64, near: &dyn Fn(Mask, f64) -> f64) -> Vec<Block> {
    if groups.is_empty() {
        return Vec::new();
    }
    let weights: Vec<f64> = groups.iter().map(|group| 1.0 + own.iter().filter(|(styles, _)| styles & group != 0).count() as f64).collect();
    let sum: f64 = weights.iter().sum();
    let least = BLOCK_LEAST.min(1.0 / groups.len() as f64);
    let spare = 1.0 - least * groups.len() as f64;
    let shares: Vec<f64> = weights.iter().map(|weight| least + spare * weight / sum).collect();
    // How well each group does at each minute, worked out once.
    let steps = minutes.max(1.0).round() as usize;
    let near: Vec<Vec<f64>> = groups.iter().map(|&group| (0..steps).map(|m| near(group, m as f64 + 0.5)).collect()).collect();
    let laid = |order: &[usize]| -> Vec<Block> {
        let mut until = 0.0;
        let mut night: Vec<Block> = order
            .iter()
            .map(|&i| {
                until += shares[i] * minutes;
                Block { until, styles: groups[i] }
            })
            .collect();
        if let Some(last) = night.last_mut() {
            last.until = f64::INFINITY;
        }
        night
    };
    let does = |order: &[usize]| -> f64 {
        let night = laid(order);
        let at = |minute: f64| night.iter().position(|block| minute < block.until).unwrap_or(night.len() - 1);
        let placed = own.iter().filter(|(styles, minute)| minute.is_some_and(|minute| night[at(minute)].styles & styles != 0)).count();
        let along: f64 = (0..steps).map(|m| near[order[at(m as f64 + 0.5)]][m]).sum();
        placed as f64 + along / steps as f64
    };
    let given: Vec<usize> = (0..groups.len()).collect();
    if groups.len() > ORDERED {
        return laid(&given);
    }
    let mut best = (does(&given), given.clone());
    let mut orders = vec![Vec::new()];
    for _ in 0..groups.len() {
        orders = orders.iter().flat_map(|order: &Vec<usize>| given.iter().filter(|i| !order.contains(i)).map(|&i| [&order[..], &[i]].concat()).collect::<Vec<_>>()).collect();
    }
    for order in orders {
        let does = does(&order);
        if does > best.0 + 1e-9 {
            best = (does, order);
        }
    }
    laid(&best.1)
}

/// Rows the draft keeps together, from where the first is asked to play,
/// in minutes into the slot, with the ways into each after the first.
struct Piece {
    rows: Vec<SetTrack>,
    ways: Vec<Option<MixWay>>,
    at: f64,
}

/// The run from `from` to `to` through the tracks of `pool` whose energy is
/// within `band`, none of `avoid` nor another edit of one: the one arriving
/// nearest `minutes` after `from` starts, of those through about a track
/// every four minutes. With no `to`, a run from `from` that plays for
/// `minutes`. `None` when nothing mixes there.
#[allow(clippy::too_many_arguments, dead_code)] // The routes that plan a stretch for the editor are to use it.
pub fn bridge_in_band(
    mix: &Mix,
    energy: &dyn Fn(i64) -> Option<f32>,
    pool: &[i64],
    from: i64,
    to: Option<i64>,
    minutes: f64,
    band: (f32, f32),
    avoid: &[i64],
) -> Option<MixPlan> {
    let never = AtomicBool::new(false);
    in_band(mix, energy, pool, from, to, minutes, band, avoid, None, MINUTES_A_TRACK, None, None, None, &never).ok().flatten()
}

/// `bridge_in_band`, leaning by `like` where given, `per_track` minutes a
/// track, cancellable between the counts of tracks it tries.
#[allow(clippy::too_many_arguments)]
fn in_band(
    mix: &Mix,
    energy: &dyn Fn(i64) -> Option<f32>,
    pool: &[i64],
    from: i64,
    to: Option<i64>,
    minutes: f64,
    band: (f32, f32),
    avoid: &[i64],
    like: Option<&dyn Fn(i64) -> f64>,
    per_track: f64,
    sound: Option<SoundScale>,
    tempo: Option<f64>,
    pairs: Option<&std::sync::Arc<PairCache>>,
    cancel: &AtomicBool,
) -> Result<Option<MixPlan>, Drafted> {
    let ends = |id: i64| id == from || Some(id) == to;
    let avoid: Vec<i64> = avoid.iter().copied().filter(|&id| !ends(id)).collect();
    let avoided: HashSet<i64> = avoid.iter().copied().collect();
    // The avoided go to the planner too, which leaves them out by name and
    // so knows to leave out other edits of their songs as well.
    let among: Vec<i64> = pool
        .iter()
        .copied()
        .filter(|&id| !ends(id) && !avoided.contains(&id) && energy(id).is_some_and(|e| e >= band.0 && e <= band.1))
        .chain(avoid.iter().copied())
        .collect();
    let minutes = minutes.max(0.0);
    let Some(to) = to else {
        let plan = bridges::onward_among(mix, from, &among, minutes * 60.0, &avoid, SET_STRETCH, like, sound, tempo, pairs).ok();
        return Ok(plan.filter(|plan| !plan.ways.is_empty()));
    };
    // A run keeps to one tempo: one into a track outside its reach is never
    // found, and each count tried costs as much as one that is. Most of a
    // build's searches were these, towards an artist's or album's tracks
    // at a tempo of their own.
    let bpm = |id: i64| mix.track(id).and_then(|track| track.bpm());
    if tempo.or_else(|| bpm(from)).zip(bpm(to)).is_some_and(|(run, to)| !reaches(run, to)) {
        return Ok(None);
    }
    let target = minutes * 60.0;
    let around = (minutes / per_track).round() as usize;
    let lowest = around.saturating_sub(COUNTS_AROUND);
    let miss = |plan: &MixPlan| (arrival(plan) - target).abs();
    let fill = |between: usize| -> Result<Option<MixPlan>, Drafted> {
        check(cancel)?;
        let ask = MixFillRequest { from, to, between, like: None, avoid: avoid.clone(), stretch: SET_STRETCH };
        Ok(bridges::fill_among(mix, &ask, &among, like, sound, tempo, pairs).ok())
    };
    // From the likeliest count, one more track while the runs arrive early
    // or one fewer while late, until one crosses the time asked for. Where
    // runs keep failing to reach `to`, more counts will not either.
    let mut best = fill(around)?;
    let mut failed = usize::from(best.is_none());
    let later = best.as_ref().is_none_or(|plan| arrival(plan) < target);
    let mut between = around;
    while failed < GIVE_UP {
        between = match (later, between) {
            (true, b) if b < around + COUNTS_AROUND => b + 1,
            (false, b) if b > lowest => b - 1,
            _ => break,
        };
        let Some(plan) = fill(between)? else {
            failed += 1;
            continue;
        };
        let crossed = (arrival(&plan) >= target) == later;
        if best.as_ref().is_none_or(|held| miss(&plan) < miss(held)) {
            best = Some(plan);
        }
        if crossed {
            break;
        }
    }
    Ok(best)
}

/// Seconds after the run's first track starts that its last one takes
/// over, halfway through the transition into it, as Prep shows it starting.
fn arrival(plan: &MixPlan) -> f64 {
    let Some((last, before)) = plan.ways.split_last() else {
        return 0.0;
    };
    before.iter().map(advance).sum::<f64>() + (last.out_at.0 + last.out_at.1) / 2.0
}

/// Seconds from the second 0 of the track a way leaves to the next one's.
fn advance(way: &MixWay) -> f64 {
    (way.out_at.0 - way.into_at.0).max(0.0)
}

/// Whether a track at `bpm` plays within the stretch allowed at `tempo`.
fn reaches(tempo: f64, bpm: f64) -> bool {
    (fold(bpm / tempo) - 1.0).abs() <= SET_STRETCH / 100.0
}

/// The band around `centre` the tracks of `pool` not `used` are drafted
/// from: `BAND` either side, widened by `BAND_STEP` while fewer than
/// `BAND_ENOUGH` fit, up to `BAND_MOST`.
fn band(energy: &dyn Fn(i64) -> Option<f32>, pool: &[i64], centre: f32, used: &HashSet<i64>) -> (f32, f32) {
    let mut width = BAND;
    loop {
        let (low, high) = (centre - width, centre + width);
        let fit = pool.iter().filter(|id| !used.contains(id) && energy(**id).is_some_and(|e| e >= low && e <= high)).count();
        if fit >= BAND_ENOUGH || width >= BAND_MOST - 1e-6 {
            return (low, high);
        }
        width = (width + BAND_STEP).min(BAND_MOST);
    }
}

/// The set drafted again: see the module's comment. A set with no slot or
/// no curve has nothing to draft towards and comes back as it is. A set
/// drafted before is drawn again: the tracks its last draft chose and
/// nobody kept are used only where nothing else mixes. Stelly's picks lean
/// towards the set's vibe by `vibe`, each track's closeness to it, among
/// those that fit the curve and mix ok; the person's never do. They keep to
/// `styled`'s styles, the person's tracks and those of `sources` not, and
/// styles that don't go together each have a part of the night, see
/// `blocks`, so it goes from one to the other once. `progress`
/// hears how much of the slot is planned, 0..1, as each chunk of it is.
#[allow(clippy::too_many_arguments)]
pub fn draft(
    mix: &Mix,
    energy: &dyn Fn(i64) -> Option<f32>,
    space: &[i64],
    doc: &SetDoc,
    vibe: Option<&HashMap<i64, f32>>,
    styled: Option<&Styled>,
    asked: &Asked,
    keeping: &Keeping,
    cancel: &AtomicBool,
    progress: &dyn Fn(f32),
) -> Result<SetDoc, Drafted> {
    let (Some(slot), Some(curve)) = (&doc.slot, &doc.curve) else {
        return Ok(doc.clone());
    };
    let sources = asked.sources;
    let loose: Vec<i64> = doc.crate_tracks.iter().filter(|entry| entry.anchor.is_none()).map(|entry| entry.track).collect();
    let mut pieces = kept(doc, &loose);
    let used: HashSet<i64> = pieces.iter().flat_map(|piece| piece.rows.iter().map(|row| row.id)).collect();
    let stale: HashSet<i64> = doc.tracks.iter().filter(|row| row.open && !row.mine && !used.contains(&row.id)).map(|row| row.id).collect();
    // A few of each artist's and album's asked for, Stelly's picks chosen
    // again on each build: with only the person's tracks, among them; else
    // placed over the night once the drafter can tell which mix.
    let taken: HashSet<i64> = used.iter().chain(&loose).copied().collect();
    let sourced = if doc.crate_only { source_picks(mix, energy, curve, &taken, sources) } else { Vec::new() };
    // The rest of theirs stays out, so the set takes as many as asked: else
    // the bridges, near what was placed, bring in more of the same artist.
    let theirs: HashSet<i64> = sources.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
    // From the crate alone, there is no style to keep to.
    let styled = styled.filter(|styled| !doc.crate_only && !styled.styles.is_empty() && !styled.tracks.is_empty());
    let wanted = styled.map_or(0, |styled| mask(styled.styles));
    let of_styles = |id: &i64| styled.is_none_or(|styled| styled.tracks.get(id).is_some_and(|styles| styles & wanted != 0));
    let short_enough = |id: &i64| mix.track(*id).is_none_or(|track| track.analysis.seconds <= LONGEST_PICK);
    let pool: Vec<i64> = if doc.crate_only {
        loose.iter().chain(&sourced).copied().filter(|id| !used.contains(id)).collect()
    } else {
        space.iter().copied().filter(|id| !used.contains(id) && !loose.contains(id) && !theirs.contains(id) && of_styles(id) && short_enough(id)).collect()
    };
    let minutes = f64::from(slot.length());
    let night = styled.map_or_else(Vec::new, |styled| {
        let styles_of = |id: i64| styled.tracks.get(&id).copied().unwrap_or(0);
        let own: Vec<(Mask, Option<f64>)> = pieces
            .iter()
            .flat_map(|piece| piece.rows.iter().map(|row| (styles_of(row.id), Some(piece.at))))
            .chain(loose.iter().filter(|id| !used.contains(id)).map(|&id| (styles_of(id), None)))
            .collect();
        // The energies of each style's tracks, to a hundredth.
        let mut energies: HashMap<Mask, Vec<f64>> = HashMap::new();
        let groups = groups(styled.styles);
        for &group in &groups {
            let counts = energies.entry(group).or_insert_with(|| vec![0.0; 101]);
            let mut count = 0.0;
            for e in pool.iter().filter(|&&id| styles_of(id) & group != 0).filter_map(|&id| energy(id)) {
                counts[(e.clamp(0.0, 1.0) * 100.0).round() as usize] += 1.0;
                count += 1.0;
            }
            counts.iter_mut().for_each(|c| *c /= f64::max(count, 1.0));
        }
        let near = |group: Mask, minute: f64| {
            let at = curve.at((minute / minutes.max(1.0)) as f32);
            let (low, high) = (((at - BAND) * 100.0).round().max(0.0) as usize, ((at + BAND) * 100.0).round().clamp(0.0, 100.0) as usize);
            energies[&group][low.min(high)..=high].iter().sum()
        };
        blocks(&groups, &own, minutes, &near)
    });
    let strength = doc.vibe.as_ref().map_or(0.0, |vibe| vibe.strength);
    let lean = vibe
        .filter(|closeness| doc.vibe_counts() && !closeness.is_empty())
        .map(|closeness| Lean { closeness, strength });
    let sign = pool_sign(&pool);
    let mut drafter = Drafter {
        mix,
        energy,
        curve,
        minutes,
        styles: styled.map(|styled| styled.tracks),
        night,
        pool,
        stale,
        loose: &loose,
        crate_only: doc.crate_only,
        lean,
        used,
        cancel,
        progress,
        told: std::cell::Cell::new(None),
        scale: OnceCell::new(),
        band_scales: keeping.scales,
        pool_sign: sign,
        pairs: keeping.pairs.clone(),
        artists: asked.artists.filter(|_| !doc.crate_only),
        welcome: asked.welcome.clone(),
        ahead: Vec::new(),
        rows: Vec::new(),
        starts: Vec::new(),
        ways: Vec::new(),
        lengths: Vec::new(),
        clock: 0.0,
    };
    check(cancel)?;
    if !doc.crate_only {
        let unplaced: Vec<i64> = loose.iter().copied().filter(|id| !drafter.used.contains(id)).collect();
        for (track, at) in drafter.spots(&unplaced, &pieces)? {
            drafter.used.insert(track);
            pieces.push(Piece { rows: vec![drafter.row(track)], ways: vec![None], at });
        }
        pieces.sort_by(|a, b| a.at.total_cmp(&b.at));
    }
    if pieces.first().is_none_or(|piece| piece.at > OPENS_BY) {
        let toward = pieces.first().and_then(|piece| drafter.tempo_of(piece.rows[0].id));
        if let Some(opener) = drafter.fresh(0.0, toward) {
            drafter.used.insert(opener);
            pieces.insert(0, Piece { rows: vec![drafter.row(opener)], ways: vec![None], at: 0.0 });
        }
    }
    drafter.ahead = pieces.iter().flat_map(|piece| piece.rows.iter().map(|row| (piece.at, row.id))).filter_map(|(at, id)| Some((at, drafter.artist(id)?))).collect();
    for (i, piece) in pieces.iter().enumerate() {
        check(cancel)?;
        drafter.tell();
        let mut rows = piece.rows.iter().cloned().zip(piece.ways.iter().cloned());
        let Some((first, _)) = rows.next() else { continue };
        let way = if i == 0 { None } else { drafter.stretch(Some(first.id), piece.at)? };
        drafter.push(first, way);
        // Kept rows next to each other with no way between, one an edit
        // left open, are joined by their best way where they mix.
        for (row, way) in rows {
            let way = way.or_else(|| drafter.way_into(row.id));
            drafter.push(row, way);
        }
    }
    let minutes = drafter.minutes;
    drafter.stretch(None, minutes)?;
    if !doc.crate_only {
        let went = drafter.place_sources(sources)?;
        // Theirs may be shorter than what they took the place of.
        drafter.stretch(None, minutes)?;
        for ((source, went), (count, _)) in doc.sources.iter().zip(went).zip(sources) {
            if went < usize::from(*count) {
                asked.missed.borrow_mut().push((source.name.clone(), went, usize::from(*count)));
            }
        }
    }
    Ok(drafter.into_doc(doc))
}

/// Of each source, `count` of its tracks a run can be made of, spread over
/// the night: the night cut in `count` stretches, the one nearest in energy
/// to the middle of each, each another song, and none of `taken`. A source
/// with too few gives what it has. For a set of only the person's tracks;
/// see `Drafter::place_sources` for the others.
pub fn source_picks(
    mix: &Mix,
    energy: &dyn Fn(i64) -> Option<f32>,
    curve: &stelly_core::sets::Curve,
    taken: &HashSet<i64>,
    sources: &[(u8, Vec<i64>)],
) -> Vec<i64> {
    let mut picked: Vec<i64> = Vec::new();
    for (count, ids) in sources {
        let candidates: Vec<(f32, i64)> = ids
            .iter()
            .copied()
            .filter(|id| !taken.contains(id))
            .filter(|&id| mix.track(id).is_some_and(|track| set::steady(track) && track.bpm().is_some()))
            .filter_map(|id| Some((energy(id)?, id)))
            .collect();
        for stretch in 0..*count {
            let aim = curve.at((f32::from(stretch) + 0.5) / f32::from(*count));
            let best = candidates
                .iter()
                .filter(|(_, id)| !picked.contains(id))
                .filter(|(_, id)| {
                    let Some(track) = mix.track(*id) else { return false };
                    !picked.iter().filter_map(|&other| mix.track(other)).any(|other| same_song(track, other) || same_recording(track, other))
                })
                .min_by(|a, b| (a.0 - aim).abs().total_cmp(&(b.0 - aim).abs()).then(a.1.cmp(&b.1)));
            match best {
                Some(&(_, id)) => picked.push(id),
                None => break,
            }
        }
    }
    picked
}

/// Where a source's `track` goes in: `tracks` in the place of the rows from
/// `at` to before `until`, and the `ways` into each and out of the last.
struct Spot {
    at: usize,
    until: usize,
    track: i64,
    tracks: Vec<i64>,
    ways: Vec<MixWay>,
}

/// What drafts keep for the next: the scales of the bands they drafted in,
/// and the sounds of the pairs of tracks they weighed, the second for one
/// library at a time.
#[derive(Default)]
pub struct Kept {
    scales: BandScales,
    pairs: std::sync::Mutex<Option<(std::sync::Weak<Mix>, std::sync::Arc<PairCache>)>>,
}

/// How many sounds of pairs of tracks are kept at most, a few dozen a pair:
/// 256 MB of them, about a million pairs, a few drafts' worth.
const PAIRS_KEPT: usize = 64 * 1024 * 1024;

impl Kept {
    /// What a draft over `mix` uses of what was kept: the pairs' sounds
    /// started again for a library read since, whose tracks are elsewhere.
    pub fn for_mix(&self, mix: &std::sync::Arc<Mix>) -> Keeping<'_> {
        let mut held = self.pairs.lock().unwrap_or_else(|e| e.into_inner());
        let same = held.as_ref().is_some_and(|(was, _)| was.upgrade().is_some_and(|was| std::sync::Arc::ptr_eq(&was, mix)));
        if !same {
            *held = Some((std::sync::Arc::downgrade(mix), std::sync::Arc::new(PairCache::new(PAIRS_KEPT))));
        }
        Keeping { scales: &self.scales, pairs: held.as_ref().map(|(_, pairs)| pairs.clone()) }
    }
}

/// What one draft uses of `Kept`.
pub struct Keeping<'a> {
    scales: &'a BandScales,
    pairs: Option<std::sync::Arc<PairCache>>,
}

#[cfg(test)]
impl Keeping<'static> {
    /// Nothing kept from before, nor for after.
    fn none() -> Self {
        Keeping { scales: Box::leak(Box::default()), pairs: None }
    }
}

/// The sound scales of the bands a night is drafted in, kept between
/// drafts: a band's scale barely moves from one draft to the next, and
/// measuring each again was a quarter of every draft. Measured afresh once
/// the library has grown or shrunk by more than `bridges::REMEASURE`.
#[derive(Default)]
pub struct BandScales(std::sync::Mutex<(usize, HashMap<BandKey, SoundScale>)>);

/// A band: its ends to a twentieth of energy, its tempo to four beats a
/// minute, whether its pool leaves out the last draft's tracks, the styles
/// it keeps to, and which
/// tracks the draft's whole pool holds, as `pool_sign` tells them: a set
/// drafted again finds its own, and another set, with another crate or
/// filter, its own. The whole pool, not the band's, which leaving out the
/// last draft's tracks changes at every draft.
type BandKey = (i32, i32, i32, bool, Mask, u64);

/// The tracks of `pool`, whatever their order, in one number.
fn pool_sign(pool: &[i64]) -> u64 {
    pool.iter().fold(pool.len() as u64, |sum, &id| sum.wrapping_add((id as u64 ^ 0x5851_F42D_4C95_7F2D).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29)))
}

impl BandScales {
    fn get(&self, library: usize, key: &BandKey) -> Option<SoundScale> {
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !bridges::same_library(held.0, library) {
            *held = (library, HashMap::new());
        }
        held.1.get(key).copied()
    }

    fn keep(&self, library: usize, key: BandKey, scale: SoundScale) {
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !bridges::same_library(held.0, library) {
            *held = (library, HashMap::new());
        }
        held.1.insert(key, scale);
    }
}

/// What the draft keeps of `doc`, in the order of the times they are asked
/// for: every row locked, put there by hand or anchored, a run of them next
/// to each other with no anchor among them staying together with its ways;
/// and the crate's anchors not yet in the set. A loose crate track the
/// draft put there and nobody locked is placed again, as the space is.
fn kept(doc: &SetDoc, loose: &[i64]) -> Vec<Piece> {
    let anchor_of = |id: i64| doc.crate_tracks.iter().find(|entry| entry.track == id).and_then(|entry| entry.anchor);
    let keeps = |row: &SetTrack| {
        row.asked_at.is_some() || anchor_of(row.id).is_some() || !row.open || (row.mine && !loose.contains(&row.id))
    };
    let old_starts = starts(doc);
    let mut pieces: Vec<Piece> = Vec::new();
    let mut joins = false;
    for (i, row) in doc.tracks.iter().enumerate() {
        if !keeps(row) {
            joins = false;
            continue;
        }
        let asked_at = row.asked_at.or(anchor_of(row.id));
        let row = SetTrack { asked_at, ..row.clone() };
        match pieces.last_mut() {
            Some(piece) if joins && asked_at.is_none() => {
                piece.ways.push(doc.plan.ways.iter().find(|way| way.to == row.id).cloned());
                piece.rows.push(row);
            }
            _ => {
                let at = asked_at.map_or(old_starts[i] / 60.0, f64::from);
                pieces.push(Piece { rows: vec![row], ways: vec![None], at });
            }
        }
        joins = asked_at.is_none();
    }
    for entry in &doc.crate_tracks {
        if let Some(anchor) = entry.anchor {
            if !doc.tracks.iter().any(|row| row.id == entry.track) {
                let row = SetTrack { id: entry.track, mine: true, open: false, asked_at: Some(anchor) };
                pieces.push(Piece { rows: vec![row], ways: vec![None], at: f64::from(anchor) });
            }
        }
    }
    pieces.sort_by(|a, b| a.at.total_cmp(&b.at));
    pieces
}

/// The night as it is drafted, row by row, and what it drafts from.
struct Drafter<'a> {
    mix: &'a Mix,
    energy: &'a dyn Fn(i64) -> Option<f32>,
    curve: &'a Curve,
    /// The slot's length.
    minutes: f64,
    /// Every track's styles, none where the night keeps to none.
    styles: Option<&'a HashMap<i64, Mask>>,
    /// The night's parts by style, none where it keeps to none.
    night: Vec<Block>,
    /// What stretches are filled from.
    pool: Vec<i64>,
    /// The tracks the last draft chose and nobody kept.
    stale: HashSet<i64>,
    loose: &'a [i64],
    crate_only: bool,
    /// How Stelly's picks lean towards the vibe, none when they don't.
    lean: Option<Lean<'a>>,
    /// Every track in the night or kept for it.
    used: HashSet<i64>,
    cancel: &'a AtomicBool,
    progress: &'a dyn Fn(f32),
    /// The progress last told, none before the first.
    told: std::cell::Cell<Option<f32>>,
    /// The pool's sound scale, measured when first wanted.
    scale: OnceCell<SoundScale>,
    /// See `band_sound`.
    band_scales: &'a BandScales,
    /// `pool_sign` of `pool`.
    pool_sign: u64,
    /// See `Kept`.
    pairs: Option<std::sync::Arc<PairCache>>,
    /// See `Asked`.
    artists: Option<&'a HashMap<i64, i64>>,
    welcome: HashSet<i64>,
    /// When each kept track is to play, in minutes, and whose it is.
    ahead: Vec<(f64, i64)>,
    rows: Vec<SetTrack>,
    /// Minutes into the slot each row's own second 0 is.
    starts: Vec<f64>,
    /// The way into each row, none into the first or after a cut.
    ways: Vec<Option<MixWay>>,
    lengths: Vec<Option<f64>>,
    /// Seconds into the slot of the last row's own second 0.
    clock: f64,
}

impl Drafter<'_> {
    fn check(&self) -> Result<(), Drafted> {
        check(self.cancel)
    }

    /// Tells `progress` how much of the slot is planned, when it is more
    /// than it was told last: a run tried and taken back is not.
    fn tell(&self) {
        let done = (self.clock / (self.minutes * 60.0).max(1.0)).clamp(0.0, 0.99) as f32;
        if self.told.get().is_none_or(|told| done > told) {
            self.told.set(Some(done));
            (self.progress)(done);
        }
    }

    fn length(&self, id: i64) -> Option<f64> {
        self.mix.track(id).map(|track| track.analysis.seconds)
    }

    fn curve_at(&self, minute: f64) -> f32 {
        self.curve.at((minute / self.minutes.max(1.0)).clamp(0.0, 1.0) as f32)
    }

    fn tempo_of(&self, id: i64) -> Option<f64> {
        self.mix.track(id)?.bpm()
    }

    /// A row the draft puts in: from the crate is the person's.
    fn row(&self, id: i64) -> SetTrack {
        SetTrack { id, mine: self.loose.contains(&id), open: true, asked_at: None }
    }

    /// Whether `id` is another edit of a song already in the night.
    fn clashes(&self, id: i64) -> bool {
        let Some(track) = self.mix.track(id) else { return false };
        self.used.iter().filter_map(|&other| self.mix.track(other)).any(|other| same_song(track, other) || same_recording(track, other))
    }

    /// The styles of the night at `minute`, all of them where it keeps to
    /// none; and with those of the block next to it near where they meet.
    fn styles_at(&self, minute: f64) -> (Mask, Mask) {
        let at = |minute: f64| self.night.iter().find(|block| minute < block.until).map_or(Mask::MAX, |block| block.styles);
        (at(minute), at(minute - CROSSING) | at(minute) | at(minute + CROSSING))
    }

    /// Whether `id` is of one of `styles`: any track is, of all of them.
    fn is_of(&self, id: i64, styles: Mask) -> bool {
        styles == Mask::MAX || self.styles.is_none_or(|of| of.get(&id).is_some_and(|its| its & styles != 0))
    }

    /// `minutes` on from minute `now`, or up to where the next block starts,
    /// so what plays there is of one block.
    fn within_block(&self, now: f64, minutes: f64) -> f64 {
        let ends = self.night.iter().map(|block| block.until - now).find(|&left| left > TO_CROSSING);
        ends.map_or(minutes, |left| minutes.min(left))
    }

    /// Of `minutes` to choose from, those in a part of the night of `id`'s
    /// style; all of them for one of none of the night's.
    fn in_style(&self, id: i64, minutes: &[f64]) -> Vec<f64> {
        let of: Vec<f64> = minutes.iter().copied().filter(|&minute| self.is_of(id, self.styles_at(minute).0)).collect();
        if of.is_empty() { minutes.to_vec() } else { of }
    }

    fn artist(&self, id: i64) -> Option<i64> {
        self.artists?.get(&id).copied()
    }

    /// The artists who have their share of the night around `minute`, see
    /// `crowding`: Stelly's picks so far, and the kept ones on both sides.
    fn crowded(&self, minute: f64) -> HashSet<i64> {
        let picked = self.rows.iter().zip(&self.starts).filter(|(row, _)| row.open && !row.mine);
        let picked = picked.filter_map(|(row, start)| Some((*start, self.artist(row.id)?)));
        crowding(picked.chain(self.ahead.iter().copied()), minute, &self.welcome)
    }

    /// The first artist `plan`, going on from the last row, has too much of,
    /// and those of his tracks in it that may stay. `to`, the one it goes
    /// to, is kept, whoever's it is.
    fn too_many(&self, plan: &MixPlan, to: Option<i64>) -> Option<(i64, HashSet<i64>)> {
        self.artists?;
        let mut playing: Vec<(f64, i64)> = self.rows.iter().zip(&self.starts).filter(|(row, _)| row.open && !row.mine).filter_map(|(row, start)| Some((*start, self.artist(row.id)?))).collect();
        playing.extend(&self.ahead);
        let mut at = self.clock / 60.0;
        for (k, (&id, way)) in plan.tracks.iter().skip(1).zip(&plan.ways).enumerate() {
            at += advance(way) / 60.0;
            let Some(artist) = self.artist(id).filter(|_| Some(id) != to && self.pool.contains(&id)) else { continue };
            if crowding(playing.iter().copied(), at, &self.welcome).contains(&artist) {
                let stay = plan.tracks[1..=k].iter().copied().filter(|&id| self.artist(id) == Some(artist)).collect();
                return Some((artist, stay));
            }
            playing.push((at, artist));
        }
        None
    }

    /// Minutes a track has played for in the night so far, `MINUTES_A_TRACK`
    /// until a few have.
    fn per_track(&self) -> f64 {
        let played: Vec<f64> = self.ways.iter().flatten().map(advance).collect();
        if played.len() < 3 {
            return MINUTES_A_TRACK;
        }
        (played.iter().sum::<f64>() / played.len() as f64 / 60.0).clamp(1.5, 8.0)
    }

    /// `in_band` from the pool tracks within reach of `tempo`, the tempo of
    /// the stretch it is part of, `from`'s when none, its band the curve's
    /// at `centre`: first without the last draft's tracks, then, where
    /// nothing else mixes, with them.
    fn bridge(&self, from: i64, to: Option<i64>, minutes: f64, centre: f64, tempo: Option<f64>) -> Result<Option<MixPlan>, Drafted> {
        let tempo = tempo.or_else(|| self.tempo_of(from));
        let pool: Vec<i64> = match tempo {
            Some(tempo) => self.pool.iter().copied().filter(|&id| self.tempo_of(id).is_some_and(|bpm| reaches(tempo, bpm))).collect(),
            None => self.pool.clone(),
        };
        // Whoever has his share by the time it starts has it in all of it.
        let crowded = self.crowded(self.clock / 60.0);
        let pool: Vec<i64> = pool.into_iter().filter(|&id| self.artist(id).is_none_or(|artist| !crowded.contains(&artist))).collect();
        let avoid: Vec<i64> = self.used.iter().copied().collect();
        let (styles, crossing) = self.styles_at(centre);
        let centre = self.curve_at(centre);
        let vibe_like = |id: i64| self.lean.as_ref().map_or(bridges::LIKE_FLOOR, |lean| like_of(lean.of(id), lean.strength));
        let like: Option<&dyn Fn(i64) -> f64> = if self.lean.is_some() { Some(&vibe_like) } else { None };
        let plan = |pool: &[i64], fresh: bool, styles: Mask| {
            let band = band(self.energy, pool, centre, &self.used);
            let sound = self.band_sound(pool, band, tempo, fresh, styles);
            let mut pool = pool.to_vec();
            let mut before = None;
            loop {
                let found = in_band(self.mix, self.energy, &pool, from, to, minutes, band, &avoid, like, self.per_track(), Some(sound), tempo, self.pairs.as_ref(), self.cancel)?;
                // Too much of one artist within it: again with no more of his
                // than may be there, unless nothing else mixes.
                let Some((artist, stay)) = found.as_ref().and_then(|plan| self.too_many(plan, to)) else { return Ok(found.or(before)) };
                before = found;
                pool.retain(|id| self.artist(*id) != Some(artist) || stay.contains(id));
            }
        };
        // Of the block's styles, then, near where it meets another, of both.
        for styles in [Some(styles), (crossing != styles).then_some(crossing)].into_iter().flatten() {
            let pool: Vec<i64> = pool.iter().copied().filter(|&id| self.is_of(id, styles)).collect();
            if !self.stale.is_empty() {
                let fresh: Vec<i64> = pool.iter().copied().filter(|id| !self.stale.contains(id)).collect();
                if let Some(found) = plan(&fresh, true, styles)? {
                    return Ok(Some(found));
                }
            }
            if let Some(found) = plan(&pool, false, styles)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// The pool track not yet used, nor another edit of one, nearest the
    /// curve at `minute` in energy that a run can start from: one within
    /// reach of `toward` first, then one the last draft did not choose, then
    /// one within `BAND`, where the vibe leans; of the night's styles there
    /// before any of that.
    fn fresh(&self, minute: f64, toward: Option<f64>) -> Option<i64> {
        let at = self.curve_at(minute);
        // Of the block that goes on from there, not of one just ending: a
        // cut into that would be followed by another.
        let (styles, _) = self.styles_at(minute + TO_CROSSING);
        let crowded = self.crowded(minute);
        let mut candidates: Vec<([bool; 4], f32, i64)> = self
            .pool
            .iter()
            .copied()
            .filter(|id| !self.used.contains(id) && self.artist(*id).is_none_or(|artist| !crowded.contains(&artist)))
            .filter_map(|id| {
                let track = self.mix.track(id).filter(|track| set::steady(track))?;
                let bpm = track.bpm()?;
                let off = ((self.energy)(id)? - at).abs();
                // Only within the band: the vibe never pulls a pick further off the curve.
                let leaned = match &self.lean {
                    Some(lean) if off <= BAND => leaned_off(off, lean.of(id), lean.strength),
                    _ => off,
                };
                Some(([!self.is_of(id, styles), !toward.is_none_or(|tempo| reaches(tempo, bpm)), self.stale.contains(&id), off > BAND], leaned, id))
            })
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        candidates.into_iter().map(|(_, _, id)| id).find(|&id| !self.clashes(id))
    }

    /// Cuts to a fresh track nearest the curve at `minute`, one within
    /// reach of `toward` first; false when the pool has none left.
    fn restart(&mut self, minute: f64, toward: Option<f64>) -> bool {
        match self.fresh(minute, toward) {
            Some(id) => {
                let row = self.row(id);
                self.push(row, None);
                true
            }
            None => false,
        }
    }

    /// The pool's sound scale.
    /// The scale of the band's tracks at this tempo, measured the first time
    /// that band comes up and kept for the rest of the night: each stretch
    /// measuring its own was two thirds of a draft, and the stretches next
    /// to each other mostly share one. Keyed to a twentieth of energy and
    /// four beats a minute, near enough that the scale does not move, and to
    /// whether the pool leaves out the last draft's tracks.
    fn band_sound(&self, pool: &[i64], band: (f32, f32), tempo: Option<f64>, fresh: bool, styles: Mask) -> SoundScale {
        let key = (
            (band.0 * 20.0).round() as i32,
            (band.1 * 20.0).round() as i32,
            tempo.map_or(-1, |bpm| (bpm / 4.0).round() as i32),
            fresh,
            styles,
            self.pool_sign,
        );
        if let Some(found) = self.band_scales.get(self.mix.len(), &key) {
            return found;
        }
        let tracks: Vec<&Track> = pool
            .iter()
            .filter(|&&id| (self.energy)(id).is_some_and(|e| e >= band.0 && e <= band.1))
            .filter_map(|&id| self.mix.track(id))
            .collect();
        let measured = SoundScale::of(&tracks);
        self.band_scales.keep(self.mix.len(), key, measured);
        measured
    }

    fn sound(&self) -> SoundScale {
        *self.scale.get_or_init(|| {
            let tracks: Vec<&Track> = self.pool.iter().filter_map(|&id| self.mix.track(id)).collect();
            SoundScale::of(&tracks)
        })
    }

    /// The tempo the run the last row is in plays at, its first row's: every
    /// track of a run is rendered at it.
    fn run_tempo(&self) -> Option<f64> {
        self.run_first().and_then(|first| self.tempo_of(first))
    }

    /// The first row of the run the last row is in, back while a way leads
    /// into each.
    fn run_first(&self) -> Option<i64> {
        let mut at = self.rows.len().checked_sub(1)?;
        while at > 0 && self.ways[at].is_some() {
            at -= 1;
        }
        Some(self.rows[at].id)
    }

    /// The best way from the last row into `to`, at the tempo of the run
    /// the last row is in; none when they don't mix.
    fn way_into(&self, to: i64) -> Option<MixWay> {
        let from = self.rows.last()?.id;
        let tempo = self.run_first().filter(|&first| first != from).and_then(|first| self.tempo_of(first));
        bridges::ways(self.mix, self.sound(), from, to, tempo, None, false, 1).ok()?.into_iter().next()
    }

    /// Whether a way into `track`, or one out of it, exists from or to a
    /// pool track at its tempo: a crate track with neither doesn't fit.
    fn fits(&self, track: i64) -> bool {
        let Some(crated) = self.mix.track(track) else { return false };
        let Some(bpm) = crated.bpm() else { return false };
        let others: Vec<&Track> = self
            .pool
            .iter()
            .filter(|&&id| id != track && self.tempo_of(id).is_some_and(|other| reaches(bpm, other)))
            .filter_map(|&id| self.mix.track(id))
            .collect();
        let sound = self.sound();
        let max_stretch = SET_STRETCH / 100.0;
        let good = |found: Vec<transitions::Transition>| found.first().is_some_and(|step| step.score >= set::MIN_TRANSITION);
        let out = transitions::Options { max_stretch, tempo: Some(bpm), sound, ..Default::default() };
        if good(transitions::from(crated, &others, &out)) {
            return true;
        }
        let into = transitions::Options { max_stretch, tempo: None, sound, ..Default::default() };
        others.iter().any(|other| good(transitions::from(other, std::slice::from_ref(&crated), &into)))
    }

    /// Puts a few tracks of each source in the night as it is, spread over it:
    /// the night cut in as many stretches as are asked for, in each a track in
    /// the place of one of Stelly's picks, mixing in from the one before and
    /// out into the one after at the tempo they play at. The place nearest the
    /// middle of its stretch among the smooth ones, then among the ok. What
    /// fits nowhere stays out: brought in at a tempo of its own it is cut into
    /// and out of, and was most of what was risky in a night. How many of each
    /// went in.
    fn place_sources(&mut self, sources: &[(u8, Vec<i64>)]) -> Result<Vec<usize>, Drafted> {
        let mut placed: HashSet<i64> = HashSet::new();
        let mut counts = Vec::with_capacity(sources.len());
        for (count, ids) in sources {
            let candidates: Vec<i64> = ids
                .iter()
                .copied()
                .filter(|&id| self.mix.track(id).is_some_and(|track| set::steady(track) && track.bpm().is_some() && track.analysis.seconds <= LONGEST_PICK))
                .filter(|&id| (self.energy)(id).is_some())
                .collect();
            let mut went = 0;
            for stretch in 0..*count {
                self.check()?;
                let each = self.minutes / f64::from(*count);
                let aim = each * (f64::from(stretch) + 0.5);
                let spot = self.source_spot(&candidates, &placed, aim, each / 2.0).or_else(|| self.source_spot(&candidates, &placed, aim, f64::INFINITY));
                let spot = match spot {
                    Some(found) => Some(found),
                    None => self.source_among(&candidates, &placed, aim)?,
                };
                let Some(Spot { at, until, track, tracks, ways }) = spot else { break };
                let mut ways: Vec<Option<MixWay>> = ways.into_iter().map(Some).collect();
                if ways.len() > tracks.len() {
                    self.ways[until] = ways.pop().flatten();
                }
                for gone in &self.rows[at..until] {
                    self.used.remove(&gone.id);
                }
                self.used.extend(&tracks);
                let rows: Vec<SetTrack> = tracks.iter().map(|&id| self.row(id)).collect();
                let lengths: Vec<Option<f64>> = tracks.iter().map(|&id| self.length(id)).collect();
                self.ways.splice(at..until, ways);
                self.rows.splice(at..until, rows);
                self.lengths.splice(at..until, lengths);
                placed.insert(track);
                self.count_again(&placed);
                went += 1;
            }
            counts.push(went);
        }
        Ok(counts)
    }

    /// Whether row `at` is Stelly's to change, mixed into, and none of the
    /// sources' `placed`.
    fn may_change(&self, at: usize, placed: &HashSet<i64>) -> bool {
        at > 0 && at < self.rows.len() && self.ways[at].is_some() && self.is_stellys(at, placed)
    }

    /// Whether row `at` is Stelly's own pick: not the person's, not asked for.
    fn is_stellys(&self, at: usize, placed: &HashSet<i64>) -> bool {
        let row = &self.rows[at];
        row.open && !row.mine && row.asked_at.is_none() && !placed.contains(&row.id)
    }

    /// The tempo the run row `at` is in plays at.
    fn tempo_at(&self, at: usize) -> Option<f64> {
        let first = (0..=at).rev().find(|&row| self.ways[row].is_none()).unwrap_or(0);
        self.tempo_of(self.rows[first].id)
    }

    /// Those of `candidates` not in the night, the nearest the curve in energy
    /// at minute `aim` first.
    fn nearest(&self, candidates: &[i64], aim: f64, most: usize) -> Vec<i64> {
        let off = |id: i64| ((self.energy)(id).unwrap_or(0.5) - self.curve_at(aim)).abs();
        let mut nearest: Vec<i64> = candidates.iter().copied().filter(|id| !self.used.contains(id) && !self.clashes(*id)).collect();
        nearest.sort_by(|&a, &b| off(a).total_cmp(&off(b)).then(a.cmp(&b)));
        nearest.truncate(most);
        nearest
    }

    /// A place for one of `candidates` near minute `aim` where none goes in the
    /// place of one track: a few others lead there from one row and back into
    /// another, in the place of those between, about as many.
    fn source_among(&self, candidates: &[i64], placed: &HashSet<i64>, aim: f64) -> Result<Option<Spot>, Drafted> {
        let near = self.starts.iter().rposition(|&start| start <= aim).unwrap_or(0);
        let Some(tempo) = self.tempo_at(near) else { return Ok(None) };
        let rows = near.saturating_sub(SOURCE_ROWS)..(near + SOURCE_ROWS + 1).min(self.rows.len());
        let nearest = self.nearest(candidates, aim, SOURCE_TRIED);
        for &track in nearest.iter().filter(|&&id| self.tempo_of(id).is_some_and(|bpm| reaches(tempo, bpm))).take(SOURCE_LED) {
            // The fewest that lead there from each row, and back into each.
            let mut there = Vec::new();
            for row in rows.clone() {
                self.check()?;
                there.extend((0..=SOURCE_AROUND).find_map(|between| self.leading(self.rows[row].id, track, between, self.starts[row], tempo, &[])).map(|plan| (row, plan)));
            }
            let mut best: Option<(usize, Spot)> = None;
            for back_at in rows.clone() {
                self.check()?;
                // What is between goes, all of it Stelly's, in one run.
                let goes = |row: usize| back_at > row + 1 && (row + 1..back_at).all(|row| self.may_change(row, placed)) && self.ways[back_at].is_some();
                for (row, there) in there.iter().filter(|(row, _)| goes(*row)) {
                    let not = &there.tracks[1..];
                    let Some(back) = (0..=SOURCE_AROUND).find_map(|between| self.leading(track, self.rows[back_at].id, between, self.starts[back_at], tempo, not)) else { continue };
                    let tracks: Vec<i64> = there.tracks[1..].iter().chain(&back.tracks[1..back.tracks.len() - 1]).copied().collect();
                    let off = tracks.len().abs_diff(back_at - row - 1);
                    if best.as_ref().is_none_or(|(held, _)| off < *held) {
                        best = Some((off, Spot { at: row + 1, until: back_at, track, tracks, ways: there.ways.iter().chain(&back.ways).cloned().collect() }));
                    }
                }
            }
            if let Some((_, spot)) = best {
                return Ok(Some(spot));
            }
        }
        Ok(None)
    }

    /// The pool's tracks that suit minute `at` of a run at `tempo`, and the
    /// scale the night is weighed by there, see `bridge`.
    fn suiting(&self, at: f64, tempo: f64) -> (Vec<i64>, SoundScale) {
        let (styles, _) = self.styles_at(at);
        let pool: Vec<i64> = self.pool.iter().copied().filter(|&id| self.tempo_of(id).is_some_and(|bpm| reaches(tempo, bpm)) && self.is_of(id, styles)).collect();
        let band = band(self.energy, &pool, self.curve_at(at), &self.used);
        let sound = self.band_sound(&pool, band, Some(tempo), false, styles);
        let crowded = self.crowded(at);
        let suits = |id: &i64| (self.energy)(*id).is_some_and(|e| e >= band.0 && e <= band.1) && !self.used.contains(id) && self.artist(*id).is_none_or(|artist| !crowded.contains(&artist));
        (pool.into_iter().filter(suits).collect(), sound)
    }

    /// `from` into `to` through `between` of the pool's tracks that suit minute
    /// `at`, none of `not`, every transition at least ok at `tempo`.
    fn leading(&self, from: i64, to: i64, between: usize, at: f64, tempo: f64, not: &[i64]) -> Option<MixPlan> {
        let (mut among, sound) = self.suiting(at, tempo);
        among.retain(|id| !not.contains(id));
        if between > 0 {
            among.retain(|id| !self.clashes(*id));
        }
        bridges::chain(self.mix, sound, from, to, &among, between, tempo)
    }

    /// The best place for one of `candidates` within `reach` minutes of `aim`,
    /// in that of one track, see `place_sources`.
    fn source_spot(&self, candidates: &[i64], placed: &HashSet<i64>, aim: f64, reach: f64) -> Option<Spot> {
        let nearest = self.nearest(candidates, aim, SOURCE_TRIED);
        let off = |id: i64, minute: f64| ((self.energy)(id).unwrap_or(0.5) - self.curve_at(minute)).abs();
        let mut rows: Vec<usize> = (1..self.rows.len()).filter(|&at| self.may_change(at, placed) && (self.starts[at] - aim).abs() <= reach).collect();
        rows.sort_by(|&a, &b| (self.starts[a] - aim).abs().total_cmp(&(self.starts[b] - aim).abs()));
        let mut ok = None;
        for at in rows {
            let Some(tempo) = self.tempo_at(at) else { continue };
            let (_, sound) = self.suiting(self.starts[at], tempo);
            let after = self.rows.get(at + 1).filter(|_| self.ways[at + 1].is_some()).map(|row| row.id);
            let best = nearest
                .iter()
                .filter(|&&id| self.tempo_of(id).is_some_and(|bpm| reaches(tempo, bpm)) && off(id, self.starts[at]) <= BAND_MOST)
                .filter_map(|&id| {
                    let way = |from: i64, to: i64| bridges::ways(self.mix, sound, from, to, Some(tempo), None, false, 1).ok()?.into_iter().next().filter(|way| way.score >= OK_FROM);
                    let into = way(self.rows[at - 1].id, id)?;
                    let out = match after {
                        Some(after) => Some(way(id, after)?),
                        None => None,
                    };
                    let worst = into.score.min(out.as_ref().map_or(1.0, |out| out.score));
                    Some((worst, Spot { at, until: at + 1, track: id, tracks: vec![id], ways: std::iter::once(into).chain(out).collect() }))
                })
                .max_by(|a, b| a.0.total_cmp(&b.0));
            match best {
                Some((worst, found)) if worst >= SMOOTH_FROM => return Some(found),
                Some((_, found)) => ok = ok.or(Some(found)),
                None => {}
            }
        }
        ok
    }

    /// When each row starts, counted again after one was changed; the night
    /// cut back to the first to start past its end, or to the last that is not
    /// Stelly's to take out.
    fn count_again(&mut self, placed: &HashSet<i64>) {
        let mut clock = 0.0;
        self.starts.resize(self.rows.len(), 0.0);
        for row in 0..self.rows.len() {
            if row > 0 {
                clock += self.ways[row].as_ref().map_or(self.lengths[row - 1].unwrap_or(UNKNOWN_LENGTH), advance);
            }
            self.starts[row] = clock / 60.0;
        }
        self.clock = clock;
        while self.rows.len() > 2 && self.starts[self.rows.len() - 2] >= self.minutes && self.is_stellys(self.rows.len() - 1, placed) {
            let rows = self.rows.len() - 1;
            self.back_to(rows, self.starts[rows - 1] * 60.0);
        }
    }

    /// Where each loose crate track that fits goes: the minute the curve's
    /// energy is nearest its own, at least `CRATE_SPACING` from the pieces
    /// and the other crate tracks where the slot has room, the roomiest of
    /// two as near. Taken by energy, so the crate's order makes no
    /// difference.
    fn spots(&self, tracks: &[i64], pieces: &[Piece]) -> Result<Vec<(i64, f64)>, Drafted> {
        let mut order: Vec<(f32, i64)> = tracks.iter().map(|&id| ((self.energy)(id).unwrap_or(-1.0), id)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut taken: Vec<f64> = pieces.iter().map(|piece| piece.at).collect();
        let minutes: Vec<f64> = (OPENS_BY as i64 + 1..=(self.minutes - 4.0) as i64).map(|m| m as f64).collect();
        let mut spots = Vec::new();
        for (energy, track) in order {
            self.check()?;
            if minutes.is_empty() || !self.fits(track) {
                continue;
            }
            let off = |m: f64| if energy < 0.0 { 0 } else { ((self.curve_at(m) - energy).abs() * 100.0).round() as i64 };
            let room = |m: f64| taken.iter().map(|t| (t - m).abs()).fold(f64::INFINITY, f64::min);
            let minutes = self.in_style(track, &minutes);
            let spaced: Vec<f64> = minutes.iter().copied().filter(|&m| room(m) >= CRATE_SPACING).collect();
            let among = if spaced.is_empty() { &minutes } else { &spaced };
            let at = among.iter().copied().min_by(|&a, &b| off(a).cmp(&off(b)).then(room(b).total_cmp(&room(a)))).expect("minutes to choose from");
            taken.push(at);
            spots.push((track, at));
        }
        Ok(spots)
    }

    /// Adds a row after the last, the way into it, if any, setting when it
    /// starts.
    fn push(&mut self, row: SetTrack, way: Option<MixWay>) {
        if let Some(&last) = self.lengths.last() {
            self.clock += way.as_ref().map_or(last.unwrap_or(UNKNOWN_LENGTH), advance);
        }
        self.used.insert(row.id);
        self.starts.push(self.clock / 60.0);
        self.lengths.push(self.length(row.id));
        self.rows.push(row);
        self.ways.push(way);
    }

    /// Adds a planned run's tracks after its first, which is the last row:
    /// all of them, or with `to_last` all but its last, giving back the way
    /// into that one for whoever adds it.
    fn take(&mut self, plan: MixPlan, to_last: bool) -> Option<MixWay> {
        let mut steps: Vec<(i64, MixWay)> = plan.tracks.into_iter().skip(1).zip(plan.ways).collect();
        let last = if to_last { steps.pop().map(|(_, way)| way) } else { None };
        for (id, way) in steps {
            let row = self.row(id);
            self.push(row, Some(way));
        }
        last
    }

    /// Seconds into the slot the last row is first heard.
    fn heard(&self) -> f64 {
        self.clock + self.ways.last().and_then(|way| way.as_ref()).map_or(0.0, |way| way.into_at.0)
    }

    /// Seconds into the slot the last row ends, played whole.
    fn ends(&self) -> f64 {
        self.clock + self.lengths.last().copied().flatten().unwrap_or(UNKNOWN_LENGTH)
    }

    /// A run on from the last row, cut back where its last track ends
    /// nearest `until`, for a cut into what is asked for there, with the
    /// second it ends; no run, and the last row's end, when going on lands
    /// no nearer.
    fn walk(&self, from: i64, until: f64, tempo: Option<f64>) -> Result<(Option<MixPlan>, f64), Drafted> {
        let now = self.clock / 60.0;
        let target = until * 60.0;
        let mut best = (None, self.ends());
        if best.1 >= target {
            return Ok(best);
        }
        let left = until - now;
        let Some(plan) = self.bridge(from, None, left * OVERSHOOT, now + left / 2.0, tempo)? else {
            return Ok(best);
        };
        let mut zero = self.clock;
        let mut keep = 1;
        for (k, way) in plan.ways.iter().enumerate() {
            zero += advance(way);
            let end = zero + self.length(plan.tracks[k + 1]).unwrap_or(UNKNOWN_LENGTH);
            if (end - target).abs() < (best.1 - target).abs() {
                best.1 = end;
                keep = k + 2;
            }
        }
        if keep > 1 {
            best.0 = Some(plan.first(keep));
        }
        Ok(best)
    }

    /// Fills the night from its last row towards `to`, asked for at minute
    /// `until`, giving back the way into it, none for a cut. A long stretch
    /// goes a chunk at a time; with `HAND_OVER_MINUTES` left, the last step
    /// is a bridge into `to` or a run on and a cut into it, whichever lands
    /// it nearer its time, a way winning a near thing and any within
    /// `NEAR_ENOUGH`. A cut that would come
    /// early walks on from a fresh track instead, so `to` keeps its time;
    /// with the crate alone, it stays one cut, the crate never padded.
    ///
    /// With no `to`, fills the night until a track starts at or past
    /// `until`, or nothing mixes on: with the crate alone the set then stops
    /// short, else it cuts to the pool track nearest the curve and goes on.
    fn stretch(&mut self, to: Option<i64>, until: f64) -> Result<Option<MixWay>, Drafted> {
        let mut tempo = self.run_tempo();
        let toward = to.and_then(|to| self.tempo_of(to));
        loop {
            self.check()?;
            self.tell();
            let Some(from) = self.rows.last().map(|row| row.id) else {
                return Ok(None);
            };
            let now = self.clock / 60.0;
            let left = until - now;
            let Some(to) = to else {
                if self.heard() >= until * 60.0 {
                    return Ok(None);
                }
                let ends = left <= ONE_GO_MINUTES;
                let whole = if ends { left * OVERSHOOT } else { CHUNK_MINUTES };
                let chunk = self.within_block(now, whole);
                let ends = ends && chunk >= whole;
                match self.bridge(from, None, chunk, now + chunk / 2.0, tempo)? {
                    Some(plan) => {
                        let plan = if ends { ended(plan, left * 60.0) } else { plan };
                        self.take(plan, false);
                    }
                    None if self.crate_only => return Ok(None),
                    None if self.restart(now, None) => tempo = self.run_tempo(),
                    None => return Ok(None),
                }
                continue;
            };
            // Up to where the next block starts first, unless `to` is near it.
            let chunk = self.within_block(now, CHUNK_MINUTES.max(left - CHUNK_MINUTES));
            let crosses = chunk < left - CHUNK_MINUTES;
            if left > HAND_OVER_MINUTES || crosses {
                let chunk = chunk.min(CHUNK_MINUTES);
                match self.bridge(from, None, chunk, now + chunk / 2.0, tempo)? {
                    Some(plan) => {
                        self.take(plan, false);
                    }
                    // With the crate alone the stretch is one cut, never padded.
                    None if !self.crate_only && self.restart(now, toward) => tempo = self.run_tempo(),
                    None => return Ok(None),
                }
                continue;
            }
            let target = until * 60.0;
            let bridged = self.bridge(from, Some(to), left, now + left.max(0.0) / 2.0, tempo)?;
            let miss = bridged.as_ref().map(|plan| (self.clock + arrival(plan) - target).abs());
            if let (Some(plan), Some(miss)) = (&bridged, miss) {
                if miss <= NEAR_ENOUGH {
                    return Ok(self.take(plan.clone(), true));
                }
            }
            // No run lands it: a track that mixes into it, reached on time.
            if let Some(way) = self.through(from, to, until, tempo, false)? {
                return Ok(Some(way));
            }
            let (walk, end) = self.walk(from, until, tempo)?;
            if let (Some(plan), Some(miss)) = (bridged, miss) {
                if miss <= (end - target).abs() + PREFER_WAY {
                    return Ok(self.take(plan, true));
                }
            }
            // Or one that mixes into it after a cut of its own, so the cut
            // falls on a track the draft chose, not on the person's.
            if let Some(way) = self.through(from, to, until, tempo, true)? {
                return Ok(Some(way));
            }
            let walked = walk.is_some();
            if let Some(walk) = walk {
                self.take(walk, false);
            }
            if end >= target - EARLY {
                return Ok(None);
            }
            // Nothing lands it yet: from where the walk got to, or a fresh
            // track, the stretch goes on.
            if !walked {
                if self.crate_only || !self.restart(now, toward) {
                    return Ok(None);
                }
                tempo = self.run_tempo();
            }
        }
    }

    /// The pool tracks not used, nor another edit of one, within the band
    /// of the curve at minute `until`, that mix into `to` at their own
    /// tempo at least ok, with that way: the tracks a stretch may arrive at
    /// `to` through. The last draft's tracks come last, as they are used
    /// only where nothing else mixes; among the rest, the best way in first,
    /// leaned by the vibe.
    fn ways_into_kept(&self, to: i64, until: f64) -> Vec<(i64, MixWay)> {
        let (styles, _) = self.styles_at(until - CROSSING);
        let crowded = self.crowded(until);
        let pool: Vec<i64> = self.pool.iter().copied().filter(|&id| self.is_of(id, styles) && self.artist(id).is_none_or(|artist| !crowded.contains(&artist))).collect();
        let band = band(self.energy, &pool, self.curve_at(until), &self.used);
        let found: Vec<(i64, MixWay)> = pool
            .iter()
            .copied()
            .filter(|id| !self.used.contains(id) && (self.energy)(*id).is_some_and(|e| e >= band.0 && e <= band.1))
            .filter_map(|id| {
                let way = bridges::ways(self.mix, self.sound(), id, to, None, None, false, 1).ok()?.into_iter().next()?;
                Some((id, way))
            })
            .collect();
        let mut found = rank_ways_in(found, &self.stale, self.lean.as_ref());
        found.retain(|(id, _)| !self.clashes(*id));
        found.truncate(THROUGH);
        found
    }

    /// Arrives at `to`, asked for at minute `until`, through a track that
    /// mixes into it, giving back the way into `to`: by a run into that
    /// track landing it near its time, or with `cutting`, by a walk on and
    /// a cut into it, neither early nor late by more than a cut into `to`
    /// would be. None, and the night as it was, when none of them does.
    fn through(&mut self, from: i64, to: i64, until: f64, tempo: Option<f64>, cutting: bool) -> Result<Option<MixWay>, Drafted> {
        let target = until * 60.0;
        for (via, way) in self.ways_into_kept(to, until) {
            self.check()?;
            // `via` starts so that `to` takes over on time.
            let start = target - (way.out_at.0 + way.out_at.1) / 2.0;
            if start <= self.clock {
                continue;
            }
            let (rows, clock) = (self.rows.len(), self.clock);
            self.used.insert(via);
            let arrived = if cutting {
                let (walk, end) = self.walk(from, start / 60.0, tempo)?;
                let on_time = end >= start - EARLY && end <= start + NEAR_ENOUGH;
                if on_time {
                    if let Some(walk) = walk {
                        self.take(walk, false);
                    }
                    let row = self.row(via);
                    self.push(row, None);
                }
                on_time
            } else {
                let minutes = (start - self.clock) / 60.0;
                match self.bridge(from, Some(via), minutes, self.clock / 60.0 + minutes / 2.0, tempo)? {
                    Some(plan) if (self.clock + arrival(&plan) - start).abs() <= NEAR_ENOUGH => {
                        self.take(plan, false);
                        true
                    }
                    _ => false,
                }
            };
            // At the tempo of the run it is in, the way into `to` may differ,
            // and is taken only if it is still at least ok.
            if let Some(way) = arrived.then(|| self.way_into(to)).flatten().filter(|way| way.score >= OK_FROM) {
                return Ok(Some(way));
            }
            self.back_to(rows, clock);
            self.used.remove(&via);
        }
        Ok(None)
    }

    /// The night as it was at `rows` rows, the last's second 0 at `clock`.
    fn back_to(&mut self, rows: usize, clock: f64) {
        for row in self.rows.drain(rows..) {
            self.used.remove(&row.id);
        }
        self.starts.truncate(rows);
        self.ways.truncate(rows);
        self.lengths.truncate(rows);
        self.clock = clock;
    }

    /// The set the night makes of `doc`.
    fn into_doc(self, doc: &SetDoc) -> SetDoc {
        let end = self.ends();
        let short = ((self.minutes * 60.0 - end) / 60.0).round();
        let doesnt_fit = self.loose.iter().copied().filter(|id| !self.rows.iter().any(|row| row.id == *id) && !self.fits(*id)).collect();
        let heard = self.heard();
        let ways: Vec<MixWay> = self.ways.into_iter().flatten().collect();
        let mean_score = if ways.is_empty() { 0.0 } else { ways.iter().map(|way| way.score).sum::<f64>() / ways.len() as f64 };
        let mut drafted = SetDoc {
            doesnt_fit,
            short_by: (!self.rows.is_empty() && short >= 1.0).then_some(short as u32),
            plan: MixPlan { tracks: self.rows.iter().map(|row| row.id).collect(), ways, seconds: heard, mean_score },
            lengths: self.lengths,
            tracks: self.rows,
            seams: Vec::new(),
            built_curve: doc.curve.clone(),
            built_vibe: doc.vibe.clone(),
            built_styles: doc.styles.clone(),
            ..doc.clone()
        };
        let mix = self.mix;
        split_runs_at(&mut drafted, Some(&|id| mix.track(id).and_then(|track| track.bpm())));
        drafted.tidy();
        drafted
    }
}

/// `plan` cut back to end on its first transition at or past `seconds`
/// after its first track starts, as `sets::starts` counts them.
fn ended(mut plan: MixPlan, seconds: f64) -> MixPlan {
    let mut start = 0.0;
    for (k, way) in plan.ways.iter().enumerate() {
        if start + way.out_at.0 >= seconds {
            return plan.first(k + 2);
        }
        start += advance(way);
    }
    plan.tracks.truncate(plan.ways.len() + 1);
    plan
}

/// What the server plans into a set as it keeps it, from the library:
/// with `fills`, the ways an edit dropped, see `fill_dropped`; and always
/// the ways that cut, for the plan old apps read, see `bridges::cut`.
pub struct Planning {
    pub mix: std::sync::Arc<Mix>,
    pub scale: SoundScale,
    pub fills: bool,
}

impl crate::mixes::Planner for Planning {
    fn fill(&self, before: &SetDoc, after: &mut SetDoc) {
        if self.fills {
            fill_dropped(&self.mix, self.scale, before, after);
            know_lengths(&self.mix, after);
        }
    }

    fn cut(&self, from: i64, to: i64) -> Option<MixWay> {
        bridges::cut(&self.mix, from, to)
    }
}

/// How long each track put in or moved is, which an edit does not know: taken
/// for four minutes otherwise, wherever it is not mixed out of.
fn know_lengths(mix: &Mix, doc: &mut SetDoc) {
    if doc.lengths.len() == doc.tracks.len() {
        for (row, length) in doc.tracks.iter().zip(&mut doc.lengths).filter(|(_, length)| length.is_none()) {
            *length = mix.track(row.id).map(|track| track.analysis.seconds);
        }
    }
}

/// The ways an edit left open planned again, in the same edit: each pair
/// of neighbours `after` has no way between that `before` had a way
/// between or did not have as neighbours gets its best way, ranked as the
/// transition editor ranks them, at the tempo of the run it is in; a pair
/// with none stays a cut.
pub fn fill_dropped(mix: &Mix, scale: SoundScale, before: &SetDoc, after: &mut SetDoc) {
    for (from, to) in after.dropped_since(before) {
        let Some(row) = after.tracks.iter().position(|row| row.id == from) else { continue };
        let first = after.run_first(row).filter(|&first| first != from);
        let tempo = first.and_then(|first| mix.track(first)?.bpm());
        let best = bridges::ways(mix, scale, from, to, tempo, None, false, 1).ok().and_then(|ways| ways.into_iter().next());
        if let Some(way) = best {
            after.set_way(way);
        }
    }
}

/// Splits a set of more tracks than a run holds into as few runs as hold
/// it, each at most `RUN_UP_TO`: each seam goes where the rows left would
/// split evenly among the runs left, at the calmest smooth transition
/// within a quarter run of there, by the curve's energy where it plays,
/// the one nearer of two as calm; with none there, at the smooth one
/// nearest it that leaves every run within the cap, or there. The rows
/// where a run starts go to `seams`; the ways into them stay in the plan,
/// and `sets::render_runs` starts a run there.
#[cfg(test)]
pub fn split_runs(doc: &mut SetDoc) {
    split_runs_at(doc, None);
}

/// `split_runs`, knowing each track's tempo by `bpm`: a run after a seam is
/// rendered at the seam's track's tempo, so a seam goes where that tempo
/// keeps every track after it in its run within the stretch, where there is
/// such a place. The run was planned at its first track's tempo, which a
/// seam's can be a stretch away from.
fn split_runs_at(doc: &mut SetDoc, bpm: Option<&dyn Fn(i64) -> Option<f64>>) {
    doc.seams.clear();
    let rows = doc.tracks.len();
    if rows <= RUN_UP_TO {
        return;
    }
    let starts = starts(doc);
    let total = doc.slot.as_ref().map_or(starts[rows - 1], |slot| f64::from(slot.length()) * 60.0).max(1.0);
    let calm = |row: usize| doc.curve.as_ref().map_or(0.0, |curve| curve.at((starts[row] / total).clamp(0.0, 1.0) as f32));
    let into = |row: usize| doc.plan.ways.iter().any(|way| way.to == doc.tracks[row].id);
    let smooth = |row: usize| {
        let into = doc.tracks[row].id;
        doc.plan.ways.iter().any(|way| way.to == into && way.score >= SMOOTH_FROM)
    };
    // Every row after `row` in its run, to the next cut, in reach of its
    // tempo; with no tempo to go by, any row is.
    let holds = |row: usize| {
        let Some(bpm) = bpm else { return true };
        let Some(at) = bpm(doc.tracks[row].id) else { return false };
        (row + 1..rows).take_while(|&later| into(later)).all(|later| bpm(doc.tracks[later].id).is_none_or(|other| reaches(at, other)))
    };
    let fine = |row: usize| smooth(row) && holds(row);
    let mut from = 0;
    for left in (2..=rows.div_ceil(RUN_UP_TO)).rev() {
        // Where it may go: no run past the cap, this one or those after.
        let (lowest, highest) = ((from + 1).max(rows - (left - 1) * RUN_UP_TO), from + RUN_UP_TO);
        let middle = (from + (rows - from) / left).clamp(lowest, highest);
        let quarter = RUN_UP_TO / 4;
        let off = |row: usize| row.abs_diff(middle);
        let calmest = |ok: &dyn Fn(usize) -> bool| {
            (middle.saturating_sub(quarter).max(lowest)..=(middle + quarter).min(highest))
                .filter(|&row| ok(row))
                .min_by(|&a, &b| calm(a).total_cmp(&calm(b)).then(off(a).cmp(&off(b))))
        };
        let nearest = |ok: &dyn Fn(usize) -> bool| (lowest..=highest).filter(|&row| ok(row)).min_by_key(|&row| off(row));
        // In tempo and smooth, near the middle and then anywhere it may go;
        // then smooth alone, as without tempi.
        let seam = calmest(&fine)
            .or_else(|| nearest(&fine))
            .or_else(|| calmest(&smooth))
            .or_else(|| nearest(&smooth))
            .unwrap_or(middle);
        doc.seams.push(seam);
        from = seam;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::tests::{near, synthetic, track, DIMENSIONS};
    use rand::rngs::StdRng;
    use rand::SeedableRng;
    use stelly_core::api::VIBE_UNAVAILABLE;
    use stelly_core::sets::{CrateEntry, SetEdit, Shape, Slot, Source, Vibe};
    use crate::bridges::{LIKE_FLOOR, LIKE_WEIGHT};
    use stelly_mix::transitions::{same_recording, same_song};

    /// Energies spread over 0..1 by id, the same every time.
    fn energy(id: i64) -> Option<f32> {
        Some(((id * 37) % 101) as f32 / 100.0)
    }

    fn library(count: usize) -> (Mix, Vec<i64>) {
        let entries = synthetic(count, 5);
        let ids = entries.iter().map(|(id, _)| *id).collect();
        (Mix::new(entries), ids)
    }

    /// A set of `minutes` from 20:00 along `shape`.
    fn set(minutes: u16, shape: Shape) -> SetDoc {
        SetDoc {
            id: 1,
            name: "Friday".into(),
            slot: Some(Slot { date: Some("2026-12-18".into()), start: 20 * 60, end: 20 * 60 + minutes, utc_offset: 60 }),
            curve: Some(Curve::preset(shape)),
            ..SetDoc::default()
        }
    }

    const RAP: Mask = 1 << Style::HipHop as u16;
    const TECHNO: Mask = 1 << Style::Techno as u16;

    /// Every third track of `ids` rap, the others techno.
    fn styles(ids: &[i64]) -> HashMap<i64, Mask> {
        ids.iter().map(|&id| (id, if id % 3 == 0 { RAP } else { TECHNO })).collect()
    }

    fn drafted_in(mix: &Mix, space: &[i64], doc: &SetDoc, styles: &[Style], tracks: &HashMap<i64, Mask>) -> SetDoc {
        let styled = Styled { styles, tracks };
        draft(mix, &energy, space, doc, None, Some(&styled), &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap()
    }

    #[test]
    fn a_draft_keeps_to_its_style_and_the_persons_tracks_stay() {
        let (mix, ids) = library(600);
        let of = styles(&ids);
        let mut doc = set(60, Shape::Steady);
        let rap = *ids.iter().find(|id| *id % 3 == 0 && energy(**id).is_some_and(|e| (e - 0.6).abs() < 0.1)).unwrap();
        doc.crate_tracks = vec![CrateEntry { track: rap, anchor: Some(30) }];
        doc.styles = Some(vec![Style::Techno]);
        let out = drafted_in(&mix, &ids, &doc, &[Style::Techno], &of);
        assert!(out.tracks.len() > 8, "{}", out.tracks.len());
        let rapped: Vec<i64> = out.tracks.iter().map(|row| row.id).filter(|id| of[id] == RAP).collect();
        assert_eq!(rapped, [rap]);
        assert_eq!(out.built_styles, doc.styles);
        // Anything goes: both come in.
        let any = drafted_in(&mix, &ids, &set(60, Shape::Steady), &[], &of);
        assert!(any.tracks.iter().any(|row| of[&row.id] == RAP) && any.tracks.iter().any(|row| of[&row.id] == TECHNO));
        // A space with nothing to hear tracks by keeps to none.
        assert!(!drafted_in(&mix, &ids, &set(60, Shape::Steady), &[Style::Techno], &HashMap::new()).tracks.is_empty());
    }

    #[test]
    fn two_styles_have_a_part_of_the_night_each() {
        let (mix, ids) = library(900);
        let of = styles(&ids);
        let mut doc = set(120, Shape::Steady);
        // The one the person set late is techno, so that comes second.
        let late = *ids.iter().find(|id| *id % 3 != 0 && energy(**id).is_some_and(|e| (e - 0.6).abs() < 0.1)).unwrap();
        doc.crate_tracks = vec![CrateEntry { track: late, anchor: Some(100) }];
        let out = drafted_in(&mix, &ids, &doc, &[Style::Techno, Style::HipHop], &of);
        let kinds: Vec<Mask> = out.tracks.iter().map(|row| of[&row.id]).collect();
        let turns = kinds.windows(2).filter(|pair| pair[0] != pair[1]).count();
        assert_eq!((kinds[0], *kinds.last().unwrap()), (RAP, TECHNO), "{kinds:?}");
        assert!(turns <= 3, "turns over once, near where they meet: {kinds:?}");
    }

    #[test]
    fn blocks_are_as_long_as_the_persons_tracks_ask_and_follow_the_curve() {
        let even = |_: Mask, _: f64| 0.5;
        assert_eq!(blocks(&[], &[], 60.0, &even), []);
        assert_eq!(blocks(&[RAP], &[], 60.0, &even), [Block { until: f64::INFINITY, styles: RAP }]);
        let night = blocks(&[TECHNO, RAP], &[(TECHNO, None), (TECHNO, None)], 100.0, &even);
        assert_eq!((night[0].styles, night[0].until.round()), (TECHNO, 68.0));
        // Techno is where the night ends, so it comes last.
        let rises = |group: Mask, minute: f64| if (group == TECHNO) == (minute > 50.0) { 1.0 } else { 0.0 };
        assert_eq!(blocks(&[TECHNO, RAP], &[], 100.0, &rises)[0].styles, RAP);
        // But the person set one early, which goes first.
        assert_eq!(blocks(&[TECHNO, RAP], &[(TECHNO, Some(5.0)), (RAP, Some(90.0))], 100.0, &rises)[0].styles, TECHNO);
    }

    #[test]
    fn a_closer_track_wins_where_the_mix_is_as_good() {
        assert!(leaned_score(0.5, Some(0.9), 0.5) > leaned_score(0.5, Some(0.2), 0.5));
        assert_eq!(leaned_score(0.5, Some(0.9), 0.0), 0.5);
        assert_eq!(leaned_score(0.5, None, 1.0), 0.5, "no vector: neither for nor against");
        assert!(leaned_off(0.05, Some(1.0), 1.0) < leaned_off(0.02, Some(0.0), 1.0), "within the band the vibe leans");
        assert_eq!(like_of(Some(0.0), 1.0), LIKE_FLOOR);
        assert!((like_of(Some(1.0), 1.0) - LIKE_FLOOR - VIBE_LIKE_SHARE * VIBE_SWING / LIKE_WEIGHT).abs() < 1e-9);
    }

    #[test]
    fn a_clearly_better_mix_beats_any_vibe() {
        assert!(leaned_score(0.61, Some(0.0), 1.0) > leaned_score(0.5, Some(1.0), 1.0));
        assert!(leaned_off(0.0, Some(0.0), 1.0) < leaned_off(0.07, Some(1.0), 1.0));
    }

    #[test]
    fn ways_into_a_kept_track_lean_only_among_those_that_mix_ok() {
        let closeness = HashMap::from([(1, 0.0), (2, 1.0), (3, 1.0), (4, 1.0)]);
        let lean = Lean { closeness: &closeness, strength: 1.0 };
        let way = |score: f64| MixWay { to: 9, score, ..MixWay::default() };
        let found = vec![(1, way(0.52)), (2, way(0.5)), (3, way(0.34)), (4, way(0.45))];
        let stale = HashSet::from([4]);
        let ids = |ranked: Vec<(i64, MixWay)>| ranked.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(rank_ways_in(found.clone(), &stale, Some(&lean))), vec![2, 1, 4], "below ok never; the last draft's last");
        assert_eq!(ids(rank_ways_in(found, &stale, None)), vec![1, 2, 4]);
    }

    #[test]
    fn mixing_wins_means_the_rating_level_whatever_the_vibe() {
        // 0.53 is smooth and far, 0.45 ok and close: leaned, the ok one
        // would score higher, but smooth stays first.
        let closeness = HashMap::from([(1, 0.0), (2, 1.0)]);
        let lean = Lean { closeness: &closeness, strength: 1.0 };
        assert!(leaned_score(0.45, Some(1.0), 1.0) > leaned_score(0.53, Some(0.0), 1.0), "the lean alone would swap them");
        let way = |score: f64| MixWay { to: 9, score, ..MixWay::default() };
        let ranked = rank_ways_in(vec![(2, way(0.45)), (1, way(0.53))], &HashSet::new(), Some(&lean));
        assert_eq!(ranked.into_iter().map(|(id, _)| id).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn a_vibe_leans_the_picks_within_the_band_and_mixing_ok() {
        let (mix, ids) = library(400);
        let mut doc = set(45, Shape::Steady);
        let plain = drafted(&mix, &ids, &doc);
        doc.vibe = Some(Vibe { words: vec!["dark".into()], strength: 1.0 });
        let closeness: HashMap<i64, f32> = ids.iter().map(|&id| (id, if id % 2 == 0 { 1.0 } else { 0.0 })).collect();
        let leaned = draft(&mix, &energy, &ids, &doc, Some(&closeness), None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        let close = |out: &SetDoc| out.tracks.iter().map(|row| closeness[&row.id]).sum::<f32>() / out.tracks.len() as f32;
        assert!(close(&leaned) > close(&plain), "{} against {}", close(&leaned), close(&plain));
        for row in &leaned.tracks {
            assert!((energy(row.id).unwrap() - 0.6).abs() <= BAND + 1e-6, "{} off the band", row.id);
        }
        assert!(leaned.plan.ways.iter().all(|way| way.score >= OK_FROM));
        assert_eq!(leaned.built_vibe, doc.vibe);
    }

    /// The anti-goal: a vibe at full strength set against how well tracks
    /// mix, far from every pick of the plain build and close to all the
    /// rest, costs no more than a cut and a few hundredths of way score.
    /// The planner's lean is held to `VIBE_LIKE_SHARE` for it.
    #[test]
    fn a_vibe_against_the_mixing_never_costs_the_mixing() {
        let cuts = |out: &SetDoc| (1..out.tracks.len()).filter(|&row| way_into(out, row).is_none()).count();
        let mean = |out: &SetDoc| out.plan.ways.iter().map(|way| way.score).sum::<f64>() / out.plan.ways.len().max(1) as f64;
        for (count, minutes, shape) in [(400, 45, Shape::Steady), (400, 60, Shape::WarmUpPeakClose), (300, 90, Shape::Closing)] {
            let (mix, ids) = library(count);
            let mut doc = set(minutes, shape);
            let plain = drafted(&mix, &ids, &doc);
            let picked: HashSet<i64> = plain.tracks.iter().map(|row| row.id).collect();
            let closeness: HashMap<i64, f32> = ids.iter().map(|&id| (id, if picked.contains(&id) { 0.0 } else { 1.0 })).collect();
            doc.vibe = Some(Vibe { words: vec!["dark".into()], strength: 1.0 });
            let vibed = draft(&mix, &energy, &ids, &doc, Some(&closeness), None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
            assert!(vibed.tracks.iter().any(|row| !picked.contains(&row.id)), "{shape:?}: the vibe leans at all");
            assert!(cuts(&vibed) <= cuts(&plain) + 1, "{shape:?}: {} cuts against {}", cuts(&vibed), cuts(&plain));
            assert!(mean(&vibed) >= mean(&plain) - 0.03, "{shape:?}: mean way {:.3} against {:.3}", mean(&vibed), mean(&plain));
        }
    }

    #[test]
    fn a_vibe_at_no_strength_builds_as_none_would() {
        let (mix, ids) = library(400);
        let mut doc = set(30, Shape::WarmUpPeakClose);
        let plain = drafted(&mix, &ids, &doc);
        doc.vibe = Some(Vibe { words: vec!["dark".into()], strength: 0.0 });
        let closeness: HashMap<i64, f32> = ids.iter().map(|&id| (id, (id % 5) as f32 / 4.0)).collect();
        let out = draft(&mix, &energy, &ids, &doc, Some(&closeness), None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!((&out.tracks, &out.plan.ways), (&plain.tracks, &plain.plan.ways));
        // A space with no CLAP vectors leans nothing either, at any strength.
        doc.vibe = Some(Vibe { words: vec!["dark".into()], strength: 1.0 });
        let out = draft(&mix, &energy, &ids, &doc, Some(&HashMap::new()), None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!((&out.tracks, &out.plan.ways), (&plain.tracks, &plain.plan.ways));
        // Nor one every track is as close to: at full strength the leans
        // and the planner's like, the same for all, reorder nothing.
        let even: HashMap<i64, f32> = ids.iter().map(|&id| (id, 0.5)).collect();
        let out = draft(&mix, &energy, &ids, &doc, Some(&even), None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!((out.tracks, out.plan.ways), (plain.tracks, plain.plan.ways));
    }

    #[test]
    fn the_persons_tracks_stay_whatever_the_vibe() {
        // As the_draft_keeps_mine_and_locked_and_replaces_only_open, with the two far from the vibe.
        let (mix, ids) = library(300);
        let mut doc = set(30, Shape::Steady);
        let locked = middling(&mix, &ids, &[]);
        let mine = middling(&mix, &ids, &[locked]);
        doc.tracks = vec![
            SetTrack { id: locked, open: false, ..SetTrack::default() },
            SetTrack { id: mine, mine: true, open: true, ..SetTrack::default() },
        ];
        doc.lengths = vec![Some(300.0); 2];
        doc.vibe = Some(Vibe { words: vec!["dark".into()], strength: 1.0 });
        let closeness: HashMap<i64, f32> = ids.iter().map(|&id| (id, if id == locked || id == mine { 0.0 } else { 1.0 })).collect();
        let out = draft(&mix, &energy, &ids, &doc, Some(&closeness), None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        let at = |id: i64| out.tracks.iter().position(|row| row.id == id).unwrap();
        assert!(at(locked) < at(mine));
        assert_eq!((&out.tracks[at(locked)], &out.tracks[at(mine)]), (&doc.tracks[0], &doc.tracks[1]));
    }

    #[test]
    fn a_set_of_only_my_tracks_ignores_the_vibe() {
        let (mix, ids) = library(300);
        let mut doc = set(30, Shape::Steady);
        doc.crate_only = true;
        doc.crate_tracks = ids.iter().take(40).map(|&track| CrateEntry { track, anchor: None }).collect();
        let plain = drafted(&mix, &ids, &doc);
        doc.vibe = Some(Vibe { words: vec!["dark".into()], strength: 1.0 });
        let closeness: HashMap<i64, f32> = ids.iter().map(|&id| (id, if id % 2 == 0 { 1.0 } else { 0.0 })).collect();
        let out = draft(&mix, &energy, &ids, &doc, Some(&closeness), None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(out.tracks, plain.tracks);
        assert_eq!(vibe_said(&doc, None), None, "nothing to lean: nothing missed");
    }

    #[test]
    fn a_vibe_the_server_cant_hear_is_said() {
        let mut doc = set(30, Shape::Steady);
        assert_eq!(vibe_said(&doc, None), None, "no vibe asked");
        doc.vibe = Some(Vibe { words: vec!["deep".into()], strength: 0.5 });
        assert_eq!(vibe_said(&doc, None), Some(VIBE_UNAVAILABLE));
        assert_eq!(vibe_said(&doc, Some(&HashMap::new())), Some(VIBE_UNAVAILABLE), "a space with no CLAP vectors");
        assert_eq!(vibe_said(&doc, Some(&HashMap::from([(1, 0.7)]))), None);
        doc.vibe = Some(Vibe { words: vec!["deep".into()], strength: 0.0 });
        assert_eq!(vibe_said(&doc, None), None, "at no strength nothing is missed");
    }

    #[test]
    fn a_build_remembers_the_curve_it_followed() {
        let (mix, ids) = library(400);
        let doc = set(30, Shape::WarmUpPeakClose);
        let out = drafted(&mix, &ids, &doc);
        assert!(out.built_curve.is_some());
        assert_eq!(out.built_curve, doc.curve);
    }

    fn drafted(mix: &Mix, space: &[i64], doc: &SetDoc) -> SetDoc {
        draft(mix, &energy, space, doc, None, None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap()
    }

    /// The way into row `row`, if any.
    fn way_into(doc: &SetDoc, row: usize) -> Option<&MixWay> {
        doc.plan.ways.iter().find(|way| way.to == doc.tracks[row].id)
    }

    /// Where each row's own second 0 falls, by the ways and the lengths.
    fn zeros(doc: &SetDoc) -> Vec<f64> {
        let mut zeros = vec![0.0];
        for row in 1..doc.tracks.len() {
            let before = zeros[row - 1];
            zeros.push(before + way_into(doc, row).map_or(doc.lengths[row - 1].unwrap(), advance));
        }
        zeros
    }

    /// A track of the library near the middle of its tempi, which most
    /// others reach.
    fn middling(mix: &Mix, ids: &[i64], not: &[i64]) -> i64 {
        *ids.iter().find(|id| !not.contains(id) && mix.track(**id).and_then(|t| t.bpm()).is_some_and(|bpm| (122.0..126.0).contains(&bpm))).unwrap()
    }

    #[test]
    fn the_draft_keeps_mine_and_locked_and_replaces_only_open() {
        let (mix, ids) = library(300);
        let mut doc = set(30, Shape::Steady);
        let locked = middling(&mix, &ids, &[]);
        let mine = middling(&mix, &ids, &[locked]);
        doc.tracks = vec![
            SetTrack { id: locked, open: false, ..SetTrack::default() },
            SetTrack { id: 200, open: true, ..SetTrack::default() },
            SetTrack { id: mine, mine: true, open: true, ..SetTrack::default() },
            SetTrack { id: 201, open: true, ..SetTrack::default() },
        ];
        doc.lengths = vec![Some(300.0); 4];
        let space: Vec<i64> = ids.iter().copied().filter(|id| ![200, 201].contains(id)).collect();
        let out = drafted(&mix, &space, &doc);
        let at = |id: i64| out.tracks.iter().position(|row| row.id == id);
        let (locked_at, mine_at) = (at(locked).unwrap(), at(mine).unwrap());
        assert!(locked_at < mine_at, "they keep their order");
        assert_eq!(out.tracks[locked_at], doc.tracks[0]);
        assert_eq!(out.tracks[mine_at], doc.tracks[2]);
        assert!(at(200).is_none() && at(201).is_none(), "the open ones are drafted again");
        for (i, row) in out.tracks.iter().enumerate() {
            if i != locked_at && i != mine_at {
                assert!(row.open && !row.mine, "{row:?}");
            }
        }
        assert_eq!(out.plan.tracks, out.tracks.iter().map(|row| row.id).collect::<Vec<_>>());
        assert_eq!(out.lengths.len(), out.tracks.len());
    }

    #[test]
    fn an_anchor_lands_within_a_track_of_its_time() {
        let (mix, ids) = library(400);
        let mut doc = set(60, Shape::Steady);
        let anchor = middling(&mix, &ids, &[]);
        doc.crate_tracks = vec![CrateEntry { track: anchor, anchor: Some(30) }];
        let out = drafted(&mix, &ids, &doc);
        let row = out.tracks.iter().position(|row| row.id == anchor).unwrap();
        assert_eq!(out.tracks[row].asked_at, Some(30));
        assert!(out.tracks[row].mine);
        let starts = starts(&out);
        let before = out.lengths[row - 1].unwrap();
        assert!((starts[row] - 30.0 * 60.0).abs() <= before, "{} s against {before} s", starts[row]);
    }

    /// A run is rendered at its first track's tempo: every track in it, and
    /// in each piece the seams cut it in, plays within the stretch allowed
    /// of that tempo, kept tracks at other tempos too.
    #[test]
    fn every_track_plays_within_the_stretch_of_its_run() {
        let (mix, ids) = library(400);
        let bpm = |id: i64| mix.track(id).and_then(|track| track.bpm()).unwrap();
        // A long night too, past `RUN_UP_TO` rows, for a seam.
        for (minutes, shape) in [(90, Shape::Steady), (90, Shape::WarmUpPeakClose), (480, Shape::Steady)] {
            let mut doc = set(minutes, shape);
            // Anchors and loose crate tracks spread over the library's tempi.
            let mut by_tempo: Vec<i64> = ids.clone();
            by_tempo.sort_by(|a, b| bpm(*a).total_cmp(&bpm(*b)));
            let pick = |k: usize| by_tempo[k * (by_tempo.len() - 1) / 5];
            doc.crate_tracks = vec![
                CrateEntry { track: pick(1), anchor: Some(25) },
                CrateEntry { track: pick(4), anchor: Some(60) },
                CrateEntry { track: pick(2), anchor: None },
                CrateEntry { track: pick(5), anchor: None },
            ];
            let out = drafted(&mix, &ids, &doc);
            if minutes > 90 {
                assert!(!out.seams.is_empty(), "{} rows: long enough for a seam", out.tracks.len());
            }
            let mut first = out.tracks[0].id;
            for row in 1..out.tracks.len() {
                let id = out.tracks[row].id;
                if way_into(&out, row).is_none() || out.seams.contains(&row) {
                    first = id;
                    continue;
                }
                let off = (fold(bpm(id) / bpm(first)) - 1.0).abs();
                assert!(off <= SET_STRETCH / 100.0 + 1e-9, "{shape:?}: row {row} at {:.1} in a run at {:.1}, {:.1}% off", bpm(id), bpm(first), off * 100.0);
            }
        }
    }

    #[test]
    fn drafted_tracks_follow_the_curve_within_the_band() {
        let (mix, ids) = library(400);
        let out = drafted(&mix, &ids, &set(45, Shape::Steady));
        assert!(out.tracks.len() > 5);
        for row in &out.tracks {
            let e = energy(row.id).unwrap();
            assert!((e - 0.6).abs() <= BAND + 1e-6, "{} at {e}", row.id);
        }
        // Along a rising curve, the end is livelier than the start.
        let out = drafted(&mix, &ids, &set(60, Shape::BuildAllNight));
        let third = out.tracks.len() / 3;
        let mean = |rows: &[SetTrack]| rows.iter().map(|row| energy(row.id).unwrap()).sum::<f32>() / rows.len() as f32;
        assert!(mean(&out.tracks[..third]) + 0.2 < mean(&out.tracks[out.tracks.len() - third..]));
    }

    #[test]
    fn the_band_widens_when_too_few_qualify() {
        // 5 tracks at 0.5, 10 at 0.4 and 10 at 0.6: past ±0.08, all 25 fit
        // at ±0.12.
        let energies = |id: i64| Some(if id < 5 { 0.5 } else if id < 15 { 0.4 } else { 0.6 });
        let pool: Vec<i64> = (0..25).collect();
        let none = HashSet::new();
        let (low, high) = band(&energies, &pool, 0.5, &none);
        assert!((low - 0.38).abs() < 1e-6 && (high - 0.62).abs() < 1e-6, "{low}..{high}");
        let plenty: Vec<i64> = (0..5).chain(100..120).collect();
        let lots = |id: i64| Some(if id < 100 { 0.5 } else { 0.55 });
        assert_eq!(band(&lots, &plenty, 0.5, &none), (0.5 - BAND, 0.5 + BAND));
        // Used tracks don't count, and the band stops at ±0.2.
        let used: HashSet<i64> = (100..110).collect();
        let (low, high) = band(&lots, &plenty, 0.5, &used);
        assert!((low - 0.3).abs() < 1e-6 && (high - 0.7).abs() < 1e-6);
        // What the band holds is all a stretch is planned from.
        let (mix, ids) = library(300);
        let from = middling(&mix, &ids, &[]);
        let plan = bridge_in_band(&mix, &energy, &ids, from, None, 15.0, (0.5, 0.7), &[]).unwrap();
        assert!(plan.tracks[1..].iter().all(|&id| (0.5..=0.7).contains(&energy(id).unwrap())));
    }

    #[test]
    fn a_crate_track_that_mixes_with_nothing_doesnt_fit() {
        // 90 bpm, a third of the library's: no run reaches it within 6%.
        let mut rng = StdRng::seed_from_u64(8);
        let genre = near(&[0.0; DIMENSIONS], 2.0, &mut rng);
        let mut entries = synthetic(300, 5);
        entries.push((1001, track(1001, 90.0, 300.0, &genre, &mut rng)));
        let ids: Vec<i64> = entries.iter().map(|(id, _)| *id).filter(|id| *id != 1001).collect();
        let mix = Mix::new(entries);
        let fits = middling(&mix, &ids, &[]);
        let mut doc = set(40, Shape::Steady);
        doc.crate_tracks = vec![CrateEntry { track: 1001, anchor: None }, CrateEntry { track: fits, anchor: None }];
        let out = drafted(&mix, &ids, &doc);
        assert_eq!(out.doesnt_fit, vec![1001]);
        assert!(out.tracks.iter().all(|row| row.id != 1001), "never forced in");
        let placed = out.tracks.iter().find(|row| row.id == fits).unwrap();
        assert!(placed.mine && placed.asked_at.is_none());
    }

    #[test]
    fn an_unreachable_anchor_leaves_a_risky_cut_not_a_failure() {
        let mut rng = StdRng::seed_from_u64(8);
        let genre = near(&[0.0; DIMENSIONS], 2.0, &mut rng);
        let mut entries = synthetic(300, 5);
        entries.push((1002, track(1002, 150.0, 300.0, &genre, &mut rng)));
        let ids: Vec<i64> = entries.iter().map(|(id, _)| *id).filter(|id| *id != 1002).collect();
        let mix = Mix::new(entries);
        let later = middling(&mix, &ids, &[]);
        let mut doc = set(60, Shape::Steady);
        doc.crate_tracks = vec![CrateEntry { track: 1002, anchor: Some(20) }, CrateEntry { track: later, anchor: Some(40) }];
        let out = drafted(&mix, &ids, &doc);
        let row = out.tracks.iter().position(|row| row.id == 1002).unwrap();
        assert!(row > 0 && way_into(&out, row).is_none(), "a cut into it");
        assert!(out.tracks.len() > row + 1, "the set goes on after it");
        assert!(out.doesnt_fit.is_empty() && out.short_by.is_none());
        // A cut is not a reason to come early, nor to move what follows.
        let starts = starts(&out);
        assert!((starts[row] - 20.0 * 60.0).abs() <= 120.0, "cut to at {} s", starts[row]);
        let after = out.tracks.iter().position(|row| row.id == later).unwrap();
        assert!((starts[after] - 40.0 * 60.0).abs() <= out.lengths[after - 1].unwrap(), "later anchor at {} s", starts[after]);
    }

    #[test]
    fn anchors_land_within_a_minute_or_two() {
        let (mix, ids) = library(600);
        let mut doc = set(120, Shape::WarmUpPeakClose);
        let mut anchors = Vec::new();
        for minute in [20, 45, 70, 95] {
            let id = middling(&mix, &ids, &anchors);
            anchors.push(id);
            doc.crate_tracks.push(CrateEntry { track: id, anchor: Some(minute) });
        }
        let out = drafted(&mix, &ids, &doc);
        let starts = starts(&out);
        let mut misses: Vec<f64> = Vec::new();
        for entry in &doc.crate_tracks {
            let row = out.tracks.iter().position(|row| row.id == entry.track).unwrap();
            let miss = (starts[row] - f64::from(entry.anchor.unwrap()) * 60.0).abs();
            assert!(miss <= out.lengths[row - 1].unwrap(), "{} missed by {miss} s", entry.track);
            misses.push(miss);
        }
        misses.sort_by(f64::total_cmp);
        let median = (misses[1] + misses[2]) / 2.0;
        assert!(median <= 120.0, "{misses:?}");
    }

    #[test]
    fn the_crate_spreads_along_the_curve_whatever_its_order() {
        let (mix, ids) = library(400);
        let pick = |low: f32, high: f32, not: &[i64]| -> Vec<i64> {
            ids.iter()
                .copied()
                .filter(|id| !not.contains(id) && (low..high).contains(&energy(*id).unwrap()))
                .filter(|id| mix.track(*id).and_then(|t| t.bpm()).is_some_and(|bpm| (122.0..126.0).contains(&bpm)))
                .take(2)
                .collect()
        };
        let high = pick(0.85, 0.95, &[]);
        let rest: Vec<i64> = pick(0.55, 0.65, &high).into_iter().chain(pick(0.3, 0.4, &high)).collect();
        let crate_ids: Vec<i64> = high.iter().chain(&rest).copied().collect();
        assert_eq!(crate_ids.len(), 6);
        let mut doc = set(120, Shape::WarmUpPeakClose);
        doc.crate_tracks = crate_ids.iter().map(|&track| CrateEntry { track, anchor: None }).collect();
        let out = drafted(&mix, &ids, &doc);
        assert!(out.doesnt_fit.is_empty(), "{:?}", out.doesnt_fit);
        let starts = starts(&out);
        let minute = |id: i64| starts[out.tracks.iter().position(|row| row.id == id).unwrap()] / 60.0;
        // The peak is at 0.55 of the slot, 66 minutes in.
        for &id in &high {
            assert!((minute(id) - 66.0).abs() <= 15.0, "{id} at {}", minute(id));
        }
        // Not crowded together.
        let mut at: Vec<f64> = crate_ids.iter().map(|&id| minute(id)).collect();
        at.sort_by(f64::total_cmp);
        assert!(at.windows(2).all(|pair| pair[1] - pair[0] >= 4.0), "{at:?}");
        // The crate's order makes no difference.
        doc.crate_tracks.reverse();
        let again = drafted(&mix, &ids, &doc);
        let starts_again = stelly_core::sets::starts(&again);
        for &id in &crate_ids {
            let row = again.tracks.iter().position(|row| row.id == id).unwrap();
            assert!((starts_again[row] / 60.0 - minute(id)).abs() <= 6.0);
        }
    }

    #[test]
    fn a_draft_never_plays_a_song_twice() {
        // Five edits of every song in the library.
        let mut entries = synthetic(400, 5);
        for (id, track) in &mut entries {
            let song: String = format!("{:03}", *id % 80).chars().map(|c| char::from(b'a' + (c as u8 - b'0'))).collect();
            track.path = format!("/synthetic/song {song}.flac").into();
        }
        let ids: Vec<i64> = entries.iter().map(|(id, _)| *id).collect();
        let mix = Mix::new(entries);
        let out = drafted(&mix, &ids, &set(120, Shape::Steady));
        for (i, a) in out.tracks.iter().enumerate() {
            for b in &out.tracks[i + 1..] {
                let (ta, tb) = (mix.track(a.id).unwrap(), mix.track(b.id).unwrap());
                assert!(!same_song(ta, tb) && !same_recording(ta, tb), "{} and {}", a.id, b.id);
            }
        }
    }

    #[test]
    fn no_artist_has_more_than_a_few_tracks_an_hour_unless_asked_for() {
        let (mix, ids) = library(1200);
        // One artist has half of the library.
        let artists: HashMap<i64, i64> = ids.iter().map(|&id| (id, if id % 2 == 0 { 1 } else { 100 + id })).collect();
        let mut doc = set(180, Shape::Steady);
        let own = middling(&mix, &ids, &[]);
        doc.crate_tracks = vec![CrateEntry { track: own, anchor: Some(90) }];
        let built = |welcome: HashSet<i64>| {
            let asked = Asked { artists: Some(&artists), welcome, ..Asked::default() };
            draft(&mix, &energy, &ids, &doc, None, None, &asked, &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap()
        };
        let most = |out: &SetDoc| {
            let starts = starts(out);
            let his: Vec<f64> = out.tracks.iter().zip(starts).filter(|(row, _)| row.id == own || artists[&row.id] == 1).map(|(_, start)| start / 60.0).collect();
            his.iter().map(|from| his.iter().filter(|at| (*from..from + ARTIST_WITHIN - 1.0).contains(at)).count()).max().unwrap_or(0)
        };
        let out = built(HashSet::new());
        assert!(out.tracks.len() > 30, "{}", out.tracks.len());
        assert!(most(&out) <= ARTIST_MOST + 1, "{} within the hour", most(&out));
        let filled = built(HashSet::from([1]));
        assert!(most(&filled) > 6, "asked for, he may fill it");
        let cuts = |doc: &SetDoc| doc.tracks.len() - doc.plan.ways.iter().filter(|way| way.score >= OK_FROM).count();
        assert!(cuts(&out) <= cuts(&filled) + 2, "and it mixes about as well: {} cuts, not {}", cuts(&out), cuts(&filled));
    }

    #[test]
    fn drafting_again_draws_again() {
        let (mix, ids) = library(400);
        let mut doc = set(60, Shape::Steady);
        let anchor = middling(&mix, &ids, &[]);
        doc.crate_tracks = vec![CrateEntry { track: anchor, anchor: Some(30) }];
        let mut first = drafted(&mix, &ids, &doc);
        // The person locks one of the drafted tracks.
        first.tracks[3].open = false;
        let locked = first.tracks[3].clone();
        let second = drafted(&mix, &ids, &first);
        assert!(second.tracks.contains(&locked));
        assert!(second.tracks.iter().any(|row| row.id == anchor && row.asked_at == Some(30)));
        let before: HashSet<i64> = first.tracks.iter().filter(|row| row.open && !row.mine).map(|row| row.id).collect();
        let drawn: Vec<i64> = second.tracks.iter().filter(|row| row.open && !row.mine).map(|row| row.id).collect();
        let again = drawn.iter().filter(|id| before.contains(id)).count();
        assert!(again * 2 < drawn.len(), "{again} of {} drawn again", drawn.len());
    }

    /// How long a three-hour draft takes, and how near its anchors land:
    /// `cargo test -p stelly-server --release how_long_a_draft_takes -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn how_long_a_draft_takes() {
        let (mix, ids) = library(2000);
        let mut taken = Vec::new();
        let mut crated = set(180, Shape::WarmUpPeakClose);
        for _ in 0..6 {
            let id = middling(&mix, &ids, &taken);
            taken.push(id);
            crated.crate_tracks.push(CrateEntry { track: id, anchor: None });
        }
        let mut anchored = crated.clone();
        for minute in (10..=170).step_by(20) {
            let id = middling(&mix, &ids, &taken);
            taken.push(id);
            anchored.crate_tracks.push(CrateEntry { track: id, anchor: Some(minute) });
        }
        for (name, doc) in [("6 crate tracks", &crated), ("6 crate tracks and 9 anchors", &anchored)] {
            let started = std::time::Instant::now();
            let out = drafted(&mix, &ids, doc);
            println!("{name}: {} tracks drafted in {:?}", out.tracks.len(), started.elapsed());
            let starts = starts(&out);
            let mut misses = Vec::new();
            let mut cut = 0;
            for entry in doc.crate_tracks.iter().filter(|entry| entry.anchor.is_some()) {
                let row = out.tracks.iter().position(|row| row.id == entry.track).unwrap();
                misses.push((starts[row] / 60.0 - f64::from(entry.anchor.unwrap())).abs());
                cut += usize::from(way_into(&out, row).is_none());
            }
            misses.sort_by(f64::total_cmp);
            if !misses.is_empty() {
                println!("  anchor misses (min): median {:.1}, worst {:.1}, {cut} of {} by a cut", misses[misses.len() / 2], misses[misses.len() - 1], misses.len());
            }
            let (rough, kept) = kept_rough(doc, &out);
            println!("  kept tracks reached by a cut or a risky way: {rough} of {kept}");
            let cuts = (1..out.tracks.len()).filter(|&row| way_into(&out, row).is_none()).count();
            println!("  {cuts} cuts in all, doesn't fit {:?}, short by {:?}", out.doesnt_fit, out.short_by);
        }
        let cancel = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let started = std::time::Instant::now();
            let running = scope.spawn(|| draft(&mix, &energy, &ids, &anchored, None, None, &Asked::default(), &Keeping::none(), &cancel, &|_| {}));
            std::thread::sleep(std::time::Duration::from_secs(2));
            let asked = std::time::Instant::now();
            cancel.store(true, Ordering::Relaxed);
            assert_eq!(running.join().unwrap(), Err(Drafted::Cancelled));
            println!("cancelled {:?} after asked ({:?} in)", asked.elapsed(), started.elapsed());
        });
    }

    /// The rows of `out` past the first that are kept tracks of `doc`.
    fn kept_rows(doc: &SetDoc, out: &SetDoc) -> Vec<usize> {
        (1..out.tracks.len()).filter(|&row| doc.crate_tracks.iter().any(|entry| entry.track == out.tracks[row].id)).collect()
    }

    /// The kept tracks of `doc` past the first row in `out`, and how many
    /// of them a cut or a risky way reaches.
    fn kept_rough(doc: &SetDoc, out: &SetDoc) -> (usize, usize) {
        let kept = kept_rows(doc, out);
        (kept.iter().filter(|&&row| way_into(out, row).is_none_or(|way| way.score < OK_FROM)).count(), kept.len())
    }

    /// A probe of the kind the review ran: a two-hour night over a library
    /// of all its tempi, six loose crate tracks and four anchors taken
    /// across the library, not picked to mix. Most of them are mixed into,
    /// and not by a risky way.
    #[test]
    fn kept_tracks_are_mostly_mixed_into() {
        let (mix, ids) = library(800);
        let mut doc = set(120, Shape::WarmUpPeakClose);
        let picks: Vec<i64> = ids.iter().copied().filter(|id| id % 79 == 3).take(10).collect();
        for (k, &track) in picks.iter().enumerate() {
            let anchor = (k >= 6).then(|| [25, 50, 75, 100][k - 6]);
            doc.crate_tracks.push(CrateEntry { track, anchor });
        }
        let out = drafted(&mix, &ids, &doc);
        let (rough, kept) = kept_rough(&doc, &out);
        println!("kept tracks reached by a cut or a risky way: {rough} of {kept}");
        assert!(kept >= 8, "{kept} kept tracks placed");
        assert!(rough * 4 <= kept, "{rough} of {kept} kept tracks reached by a cut or a risky way");
    }

    /// A drafter over `pool` along a steady hour, nothing in it yet, the
    /// last draft having chosen `stale`.
    fn drafter<'a>(mix: &'a Mix, curve: &'a Curve, pool: &[i64], stale: HashSet<i64>, cancel: &'a AtomicBool) -> Drafter<'a> {
        Drafter {
            mix,
            energy: &energy,
            curve,
            minutes: 60.0,
            styles: None,
            night: Vec::new(),
            pool: pool.to_vec(),
            stale,
            loose: &[],
            crate_only: false,
            lean: None,
            used: HashSet::new(),
            cancel,
            progress: &|_| {},
            told: std::cell::Cell::new(None),
            scale: OnceCell::new(),
        band_scales: Box::leak(Box::default()),
            pool_sign: 0,
            pairs: None,
            artists: None,
            welcome: HashSet::new(),
            ahead: Vec::new(),
            rows: Vec::new(),
            starts: Vec::new(),
            ways: Vec::new(),
            lengths: Vec::new(),
            clock: 0.0,
        }
    }

    /// The track gone to is kept, and may be in the pool too: it stays
    /// whoever has their share, and the search for a way ends.
    #[test]
    fn a_kept_track_of_a_crowded_artist_is_gone_to() {
        let (mix, ids) = library(600);
        let (curve, cancel) = (Curve::preset(Shape::Steady), AtomicBool::new(false));
        let near = |id: &i64| mix.track(*id).and_then(|t| t.bpm()).is_some_and(|bpm| (122.0..126.0).contains(&bpm));
        let near: Vec<i64> = ids.iter().copied().filter(near).collect();
        let bridged = |artists: Option<&HashMap<i64, i64>>, to: i64| {
            let mut drafter = drafter(&mix, &curve, &ids, HashSet::new(), &cancel);
            drafter.artists = artists;
            drafter.ahead = vec![(20.0, 1), (25.0, 1), (30.0, 1)];
            let row = drafter.row(near[0]);
            drafter.push(row, None);
            drafter.used.insert(to);
            drafter.bridge(near[0], Some(to), 15.0, 7.0, None).ok().flatten()
        };
        let to = near[1..].iter().copied().find(|&to| bridged(None, to).is_some()).unwrap();
        let artists = HashMap::from([(to, 1)]);
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            // Given up on after a while, rather than looking for ever.
            scope.spawn(|| {
                for _ in 0..200 {
                    if done.load(Ordering::SeqCst) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                cancel.store(true, Ordering::SeqCst);
            });
            let found = bridged(Some(&artists), to);
            done.store(true, Ordering::SeqCst);
            assert_eq!(found.expect("a way").tracks.last(), Some(&to));
        });
    }

    #[test]
    fn drafting_again_draws_again_into_kept_tracks() {
        let (mix, ids) = library(600);
        let (curve, cancel) = (Curve::preset(Shape::Steady), AtomicBool::new(false));
        let fresh = drafter(&mix, &curve, &ids, HashSet::new(), &cancel);
        // A kept track more than one track mixes into.
        let (to, chosen) = ids
            .iter()
            .filter(|&&id| mix.track(id).and_then(|t| t.bpm()).is_some_and(|bpm| (122.0..126.0).contains(&bpm)))
            .find_map(|&to| {
                let found = fresh.ways_into_kept(to, 30.0);
                (found.len() == THROUGH).then(|| (to, found[0].0))
            })
            .unwrap();
        // The last draft chose the best of them: drafting again tries it last.
        let again = drafter(&mix, &curve, &ids, HashSet::from([chosen]), &cancel);
        let found = again.ways_into_kept(to, 30.0);
        assert!(found.len() == THROUGH && found[0].0 != chosen, "{found:?}");
    }

    #[test]
    fn outside_the_band_the_vibe_never_pulls_a_fresh_pick_further_off_the_curve() {
        let (mix, ids) = library(400);
        let (curve, cancel) = (Curve::preset(Shape::Steady), AtomicBool::new(false));
        let at = curve.at(0.0);
        let off = |id: i64| (energy(id).unwrap() - at).abs();
        let mut outside: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|&id| mix.track(id).is_some_and(|t| set::steady(t) && t.bpm().is_some()) && off(id) > BAND)
            .collect();
        outside.sort_by(|&a, &b| off(a).total_cmp(&off(b)));
        let nearest = outside[0];
        // Further off, but by less than the vibe's whole reach.
        let further = *outside.iter().find(|&&id| off(id) > off(nearest) + 0.005 && off(id) < off(nearest) + VIBE_REACH - 0.005).unwrap();
        let closeness = HashMap::from([(nearest, 0.0), (further, 1.0)]);
        let mut drafter = drafter(&mix, &curve, &[further, nearest], HashSet::new(), &cancel);
        drafter.lean = Some(Lean { closeness: &closeness, strength: 1.0 });
        assert_eq!(drafter.fresh(0.0, None), Some(nearest));
    }

    #[test]
    fn crate_only_stops_short_and_says_how_short() {
        let (mix, ids) = library(300);
        let crate_ids: Vec<i64> = ids.iter().copied().filter(|&id| (0.45..=0.75).contains(&energy(id).unwrap())).take(8).collect();
        let mut doc = set(120, Shape::Steady);
        doc.crate_only = true;
        doc.crate_tracks = crate_ids.iter().map(|&track| CrateEntry { track, anchor: None }).collect();
        let out = drafted(&mix, &ids, &doc);
        assert!(!out.tracks.is_empty());
        assert!(out.tracks.iter().all(|row| crate_ids.contains(&row.id) && row.mine));
        let end = zeros(&out).last().unwrap() + out.lengths.last().unwrap().unwrap();
        let short = ((120.0 * 60.0 - end) / 60.0).round() as u32;
        assert!(short > 60);
        assert_eq!(out.short_by, Some(short));
        // A cut into a track would be padding.
        assert!((1..out.tracks.len()).all(|row| way_into(&out, row).is_some()));
    }

    #[test]
    fn the_draft_ends_at_the_first_transition_after_the_end() {
        let (mix, ids) = library(400);
        let out = drafted(&mix, &ids, &set(30, Shape::WarmUpPeakClose));
        let zeros = zeros(&out);
        let last = out.tracks.len() - 1;
        // A transition begins where the track it leaves reaches its out point.
        let begins = |row: usize| zeros[row - 1] + way_into(&out, row).unwrap().out_at.0;
        assert!(begins(last) >= 30.0 * 60.0, "the last comes in at or past the end");
        assert!(begins(last - 1) < 30.0 * 60.0, "the one before came in before it");
        assert_eq!(out.short_by, None);
        assert!(out.seams.is_empty());
    }

    #[test]
    fn crate_only_never_pads_a_stretch_to_an_anchor_with_cuts() {
        // One sound and one tempo, so the crate mixes among itself.
        let (mix, ids) = library(600);
        let crate_ids: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| id % 6 == 1 && (0.4..=0.8).contains(&energy(*id).unwrap()))
            .filter(|id| mix.track(*id).and_then(|t| t.bpm()).is_some_and(|bpm| (121.0..127.0).contains(&bpm)))
            .collect();
        let anchor = crate_ids[0];
        let mut doc = set(60, Shape::Steady);
        doc.crate_only = true;
        doc.crate_tracks = crate_ids.iter().map(|&track| CrateEntry { track, anchor: (track == anchor).then_some(20) }).collect();
        let out = drafted(&mix, &ids, &doc);
        let row = out.tracks.iter().position(|row| row.id == anchor).unwrap();
        let cuts = |rows: std::ops::Range<usize>| rows.filter(|&row| way_into(&out, row).is_none()).count();
        assert!(cuts(1..row + 1) <= 1, "the stretch to the anchor is one cut at most");
        assert!(cuts(row + 1..out.tracks.len()) <= 1);
        assert!(out.tracks.iter().all(|row| crate_ids.contains(&row.id)));
        let starts = starts(&out);
        assert!(starts[row] >= 20.0 * 60.0 - EARLY, "{} crate tracks, the anchor at {} s", crate_ids.len(), starts[row]);
        // A crate of all sorts runs out long before an anchor at 90: the
        // stretch to it is still one cut, not cut after cut.
        let crate_ids: Vec<i64> = ids.iter().copied().filter(|&id| (0.4..=0.8).contains(&energy(id).unwrap())).take(12).collect();
        let mut doc = set(120, Shape::Steady);
        doc.crate_only = true;
        doc.crate_tracks = crate_ids.iter().map(|&track| CrateEntry { track, anchor: (track == crate_ids[11]).then_some(90) }).collect();
        let out = drafted(&mix, &ids, &doc);
        let row = out.tracks.iter().position(|row| row.id == crate_ids[11]).unwrap();
        let cuts = (1..=row).filter(|&row| way_into(&out, row).is_none()).count();
        assert!(cuts <= 1, "{cuts} cuts on the way to the anchor");
    }

    #[test]
    fn a_long_set_splits_at_a_calm_smooth_transition() {
        // 130 tracks of 200 s each, every way ok but four smooth.
        let ids: Vec<i64> = (1..=130).collect();
        let mut doc = set(433, Shape::TwoPeaks);
        doc.slot = Some(Slot { start: 10 * 60, end: 10 * 60 + 433, ..Slot::default() });
        doc.tracks = ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
        let smooth = [21, 41, 71, 121];
        let ways = ids[1..]
            .iter()
            .map(|&to| MixWay {
                to,
                score: if smooth.contains(&to) { 0.6 } else { 0.4 },
                out_at: (200.0, 215.0),
                into_at: (0.0, 15.0),
                ..MixWay::default()
            })
            .collect();
        doc.plan = MixPlan { tracks: ids.clone(), ways, ..MixPlan::default() };
        // Rows 20 and 40 are smooth in the first window's middle; the curve
        // is calmer at 40, past the first peak.
        let curve = doc.curve.clone().unwrap();
        assert!(curve.at(8000.0 / 25980.0) < curve.at(4000.0 / 25980.0));
        split_runs(&mut doc);
        assert_eq!(doc.seams, vec![40, 70]);
        assert_eq!(doc.plan.ways.len(), 129, "the ways stay for the clock");
        let runs = stelly_core::sets::render_runs(&doc);
        assert_eq!(runs.iter().map(|run| run.tracks.len()).collect::<Vec<_>>(), vec![40, 30, 60], "a run starts there");
        // Within a run's length, nothing is split.
        doc.tracks.truncate(60);
        split_runs(&mut doc);
        assert!(doc.seams.is_empty());
    }

    /// A set a little short of two runs is split once, not at the start
    /// of every window where the warm-up is calmest.
    #[test]
    fn a_set_of_two_runs_is_split_once() {
        let ids: Vec<i64> = (1..=111).collect();
        let mut doc = set(240, Shape::WarmUpPeakClose);
        doc.tracks = ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
        let ways = ids[1..].iter().map(|&to| MixWay { to, score: 0.8, out_at: (110.0, 125.0), into_at: (0.0, 15.0), ..MixWay::default() }).collect();
        doc.plan = MixPlan { tracks: ids.clone(), ways, ..MixPlan::default() };
        split_runs(&mut doc);
        assert_eq!(doc.seams.len(), 1, "{:?}", doc.seams);
        let runs: Vec<usize> = stelly_core::sets::render_runs(&doc).iter().map(|run| run.tracks.len()).collect();
        assert!(runs.iter().all(|&run| run <= RUN_UP_TO), "{runs:?}");
        // Three runs' worth, three runs.
        let ids: Vec<i64> = (1..=150).collect();
        doc.tracks = ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect();
        let ways = ids[1..].iter().map(|&to| MixWay { to, score: 0.8, out_at: (80.0, 95.0), into_at: (0.0, 15.0), ..MixWay::default() }).collect();
        doc.plan = MixPlan { tracks: ids.clone(), ways, ..MixPlan::default() };
        split_runs(&mut doc);
        assert_eq!(doc.seams.len(), 2, "{:?}", doc.seams);
        let runs: Vec<usize> = stelly_core::sets::render_runs(&doc).iter().map(|run| run.tracks.len()).collect();
        assert!(runs.iter().all(|&run| run <= RUN_UP_TO), "{runs:?}");
    }

    /// Kept rows next to each other with no way between them, one an edit
    /// left, are joined by their best way when the set is drafted again.
    #[test]
    fn kept_neighbours_without_a_way_get_one() {
        let (mix, ids) = library(300);
        let a = middling(&mix, &ids, &[]);
        let scale = bridges::Scales::default().of(&mix);
        let b = *ids
            .iter()
            .find(|&&b| b != a && bridges::ways(&mix, scale, a, b, None, None, false, 1).is_ok_and(|ways| !ways.is_empty()))
            .expect("a track that mixes out of it");
        let mut doc = set(30, Shape::Steady);
        doc.tracks = vec![SetTrack { id: a, open: false, ..SetTrack::default() }, SetTrack { id: b, open: false, ..SetTrack::default() }];
        doc.lengths = vec![Some(300.0); 2];
        doc.plan = MixPlan { tracks: vec![a, b], ..MixPlan::default() };
        let out = drafted(&mix, &ids, &doc);
        let row = out.tracks.iter().position(|row| row.id == b).unwrap();
        assert_eq!(out.tracks[row - 1].id, a);
        assert!(way_into(&out, row).is_some(), "a way planned between them");
    }

    /// A transition called fine is forgotten by the draft once its two
    /// tracks are no longer neighbours, and kept while they are.
    #[test]
    fn a_draft_forgets_fine_pairs_it_parts() {
        let (mix, ids) = library(300);
        let a = middling(&mix, &ids, &[]);
        let scale = bridges::Scales::default().of(&mix);
        let b = *ids
            .iter()
            .find(|&&b| b != a && bridges::ways(&mix, scale, a, b, None, None, false, 1).is_ok_and(|ways| !ways.is_empty()))
            .expect("a track that mixes out of it");
        let mut doc = set(30, Shape::Steady);
        doc.tracks = vec![
            SetTrack { id: a, open: false, ..SetTrack::default() },
            SetTrack { id: b, open: false, ..SetTrack::default() },
            SetTrack { id: 200, open: true, ..SetTrack::default() },
        ];
        doc.lengths = vec![Some(300.0); 3];
        doc.plan = MixPlan { tracks: vec![a, b, 200], ..MixPlan::default() };
        doc.fine = vec![(a, b), (b, 200)];
        let space: Vec<i64> = ids.iter().copied().filter(|&id| id != 200).collect();
        let out = drafted(&mix, &space, &doc);
        assert!(out.tracks.windows(2).any(|pair| pair[0].id == a && pair[1].id == b), "the locked pair kept together");
        assert_eq!(out.fine, vec![(a, b)]);
    }

    /// Prep's swap picker asks `/api/mix/between` at the run's tempo for a
    /// track to swap in between two rows inside a run. Each bridge it
    /// answers is the pair of ways the set plans once the track is swapped
    /// in, and it is rated as the timeline rates those two transitions,
    /// the best rated first: what it said is what the timeline then shows.
    #[test]
    fn a_swap_is_weighed_as_the_set_then_plans_it() {
        use stelly_core::mixing::{bridge_level, level};
        let (mix, ids) = library(400);
        let scale = bridges::Scales::default().of(&mix);
        let doc = drafted(&mix, &ids, &set(90, Shape::Steady));
        // A row deep in a run, its run starting at another tempo than the
        // row before it plays at its own, with a row after it.
        let bpm = |id: i64| mix.track(id).and_then(|track| track.bpm()).unwrap();
        let rows: Vec<usize> = (2..doc.tracks.len() - 1)
            .filter(|&row| way_into(&doc, row - 1).is_some() && way_into(&doc, row).is_some())
            .filter(|&row| {
                let first = doc.run_first(row - 1).unwrap();
                (bpm(first) / bpm(doc.tracks[row - 1].id) - 1.0).abs() > 0.01
            })
            .collect();
        assert!(!rows.is_empty(), "a row inside a run held off its track's own tempo");
        let mut weighed = 0;
        for row in rows {
            let (from, swapped, to) = (doc.tracks[row - 1].id, doc.tracks[row].id, doc.tracks[row + 1].id);
            let tempo = Some(bpm(doc.run_first(row - 1).unwrap()));
            let ask = bridges::Ask {
                from: Some(from),
                to: Some(to),
                stretch: SET_STRETCH,
                tempo,
                limit: 8,
                except: doc.tracks.iter().map(|row| row.id).collect(),
                only: None,
            };
            let found = bridges::between(&mix, scale, &ask).unwrap();
            let levels: Vec<_> = found.iter().map(|bridge| bridge_level(bridge, true, true)).collect();
            assert!(levels.windows(2).all(|pair| pair[0] <= pair[1]), "best rated first: {levels:?}");
            for bridge in &found {
                assert!(bridge.fits(true, true), "{} mixes in and out at the run's tempo", bridge.track_id);
                // Swapped in as the server does it: put in, the old one
                // taken out, each edit's dropped ways planned again.
                let mut after = doc.clone();
                for edit in [SetEdit::Place { track: bridge.track_id, at: row, stellys: false }, SetEdit::Remove { track: swapped }] {
                    let before = after.clone();
                    after.apply(edit).unwrap();
                    fill_dropped(&mix, scale, &before, &mut after);
                }
                let at = after.tracks.iter().position(|row| row.id == bridge.track_id).unwrap();
                let (into, out) = (way_into(&after, at).cloned(), way_into(&after, at + 1).cloned());
                assert_eq!(bridge.into, into, "the way into {}", bridge.track_id);
                assert_eq!(bridge.out, out, "the way out of {}", bridge.track_id);
                let worse = [&into, &out].into_iter().flatten().map(|way| level(Some(way), None)).max();
                assert_eq!(Some(bridge_level(bridge, true, true)), worse);
                weighed += 1;
            }
        }
        assert!(weighed >= 5, "only {weighed} bridges weighed");
    }

    /// An edit that puts a track in or takes one out plans the ways it
    /// dropped in the same edit, through `mixes::edit_set`.
    #[test]
    fn an_edit_plans_the_ways_it_dropped() {
        use crate::mixes::{edit_set, Saved};
        use diesel::Connection;
        let (mix, ids) = library(300);
        let scale = bridges::Scales::default().of(&mix);
        let mut doc = drafted(&mix, &ids, &set(60, Shape::Steady));
        // A drafted run of three in a row, whose ends mix with each other.
        let (row, c) = (1..doc.tracks.len() - 1)
            .filter(|&row| way_into(&doc, row).is_some() && way_into(&doc, row + 1).is_some())
            .find_map(|row| {
                let (a, c) = (doc.tracks[row - 1].id, doc.tracks[row + 1].id);
                bridges::ways(&mix, scale, a, c, None, None, false, 1).ok().filter(|ways| !ways.is_empty()).map(|_| (row, c))
            })
            .expect("a run of three");
        let b = doc.tracks[row].id;
        let conn = &mut diesel::SqliteConnection::establish(":memory:").unwrap();
        crate::db::ensure_schema(conn).unwrap();
        let made = crate::mixes::new_set(conn, 1, "Friday", doc.slot.clone(), Shape::Steady, 10).unwrap();
        doc.id = made.id;
        let Saved::Done(saved) = crate::mixes::save_set(conn, 1, &doc, made.revision, &crate::mixes::NoPlanning).unwrap() else { panic!("stale") };
        let planning = Planning { mix: std::sync::Arc::new(mix), scale, fills: true };
        let mix = &planning.mix;
        let Saved::Done(removed) = edit_set(conn, 1, saved.id, saved.revision, SetEdit::Remove { track: b }, &planning).unwrap() else {
            panic!("stale")
        };
        let at = removed.tracks.iter().position(|row| row.id == c).unwrap();
        assert!(way_into(&removed, at).is_some(), "the way into {c} planned again");
        assert_eq!(removed.plan.ways.len(), saved.plan.ways.len() - 1);
        // Put back where it was, it is mixed in both ways where they mix.
        let Saved::Done(placed) = edit_set(conn, 1, removed.id, removed.revision, SetEdit::Place { track: b, at: row, stellys: false }, &planning).unwrap() else {
            panic!("stale")
        };
        // At the tempo of the run each is in, as the editor ranks them.
        let mixes = |row: usize| {
            let from = placed.tracks[row].id;
            let tempo = placed.run_first(row).filter(|&first| first != from).and_then(|first| mix.track(first)?.bpm());
            bridges::ways(mix, scale, from, placed.tracks[row + 1].id, tempo, None, false, 1).is_ok_and(|ways| !ways.is_empty())
        };
        assert_eq!(placed.tracks[row].id, b);
        assert_eq!(way_into(&placed, row).is_some(), mixes(row - 1));
        assert_eq!(way_into(&placed, row + 1).is_some(), mixes(row));
    }

    /// A set with a cut is written for old apps and the export as a plan
    /// with a way into every track, the cut a way that cuts, which renders;
    /// a later write without the library keeps it.
    #[test]
    fn a_track_put_in_or_moved_has_its_own_length() {
        let (mix, ids) = library(30);
        let mix = std::sync::Arc::new(mix);
        let doc = drafted(&mix, &ids[5..], &set(20, Shape::Steady));
        let long = |id: i64| mix.track(id).map(|track| track.analysis.seconds);
        let planner = Planning { scale: bridges::Scales::default().of(&mix), mix: mix.clone(), fills: true };
        for (track, at) in [(ids[0], 1), (doc.tracks[0].id, 2)] {
            let mut after = doc.clone();
            after.apply(SetEdit::Place { track, at, stellys: false }).unwrap();
            crate::mixes::Planner::fill(&planner, &doc, &mut after);
            assert_eq!(after.lengths[after.row_of(track).unwrap()], long(track));
            assert!(long(track).is_some());
        }
    }

    #[test]
    fn a_set_with_a_cut_is_written_as_a_plan_that_renders() {
        use crate::mixes::{edit_set, get, save_set, NoPlanning, Saved};
        use diesel::Connection;
        let (mix, ids) = library(300);
        let scale = bridges::Scales::default().of(&mix);
        let mut doc = drafted(&mix, &ids, &set(40, Shape::Steady));
        assert!(doc.tracks.len() >= 3);
        // A cut into the third track.
        let cut = doc.tracks[2].id;
        doc.plan.ways.retain(|way| way.to != cut);
        let conn = &mut diesel::SqliteConnection::establish(":memory:").unwrap();
        crate::db::ensure_schema(conn).unwrap();
        let made = crate::mixes::new_set(conn, 1, "Friday", doc.slot.clone(), Shape::Steady, 10).unwrap();
        doc.id = made.id;
        let planning = Planning { mix: std::sync::Arc::new(mix), scale, fills: false };
        let Saved::Done(saved) = save_set(conn, 1, &doc, made.revision, &planning).unwrap() else { panic!("stale") };
        assert!(!saved.plan.ways.iter().any(|way| way.to == cut), "the set keeps its cut");
        let plan = get(conn, 1, made.id).unwrap().unwrap().plan.unwrap();
        assert_eq!(plan.ways.len() + 1, plan.tracks.len());
        let into = plan.ways.iter().find(|way| way.to == cut).unwrap();
        assert_eq!(into.blend, Some(stelly_core::api::Blend::Cut));
        let request = |plan: &MixPlan| -> crate::render::RenderRequest { serde_json::from_value(serde_json::to_value(plan).unwrap()).unwrap() };
        crate::render::renders(&planning.mix, &request(&plan)).expect("it renders");
        // Locked without the library at hand, the cut's way stays.
        let edit = SetEdit::Lock { track: cut, open: false };
        let Saved::Done(_) = edit_set(conn, 1, made.id, saved.revision, edit, &NoPlanning).unwrap() else { panic!("stale") };
        let again = get(conn, 1, made.id).unwrap().unwrap().plan.unwrap();
        assert_eq!(again.ways, plan.ways);
    }

    /// The progress heard moves on as the night is planned, chunk by
    /// chunk, never back, not only once a stretch to a kept track is done.
    #[test]
    fn progress_moves_on_chunk_by_chunk() {
        let (mix, ids) = library(400);
        let heard = std::cell::RefCell::new(Vec::new());
        draft(&mix, &energy, &ids, &set(60, Shape::Steady), None, None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|done| heard.borrow_mut().push(done)).unwrap();
        let heard = heard.into_inner();
        assert!(heard.len() >= 4, "{heard:?}");
        assert!(heard.windows(2).all(|pair| pair[0] <= pair[1]), "{heard:?}");
        assert!(heard.iter().all(|done| (0.0..1.0).contains(done)), "{heard:?}");
        assert!(*heard.last().unwrap() > 0.5, "{heard:?}");
    }

    /// An album at a tempo of its own is left out, and that said, rather than
    /// cut into and out of; one that mixes goes in where it does.
    #[test]
    fn a_source_that_mixes_nowhere_stays_out_and_is_said() {
        let (mut entries, ids) = (synthetic(3000, 5), (1..=3000).collect::<Vec<i64>>());
        let mut rng = StdRng::seed_from_u64(9);
        let genre = near(&[0.0; DIMENSIONS], 2.0, &mut rng);
        entries.extend((1..=8).map(|id| (5000 + id, track(5000 + id as usize, 97.0, 240.0, &genre, &mut rng))));
        let mix = Mix::new(entries);
        let mut doc = set(60, Shape::Steady);
        doc.sources = vec![Source { name: "Slow".into(), count: 2, ..source() }, Source { name: "Quick".into(), count: 2, id: "2".into(), ..source() }];
        let near: Vec<i64> = drafted(&mix, &ids, &set(60, Shape::Steady)).tracks.iter().skip(1).step_by(2).map(|row| row.id).collect();
        let sources = vec![(2u8, (5001..=5008).collect()), (2u8, near.clone())];
        let asked = Asked { sources: &sources, ..Asked::default() };
        let out = draft(&mix, &energy, &ids, &doc, None, None, &asked, &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        assert!(out.tracks.iter().all(|row| row.id < 5000));
        assert_eq!(missed_words(&asked.missed.borrow()).as_deref(), Some("Nothing from Slow mixes anywhere in this night"));
        for row in 1..out.tracks.len() {
            let theirs = |row: usize| out.tracks.get(row).is_some_and(|row| near.contains(&row.id));
            if theirs(row) || theirs(row - 1) {
                assert!(way_into(&out, row).is_some_and(|way| way.score >= OK_FROM), "row {row}");
            }
        }
        assert_eq!(missed_words(&[("A".into(), 1, 3), ("B".into(), 2, 3)]).as_deref(), Some("1 of 3 from A mixes in; 2 of 3 from B mix in"));
    }

    fn source() -> Source {
        Source { kind: stelly_core::sets::SourceKind::Album, id: "1".into(), name: String::new(), count: 2 }
    }

    /// What the person put past the end of the night stays when a source's
    /// tracks go in, and is said.
    #[test]
    fn a_source_costs_the_person_none_of_their_own_past_the_end() {
        let (mix, ids) = library(3000);
        let doc = set(60, Shape::Steady);
        let near: Vec<i64> = drafted(&mix, &ids, &doc).tracks.iter().skip(1).step_by(2).map(|row| row.id).collect();
        let mut own: Vec<i64> = Vec::new();
        for _ in 0..4 {
            let not: Vec<i64> = near.iter().chain(&own).copied().collect();
            own.push(middling(&mix, &ids, &not));
        }
        let mut pinned = doc.clone();
        pinned.crate_tracks = own.iter().zip([50, 55, 61, 70]).map(|(&track, anchor)| CrateEntry { track, anchor: Some(anchor) }).collect();
        let mut locked = doc.clone();
        locked.tracks = own.iter().zip([50, 55, 61, 70]).map(|(&id, at)| SetTrack { id, open: false, asked_at: Some(at), ..SetTrack::default() }).collect();
        locked.lengths = vec![Some(240.0); 4];
        let sources = vec![(2u8, near)];
        for doc in [pinned, locked] {
            let asked = Asked { sources: &sources, ..Asked::default() };
            let out = draft(&mix, &energy, &ids, &doc, None, None, &asked, &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
            let there = own.iter().filter(|&&id| out.tracks.iter().any(|row| row.id == id)).count();
            assert_eq!(there, 4, "{:?}", out.tracks);
            assert!(over_words(&out).is_some_and(|words| words.starts_with("Your tracks go on for ")), "{:?}", over_words(&out));
        }
        assert_eq!(over_words(&drafted(&mix, &ids, &doc)), None);
    }

    /// Of an artist's tracks, the draft takes as many as the set asks and no
    /// more, and none from a source it can't use.
    #[test]
    fn a_few_of_a_sources_tracks_go_in() {
        let (mix, ids) = library(3000);
        let doc = set(60, Shape::Steady);
        // An artist of the night's own sound and tempo.
        let artist: Vec<i64> = drafted(&mix, &ids, &doc).tracks.iter().skip(1).step_by(2).map(|row| row.id).collect();
        let rest = &ids;
        let sources = vec![(2u8, artist.to_vec())];
        let out = draft(&mix, &energy, rest, &doc, None, None, &Asked { sources: &sources, ..Asked::default() }, &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        let taken = out.tracks.iter().filter(|row| artist.contains(&row.id)).count();
        assert_eq!(taken, 2, "{:?}", out.tracks.iter().map(|row| row.id).collect::<Vec<_>>());
        // Spread: one in each half of the hour.
        let zeros = zeros(&out);
        let at: Vec<f64> = out.tracks.iter().zip(&zeros).filter(|(row, _)| artist.contains(&row.id)).map(|(_, zero)| zero / 60.0).collect();
        assert!(at[0] < 30.0 && at[1] >= 30.0, "{at:?}");
        let picks = source_picks(&mix, &energy, doc.curve.as_ref().unwrap(), &HashSet::new(), &[(3, artist.clone()), (5, vec![])]);
        assert_eq!(picks.len(), 3);
        assert!(picks.iter().all(|id| artist.contains(id)));
    }

    /// No run is looked for into a track out of the tempo reach of the one
    /// it starts from: none is ever found.
    #[test]
    fn no_run_into_a_track_at_another_tempo() {
        let (mix, ids) = library(300);
        let bpm = |id: i64| mix.track(id).and_then(|track| track.bpm()).unwrap();
        let from = ids[0];
        let far = *ids.iter().find(|&&id| !reaches(bpm(from), bpm(id))).expect("a track at another tempo");
        assert_eq!(bridge_in_band(&mix, &energy, &ids, from, Some(far), 20.0, (0.0, 1.0), &[]), None);
    }

    /// A draft keeps what it measured of its bands for the next, which,
    /// with the same pool, drafts the same night from it.
    #[test]
    fn band_scales_are_kept_for_the_next_draft() {
        let (mix, ids) = library(400);
        let doc = set(60, Shape::WarmUpPeakClose);
        let scales = BandScales::default();
        let keeping = Keeping { scales: &scales, pairs: None };
        let first = draft(&mix, &energy, &ids, &doc, None, None, &Asked::default(), &keeping, &AtomicBool::new(false), &|_| {}).unwrap();
        let kept = scales.0.lock().unwrap().1.len();
        assert!(kept > 0);
        let again = draft(&mix, &energy, &ids, &doc, None, None, &Asked::default(), &keeping, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(scales.0.lock().unwrap().1.len(), kept, "nothing measured again");
        assert_eq!(first.tracks, again.tracks);
    }

    /// The pairs' sounds are kept for the library they were weighed in, and
    /// started again for another, whose tracks are elsewhere; a draft with
    /// them kept drafts what one without them does.
    #[test]
    fn pairs_are_kept_for_one_library() {
        let (mix, ids) = library(300);
        let mix = std::sync::Arc::new(mix);
        let kept = Kept::default();
        let doc = set(45, Shape::Steady);
        let plain = draft(&mix, &energy, &ids, &doc, None, None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}).unwrap();
        let keeping = kept.for_mix(&mix);
        let with = draft(&mix, &energy, &ids, &doc, None, None, &Asked::default(), &keeping, &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(plain.tracks, with.tracks);
        let pairs = keeping.pairs.clone().unwrap();
        assert!(!pairs.is_empty());
        assert!(std::sync::Arc::ptr_eq(&pairs, kept.for_mix(&mix).pairs.as_ref().unwrap()));
        let (other, _) = library(300);
        let other = std::sync::Arc::new(other);
        assert!(kept.for_mix(&other).pairs.unwrap().is_empty(), "another library: started again");
    }

    #[test]
    fn a_cancelled_draft_returns_cancelled() {
        let (mix, ids) = library(100);
        let doc = set(30, Shape::Steady);
        assert_eq!(draft(&mix, &energy, &ids, &doc, None, None, &Asked::default(), &Keeping::none(), &AtomicBool::new(true), &|_| {}), Err(Drafted::Cancelled));
        // A set with no slot has nothing to draft towards.
        let unslotted = SetDoc { slot: None, ..doc };
        assert_eq!(draft(&mix, &energy, &ids, &unslotted, None, None, &Asked::default(), &Keeping::none(), &AtomicBool::new(false), &|_| {}), Ok(unslotted));
    }
}
