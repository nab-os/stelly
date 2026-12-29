//! What would fix one place of a set: a risky transition, or a track that
//! can't play. Looked for in the order a DJ would try it, see `search`: another
//! track in the place of either, one track between the two, two between, and
//! when nothing goes there, one or two taken out.
//!
//! Only Stelly's own picks are touched: one in My tracks, put there by hand or
//! locked stays, whatever stands beside it. One of the few asked for of an
//! artist or album goes for another of theirs; else it is only offered to go,
//! after all others. What goes in is what a build could have picked there. Every transition a fix makes is at least ok at the tempo
//! of the run it is in, which is the one its first track sets, so what follows
//! has to play at that tempo too.
//!
//! A fix is a list of `SetEdit`s with every way in them, so that what is shown
//! and heard of it is what is then kept.

use std::collections::{HashMap, HashSet};

use stelly_core::api::{AskedOut, FixAt, FixJoin, FixKind, MixWay, Unfixed, SET_STRETCH};
use stelly_core::mixing::{LONGEST_PICK, RUN_UP_TO};
use stelly_core::sets::{played_seconds, risky_transitions, starts, SetDoc, SetEdit};
use stelly_mix::library::Track;
use stelly_mix::mix::Mix;
use stelly_mix::set;
use stelly_mix::transitions::{fold, same_recording, same_song, SoundScale};

use crate::bridges;
use crate::draft::crowding;

/// The most fixes offered for a place, and of one kind.
const OFFERED: usize = 4;
const OF_A_KIND: usize = 2;
/// The longest run at a tempo of its own that is swapped as a whole.
const APART: usize = 4;
/// How far from the curve a track put in may be, in energy, and how far when
/// fewer than `ENOUGH` are that near.
const NEAR: f32 = 0.08;
const FAR: f32 = 0.2;
const ENOUGH: usize = 200;

/// What a fix may put in, and how it is weighed.
pub struct Library<'a> {
    pub mix: &'a Mix,
    pub scale: SoundScale,
    pub energy: &'a dyn Fn(i64) -> Option<f32>,
    /// What a build of this set would pick from.
    pub pool: &'a [i64],
    pub artists: &'a HashMap<i64, i64>,
    /// The artists asked for, see `draft::Asked`.
    pub welcome: HashSet<i64>,
    /// The artists and albums a few are asked for of: their names, and tracks.
    pub sources: Vec<(String, HashSet<i64>)>,
}

/// A fix, as it is found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: FixKind,
    pub out: Vec<i64>,
    pub put: Vec<i64>,
    pub joins: Vec<FixJoin>,
    /// How much longer the set plays, seconds.
    pub longer: f64,
    pub edits: Vec<SetEdit>,
    /// Those of `out` asked for that go for nothing of the same.
    pub asked: Vec<AskedOut>,
}

/// What a search came to: the fixes that keep what was asked for, those that
/// don't, and why there is none of the first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Search {
    pub fixes: Vec<Found>,
    pub costly: Vec<Found>,
    pub unfixed: Option<Unfixed>,
}

/// How a search treats the tracks a few were asked for of, in the order tried.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Asked {
    Stay,
    ForTheSame,
    Go,
}

/// The rows from `after` to before `before` are to go, `between` tracks to come
/// in their place; none on a side with nothing there to mix with.
#[derive(Clone, Copy, Debug)]
struct Try {
    kind: FixKind,
    after: Option<usize>,
    before: Option<usize>,
    between: usize,
    /// What comes after is cut into as it was.
    cut: bool,
}

impl Try {
    /// The rows it takes out, of `len`.
    fn rows(&self, len: usize) -> std::ops::Range<usize> {
        self.after.map_or(0, |row| row + 1)..self.before.unwrap_or(len)
    }
}

/// The set and what is known of its rows.
struct Place<'a> {
    doc: &'a SetDoc,
    library: &'a Library<'a>,
    starts: Vec<f64>,
    /// Both of each pair called fine as it is, which a risky place beside it is
    /// no reason to take out.
    fine: HashSet<i64>,
}

/// The fixes of the place `at` of `doc`, the best first.
pub fn search(doc: &SetDoc, at: FixAt, library: &Library) -> Search {
    let fine = match at {
        FixAt::Transition { .. } => doc.fine.iter().flat_map(|&(from, to)| [from, to]).collect(),
        // The track itself won't do.
        FixAt::Track { .. } => HashSet::new(),
    };
    let place = Place { doc, library, starts: starts(doc), fine };
    let mut fixes = place.found(at, Asked::Stay, OFFERED);
    if !library.sources.is_empty() {
        fixes.extend(place.found(at, Asked::ForTheSame, OFFERED - fixes.len()));
    }
    let costly = if library.sources.is_empty() { Vec::new() } else { place.found(at, Asked::Go, OFFERED - fixes.len()) };
    let unfixed = fixes.is_empty().then(|| place.why(at));
    Search { fixes, costly, unfixed }
}

impl Place<'_> {
    /// Up to `most` fixes of `at`, by what may become of the tracks asked for:
    /// what an earlier way finds is not found again.
    fn found(&self, at: FixAt, asked: Asked, most: usize) -> Vec<Found> {
        let mut found: Vec<Found> = Vec::new();
        for wanted in self.tries(at) {
            if found.len() >= most {
                break;
            }
            // Taking out is for want of anything better.
            if wanted.kind == FixKind::Remove && found.iter().any(|fix| fix.kind != FixKind::Remove) {
                break;
            }
            if found.iter().filter(|fix| fix.kind == wanted.kind).count() >= OF_A_KIND {
                continue;
            }
            let theirs: Vec<i64> = wanted.rows(self.doc.tracks.len()).map(|row| self.id(row)).filter(|id| self.source_of(*id).is_some()).collect();
            if theirs.is_empty() != (asked == Asked::Stay) {
                continue;
            }
            let same: Vec<i64> = match asked {
                Asked::ForTheSame => self.library.sources.iter().filter(|(_, ids)| theirs.iter().any(|id| ids.contains(id))).flat_map(|(_, ids)| ids.iter().copied()).collect(),
                Asked::Stay | Asked::Go => Vec::new(),
            };
            if asked == Asked::ForTheSame && (same.is_empty() || wanted.between == 0) {
                continue;
            }
            for fix in self.made(wanted, &same) {
                let costs = !fix.asked.is_empty();
                if costs == (asked == Asked::Go) && !found.iter().any(|held| (&held.out, &held.put) == (&fix.out, &fix.put)) {
                    found.push(fix);
                }
            }
        }
        found.truncate(most);
        found
    }

    /// The artist or album track `id` was asked for from.
    fn source_of(&self, id: i64) -> Option<&str> {
        self.library.sources.iter().find(|(_, ids)| ids.contains(&id)).map(|(name, _)| name.as_str())
    }

    /// Those of `out` asked for from somewhere that `put` has fewer of.
    fn asked_out(&self, out: &[i64], put: &[i64]) -> Vec<AskedOut> {
        let short: Vec<_> = self.library.sources.iter().filter(|(_, ids)| {
            let of = |tracks: &[i64]| tracks.iter().filter(|id| ids.contains(id)).count();
            of(put) < of(out)
        }).collect();
        out.iter().filter_map(|id| Some(AskedOut { track: *id, from: short.iter().find(|(_, ids)| ids.contains(id))?.0.clone() })).collect()
    }

    fn id(&self, row: usize) -> i64 {
        self.doc.tracks[row].id
    }

    fn track(&self, row: usize) -> Option<&Track> {
        self.library.mix.track(self.id(row))
    }

    /// Whether Stelly may take row `row` out.
    fn may_go(&self, row: usize) -> bool {
        self.doc.tracks.get(row).is_some_and(|it| !self.doc.is_mine(it.id) && it.asked_at.is_none() && !self.fine.contains(&it.id))
    }

    fn mixed_into(&self, row: usize) -> bool {
        row > 0 && !self.doc.seams.contains(&row) && self.doc.plan.ways.iter().any(|way| way.to == self.id(row))
    }

    /// What may be tried at `at`, in order.
    fn tries(&self, at: FixAt) -> Vec<Try> {
        let rows = self.doc.tracks.len();
        let row = |id: i64| self.doc.tracks.iter().position(|row| row.id == id);
        let after = |row: usize| Some(row).filter(|&row| row < rows);
        let of = |kind, after, before, between| Try { kind, after, before, between, cut: false };
        let (first, last) = match at {
            FixAt::Transition { from, to } => match row(from).zip(row(to)).filter(|(from, to)| from + 1 == *to) {
                Some(both) => both,
                None => return Vec::new(),
            },
            FixAt::Track { track } => {
                let Some(at) = row(track) else { return Vec::new() };
                let (before, next) = (at.checked_sub(1), after(at + 1));
                return [of(FixKind::Swap, before, next, 1), of(FixKind::Two, before, next, 2), of(FixKind::Remove, before, next, 0)].into_iter().filter(|_| self.may_go(at)).collect();
            }
        };
        let (before, next) = (first.checked_sub(1), after(last + 1));
        let mut tries = vec![of(FixKind::Swap, Some(first), next, 1), of(FixKind::Swap, before, Some(last), 1)];
        // What comes after was cut into already: it still is, and the place
        // asked about is mended.
        if next.is_some_and(|next| !self.mixed_into(next)) {
            tries.insert(1, Try { cut: true, ..of(FixKind::Swap, Some(first), next, 1) });
        }
        tries.extend([
            of(FixKind::One, Some(first), Some(last), 1),
            of(FixKind::Two, Some(first), Some(last), 2),
            of(FixKind::Swap, before, next, 1),
            of(FixKind::Swap, before, next, 2),
        ]);
        // A few tracks at a tempo of their own, cut into and out of: as many
        // that go on from what is before, into what is after when that plays at
        // the tempo too, else with one cut there for the two there were.
        let ends = (last + 1..rows).find(|&row| !self.mixed_into(row)).unwrap_or(rows);
        if !self.mixed_into(last) && (2..=APART).contains(&(ends - last)) {
            let whole = of(FixKind::Swap, Some(first), after(ends), ends - last);
            tries.extend([whole, Try { cut: true, ..whole }]);
        }
        tries.extend([
            of(FixKind::Remove, Some(first), next, 0),
            of(FixKind::Remove, before, Some(last), 0),
            of(FixKind::Remove, Some(first), after(last + 2), 0),
            of(FixKind::Remove, before, next, 0),
            of(FixKind::Remove, first.checked_sub(2), Some(last), 0),
        ]);
        tries
    }

    /// The fixes `wanted` comes to, with one of `same` among them when there are
    /// any; none when a row of the DJ's is in the way,
    /// when nothing mixes there, or when what follows can't play at the tempo.
    fn made(&self, wanted: Try, same: &[i64]) -> Vec<Found> {
        let Try { after, before, between, cut, .. } = wanted;
        let rows = wanted.rows(self.doc.tracks.len());
        if (after.is_none() && before.is_none()) || !rows.clone().all(|row| self.may_go(row)) {
            return Vec::new();
        }
        // At the start of the night, the run is what comes in's.
        let first = after.and_then(|row| self.doc.run_first(row));
        let Some(tempo) = first.or(before.map(|row| self.id(row))).and_then(|id| self.library.mix.track(id)?.bpm()) else { return Vec::new() };
        let to = before.filter(|_| !cut);
        if to.is_some_and(|to| !self.goes_on_at(after, to, tempo)) {
            return Vec::new();
        }
        let ends = (after.map(|row| self.id(row)), to.map(|row| self.id(row)));
        let library = self.library;
        let plans: Vec<(Vec<i64>, Vec<MixWay>)> = match (between, ends) {
            (0, (Some(from), Some(to))) => self.chained(from, to, &[], 0, tempo).into_iter().collect(),
            // The first or the last of the night leaves nothing to mix.
            (0, _) if rows.len() == 1 => vec![(Vec::new(), Vec::new())],
            (0, _) => Vec::new(),
            (1, (from, to)) => {
                let pool = self.suiting(if same.is_empty() { library.pool } else { same }, rows.start, tempo, &rows);
                let found = bridges::through(library.mix, library.scale, from, to, &pool, tempo);
                let mut kept: Vec<bridges::Through> = Vec::new();
                for one in found {
                    if kept.len() == OF_A_KIND {
                        break;
                    }
                    if !kept.iter().any(|held| self.same(held.track, one.track)) {
                        kept.push(one);
                    }
                }
                kept.into_iter().map(|one| (vec![one.track], [one.into, one.out].into_iter().flatten().collect())).collect()
            }
            (_, (Some(from), to)) => {
                let pool = self.suiting(library.pool, rows.start, tempo, &rows);
                if same.is_empty() {
                    self.filled(from, to, &pool, between, tempo).into_iter().collect()
                } else {
                    // One of them first or last, and the others from anywhere.
                    let same = self.suiting(same, rows.start, tempo, &rows);
                    let both: Vec<i64> = same.iter().chain(&pool).copied().collect();
                    let with = |one: i64| {
                        let joined = |(mut tracks, mut ways): (Vec<i64>, Vec<MixWay>), one: Option<i64>, (more, on): (Vec<i64>, Vec<MixWay>)| {
                            tracks.extend(one.into_iter().chain(more));
                            ways.extend(on);
                            (tracks, ways)
                        };
                        let left: Vec<i64> = both.iter().copied().filter(|&id| !self.same(one, id)).collect();
                        let first = self.chained(from, one, &[], 0, tempo).and_then(|into| Some(joined(into, Some(one), self.filled(one, to, &left, between - 1, tempo)?)));
                        first.or_else(|| {
                            let out = to.map_or(Some((Vec::new(), Vec::new())), |to| self.chained(one, to, &[], 0, tempo))?;
                            Some(joined(self.filled(from, Some(one), &left, between - 1, tempo)?, Some(one), out))
                        })
                    };
                    same.iter().filter_map(|&one| with(one)).take(OF_A_KIND).collect()
                }
            }
            _ => Vec::new(),
        };
        plans.into_iter().filter_map(|(put, ways)| self.fix(wanted, rows.clone(), put, ways)).collect()
    }

    /// `between` tracks of `pool` on from `from`, and into `to` when there is one.
    fn filled(&self, from: i64, to: Option<i64>, pool: &[i64], between: usize, tempo: f64) -> Option<(Vec<i64>, Vec<MixWay>)> {
        // On from it one at a time, and the last two looked for from both ends.
        let steps = if to.is_some() { between.saturating_sub(2) } else { between };
        let (mut tracks, mut ways) = self.onward(from, pool, steps, tempo)?;
        if let Some(to) = to {
            let left: Vec<i64> = pool.iter().copied().filter(|&id| !tracks.iter().any(|&held| self.same(held, id))).collect();
            let (last, joined) = self.chained(tracks.last().copied().unwrap_or(from), to, &left, between - steps, tempo)?;
            tracks.extend(last);
            ways.extend(joined);
        }
        Some((tracks, ways))
    }

    fn chained(&self, from: i64, to: i64, pool: &[i64], between: usize, tempo: f64) -> Option<(Vec<i64>, Vec<MixWay>)> {
        let plan = bridges::chain(self.library.mix, self.library.scale, from, to, pool, between, tempo)?;
        Some((plan.tracks[1..=between].to_vec(), plan.ways))
    }

    /// `steps` tracks of `pool` on from `from`, each the one that mixes in best.
    fn onward(&self, from: i64, pool: &[i64], steps: usize, tempo: f64) -> Option<(Vec<i64>, Vec<MixWay>)> {
        let library = self.library;
        let (mut tracks, mut ways): (Vec<i64>, Vec<MixWay>) = (Vec::new(), Vec::new());
        for _ in 0..steps {
            let last = tracks.last().copied().unwrap_or(from);
            let next = bridges::through(library.mix, library.scale, Some(last), None, pool, tempo).into_iter().find(|next| !self.same(next.track, last) && !tracks.iter().any(|&held| self.same(held, next.track)))?;
            tracks.push(next.track);
            ways.extend(next.into);
        }
        Some((tracks, ways))
    }

    /// Whether row `to` and what is mixed on from it play in a run at `tempo`
    /// that has the rows up to `after`, and it is not too long for one.
    fn goes_on_at(&self, after: Option<usize>, to: usize, tempo: f64) -> bool {
        if self.doc.seams.contains(&to) {
            return true;
        }
        let ends = (to + 1..self.doc.tracks.len()).find(|&row| !self.mixed_into(row)).unwrap_or(self.doc.tracks.len());
        let begins = after.map_or(to, |mut row| {
            while self.mixed_into(row) {
                row -= 1;
            }
            row
        });
        let holds = |row: usize| self.track(row).and_then(|track| track.bpm()).is_some_and(|bpm| reaches(tempo, bpm));
        ends - begins <= RUN_UP_TO + 2 && (to..ends).all(holds)
    }

    /// The tracks of `pool` that may go in where row `row` starts, in a run at `tempo`,
    /// once the rows `gone` are: near the curve, of no artist who has his share
    /// of the hour, and none that is in the night already.
    fn suiting(&self, pool: &[i64], row: usize, tempo: f64, gone: &std::ops::Range<usize>) -> Vec<i64> {
        let library = self.library;
        let starts = self.starts.get(row).or(self.starts.last()).copied().unwrap_or(0.0);
        let length = self.doc.slot.as_ref().map_or(played_seconds(self.doc), |slot| f64::from(slot.length()) * 60.0).max(1.0);
        let curve = self.doc.curve.as_ref().map(|curve| curve.at((starts / length).clamp(0.0, 1.0) as f32));
        let playing = self.doc.tracks.iter().enumerate().filter(|(row, _)| !gone.contains(row)).filter_map(|(row, track)| Some((self.starts[row] / 60.0, *library.artists.get(&track.id)?)));
        let crowded = crowding(playing, starts / 60.0, &library.welcome);
        let held: Vec<&Track> = self.doc.tracks.iter().filter_map(|row| library.mix.track(row.id)).collect();
        let near = |most: f32| -> Vec<i64> {
            pool.iter()
                .copied()
                .filter(|id| curve.is_none_or(|curve| (library.energy)(*id).is_some_and(|energy| (energy - curve).abs() <= most)))
                .filter(|id| library.artists.get(id).is_none_or(|artist| !crowded.contains(artist)))
                .filter(|id| {
                    let Some(track) = library.mix.track(*id) else { return false };
                    track.bpm().is_some_and(|bpm| reaches(tempo, bpm)) && set::steady(track) && track.analysis.seconds <= LONGEST_PICK && !held.iter().any(|other| same_song(track, other) || same_recording(track, other))
                })
                .collect()
        };
        let nearest = near(NEAR);
        if nearest.len() >= ENOUGH { nearest } else { near(FAR) }
    }

    fn same(&self, a: i64, b: i64) -> bool {
        let mix = self.library.mix;
        mix.track(a).zip(mix.track(b)).is_some_and(|(a, b)| same_song(a, b) || same_recording(a, b))
    }

    /// `put` in the place of `rows`, mixed by `ways`, as edits; none when they
    /// can't all be made.
    fn fix(&self, wanted: Try, rows: std::ops::Range<usize>, put: Vec<i64>, ways: Vec<MixWay>) -> Option<Found> {
        // Each has room for one of his by itself: together they may be too many.
        let artists: Vec<i64> = put.iter().filter_map(|id| self.library.artists.get(id)).copied().filter(|artist| !self.library.welcome.contains(artist)).collect();
        if artists.iter().enumerate().any(|(k, artist)| artists[..k].contains(artist)) {
            return None;
        }
        let out: Vec<i64> = rows.clone().map(|row| self.id(row)).collect();
        let mut edits: Vec<SetEdit> = out.iter().map(|&track| SetEdit::Remove { track }).collect();
        edits.extend(put.iter().enumerate().map(|(k, &track)| SetEdit::Place { track, at: rows.start + k, stellys: true }));
        let mut chain: Vec<i64> = wanted.after.map(|row| self.id(row)).into_iter().chain(put.iter().copied()).collect();
        chain.extend(wanted.before.map(|row| self.id(row)));
        let way = |to: i64| ways.iter().find(|way| way.to == to);
        let joins: Vec<FixJoin> = chain.windows(2).map(|pair| FixJoin { from: pair[0], to: pair[1], score: way(pair[1]).map(|way| way.score) }).collect();
        edits.extend(joins.iter().filter_map(|join| Some(SetEdit::Way { from: join.from, to: join.to, way: way(join.to)?.clone() })));
        let mut after = self.doc.clone();
        for edit in &edits {
            after.apply(edit.clone()).ok()?;
        }
        // The cut it leaves may be where the track taken out went in well.
        if wanted.cut && risky_transitions(&after).len() >= risky_transitions(self.doc).len() {
            return None;
        }
        if after.lengths.len() == after.tracks.len() {
            for (row, length) in after.tracks.iter().zip(&mut after.lengths).filter(|(row, _)| put.contains(&row.id)) {
                *length = self.library.mix.track(row.id).map(|track| track.analysis.seconds);
            }
        }
        let asked = self.asked_out(&out, &put);
        Some(Found { asked, kind: wanted.kind, out, put, joins, longer: played_seconds(&after) - played_seconds(self.doc), edits })
    }

    /// Why nothing fixes `at`.
    fn why(&self, at: FixAt) -> Unfixed {
        let row = |id: i64| self.doc.tracks.iter().position(|row| row.id == id);
        let stays = |row: usize| !self.may_go(row) || self.source_of(self.id(row)).is_some();
        match at {
            FixAt::Track { track } => match row(track) {
                Some(at) if stays(at) => Unfixed::Yours,
                _ => Unfixed::Nothing,
            },
            FixAt::Transition { from, to } => {
                let Some((from, to)) = row(from).zip(row(to)) else { return Unfixed::Nothing };
                let run = self.doc.run_first(from).and_then(|id| self.library.mix.track(id)?.bpm());
                let next = self.track(to).and_then(|track| track.bpm());
                match run.zip(next).filter(|(run, next)| !reaches(*run, *next)) {
                    Some((run, next)) => Unfixed::Tempo { from: run, to: next, yours: stays(from) || stays(to) },
                    None if stays(from) && stays(to) => Unfixed::Yours,
                    None => Unfixed::Nothing,
                }
            }
        }
    }
}

/// Whether a track at `bpm` plays within the stretch allowed at `tempo`.
fn reaches(tempo: f64, bpm: f64) -> bool {
    (fold(bpm / tempo) - 1.0).abs() <= SET_STRETCH / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::tests::{near, synthetic, track, DIMENSIONS};
    use rand::rngs::StdRng;
    use rand::SeedableRng;
    use stelly_core::mixing::OK_FROM;
    use stelly_core::sets::{CrateEntry, SetTrack};

    /// A library of one sound in which the tracks `tempi` name play at those,
    /// and 1000 to 1059 at 124; every other is of its own.
    fn library(tempi: &[(i64, f64)]) -> (Mix, Vec<i64>) {
        let mut rng = StdRng::seed_from_u64(11);
        let sound = near(&[0.0; DIMENSIONS], 1.0, &mut rng);
        let spares = (1000..1060).map(|id| (id, 124.0));
        let ours: Vec<(i64, f64)> = tempi.iter().copied().chain(spares).collect();
        let entries = ours.iter().map(|&(id, bpm)| (id, track(id as usize, bpm, 240.0, &sound, &mut rng)));
        let entries: Vec<(i64, Track)> = entries.chain(synthetic(60, 5).into_iter().map(|(id, track)| (id + 5000, track))).collect();
        (Mix::new(entries), (1000..1060).collect())
    }

    /// The set of `ids`, each Stelly's, mixed where the library says so.
    fn set(mix: &Mix, scale: SoundScale, ids: &[i64]) -> SetDoc {
        let mut doc = SetDoc { id: 1, tracks: ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect(), ..SetDoc::default() };
        doc.lengths = vec![Some(240.0); ids.len()];
        for pair in ids.windows(2) {
            let first = doc.run_first(ids.iter().position(|id| *id == pair[0]).unwrap()).unwrap();
            let tempo = mix.track(first).unwrap().bpm().unwrap();
            // At one tempo they mix here, whatever they sound like.
            if reaches(tempo, mix.track(pair[1]).unwrap().bpm().unwrap()) {
                let plain = MixWay { to: pair[1], score: 0.4, ratio: 1.0, out_at: (200.0, 216.0), into_at: (0.0, 16.0), ..MixWay::default() };
                doc.set_way(bridges::chain(mix, scale, pair[0], pair[1], &[], 0, tempo).map_or(plain, |plan| plan.ways[0].clone()));
            }
        }
        doc
    }

    fn found(mix: &Mix, pool: &[i64], doc: &SetDoc, at: FixAt) -> Result<Vec<Found>, Unfixed> {
        let scale = bridges::Scales::default().of(mix);
        let library = Library { mix, scale, energy: &|_| Some(0.5), pool, artists: &HashMap::new(), welcome: HashSet::new(), sources: vec![] };
        let search = search(doc, at, &library);
        search.unfixed.map_or(Ok(search.fixes), Err)
    }

    /// `fix` made to `doc`.
    fn made(doc: &SetDoc, fix: &Found) -> SetDoc {
        let mut doc = doc.clone();
        fix.edits.iter().for_each(|edit| doc.apply(edit.clone()).unwrap());
        doc
    }

    #[test]
    fn a_track_that_stands_apart_is_swapped_and_rates_as_said() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (4, 125.0), (5, 124.0)]);
        let doc = set(&mix, bridges::Scales::default().of(&mix), &[1, 2, 3, 4, 5]);
        assert_eq!(risky_transitions(&doc), [(2, 3), (3, 4)]);
        let fixes = found(&mix, &pool, &doc, FixAt::Transition { from: 2, to: 3 }).unwrap();
        let best = &fixes[0];
        assert_eq!((best.kind, &best.out[..]), (FixKind::Swap, &[3][..]));
        let after = made(&doc, best);
        assert!(risky_transitions(&after).is_empty());
        assert_eq!(after.tracks.len(), 5);
        assert!(after.tracks.iter().all(|row| row.open && !row.mine), "what is put in is Stelly's");
        for join in &best.joins {
            let way = after.plan.ways.iter().find(|way| way.to == join.to).unwrap();
            assert_eq!(Some(way.score), join.score);
            assert!(way.score >= OK_FROM);
        }
        assert!(fixes.len() <= OFFERED && fixes.iter().all(|fix| fix.kind != FixKind::Remove), "nothing is taken out while something goes there");
    }

    #[test]
    fn the_djs_own_tracks_stay_and_the_place_says_why() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (4, 125.0), (5, 124.0)]);
        let mut doc = set(&mix, bridges::Scales::default().of(&mix), &[1, 2, 3, 4, 5]);
        doc.crate_tracks = vec![CrateEntry { track: 3, anchor: None }];
        let why = found(&mix, &pool, &doc, FixAt::Transition { from: 2, to: 3 }).unwrap_err();
        assert!(matches!(why, Unfixed::Tempo { from, to, yours: true } if from.round() == 124.0 && to.round() == 97.0), "{why:?}");
        assert_eq!(found(&mix, &pool, &doc, FixAt::Track { track: 3 }), Err(Unfixed::Yours));
        // Locked is as good as theirs.
        doc.crate_tracks.clear();
        doc.tracks[2].open = false;
        assert_eq!(found(&mix, &pool, &doc, FixAt::Transition { from: 3, to: 4 }).map_err(|_| ()), Err(()));
    }

    #[test]
    fn what_was_asked_for_goes_last_and_only_when_chosen() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (4, 125.0), (5, 124.0), (30, 124.0), (31, 97.0)]);
        let scale = bridges::Scales::default().of(&mix);
        let doc = set(&mix, scale, &[1, 2, 3, 4, 5]);
        let look = |doc: &SetDoc, of: &[i64], at| {
            let sources = vec![("Mirage".to_string(), of.iter().copied().collect())];
            search(doc, at, &Library { mix: &mix, scale, energy: &|_| Some(0.5), pool: &pool, artists: &HashMap::new(), welcome: HashSet::new(), sources })
        };
        for at in [FixAt::Transition { from: 2, to: 3 }, FixAt::Track { track: 3 }] {
            // Nobody asked for 3: gone, as ever.
            let free = look(&doc, &[], at);
            assert!(free.fixes.iter().any(|fix| fix.out.contains(&3)) && free.costly.is_empty());
            // Asked for, with nothing else of theirs that goes there: to choose.
            let kept = look(&doc, &[3, 31], at);
            assert!(!kept.fixes.iter().any(|fix| fix.out.contains(&3)));
            assert_eq!(kept.unfixed.is_some(), kept.fixes.is_empty());
            let best = &kept.costly[0];
            assert_eq!((best.kind, &best.asked[..]), (FixKind::Swap, &[AskedOut { track: 3, from: "Mirage".into() }][..]));
            assert!(risky_transitions(&made(&doc, best)).is_empty());
            // Another of theirs does: what was asked for is still there.
            let same = look(&doc, &[3, 30, 31], at);
            assert_eq!((&same.fixes[0].out[..], &same.fixes[0].put[..]), (&[3][..], &[30][..]));
            assert!(same.fixes[0].asked.is_empty() && same.unfixed.is_none());
            assert!(same.costly.iter().all(|fix| !fix.asked.is_empty()));
        }
        // Both of a pair called fine stay, whatever is asked.
        let fine = SetDoc { fine: vec![(3, 4)], ..doc };
        let look = look(&fine, &[], FixAt::Transition { from: 2, to: 3 });
        assert!(!look.fixes.iter().any(|fix| fix.out.contains(&3)));
    }

    #[test]
    fn with_nothing_to_put_in_what_stands_alone_is_taken_out() {
        let (mix, _) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (6, 97.5), (4, 125.0), (5, 124.0)]);
        let doc = set(&mix, bridges::Scales::default().of(&mix), &[1, 2, 3, 6, 4, 5]);
        let fixes = found(&mix, &[], &doc, FixAt::Transition { from: 2, to: 3 }).unwrap();
        assert_eq!((fixes[0].kind, &fixes[0].out[..]), (FixKind::Remove, &[3, 6][..]), "both: one would leave the other as it was");
        assert!(risky_transitions(&made(&doc, &fixes[0])).is_empty());
        assert!(fixes[0].longer < -300.0, "{}", fixes[0].longer);
    }

    #[test]
    fn what_follows_must_play_at_the_tempo_too() {
        // The night goes on at 97 for good: nothing at 124 is of any use, and
        // no track between changes the tempo of a run.
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (4, 97.0), (5, 97.0), (6, 97.0), (7, 97.0)]);
        let doc = set(&mix, bridges::Scales::default().of(&mix), &[1, 2, 3, 4, 5, 6, 7]);
        let why = found(&mix, &pool, &doc, FixAt::Transition { from: 2, to: 3 }).unwrap_err();
        assert!(matches!(why, Unfixed::Tempo { yours: false, .. }), "{why:?}");
    }

    #[test]
    fn a_few_tracks_at_a_tempo_of_their_own_are_swapped_together() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (4, 97.0), (5, 97.0), (6, 125.0), (7, 160.0)]);
        let scale = bridges::Scales::default().of(&mix);
        let doc = set(&mix, scale, &[1, 2, 3, 4, 5, 6]);
        let best = &found(&mix, &pool, &doc, FixAt::Transition { from: 2, to: 3 }).unwrap()[0];
        assert_eq!((best.kind, &best.out[..], best.put.len()), (FixKind::Swap, &[3, 4, 5][..], 3));
        assert!(risky_transitions(&made(&doc, best)).is_empty());
        // What is after plays at another tempo still: one cut for the two.
        let doc = set(&mix, scale, &[1, 2, 3, 4, 7]);
        let best = &found(&mix, &pool, &doc, FixAt::Transition { from: 2, to: 3 }).unwrap()[0];
        assert_eq!((&best.out[..], best.joins.last().unwrap().score), (&[3, 4][..], None));
        assert_eq!((risky_transitions(&doc).len(), risky_transitions(&made(&doc, best)).len()), (2, 1));
    }

    #[test]
    fn a_few_swapped_together_keep_one_of_what_was_asked_for() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (4, 97.0), (5, 97.0), (6, 125.0), (30, 124.0), (31, 97.0)]);
        let scale = bridges::Scales::default().of(&mix);
        let doc = set(&mix, scale, &[1, 2, 3, 4, 5, 6]);
        let sources = vec![("Mirage".to_string(), HashSet::from([4, 30, 31]))];
        let library = Library { mix: &mix, scale, energy: &|_| Some(0.5), pool: &pool, artists: &HashMap::new(), welcome: HashSet::new(), sources };
        let best = &search(&doc, FixAt::Transition { from: 2, to: 3 }, &library).fixes[0];
        assert_eq!((&best.out[..], best.put.len(), best.put.contains(&30)), (&[3, 4, 5][..], 3, true));
        assert!(risky_transitions(&made(&doc, best)).is_empty());
    }

    #[test]
    fn a_fix_leaves_no_new_cut_for_the_one_it_mends() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (6, 97.5), (4, 97.0), (5, 97.0), (7, 97.0), (8, 97.0)]);
        let mut doc = set(&mix, bridges::Scales::default().of(&mix), &[1, 2, 3, 6, 4, 5, 7, 8]);
        // A run begins at 6, which 3 goes into well.
        doc.seams = vec![3];
        assert_eq!(risky_transitions(&doc), [(2, 3)]);
        for fix in found(&mix, &pool, &doc, FixAt::Transition { from: 2, to: 3 }).unwrap_or_default() {
            assert!(risky_transitions(&made(&doc, &fix)).is_empty(), "{:?} for {:?}", fix.put, fix.out);
        }
    }

    #[test]
    fn a_track_that_cant_play_is_replaced() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 124.0)]);
        let doc = set(&mix, bridges::Scales::default().of(&mix), &[1, 2, 3]);
        for track in [1, 2, 3] {
            let fixes = found(&mix, &pool, &doc, FixAt::Track { track }).unwrap();
            assert_eq!((fixes[0].kind, &fixes[0].out[..], fixes[0].put.len()), (FixKind::Swap, &[track][..], 1));
            assert!(risky_transitions(&made(&doc, &fixes[0])).is_empty());
        }
    }

    #[test]
    fn a_fix_keeps_to_the_artists_share_and_the_curve() {
        let (mix, pool) = library(&[(1, 124.0), (2, 124.0), (3, 97.0), (4, 125.0), (5, 124.0)]);
        let doc = set(&mix, bridges::Scales::default().of(&mix), &[1, 2, 3, 4, 5]);
        // All but one are of an artist with three there already.
        let artists: HashMap<i64, i64> = pool.iter().filter(|id| **id != 1007).chain(&[1, 2, 4, 5]).map(|&id| (id, 9)).collect();
        let library = Library { mix: &mix, scale: bridges::Scales::default().of(&mix), energy: &|_| Some(0.5), pool: &pool, artists: &artists, welcome: HashSet::new(), sources: vec![] };
        for fix in search(&doc, FixAt::Transition { from: 2, to: 3 }, &library).fixes {
            assert!(fix.put.iter().all(|id| *id == 1007), "{:?}", fix.put);
        }
    }
}
