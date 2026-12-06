//! Editing a planned mix: keeping it to a track and planning the rest anew,
//! putting a track in, taking one out.
//!
//! A mix is its plan, its tracks in order and the way from each into the
//! next, and the render of that plan, one stream. An edit is a new plan made
//! of the old one's start and something new, which the server renders as
//! another stream. The render's timeline is laid out from the first track
//! on, each track placed by the ones before it and the ways between them, so
//! two plans that start alike sound alike, to the moment, up to where the
//! last track they share starts mixing out into a different one. That is
//! what lets a mix playing go on from its old stream into its new one
//! without being cut, see `MixSegment::agrees_with`.

use crate::api::{MixPlan, MixWay};
use crate::session::MixSegment;
use std::collections::HashSet;

impl MixSegment {
    /// The plan its render was made from.
    pub fn plan(&self) -> MixPlan {
        MixPlan { tracks: self.tracks(), ways: self.ways.clone(), ..Default::default() }
    }

    /// The second up to which its stream and `other`'s sound the same: the
    /// whole of it for the same render, else up to where the last track the
    /// two plans share, reached by the same ways, starts mixing out, in
    /// whichever of the two it does so first. Nothing when they do not even
    /// start with the same track, which sets the tempo of the whole.
    pub fn agrees_with(&self, other: &MixSegment) -> f64 {
        if self.key == other.key && !self.key.is_empty() {
            return f64::INFINITY;
        }
        let ways = self.ways.iter().zip(&other.ways).take_while(|(a, b)| a == b).count();
        // Track k is shared when every track and way before it is, and it
        // comes in at the same moment.
        let mut shared = 0;
        while shared <= ways
            && shared < self.cues.len().min(other.cues.len())
            && self.cues[shared].track_id == other.cues[shared].track_id
            && self.cues[shared].enters == other.cues[shared].enters
            && (shared == 0 || self.cues[shared - 1] == other.cues[shared - 1])
        {
            shared += 1;
        }
        let Some(last) = shared.checked_sub(1) else {
            return 0.0;
        };
        let mixes_out = |mix: &MixSegment| mix.cues[last].transition.map_or(mix.seconds, |(start, _)| start);
        mixes_out(self).min(mixes_out(other))
    }

    /// The first of its tracks whose way out can still be changed with the
    /// stream at second `at`: the one playing there, unless it is already
    /// mixing out into the next, whose way in is then being heard.
    pub fn open_from(&self, at: f64) -> usize {
        let Some(cue) = self.cue_at(at) else {
            return 0;
        };
        match self.cues[cue].transition {
            Some((start, _)) if at >= start => cue + 1,
            _ => cue,
        }
    }
}

/// `kept`, then `rest`, which is planned on from kept's last track and so
/// starts with it. `None` when it does not.
pub fn joined(kept: MixPlan, rest: MixPlan) -> Option<MixPlan> {
    if kept.tracks.last() != rest.tracks.first() || kept.tracks.is_empty() {
        return None;
    }
    let mut plan = kept;
    plan.tracks.extend(rest.tracks.into_iter().skip(1));
    plan.ways.extend(rest.ways);
    plan.seconds = 0.0;
    plan.mean_score = 0.0;
    Some(plan)
}

/// `rest` cut short before the first track in `taken`, its own first
/// excepted: a set planned on from a track knows nothing of what the mix
/// played before it, nor of what the queue has played, and a track is in
/// the queue once.
pub fn unrepeated(rest: MixPlan, taken: &HashSet<i64>) -> MixPlan {
    let keep = rest.tracks.iter().skip(1).position(|track| taken.contains(track)).map_or(rest.tracks.len(), |at| at + 1);
    rest.first(keep)
}

/// The plan without its track at `at`, the track before it mixed into the
/// one after by `across`. Without its first or last track, simply shorter,
/// with nothing to mix across. `None` for a way across that does not go
/// into the track after it, or a plan that would be left with one track,
/// which is no mix.
pub fn dropped(plan: MixPlan, at: usize, across: Option<MixWay>) -> Option<MixPlan> {
    if at >= plan.tracks.len() || plan.tracks.len() < 3 {
        return None;
    }
    if at == 0 {
        let mut plan = plan;
        plan.tracks.remove(0);
        plan.ways.remove(0);
        return Some(plan);
    }
    if at + 1 == plan.tracks.len() {
        return Some(plan.first(at));
    }
    let across = across.filter(|way| way.to == plan.tracks[at + 1])?;
    let mut plan = plan;
    plan.tracks.remove(at);
    // Ways `at - 1` and `at` went into and out of it; one way goes across.
    plan.ways.splice(at - 1..=at, [across]);
    Some(plan)
}

/// The plan with `into.to` put in after its track at `after`, mixed into
/// from it by `into` and out into the track that followed it by `out`.
/// `None` when either way is not between those tracks, or when there is a
/// track after and no way out into it.
pub fn inserted(plan: MixPlan, after: usize, into: MixWay, out: Option<MixWay>) -> Option<MixPlan> {
    if after >= plan.tracks.len() || plan.tracks.contains(&into.to) {
        return None;
    }
    let mut plan = plan;
    let next = plan.tracks.get(after + 1).copied();
    match next {
        None => {
            plan.tracks.push(into.to);
            plan.ways.push(into);
        }
        Some(next) => {
            let out = out.filter(|way| way.to == next)?;
            plan.tracks.insert(after + 1, into.to);
            plan.ways.splice(after..=after, [into, out]);
        }
    }
    Some(plan)
}

/// The first track of `old` whose way out `new` changes: from where the two
/// plans part, whichever way they do. `None` for the same plan.
pub fn first_change(old: &MixPlan, new: &MixPlan) -> Option<usize> {
    if old.tracks == new.tracks && old.ways == new.ways {
        return None;
    }
    let mut k = 0;
    loop {
        if old.tracks.get(k).is_none() || old.tracks.get(k) != new.tracks.get(k) {
            // Another track here: the way into it, out of the one before.
            return Some(k.saturating_sub(1));
        }
        if old.ways.get(k) != new.ways.get(k) {
            return Some(k);
        }
        k += 1;
    }
}

/// The way into `to` among `ways`, the best of them when there are several.
pub fn way_to(ways: &[MixWay], to: i64) -> Option<MixWay> {
    ways.iter().filter(|way| way.to == to).max_by(|a, b| a.score.total_cmp(&b.score)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MixCue;

    fn way(to: i64, score: f64) -> MixWay {
        MixWay { to, score, ..MixWay::default() }
    }

    fn plan(tracks: &[i64]) -> MixPlan {
        let ways = tracks.iter().skip(1).map(|&to| way(to, 0.5)).collect();
        MixPlan { tracks: tracks.to_vec(), ways, ..MixPlan::default() }
    }

    fn ways_to(plan: &MixPlan) -> Vec<i64> {
        plan.ways.iter().map(|way| way.to).collect()
    }

    #[test]
    fn a_replan_keeps_the_start_and_goes_on_from_its_last_track() {
        let kept = plan(&[1, 2, 3, 4, 5]).first(3);
        let rest = plan(&[3, 8, 9]);
        let joined = joined(kept.clone(), rest).unwrap();
        assert_eq!(joined.tracks, vec![1, 2, 3, 8, 9]);
        assert_eq!(ways_to(&joined), vec![2, 3, 8, 9], "a way into every track but the first");
        assert_eq!(super::joined(kept, plan(&[7, 8])), None, "not from the kept part's end");
    }

    #[test]
    fn a_replan_stops_before_what_the_queue_already_holds() {
        let taken: HashSet<i64> = [1, 2, 3, 9].into();
        let rest = unrepeated(plan(&[3, 8, 9, 10]), &taken);
        assert_eq!(rest.tracks, vec![3, 8], "its own first is the kept track");
        assert_eq!(ways_to(&rest), vec![8]);
        assert_eq!(unrepeated(plan(&[3, 8]), &taken).tracks, vec![3, 8]);
    }

    #[test]
    fn a_dropped_track_is_mixed_across() {
        let dropped = dropped(plan(&[1, 2, 3, 4]), 2, Some(way(4, 0.9))).unwrap();
        assert_eq!(dropped.tracks, vec![1, 2, 4]);
        assert_eq!(dropped.ways.iter().map(|way| (way.to, way.score)).collect::<Vec<_>>(), vec![(2, 0.5), (4, 0.9)]);

        // The last and the first are just cut off, and a mix of two would
        // be left with one track.
        assert_eq!(super::dropped(plan(&[1, 2, 3]), 2, None).unwrap().tracks, vec![1, 2]);
        let first = super::dropped(plan(&[1, 2, 3]), 0, None).unwrap();
        assert_eq!((ways_to(&first), first.tracks), (vec![3], vec![2, 3]));
        assert_eq!(super::dropped(plan(&[1, 2]), 1, None), None);
        // A way across into anything but the track after does not do.
        assert_eq!(super::dropped(plan(&[1, 2, 3, 4]), 2, Some(way(3, 0.9))), None);
        assert_eq!(super::dropped(plan(&[1, 2, 3, 4]), 2, None), None);
    }

    #[test]
    fn an_added_track_goes_between_its_ways() {
        let added = inserted(plan(&[1, 2, 3]), 1, way(7, 0.8), Some(way(3, 0.6))).unwrap();
        assert_eq!(added.tracks, vec![1, 2, 7, 3]);
        assert_eq!(added.ways.iter().map(|way| (way.to, way.score)).collect::<Vec<_>>(), vec![(2, 0.5), (7, 0.8), (3, 0.6)]);

        let appended = inserted(plan(&[1, 2]), 1, way(7, 0.8), None).unwrap();
        assert_eq!((ways_to(&appended), appended.tracks), (vec![2, 7], vec![1, 2, 7]));

        assert_eq!(inserted(plan(&[1, 2, 3]), 1, way(7, 0.8), None), None, "no way out into 3");
        assert_eq!(inserted(plan(&[1, 2, 3]), 1, way(7, 0.8), Some(way(1, 0.6))), None);
        assert_eq!(inserted(plan(&[1, 2, 3]), 0, way(3, 0.8), Some(way(2, 0.6))), None, "already in it");
    }

    #[test]
    fn an_edit_changes_the_mix_from_the_first_way_out_it_touches() {
        let old = plan(&[1, 2, 3, 4]);
        assert_eq!(first_change(&old, &old), None);
        assert_eq!(first_change(&old, &joined(old.clone().first(2), plan(&[2, 8, 9])).unwrap()), Some(1));
        assert_eq!(first_change(&old, &dropped(old.clone(), 2, Some(way(4, 0.9))).unwrap()), Some(1));
        assert_eq!(first_change(&old, &dropped(old.clone(), 3, None).unwrap()), Some(2), "3 no longer mixes out");
        assert_eq!(first_change(&old, &dropped(old.clone(), 0, None).unwrap()), Some(0));
        assert_eq!(first_change(&old, &inserted(old.clone(), 3, way(7, 0.5), None).unwrap()), Some(3));
        let mut rescored = old.clone();
        rescored.ways[2].score = 0.1;
        assert_eq!(first_change(&old, &rescored), Some(2));
    }

    #[test]
    fn the_best_way_into_a_track_is_found() {
        let ways = [way(4, 0.3), way(5, 0.9), way(4, 0.6)];
        assert_eq!(way_to(&ways, 4).map(|way| way.score), Some(0.6));
        assert_eq!(way_to(&ways, 6), None);
    }

    fn cue(track_id: i64, enters: f64, transition: Option<(f64, f64)>) -> MixCue {
        MixCue { track_id, enters, leaves: transition.map_or(400.0, |(_, end)| end), transition, swap: transition.map(|(a, b)| (a + b) / 2.0) }
    }

    /// Tracks 1, 2 and 3, and the same mix replanned after 2 into 8.
    fn old_and_new() -> (MixSegment, MixSegment) {
        let old = MixSegment {
            key: "old".into(),
            seconds: 400.0,
            cues: vec![cue(1, 0.0, Some((100.0, 130.0))), cue(2, 100.0, Some((220.0, 250.0))), cue(3, 220.0, None)],
            ways: vec![way(2, 0.5), way(3, 0.5)],
            ..MixSegment::default()
        };
        let new = MixSegment {
            key: "new".into(),
            seconds: 420.0,
            cues: vec![cue(1, 0.0, Some((100.0, 130.0))), cue(2, 100.0, Some((240.0, 270.0))), cue(8, 240.0, None)],
            ways: vec![way(2, 0.5), way(8, 0.7)],
            ..MixSegment::default()
        };
        (old, new)
    }

    #[test]
    fn two_renders_agree_until_their_shared_part_mixes_out() {
        let (old, new) = old_and_new();
        assert_eq!(old.agrees_with(&new), 220.0, "2 mixes out into 3 first in the old one");
        assert_eq!(new.agrees_with(&old), 220.0);
        assert_eq!(old.agrees_with(&old.clone()), f64::INFINITY);

        // Another way into 2 is another mix from where it comes in.
        let mut other = new.clone();
        other.ways[0] = way(2, 0.6);
        assert_eq!(old.agrees_with(&other), 100.0);

        // Another first track, another tempo: nothing in common.
        let mut elsewhere = new.clone();
        elsewhere.cues[0].track_id = 9;
        assert_eq!(old.agrees_with(&elsewhere), 0.0);
    }

    #[test]
    fn a_track_already_mixing_out_keeps_its_way_out() {
        let (old, _) = old_and_new();
        assert_eq!(old.open_from(50.0), 0);
        assert_eq!(old.open_from(105.0), 1, "1 is mixing into 2");
        assert_eq!(old.open_from(120.0), 1, "2 since the swap");
        assert_eq!(old.open_from(140.0), 1);
        assert_eq!(old.open_from(230.0), 2);
        assert_eq!(MixSegment::default().open_from(10.0), 0);
    }
}
