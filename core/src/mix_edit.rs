//! Editing a planned mix: keeping it to a track and planning the rest anew,
//! putting a track in, replacing one, taking one out.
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

use crate::api::{MixBridge, MixPlan, MixWay};
use crate::session::{MixSegment, Session};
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

/// More of a mix: `rest`, a set planned on from the last track of `plan`,
/// cut before anything in `taken` or in the mix already, at most `count`
/// tracks of it, and joined on, so that last track mixes into the first new
/// one. `None` when nothing new is left of it.
pub fn extended(plan: MixPlan, rest: MixPlan, taken: &HashSet<i64>, count: usize) -> Option<MixPlan> {
    let mut taken = taken.clone();
    taken.extend(plan.tracks.iter().copied());
    let rest = unrepeated(rest, &taken).first(count + 1);
    if rest.tracks.len() < 2 {
        return None;
    }
    joined(plan, rest)
}

/// A new mix from `rest`, a set planned on from a track queued already, so
/// without that track: cut before anything in `taken`, at most `count`
/// tracks. `None` when fewer than two are left, which is no mix.
pub fn started_after(rest: MixPlan, taken: &HashSet<i64>, count: usize) -> Option<MixPlan> {
    let rest = unrepeated(rest, taken).first(count + 1);
    dropped(rest, 0, None)
}

impl Session {
    /// The first of mix `group`'s tracks, `mix` as it was, whose way out an
    /// edit may still change: the one the stream is on, unless it is already
    /// mixing out, when the mix is playing; else the first of its tracks
    /// still to come. `None` when none is.
    pub fn mix_open_from(&self, group: u64, mix: &MixSegment) -> Option<usize> {
        match self.stream_at(group) {
            Some(at) => Some(mix.open_from(at)),
            None => self.queue[(self.index + 1).min(self.queue.len())..]
                .iter()
                .filter_map(|track| mix.span_of(track.id).map(|(cue, _)| cue))
                .min(),
        }
    }

    /// What a mix carried on must not hold: what the queue has played, and
    /// every mix's tracks, played or not, which a mix would take out of the
    /// stream they play in. The rest of what is queued a mix may take, its
    /// rows moving into it.
    pub fn not_to_mix(&self) -> HashSet<i64> {
        let played = (self.index + 1).min(self.queue.len());
        let mut taken: HashSet<i64> = self.queue[..played].iter().map(|track| track.id).collect();
        for group in &self.groups {
            if let crate::session::GroupKind::Mix(mix) = &group.kind {
                taken.extend(mix.tracks());
            }
        }
        taken
    }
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

/// The plan with its way into its track at `at + 1` replaced by `way`, the
/// tracks as they were. Its length and score are no longer known, so are
/// left unset. `None` when `way` does not go into that track.
pub fn rewayed(plan: MixPlan, at: usize, way: MixWay) -> Option<MixPlan> {
    if plan.tracks.get(at + 1) != Some(&way.to) || at >= plan.ways.len() {
        return None;
    }
    let mut plan = plan;
    plan.ways[at] = way;
    plan.seconds = 0.0;
    plan.mean_score = 0.0;
    Some(plan)
}

/// The plan cut in two after its track at `at`: the tracks up to it with the
/// ways between them, and the tracks after it with theirs, the way across
/// the cut belonging to neither. `None` when either half would be empty.
pub fn split(plan: MixPlan, at: usize) -> Option<(MixPlan, MixPlan)> {
    if at + 1 >= plan.tracks.len() {
        return None;
    }
    let mut head = plan;
    let tail = MixPlan { tracks: head.tracks.split_off(at + 1), ways: head.ways.split_off(at + 1), ..Default::default() };
    // The way across the cut is the last the head kept, going into the tail's first track.
    head.ways.truncate(at);
    head.seconds = 0.0;
    head.mean_score = 0.0;
    Some((head, tail))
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

/// The plan with its track at `at` replaced by `into.to`, or `out`'s track
/// for the first, mixed into from the track before by `into` and out into
/// the track after by `out`, the rest as it was. `None` when a way it needs
/// is missing or goes elsewhere, or the track is in the plan already.
pub fn replaced(plan: MixPlan, at: usize, track: i64, into: Option<MixWay>, out: Option<MixWay>) -> Option<MixPlan> {
    if at >= plan.tracks.len() || plan.tracks.contains(&track) {
        return None;
    }
    let into = match at {
        0 => None,
        _ => Some(into.filter(|way| way.to == track)?),
    };
    let out = match plan.tracks.get(at + 1) {
        None => None,
        Some(&next) => Some(out.filter(|way| way.to == next)?),
    };
    let mut plan = plan;
    plan.tracks[at] = track;
    // Way `at - 1` went into it and way `at` out of it.
    if let Some(into) = into {
        plan.ways[at - 1] = into;
    }
    if let Some(out) = out {
        plan.ways[at] = out;
    }
    Some(plan)
}

/// Where in a mix a track is picked for: in place of its track at a cue, or
/// put in after one, between it and the next, or at the end after the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    Replace(usize),
    After(usize),
}

impl Gap {
    /// The tracks either side of the gap in `plan`: the one a track there is
    /// mixed into from, none at the start, and the one it mixes out into,
    /// none at the end.
    pub fn ends(self, plan: &MixPlan) -> (Option<i64>, Option<i64>) {
        match self {
            Gap::Replace(at) => (at.checked_sub(1).and_then(|k| plan.tracks.get(k).copied()), plan.tracks.get(at + 1).copied()),
            Gap::After(after) => (plan.tracks.get(after).copied(), plan.tracks.get(after + 1).copied()),
        }
    }

    /// The first track whose way out filling the gap changes: the one
    /// before it, or the first when there is none.
    pub fn first_change(self) -> usize {
        match self {
            Gap::Replace(at) => at.saturating_sub(1),
            Gap::After(after) => after,
        }
    }
}

/// The plan with `bridge`'s track in `gap`, by its ways.
pub fn bridged(plan: MixPlan, gap: Gap, bridge: &MixBridge) -> Option<MixPlan> {
    match gap {
        Gap::Replace(at) => replaced(plan, at, bridge.track_id, bridge.into.clone(), bridge.out.clone()),
        Gap::After(after) => {
            let into = bridge.into.clone().filter(|way| way.to == bridge.track_id)?;
            inserted(plan, after, into, bridge.out.clone())
        }
    }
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
    fn rewayed_changes_only_that_way() {
        let mut blended = way(3, 0.9);
        blended.blend = Some(crate::api::Blend::Cut);
        let new = rewayed(plan(&[1, 2, 3, 4]), 1, blended.clone()).unwrap();
        assert_eq!(new.tracks, vec![1, 2, 3, 4]);
        assert_eq!(new.ways[1], blended);
        assert_eq!((new.ways[0].clone(), new.ways[2].clone()), (way(2, 0.5), way(4, 0.5)));
    }

    #[test]
    fn rewayed_into_another_track_is_none() {
        assert_eq!(rewayed(plan(&[1, 2, 3]), 0, way(3, 0.5)), None);
        assert_eq!(rewayed(plan(&[1, 2, 3]), 2, way(3, 0.5)), None, "no gap there");
    }

    #[test]
    fn split_keeps_each_halfs_ways() {
        let (head, tail) = split(plan(&[1, 2, 3, 4, 5]), 1).unwrap();
        assert_eq!((head.tracks.clone(), ways_to(&head)), (vec![1, 2], vec![2]));
        assert_eq!((tail.tracks.clone(), ways_to(&tail)), (vec![3, 4, 5], vec![4, 5]));
        let (head, tail) = split(plan(&[1, 2, 3]), 0).unwrap();
        assert_eq!((head.tracks, head.ways), (vec![1], vec![]));
        assert_eq!((ways_to(&tail), tail.tracks), (vec![3], vec![2, 3]));
    }

    #[test]
    fn split_at_the_end_is_none() {
        assert_eq!(split(plan(&[1, 2, 3]), 2), None);
        assert_eq!(split(plan(&[1, 2, 3]), 7), None);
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
    fn a_mix_carried_on_joins_a_set_from_its_last_track() {
        let mix = plan(&[1, 2, 3]);
        let played: HashSet<i64> = [7].into();
        // The set comes back to one of the mix's own tracks after 9, and is
        // cut there; what the queue holds still to come may be taken.
        let more = extended(mix.clone(), plan(&[3, 8, 9, 2, 10]), &played, 20).unwrap();
        assert_eq!(more.tracks, vec![1, 2, 3, 8, 9]);
        assert_eq!(ways_to(&more), vec![2, 3, 8, 9], "3 now mixes into 8");
        assert_eq!(first_change(&mix, &more), Some(2), "the old part is as it was up to 3's way out");
        assert_eq!(extended(mix.clone(), plan(&[3, 8, 9, 10]), &played, 1).unwrap().tracks, vec![1, 2, 3, 8]);
        assert_eq!(extended(mix.clone(), plan(&[3, 7, 8]), &played, 20), None, "nothing new before what has played");
        assert_eq!(extended(mix, plan(&[4, 8]), &played, 20), None, "not from the mix's end");
    }

    #[test]
    fn a_new_mix_starts_after_the_track_it_was_planned_from() {
        let taken: HashSet<i64> = [5, 9].into();
        let new = started_after(plan(&[5, 6, 7, 8, 9]), &taken, 20).unwrap();
        assert_eq!((new.tracks.clone(), ways_to(&new)), (vec![6, 7, 8], vec![7, 8]));
        assert_eq!(started_after(plan(&[5, 6, 7, 8]), &taken, 2).unwrap().tracks, vec![6, 7]);
        assert_eq!(started_after(plan(&[5, 6, 9]), &taken, 20), None, "one track is no mix");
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

    fn scored(plan: &MixPlan) -> Vec<(i64, f64)> {
        plan.ways.iter().map(|way| (way.to, way.score)).collect()
    }

    fn bridge(track_id: i64, into: Option<MixWay>, out: Option<MixWay>) -> MixBridge {
        MixBridge { track_id, into, out, score: 0.7 }
    }

    #[test]
    fn a_replaced_track_takes_its_ways_in_and_out() {
        let old = plan(&[1, 2, 3, 4]);
        let swapped = replaced(old.clone(), 2, 7, Some(way(7, 0.8)), Some(way(4, 0.6))).unwrap();
        assert_eq!(swapped.tracks, vec![1, 2, 7, 4]);
        assert_eq!(scored(&swapped), vec![(2, 0.5), (7, 0.8), (4, 0.6)], "kept, in, out");
        assert_eq!(first_change(&old, &swapped), Some(Gap::Replace(2).first_change()));

        // The first has no way in, the last no way out.
        let first = replaced(old.clone(), 0, 7, None, Some(way(2, 0.6))).unwrap();
        assert_eq!((first.tracks.clone(), scored(&first)), (vec![7, 2, 3, 4], vec![(2, 0.6), (3, 0.5), (4, 0.5)]));
        assert_eq!(first_change(&old, &first), Some(0));
        let last = replaced(old.clone(), 3, 7, Some(way(7, 0.9)), None).unwrap();
        assert_eq!((last.tracks.clone(), scored(&last)), (vec![1, 2, 3, 7], vec![(2, 0.5), (3, 0.5), (7, 0.9)]));

        assert_eq!(replaced(old.clone(), 2, 7, Some(way(7, 0.8)), None), None, "no way out into 4");
        assert_eq!(replaced(old.clone(), 2, 7, None, Some(way(4, 0.6))), None, "no way in");
        assert_eq!(replaced(old.clone(), 2, 7, Some(way(8, 0.8)), Some(way(4, 0.6))), None, "a way into another");
        assert_eq!(replaced(old.clone(), 2, 4, Some(way(4, 0.8)), Some(way(4, 0.6))), None, "in it already");
        assert_eq!(replaced(old, 4, 7, Some(way(7, 0.8)), None), None, "no such track");
    }

    #[test]
    fn a_gap_is_filled_by_a_bridges_ways() {
        let old = plan(&[1, 2, 3]);
        assert_eq!(Gap::Replace(1).ends(&old), (Some(1), Some(3)));
        assert_eq!(Gap::Replace(0).ends(&old), (None, Some(2)));
        assert_eq!(Gap::After(1).ends(&old), (Some(2), Some(3)));
        assert_eq!(Gap::After(2).ends(&old), (Some(3), None), "the end of the mix");

        let both = bridge(7, Some(way(7, 0.8)), Some(way(3, 0.6)));
        let swapped = bridged(old.clone(), Gap::Replace(1), &both).unwrap();
        assert_eq!((swapped.tracks.clone(), scored(&swapped)), (vec![1, 7, 3], vec![(7, 0.8), (3, 0.6)]));
        let put = bridged(old.clone(), Gap::After(1), &both).unwrap();
        assert_eq!((put.tracks.clone(), scored(&put)), (vec![1, 2, 7, 3], vec![(2, 0.5), (7, 0.8), (3, 0.6)]));
        assert_eq!(first_change(&old, &put), Some(Gap::After(1).first_change()));

        let end = bridged(old.clone(), Gap::After(2), &bridge(7, Some(way(7, 0.8)), None)).unwrap();
        assert_eq!(end.tracks, vec![1, 2, 3, 7]);
        assert_eq!(first_change(&old, &end), Some(2));
        // A bridge with no way in cannot be put in after anything.
        assert_eq!(bridged(old, Gap::After(2), &bridge(7, None, None)), None);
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
        MixCue { own: None, track_id, enters, leaves: transition.map_or(400.0, |(_, end)| end), transition, swap: transition.map(|(a, b)| (a + b) / 2.0) }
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
