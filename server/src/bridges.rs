//! The tracks that go between two of a mix's: what `/api/mix/between` ranks
//! when a track of a mix is replaced, or one put in between two.
//!
//! A track C goes between A and B when A mixes into C and C into B, each by
//! the best way stelly-mix finds between the two, its tempo within reach of
//! the one before. The candidates are A's best few hundred ways out, the
//! same ranking `/api/mix/next` answers with, each then weighed against B
//! alone, which is a handful of phrase pairs rather than a pass over the
//! library. With no A, at the start of a mix, every track is weighed against
//! B, one pass over the library as a ranking of ways out is; with no B, at
//! its end, A's ways out are the answer.
//!
//! The two ways make one score as their geometric mean: in the same order as
//! their product, so a bridge is held back by its weaker join as a listener
//! hears it, a great way in not making up for a clumsy way out as a mean
//! would let it, and still on the scale of one way's score, so a bridge's
//! reads beside the ways the mix already has. They are ranked first by how
//! the weaker of the two is rated, though, `mixing::bridge_level`: a mean
//! still lifts a risky way out over the line when the way in is great, and
//! once the track is in, the timeline rates each transition on its own.
//!
//! In a run held at one tempo, a set's or a mix's, both ways are weighed at
//! the run's tempo, asked for as `tempo`, so they are the ways the set plans
//! once the track is in, scored as they will play.
//!
//! stelly-mix weighs how alike two phrases sound against what a good match
//! is in the library, a scale it measures once over the library and keeps
//! to itself. Weighing one pair outside its ranking wants that scale, so it
//! is measured here the same way over the same tracks in the same order,
//! which comes out the same for the library as read, and is kept while the
//! library grows by a little: see `Scales`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use stelly_core::api::{Blend, MixBridge, MixFillRequest, MixOnward, MixOnwardRequest, MixPlan, MixSpot, MixWay, MIX_ONWARD_TRACKS, SET_STRETCH};
use stelly_core::mixing::{bridge_level, LONGEST_PICK, OK_FROM};
use stelly_mix::api::Way;
use stelly_mix::library::Track;
use stelly_mix::mix::Mix;
use stelly_mix::set;
use stelly_mix::transitions::{self, PairCache, SoundScale};

/// How many of A's ways out are weighed against B: past a few hundred a way
/// in scores too little for any way out to make a good bridge of it.
pub const CANDIDATES: usize = 300;

/// The library grown by more than this share of itself since its scale was
/// measured has it measured again. stelly-mix keeps its own as it was when
/// the library was read, however much is added; this follows it closely
/// enough without measuring on every ask while analyses come in.
const REMEASURE: f64 = 0.02;

/// What is asked: the tracks either side, how far a tempo may move, how many
/// bridges, the tracks not to suggest, and, instead of a ranking, the tracks
/// to weigh there by name.
#[derive(Debug, Default)]
pub struct Ask {
    pub from: Option<i64>,
    pub to: Option<i64>,
    /// Percent, as `/api/mix/next` takes it.
    pub stretch: f64,
    /// The tempo the run plays at, when it is not `from`'s own: that of the
    /// first track of the run `from` is in.
    pub tempo: Option<f64>,
    pub limit: usize,
    pub except: HashSet<i64>,
    pub only: Option<Vec<i64>>,
}

/// Why nothing could be answered.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// Neither side asked for.
    Nowhere,
    /// A side that has no mix analysis.
    Unknown(i64),
    /// No run of tracks reaches the end asked for.
    NoWay,
}

/// The library's sound scale, measured once and kept while the library is
/// about the size it was then.
#[derive(Default)]
pub struct Scales(Mutex<Option<(usize, SoundScale)>>);

/// Whether a library of `now` tracks is near enough one of `measured` that
/// a scale measured over that one stands for it: within `REMEASURE`.
pub fn same_library(measured: usize, now: usize) -> bool {
    (now as f64 - measured as f64).abs() <= REMEASURE * measured.max(1) as f64
}

impl Scales {
    /// The scale of `mix`, measured again only when it has grown or shrunk
    /// by more than `REMEASURE` since. Measured under the lock, so two asks
    /// at once measure it once.
    pub fn of(&self, mix: &Mix) -> SoundScale {
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let len = mix.len();
        if let Some((measured, scale)) = *held {
            if same_library(measured, len) {
                return scale;
            }
        }
        let tracks = library(mix);
        let refs: Vec<&Track> = tracks.iter().map(|(_, track)| *track).collect();
        let scale = SoundScale::of(&refs);
        *held = Some((len, scale));
        scale
    }
}

/// Every track of the library with its id, in the library's own order.
fn library(mix: &Mix) -> Vec<(i64, &Track)> {
    mix.summaries().into_iter().filter_map(|summary| Some((summary.id, mix.track(summary.id)?))).collect()
}

/// stelly-mix's way as the app reads it, field for field.
pub fn wire(way: Way) -> MixWay {
    MixWay {
        to: way.to,
        score: way.score,
        sound: way.sound,
        ratio: way.ratio,
        key_steps: way.key_steps,
        energy: way.energy,
        out: way.out,
        out_at: way.out_at,
        into: way.into,
        into_at: way.into_at,
        drop_lands: way.drop_lands,
        cuts_drop: way.cuts_drop,
        blend: way.blend.map(|blend| match blend {
            transitions::Blend::BassSwap => Blend::BassSwap,
            transitions::Blend::Crossfade => Blend::Crossfade,
            transitions::Blend::Cut => Blend::Cut,
        }),
    }
}

/// The app's way as stelly-mix's, field for field, as the render takes it.
pub fn unwire(way: &MixWay) -> Way {
    Way {
        to: way.to,
        score: way.score,
        sound: way.sound,
        ratio: way.ratio,
        key_steps: way.key_steps,
        energy: way.energy,
        out: way.out,
        out_at: way.out_at,
        into: way.into,
        into_at: way.into_at,
        drop_lands: way.drop_lands,
        cuts_drop: way.cuts_drop,
        blend: way.blend.and_then(|blend| match blend {
            Blend::BassSwap => Some(transitions::Blend::BassSwap),
            Blend::Crossfade => Some(transitions::Blend::Crossfade),
            Blend::Cut => Some(transitions::Blend::Cut),
            Blend::Unknown => None,
        }),
    }
}

/// The best way from `from` into `to`, known to the app as `to_id`, as
/// `/api/mix/next` would rank it among the others, or none when the two do
/// not mix: too far apart in tempo, or in sound, or one recording twice.
pub fn way(from: &Track, to: &Track, to_id: i64, options: &transitions::Options) -> Option<MixWay> {
    let found = transitions::from(from, std::slice::from_ref(&to), options);
    found.first().map(|transition| wire(Way::of(transition, from, to, to_id)))
}

/// A way that cuts from `from`'s last phrase into `to`'s first, which a
/// set has nothing better for: what an old app or an export renders at a
/// set's cut. None when either has no phrases.
pub fn cut(mix: &Mix, from: i64, to: i64) -> Option<MixWay> {
    let (playing, next) = (mix.track(from)?, mix.track(to)?);
    let out = playing.segments.len().checked_sub(1)?;
    next.segments.first()?;
    let ratio = match (playing.bpm(), next.bpm()) {
        (Some(from), Some(to)) if from > 0.0 => transitions::fold(to / from),
        _ => 1.0,
    };
    let transition = transitions::Transition {
        to: 0,
        out,
        into: 0,
        score: 0.0,
        sound: 0.0,
        ratio,
        key_steps: None,
        energy: None,
        drop_lands: None,
        cuts_drop: false,
        blend: Some(transitions::Blend::Cut),
    };
    Some(wire(Way::of(&transition, playing, next, to)))
}

/// The ways from `from` into `to`, every phrase pair that mixes, best first,
/// at most `count`. `tempo` is the tempo they are judged against, `from`'s
/// own when absent, so a run that plays at another tempo asks for it; with
/// `after`, only the ways that leave `from` after that second of it. With
/// `soonest`, the best way out of each phrase of `from` instead, the one
/// leaving soonest first, the better of two leaving together, so that the
/// nearest way out is never left out for scoring lower: what Mix now asks.
#[allow(clippy::too_many_arguments)]
pub fn ways(
    mix: &Mix,
    scale: SoundScale,
    from: i64,
    to: i64,
    tempo: Option<f64>,
    after: Option<f64>,
    soonest: bool,
    count: usize,
) -> Result<Vec<MixWay>, Refused> {
    let track = |id: i64| mix.track(id).ok_or(Refused::Unknown(id));
    let (playing, next) = (track(from)?, track(to)?);
    let options = transitions::Options { tempo, sound: scale, ..Default::default() };
    // The way's own `to` is the id it is given, the place in a library of
    // one is of no use.
    let found = transitions::pairs(playing, next, 0, &options, after);
    let wired = |transition| wire(Way::of(transition, playing, next, to));
    if !soonest {
        return Ok(found.iter().take(count).map(wired).collect());
    }
    // The pairs come best first, so the first out of a phrase is its best.
    let mut seen = HashSet::new();
    let mut ways: Vec<MixWay> = found.iter().filter(|transition| seen.insert(transition.out)).map(wired).collect();
    ways.sort_by(|a, b| a.out_at.0.total_cmp(&b.out_at.0).then(b.score.total_cmp(&a.score)));
    ways.truncate(count);
    Ok(ways)
}

/// The most tracks a fill may put between its two.
pub const FILL_BETWEEN_MOST: usize = 20;

/// Why `ask` cannot be planned as it stands, if so: a count of tracks
/// between past what a plan holds, or a stretch that is not a percentage.
pub fn check_fill(ask: &MixFillRequest) -> Result<(), String> {
    if ask.between > FILL_BETWEEN_MOST {
        return Err(format!("between must be at most {FILL_BETWEEN_MOST} tracks, not {}", ask.between));
    }
    if !ask.stretch.is_finite() || ask.stretch < 0.0 {
        return Err(format!("stretch must be a percentage of zero or more, not {}", ask.stretch));
    }
    Ok(())
}

/// The run `ask` wants, from `ask.from` to `ask.to` through `ask.between`
/// tracks, every transition at the first's tempo, `like` the library's
/// likeness to a description in the library's own order when there is one.
/// `NoWay` when no run gets there within the stretch allowed.
pub fn fill(mix: &Mix, ask: &MixFillRequest, like: Option<Vec<f64>>) -> Result<MixPlan, Refused> {
    fill_over(&library(mix), ask, like, None, None, None)
}

/// `fill` over `among` alone, with the run's two ends: what a set's draft
/// plans a stretch from, the tracks whose energy suits it there. `like`
/// leans the run towards the tracks it rates higher, see `liked`.
/// `sound`, measured already over a library `among` is part of, saves
/// measuring it over `among`, most of a short plan's time.
/// `tempo`, where given, is the one the run plays at, every track
/// stretched to it: see `set::Options::tempo`.
pub fn fill_among(
    mix: &Mix,
    ask: &MixFillRequest,
    among: &[i64],
    like: Option<&dyn Fn(i64) -> f64>,
    sound: Option<SoundScale>,
    tempo: Option<f64>,
    pairs: Option<&Arc<PairCache>>,
) -> Result<MixPlan, Refused> {
    let entries = subset(mix, among, &[ask.from, ask.to]);
    let like = like.map(|like| liked(&entries, like));
    fill_over(&entries, ask, like, sound, tempo, pairs)
}

/// A run from `from` that plays for `seconds`, over `among` alone with
/// `from`, every transition at its tempo within `stretch` percent and none
/// into `avoid`: the longest there is when `among` runs out first. It ends
/// on the first transition at or past `seconds`, as a set does.
/// `like` leans the run towards the tracks it rates higher, see `liked`.
#[allow(clippy::too_many_arguments)]
pub fn onward_among(
    mix: &Mix,
    from: i64,
    among: &[i64],
    seconds: f64,
    avoid: &[i64],
    stretch: f64,
    like: Option<&dyn Fn(i64) -> f64>,
    sound: Option<SoundScale>,
    tempo: Option<f64>,
    pairs: Option<&Arc<PairCache>>,
) -> Result<MixPlan, Refused> {
    let entries = subset(mix, among, &[from]);
    let place = |id: i64| entries.iter().position(|(other, _)| *other == id);
    let first = place(from).ok_or(Refused::Unknown(from))?;
    let tracks: Vec<&Track> = entries.iter().map(|(_, track)| *track).collect();
    let options = set::Options {
        seconds,
        max_stretch: stretch / 100.0,
        avoid: avoid.iter().filter_map(|&id| place(id)).collect(),
        like: like.map(|like| liked(&entries, like)),
        sound,
        tempo,
        pairs: pairs.cloned(),
        ..Default::default()
    };
    let plan = set::plan(&tracks, first, &options).ok_or(Refused::NoWay)?;
    Ok(wired(&entries, &plan))
}

/// stelly-mix's own: a like under this leaves the track out; mirrored. The
/// test below (`a_like_at_the_floor_leaves_no_track_out`) only catches
/// stelly-mix's floor rising above 0.6, not falling under it.
/// Source: `LIKE_FLOOR` in stelly-mix/src/set.rs (the path-patched stelly-mix crate), private there.
pub const LIKE_FLOOR: f64 = 0.6;
/// stelly-mix's own: what a like adds to each step's score, times the like.
/// Source: `LIKE_WEIGHT` in stelly-mix/src/set.rs, private there; change both together.
pub const LIKE_WEIGHT: f64 = 0.3;

/// What a plan over the whole of `mix` is to be given as its likeness for
/// `refused` to be left out of it: `like`, or else as much for every other
/// track, which leans it nowhere, see `LIKE_FLOOR`.
pub fn leaving_out(mix: &Mix, refused: &HashSet<i64>, like: Option<Vec<f64>>) -> Option<Vec<f64>> {
    if refused.is_empty() {
        return like;
    }
    let tracks = library(mix);
    let like = like.unwrap_or_else(|| vec![LIKE_FLOOR; tracks.len()]);
    Some(tracks.iter().zip(like).map(|((id, _), like)| if refused.contains(id) { 0.0 } else { like }).collect())
}

/// `like` of each of `entries`, in their order, raised to `LIKE_FLOOR` so it
/// is a lean and never a filter.
fn liked(entries: &[(i64, &Track)], like: &dyn Fn(i64) -> f64) -> Vec<f64> {
    entries.iter().map(|(id, _)| like(*id).max(LIKE_FLOOR)).collect()
}

/// The library's tracks in `among` or `ends`, in the library's own order.
fn subset<'a>(mix: &'a Mix, among: &[i64], ends: &[i64]) -> Vec<(i64, &'a Track)> {
    let wanted: HashSet<i64> = among.iter().chain(ends).copied().collect();
    library(mix).into_iter().filter(|(id, _)| wanted.contains(id)).collect()
}

fn fill_over(
    entries: &[(i64, &Track)],
    ask: &MixFillRequest,
    like: Option<Vec<f64>>,
    sound: Option<SoundScale>,
    tempo: Option<f64>,
    pairs: Option<&Arc<PairCache>>,
) -> Result<MixPlan, Refused> {
    let place = |id: i64| entries.iter().position(|(other, _)| *other == id).ok_or(Refused::Unknown(id));
    let (first, last) = (place(ask.from)?, place(ask.to)?);
    let tracks: Vec<&Track> = entries.iter().map(|(_, track)| *track).collect();
    let options = set::Options {
        max_stretch: ask.stretch / 100.0,
        like,
        avoid: ask.avoid.iter().filter_map(|&id| place(id).ok()).collect(),
        sound,
        tempo,
        pairs: pairs.cloned(),
        ..Default::default()
    };
    let plan = set::bridge(&tracks, first, last, ask.between, &options).ok_or(Refused::NoWay)?;
    Ok(wired(entries, &plan))
}

/// stelly-mix's plan over `entries` as the app reads it, by track id.
fn wired(entries: &[(i64, &Track)], plan: &set::Plan) -> MixPlan {
    let ways = plan
        .tracks
        .windows(2)
        .zip(&plan.transitions)
        .map(|(pair, transition)| wire(Way::of(transition, entries[pair[0]].1, entries[pair[1]].1, entries[pair[1]].0)))
        .collect();
    MixPlan {
        tracks: plan.tracks.iter().map(|&i| entries[i].0).collect(),
        ways,
        seconds: plan.seconds,
        mean_score: plan.mean_score(),
    }
}

/// The two ways' scores as one, see the module's comment; a side with no
/// track is left out, and a way below nothing counts as nothing.
pub fn combined(into: Option<f64>, out: Option<f64>) -> f64 {
    match (into, out) {
        (Some(into), Some(out)) => (into.max(0.0) * out.max(0.0)).sqrt(),
        (Some(one), None) | (None, Some(one)) => one.max(0.0),
        (None, None) => 0.0,
    }
}

/// The bridges `ask` wants, best first, or the tracks it names, in its
/// order, each with what is known of its ways; a named track with no mix
/// analysis is left out. `scale` is the library's, see `Scales`.
pub fn between(mix: &Mix, scale: SoundScale, ask: &Ask) -> Result<Vec<MixBridge>, Refused> {
    let side = |id: Option<i64>| -> Result<Option<(i64, &Track)>, Refused> {
        id.map(|id| mix.track(id).map(|track| (id, track)).ok_or(Refused::Unknown(id))).transpose()
    };
    let (from, to) = (side(ask.from)?, side(ask.to)?);
    if from.is_none() && to.is_none() {
        return Err(Refused::Nowhere);
    }
    // Held at a run's tempo, both ways are weighed at it, as the set plans
    // them once the track is in, see `draft::fill_dropped`; A's ranking
    // weighs its ways at its own, so it only finds the candidates then.
    let options = transitions::Options { max_stretch: ask.stretch / 100.0, tempo: ask.tempo, sound: scale, ..Default::default() };
    let bridge = |id: i64, track: &Track, into: Option<MixWay>| -> MixBridge {
        let into = into.filter(|_| ask.tempo.is_none()).or_else(|| from.and_then(|(_, from)| way(from, track, id, &options)));
        let out = to.and_then(|(to_id, to)| way(track, to, to_id, &options));
        let fits = (from.is_none() || into.is_some()) && (to.is_none() || out.is_some());
        let score = if fits { combined(into.as_ref().map(|w| w.score), out.as_ref().map(|w| w.score)) } else { 0.0 };
        MixBridge { track_id: id, into, out, score }
    };
    // Another release of a song already there is no bridge: the album cut
    // of the track it leaves, or the radio edit of one in the mix, would
    // only play it twice. stelly-mix's own rule, as its sets keep it.
    let avoid: Vec<&Track> = ask
        .except
        .iter()
        .copied()
        .chain(ask.from)
        .chain(ask.to)
        .filter_map(|id| mix.track(id))
        .collect();
    let wanted = |id: i64| {
        !ask.except.contains(&id)
            && Some(id) != ask.from
            && Some(id) != ask.to
            && mix.track(id).is_none_or(|track| track.analysis.seconds <= LONGEST_PICK && !avoid.iter().any(|other| transitions::same_song(track, other)))
    };

    if let Some(only) = &ask.only {
        let mut seen = HashSet::new();
        return Ok(only
            .iter()
            .filter(|id| seen.insert(**id))
            .filter_map(|&id| Some(bridge(id, mix.track(id)?, None)))
            .collect());
    }

    let mut found: Vec<MixBridge> = match from {
        Some((from_id, _)) => {
            // Its ways out, as the track page ranks them; A's way into a
            // candidate is the one found there.
            let reach = if to.is_some() { CANDIDATES } else { ask.limit + ask.except.len() + 1 };
            let ways = mix.next(from_id, ask.stretch, reach).map_err(|_| Refused::Unknown(from_id))?;
            ways.into_iter()
                .filter(|way| wanted(way.to))
                .filter_map(|way| {
                    let track = mix.track(way.to)?;
                    Some(bridge(way.to, track, Some(wire(way))))
                })
                // Weighed again at the run's tempo, a track A's ranking
                // found at its own may not mix in or out; once there it
                // would be cut, and start a run of its own.
                .filter(|bridge| bridge.fits(true, to.is_some()))
                .collect()
        }
        // The start of a mix: every track that mixes into B.
        None => {
            let tracks = library(mix);
            let weigh = |part: &[(i64, &Track)]| -> Vec<MixBridge> {
                part.iter().filter(|(id, _)| wanted(*id)).map(|&(id, track)| bridge(id, track, None)).filter(|b| b.out.is_some()).collect()
            };
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
            if tracks.len() < 2000 || threads < 2 {
                weigh(&tracks)
            } else {
                let chunk = tracks.len().div_ceil(threads);
                std::thread::scope(|scope| {
                    let handles: Vec<_> = tracks.chunks(chunk).map(|part| scope.spawn(|| weigh(part))).collect();
                    handles.into_iter().flat_map(|h| h.join().expect("a bridge thread panicked")).collect()
                })
            }
        }
    };
    // Rated as the timeline rates the two transitions once the track is
    // in, by the weaker, then by the two as one.
    let rate = |bridge: &MixBridge| bridge_level(bridge, from.is_some(), to.is_some());
    found.sort_by(|a, b| rate(a).cmp(&rate(b)).then(b.score.total_cmp(&a.score)));
    // One release of a song among the bridges, the one that bridges best.
    let mut kept: Vec<MixBridge> = Vec::with_capacity(ask.limit);
    for bridge in found {
        if kept.len() == ask.limit {
            break;
        }
        let song = mix.track(bridge.track_id);
        let again = song.is_some_and(|track| {
            kept.iter().any(|other| mix.track(other.track_id).is_some_and(|other| transitions::same_song(track, other)))
        });
        if !again {
            kept.push(bridge);
        }
    }
    Ok(kept)
}

/// A track that goes between two others, with its ways in from the one before
/// and out into the one after, each where there is one.
#[derive(Clone, Debug, PartialEq)]
pub struct Through {
    pub track: i64,
    pub into: Option<MixWay>,
    pub out: Option<MixWay>,
}

impl Through {
    /// The score of its weaker transition.
    pub fn weakest(&self) -> f64 {
        self.into.iter().chain(&self.out).map(|way| way.score).fold(1.0, f64::min)
    }
}

/// Those of `among` that go between `from` and `to` in a run at `tempo`, every
/// transition at least ok, the best weaker transition first. A pass over
/// `among` for the ways in, then only those that mix in are weighed out.
pub fn through(mix: &Mix, scale: SoundScale, from: Option<i64>, to: Option<i64>, among: &[i64], tempo: f64) -> Vec<Through> {
    let side = |id: Option<i64>| id.map(|id| (id, mix.track(id)));
    let (from, to) = (side(from), side(to));
    if [from, to].into_iter().flatten().any(|(_, track)| track.is_none()) {
        return Vec::new();
    }
    let options = transitions::Options { max_stretch: SET_STRETCH / 100.0, tempo: Some(tempo), sound: scale, ..Default::default() };
    let ok = |from: &Track, to: &Track, id: i64| way(from, to, id, &options).filter(|way| way.score >= OK_FROM);
    let weigh = |part: &[i64]| -> Vec<Through> {
        part.iter()
            .filter(|&&id| Some(id) != from.map(|(id, _)| id) && Some(id) != to.map(|(id, _)| id))
            .filter_map(|&id| {
                let track = mix.track(id)?;
                let into = match from {
                    Some((_, before)) => Some(ok(before?, track, id)?),
                    None => None,
                };
                let out = match to {
                    Some((to, after)) => Some(ok(track, after?, to)?),
                    None => None,
                };
                Some(Through { track: id, into, out })
            })
            .collect()
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let mut found: Vec<Through> = if among.len() < 500 {
        weigh(among)
    } else {
        std::thread::scope(|scope| {
            let parts: Vec<_> = among.chunks(among.len().div_ceil(threads)).map(|part| scope.spawn(|| weigh(part))).collect();
            parts.into_iter().flat_map(|part| part.join().expect("a bridge thread panicked")).collect()
        })
    };
    found.sort_by(|a, b| b.weakest().total_cmp(&a.weakest()).then(a.track.cmp(&b.track)));
    found
}

/// How many tracks out of one are gone on from in a `chain`.
const CHAIN_WIDE: usize = 10;

/// The run at `tempo` from `from` to `to` through `between` of `among`, none to
/// three, whose weakest transition is the best there is, each at least ok and
/// no song twice. Looked for from both ends, so that two between cost little
/// more than one: what mixes out of `from`, what mixes into `to`, and which of
/// the two mix.
pub fn chain(mix: &Mix, scale: SoundScale, from: i64, to: i64, among: &[i64], between: usize, tempo: f64) -> Option<MixPlan> {
    let same = |a: i64, b: i64| a == b || mix.track(a).zip(mix.track(b)).is_some_and(|(a, b)| transitions::same_song(a, b) || transitions::same_recording(a, b));
    let plan = |tracks: Vec<i64>, ways: Vec<MixWay>| MixPlan { tracks, ways, ..MixPlan::default() };
    if between == 0 {
        let (before, after) = (mix.track(from)?, mix.track(to)?);
        let options = transitions::Options { max_stretch: SET_STRETCH / 100.0, tempo: Some(tempo), sound: scale, ..Default::default() };
        let joined = way(before, after, to, &options).filter(|way| way.score >= OK_FROM)?;
        return Some(plan(vec![from, to], vec![joined]));
    }
    if between == 1 {
        let one = through(mix, scale, Some(from), Some(to), among, tempo).into_iter().find(|one| !same(one.track, from) && !same(one.track, to))?;
        return Some(plan(vec![from, one.track, to], [one.into, one.out].into_iter().flatten().collect()));
    }
    let options = transitions::Options { max_stretch: SET_STRETCH / 100.0, tempo: Some(tempo), sound: scale, ..Default::default() };
    let weakest = |ways: &[MixWay]| ways.iter().map(|way| way.score).fold(1.0, f64::min);
    let into: Vec<Through> = through(mix, scale, None, Some(to), among, tempo).into_iter().filter(|last| !same(last.track, from) && !same(last.track, to)).take(4 * CHAIN_WIDE).collect();
    let mut runs: Vec<(Vec<i64>, Vec<MixWay>)> = vec![(vec![from], Vec::new())];
    for _ in 1..between {
        let mut further = Vec::new();
        for (tracks, ways) in &runs {
            let out = through(mix, scale, tracks.last().copied(), None, among, tempo);
            for next in out.into_iter().filter(|next| !same(next.track, to) && !tracks.iter().any(|&held| same(held, next.track))).take(CHAIN_WIDE) {
                let Some(way) = next.into else { continue };
                further.push(([&tracks[..], &[next.track]].concat(), [&ways[..], &[way]].concat()));
            }
        }
        further.sort_by(|a, b| weakest(&b.1).total_cmp(&weakest(&a.1)));
        further.truncate(CHAIN_WIDE);
        runs = further;
    }
    let mut best: Option<(f64, MixPlan)> = None;
    for (tracks, ways) in runs {
        let Some(before) = mix.track(*tracks.last()?) else { continue };
        for last in into.iter().filter(|last| !tracks.iter().any(|&held| same(held, last.track))) {
            let Some(track) = mix.track(last.track) else { continue };
            let Some(joined) = way(before, track, last.track, &options).filter(|way| way.score >= OK_FROM) else { continue };
            let ways: Vec<MixWay> = ways.iter().cloned().chain([joined]).chain(last.out.clone()).collect();
            let weak = weakest(&ways);
            if best.as_ref().is_none_or(|(held, _)| weak > *held) {
                best = Some((weak, plan([&tracks[..], &[last.track, to]].concat(), ways)));
            }
        }
    }
    best.map(|(_, plan)| plan)
}

/// How `track` would go in at each of `spots`, in their order, as
/// `/api/mix/fits` answers a track dragged over the queue: each a bridge as
/// `between` weighs a track asked about by name, its way in from the spot's
/// track before and its way out into the one after, and the two as one
/// score, 0 where it does not mix in or out. A side with no mix analysis
/// has no way, so the track does not fit there; nor does it beside itself.
/// `None` when `track` has no mix analysis. A few phrase pairs a spot, so
/// dozens of spots are a moment's work; the same pair asked twice is
/// weighed once.
pub fn fits(mix: &Mix, scale: SoundScale, track_id: i64, spots: &[MixSpot], stretch: f64) -> Option<Vec<MixBridge>> {
    let track = mix.track(track_id)?;
    let options = transitions::Options { max_stretch: stretch / 100.0, sound: scale, ..Default::default() };
    let mut ins: HashMap<i64, Option<MixWay>> = HashMap::new();
    let mut outs: HashMap<i64, Option<MixWay>> = HashMap::new();
    let answer = spots
        .iter()
        .map(|spot| {
            let into = spot.from.filter(|from| *from != track_id).and_then(|from| {
                ins.entry(from).or_insert_with(|| way(mix.track(from)?, track, track_id, &options)).clone()
            });
            let out = spot.to.filter(|to| *to != track_id).and_then(|to| {
                outs.entry(to).or_insert_with(|| way(track, mix.track(to)?, to, &options)).clone()
            });
            let fits = (spot.from.is_none() || into.is_some()) && (spot.to.is_none() || out.is_some());
            let score = if fits { combined(into.as_ref().map(|w| w.score), out.as_ref().map(|w| w.score)) } else { 0.0 };
            MixBridge { track_id, into, out, score }
        })
        .collect();
    Some(answer)
}

/// Why `ask` is refused, when it names more tracks than one answer holds.
pub fn check_onward(ask: &MixOnwardRequest) -> Result<(), String> {
    if ask.tracks.len() > MIX_ONWARD_TRACKS {
        return Err(format!("at most {MIX_ONWARD_TRACKS} tracks at once, not {}", ask.tracks.len()));
    }
    Ok(())
}

/// How many tracks each of `ids` mixes into well: the tracks reachable by a
/// way scoring at least `set::MIN_TRANSITION` within the stretch limit, at
/// `tempo` or the track's own, one count per track. `None` for a track
/// with no mix analysis. In the order of `ids`.
pub fn onward(mix: &Mix, scale: SoundScale, ids: &[i64], tempo: Option<f64>) -> Vec<MixOnward> {
    let options = transitions::Options { max_stretch: SET_STRETCH / 100.0, tempo, sound: scale, ..Default::default() };
    let others: Vec<&Track> = mix.summaries().iter().filter_map(|summary| mix.track(summary.id)).collect();
    ids.iter()
        .map(|&track_id| {
            let ways = mix.track(track_id).map(|playing| {
                let found = transitions::from(playing, &others, &options);
                found.iter().filter(|transition| transition.score >= set::MIN_TRANSITION).count() as u32
            });
            MixOnward { track_id, ways }
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};

    pub(crate) const DIMENSIONS: usize = 512;

    /// A unit vector near `base`, `spread` apart.
    pub(crate) fn near(base: &[f32], spread: f32, rng: &mut StdRng) -> Vec<f32> {
        let v: Vec<f32> = base.iter().map(|x| x + spread * (rng.random::<f32>() - 0.5)).collect();
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.into_iter().map(|x| x / norm).collect()
    }

    /// A track of its own name at `bpm`, its phrases sounding like `genre`.
    pub(crate) fn track(n: usize, bpm: f64, seconds: f64, genre: &[f32], rng: &mut StdRng) -> Track {
        let mut track = crate::render::tests::track(bpm, seconds);
        track.path = format!("/synthetic/{n}-{}.flac", rng.random::<u32>()).into();
        for segment in &mut track.segments {
            segment.embedding = near(genre, 0.6, rng);
        }
        track
    }

    /// `count` tracks in a few genres between 116 and 132 bpm, ids from 1;
    /// the same for the same seed.
    pub(crate) fn synthetic(count: usize, seed: u64) -> Vec<(i64, Track)> {
        let mut rng = StdRng::seed_from_u64(seed);
        let genres: Vec<Vec<f32>> = (0..6).map(|_| near(&[0.0; DIMENSIONS], 2.0, &mut rng)).collect();
        (0..count)
            .map(|n| {
                let genre = &genres[n % genres.len()];
                let bpm = 116.0 + 16.0 * rng.random::<f64>();
                let seconds = 200.0 + 160.0 * rng.random::<f64>();
                (n as i64 + 1, track(n, bpm, seconds, genre, &mut rng))
            })
            .collect()
    }

    /// Two bridges in order: the better rated first, then the better score.
    fn best_first(before: bool, after: bool) -> impl Fn(&[MixBridge]) -> bool {
        move |pair| (bridge_level(&pair[0], before, after), -pair[0].score) <= (bridge_level(&pair[1], before, after), -pair[1].score)
    }

    fn ask(from: Option<i64>, to: Option<i64>) -> Ask {
        Ask { from, to, stretch: 6.0, limit: 20, ..Ask::default() }
    }

    #[test]
    fn the_scale_measured_here_is_the_librarys() {
        // Weighed with it, a pair scores as the library's ranking has it.
        let mix = Mix::new(synthetic(300, 1));
        let scale = Scales::default().of(&mix);
        let options = transitions::Options { max_stretch: 0.06, sound: scale, ..Default::default() };
        let mut checked = 0;
        for from in [1, 2, 3] {
            for ranked in mix.next(from, 6.0, 40).unwrap() {
                let weighed = way(mix.track(from).unwrap(), mix.track(ranked.to).unwrap(), ranked.to, &options);
                assert_eq!(weighed, Some(wire(ranked)));
                checked += 1;
            }
        }
        assert!(checked > 20, "only {checked} ways to compare");
    }

    #[test]
    fn a_ways_blend_survives_wire_and_unwire() {
        let way = |blend| Way {
            to: 2,
            score: 0.8,
            sound: 0.7,
            ratio: 1.0,
            key_steps: None,
            energy: None,
            out: 3,
            out_at: (60.0, 75.0),
            into: 1,
            into_at: (8.0, 23.0),
            drop_lands: None,
            cuts_drop: false,
            blend,
        };
        for (blend, wired) in [
            (None, None),
            (Some(transitions::Blend::BassSwap), Some(Blend::BassSwap)),
            (Some(transitions::Blend::Crossfade), Some(Blend::Crossfade)),
            (Some(transitions::Blend::Cut), Some(Blend::Cut)),
        ] {
            let sent = wire(way(blend));
            assert_eq!(sent.blend, wired);
            assert_eq!(unwire(&sent), way(blend));
            // The words are stelly-mix's, and an unchosen blend is not sent.
            let json = serde_json::to_value(&sent).unwrap();
            assert_eq!(json.get("blend"), wired.map(|_| serde_json::to_value(blend).unwrap()).as_ref());
        }
    }

    #[test]
    fn an_unknown_blend_word_reads_as_unknown_and_renders_as_default() {
        let read: MixWay = serde_json::from_str(r#"{"to":2,"blend":"swirl"}"#).unwrap();
        assert_eq!(read.blend, Some(Blend::Unknown));
        assert_eq!(unwire(&read).blend, None);
    }

    #[test]
    fn a_bridge_mixes_in_from_one_side_and_out_into_the_other() {
        let mix = Mix::new(synthetic(400, 2));
        let scale = Scales::default().of(&mix);
        let mut asked = ask(Some(1), Some(7));
        asked.except = [13, 19].into();
        let found = between(&mix, scale, &asked).unwrap();
        assert!(!found.is_empty());
        assert!(found.len() <= 20);
        for bridge in &found {
            let (into, out) = (bridge.into.as_ref().unwrap(), bridge.out.as_ref().unwrap());
            assert_eq!((into.to, out.to), (bridge.track_id, 7));
            assert!(![1, 7, 13, 19].contains(&bridge.track_id));
            assert!((bridge.score - (into.score.max(0.0) * out.score.max(0.0)).sqrt()).abs() < 1e-12);
        }
        assert!(found.windows(2).all(best_first(true, true)), "best first");
        // The way in is the one the track page ranks.
        let ranked = mix.next(1, 6.0, CANDIDATES).unwrap();
        let first = ranked.into_iter().find(|way| way.to == found[0].track_id).unwrap();
        assert_eq!(found[0].into, Some(wire(first)));
    }

    #[test]
    fn ways_between_two_are_the_pairs_best_first() {
        let mix = Mix::new(synthetic(300, 7));
        let scale = Scales::default().of(&mix);
        let options = transitions::Options { sound: scale, ..Default::default() };
        let (from, to) = (1, 7);
        let found = ways(&mix, scale, from, to, None, None, false, 5).unwrap();
        assert!(!found.is_empty() && found.len() <= 5);
        assert!(found.iter().all(|w| w.to == to));
        assert!(found.windows(2).all(|pair| pair[0].score >= pair[1].score), "best first");
        assert_eq!(Some(&found[0]), way(mix.track(from).unwrap(), mix.track(to).unwrap(), to, &options).as_ref());
        assert_eq!(ways(&mix, scale, from, to, None, None, false, 1).unwrap(), found[..1]);
        assert_eq!(ways(&mix, scale, 9999, to, None, None, false, 5), Err(Refused::Unknown(9999)));
        assert_eq!(ways(&mix, scale, from, 9999, None, None, false, 5), Err(Refused::Unknown(9999)));
    }

    #[test]
    fn ways_after_a_second_start_after_it() {
        let mix = Mix::new(synthetic(300, 7));
        let scale = Scales::default().of(&mix);
        let after = 100.0;
        let later = ways(&mix, scale, 1, 7, None, Some(after), false, 20).unwrap();
        assert!(!later.is_empty());
        assert!(later.iter().all(|w| w.out_at.0 >= after), "each leaves at or after {after}");
    }

    #[test]
    fn ways_soonest_are_one_per_phrase_out_soonest_first() {
        let mix = Mix::new(synthetic(300, 7));
        let scale = Scales::default().of(&mix);
        let after = 60.0;
        let every = ways(&mix, scale, 1, 7, None, Some(after), false, usize::MAX).unwrap();
        let soonest = ways(&mix, scale, 1, 7, None, Some(after), true, usize::MAX).unwrap();
        assert!(!soonest.is_empty());
        let outs: HashSet<usize> = soonest.iter().map(|w| w.out).collect();
        assert_eq!(outs.len(), soonest.len(), "one way per phrase out");
        assert_eq!(outs, every.iter().map(|w| w.out).collect(), "every phrase out that mixes");
        assert!(soonest.windows(2).all(|pair| pair[0].out_at.0 <= pair[1].out_at.0), "soonest first");
        for way in &soonest {
            let best = every.iter().find(|w| w.out == way.out).unwrap();
            assert_eq!(way, best, "the best way out of its phrase");
        }
        // The earliest phrase out is there with one asked for, though here it
        // scores lowest of all.
        let earliest = every.iter().map(|w| w.out_at.0).fold(f64::INFINITY, f64::min);
        assert_eq!(every.last().map(|w| w.out_at.0), Some(earliest), "the fixture's earliest way scores lowest");
        let first = ways(&mix, scale, 1, 7, None, Some(after), true, 1).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].out_at.0, earliest);
        assert!(first[0].out_at.0 >= after);
        // Asked by score, one way is the best, and not the earliest.
        let best = ways(&mix, scale, 1, 7, None, Some(after), false, 1).unwrap();
        assert_eq!(best[0], every[0]);
        assert!(best[0].out_at.0 > earliest);
    }

    #[test]
    fn ways_at_a_tempo_drop_those_beyond_the_stretch() {
        let mix = Mix::new(synthetic(300, 7));
        let scale = Scales::default().of(&mix);
        let own = mix.track(1).unwrap().bpm().unwrap();
        assert!(!ways(&mix, scale, 1, 7, Some(own), None, false, 5).unwrap().is_empty());
        // Past 6% of every track's tempo, which run from 116 to 132.
        assert!(ways(&mix, scale, 1, 7, Some(150.0), None, false, 5).unwrap().is_empty());
    }

    #[test]
    fn fill_starts_and_ends_on_the_two_and_avoids() {
        let mix = Mix::new(synthetic(400, 2));
        let mut ask = MixFillRequest { from: 1, to: 13, between: 3, stretch: 6.0, ..Default::default() };
        let plan = fill(&mix, &ask, None).unwrap();
        assert_eq!(plan.tracks.len(), 5);
        assert_eq!((plan.tracks[0], plan.tracks[4]), (1, 13));
        assert_eq!(plan.ways.len(), 4);
        assert!(plan.ways.iter().zip(&plan.tracks[1..]).all(|(way, id)| way.to == *id));
        // The same run without one of its middle tracks goes through others.
        ask.avoid = vec![plan.tracks[2]];
        let other = fill(&mix, &ask, None).unwrap();
        assert_eq!((other.tracks[0], other.tracks[4]), (1, 13));
        assert!(!other.tracks.contains(&plan.tracks[2]));
    }

    #[test]
    fn a_fill_among_some_tracks_goes_through_them_alone() {
        let mix = Mix::new(synthetic(400, 2));
        let ask = MixFillRequest { from: 1, to: 13, between: 3, stretch: 6.0, ..Default::default() };
        // Without the tracks the whole library's run goes through.
        let whole = fill(&mix, &ask, None).unwrap();
        let among: Vec<i64> = (2..=400).filter(|id| !whole.tracks[1..4].contains(id)).collect();
        let plan = fill_among(&mix, &ask, &among, None, None, None, None).unwrap();
        assert_eq!((plan.tracks[0], plan.tracks[4]), (1, 13));
        assert!(plan.tracks[1..4].iter().all(|id| among.contains(id)));
        let run = onward_among(&mix, 1, &among, 600.0, &[], 6.0, None, None, None, None).unwrap();
        assert!(run.seconds >= 600.0 && run.tracks[1..].iter().all(|id| among.contains(id)));
        // A scale measured already, as a draft hands each stretch, plans the
        // run the one measured over `among` would.
        let entries = subset(&mix, &among, &[1]);
        let tracks: Vec<&Track> = entries.iter().map(|(_, track)| *track).collect();
        let given = onward_among(&mix, 1, &among, 600.0, &[], 6.0, None, Some(SoundScale::of(&tracks)), None, None).unwrap();
        assert_eq!(given.tracks, run.tracks);
        assert_eq!(run.ways.len(), run.tracks.len() - 1);
    }

    #[test]
    fn a_plan_leaves_the_refused_out_and_changes_nothing_else() {
        let mix = Mix::new(synthetic(400, 2));
        let ask = stelly_mix::api::SetRequest { first: Some(1), minutes: 40.0, ..Default::default() };
        let plain = mix.set(&ask, leaving_out(&mix, &HashSet::new(), None)).unwrap();
        assert!(plain.tracks.len() > 4);
        let elsewhere = (1..=400).find(|id| !plain.tracks.contains(id)).unwrap();
        assert_eq!(mix.set(&ask, leaving_out(&mix, &HashSet::from([elsewhere]), None)).unwrap().tracks, plain.tracks);
        // The start is asked for by name, and stays.
        let refused: HashSet<i64> = plain.tracks.iter().copied().take(4).collect();
        let other = mix.set(&ask, leaving_out(&mix, &refused, None)).unwrap();
        assert_eq!(other.tracks[0], 1);
        assert!(other.tracks[1..].iter().all(|id| !refused.contains(id)), "{:?}", other.tracks);
    }

    #[test]
    fn a_like_at_the_floor_leaves_no_track_out() {
        let mix = Mix::new(synthetic(400, 2));
        let ask = MixFillRequest { from: 1, to: 13, between: 3, stretch: 6.0, ..Default::default() };
        let among: Vec<i64> = (2..=400).collect();
        let plain = fill_among(&mix, &ask, &among, None, None, None, None).unwrap().tracks;
        let (floor, under) = (|_: i64| LIKE_FLOOR, |_: i64| 0.0);
        assert_eq!(fill_among(&mix, &ask, &among, Some(&floor), None, None, None).unwrap().tracks, plain);
        assert_eq!(fill_among(&mix, &ask, &among, Some(&under), None, None, None).unwrap().tracks, plain, "raised to the floor: a lean, never a filter");
        let run = onward_among(&mix, 1, &among, 600.0, &[], 6.0, None, None, None, None).unwrap().tracks;
        assert_eq!(onward_among(&mix, 1, &among, 600.0, &[], 6.0, Some(&floor), None, None, None).unwrap().tracks, run);
    }

    #[test]
    fn fill_asks_are_checked() {
        let ask = MixFillRequest { from: 1, to: 13, between: 20, stretch: 6.0, ..Default::default() };
        assert!(check_fill(&ask).is_ok());
        assert!(check_fill(&MixFillRequest { between: 21, ..ask.clone() }).unwrap_err().contains("between"));
        for stretch in [-1.0, f64::NAN, f64::INFINITY] {
            assert!(check_fill(&MixFillRequest { stretch, ..ask.clone() }).unwrap_err().contains("stretch"), "{stretch}");
        }
    }

    #[test]
    fn fill_unreachable_is_refused() {
        // 90 bpm cannot reach 150 in a step or two within 6%.
        let mut rng = StdRng::seed_from_u64(8);
        let genre = near(&[0.0; DIMENSIONS], 2.0, &mut rng);
        let mut entries = synthetic(60, 9);
        entries.push((1001, track(1001, 90.0, 300.0, &genre, &mut rng)));
        entries.push((1002, track(1002, 150.0, 300.0, &genre, &mut rng)));
        let mix = Mix::new(entries);
        let ask = MixFillRequest { from: 1001, to: 1002, between: 2, stretch: 6.0, ..Default::default() };
        assert_eq!(fill(&mix, &ask, None), Err(Refused::NoWay));
        let unknown = MixFillRequest { to: 9999, ..ask };
        assert_eq!(fill(&mix, &unknown, None), Err(Refused::Unknown(9999)));
    }

    #[test]
    fn a_mixs_ends_have_one_side() {
        let mix = Mix::new(synthetic(300, 3));
        let scale = Scales::default().of(&mix);
        let end = between(&mix, scale, &ask(Some(4), None)).unwrap();
        assert!(!end.is_empty());
        assert!(end.iter().all(|b| b.out.is_none() && b.into.as_ref().is_some_and(|w| w.to == b.track_id)));
        assert!(end.iter().all(|b| b.score == b.into.as_ref().unwrap().score.max(0.0)));

        let start = between(&mix, scale, &ask(None, Some(4))).unwrap();
        assert!(!start.is_empty());
        assert!(start.iter().all(|b| b.into.is_none() && b.out.as_ref().is_some_and(|w| w.to == 4)));
        assert!(start.windows(2).all(best_first(false, true)));

        assert_eq!(between(&mix, scale, &ask(None, None)), Err(Refused::Nowhere));
        assert_eq!(between(&mix, scale, &ask(Some(9999), Some(4))), Err(Refused::Unknown(9999)));
    }

    #[test]
    fn a_track_asked_about_by_name_says_whether_it_mixes_there() {
        // Three tracks of one sound: 2 a step from 1 and from 3 in tempo, 4
        // too far from 3's to mix into it.
        let mut rng = StdRng::seed_from_u64(4);
        let genre = near(&[0.0; DIMENSIONS], 2.0, &mut rng);
        let entries: Vec<(i64, Track)> = [(1, 124.0), (2, 125.0), (3, 123.0), (4, 131.0)]
            .into_iter()
            .map(|(id, bpm)| (id, track(id as usize, bpm, 300.0, &genre, &mut rng)))
            .chain(synthetic(40, 5).into_iter().map(|(id, track)| (id + 100, track)))
            .collect();
        let mix = Mix::new(entries);
        let scale = Scales::default().of(&mix);
        let mut asked = ask(Some(1), Some(3));
        asked.only = Some(vec![2, 4, 2, 999]);
        let found = between(&mix, scale, &asked).unwrap();
        assert_eq!(found.iter().map(|b| b.track_id).collect::<Vec<_>>(), vec![2, 4], "once each, the unknown left out");
        assert!(found[0].fits(true, true) && found[0].score > 0.0);
        assert!(found[1].into.is_some(), "131 is within 6% of 124");
        assert!(found[1].out.is_none(), "123 is not within 6% of 131");
        assert!(!found[1].fits(true, true));
        assert_eq!(found[1].score, 0.0);
    }

    #[test]
    fn a_track_of_an_hour_is_not_offered_but_is_weighed_when_named() {
        let mut rng = StdRng::seed_from_u64(4);
        let genre = near(&[0.0; DIMENSIONS], 2.0, &mut rng);
        let entries: Vec<(i64, Track)> = [(1, 300.0), (2, 4080.0), (3, 300.0), (4, 720.0)]
            .into_iter()
            .map(|(id, seconds)| (id, track(id as usize, 124.0, seconds, &genre, &mut rng)))
            .chain(synthetic(40, 5).into_iter().map(|(id, track)| (id + 100, track)))
            .collect();
        let mix = Mix::new(entries);
        let scale = Scales::default().of(&mix);
        let ids = |ask: &Ask| between(&mix, scale, ask).unwrap().iter().map(|bridge| bridge.track_id).collect::<Vec<_>>();
        let offered = ids(&ask(Some(1), Some(3)));
        assert!(offered.contains(&4) && !offered.contains(&2), "{offered:?}");
        assert_eq!(ids(&Ask { only: Some(vec![2]), ..ask(Some(1), Some(3)) }), [2]);
    }

    #[test]
    fn a_track_weighed_at_many_spots_scores_as_between_weighs_it_at_each() {
        let mix = Mix::new(synthetic(300, 8));
        let scale = Scales::default().of(&mix);
        let spot = |from, to| MixSpot { from, to };
        let spots = [
            spot(Some(1), Some(2)),
            spot(Some(3), Some(4)),
            spot(Some(5), None),
            spot(None, Some(6)),
            spot(Some(1), Some(2)),
            spot(Some(7), Some(8)),
        ];
        // A track that mixes in from somewhere among them, so that some
        // spots fit and some do not.
        let track = (9..300).find(|&id| {
            let found = fits(&mix, scale, id, &spots, 6.0).unwrap();
            found.iter().any(|b| b.score > 0.0) && found.iter().any(|b| b.score == 0.0)
        });
        let track = track.expect("a track that fits some spots and not others");
        let found = fits(&mix, scale, track, &spots, 6.0).unwrap();
        assert_eq!(found.len(), spots.len());
        for (spot, bridge) in spots.iter().zip(&found) {
            let mut asked = ask(spot.from, spot.to);
            asked.only = Some(vec![track]);
            let weighed = between(&mix, scale, &asked).unwrap();
            assert_eq!(weighed.as_slice(), std::slice::from_ref(bridge), "{spot:?}");
        }
        assert_eq!(found[0], found[4], "the same spot twice, the same answer");

        // Beside itself, or a side with no analysis, it does not fit; a
        // track with no analysis is not answered.
        let odd = fits(&mix, scale, track, &[spot(Some(track), Some(2)), spot(Some(9999), None), spot(None, None)], 6.0).unwrap();
        assert!(odd[0].into.is_none() && odd[0].score == 0.0);
        assert!(odd[1].into.is_none() && odd[1].score == 0.0);
        assert_eq!((odd[2].into.as_ref(), odd[2].out.as_ref(), odd[2].score), (None, None, 0.0));
        assert!(fits(&mix, scale, 9999, &spots, 6.0).is_none());
    }

    #[test]
    fn onward_counts_the_good_ways_out() {
        let mix = Mix::new(synthetic(60, 11));
        let scale = Scales::default().of(&mix);
        let found = onward(&mix, scale, &[1, 2, 3], None);
        assert_eq!(found.iter().map(|o| o.track_id).collect::<Vec<_>>(), vec![1, 2, 3]);
        let options = transitions::Options { max_stretch: 0.06, sound: scale, ..Default::default() };
        let others: Vec<&Track> = (1..=60).filter_map(|id| mix.track(id)).collect();
        for one in &found {
            let all = transitions::from(mix.track(one.track_id).unwrap(), &others, &options);
            let good = all.iter().filter(|t| t.score >= set::MIN_TRANSITION).count() as u32;
            assert_eq!(one.ways, Some(good));
        }
        assert!(found.iter().any(|o| o.ways > Some(0)), "some track has a way out");
        // A tempo no track is within reach of (tempo folds by octaves) leaves none.
        let far = onward(&mix, scale, &[1], Some(90.0));
        assert_eq!(far[0].ways, Some(0));
    }

    #[test]
    fn too_many_tracks_is_a_bad_request() {
        let ask = |count: i64| MixOnwardRequest { tracks: (1..=count).collect(), tempo: None };
        assert!(check_onward(&ask(50)).is_ok());
        assert!(check_onward(&ask(51)).unwrap_err().contains("50"));
    }

    #[test]
    fn an_unanalysed_track_has_no_count() {
        let mix = Mix::new(synthetic(20, 11));
        let found = onward(&mix, Scales::default().of(&mix), &[9999, 1], None);
        assert_eq!(found[0], MixOnward { track_id: 9999, ways: None });
        assert!(found[1].ways.is_some());
    }

    #[test]
    fn two_ways_make_one_score_held_back_by_the_weaker() {
        assert_eq!(combined(Some(0.81), Some(0.49)), 0.63);
        assert!(combined(Some(0.9), Some(0.1)) < combined(Some(0.5), Some(0.5)));
        assert_eq!(combined(Some(0.7), None), 0.7);
        assert_eq!(combined(Some(-0.1), Some(0.9)), 0.0);
        assert_eq!(combined(None, None), 0.0);
    }

    /// How long an ask takes on a library the size of `STELLY_BRIDGE_TRACKS`
    /// (10,000 by default): `cargo test -p stelly-server --release bridges::
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn how_long_an_ask_takes() {
        let count = std::env::var("STELLY_BRIDGE_TRACKS").ok().and_then(|n| n.parse().ok()).unwrap_or(10_000);
        let started = std::time::Instant::now();
        let mix = Mix::new(synthetic(count, 6));
        println!("{count} tracks made in {:?}", started.elapsed());
        let scales = Scales::default();
        let started = std::time::Instant::now();
        scales.of(&mix);
        println!("scale measured in {:?}", started.elapsed());
        let timed = |name: &str, asked: Ask| {
            let started = std::time::Instant::now();
            let found = between(&mix, scales.of(&mix), &asked).unwrap();
            println!("{name}: {} found in {:?}", found.len(), started.elapsed());
        };
        timed("between two", ask(Some(1), Some(2)));
        timed("at the end", ask(Some(1), None));
        timed("at the start", ask(None, Some(2)));
        let mut named = ask(Some(1), Some(2));
        named.only = Some((3..23).collect());
        timed("twenty by name", named);
        let started = std::time::Instant::now();
        let _ = mix.next(1, 6.0, 30).unwrap();
        println!("/api/mix/next alone: {:?}", started.elapsed());
    }
}
