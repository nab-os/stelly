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

use crate::api::{MixBridge, MixCue, MixPlan, MixWay};
use crate::catalogue::RemoteTrack;
use crate::session::{GroupKind, MixSegment, Op, Session, Undo};
use std::collections::{HashMap, HashSet};

/// Whether two times or rates are the same: written to a file and read back,
/// one may come out with another last digit.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn same_span(a: Option<(f64, f64)>, b: Option<(f64, f64)>) -> bool {
    a.zip(b).map_or(a.is_none() && b.is_none(), |(a, b)| same(a.0, b.0) && same(a.1, b.1))
}

fn same_cue(a: &MixCue, b: &MixCue) -> bool {
    a.track_id == b.track_id
        && same_span(Some((a.enters, a.leaves)), Some((b.enters, b.leaves)))
        && same_span(a.transition, b.transition)
        && same_span(a.swap.map(|at| (at, 0.0)), b.swap.map(|at| (at, 0.0)))
        && same_span(a.own, b.own)
}

/// Whether two ways are the same one.
fn same_way(a: &MixWay, b: &MixWay) -> bool {
    (a.to, a.out, a.into, &a.blend) == (b.to, b.out, b.into, &b.blend)
        && same(a.score, b.score)
        && same(a.ratio, b.ratio)
        && same_span(Some(a.out_at), Some(b.out_at))
        && same_span(Some(a.into_at), Some(b.into_at))
}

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
        let ways = self.ways.iter().zip(&other.ways).take_while(|(a, b)| same_way(a, b)).count();
        // Track k is shared when every track and way before it is, and it
        // comes in at the same moment.
        let mut shared = 0;
        while shared <= ways
            && shared < self.cues.len().min(other.cues.len())
            && self.cues[shared].track_id == other.cues[shared].track_id
            && same(self.cues[shared].enters, other.cues[shared].enters)
            // The first enters at 0 in both, but maybe from elsewhere in it.
            && same_span(self.cues[shared].own, other.cues[shared].own)
            && (shared == 0 || same_cue(&self.cues[shared - 1], &other.cues[shared - 1]))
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

/// How to undo `op`, labelled `label`, worked out from `session` as it is
/// just before `op` is applied, see `Undo`: `None` when `op` would change
/// nothing, or is not an edit that is undone, or what it changed cannot be
/// put back, the track playing or one played. Undone, the rows still to
/// come are all back where they were, a track a mix took in from further on
/// too, with the ways picked into and out of them and their pins, and a
/// track the edit took out of the crate back in it.
pub fn undo_of(session: &Session, op: &Op, label: String) -> Option<Undo> {
    let after = applied(session, std::slice::from_ref(op))?;
    if (&after.queue, &after.groups, &after.picks, &after.pins) == (&session.queue, &session.groups, &session.picks, &session.pins) {
        return None;
    }
    let mut undo = match op {
        Op::Section { replace: Some(group), .. } => inverse_of_section(session, &after, *group, label),
        Op::Place { at, replace, .. } => inverse_of_place(session, &after, *at, *replace, label)?,
        Op::PlayNext { tracks, group: None } if tracks.len() == 1 && !session.queue.is_empty() => {
            // The last of those put next.
            let at = after.by_hand().end.checked_sub(1).filter(|&at| at > after.index)?;
            let id = after.queue.get(at)?.id;
            // One that had played goes back among those played, its row and
            // not its segment, so only when that is the one it joined; one
            // taken from further on is put back there below.
            let back = match session.queue[..session.index].iter().position(|track| track.id == id) {
                Some(to) => {
                    let back = Op::Move { from: at, to };
                    if !same_groups(&applied(&after, std::slice::from_ref(&back))?, session) {
                        return None;
                    }
                    back
                }
                None => Op::Remove { at },
            };
            Undo { label, ops: vec![back], expect: vec![(at, id)], marks: Default::default() }
        }
        Op::Remove { at } => inverse_of_remove(session, *at, label)?,
        Op::Fill { from, to, .. } => inverse_of_fill(session, &after, *from, *to, label)?,
        Op::Pick { pick } => inverse_of_pick(session, pick.from, pick.to, label),
        Op::Unpick { from, to } => inverse_of_pick(session, *from, *to, label),
        Op::Picks { picks } => inverse_of_picks(session, picks.iter().map(|pick| (pick.from, pick.to)), label),
        Op::Unpicks { pairs } => inverse_of_picks(session, pairs.iter().copied().filter(|&(from, to)| session.picks.iter().any(|pick| (pick.from, pick.to) == (from, to))), label),
        Op::Pin { track, on } => Undo { label, ops: vec![Op::Pin { track: *track, on: !on }], expect: Vec::new(), marks: Default::default() },
        _ => return None,
    };
    let mut back = applied(&after, &undo.ops)?;
    for (at, track) in session.queue.iter().enumerate().skip(session.index + 1) {
        if !back.queue.iter().any(|held| held.id == track.id) {
            let (put, rows) = put_back(&back, session, &after, at)?;
            back = applied(&back, std::slice::from_ref(&put))?;
            undo.ops.push(put);
            expect_too(&mut undo.expect, rows);
        }
    }
    for pick in session.picks.iter().filter(|pick| !back.picks.contains(pick)) {
        undo.ops.push(Op::Pick { pick: pick.clone() });
    }
    for &track in session.pins.iter().filter(|track| !back.pins.contains(track)) {
        undo.ops.push(Op::Pin { track, on: true });
    }
    // A track the edit took out of the crate, by queueing it, goes back in
    // once its row is out again.
    for track in session.crate_tracks.iter().filter(|track| !after.crate_tracks.iter().any(|kept| kept.id == track.id)) {
        undo.ops.push(Op::Crate { track: track.clone() });
    }
    Some(undo)
}

/// Whether the two hold the same segments of the same tracks, in whatever
/// order each lists its own: the queue says that.
fn same_groups(a: &Session, b: &Session) -> bool {
    let held = |session: &Session| -> HashMap<u64, HashSet<i64>> { session.groups.iter().map(|group| (group.id, group.tracks.iter().copied().collect())).collect() };
    held(a) == held(b)
}

/// `session` with `ops` applied one after the other, each against the queue
/// the one before left: `None` when one is stale.
fn applied(session: &Session, ops: &[Op]) -> Option<Session> {
    let mut session = session.clone();
    for op in ops {
        session.apply(op.clone(), session.queue_version, 0).ok()?;
    }
    Some(session)
}

/// How to undo an edit of mix `group`, `session` before it and `after` it:
/// the mix as it was, its rows still to come, put back in place of the
/// edit's, which must still be where the edit left them.
pub fn inverse_of_section(session: &Session, after: &Session, group: u64, label: String) -> Undo {
    let (tracks, kind) = match session.groups.iter().find(|candidate| candidate.id == group) {
        Some(old) => (to_come(session, |id| old.tracks.contains(&id)).into_iter().map(|(_, track)| track).collect(), old.kind.clone()),
        None => (Vec::new(), GroupKind::Added),
    };
    let left = after.groups.iter().find(|candidate| candidate.id == group).map(|new| new.tracks.clone()).unwrap_or_default();
    let expect = to_come(after, |id| left.contains(&id)).into_iter().map(|(row, track)| (row, track.id)).collect();
    Undo { label, ops: vec![Op::Section { tracks, kind, replace: Some(group), put: None }], expect, marks: Default::default() }
}

/// The rows of `session` still to come whose track is `of` a set, by row.
fn to_come(session: &Session, of: impl Fn(i64) -> bool) -> Vec<(usize, RemoteTrack)> {
    session.queue.iter().cloned().enumerate().skip(session.index + 1).filter(|(_, track)| of(track.id)).collect()
}

/// How to undo a track picked by hand put in at row `at`, `session` before
/// and `after`: the row it replaced put back, or it taken out again.
pub fn inverse_of_place(session: &Session, after: &Session, at: usize, replace: bool, label: String) -> Option<Undo> {
    let new = after.queue.get(at)?.id;
    let ops = if replace {
        vec![Op::Place { track: session.queue.get(at)?.clone(), at, replace: true }]
    } else {
        vec![Op::Remove { at }]
    };
    Some(Undo { label, ops, expect: vec![(at, new)], marks: Default::default() })
}

/// How to undo taking out the row at `at`, still to come, of `session`: put
/// back between the rows that were either side of it, in its segment, see
/// `put_back`.
pub fn inverse_of_remove(session: &Session, at: usize, label: String) -> Option<Undo> {
    if at <= session.index {
        return None;
    }
    let after = applied(session, &[Op::Remove { at }])?;
    let mut expect = vec![(at - 1, session.queue[at - 1].id)];
    expect.extend(session.queue.get(at + 1).map(|next| (at, next.id)));
    let (put, rows) = put_back(&after, session, &after, at)?;
    expect_too(&mut expect, rows);
    Some(Undo { label, ops: vec![put], expect, marks: Default::default() })
}

/// How to undo a fill between rows `from` and `to` of `session`, `after`
/// it: the rows it replaced put back between the two as plain rows, joining
/// the segment of the first, their old grouping not restored. The two and
/// the fill's rows between must still be where the fill left them.
fn inverse_of_fill(session: &Session, after: &Session, from: usize, to: usize, label: String) -> Option<Undo> {
    let old = session.queue.get(from + 1..to)?.to_vec();
    let pin = session.queue.get(to)?.id;
    let to = from + 1 + after.queue.get(from + 1..)?.iter().position(|track| track.id == pin)?;
    let expect = after.queue[from..=to].iter().enumerate().map(|(row, track)| (from + row, track.id)).collect();
    Some(Undo { label, ops: vec![Op::Fill { from, to, tracks: old, kind: None }], expect, marks: Default::default() })
}

/// Add `rows` to what an undo expects, each row once.
fn expect_too(expect: &mut Vec<(usize, i64)>, rows: Vec<(usize, i64)>) {
    for row in rows {
        if !expect.contains(&row) {
            expect.push(row);
        }
    }
    expect.sort_unstable();
}

/// How to put the track at row `at` of `before` back into `now`, which has
/// lost it, at that row and in the segment it was in. Put in plainly, it
/// joins the segment of the row before it; when that is not its own, it goes
/// back with the rest of its segment's rows still to come, when that puts
/// it there. Since that puts back every one of those rows, the segment's
/// rows still to come in `edited`, the session the edit left, are given too,
/// for the undo to expect as they are.
fn put_back(now: &Session, before: &Session, edited: &Session, at: usize) -> Option<(Op, Vec<(usize, i64)>)> {
    let track = before.queue.get(at)?;
    let own = before.group_of(track.id).map(|group| group.id);
    let restores = |op: &Op| {
        applied(now, std::slice::from_ref(op)).is_some_and(|back| {
            back.queue.get(at).is_some_and(|held| held.id == track.id) && back.group_of(track.id).map(|group| group.id) == own
        })
    };
    let place = Op::Place { track: track.clone(), at, replace: false };
    if restores(&place) {
        return Some((place, Vec::new()));
    }
    let Some(group) = before.group_of(track.id) else { return Some((place, Vec::new())) };
    let section = Op::Section {
        tracks: to_come(before, |id| group.tracks.contains(&id)).into_iter().map(|(_, track)| track).collect(),
        kind: group.kind.clone(),
        replace: Some(group.id),
        put: None,
    };
    if !restores(&section) {
        return Some((place, Vec::new()));
    }
    let left = edited.groups.iter().find(|candidate| candidate.id == group.id).map(|left| left.tracks.clone()).unwrap_or_default();
    let rows = to_come(edited, |id| left.contains(&id)).into_iter().map(|(row, track)| (row, track.id)).collect();
    Some((section, rows))
}

/// How to undo a change of the way picked from `from` into `to` of
/// `session`: the pick it had put back, or none.
pub fn inverse_of_pick(session: &Session, from: i64, to: i64, label: String) -> Undo {
    let op = match session.picks.iter().find(|pick| (pick.from, pick.to) == (from, to)) {
        Some(pick) => Op::Pick { pick: pick.clone() },
        None => Op::Unpick { from, to },
    };
    Undo { label, ops: vec![op], expect: Vec::new(), marks: Default::default() }
}

/// How to undo picking or unpicking the ways between the pairs `pairs`:
/// the picks there were put back, and those there were none for given back
/// to the mixer's own choice. An unpicking names only the pairs it took a
/// pick from.
pub fn inverse_of_picks(session: &Session, pairs: impl Iterator<Item = (i64, i64)>, label: String) -> Undo {
    let (mut picks, mut unpicks) = (Vec::new(), Vec::new());
    for (from, to) in pairs {
        match session.picks.iter().find(|pick| (pick.from, pick.to) == (from, to)) {
            Some(pick) => picks.push(pick.clone()),
            None => unpicks.push((from, to)),
        }
    }
    let mut ops = Vec::new();
    if !picks.is_empty() {
        ops.push(Op::Picks { picks });
    }
    if !unpicks.is_empty() {
        ops.push(Op::Unpicks { pairs: unpicks });
    }
    Undo { label, ops, expect: Vec::new(), marks: Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MixCue;
    use crate::session::Pick;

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

        // Written and read back, a time may be off by its last digit.
        let mut read = new.clone();
        for cue in &mut read.cues {
            cue.enters *= 1.0 + f64::EPSILON;
            cue.own = Some((cue.enters + f64::EPSILON, 1.0 + f64::EPSILON));
        }
        let mut written = old.clone();
        written.cues.iter_mut().for_each(|cue| cue.own = Some((cue.enters, 1.0)));
        assert_eq!(written.agrees_with(&read), 220.0);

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

    /// Mix 2 of `mixing`, as it is now.
    fn segment(session: &Session, group: u64) -> Option<MixSegment> {
        match &session.groups.iter().find(|candidate| candidate.id == group)?.kind {
            GroupKind::Mix(mix) => Some(mix.clone()),
            _ => None,
        }
    }

    /// Mix 2 of `mixing` planned anew as `tracks`, each into the next.
    fn replanned(tracks: &[i64], key: &str) -> MixSegment {
        let mut mix = segment(&mixing(), 2).unwrap();
        mix.key = key.into();
        mix.cues.retain(|cue| tracks.contains(&cue.track_id));
        mix.ways = tracks[1..].iter().map(|&to| MixWay { to, ..MixWay::default() }).collect();
        mix
    }

    fn mixing() -> Session {
        let cue = |track_id, enters: f64| MixCue {
            own: None,
            track_id,
            enters,
            leaves: enters + 130.0,
            transition: Some((enters + 100.0, enters + 130.0)),
            swap: Some(enters + 115.0),
        };
        let mut cues = vec![cue(11, 0.0), cue(12, 100.0), cue(13, 200.0)];
        cues[2].transition = None;
        cues[2].swap = None;
        let mix = MixSegment {
            key: "k".into(),
            seconds: 330.0,
            cues,
            ways: vec![MixWay { to: 12, ..MixWay::default() }, MixWay { to: 13, ..MixWay::default() }],
            ..MixSegment::default()
        };
        let track = |id| RemoteTrack { id, ..RemoteTrack::default() };
        Session {
            queue: vec![track(1), track(11), track(12), track(13), track(5)],
            groups: vec![
                crate::session::Group { id: 1, kind: GroupKind::Added, tracks: vec![1, 5], continued: false },
                crate::session::Group { id: 2, kind: GroupKind::Mix(mix), tracks: vec![11, 12, 13], continued: false },
            ],
            index: 1,
            ..Session::default()
        }
    }

    fn apply(session: &mut Session, op: Op) {
        let version = session.queue_version;
        session.apply(op, version, 0).unwrap();
    }

    /// Edit `session` by `op`, undoable as `undo_of` makes it, then undo it.
    fn edit_and_undo(session: &mut Session, op: Op, label: &str) -> Undo {
        let undo = undo_of(session, &op, label.into()).expect("undoable");
        let kept = session.undo.len();
        apply(session, Op::Edit { edit: Box::new(op), undo: undo.clone() });
        assert_eq!(session.undo.len(), kept + 1, "kept to undo");
        apply(session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some(format!("undone: {label}").as_str()));
        undo
    }

    fn rows(tracks: &[i64]) -> Vec<RemoteTrack> {
        tracks.iter().map(|&id| RemoteTrack { id, ..RemoteTrack::default() }).collect()
    }

    /// `mixing` with 6 and 7 after it, a segment of their own.
    fn with_six_and_seven() -> Session {
        let mut session = mixing();
        session.queue.extend(rows(&[6, 7]));
        session.groups.push(crate::session::Group { id: 3, kind: GroupKind::Added, tracks: vec![6, 7], continued: false });
        session
    }

    #[test]
    fn undoing_a_drop_puts_the_row_and_its_mix_back() {
        let mut session = mixing();
        let before = session.clone();
        let op = Op::Section { tracks: rows(&[11, 13]), kind: GroupKind::Mix(replanned(&[11, 13], "without 12")), replace: Some(2), put: None };
        let undo = edit_and_undo(&mut session, op, "drop 12");
        // The rows the drop left, which must still be there to undo it.
        assert_eq!(undo.expect, vec![(2, 13)]);
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.groups, before.groups);

        // A row of no mix: put back where it was, between the same two.
        let mut session = mixing();
        let undo = undo_of(&session, &Op::Remove { at: 4 }, "drop 5".into()).unwrap();
        assert_eq!(undo.expect, vec![(3, 13)]);
        let mut session2 = mixing();
        session2.queue.push(RemoteTrack { id: 6, ..RemoteTrack::default() });
        let undo = undo_of(&session2, &Op::Remove { at: 4 }, "drop 5".into()).unwrap();
        assert_eq!(undo.expect, vec![(3, 13), (4, 6)]);
        edit_and_undo(&mut session, Op::Remove { at: 4 }, "drop 5");
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.groups, before.groups);
        // Nothing is undone of the track playing, or a row played.
        assert_eq!(undo_of(&session, &Op::Remove { at: 1 }, "drop 11".into()), None);
        assert_eq!(undo_of(&session, &Op::Remove { at: 0 }, "drop 1".into()), None);
    }

    #[test]
    fn undoing_the_drop_of_a_segments_first_row_puts_it_back_in_its_segment() {
        let mut session = with_six_and_seven();
        let before = session.clone();
        edit_and_undo(&mut session, Op::Remove { at: 5 }, "drop 6");
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.groups, before.groups);
        // Its segment's last row goes back after the row before it, in it.
        let mut session = with_six_and_seven();
        edit_and_undo(&mut session, Op::Remove { at: 6 }, "drop 7");
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
    }

    #[test]
    fn a_segment_put_back_whole_is_undone_only_as_it_was_left() {
        let mut session = with_six_and_seven();
        session.queue.extend(rows(&[8]));
        session.groups[2].tracks.push(8);
        let undo = undo_of(&session, &Op::Remove { at: 5 }, "drop 6".into()).unwrap();
        assert_eq!(undo.expect, vec![(4, 5), (5, 7), (6, 8)]);
        apply(&mut session, Op::Edit { edit: Box::new(Op::Remove { at: 5 }), undo });
        // Another device takes 8 out of the segment since.
        apply(&mut session, Op::Remove { at: 6 });
        let left = session.queue.clone();
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("can't undo drop 6: the queue has changed since"));
        assert_eq!(session.queue, left);
    }

    #[test]
    fn undoing_a_mix_in_puts_back_the_track_it_took_from_further_on() {
        let mut session = with_six_and_seven();
        session.mixed = true;
        apply(&mut session, Op::Pick { pick: Pick { from: 5, to: 6, way: None } });
        apply(&mut session, Op::Pin { track: 6, on: true });
        let before = session.clone();
        let mut mix = segment(&session, 2).unwrap();
        mix.key = "with 6".into();
        let mut six = mix.cues[1].clone();
        six.track_id = 6;
        mix.cues.insert(1, six);
        mix.ways = [6, 12, 13].map(|to| MixWay { to, ..MixWay::default() }).to_vec();
        let op = Op::Section { tracks: rows(&[11, 6, 12, 13]), kind: GroupKind::Mix(mix), replace: Some(2), put: None };
        let undo = edit_and_undo(&mut session, op, "mix in 6");
        assert_eq!(undo.expect, vec![(2, 6), (3, 12), (4, 13), (6, 7)], "and the rows of the segment 6 goes back into");
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
        assert_eq!((&session.picks, &session.pins), (&before.picks, &before.pins));
    }

    #[test]
    fn undoing_putting_in_a_crate_track_puts_it_back_in_the_crate() {
        let before = Session { crate_tracks: rows(&[8, 9]), ..mixing() };
        let length = before.queue.len();
        // Put in at the end, as the crate's button or a drop does.
        let mut session = before.clone();
        let undo = edit_and_undo(&mut session, Op::Place { track: rows(&[9]).remove(0), at: length, replace: false }, "put in 9");
        assert_eq!(undo.ops.last(), Some(&Op::Crate { track: rows(&[9]).remove(0) }));
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.crate_tracks.iter().map(|track| track.id).collect::<Vec<_>>(), vec![8, 9]);
        // Put next, it comes back too.
        let mut session = before.clone();
        edit_and_undo(&mut session, Op::PlayNext { tracks: rows(&[8]), group: None }, "put next 8");
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.crate_tracks.len(), 2);
        // A track not from the crate leaves it as it was.
        let undo = undo_of(&before, &Op::PlayNext { tracks: rows(&[7]), group: None }, "put next 7".into()).unwrap();
        assert!(!undo.ops.iter().any(|op| matches!(op, Op::Crate { .. })));
    }

    #[test]
    fn undoing_a_queued_track_put_next_puts_it_back_where_it_was() {
        // From further on, in another segment, with its pin and its pick.
        let mut before = with_six_and_seven();
        before.pins = vec![7];
        before.picks = vec![Pick { from: 6, to: 7, way: None }];
        let mut session = before.clone();
        edit_and_undo(&mut session, Op::PlayNext { tracks: rows(&[7]), group: None }, "put next 7");
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
        assert_eq!((&session.picks, &session.pins), (&before.picks, &before.pins));

        // From among those played, of the segment playing.
        let segment = |id, tracks: &[i64]| crate::session::Group { id, kind: GroupKind::Added, tracks: tracks.to_vec(), continued: false };
        let before = Session { queue: rows(&[1, 2, 3, 4]), index: 2, groups: vec![segment(1, &[1, 2, 3, 4])], ..Session::default() };
        let mut session = before.clone();
        edit_and_undo(&mut session, Op::PlayNext { tracks: rows(&[1]), group: None }, "put next 1");
        assert_eq!((&session.queue, session.index), (&before.queue, 2));
        assert!(same_groups(&session, &before));

        // Of another segment, it would come back in the wrong one: not kept
        // to undo.
        for groups in [vec![segment(1, &[1, 2]), segment(2, &[3, 4])], vec![segment(1, &[1]), segment(2, &[2, 3, 4])]] {
            let split = Session { groups, ..before.clone() };
            assert_eq!(undo_of(&split, &Op::PlayNext { tracks: rows(&[1]), group: None }, "put next 1".into()), None);
        }

        // After one put next before it, which stays.
        let mut session = Session { queue: rows(&[1, 2, 3]), index: 0, groups: vec![segment(1, &[1, 2, 3])], ..Session::default() };
        apply(&mut session, Op::PlayNext { tracks: rows(&[8]), group: None });
        let before = session.clone();
        edit_and_undo(&mut session, Op::PlayNext { tracks: rows(&[9]), group: None }, "put next 9");
        assert_eq!((&session.queue, session.by_hand()), (&before.queue, 1..2));

        // Not once it plays.
        let mut session = Session { queue: rows(&[1, 2, 3, 4]), index: 2, groups: vec![segment(1, &[1, 2, 3, 4])], ..Session::default() };
        let op = Op::PlayNext { tracks: rows(&[1]), group: None };
        let undo = undo_of(&session, &op, "put next 1".into()).unwrap();
        apply(&mut session, Op::Edit { edit: Box::new(op), undo });
        apply(&mut session, Op::Step { delta: 1 });
        apply(&mut session, Op::Undo);
        assert_eq!(session.queue.iter().map(|track| track.id).collect::<Vec<_>>(), vec![2, 3, 1, 4]);
        assert!(session.undone.as_deref().is_some_and(|said| said.starts_with("can't undo")));
    }

    #[test]
    fn undoing_a_pick_restores_the_previous_pick_or_none() {
        let mut session = mixing();
        session.mixed = true;
        let way = |score| Some(MixWay { to: 5, score, ..MixWay::default() });
        let pick = |way| Op::Pick { pick: Pick { from: 13, to: 5, way } };
        let undo = edit_and_undo(&mut session, pick(way(0.5)), "way into 5");
        assert_eq!(undo.ops, vec![Op::Unpick { from: 13, to: 5 }]);
        assert!(session.picks.is_empty());

        apply(&mut session, pick(way(0.5)));
        edit_and_undo(&mut session, pick(way(0.9)), "way into 5");
        assert_eq!(session.picks, vec![Pick { from: 13, to: 5, way: way(0.5) }]);
        edit_and_undo(&mut session, Op::Unpick { from: 13, to: 5 }, "way into 5");
        assert_eq!(session.picks, vec![Pick { from: 13, to: 5, way: way(0.5) }]);
        // The same pick again changes nothing, and is not kept to undo.
        assert_eq!(undo_of(&session, &pick(way(0.5)), "way into 5".into()), None);
    }

    #[test]
    fn picks_and_unpicks_undo_to_the_picks_before() {
        let session = Session { queue: rows(&[5, 6, 7, 8]), mixed: true, picks: vec![Pick { from: 7, to: 8, way: None }], ..Session::default() };
        let new = Pick { from: 5, to: 6, way: None };
        let again = Pick { from: 7, to: 8, way: Some(MixWay { to: 8, ..MixWay::default() }) };
        let undo = undo_of(&session, &Op::Picks { picks: vec![new, again] }, "picks".into()).unwrap();
        assert_eq!(undo.ops, vec![Op::Picks { picks: vec![Pick { from: 7, to: 8, way: None }] }, Op::Unpicks { pairs: vec![(5, 6)] }]);
        let undo = undo_of(&session, &Op::Unpicks { pairs: vec![(7, 8), (5, 6)] }, "unpicks".into()).unwrap();
        assert_eq!(undo.ops, vec![Op::Picks { picks: vec![Pick { from: 7, to: 8, way: None }] }], "only the pair it took a pick from");
    }

    #[test]
    fn undoing_a_pin_unpins_it() {
        let mut session = mixing();
        let undo = edit_and_undo(&mut session, Op::Pin { track: 12, on: true }, "pin 12");
        assert_eq!(undo.ops, vec![Op::Pin { track: 12, on: false }]);
        assert!(session.pins.is_empty());
        apply(&mut session, Op::Pin { track: 12, on: true });
        edit_and_undo(&mut session, Op::Pin { track: 12, on: false }, "unpin 12");
        assert_eq!(session.pins, vec![12]);
    }
}
