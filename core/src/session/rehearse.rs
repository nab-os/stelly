//! Hearing a set before its night: its pieces as the night loads them, with
//! none of what makes it the night, and two tracks by themselves the same way.
//!
//! What is heard of a transition by itself runs from `LEAD` seconds before it
//! to `TAIL` after, so from a second of one row into a second of the next: the
//! `Passage` into that row. With only the transitions heard, next and previous
//! go from one passage to another, and wherever else one asks for is the next
//! of them.

use super::{Kind, Part, Session, SetPiece, What};
use crate::listen::{LEAD, TAIL};
use serde::{Deserialize, Serialize};

/// What is rehearsed, see `Op::Rehearse`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rehearsal {
    /// The set. None for two tracks by themselves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<i64>,
    /// The minute of the day its night starts at, when it has a slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<u16>,
    /// The second of the night each of its tracks starts at, in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub starts: Vec<(i64, f64)>,
    /// The second it ends at.
    pub ends: f64,
    /// Only its transitions are heard.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub only: bool,
}

impl Rehearsal {
    /// The hour it is at `second` of the night, "23:14"; how far into it, for
    /// a set with no slot.
    pub fn hour(&self, second: f64) -> String {
        let minutes = (second.max(0.0) / 60.0) as i64;
        match self.from {
            Some(from) => {
                let minutes = (i64::from(from) + minutes) % (24 * 60);
                format!("{:02}:{:02}", minutes / 60, minutes % 60)
            }
            None => format!("{}:{:02} in", minutes / 60, minutes % 60),
        }
    }

    /// From when to when the track at `at` of `starts` plays.
    fn span(&self, at: usize) -> (f64, f64) {
        (self.starts[at].1, self.starts.get(at + 1).map_or(self.ends, |next| next.1))
    }
}

/// What is heard of the transition into a row: from second `from` of the row
/// before it to second `until` of itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Passage {
    pub from: f64,
    pub until: f64,
}

/// What comes once a passage was heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HeardOut {
    /// On to the next, from this second of this row.
    On(usize, f64),
    /// It was the last.
    Over,
}

/// How far before a passage the output may say it is and be taken to be in
/// it: an element sent somewhere may start a little before.
const SLACK: f64 = 1.0;

/// `value` of the span `of`, as far along the span `onto`.
fn carried(value: f64, of: (f64, f64), onto: (f64, f64)) -> f64 {
    let along = if of.1 > of.0 { ((value - of.0) / (of.1 - of.0)).clamp(0.0, 1.0) } else { 0.0 };
    onto.0 + along * (onto.1 - onto.0)
}

impl Session {
    pub(super) fn rehearse(&mut self, rehearsal: Rehearsal, name: String, pieces: Vec<SetPiece>, parts: Vec<Part>, (second, into): (f64, Option<i64>), from: i64) {
        self.set_aside();
        self.leave_live();
        self.mix(false);
        self.forget_edits();
        self.next.clear();
        self.locked.clear();
        (self.endless, self.lent) = (false, false);
        self.queue_pieces(pieces);
        self.what = Some(What::new(Kind::Rehearsal { set: rehearsal.set }, name));
        self.parts = parts;
        self.rehearsal = Some(rehearsal);
        if self.queue.is_empty() {
            self.index = 0;
            return self.stop();
        }
        let asked = into.and_then(|track| self.passage_start(self.queue.iter().position(|row| row.id == track)?));
        let (row, position) = asked.or_else(|| self.place_at(second)).unwrap_or((0, self.starts_at(0)));
        self.go_to(row, position, from);
    }

    /// What is rehearsed is played again: once it is over, from the top, or
    /// the last transition when only those are heard.
    pub(super) fn rehearse_again(&mut self) {
        let last = self.index + 1 == self.queue.len();
        let over = last && self.rehearsal.is_some() && self.ends_at(self.index).is_some_and(|ends| self.position >= ends - 0.5);
        if over && !self.only() {
            (self.index, self.position) = (0, self.starts_at(0));
            self.cue += 1;
        }
        self.hear_only(self.only());
    }

    pub(super) fn only(&self) -> bool {
        self.rehearsal.as_ref().is_some_and(|rehearsal| rehearsal.only)
    }

    /// Play the row at `row` from second `position` of it, or what is heard
    /// next from there.
    pub(super) fn go_to(&mut self, row: usize, position: f64, from: i64) {
        let (row, position) = self.heard_from(row, position);
        self.jump(row, from);
        self.position = position;
    }

    /// `Op::Only`: on to the next transition from where it is, when it is not
    /// in one.
    pub(super) fn hear_only(&mut self, on: bool) {
        let Some(rehearsal) = self.rehearsal.as_mut() else { return };
        rehearsal.only = on;
        let place = self.heard_from(self.index, self.position);
        if place != (self.index, self.position) {
            (self.index, self.position) = place;
            self.cue += 1;
        }
    }

    /// What is heard of the transition into the row at `row` by itself. None
    /// into the first, or out of a track nobody knows the length of.
    pub fn passage(&self, row: usize) -> Option<Passage> {
        let before = row.checked_sub(1).filter(|_| row < self.queue.len())?;
        if let (Some(out), Some(into)) = (self.streamed(before), self.streamed(row)) {
            if std::ptr::eq(out.render, into.render) && into.cue == out.cue + 1 {
                // Cut straight in, it is the cut that is heard.
                let (starts, ends) = out.render.cues[out.cue].transition.unwrap_or((out.end, out.end));
                return Some(Passage { from: (starts - LEAD).clamp(out.start, out.end) - out.start, until: (ends + TAIL).clamp(into.start, into.end) - into.start });
            }
        }
        let from = (self.ends_at(before)? - LEAD).max(self.starts_at(before));
        let until = (self.starts_at(row) + TAIL).min(self.ends_at(row).unwrap_or(f64::INFINITY));
        Some(Passage { from, until })
    }

    /// Where the transition into the row at `row` is heard from.
    pub fn passage_start(&self, row: usize) -> Option<(usize, f64)> {
        self.passage(row).map(|passage| (row - 1, passage.from))
    }

    /// The row whose passage second `position` of the row playing is in, or
    /// was in last.
    fn passage_at(&self, position: f64) -> usize {
        let next = self.passage(self.index + 1).is_some_and(|passage| position >= passage.from - SLACK);
        self.index + usize::from(next)
    }

    fn in_passage(&self, row: usize, position: f64) -> bool {
        self.passage(row).is_some_and(|passage| position < passage.until) || self.passage(row + 1).is_some_and(|passage| position >= passage.from - SLACK)
    }

    /// Where it is heard from when second `position` of the row at `row` is
    /// asked for: there, or with only the transitions heard, in the one it is
    /// in, the next one, or else the last.
    fn heard_from(&self, row: usize, position: f64) -> (usize, f64) {
        if !self.only() || self.in_passage(row, position) {
            return (row, position);
        }
        let next = (row + 1..self.queue.len()).find_map(|row| self.passage_start(row));
        next.or_else(|| (1..=row).rev().find_map(|row| self.passage_start(row))).unwrap_or((row, position))
    }

    /// With only the transitions heard, where the output goes from second
    /// `position` of the row playing, the one it was in being over. None while
    /// it is not.
    pub fn heard_out(&self, position: f64) -> Option<HeardOut> {
        if !self.only() || !self.playing || self.in_passage(self.index, position) {
            return None;
        }
        let next = (self.index + 1..self.queue.len()).find_map(|row| self.passage_start(row));
        Some(next.map_or(HeardOut::Over, |(row, position)| HeardOut::On(row, position)))
    }

    /// With only the transitions heard, the row and the second of it the one
    /// it is in is over at.
    pub fn passage_ends(&self, position: f64) -> Option<(usize, f64)> {
        let row = self.passage_at(position);
        self.passage(row).filter(|_| self.only()).map(|passage| (row, passage.until))
    }

    /// Where next or previous goes, by `delta`, from second `position` of the
    /// row playing: a row and a second of it. None when it goes nowhere.
    pub fn step_to(&self, delta: i64, position: f64) -> Option<(usize, f64)> {
        if self.only() {
            let now = self.passage_at(position);
            return match delta > 0 {
                true => (now + 1..self.queue.len()).find_map(|row| self.passage_start(row)),
                false => (1..now).rev().find_map(|row| self.passage_start(row)),
            };
        }
        let row = self.index.checked_add_signed(delta as isize).filter(|&row| row < self.queue.len())?;
        Some((row, self.starts_at(row)))
    }

    /// Where the row at `row` picked in the queue plays from: with only the
    /// transitions heard, the one into it.
    pub(super) fn picked(&self, row: usize) -> (usize, f64) {
        self.only().then(|| self.passage_start(row.max(1))).flatten().unwrap_or((row, self.starts_at(row)))
    }

    /// The transition nearest second `position` of the row playing, by the row
    /// it goes into.
    pub fn transition_near(&self, position: f64) -> Option<usize> {
        let last = self.queue.len().checked_sub(1).filter(|last| *last > 0)?;
        let row = match self.length(self.index) {
            _ if self.only() => self.passage_at(position),
            Some(length) if position > length / 2.0 => self.index + 1,
            _ => self.index,
        };
        Some(row.clamp(1, last))
    }

    /// The second of the night that second `position` of the row playing is.
    /// None for a track that is not of it.
    pub fn night_second(&self, position: f64) -> Option<f64> {
        let rehearsal = self.rehearsal.as_ref()?;
        let track = self.current()?.id;
        let at = rehearsal.starts.iter().position(|(id, _)| *id == track)?;
        let heard = (self.starts_at(self.index), self.ends_at(self.index).unwrap_or(0.0));
        Some(carried(position, heard, rehearsal.span(at)))
    }

    /// Where second `second` of the night plays: a row and a second of it, or
    /// with only the transitions heard, the start of the nearest one.
    pub fn place_at(&self, second: f64) -> Option<(usize, f64)> {
        let rehearsal = self.rehearsal.as_ref()?;
        let row_of = |id: i64| self.queue.iter().position(|track| track.id == id);
        if rehearsal.only {
            let into = rehearsal.starts.iter().filter_map(|&(id, start)| Some(((start - second).abs(), self.passage_start(row_of(id)?)?)));
            return into.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, place)| place);
        }
        let there = (0..rehearsal.starts.len()).filter(|&at| rehearsal.starts[at].1 <= second.max(0.0));
        let (at, row) = there.rev().find_map(|at| Some((at, row_of(rehearsal.starts[at].0)?)))?;
        let heard = (self.starts_at(row), self.ends_at(row).unwrap_or(0.0));
        Some((row, carried(second, rehearsal.span(at), heard)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Command, GroupKind, MixSegment, Op, Playing};
    use super::*;
    use crate::api::MixCue;
    use crate::catalogue::RemoteTrack;

    fn track(id: i64, seconds: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("track {id}"), artist: format!("artist {id}"), duration: Some(seconds as _), streamable: true, ..RemoteTrack::default() }
    }

    fn apply(session: &mut Session, op: Op) {
        let version = session.queue_version;
        session.apply(op, version, 1).unwrap();
    }

    /// A night of tracks 1 to 3 mixed over 600 seconds, then 4 by itself, cut
    /// into: 1 goes into 2 around second 200 of the stream, 2 into 3 around 400.
    fn rehearse(only: bool, second: f64, into: Option<i64>) -> Op {
        let cue = |track_id, transition| MixCue { track_id, enters: 0.0, leaves: 0.0, transition, swap: None, own: None };
        let mix = MixSegment { seconds: 600.0, cues: vec![cue(1, Some((190.0, 210.0))), cue(2, Some((390.0, 410.0))), cue(3, None)], ..MixSegment::default() };
        let rehearsal = Rehearsal { set: Some(9), from: Some(23 * 60), starts: vec![(1, 0.0), (2, 200.0), (3, 400.0), (4, 700.0)], ends: 1000.0, only };
        let pieces = vec![
            SetPiece { tracks: vec![track(1, 300), track(2, 300), track(3, 300)], kind: Some(GroupKind::Mix(mix)) },
            SetPiece { tracks: vec![track(4, 300)], kind: None },
        ];
        Op::Rehearse { rehearsal, name: "Saturday".into(), pieces, parts: vec![], second, into }
    }

    fn rehearsing(only: bool, second: f64, into: Option<i64>) -> Session {
        let mut session = Session::default();
        apply(&mut session, rehearse(only, second, into));
        session
    }

    fn place(session: &Session) -> (usize, f64) {
        (session.index, session.position)
    }

    #[test]
    fn it_plays_as_the_night_does_and_is_not_the_night() {
        let session = rehearsing(false, 0.0, None);
        assert_eq!(session.what_plays(), Some(What::new(Kind::Rehearsal { set: Some(9) }, "Saturday")));
        assert_eq!((session.set.is_none(), session.endless, session.mixed, session.playing), (true, false, false, true));
        assert!(session.streamed(1).is_some() && session.streamed(3).is_none());
        assert!(session.locked.is_empty());
    }

    #[test]
    fn it_starts_where_one_asks() {
        assert_eq!(place(&rehearsing(false, 300.0, None)), (1, 100.0));
        assert_eq!(place(&rehearsing(false, 850.0, None)), (3, 150.0), "a track by itself");
        assert_eq!(place(&rehearsing(false, -4.0, None)), (0, 0.0));
        assert_eq!(place(&rehearsing(false, 0.0, Some(3))), (1, 182.0), "eight seconds before the transition into it");
        assert_eq!(place(&rehearsing(true, 0.0, Some(3))), (1, 182.0));
        assert_eq!(place(&rehearsing(true, 0.0, None)), (0, 182.0), "the first transition, not the first track");
        assert_eq!(place(&rehearsing(true, 640.0, None)), (2, 192.0), "the nearest, here a cut");
    }

    #[test]
    fn a_second_of_the_night_is_a_place_and_back() {
        let mut session = rehearsing(false, 0.0, None);
        for second in [0.0, 60.0, 199.0, 300.0, 650.0, 720.0, 990.0] {
            let (row, position) = session.place_at(second).unwrap();
            apply(&mut session, Op::At { index: row, position });
            assert!((session.night_second(session.position).unwrap() - second).abs() < 0.01, "{second}");
        }
        assert_eq!(session.rehearsal.as_ref().unwrap().hour(74.0 * 60.0), "00:14");
        assert_eq!(Rehearsal::default().hour(74.0 * 60.0), "1:14 in");
    }

    #[test]
    fn a_transition_is_heard_from_before_it_to_after() {
        let session = rehearsing(true, 0.0, None);
        assert_eq!(session.passage(0), None);
        assert_eq!(session.passage(1), Some(Passage { from: 182.0, until: 18.0 }));
        assert_eq!(session.passage(3), Some(Passage { from: 192.0, until: 8.0 }), "a cut");
        assert_eq!(session.passage(4), None);
    }

    #[test]
    fn only_the_transitions_go_one_after_the_other() {
        let mut session = rehearsing(true, 0.0, None);
        assert_eq!(session.heard_out(181.6), None, "sent there, it may start a little before");
        assert_eq!(session.passage_ends(181.6), Some((1, 18.0)));
        apply(&mut session, Op::Ended { index: 0 });
        assert_eq!((place(&session), session.heard_out(10.0)), ((1, 0.0), None), "into the next track");
        assert_eq!(session.heard_out(18.0), Some(HeardOut::On(1, 182.0)));
        apply(&mut session, Op::At { index: 1, position: 182.0 });
        assert_eq!(session.step_to(1, 182.0), Some((2, 192.0)));
        apply(&mut session, Op::Step { delta: 1 });
        assert_eq!(place(&session), (2, 192.0), "next is the next transition");
        assert_eq!(session.step_to(1, 192.0), None, "the last");
        apply(&mut session, Op::Step { delta: -1 });
        assert_eq!(place(&session), (1, 182.0));
        // From the second half of one, previous is the one before it.
        apply(&mut session, Op::Ended { index: 1 });
        apply(&mut session, Op::Step { delta: -1 });
        assert_eq!(place(&session), (0, 182.0));
        assert_eq!(session.step_to(-1, 182.0), None);
        apply(&mut session, Op::Jump { index: 3 });
        assert_eq!(place(&session), (2, 192.0), "a track picked is heard coming in");
        apply(&mut session, Op::Ended { index: 2 });
        assert_eq!(session.heard_out(8.0), Some(HeardOut::Over));
        // Over, it is heard again from its start.
        session.position = 8.0;
        apply(&mut session, Op::Pause);
        assert_eq!(session.heard_out(8.0), None);
        apply(&mut session, Op::Play);
        assert_eq!((place(&session), session.playing), ((2, 192.0), true));
    }

    #[test]
    fn between_two_transitions_it_goes_on_to_the_next() {
        let mut session = rehearsing(true, 0.0, None);
        apply(&mut session, Op::Seek { position: 60.0 });
        assert_eq!(place(&session), (0, 182.0));
        apply(&mut session, Op::Only { on: false });
        apply(&mut session, Op::At { index: 1, position: 90.0 });
        assert_eq!((place(&session), session.heard_out(90.0)), ((1, 90.0), None));
        let cue = session.cue;
        apply(&mut session, Op::Only { on: true });
        assert_eq!((place(&session), session.cue), ((1, 182.0), cue + 1));
        apply(&mut session, Op::Only { on: false });
        assert_eq!((place(&session), session.cue), ((1, 182.0), cue + 1), "all of it, it plays on");
        assert_eq!(session.step_to(1, 182.0), Some((2, 0.0)), "next is the next track again");
    }

    #[test]
    fn a_night_that_is_over_is_heard_again_from_the_top() {
        let mut session = rehearsing(false, 900.0, None);
        session.position = 300.0;
        apply(&mut session, Op::Ended { index: 3 });
        assert_eq!((session.playing, session.index), (false, 3));
        apply(&mut session, Op::Play);
        assert_eq!((session.playing, place(&session)), (true, (0, 0.0)));
    }

    #[test]
    fn the_transition_to_fix_is_the_nearest() {
        let session = rehearsing(false, 0.0, None);
        assert_eq!(session.transition_near(10.0), Some(1), "the first track comes from nowhere");
        let session = rehearsing(false, 230.0, None);
        assert_eq!((session.transition_near(30.0), session.transition_near(150.0)), (Some(1), Some(2)));
        let session = rehearsing(true, 0.0, Some(3));
        assert_eq!(session.transition_near(182.0), Some(2));
    }

    #[test]
    fn what_played_comes_back_after_it_and_after_a_dig() {
        let mut session = Session::default();
        let what = What::new(Kind::Album { id: "a".into() }, "Bepolar");
        apply(&mut session, Op::Load { tracks: vec![track(11, 200), track(12, 200)], index: 1, group: None, what: Some(what), on: false });
        let recipe = crate::api::Recipe::Other;
        apply(&mut session, Op::Dig { tracks: vec![track(5, 200)], parts: vec![], name: "New to you".into(), recipe });
        apply(&mut session, rehearse(false, 0.0, None));
        assert_eq!(session.back_to.as_deref(), Some("Bepolar"));
        apply(&mut session, Op::Back);
        assert_eq!((session.index, session.queue[1].id, session.rehearsal.is_none()), (1, 12, true));
        // Not a night it ended.
        let mut live = Session::default();
        apply(&mut live, Op::StartSet { playing: Playing::default(), pieces: vec![SetPiece { tracks: vec![track(5, 200)], kind: None }], at: 0, locked: vec![] });
        apply(&mut live, rehearse(false, 0.0, None));
        assert_eq!(live.back_to, None);
        apply(&mut live, Op::StartSet { playing: Playing::default(), pieces: vec![SetPiece { tracks: vec![track(5, 200)], kind: None }], at: 0, locked: vec![] });
        assert!(live.rehearsal.is_none(), "the night is no rehearsal");
    }

    #[test]
    fn a_track_put_next_plays_and_the_night_goes_on() {
        let mut session = rehearsing(false, 750.0, None);
        apply(&mut session, Op::PlayNext { tracks: vec![track(8, 100)], group: None });
        apply(&mut session, Op::Step { delta: 1 });
        assert_eq!((session.current().unwrap().id, session.night_second(5.0)), (8, None));
        assert_eq!(session.place_at(0.0), Some((0, 0.0)));
    }

    #[test]
    fn it_is_optional_to_read_both_ways() {
        let session = rehearsing(true, 0.0, None);
        let json = serde_json::to_value(&session).unwrap();
        let read: Session = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(read.rehearsal, session.rehearsal);
        // An app from before it.
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(tag = "is", rename_all = "kebab-case")]
        enum Old {
            Track,
            #[serde(other)]
            List,
        }
        assert_eq!(serde_json::from_value::<Old>(json["what"]["kind"].clone()).unwrap(), Old::List);
        assert!(serde_json::to_value(Session::default()).unwrap().get("rehearsal").is_none());
        let command = Command { queue_version: 1, op: rehearse(true, 5.0, Some(2)), stamp: None };
        let sent: Command = serde_json::from_str(&serde_json::to_string(&command).unwrap()).unwrap();
        assert_eq!(sent.op, command.op);
    }
}
