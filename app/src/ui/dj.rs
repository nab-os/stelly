//! The DJ view: what is playing as a DJ follows it, a page of the main area
//! of its own, reached from the queue's "DJ ▸" chip and a mix card's
//! actions. The queue stays the calm list of segments; how the tracks go
//! into each other, and what to put where, is handled here.
//!
//! - **Now**: the track playing, its waveform with the transition out of it
//!   laid over, where it mixes out, which is where the next track comes in,
//!   and where the basses swap, a line that follows it, and how long until
//!   it mixes out. That is so whether it plays from a mix segment's stream or
//!   a mixed queue's run's, see `Session::streamed`; played plainly, it is
//!   how long until it ends, and the controls offer turning the queue mixed.
//!   Beside the countdown, *mix now* brings the next track in at the soonest
//!   way out that can still be rendered in time, see `soonest`, and says why
//!   when it cannot. Under the waveform, the next track's, lined up over the
//!   transition.
//! - **Timeline**: the track playing and the next twelve in queue order,
//!   folded to three, and between each two how the one goes into the next:
//!   mixed, with the tempo change, the key steps and the score, and the way
//!   to hear, and a dot for whether its transition is rendered yet; cut, and
//!   why, with a way to analyse a track that is not; or played whole. Each
//!   track still to come can be replaced or dropped, or pinned, which keeps
//!   it from both, see `Session::pins`; from a pinned track, or the one
//!   playing, the tracks up to the next pin can be planned anew to arrive at
//!   it, see `mix_edit::fill_between`; and
//!   a track put into any gap, with the picker, see `mix_pick`: in a mix
//!   segment through the mix's own edits, elsewhere with `Op::Place`. A
//!   mixed gap's score, or a cut gap's *mix…*, opens the best few ways
//!   between its two tracks, to choose one and how it is blended, see
//!   `dj_ways`, and choosing one moves on to the next gap not planned yet.
//!   Each gap shows the clock time it mixes, and the head where the planned
//!   stretch ends, against an *end at* time kept on this device, see
//!   `against_end_at`. *Rehearse* plays the previews of the next gaps back
//!   to back. Candidates say how many ways lead on from them, see `onward`,
//!   and *render ahead* has the server render up to the furthest planned
//!   gap, see `Session::plan_until`. Under it, each track's tempo as it
//!   plays, key and energy, and how far the run has pulled the track playing off its own tempo,
//!   with a way back to it, see `dj_shape`. Filling between two pins works
//!   across segments too, as `Op::Fill`. Each gap says whose plan it is, see
//!   `planned`, and *keep the next N as planned* picks the way each of the
//!   server's gaps that mix by now, see `keep_op`, in one edit.
//!   Across the page on a wide screen, down it on a phone.
//! - **Candidates**: the shelf of what mixes best out of the track before
//!   the gap chosen in the timeline, the gap after the track playing unless
//!   another is clicked, see `dj_shelf`. Its tracks drag onto any gap of the
//!   timeline, which shows how well they would go in there as the queue
//!   does, see `mix_drag`.
//! - **Crate**: tracks kept to play at some point, each with the gap shown
//!   it fits best and how well, to put there or drag onto a gap, see
//!   `dj_crate`.
//! - **Controls**: the mixed queue on or off, and its cut style, which
//!   Settings has too, and undo, which takes back the last edit made from
//!   here or the queue, last first, and says for a few seconds what it
//!   undid or why it could not.

use super::dj_crate::Crate;
use super::dj_shape::ShapeStrip;
use super::dj_shelf::Shelf;
use super::dj_ways::{follow, heard, how_to_choose, offers, played_to, tell, Choose, DjWays, WAYS_OPEN};
use super::generate::Generator;
use super::library::{Library, View};
use super::prefs::{self, Prefs};
use super::mix_drag::DropGap;
use super::mix_edit::{fill_between, fill_offer, mix_now, mix_now_ways, remove_row, Spot};
use super::mix_next::{key_move, score_class, tempo_change};
use super::mix_pick::{DjPick, PickLink};
use super::mix_preview::{is_heard, is_rehearsing, use_previews, use_rehearse, use_shared, Hear, HearLine};
use super::player::{pick_ways, plan_until, set_cut, set_mixed, toggle_pin, undo_edit, Player};
use super::waveform::{Along, Coming, Incoming, MixWave};
use super::{icons, Cover};
use crate::api::{MixState, MixWay};
use crate::catalogue::RemoteTrack;
use crate::session::{Cut, GroupKind, Op, Pick, Session};
use dioxus::prelude::*;
use std::ops::Range;
use stelly_core::mixing::CutWhy;

/// How many tracks after the one playing the timeline shows, and how many
/// when it is folded.
const AHEAD: usize = 12;
const FOLDED: usize = 3;

/// The track before the gap the shelf works for, by id so it stays with it
/// while rows move; the track playing when none is chosen, or when the one
/// chosen has played or left the queue. The way chooser moves it on too,
/// see `dj_ways`.
pub static AIM: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// The Set screen's two tabs: Live, to play and steer the night, and Prep,
/// to plan it, which holds the DJ view's tools.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    Prep,
    #[default]
    Live,
}

/// The tab the Set screen shows.
pub static TAB: GlobalSignal<Tab> = Signal::global(Tab::default);

/// Whether the timeline shows only the next three tracks.
static FOLD: GlobalSignal<bool> = Signal::global(|| false);

/// How long what an undo came to stays in the controls.
const UNDONE_SHOWN: std::time::Duration = std::time::Duration::from_secs(5);

/// Open the DJ view. On a phone the queue is a drawer over the main area,
/// so it is shut to show the view; beside it on a wide screen, it stays.
pub fn open_dj(library: Library, player: Player) {
    *AIM.write() = None;
    *FOLD.write() = false;
    library.go(View::Dj);
    spawn(async move {
        let narrow = document::eval("return window.matchMedia('(max-width: 900px)').matches;").join::<bool>().await;
        if narrow.unwrap_or(false) {
            let mut queue_open = player.queue_open;
            queue_open.set(false);
        }
    });
}

/// How the row at `row` goes on into the next one.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// Mixed into it, both being one stream's tracks one after the other,
    /// by this way when the stream says.
    Mixed(Option<MixWay>),
    /// Cut into it without a gap: the mixed queue found no way.
    Cut,
    /// The queue is mixed and the server has not said yet.
    Waiting,
    /// Played whole, then the next: the queue is not mixed.
    Whole,
}

/// How the row at `row` goes on into the next, `None` at the queue's end.
pub fn link(session: &Session, row: usize) -> Option<Link> {
    let track = session.queue.get(row)?;
    session.queue.get(row + 1)?;
    let here = session.streamed(row);
    let next = session.streamed(row + 1);
    if let (Some(here), Some(next)) = (here, next) {
        if std::ptr::eq(here.render, next.render) && next.cue == here.cue + 1 {
            return Some(Link::Mixed(here.render.ways.get(here.cue).cloned()));
        }
    }
    Some(if !session.mixed {
        Link::Whole
    } else if session.cuts.contains(&track.id) {
        Link::Cut
    } else {
        Link::Waiting
    })
}

/// Whether the transition out of a row is ready to be heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ready {
    /// Mixed, and the stream is rendered past the end of its way.
    Rendered,
    /// Mixed, the stream is being followed, and it has not been rendered
    /// that far yet.
    Rendering,
    /// Mixed, but this device does not know how far the stream is rendered:
    /// it is not the one being followed, or nothing is playing from it here.
    Unknown,
    /// Cut into the next row, for this reason.
    Cut(CutWhy),
    /// Neither: played whole, waiting on the server, or the queue's end.
    Plain,
}

/// Whether the row at `row` goes into the next ready to be heard. `rendered`
/// is how many seconds of the stream it plays from are rendered, when that
/// is the one being followed: a mixed gap is rendered once that reaches the
/// end of its way, the next cue's `transition.1`. `None` otherwise, when a
/// mixed gap is `Unknown`.
pub fn ready(session: &Session, row: usize, rendered: Option<f64>) -> Ready {
    match link(session, row) {
        Some(Link::Mixed(_)) => {
            let end = session
                .streamed(row)
                .and_then(|streamed| streamed.render.cues.get(streamed.cue)?.transition)
                .map(|(_, end)| end);
            match (rendered, end) {
                (Some(rendered), Some(end)) if rendered >= end => Ready::Rendered,
                (Some(_), Some(_)) => Ready::Rendering,
                _ => Ready::Unknown,
            }
        }
        Some(Link::Cut) => {
            let from = session.queue[row].id;
            let why = session.cut_why.iter().find(|(id, _)| *id == from).map_or(CutWhy::Unknown, |(_, why)| *why);
            Ready::Cut(why)
        }
        _ => Ready::Plain,
    }
}

/// Why a track is cut into the next, in words.
pub fn cut_words(why: CutWhy) -> &'static str {
    why.words()
}

/// Whether a gap says its pick does not fit apart from its cut reason: the
/// pick was set aside, and the reason shown is not already that.
fn says_unfit(ready: Ready, unfit: bool) -> bool {
    unfit && ready != Ready::Cut(CutWhy::PickDoesNotFit)
}

/// The row after the last the timeline shows, from the one playing.
fn timeline_end(index: usize, len: usize, folded: bool) -> usize {
    (index + if folded { FOLDED } else { AHEAD } + 1).min(len)
}

/// The row after the last the timeline shows of `session`, folded or not.
pub fn shown_end(session: &Session) -> usize {
    timeline_end(session.index, session.queue.len(), *FOLD.peek())
}

/// The rows the timeline shows of `session`, from the one playing: read, so
/// that what asks is drawn again when the timeline is folded or unfolded.
pub fn shown_rows(session: &Session) -> Range<usize> {
    session.index..timeline_end(session.index, session.queue.len(), FOLD())
}

/// The mixed gaps after the rows in `rows`, in order, as the track each goes
/// out of and the way it mixes by: what rehearsing plays. Gaps that are cut,
/// played whole or not yet said of have nothing to hear.
pub fn rehearsal(session: &Session, rows: Range<usize>) -> Vec<(i64, MixWay)> {
    rows.filter_map(|row| match link(session, row)? {
        Link::Mixed(Some(way)) => Some((session.queue[row].id, way)),
        _ => None,
    })
    .collect()
}

/// Whose plan the way across a gap is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Planned {
    /// The listener's: a pick for the gap, see `Session::picks`.
    Yours,
    /// A mix segment's own way between two of its tracks, its plan.
    Mix,
    /// The mixed queue's way into a pinned row: the server's still, but
    /// arriving at the pin.
    Pinned,
    /// The mixed queue's mixer's own, which may still change.
    Server,
    /// No one's: played whole, or the queue's end.
    None,
}

/// Whose plan the gap after the row at `row` is. A pick makes it the
/// listener's wherever it is; else it is its mix's, when the two are a
/// mix's tracks one after the other; else, in a mixed queue, the server's,
/// marked as arriving at a pin when the next row is pinned. A stretch filled
/// up to a pin reads as its segment's and the picks at its ends.
pub fn planned(session: &Session, row: usize) -> Planned {
    let (Some(here), Some(next)) = (session.queue.get(row), session.queue.get(row + 1)) else {
        return Planned::None;
    };
    if session.picks.iter().any(|pick| (pick.from, pick.to) == (here.id, next.id)) {
        Planned::Yours
    } else if matches!(how_to_choose(session, row), Choose::Reway { .. }) {
        Planned::Mix
    } else if session.mixed && session.pins.contains(&next.id) {
        Planned::Pinned
    } else if session.mixed {
        Planned::Server
    } else {
        Planned::None
    }
}

/// The track the listener's plan ends at: the one after the furthest gap of
/// the rows still to come that is theirs, a mix's or into a pin they set, among all of them and
/// not only those shown. `None` when nothing is planned.
pub fn last_planned(session: &Session) -> Option<i64> {
    (session.index..session.queue.len().saturating_sub(1))
        .rev()
        .find(|&row| matches!(planned(session, row), Planned::Yours | Planned::Mix | Planned::Pinned))
        .map(|row| session.queue[row + 1].id)
}

/// Whether a gap is the server's to plan still, into a pin or not.
fn servers(planned: Planned) -> bool {
    matches!(planned, Planned::Server | Planned::Pinned)
}

/// What keeps the server's gaps, those into a pin too, from the one playing up to the row `end` as
/// they mix by now: one pick of the way each mixes by, see `Session::picks`.
/// A gap the server cuts, or has not said of yet, has no way to keep, and
/// one whose way out is being heard needs none. `None` when no gap is left.
pub fn keep_op(session: &Session, end: usize) -> Option<Op> {
    let picks: Vec<Pick> = (session.index..end.min(session.queue.len()))
        .filter(|row| servers(planned(session, *row)) && !heard(session, *row))
        .filter_map(|row| match link(session, row)? {
            Link::Mixed(Some(way)) => Some(Pick { from: session.queue[row].id, to: session.queue[row + 1].id, way: Some(way) }),
            _ => None,
        })
        .collect();
    (!picks.is_empty()).then_some(Op::Picks { picks })
}

/// The first gap after the row at `after_row`, before the row `end`, that
/// is the server's, into a pin or not, and has ways to choose from, for the chooser to move on
/// to; `None` when every one up to `end` is planned, or has none.
pub fn next_unplanned(session: &Session, after_row: usize, end: usize) -> Option<usize> {
    (after_row + 1..end.min(session.queue.len())).find(|row| servers(planned(session, *row)) && offers(session, *row).ways)
}

/// How a gap's plan is marked in the timeline: its words and what they
/// mean, nothing for no one's.
fn planned_words(planned: Planned) -> Option<(&'static str, &'static str)> {
    match planned {
        Planned::Yours => Some(("yours", "planned by you: a way or a cut you picked")),
        Planned::Mix => Some(("mix", "the mix's own way, as it was planned")),
        Planned::Pinned => Some(("pinned", "the mixed queue's own way into a pinned track, which may still change")),
        Planned::Server => Some(("server", "the mixed queue's own choice, which may still change")),
        Planned::None => None,
    }
}

/// The transition out of the track playing, as the Now deck draws it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outgoing {
    /// Laid over its waveform, in its own seconds.
    pub coming: Coming,
    /// How its line follows the stream it plays from, when it does.
    pub along: Option<Along>,
    /// Where it starts to mix out, and where the basses swap and the queue
    /// moves on, in the session's seconds of the row: into its part of the
    /// stream.
    pub mixes_at: Option<f64>,
    pub swaps_at: Option<f64>,
    /// Where its part of the stream ends, in the same seconds, when it plays
    /// from one: a track played whole ends with itself.
    pub ends_at: Option<f64>,
}

/// The transition out of the track playing, when it plays from a stream:
/// where in the stream it mixes out and the basses swap, which is the end of
/// its part, and where those lie in its own seconds. Nothing of the kind when
/// it plays plainly, or when the stream goes on into anything but the next
/// row.
pub fn outgoing(session: &Session) -> Outgoing {
    let Some(streamed) = session.streamed(session.index) else {
        return Outgoing::default();
    };
    let Some(cue) = streamed.render.cues.get(streamed.cue) else {
        return Outgoing::default();
    };
    let along = Along { start: streamed.start, own: cue.own };
    let ends_at = Some(streamed.length());
    // The track before it in the stream mixed into it there: where it came in.
    let came = streamed
        .cue
        .checked_sub(1)
        .and_then(|before| streamed.render.cues.get(before)?.transition)
        .and_then(|(from, to)| Some((along.own_of(from)?, along.own_of(to)?)));
    if !matches!(link(session, session.index), Some(Link::Mixed(_))) {
        return Outgoing { coming: Coming { came, ..Coming::default() }, along: Some(along), ends_at, ..Outgoing::default() };
    }
    let window = cue
        .transition
        .and_then(|(from, to)| Some((along.own_of(from)?, along.own_of(to)?)))
        .or_else(|| streamed.render.ways.get(streamed.cue).map(|way| way.out_at));
    let swap = cue.swap.and_then(|at| along.own_of(at));
    Outgoing {
        coming: Coming { window, swap, came },
        along: Some(along),
        mixes_at: cue.transition.map(|(from, _)| from - streamed.start),
        swaps_at: ends_at,
        ends_at,
    }
}

/// How long until the transition, from `position` into the row: before it
/// mixes out, then while it does until the swap. A row that does not mix
/// into the next says how long until it ends instead, its part of a stream
/// or the track itself, `length`; `last` when nothing follows it.
pub fn countdown(out: &Outgoing, position: f64, length: Option<f64>, last: bool) -> Option<String> {
    let clock = |seconds: f64| {
        let seconds = seconds.max(0.0).ceil() as u64;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    };
    match (out.mixes_at, out.swaps_at) {
        (Some(mixes), _) if position < mixes => return Some(format!("mixes out in {}", clock(mixes - position))),
        (_, Some(swaps)) if position < swaps => return Some(format!("mixing · bass swap in {}", clock(swaps - position))),
        (_, Some(_)) => return None,
        _ => {}
    }
    let end = out.ends_at.or(length).filter(|end| position < *end)?;
    let what = if last { "the queue ends" } else { "ends" };
    Some(format!("{what} in {}", clock(end - position)))
}

/// For each row from the one playing up to the row `end`: seconds from now
/// until its gap mixes and until it ends, where its part ends and the next
/// row's begins. A row mixed into the next starts to mix out where its way's
/// transition starts in the stream; a row cut or played whole into it mixes
/// at its end. Rows follow one another by their lengths, the one playing
/// having `position` seconds of its own behind it. Ends at the first row
/// whose length is not known.
fn row_times(session: &Session, position: f64, end: usize) -> Vec<(f64, f64)> {
    let mut start = -position;
    let mut times = Vec::new();
    for row in session.index..end.min(session.queue.len()) {
        let Some(length) = session.length(row) else { break };
        let mixes = match (link(session, row), session.streamed(row)) {
            (Some(Link::Mixed(_)), Some(streamed)) => streamed
                .render
                .cues
                .get(streamed.cue)
                .and_then(|cue| cue.transition)
                .map_or(length, |(from, _)| (from - streamed.start).max(0.0)),
            _ => length,
        };
        times.push((start + mixes, start + length));
        start += length;
    }
    times
}

/// Seconds from now at which the gap after each row in `rows` mixes, one
/// entry a row: `None` for a row with nothing after it, one not still to
/// come or playing, or whose length, or one before it, is not known. One
/// already mixing, or past its time, is now.
pub fn mix_times(session: &Session, position: f64, rows: Range<usize>) -> Vec<Option<f64>> {
    let times = row_times(session, position, rows.end);
    rows.map(|row| {
        let (mixes, _) = *times.get(row.checked_sub(session.index)?)?;
        (row + 1 < session.queue.len()).then(|| mixes.max(0.0))
    })
    .collect()
}

/// Seconds from now until the plan ends: the last of the rows up to `end`
/// has played out. `None` when a length on the way is not known.
pub fn plan_ends(session: &Session, position: f64, end: usize) -> Option<f64> {
    let times = row_times(session, position, end);
    let wanted = end.min(session.queue.len()).saturating_sub(session.index);
    (wanted > 0 && times.len() == wanted).then(|| times[wanted - 1].1.max(0.0))
}

const DAY: f64 = 86400.0;

/// How long after an end time has passed it still counts as the one the plan
/// is measured against, as over it: a set that has just run past it. Later
/// than that it is tomorrow's.
const PASSED: f64 = 6.0 * 3600.0;

/// The clock at `seconds` from `now`, given in seconds since local midnight:
/// "23:41", on to the next day past midnight.
pub fn clock_at(now: f64, seconds: f64) -> String {
    let minutes = (((now + seconds) % DAY) / 60.0).round() as u64 % 1440;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// "HH:MM" as seconds since midnight.
pub fn parse_clock(text: &str) -> Option<f64> {
    let (hours, minutes) = text.split_once(':')?;
    let (hours, minutes): (u32, u32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then(|| f64::from(hours * 3600 + minutes * 60))
}

/// How the plan, ending `seconds` from `now`, stands against the time `end_at`
/// ("HH:MM", the next one coming, unless it went a few hours ago): how long
/// over it runs or short it falls. `None` when no time is set or it does not
/// read.
pub fn against_end_at(now: f64, seconds: f64, end_at: Option<&str>) -> Option<String> {
    let target = parse_clock(end_at?)?;
    let mut until = (target - now).rem_euclid(DAY);
    if until > DAY - PASSED {
        until -= DAY;
    }
    let minutes = ((seconds - until) / 60.0).round() as i64;
    Some(match minutes {
        0 => "on time".to_string(),
        over if over > 0 => format!("+{over} min over"),
        short => format!("{} min short", -short),
    })
}

/// How long, in words: "48 min", "1 h 05 min".
fn span_words(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    if minutes < 60 { format!("{minutes} min") } else { format!("{} h {:02} min", minutes / 60, minutes % 60) }
}

/// The head's line on when the plan ends: "ends 23:41 · 48 min", and how it
/// stands against `end_at` when one is set.
pub fn ends_words(now: f64, seconds: f64, end_at: Option<&str>) -> String {
    let mut words = format!("ends {} · {}", clock_at(now, seconds), span_words(seconds));
    if let Some(against) = against_end_at(now, seconds, end_at) {
        words.push_str(" · ");
        words.push_str(&against);
    }
    words
}

/// Seconds since local midnight, from the browser.
pub(super) async fn local_seconds() -> Option<f64> {
    document::eval("const d = new Date(); return d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds();")
        .join::<f64>()
        .await
        .ok()
}

/// How far ahead of the playing track's position, in its own seconds, a way
/// out must start for Mix now: time to render the edit and land it before
/// the stream gets there.
pub const MIX_NOW_LEAD: f64 = 20.0;

/// Why Mix now cannot bring the next track in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotNow {
    /// The track playing has started mixing out.
    Mixing,
    /// No way out starts far enough ahead to be rendered in time.
    NothingSoon,
    /// Nothing follows the track playing.
    NoNext,
    /// The way it mixes by now goes out sooner than any Mix now could.
    Earlier,
    /// The stream it plays from does not say where in it it has got to.
    Unplaced,
    /// It plays on its own in a mixed queue, which lays out its runs from
    /// the next track: no way out of it would be heard.
    Plain,
}

impl std::fmt::Display for NotNow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NotNow::Mixing => "already mixing",
            NotNow::NothingSoon => "nothing to mix into soon enough",
            NotNow::NoNext => "nothing after this track",
            NotNow::Earlier => "it mixes out sooner already",
            NotNow::Unplaced => "the stream does not say where in this track it is",
            NotNow::Plain => "playing on its own: mixing starts from the next track",
        })
    }
}

/// The way Mix now takes out of the track playing, at `position` of its
/// own seconds: the one whose way out starts soonest at least `lead` ahead,
/// the better scored of two starting together. Refused while `current`, the
/// way it mixes by now, has started, and when that goes out no later.
pub fn soonest(ways: &[MixWay], position: f64, lead: f64, current: Option<&MixWay>) -> Result<MixWay, NotNow> {
    if current.is_some_and(|current| current.out_at.0 <= position) {
        return Err(NotNow::Mixing);
    }
    let found = ways
        .iter()
        .filter(|way| way.out_at.0 >= position + lead)
        .min_by(|a, b| a.out_at.0.total_cmp(&b.out_at.0).then(b.score.total_cmp(&a.score)));
    match (found, current) {
        (Some(way), Some(current)) if way.out_at.0 >= current.out_at.0 => Err(NotNow::Earlier),
        (Some(way), _) => Ok(way.clone()),
        (None, Some(current)) if current.out_at.0 < position + lead => Err(NotNow::Earlier),
        (None, _) => Err(NotNow::NothingSoon),
    }
}

/// Where Mix now goes from: the row playing and its track, the next track,
/// how far the one playing has got in its own seconds, and the way it mixes
/// into the next by now, when it does.
#[derive(Clone, Debug, PartialEq)]
pub struct MixNowFrom {
    pub row: usize,
    pub from: i64,
    pub to: i64,
    pub position: f64,
    pub current: Option<MixWay>,
}

/// Where Mix now goes from in `session`, its position that of the row
/// playing. Refused when nothing follows the track playing, it plays on its
/// own in the mixed queue, whose mixer lays out from the next track, its way
/// out is being heard, or the stream it plays from does not place it in its
/// own seconds; `None` when it plays whole into the next, the queue not
/// mixed, where there is no way to choose.
pub fn mix_now_from(session: &Session) -> Result<Option<MixNowFrom>, NotNow> {
    let row = session.index;
    let current = match link(session, row) {
        None => return Err(NotNow::NoNext),
        Some(Link::Whole) => return Ok(None),
        Some(Link::Mixed(way)) => way,
        Some(Link::Cut | Link::Waiting) => None,
    };
    if session.streamed(row).is_none() {
        return Err(NotNow::Plain);
    }
    if heard(session, row) {
        return Err(NotNow::Mixing);
    }
    let position = played_to(session, row).ok_or(NotNow::Unplaced)?;
    Ok(Some(MixNowFrom { row, from: session.queue[row].id, to: session.queue[row + 1].id, position, current }))
}

/// How a link between two tracks reads in the timeline's gap.
fn link_words(link: &Link) -> (String, &'static str) {
    match link {
        Link::Mixed(Some(way)) => {
            let words = [tempo_change(way.ratio), key_move(None, None, way.key_steps)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ");
            (if words.is_empty() { "mixed".into() } else { words }, "mixed")
        }
        Link::Mixed(None) => ("mixed".into(), "mixed"),
        Link::Cut => ("cut, no way to mix".into(), "cut"),
        Link::Waiting => ("mixing…".into(), "waiting"),
        Link::Whole => ("plays whole, then the next".into(), "whole"),
    }
}

/// The Set screen: its tabs, and the one shown.
#[component]
pub fn DjScreen() -> Element {
    let tab = TAB();
    rsx! {
        div { class: "set",
            div { class: "set-tabs", role: "tablist",
                for (each, name) in [(Tab::Prep, "Prep"), (Tab::Live, "Live")] {
                    button {
                        class: if tab == each { "set-tab active" } else { "set-tab" },
                        role: "tab",
                        aria_selected: tab == each,
                        onclick: move |_| *TAB.write() = each,
                        "{name}"
                    }
                }
            }
            match tab {
                Tab::Live => rsx! { super::live::Live {} },
                Tab::Prep => rsx! { Prep {} },
            }
        }
    }
}

/// The Prep tab: the DJ view's timeline, picker, ways, shelf and crate.
#[component]
fn Prep() -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    use_previews();

    let session = player.session();
    let Some(playing) = session.current().cloned() else {
        return rsx! {
            div { class: "dj",
                DjControls {}
                p { class: "muted dj-empty", "Nothing is playing. Queue something, then come back here to see how it mixes and what to mix next." }
            }
        };
    };
    let index = session.index;
    let from_row = AIM().and_then(|id| session.queue.iter().position(|track| track.id == id)).filter(|row| *row >= index).unwrap_or(index);
    let from = session.queue[from_row].clone();
    // What an edit of the queue said, a mix's or a pick's: on the card of
    // its segment in the queue, and here.
    let about = *generator.about.read();
    let status = about.and(generator.status.read().clone());
    let failed = *generator.failed.read();

    rsx! {
        div { class: "dj",
            DjControls {}
            // In a list of one: Dioxus starts a keyed component afresh only
            // among a list's children, and the deck's hooks are the track's.
            for track in std::iter::once(playing.clone()) {
                NowDeck { key: "{track.id}", track }
            }
            Timeline {}
            DjPick {}
            DjWays {}
            if let Some(message) = status {
                p { class: if failed { "section-status error" } else { "section-status muted" }, "{message}" }
            }
            for from in std::iter::once(from.clone()) {
                Shelf { key: "{from.id}", from: from.id, title: from.title.clone(), next: from_row == index }
            }
            Crate {}
        }
    }
}

/// The mixed queue on or off, "mixing…" until the server has said how the
/// track playing goes on, and the cut style.
#[component]
fn DjControls() -> Element {
    let player = use_context::<Player>();
    let mixed = *player.mixed.read();
    let cut = *player.cut.read();
    let total = player.queue.read().len();
    let current = *player.index.read();
    let mixing_in = mixed
        && current + 1 < total
        && crate::session::join_at(&player.queue.read(), &player.mixing.read(), &player.cuts.read(), current).is_none();
    let undo = player.undo.read().clone();
    let undone = use_undone(player);
    rsx! {
        div { class: "dj-controls",
            button {
                class: if mixed { "chip active" } else { "chip" },
                title: if mixed {
                    "every two tracks that mix are mixed, the rest cut without a gap; tap to play them as they are"
                } else {
                    "mix every two tracks of the queue into each other, as a DJ would"
                },
                onclick: move |_| set_mixed(player, !mixed),
                if mixing_in { "mixing…" } else { "mixed" }
            }
            if !mixed {
                span { class: "muted", "off: only mix segments are mixed, the rest plays whole" }
            }
            span { class: "muted dj-controls-label", "cut" }
            for (option, word, title) in [
                (Cut::Dj, "like a DJ", "from the best way out of a track to the best way into the next, wherever they are, as a mix does: tracks play in part"),
                (Cut::Whole, "mostly whole", "only from a track's last phrases into the next one's first, so each plays nearly all through"),
            ] {
                button {
                    key: "{word}",
                    class: if cut == option { "chip active" } else { "chip" },
                    title: "{title}",
                    onclick: move |_| set_cut(player, option),
                    "{word}"
                }
            }
            button {
                class: "chip dj-controls-label",
                disabled: undo.is_none(),
                title: undo.clone().unwrap_or_else(|| "nothing to undo".into()),
                onclick: move |_| undo_edit(player),
                "undo"
            }
            if let Some((_, said)) = undone.read().clone() {
                span { class: "muted", "{said}" }
            }
            if mixed {
                RenderAhead {}
            }
        }
    }
}

/// What the render ahead control offers, given where the plan ends and where
/// the server renders to now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ahead {
    /// Nothing is planned, so nothing to render ahead.
    Nothing,
    /// Rendering to the track set and the plan goes no further.
    UpToDate,
    /// Render as far as this track, nothing being set.
    Render(i64),
    /// Render further, to this track, past the one set.
    Extend(i64),
}

/// The offer for a queue whose plan ends at `target` while `until` is set.
pub fn ahead(queue: &[RemoteTrack], target: Option<i64>, until: Option<i64>) -> Ahead {
    let row = |id: i64| queue.iter().position(|track| track.id == id);
    match (target, until.and_then(row)) {
        (None, None) => Ahead::Nothing,
        (None, Some(_)) => Ahead::UpToDate,
        (Some(target), None) => Ahead::Render(target),
        (Some(target), Some(set)) => match row(target) {
            Some(at) if at > set => Ahead::Extend(target),
            _ => Ahead::UpToDate,
        },
    }
}

/// How far rendering ahead to track `to` reaches: the track, and how long
/// from now until it has played out, "five (1 h 40 min)", when every length
/// on the way is known. `None` for a track the queue does not hold.
pub fn reach_words(session: &Session, position: f64, to: i64) -> Option<String> {
    let row = session.queue.iter().position(|track| track.id == to)?;
    let title = &session.queue[row].title;
    Some(match plan_ends(session, position, row + 1) {
        Some(seconds) => format!("{title} ({})", span_words(seconds)),
        None => title.clone(),
    })
}

/// Have the server render the mixed queue as far as the listener has planned
/// it, so those transitions are ready to hear: the control, and while it is
/// set, where it renders to, a way to stop and one to go further when the
/// plan has grown.
#[component]
fn RenderAhead() -> Element {
    let player = use_context::<Player>();
    // Drawn again only when the plan's end or what is set changes, not on
    // every edit of the session.
    let target = use_memo(move || last_planned(&player.session()));
    let offer = ahead(&player.queue.read(), target(), *player.plan_until.read());
    let title_of = move |id: i64| player.queue.read().iter().find(|track| track.id == id).map(|track| track.title.clone()).unwrap_or_default();
    let until = (*player.plan_until.read()).map(title_of);
    let reach = |to: i64| {
        let session = player.peek_session();
        reach_words(&session, session.position, to).unwrap_or_default()
    };
    rsx! {
        if let Some(said) = until {
            span { class: "muted", "rendering ahead to {said}" }
            if let Ahead::Extend(to) = offer {
                button {
                    class: "chip",
                    title: "the plan goes further now: have the server render ahead to {reach(to)}",
                    onclick: move |_| plan_until(player, Some(to)),
                    "extend to {title_of(to)}"
                }
            }
            button {
                class: "chip",
                title: "go back to rendering only the next ten minutes",
                onclick: move |_| plan_until(player, None),
                "stop"
            }
        } else {
            button {
                class: "chip",
                disabled: offer == Ahead::Nothing,
                title: match offer {
                    Ahead::Render(to) => format!("have the server render the mixed queue as far as you have planned it: render ahead to {}", reach(to)),
                    _ => "nothing is planned ahead to render: pick or mix a way first".to_string(),
                },
                onclick: move |_| {
                    if let Ahead::Render(to) = offer {
                        plan_until(player, Some(to));
                    }
                },
                "render ahead"
            }
        }
    }
}

/// What the last undo came to, see `Session::undone`, for `UNDONE_SHOWN`
/// after each undo, the same word twice included; what it was when the view
/// opened is not shown.
pub(super) fn use_undone(player: Player) -> Signal<Option<(u64, String)>> {
    let mut shown = use_signal(|| None::<(u64, String)>);
    let mut seen = use_signal(|| player.undone.peek().clone());
    use_effect(move || {
        let now = player.undone.read().clone();
        if now == *seen.peek() {
            return;
        }
        seen.set(now.clone());
        let Some(said) = now else { return };
        shown.set(Some(said.clone()));
        spawn(async move {
            tokio::time::sleep(UNDONE_SHOWN).await;
            if shown.peek().as_ref() == Some(&said) {
                shown.set(None);
            }
        });
    });
    shown
}

/// The track the playing one mixes into, for its lane under the waveform:
/// when the way out is known and the track's length is.
fn incoming_of(session: &Session) -> Option<Incoming> {
    let Some(Link::Mixed(Some(way))) = link(session, session.index) else {
        return None;
    };
    let next = session.queue.get(session.index + 1).filter(|next| next.id == way.to)?;
    Some(Incoming {
        track_id: way.to,
        into_at: way.into_at,
        ratio: way.ratio,
        out_at: way.out_at,
        seconds: next.duration? as f64,
    })
}

/// The track playing: its waveform with the transition out of it, its line,
/// and the countdown, and *mix now* beside it unless `mix_now` is false,
/// where the page shows it elsewhere. Keyed by the track where it is drawn.
#[component]
pub(super) fn NowDeck(track: RemoteTrack, #[props(default = true)] mix_now: bool) -> Element {
    let player = use_context::<Player>();
    let state = super::screens::use_mix_state(track.id);
    let session = player.session();
    let out = outgoing(&session);
    let next = session.queue.get(session.index + 1).cloned();
    // The next track's waveform is made ready now, to show at once when it
    // starts; again whenever the track after this one changes.
    let next_id = next.as_ref().map(|next| next.id);
    use_effect(use_reactive!(|next_id| {
        if let Some(id) = next_id {
            spawn(super::waveform::prefetch(id));
        }
    }));
    let incoming = incoming_of(&session);
    let how = match session.streamed(session.index) {
        Some(_) if session.mixed(session.index).is_some() => {
            let group = session.mixed(session.index).map(|mixed| mixed.group);
            let name = group
                .and_then(|id| session.groups.iter().find(|group| group.id == id))
                .and_then(|group| match &group.kind {
                    GroupKind::Mix(mix) => Some(format!("in the mix from {}", mix.from)),
                    _ => None,
                });
            name.unwrap_or_else(|| "in a mix".into())
        }
        Some(_) => "in the mixed queue".to_string(),
        None if session.mixed => "played whole".to_string(),
        None => "played whole: the queue is not mixed".to_string(),
    };

    rsx! {
        section { class: "dj-now",
            div { class: "dj-now-head",
                Cover { url: track.image.clone(), class: "dj-now-cover" }
                div { class: "dj-now-text",
                    span { class: "card-label", "now" }
                    span { class: "title ellipsis", "{track.title}" }
                    span { class: "muted ellipsis", "{track.artist} · {how}" }
                }
                Countdown { out, length: track.duration.map(|seconds| seconds as f64), next: next.clone().map(|next| next.title) }
                if mix_now {
                    for next_id in std::iter::once(next.as_ref().map_or(0, |next| next.id)) {
                        MixNow { key: "{next_id}", from: track.id }
                    }
                }
            }
            match &*state.read() {
                Some(Ok(MixState::Analysed { summary })) => rsx! {
                    MixWave { track_id: track.id, summary: (**summary).clone(), coming: out.coming, along: out.along, incoming }
                },
                Some(Ok(MixState::Queued { .. } | MixState::Analysing)) => rsx! {
                    p { class: "muted dj-now-note", "being analysed for mixing: its waveform comes once it is" }
                },
                Some(Ok(_)) => rsx! {
                    p { class: "muted dj-now-note", "not analysed for mixing: analyse it under “For mixing” on its page to see its waveform" }
                },
                Some(Err(err)) => rsx! { p { class: "muted dj-now-note", "{err}" } },
                None => rsx! {},
            }
        }
    }
}

/// How long until the transition, or until the end of a track played whole,
/// its own component so that the position, which moves twice a second,
/// redraws this and not the deck.
#[component]
fn Countdown(out: Outgoing, length: Option<f64>, next: Option<String>) -> Element {
    let player = use_context::<Player>();
    let position = player.position.read().0;
    let line = countdown(&out, position, length, next.is_none());
    rsx! {
        div { class: "dj-countdown",
            if let Some(line) = line {
                span { class: "dj-countdown-time", "{line}" }
            }
            if let Some(next) = next {
                span { class: "muted ellipsis", "then {next}" }
            }
        }
    }
}

/// Mix now, beside the countdown: the next track brought in at the soonest
/// way out of the track playing that can still be rendered in time, see
/// `mix_edit::mix_now`. Greyed out, saying why, when it cannot, reckoned as
/// the position moves against the ways out weighed when it was drawn; not
/// shown when the track plays whole into the next. With `said`, why it
/// cannot is written beside it too, not only in its tooltip. Keyed by the
/// next track.
#[component]
pub(super) fn MixNow(from: i64, #[props(default)] said: bool) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let mut pressing = use_signal(|| false);
    let ways = use_resource(move || async move {
        let session = player.session();
        let Ok(Some(at)) = mix_now_from(&session) else { return None };
        Some(mix_now_ways(&session, &at).await)
    });
    let session = Session { position: player.position.read().0, ..player.session() };
    let at = match mix_now_from(&session) {
        Ok(None) => return rsx! {},
        Ok(Some(at)) => Ok(at),
        Err(not) => Err(not.to_string()),
    };
    let verdict = at.and_then(|at| match &*ways.read() {
        Some(Some(Ok(ways))) => soonest(ways, at.position, MIX_NOW_LEAD, at.current.as_ref()).map(|_| ()).map_err(|not| not.to_string()),
        Some(Some(Err(err))) => Err(err.clone()),
        _ => Ok(()),
    });
    let busy = *generator.busy.read() || pressing();
    let title = match &verdict {
        Err(why) => why.clone(),
        Ok(()) if busy => "an edit is under way".into(),
        Ok(()) => "bring the next track in at the soonest way out that can still be rendered in time".into(),
    };
    let near = session.group_of(from).map_or(0, |group| group.id);
    let why = verdict.as_ref().err().filter(|_| said).cloned();
    rsx! {
        button {
            class: if said { "live-btn dj-mix-now" } else { "chip dj-mix-now" },
            title: "{title}",
            disabled: verdict.is_err() || busy,
            onclick: move |_| {
                pressing.set(true);
                spawn(async move {
                    if let Err(message) = mix_now(player).await {
                        tell(Some(generator), near, message);
                    }
                    pressing.set(false);
                });
            },
            "mix now"
        }
        if let Some(why) = why {
            span { class: "live-why muted", "{why}" }
        }
    }
}

/// One track of the timeline and the gap after it.
struct Stop {
    row: usize,
    track: RemoteTrack,
    /// The track after the gap, none at the queue's end.
    to: Option<i64>,
    link: Option<Link>,
    ready: Ready,
    /// Its pick was set aside, not fitting the run.
    unfit: bool,
    /// What a pick for it is made under: its mix, where a pick goes in by
    /// the mix's ways; elsewhere its segment, or none.
    group: u64,
    /// Whether it is a track of a mix still following its plan, where only
    /// a track that mixes goes in after it.
    in_mix: bool,
}

/// The track playing and the next ones, with the gaps between them.
#[component]
fn Timeline() -> Element {
    let player = use_context::<Player>();
    let session = player.session();
    let index = session.index;
    let folded = FOLD();
    let end = timeline_end(index, session.queue.len(), folded);
    let seen = player.render.read().clone();
    let aimed = AIM().filter(|&id| session.to_come(id)).unwrap_or(session.queue[index].id);
    let stops: Vec<Stop> = (index..end)
        .map(|row| {
            let track = session.queue[row].clone();
            let mixed = session.mixed(row);
            let group = mixed
                .map(|mixed| mixed.group)
                .or_else(|| session.group_of(track.id).map(|group| group.id))
                .unwrap_or(0);
            Stop {
                row,
                to: session.queue.get(row + 1).map(|next| next.id),
                link: link(&session, row),
                ready: ready(
                    &session,
                    row,
                    seen.as_ref()
                        .filter(|seen| session.streamed(row).is_some_and(|streamed| streamed.render.key == seen.key))
                        .map(|seen| seen.rendered),
                ),
                unfit: session.unfit.contains(&track.id),
                group,
                in_mix: mixed.is_some(),
                track,
            }
        })
        .collect();
    let more = session.queue.len() - end;
    // The clock is read now and every half minute after, with the position
    // it counts from, so that the times shown do not drift from it.
    let mut now = use_signal(|| None::<f64>);
    use_future(move || async move {
        loop {
            now.set(local_seconds().await);
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
    let mut end_at = use_signal(|| Prefs::load().end_at);
    let now = now();
    let times = mix_times(&session, session.position, index..end);
    let ends = now.zip(plan_ends(&session, session.position, end)).map(|(now, seconds)| ends_words(now, seconds, end_at().as_deref()));
    let keep = match keep_op(&session, end) {
        Some(Op::Picks { picks }) => picks,
        _ => Vec::new(),
    };
    let kept = keep.len();
    let steps = rehearsal(&session, index..end);
    let rehearsing = is_rehearsing(use_shared());
    let start_rehearsal = use_rehearse();

    rsx! {
        section { class: "dj-timeline-wrap",
            div { class: "dj-section-head",
                h3 { "Coming up" }
                span { class: "muted ellipsis", "click a gap for what mixes out of the track before it; drag a candidate onto one to put it there" }
                if let Some(ends) = ends {
                    span { class: "dj-ends", title: "when the shown stretch of the plan ends, if it plays out as planned", "{ends}" }
                }
                label { class: "dj-end-at muted", title: "when you want it to end: the timeline says how far over or short it is",
                    "end at "
                    input {
                        r#type: "time",
                        value: end_at().unwrap_or_default(),
                        onchange: move |event| {
                            let value = Some(event.value()).filter(|value| parse_clock(value).is_some());
                            end_at.set(value.clone());
                            prefs::update(|prefs| prefs.end_at = value);
                        },
                    }
                }
                if end > index + 1 {
                    button {
                        class: "link dj-rehearse",
                        disabled: !rehearsing && steps.is_empty(),
                        title: if rehearsing { "stop the rehearsal" } else { "hear the transitions shown, one after the other" },
                        onclick: move |_| start_rehearsal(steps.clone()),
                        if rehearsing { "stop rehearsing" } else { "rehearse" }
                    }
                    button {
                        class: "link dj-keep",
                        disabled: kept == 0,
                        title: if kept == 0 { "none of the gaps shown mixes by a way of the server's to keep" } else { "pick the way each of the server's gaps shown mixes by now, so it stays so" },
                        onclick: move |_| pick_ways(player, keep.clone(), format!("keep {kept} as planned")),
                        "keep {kept} as planned"
                    }
                }
                if session.queue.len() > index + FOLDED + 1 {
                    button {
                        class: "link",
                        title: if folded { "show the next twelve tracks" } else { "show only the next three" },
                        onclick: move |_| *FOLD.write() = !folded,
                        if folded { "show more" } else { "fold" }
                    }
                }
            }
            // One scroller for the timeline and the strip under it, so that
            // each cell stays under its track.
            div { class: "dj-timeline-scroll",
                ol { class: "dj-timeline",
                    for Stop { row, track, to, link, ready, unfit, group, in_mix } in stops {
                        TimelineTrack { key: "{track.id}", row, pinned: session.pins.contains(&track.id), track: track.clone(), playing: row == index, group }
                        TimelineGap {
                            row,
                            from: track.id,
                            to,
                            link,
                            ready,
                            unfit,
                            group,
                            in_mix,
                            planned: planned(&session, row),
                            aimed: aimed == track.id,
                            at: now.zip(times[row - index]).map(|(now, seconds)| clock_at(now, seconds)),
                        }
                    }
                    if more > 0 {
                        li { class: "dj-more muted", if more == 1 { "and 1 more" } else { "and {more} more" } }
                    }
                }
                ShapeStrip { from: index, to: end }
            }
        }
    }
}

/// One track of the timeline, with its replace and drop while it is still
/// to come, and its pin, on hover, filled when pinned, which takes the
/// replace and the drop away. A pinned track, or the one playing, with a pin
/// after it offers to plan the tracks between the two anew, see
/// `mix_edit::fill_between`.
#[component]
fn TimelineTrack(row: usize, track: RemoteTrack, playing: bool, pinned: bool, group: u64) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let class = match (playing, pinned) {
        (true, _) => "dj-track playing",
        (_, true) => "dj-track pinned",
        _ => "dj-track",
    };
    // From a pinned track, or the one playing, to the next pin.
    let fill_to = fill_offer(&player.session(), row);
    rsx! {
        li { class,
            Cover { url: track.image.clone(), class: "dj-track-cover" }
            div { class: "dj-track-text",
                span { class: "title ellipsis", "{track.title}" }
                span { class: "muted ellipsis", "{track.artist}" }
            }
            if let Some(to) = fill_to {
                button {
                    class: "link dj-fill",
                    title: "plan the tracks between this one and the next pin anew, to arrive at the pin",
                    onclick: move |_| {
                        spawn(async move {
                            if let Err(message) = fill_between(player, row, to).await {
                                tell(Some(generator), group, message);
                            }
                        });
                    },
                    "fill to the next pin"
                }
            }
            if playing {
                span { class: "card-label", "now" }
            } else {
                div { class: "dj-track-actions",
                    if !pinned {
                        PickLink { group, spot: Spot::Replace(track.id), label: "replace…", hint: "pick a track to put here in its place" }
                    }
                    PinButton { track: track.clone(), pinned }
                    if !pinned {
                        button {
                            class: "icon-btn",
                            title: "drop it, the track before going on into the one after",
                            onclick: move |_| remove_row(player, generator, row),
                            {icons::close()}
                        }
                    }
                }
            }
        }
    }
}

/// A track's pin, filled when it is pinned: pins it where it is, or unpins
/// it. A click on it is not a click on what it is on.
#[component]
pub fn PinButton(track: RemoteTrack, pinned: bool) -> Element {
    let player = use_context::<Player>();
    rsx! {
        button {
            class: if pinned { "icon-btn pin-btn pinned" } else { "icon-btn pin-btn" },
            title: if pinned { "pinned: an edit never drops or replaces it, and a replan before it arrives at it; click to unpin" } else { "pin it where it is: an edit never drops or replaces it, and a replan before it arrives at it" },
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                toggle_pin(player, &track);
            },
            {icons::pin()}
        }
    }
}

/// The gap after a track of the timeline: how it goes on into the next, the
/// way to hear it, a track to pick for it, and, while a track is dragged,
/// how well that one would go in there. Clicked, the shelf works for it.
#[component]
fn TimelineGap(row: usize, from: i64, to: Option<i64>, link: Option<Link>, ready: Ready, unfit: bool, group: u64, in_mix: bool, planned: Planned, aimed: bool, at: Option<String>) -> Element {
    let (words, kind) = match &link {
        Some(link) => link_words(link),
        None => ("the end of the queue".to_string(), "end"),
    };
    let way = match &link {
        Some(Link::Mixed(Some(way))) => Some(way.clone()),
        _ => None,
    };
    let analyse = match ready {
        Ready::Cut(CutWhy::NotAnalysed(id)) => Some(id),
        _ => None,
    };
    let (dot, dot_title) = match ready {
        Ready::Rendered => (Some("rendered"), "rendered: ready to hear".to_string()),
        Ready::Rendering => (Some("rendering"), "rendering: not ready to hear yet".to_string()),
        Ready::Unknown => (Some("unknown"), "not known from here".to_string()),
        Ready::Cut(why) => (Some("cut"), cut_words(why).to_string()),
        Ready::Plain => (None, String::new()),
    };
    let previewing = use_shared();
    let hearing = way.as_ref().is_some_and(|way| is_heard(previewing, way));
    let mut class = format!("dj-gap {kind}");
    if aimed {
        class.push_str(" aimed");
    }
    if hearing {
        class.push_str(" hearing");
    }
    let choosing = *WAYS_OPEN.read() == Some(from);
    rsx! {
        li {
            class: "{class}",
            title: "click for what mixes best out of the track before this gap",
            onclick: move |_| {
                *AIM.write() = Some(from);
                let open = follow(*WAYS_OPEN.peek(), from);
                *WAYS_OPEN.write() = open;
            },
            span { class: "dj-gap-line" }
            div { class: "dj-gap-body",
                span { class: "dj-gap-words ellipsis",
                    if let Some(dot) = dot {
                        span { class: "dj-gap-dot {dot}", title: "{dot_title}" }
                    }
                    "{words}"
                }
                if let Ready::Cut(why) = ready {
                    span { class: "dj-gap-why muted", "{cut_words(why)}" }
                }
                if let Some(at) = at {
                    span { class: "dj-gap-at muted", title: "when this gap mixes, if the plan plays out", "{at}" }
                }
                if let Some((mark, meaning)) = planned_words(planned) {
                    span { class: "dj-gap-plan plan-{mark}", title: "{meaning}", "{mark}" }
                }
                if says_unfit(ready, unfit) {
                    span { class: "dj-gap-why muted", "{cut_words(CutWhy::PickDoesNotFit)}" }
                }
                if let Some(way) = way.clone() {
                    button {
                        class: if choosing { "mix-next-score {score_class(way.score)} dj-gap-score open" } else { "mix-next-score {score_class(way.score)} dj-gap-score" },
                        title: "how well the two mix, from 0 to 1: click for the other ways to mix them, and how",
                        onclick: move |event: Event<MouseData>| {
                            event.stop_propagation();
                            *AIM.write() = Some(from);
                            let open = if choosing { None } else { Some(from) };
                            *WAYS_OPEN.write() = open;
                        },
                        "{way.score:.2}"
                    }
                }
                div { class: "dj-gap-actions",
                    if let Some(way) = way {
                        Hear { from, way: way.clone() }
                        if !choosing {
                            HearLine { to: way.to }
                        }
                    }
                    if let Some(id) = analyse {
                        AnalyseNow { id }
                    }
                    if kind == "cut" {
                        button {
                            class: if choosing { "link picking" } else { "link" },
                            title: "the ways the two could mix by, to pick one",
                            onclick: move |event: Event<MouseData>| {
                                event.stop_propagation();
                                *AIM.write() = Some(from);
                                let open = if choosing { None } else { Some(from) };
                                *WAYS_OPEN.write() = open;
                            },
                            "mix…"
                        }
                    }
                    PickLink { group, spot: Spot::After(from), label: "insert…", hint: "pick a track to put in this gap" }
                }
            }
            DropGap { at: row + 1, from, to, in_mix }
        }
    }
}

/// Have a track a gap is cut for want of analysed for mixing now. The
/// server lays the queue out again once it is.
#[component]
fn AnalyseNow(id: i64) -> Element {
    let mut busy = use_signal(|| false);
    let mut failed = use_signal(|| None::<String>);
    rsx! {
        button {
            class: "link",
            disabled: busy(),
            title: failed().unwrap_or_else(|| "analyse the track for mixing now, ahead of everything queued".into()),
            onclick: move |event| {
                event.stop_propagation();
                busy.set(true);
                failed.set(None);
                spawn(async move {
                    if let Err(err) = crate::backend::backend().mix_analyse(id).await {
                        failed.set(Some(format!("{err:#}")));
                    }
                    busy.set(false);
                });
            },
            if busy() { "analysing…" } else if failed().is_some() { "analyse failed, retry" } else { "analyse" }
        }
    }
}

#[cfg(test)]
mod tests {

    /// Dioxus starts a keyed component afresh only among a list's children,
    /// which is why the deck, the shelf and the others that hold one
    /// track's hooks are each put in a list of one.
    #[test]
    fn a_keyed_component_starts_afresh_only_in_a_list() {
        use std::sync::atomic::{AtomicI64, Ordering};
        static SHOWN: AtomicI64 = AtomicI64::new(0);
        static ID: GlobalSignal<i64> = Signal::global(|| 1);
        static LISTED: GlobalSignal<bool> = Signal::global(|| false);
        #[component]
        fn Held(id: i64) -> Element {
            let first = use_hook(|| id);
            SHOWN.store(first, Ordering::SeqCst);
            rsx! { "{first}" }
        }
        fn app() -> Element {
            let id = ID();
            if LISTED() {
                rsx! { for id in std::iter::once(id) { Held { key: "{id}", id } } }
            } else {
                rsx! { Held { key: "{id}", id } }
            }
        }
        for listed in [false, true] {
            let mut dom = VirtualDom::new(app);
            dom.in_runtime(|| {
                *ID.write() = 1;
                *LISTED.write() = listed;
            });
            dom.rebuild_in_place();
            dom.in_runtime(|| *ID.write() = 2);
            dom.render_immediate(&mut dioxus::dioxus_core::NoOpMutations);
            let shown = SHOWN.load(Ordering::SeqCst);
            assert_eq!(shown, if listed { 2 } else { 1 }, "listed: {listed}");
        }
    }
    use super::*;
    use crate::api::MixCue;
    use crate::session::{Group, MixSegment};
    use super::super::mix_edit::undo_of;

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, duration: Some(300), ..RemoteTrack::default() }
    }

    /// A mix of 11, 12 and 13, each part 100 seconds long from the swap
    /// into it, its own seconds at the stream's tempo from where it enters.
    fn mix() -> MixSegment {
        let cue = |track_id, enters: f64| MixCue {
            track_id,
            enters,
            leaves: enters + 130.0,
            transition: Some((enters + 100.0, enters + 130.0)),
            swap: Some(enters + 115.0),
            own: Some((enters - 20.0, 1.0)),
        };
        let mut cues = vec![cue(11, 0.0), cue(12, 100.0), cue(13, 200.0)];
        cues[2].transition = None;
        cues[2].swap = None;
        let way = |to| MixWay { to, score: 0.7, ratio: 1.0, key_steps: Some(1), out_at: (120.0, 150.0), ..MixWay::default() };
        MixSegment { key: "k".into(), seconds: 330.0, cues, ways: vec![way(12), way(13)], ..MixSegment::default() }
    }

    #[test]
    fn the_last_planned_track_is_after_the_furthest_planned_gap() {
        // The mix's own ways 11 to 12 and 12 to 13 are planned; a pick of 13
        // to 5 is the furthest.
        let mut session = session();
        session.mixed = true;
        assert_eq!(last_planned(&session), Some(13));
        session.picks = vec![Pick { from: 13, to: 5, way: None }];
        assert_eq!(last_planned(&session), Some(5));
        // A pin is a target too, so is the way into it.
        session.picks.clear();
        session.pins = vec![5];
        assert_eq!(last_planned(&session), Some(5));
        // Played past, a gap no longer counts.
        session.index = 4;
        assert_eq!(last_planned(&session), None);
    }

    #[test]
    fn with_nothing_planned_there_is_nothing_to_render_ahead() {
        let session = Session { queue: (1..5).map(track).collect(), mixed: true, ..Session::default() };
        assert_eq!(last_planned(&session), None);
        assert_eq!(last_planned(&Session::default()), None);
    }

    #[test]
    fn render_ahead_offers_what_the_plan_calls_for() {
        let queue: Vec<RemoteTrack> = (1..6).map(track).collect();
        assert_eq!(ahead(&queue, None, None), Ahead::Nothing);
        assert_eq!(ahead(&queue, Some(3), None), Ahead::Render(3));
        assert_eq!(ahead(&queue, Some(5), Some(3)), Ahead::Extend(5));
        assert_eq!(ahead(&queue, Some(3), Some(3)), Ahead::UpToDate);
        assert_eq!(ahead(&queue, Some(2), Some(3)), Ahead::UpToDate);
        assert_eq!(ahead(&queue, None, Some(3)), Ahead::UpToDate);
    }

    #[test]
    fn render_ahead_says_how_far_it_reaches_in_time() {
        let mut session = session();
        session.queue[4].title = "five".into();
        // The plan to 5 plays out 620 seconds from now, and 13's in 320.
        assert_eq!(reach_words(&session, 10.0, 5).as_deref(), Some("five (10 min)"));
        session.queue[4].duration = Some(3600 * 2);
        assert_eq!(reach_words(&session, 10.0, 5).as_deref(), Some("five (2 h 05 min)"));
        // A length not known on the way: only the track.
        session.queue[0].duration = None;
        session.index = 0;
        assert_eq!(reach_words(&session, 10.0, 5).as_deref(), Some("five"));
        assert_eq!(reach_words(&session, 10.0, 99), None);
    }

    fn session() -> Session {
        Session {
            queue: [1, 11, 12, 13, 5].into_iter().map(track).collect(),
            groups: vec![
                Group { id: 1, kind: GroupKind::Added, tracks: vec![1, 5], continued: false },
                Group { id: 2, kind: GroupKind::Mix(mix()), tracks: vec![11, 12, 13], continued: false },
            ],
            index: 1,
            ..Session::default()
        }
    }

    #[test]
    fn each_gap_says_how_the_track_goes_on() {
        let mut session = session();
        let links: Vec<Option<Link>> = (0..5).map(|row| link(&session, row)).collect();
        assert_eq!(links[0], Some(Link::Whole), "into the mix from a plain track");
        assert!(matches!(&links[1], Some(Link::Mixed(Some(way))) if way.to == 12));
        assert!(matches!(&links[2], Some(Link::Mixed(Some(way))) if way.to == 13));
        assert_eq!(links[3], Some(Link::Whole), "out of the mix's last");
        assert_eq!(links[4], None, "the end of the queue");

        // Mixed, a track the server cuts out of, and one it has not got to.
        session.mixed = true;
        session.cuts = vec![13];
        assert_eq!(link(&session, 3), Some(Link::Cut));
        assert_eq!(link(&session, 0), Some(Link::Waiting));
    }

    #[test]
    fn a_rehearsal_is_the_mixed_gaps_in_order() {
        let mut session = session();
        let got = rehearsal(&session, 0..5);
        let steps: Vec<(i64, i64)> = got.iter().map(|(from, way)| (*from, way.to)).collect();
        assert_eq!(steps, vec![(11, 12), (12, 13)], "the whole gaps and the end are skipped");
        assert_eq!(rehearsal(&session, 2..5).len(), 1, "only the rows asked for");
        assert!(rehearsal(&session, 3..5).is_empty());

        // A gap the server cuts, or has not said of yet, is skipped too.
        session.mixed = true;
        session.cuts = vec![13];
        assert_eq!(rehearsal(&session, 0..5).len(), 2);
        assert!(rehearsal(&session, 3..5).is_empty());
    }

    #[test]
    fn the_transition_in_is_placed_in_the_tracks_own_seconds() {
        let mut session = session();
        // 11 is the stream's first: nothing mixed into it there.
        assert_eq!(outgoing(&session).coming.came, None);
        // 11 mixes into 12 from 100 to 130 of the stream; 12's own second x
        // is the stream's 80 + x, so it came in over its own 20 to 50.
        session.index = 2;
        assert_eq!(outgoing(&session).coming.came, Some((20.0, 50.0)));
        // And 12 into 13 over 13's own 20 to 50 likewise.
        session.index = 3;
        assert_eq!(outgoing(&session).coming.came, Some((20.0, 50.0)));
    }

    #[test]
    fn the_transition_out_is_placed_in_the_tracks_own_seconds() {
        let mut session = session();
        // 11 plays its part from 0 to its swap at 115; it mixes out from
        // 100, which is its own 120, as it entered the stream at its own 20.
        let out = outgoing(&session);
        assert_eq!(out.coming.window, Some((120.0, 150.0)));
        assert_eq!(out.coming.swap, Some(135.0));
        assert_eq!(out.mixes_at, Some(100.0));
        assert_eq!(out.swaps_at, Some(115.0));
        assert_eq!(out.along.and_then(|along| along.own_at(10.0)), Some(30.0));

        // The track's own length is not what ends it: its part does.
        let length = Some(300.0);
        assert_eq!(countdown(&out, 58.2, length, false).as_deref(), Some("mixes out in 0:42"));
        assert_eq!(countdown(&out, 103.0, length, false).as_deref(), Some("mixing · bass swap in 0:12"));
        assert_eq!(countdown(&out, 115.0, length, false), None);

        // The mix's last track goes on into nothing of its stream: its part
        // runs from the swap into it, 215, to the stream's end, 330.
        session.index = 3;
        let out = outgoing(&session);
        assert_eq!((out.coming.window, out.coming.swap), (None, None));
        assert!(out.along.is_some(), "still on the stream");
        assert_eq!(countdown(&out, 10.0, length, false).as_deref(), Some("ends in 1:45"));

        // A plain track has no stream, and ends with itself.
        session.index = 0;
        let out = outgoing(&session);
        assert_eq!(out, Outgoing::default());
        assert_eq!(countdown(&out, 100.0, length, false).as_deref(), Some("ends in 3:20"));
        assert_eq!(countdown(&out, 100.0, length, true).as_deref(), Some("the queue ends in 3:20"));
        assert_eq!(countdown(&out, 100.0, None, false), None, "its length unknown");
    }

    #[test]
    fn a_stream_that_does_not_place_its_tracks_falls_back_on_the_way() {
        let mut session = session();
        if let GroupKind::Mix(mix) = &mut session.groups[1].kind {
            for cue in &mut mix.cues {
                cue.own = None;
            }
        }
        let out = outgoing(&session);
        assert_eq!(out.coming.window, Some((120.0, 150.0)), "the way's own out_at");
        assert_eq!(out.coming.swap, None);
        assert_eq!(out.along.and_then(|along| along.own_at(10.0)), None, "no line");
    }

    #[test]
    fn gaps_mix_at_their_ways_out() {
        // 11 plays 0 to 115 of the stream and is 10 seconds in: it mixes out
        // from 100, in 90. 12 plays 115 to 215, from 105 seconds on, and
        // mixes out from 200, which is 85 into it.
        let session = session();
        assert_eq!(mix_times(&session, 10.0, 1..3), vec![Some(90.0), Some(190.0)]);
        // Only the gaps of the rows asked for.
        assert_eq!(mix_times(&session, 10.0, 2..3), vec![Some(190.0)]);
        assert_eq!(mix_times(&session, 10.0, 0..2), vec![None, Some(90.0)], "a row before the one playing has none");
        // Already mixing out is now.
        assert_eq!(mix_times(&session, 110.0, 1..2), vec![Some(0.0)]);
    }

    #[test]
    fn a_cut_gap_mixes_at_the_tracks_end() {
        let mut session = session();
        session.mixed = true;
        session.cuts = vec![13];
        // 13 plays 215 to 330 of the stream, 115 seconds, starting 205 from
        // now; the last track has no gap after it.
        assert_eq!(mix_times(&session, 10.0, 3..5), vec![Some(320.0), None]);
        // A plain track played whole.
        session.index = 0;
        assert_eq!(mix_times(&session, 50.0, 0..1), vec![Some(250.0)]);
        // A length not known ends the times.
        session.queue[0].duration = None;
        assert_eq!(mix_times(&session, 50.0, 0..2), vec![None, None]);
    }

    #[test]
    fn the_plan_is_over_or_short_of_the_end_at_time() {
        let session = session();
        // The plan ends with the last track, 300 seconds long, 320 from now.
        let ends = plan_ends(&session, 10.0, 5).unwrap();
        assert_eq!(ends, 620.0);
        assert_eq!(plan_ends(&session, 10.0, 2), Some(105.0));
        // Local time 23:30:00.
        let now = 23.0 * 3600.0 + 30.0 * 60.0;
        assert_eq!(clock_at(now, 620.0), "23:40");
        assert_eq!(clock_at(now, 3600.0), "00:30", "on past midnight");
        assert_eq!(ends_words(now, 2880.0, None), "ends 00:18 · 48 min");
        assert_eq!(ends_words(now, 2880.0, Some("00:12")), "ends 00:18 · 48 min · +6 min over");
        assert_eq!(ends_words(now, 2880.0, Some("00:22")), "ends 00:18 · 48 min · 4 min short");
        assert_eq!(against_end_at(now, 2880.0, Some("00:18")).as_deref(), Some("on time"));
        assert_eq!(against_end_at(now, 2880.0, Some("later")), None);
        assert_eq!(against_end_at(now, 2880.0, None), None);
        // An end time just gone is today's, and the plan over it.
        assert_eq!(against_end_at(now, 60.0, Some("23:00")).as_deref(), Some("+31 min over"));
        // Ten in the morning, an end time of eleven at night is tonight's; so is
        // one that went seven hours ago.
        let morning = 10.0 * 3600.0;
        assert_eq!(against_end_at(morning, 2880.0, Some("23:00")).as_deref(), Some("732 min short"));
        assert_eq!(against_end_at(6.0 * 3600.0, 2880.0, Some("23:00")).as_deref(), Some("972 min short"));
    }

    #[test]
    fn a_gap_reads_as_its_link() {
        let way = MixWay { ratio: 1.03, key_steps: Some(0), ..MixWay::default() };
        assert_eq!(link_words(&Link::Mixed(Some(way))), ("-2.9% tempo · same key".to_string(), "mixed"));
        assert_eq!(link_words(&Link::Cut).1, "cut");
        assert_eq!(link_words(&Link::Whole).1, "whole");
    }

    /// A way out at `out` seconds of the playing track's own, scored `score`.
    fn out_at(out: f64, score: f64) -> MixWay {
        MixWay { to: 2, score, out: out as usize, out_at: (out, out + 32.0), ..MixWay::default() }
    }

    #[test]
    fn soonest_takes_the_first_way_out_after_the_lead() {
        let ways = [out_at(200.0, 0.9), out_at(120.0, 0.5), out_at(90.0, 0.95), out_at(120.0, 0.7), out_at(160.0, 0.8)];
        // At 80 with a 20 s lead, 90 is too close: the first at 100 or after,
        // the better of the two at 120.
        assert_eq!(soonest(&ways, 80.0, 20.0, None), Ok(out_at(120.0, 0.7)));
        assert_eq!(soonest(&ways, 70.0, 20.0, None), Ok(out_at(90.0, 0.95)), "exactly the lead away");
        // Sooner than the way the gap mixes by now.
        assert_eq!(soonest(&ways, 80.0, 20.0, Some(&out_at(200.0, 0.9))), Ok(out_at(120.0, 0.7)));
    }

    #[test]
    fn soonest_refuses_when_nothing_is_far_enough() {
        let ways = [out_at(90.0, 0.9), out_at(110.0, 0.8)];
        assert_eq!(soonest(&ways, 100.0, 20.0, None), Err(NotNow::NothingSoon));
        assert_eq!(soonest(&[], 0.0, 20.0, None), Err(NotNow::NothingSoon));
        // The way it mixes by now comes before anything that could render.
        assert_eq!(soonest(&ways, 100.0, 20.0, Some(&out_at(115.0, 0.5))), Err(NotNow::Earlier));
    }

    #[test]
    fn soonest_refuses_while_mixing() {
        let ways = [out_at(200.0, 0.9)];
        assert_eq!(soonest(&ways, 130.0, 20.0, Some(&out_at(120.0, 0.5))), Err(NotNow::Mixing));
        assert_eq!(soonest(&ways, 120.0, 20.0, Some(&out_at(120.0, 0.5))), Err(NotNow::Mixing), "just started");
    }

    #[test]
    fn soonest_refuses_a_way_later_than_the_current() {
        let ways = [out_at(150.0, 0.9), out_at(200.0, 0.8)];
        assert_eq!(soonest(&ways, 100.0, 20.0, Some(&out_at(140.0, 0.5))), Err(NotNow::Earlier));
        assert_eq!(soonest(&ways, 100.0, 20.0, Some(&out_at(150.0, 0.5))), Err(NotNow::Earlier), "no sooner than it");
    }

    #[test]
    fn each_refusal_says_why() {
        assert_eq!(NotNow::Mixing.to_string(), "already mixing");
        assert_eq!(NotNow::NothingSoon.to_string(), "nothing to mix into soon enough");
        assert_eq!(NotNow::NoNext.to_string(), "nothing after this track");
        assert_eq!(NotNow::Earlier.to_string(), "it mixes out sooner already");
        assert_eq!(NotNow::Unplaced.to_string(), "the stream does not say where in this track it is");
        assert_eq!(NotNow::Plain.to_string(), "playing on its own: mixing starts from the next track");
    }

    #[test]
    fn mix_now_goes_from_where_the_track_playing_has_got_to() {
        let mut session = session();
        session.position = 50.0;
        let from = mix_now_from(&session).unwrap().unwrap();
        assert_eq!((from.row, from.from, from.to), (1, 11, 12));
        assert_eq!(from.position, 70.0, "in 11's own seconds, not the stream's");
        assert_eq!(from.current.map(|way| way.to), Some(12));

        session.position = 105.0;
        assert_eq!(mix_now_from(&session), Err(NotNow::Mixing), "its way out is being heard");

        // A stream that does not place its tracks: the stream's seconds are
        // not the track's, so nothing is chosen by them.
        session.position = 50.0;
        if let GroupKind::Mix(mix) = &mut session.groups[1].kind {
            mix.cues[0].own = None;
        }
        assert_eq!(mix_now_from(&session), Err(NotNow::Unplaced));

        session.index = 4;
        session.position = 10.0;
        assert_eq!(mix_now_from(&session), Err(NotNow::NoNext));

        // Played whole, the queue not mixed, there is nothing to choose;
        // played plainly in a mixed queue, mixing starts from the next track,
        // which the mixer lays out from, so nothing is chosen here either.
        session.index = 0;
        assert_eq!(mix_now_from(&session), Ok(None));
        session.mixed = true;
        assert_eq!(mix_now_from(&session), Err(NotNow::Plain));
        session.cuts = vec![1];
        assert_eq!(mix_now_from(&session), Err(NotNow::Plain), "cut into the next");
    }

    #[test]
    fn a_gap_is_rendered_once_the_stream_passes_its_way() {
        let session = session();
        // 11's way into 12 ends at 130 of the stream.
        assert_eq!(ready(&session, 1, Some(130.0)), Ready::Rendered);
        assert_eq!(ready(&session, 1, Some(500.0)), Ready::Rendered);
    }

    #[test]
    fn a_gap_short_of_it_is_rendering() {
        let session = session();
        assert_eq!(ready(&session, 1, Some(129.0)), Ready::Rendering);
        assert_eq!(ready(&session, 0, Some(500.0)), Ready::Plain, "played whole");
        assert_eq!(ready(&session, 4, None), Ready::Plain, "the end of the queue");
    }

    #[test]
    fn a_gap_on_a_stream_not_followed_is_not_known() {
        // Viewed from a device that is not following the stream: no render
        // status is held, so neither rendered nor rendering is claimed.
        let session = session();
        assert_eq!(ready(&session, 1, None), Ready::Unknown);
        assert_eq!(ready(&session, 2, None), Ready::Unknown);
    }

    #[test]
    fn a_waiting_gap_is_plain_and_an_unfit_pick_is_said_once() {
        let mut session = session();
        session.mixed = true;
        assert_eq!(ready(&session, 0, None), Ready::Plain, "the server has not said yet");
        assert!(says_unfit(Ready::Rendered, true));
        assert!(says_unfit(Ready::Cut(CutWhy::Tempo), true));
        assert!(!says_unfit(Ready::Cut(CutWhy::PickDoesNotFit), true), "already the reason");
        assert!(!says_unfit(Ready::Rendered, false));
    }

    #[test]
    fn a_cut_gap_says_why() {
        let mut session = session();
        session.mixed = true;
        session.cuts = vec![13];
        assert_eq!(ready(&session, 3, None), Ready::Cut(CutWhy::Unknown), "the server did not say");
        session.cut_why = vec![(13, CutWhy::NotAnalysed(5))];
        assert_eq!(ready(&session, 3, None), Ready::Cut(CutWhy::NotAnalysed(5)));
        for (why, words) in [
            (CutWhy::NotAnalysed(5), "not analysed for mixing"),
            (CutWhy::Tempo, "tempo too far"),
            (CutWhy::NoPhrases, "no phrases go together"),
            (CutWhy::RunFull, "run too long"),
            (CutWhy::Picked, "cut here by you"),
            (CutWhy::PickDoesNotFit, "your pick does not fit here"),
        ] {
            assert_eq!(cut_words(why), words);
        }
    }

    /// A mixed queue playing 1, then the mix of 11, 12 and 13, which the
    /// server cuts out of, a run of the mixed queue over 5, 6 and 7, a cut
    /// the listener picked from 7 into 8, 8 and 9 pinned, and 10 last.
    fn planned_session() -> Session {
        let cue = |track_id, enters: f64| MixCue { track_id, enters, leaves: enters + 130.0, transition: None, swap: None, own: None };
        let way = |to| MixWay { to, score: 0.7, ..MixWay::default() };
        let run = MixSegment {
            key: "run".into(),
            seconds: 330.0,
            cues: vec![cue(5, 0.0), cue(6, 100.0), cue(7, 200.0)],
            ways: vec![way(6), way(7)],
            ..MixSegment::default()
        };
        let mut session = session();
        session.queue = [1, 11, 12, 13, 5, 6, 7, 8, 9, 10].into_iter().map(track).collect();
        session.groups[0].tracks = vec![1, 5, 6, 7, 8, 9, 10];
        session.index = 0;
        session.mixed = true;
        session.mixing = vec![run];
        session.cuts = vec![13, 7];
        session.picks = vec![Pick { from: 7, to: 8, way: None }];
        session.pins = vec![8, 9];
        session
    }

    #[test]
    fn gaps_say_whose_plan_they_are() {
        let mut session = planned_session();
        let marks: Vec<Planned> = (0..10).map(|row| planned(&session, row)).collect();
        assert_eq!(
            marks,
            [
                Planned::Server,
                Planned::Mix,
                Planned::Mix,
                Planned::Server,
                Planned::Server,
                Planned::Server,
                Planned::Yours,
                Planned::Pinned,
                Planned::Server,
                Planned::None,
            ],
            "waiting on the server, the mix's own two, the server's cut and its run, a pick, into a pin, and the end"
        );
        // Into a pin only: a gap between two far-apart pins is the server's.
        session.pins = vec![1, 9];
        assert_eq!(planned(&session, 4), Planned::Server);
        assert_eq!(planned(&session, 7), Planned::Pinned);
        // A mix's own way into a pin stays its mix's.
        session.pins = vec![12];
        assert_eq!(planned(&session, 1), Planned::Mix);
        // A pick in the mix is the listener's, and into a pin too.
        session.picks.push(Pick { from: 11, to: 12, way: None });
        session.picks.push(Pick { from: 8, to: 9, way: None });
        assert_eq!(planned(&session, 1), Planned::Yours);
        assert_eq!(planned(&session, 7), Planned::Yours);
        // Not mixed, the queue's gaps are no one's plan; the mix's still are.
        session.mixed = false;
        session.mixing.clear();
        session.picks.clear();
        assert_eq!(planned(&session, 0), Planned::None);
        assert_eq!(planned(&session, 4), Planned::None);
        assert_eq!(planned(&session, 2), Planned::Mix);
    }

    #[test]
    fn keeping_as_planned_picks_every_server_gap_shown() {
        let session = planned_session();
        let way = |to| Some(MixWay { to, score: 0.7, ..MixWay::default() });
        let all = Op::Picks { picks: vec![Pick { from: 5, to: 6, way: way(6) }, Pick { from: 6, to: 7, way: way(7) }] };
        assert_eq!(keep_op(&session, 10), Some(all.clone()), "the ways the run mixes by, not a cut or a gap still waiting");
        assert_eq!(keep_op(&session, 5), Some(Op::Picks { picks: vec![Pick { from: 5, to: 6, way: way(6) }] }), "only what is shown");
        assert_eq!(keep_op(&session, 4), None, "nothing of the server's mixed shown");

        // A way into a pin is still the server's, and kept too.
        let mut into_pin = session.clone();
        into_pin.pins.push(6);
        assert_eq!(planned(&into_pin, 4), Planned::Pinned);
        assert_eq!(keep_op(&into_pin, 10), Some(all.clone()));

        // Undone, the gaps go back to the server's choice.
        let undo = undo_of(&session, &all, "keep 2 as planned".into()).unwrap();
        assert_eq!(undo.ops, vec![Op::Unpicks { pairs: vec![(5, 6), (6, 7)] }]);

        // Once kept, they are the listener's, and nothing is left to keep.
        let mut kept = session.clone();
        kept.apply(all, kept.queue_version, 0).unwrap();
        assert_eq!(planned(&kept, 4), Planned::Yours);
        assert_eq!(keep_op(&kept, 10), None);
    }

    #[test]
    fn the_chooser_moves_on_to_the_next_unplanned_gap() {
        let session = planned_session();
        assert_eq!(next_unplanned(&session, 0, 10), Some(3), "past the mix's own ways, to the server's cut");
        assert_eq!(next_unplanned(&session, 3, 10), Some(4));
        assert_eq!(next_unplanned(&session, 4, 10), Some(5));
        assert_eq!(next_unplanned(&session, 3, 5), Some(4), "within what is shown");
        // A way into a pin is the server's still, to plan.
        let mut into_pin = session.clone();
        into_pin.pins.push(13);
        assert_eq!(next_unplanned(&into_pin, 2, 10), Some(3));
    }

    #[test]
    fn with_nothing_left_unplanned_the_chooser_closes() {
        let session = planned_session();
        // After 6 into 7: a pick, a pinned gap, a gap still waiting on the
        // server, and the end. Nothing to choose a way for, and it does not
        // go back round to the first.
        assert_eq!(next_unplanned(&session, 5, 10), None);
        assert_eq!(next_unplanned(&session, 4, 5), None, "the last gap shown");
        assert_eq!(next_unplanned(&session, 9, 10), None);
    }

    #[test]
    fn the_timeline_shows_twelve_or_three_folded() {
        assert_eq!(timeline_end(2, 40, false), 15, "the playing one and twelve after");
        assert_eq!(timeline_end(2, 40, true), 6, "the playing one and three after");
        assert_eq!(timeline_end(2, 5, false), 5, "the queue ends first");
        assert_eq!(timeline_end(0, 3, true), 3);
    }
}
