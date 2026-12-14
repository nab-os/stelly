//! Drafting a set: its night laid out along the slot from what the person
//! asked for. The tracks they put there or locked stay, the anchors go as
//! near their times as a bridge of whole tracks lands them, the loose crate
//! tracks go where the curve's energy is nearest theirs and they mix in, and
//! the space fills the rest, each stretch planned from the tracks whose
//! energy sits within a band around the curve there.
//!
//! Every stretch is planned at its first track's tempo, as stelly-mix plans
//! a run, so the night moves tempo at the tracks the draft keeps, or by a
//! cut. A stretch nothing mixes across stays a cut: the draft as a whole
//! never fails, short of being cancelled.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use stelly_core::api::{MixFillRequest, MixPlan, MixWay, SET_STRETCH};
use stelly_core::mixing::{RUN_UP_TO, SMOOTH_FROM, UNKNOWN_LENGTH};
use stelly_core::sets::{starts, Curve, SetDoc, SetTrack};
use stelly_mix::mix::Mix;
use stelly_mix::set;
use stelly_mix::transitions::fold;

use crate::bridges;

/// How far either side of the curve a drafted track's energy may sit.
const BAND: f32 = 0.08;
/// How much the band widens at a time while too few tracks fit in it.
const BAND_STEP: f32 = 0.04;
/// The widest the band gets, however few fit.
const BAND_MOST: f32 = 0.2;
/// The tracks a band holds at least, where it can.
const BAND_ENOUGH: usize = 20;
/// Minutes a track plays for, about: a stretch to an anchor is tried with
/// its length over this many tracks between, and a few either side.
const MINUTES_A_TRACK: f64 = 4.0;
const COUNTS_AROUND: usize = 3;
/// A stretch is planned this many minutes at a time, each piece from the
/// band at its middle, so a long one follows the curve, not its middle.
const CHUNK_MINUTES: f64 = 10.0;
/// A stretch up to this long is planned in one go.
const ONE_GO_MINUTES: f64 = 15.0;
/// An anchor asked for this early in the slot opens the set.
const OPENS_BY: f64 = 2.0;
/// The tracks tried to open a set towards its first anchor.
const OPENER_TRIES: usize = 3;
/// The stretches a loose crate track is tried in, those nearest its energy.
const CRATE_TRIES: usize = 2;
/// stelly-mix counts a plan's length at the tempo the tracks play at, the
/// set's own at their written one: the end is planned a little long and cut
/// back at the first transition past it.
const OVERSHOOT: f64 = 1.1;

/// Why a draft gave nothing back.
#[derive(Debug, PartialEq)]
pub enum Drafted {
    /// A newer edit cancelled it.
    Cancelled,
}

/// Rows the draft keeps together, from where the first is asked to play,
/// in minutes into the slot, with the ways into each after the first.
struct Piece {
    rows: Vec<SetTrack>,
    ways: Vec<Option<MixWay>>,
    at: f64,
}

/// The run from `from` to `to` through the tracks of `pool` whose energy is
/// within `band`, none of `avoid`: the one arriving nearest `minutes` after
/// `from` starts, of those through about a track every four minutes. With
/// no `to`, a run from `from` that plays for `minutes`. `None` when nothing
/// mixes there.
#[allow(clippy::too_many_arguments)]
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
    let ends = |id: i64| id == from || Some(id) == to;
    let avoid: Vec<i64> = avoid.iter().copied().filter(|&id| !ends(id)).collect();
    let avoided: HashSet<i64> = avoid.iter().copied().collect();
    let among: Vec<i64> = pool
        .iter()
        .copied()
        .filter(|&id| !ends(id) && !avoided.contains(&id) && energy(id).is_some_and(|e| e >= band.0 && e <= band.1))
        .collect();
    let minutes = minutes.max(0.0);
    let Some(to) = to else {
        let plan = bridges::onward_among(mix, from, &among, minutes * 60.0, &avoid, SET_STRETCH).ok()?;
        return (!plan.ways.is_empty()).then_some(plan);
    };
    let around = (minutes / MINUTES_A_TRACK).round() as usize;
    let miss = |plan: &MixPlan| (arrival(plan) - minutes * 60.0).abs();
    (around.saturating_sub(COUNTS_AROUND)..=around + COUNTS_AROUND)
        .filter_map(|between| {
            let ask = MixFillRequest { from, to, between, like: None, avoid: avoid.clone(), stretch: SET_STRETCH };
            bridges::fill_among(mix, &ask, &among).ok()
        })
        .min_by(|a, b| miss(a).total_cmp(&miss(b)).then(b.mean_score.total_cmp(&a.mean_score)))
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
/// no curve has nothing to draft towards and comes back as it is.
pub fn draft(mix: &Mix, energy: &dyn Fn(i64) -> Option<f32>, space: &[i64], doc: &SetDoc, cancel: &AtomicBool) -> Result<SetDoc, Drafted> {
    let (Some(slot), Some(curve)) = (&doc.slot, &doc.curve) else {
        return Ok(doc.clone());
    };
    let loose: Vec<i64> = doc.crate_tracks.iter().filter(|entry| entry.anchor.is_none()).map(|entry| entry.track).collect();
    let mut pieces = kept(doc, &loose);
    let used: HashSet<i64> = pieces.iter().flat_map(|piece| piece.rows.iter().map(|row| row.id)).collect();
    let pool: Vec<i64> = if doc.crate_only {
        loose.iter().copied().filter(|id| !used.contains(id)).collect()
    } else {
        space.iter().copied().filter(|id| !used.contains(id) && !loose.contains(id)).collect()
    };
    let mut drafter = Drafter {
        mix,
        energy,
        curve,
        minutes: f64::from(slot.length()),
        pool,
        loose: &loose,
        crate_only: doc.crate_only,
        used,
        cancel,
        rows: Vec::new(),
        ways: Vec::new(),
        lengths: Vec::new(),
        clock: 0.0,
    };
    drafter.check()?;
    let mut fills: Vec<Option<MixPlan>> = pieces.iter().map(|_| None).collect();
    if pieces.first().is_none_or(|piece| piece.at > OPENS_BY) {
        if let Some((opener, fill)) = drafter.open(pieces.first()) {
            let row = drafter.row(opener);
            pieces.insert(0, Piece { rows: vec![row], ways: vec![None], at: 0.0 });
            fills.insert(0, fill);
        }
    }
    if !doc.crate_only {
        for &track in &loose {
            drafter.check()?;
            if !drafter.used.contains(&track) {
                drafter.place(track, &mut pieces, &mut fills);
            }
        }
    }
    for (i, piece) in pieces.iter().enumerate() {
        drafter.check()?;
        let mut rows = piece.rows.iter().cloned().zip(piece.ways.iter().cloned());
        let Some((first, _)) = rows.next() else { continue };
        let way = if i == 0 {
            None
        } else {
            match fills[i - 1].take() {
                Some(plan) => drafter.take(plan, true),
                None => drafter.stretch(Some(first.id), piece.at)?,
            }
        };
        drafter.push(first, way);
        for (row, way) in rows {
            drafter.push(row, way);
        }
    }
    let minutes = drafter.minutes;
    drafter.stretch(None, minutes)?;
    Ok(drafter.into_doc(doc))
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
    /// What stretches are filled from.
    pool: Vec<i64>,
    loose: &'a [i64],
    crate_only: bool,
    /// Every track in the night or kept for it.
    used: HashSet<i64>,
    cancel: &'a AtomicBool,
    rows: Vec<SetTrack>,
    /// The way into each row, none into the first or after a cut.
    ways: Vec<Option<MixWay>>,
    lengths: Vec<f64>,
    /// Seconds into the slot the last row starts.
    clock: f64,
}

impl Drafter<'_> {
    fn check(&self) -> Result<(), Drafted> {
        if self.cancel.load(Ordering::Relaxed) {
            Err(Drafted::Cancelled)
        } else {
            Ok(())
        }
    }

    fn length(&self, id: i64) -> f64 {
        self.mix.track(id).map_or(UNKNOWN_LENGTH, |track| track.analysis.seconds)
    }

    fn curve_at(&self, minute: f64) -> f32 {
        self.curve.at((minute / self.minutes.max(1.0)).clamp(0.0, 1.0) as f32)
    }

    /// A row the draft puts in: from the crate is the person's.
    fn row(&self, id: i64) -> SetTrack {
        SetTrack { id, mine: self.loose.contains(&id), open: true, asked_at: None }
    }

    /// `bridge_in_band` from the pool tracks within reach of `tempo`, the
    /// tempo of the stretch it is part of, `from`'s when none, its band the
    /// curve's at `centre`. A stretch planned a piece at a time stays at its
    /// first track's tempo, as one planned in one go does.
    fn bridge(&self, from: i64, to: Option<i64>, minutes: f64, centre: f64, tempo: Option<f64>) -> Option<MixPlan> {
        let tempo = tempo.or_else(|| self.tempo_of(from));
        let pool: Vec<i64> = match tempo {
            Some(tempo) => self.pool.iter().copied().filter(|&id| self.tempo_of(id).is_some_and(|bpm| reaches(tempo, bpm))).collect(),
            None => self.pool.clone(),
        };
        let band = band(self.energy, &pool, self.curve_at(centre), &self.used);
        let avoid: Vec<i64> = self.used.iter().copied().collect();
        bridge_in_band(self.mix, self.energy, &pool, from, to, minutes, band, &avoid)
    }

    fn tempo_of(&self, id: i64) -> Option<f64> {
        self.mix.track(id)?.bpm()
    }

    /// A track to open with and the run from it into the first piece: the
    /// loose crate tracks, then the pool, nearest the curve's start in
    /// energy, those that can reach the first piece's tempo first.
    fn open(&mut self, first: Option<&Piece>) -> Option<(i64, Option<MixPlan>)> {
        let target = first.map(|piece| (piece.rows[0].id, piece.at));
        let tempo = target.and_then(|(id, _)| self.mix.track(id)?.bpm());
        let start = self.curve_at(0.0);
        let mut candidates: Vec<(bool, f32, i64)> = self
            .loose
            .iter()
            .chain(&self.pool)
            .copied()
            .filter(|id| !self.used.contains(id))
            .filter_map(|id| {
                let track = self.mix.track(id).filter(|track| set::steady(track))?;
                let bpm = track.bpm()?;
                let off = (self.energy)(id).map_or(1.0, |e| (e - start).abs());
                Some((!tempo.is_none_or(|tempo| reaches(tempo, bpm)), off, id))
            })
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        candidates.dedup_by_key(|candidate| candidate.2);
        let &(_, _, fallback) = candidates.first()?;
        let opened = |opener: i64, plan: Option<MixPlan>, drafter: &mut Self| {
            drafter.used.insert(opener);
            drafter.used.extend(plan.iter().flat_map(|plan| plan.tracks.iter().copied()));
            Some((opener, plan))
        };
        // A first piece further off is planned towards as any stretch is.
        let Some((to, at)) = target.filter(|&(_, at)| at <= ONE_GO_MINUTES) else {
            return opened(fallback, None, self);
        };
        for &(_, _, opener) in candidates.iter().take(OPENER_TRIES) {
            if let Some(plan) = self.bridge(opener, Some(to), at, at / 2.0, None) {
                return opened(opener, Some(plan), self);
            }
        }
        opened(fallback, None, self)
    }

    /// Seconds from the first row of `piece` to its last.
    fn span(&self, piece: &Piece) -> f64 {
        piece.rows.windows(2).zip(&piece.ways[1..]).map(|(pair, way)| way.as_ref().map_or(self.length(pair[0].id), advance)).sum()
    }

    /// Places a loose crate track in the stretch, of those not yet filled,
    /// where the curve comes nearest its energy, bridged in from the piece
    /// before. One that mixes in nowhere is left out.
    fn place(&mut self, track: i64, pieces: &mut Vec<Piece>, fills: &mut Vec<Option<MixPlan>>) {
        let energy = (self.energy)(track);
        let mut spots: Vec<(f32, usize, f64, f64)> = Vec::new();
        for (i, piece) in pieces.iter().enumerate() {
            if fills[i].is_some() {
                continue;
            }
            let start = piece.at + self.span(piece) / 60.0;
            let end = pieces.get(i + 1).map_or(self.minutes, |next| next.at);
            if end - start < 2.0 {
                continue;
            }
            let minutes = (start.ceil() as i64 + 1..=end.floor() as i64 - 1).map(|m| m as f64);
            let off = |minute: f64| energy.map_or(0.0, |e| (self.curve_at(minute) - e).abs());
            if let Some(at) = minutes.min_by(|a, b| off(*a).total_cmp(&off(*b))) {
                spots.push((off(at), i, start, at));
            }
        }
        spots.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(_, i, start, at) in spots.iter().take(CRATE_TRIES) {
            let from = pieces[i].rows.last().map(|row| row.id).expect("a piece has rows");
            if let Some(plan) = self.bridge(from, Some(track), at - start, (start + at) / 2.0, None) {
                let arrives = start + arrival(&plan) / 60.0;
                self.used.extend(plan.tracks.iter().copied());
                pieces.insert(i + 1, Piece { rows: vec![self.row(track)], ways: vec![None], at: arrives });
                fills[i] = Some(plan);
                fills.insert(i + 1, None);
                return;
            }
        }
    }

    /// Adds a row after the last, the way into it, if any, setting when it
    /// starts.
    fn push(&mut self, row: SetTrack, way: Option<MixWay>) {
        if let Some(&last) = self.lengths.last() {
            self.clock += way.as_ref().map_or(last, advance);
        }
        self.used.insert(row.id);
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

    /// Fills the night from its last row towards `to`, asked for at minute
    /// `until`, giving back the way into it, none for a cut. With no `to`,
    /// fills it until a track starts at or past `until`, or nothing mixes
    /// on: with the crate alone the set then stops short, else it cuts to
    /// the pool track nearest the curve and goes on.
    fn stretch(&mut self, to: Option<i64>, until: f64) -> Result<Option<MixWay>, Drafted> {
        let mut tempo = self.rows.last().and_then(|row| self.tempo_of(row.id));
        loop {
            self.check()?;
            let Some(from) = self.rows.last().map(|row| row.id) else {
                return Ok(None);
            };
            let now = self.clock / 60.0;
            let heard = self.clock + self.ways.last().and_then(|way| way.as_ref()).map_or(0.0, |way| way.into_at.0);
            if to.is_none() && heard >= until * 60.0 {
                return Ok(None);
            }
            let left = until - now;
            if let Some(to) = to {
                if left <= ONE_GO_MINUTES {
                    let plan = self.bridge(from, Some(to), left, now + left.max(0.0) / 2.0, tempo);
                    return Ok(plan.and_then(|plan| self.take(plan, true)));
                }
            }
            let ends = to.is_none() && left <= ONE_GO_MINUTES;
            let chunk = if ends { left * OVERSHOOT } else { CHUNK_MINUTES };
            match self.bridge(from, None, chunk, now + chunk / 2.0, tempo) {
                Some(plan) => {
                    let plan = if ends { ended(plan, left * 60.0) } else { plan };
                    self.take(plan, false);
                }
                None => match to {
                    Some(to) => {
                        let plan = self.bridge(from, Some(to), left, now + left / 2.0, tempo);
                        return Ok(plan.and_then(|plan| self.take(plan, true)));
                    }
                    None if self.crate_only => return Ok(None),
                    None => match self.fresh(now) {
                        Some(id) => {
                            let row = self.row(id);
                            self.push(row, None);
                            // After a cut the night is at the new track's tempo.
                            tempo = self.tempo_of(id);
                        }
                        None => return Ok(None),
                    },
                },
            }
        }
    }

    /// The pool track not yet used nearest the curve at `minute` in energy
    /// that a run can start from.
    fn fresh(&self, minute: f64) -> Option<i64> {
        let at = self.curve_at(minute);
        self.pool
            .iter()
            .copied()
            .filter(|id| !self.used.contains(id))
            .filter(|&id| self.mix.track(id).is_some_and(|track| set::steady(track) && track.bpm().is_some()))
            .filter_map(|id| Some(((self.energy)(id)?, id)))
            .min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()))
            .map(|(_, id)| id)
    }

    /// The set the night makes of `doc`.
    fn into_doc(self, doc: &SetDoc) -> SetDoc {
        let end = self.clock + self.lengths.last().copied().unwrap_or(0.0);
        let short = ((self.minutes * 60.0 - end) / 60.0).round();
        let ways: Vec<MixWay> = self.ways.into_iter().flatten().collect();
        let mean_score = if ways.is_empty() { 0.0 } else { ways.iter().map(|way| way.score).sum::<f64>() / ways.len() as f64 };
        let heard = self.clock + ways.last().filter(|way| Some(way.to) == self.rows.last().map(|row| row.id)).map_or(0.0, |way| way.into_at.0);
        let mut drafted = SetDoc {
            doesnt_fit: self.loose.iter().copied().filter(|id| !self.rows.iter().any(|row| row.id == *id)).collect(),
            short_by: (short >= 1.0).then_some(short as u32),
            plan: MixPlan { tracks: self.rows.iter().map(|row| row.id).collect(), ways, seconds: heard, mean_score },
            lengths: self.lengths.into_iter().map(Some).collect(),
            tracks: self.rows,
            seams: Vec::new(),
            ..doc.clone()
        };
        split_runs(&mut drafted);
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

/// Splits a set of more tracks than a run holds into runs of at most
/// `RUN_UP_TO`: each window of that many is split at its calmest smooth
/// transition in its middle half, by the curve's energy where it plays,
/// the one nearer the middle of two as calm, or, with none there, at the
/// smooth one nearest the middle, or the middle. The rows where a run
/// starts go to `seams`, and the ways into them go: a run starts there.
pub fn split_runs(doc: &mut SetDoc) {
    doc.seams.clear();
    let rows = doc.tracks.len();
    if rows <= RUN_UP_TO {
        return;
    }
    let starts = starts(doc);
    let total = doc.slot.as_ref().map_or(starts[rows - 1], |slot| f64::from(slot.length()) * 60.0).max(1.0);
    let calm = |row: usize| doc.curve.as_ref().map_or(0.0, |curve| curve.at((starts[row] / total).clamp(0.0, 1.0) as f32));
    let smooth = |row: usize| {
        let into = doc.tracks[row].id;
        doc.plan.ways.iter().any(|way| way.to == into && way.score >= SMOOTH_FROM)
    };
    let mut from = 0;
    while rows - from > RUN_UP_TO {
        let middle = from + RUN_UP_TO / 2;
        let quarter = RUN_UP_TO / 4;
        let off = |row: usize| row.abs_diff(middle);
        let calmest = (middle - quarter..=middle + quarter)
            .filter(|&row| smooth(row))
            .min_by(|&a, &b| calm(a).total_cmp(&calm(b)).then(off(a).cmp(&off(b))));
        let seam = calmest
            .or_else(|| (from + 1..=from + RUN_UP_TO).filter(|&row| smooth(row)).min_by_key(|&row| off(row)))
            .unwrap_or(middle);
        doc.seams.push(seam);
        from = seam;
    }
    let cut: Vec<i64> = doc.seams.iter().map(|&row| doc.tracks[row].id).collect();
    doc.plan.ways.retain(|way| !cut.contains(&way.to));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridges::tests::{near, synthetic, track, DIMENSIONS};
    use rand::rngs::StdRng;
    use rand::SeedableRng;
    use stelly_core::sets::{CrateEntry, Shape, Slot};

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

    fn drafted(mix: &Mix, space: &[i64], doc: &SetDoc) -> SetDoc {
        draft(mix, &energy, space, doc, &AtomicBool::new(false)).unwrap()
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
        assert!(way_into(&out, row).is_some(), "bridged into, not cut to");
        let starts = starts(&out);
        let before = out.lengths[row - 1].unwrap();
        assert!((starts[row] - 30.0 * 60.0).abs() <= before, "{} s against {before} s", starts[row]);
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
        let mut doc = set(40, Shape::Steady);
        doc.crate_tracks = vec![CrateEntry { track: 1002, anchor: Some(20) }];
        let out = drafted(&mix, &ids, &doc);
        let row = out.tracks.iter().position(|row| row.id == 1002).unwrap();
        assert!(row > 0 && way_into(&out, row).is_none(), "a cut into it");
        assert!(out.tracks.len() > row + 1, "the set goes on after it");
        assert!(out.doesnt_fit.is_empty() && out.short_by.is_none());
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
        assert!(way_into(&doc, 40).is_none() && way_into(&doc, 70).is_none(), "a run starts there");
        assert_eq!(doc.plan.ways.len(), 127);
        // Within a run's length, nothing is split.
        doc.tracks.truncate(60);
        split_runs(&mut doc);
        assert!(doc.seams.is_empty());
    }

    #[test]
    fn a_cancelled_draft_returns_cancelled() {
        let (mix, ids) = library(100);
        let doc = set(30, Shape::Steady);
        assert_eq!(draft(&mix, &energy, &ids, &doc, &AtomicBool::new(true)), Err(Drafted::Cancelled));
        // A set with no slot has nothing to draft towards.
        let unslotted = SetDoc { slot: None, ..doc };
        assert_eq!(draft(&mix, &energy, &ids, &unslotted, &AtomicBool::new(false)), Ok(unslotted));
    }
}
