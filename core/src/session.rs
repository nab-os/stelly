//! The play session one person's devices share: one queue, one position, and
//! which device the sound comes out of. The server keeps one per user.
//!
//! The server holds the real one and applies each device's `Op` to it. The
//! app applies the same op to its own copy first, so a tap shows at once and
//! the server's broadcast confirms it a moment later. Both run this code, so
//! the two agree unless another device got there first, and then the server's
//! copy wins.
//!
//! Against a server older than this, the app keeps its copy to itself and is
//! its own output, which is how playback worked before there was a session.

use crate::api::{MixCue, MixWay, Recipe};
use crate::catalogue::{RemoteAlbum, RemoteTrack, TrackIdentity};
use crate::mix_edit::first_change;
use crate::mixing::{CutWhy, OK_FROM, UNKNOWN_LENGTH};
use crate::sets::{Curve, SetDoc, Slot};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

mod rehearse;
pub use rehearse::{HeardOut, Passage, Rehearsal};

/// A connected device, named as it was paired, which is what the output
/// picker lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Output {
    pub device_id: i64,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Bumped by every change, so a copy can tell whether another is newer.
    pub version: u64,
    /// Bumped only when the queue's contents or order change. Ops that name a
    /// row by its index are checked against this, so a drag made against an
    /// order that has since changed is refused rather than moving the wrong
    /// row.
    pub queue_version: u64,
    pub queue: Vec<RemoteTrack>,
    /// Tracks the listener set aside to play at some point, at most
    /// `CRATE_KEPT`, the latest last. A track the queue holds, on any row,
    /// is not put in: the queue holds each track once, so it could never be
    /// placed. One in it leaves once it is queued or playing; a new queue
    /// may leave it on a played row. After the queue, as it holds text.
    /// Absent from servers older than it.
    #[serde(default, rename = "crate", skip_serializing_if = "Vec::is_empty")]
    pub crate_tracks: Vec<RemoteTrack>,
    /// The track a mixed queue is laid out and rendered as far as, past the
    /// usual ten minutes when it is further, see `Op::PlanUntil`. Forgotten
    /// once it is played past or leaves the queue. Absent from servers older
    /// than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_until: Option<i64>,
    pub index: usize,
    pub playing: bool,
    /// Seconds into the current track, as of when this copy was taken.
    pub position: f64,
    /// Bumped when the track or the position is set on purpose: a jump, a
    /// seek, a new queue, a change of output. The output follows it. What the
    /// output reports about itself never bumps it, so it does not chase its
    /// own echo.
    pub cue: u64,
    /// The device the sound comes out of, if any.
    pub output: Option<i64>,
    /// Devices connected right now, the ones the output picker offers.
    pub devices: Vec<Output>,
    /// The output's volume, 0.0 to 1.0, so any device can show and turn it.
    /// `None` until the output has said what it is, which it does on taking
    /// over, since each device keeps its own level. Absent from servers older
    /// than it.
    #[serde(default)]
    pub volume: Option<f64>,
    /// The queue keeps itself going: when what is queued nearly runs out,
    /// the server adds more in the mode of the last list or mix, see
    /// `wants_more`.
    /// Absent from servers older than it.
    #[serde(default)]
    pub endless: bool,
    /// Endless only for the station playing, which goes on until stopped:
    /// another list loaded, or the station taken out, it is off again.
    /// Turned on or off by hand, it stays as it was put.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lent: bool,
    /// Runs of the queue that came in together and are shown, moved and
    /// dropped as one: an album, a generated list. After the queue, as
    /// everything added since: the server cuts the session's JSON at the
    /// queue, and only fields without text may come before it. Absent from
    /// servers older than it.
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Every two neighbours of the queue are mixed into each other, not only
    /// those of a mix segment: the server keeps the next stretch of the queue
    /// mixed, see `mixing`, and where two do not mix the first plays to its
    /// end and the next starts without a gap. Absent from servers older than
    /// it.
    #[serde(default)]
    pub mixed: bool,
    /// How tracks are cut into each other while `mixed` is on. In the
    /// session rather than each device's settings because the server renders
    /// the mix, so every device hears the same one.
    #[serde(default)]
    pub cut: Cut,
    /// The server's own, while `mixed` is on: the runs of neighbours it has
    /// mixed, each rendered as one stream the way a mix segment is. Laid over
    /// the rows rather than grouping them, see `Session::streamed`: a row
    /// moved out of a run's order plays as it would without it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mixing: Vec<MixRun>,
    /// The server's own, while `mixed` is on: the tracks it has looked at
    /// that do not mix into the row after them, which are cut into it
    /// instead. With `mixing`, what the queue marks between its rows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<i64>,
    /// The server's own, while `mixed` is on: why each track of `cuts` is
    /// cut, where it says.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cut_why: Vec<(i64, CutWhy)>,
    /// The server's own, while `mixed` is on: the tracks whose way picked
    /// into the row after them does not fit the run they are in, so is set
    /// aside, see `Session::picks`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfit: Vec<i64>,
    /// The server's own, while `mixed` is on: the `queue_version` the
    /// mixer's layout, `mixing`, `cuts` and `cut_why`, was laid out for. An
    /// edit since leaves them saying how the old queue joined until the
    /// mixer lays it out again. `0` when nothing is laid out.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub laid_for: u64,
    /// The ways the listener picked between two tracks of a mixed queue, at
    /// most one for each two, kept while both are queued however far apart
    /// they are moved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picks: Vec<Pick>,
    /// The tracks the listener pinned where they are, which the app's edits
    /// leave in place. Only tracks the queue holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<i64>,
    /// The tracks a device put in by hand, a `Place` or a single track
    /// played next or appended, which the server's keepers leave alone, see
    /// `Session::is_locked`. Only tracks the queue holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locked: Vec<i64>,
    /// Auto is on: the server replaces an unlocked track whose way in is
    /// risky, and keeps the queue endless. Set by `Op::Auto`, which sets
    /// `endless` with it. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    /// Which way the server steers the energy of what is unlocked ahead, if
    /// it does. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer: Option<Steer>,
    /// The track id of the last row steered so far, which a steering after
    /// it goes on from. Cleared whenever `steer` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steered_to: Option<i64>,
    /// The last edits that can be undone, the latest last, at most
    /// `UNDO_KEPT` of them. The server's own: never sent, as every device
    /// needs only `undo_top` and `undo_len`, and never read, so a device's
    /// copy holds only the edits it made since the server's last word.
    #[serde(skip)]
    pub undo: Vec<Undo>,
    /// The label of the edit on top of `undo`, what an undo would undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_top: Option<String>,
    /// How many edits `undo` holds.
    #[serde(default, skip_serializing_if = "is_zero_len")]
    pub undo_len: usize,
    /// What the last op, when it was an `Op::Undo`, came to: what it undid,
    /// or why it could not. Cleared by the next op applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undone: Option<String>,
    /// The session's `version` when the last undo was asked for, so that the
    /// same word twice in a row still reads as two undos.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub undone_at: u64,
    /// The saved set started in Live, see `Op::StartSet`: a copy of what it
    /// was when started, which later edits of the saved one leave as it is.
    /// Kept once it has ended, for *Keep as played*, until another queue
    /// is loaded. After the queue, as it holds text. Absent from servers
    /// older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<Playing>,
    /// What was put on, as whoever did called it, see `Session::what_plays`.
    /// None when they did not say. After the queue, as it holds text. Absent
    /// from servers older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<What>,
    /// The tracks put next by hand, the one playing and those to come: the
    /// run of them right after it plays before the rest of what was put on,
    /// see `Session::by_hand`. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<i64>,
    /// The parts of the queue's tracks that are heard, of those not heard
    /// whole: a dig's. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
    /// The name of what a dig took the place of, which `Op::Back` puts back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_to: Option<String>,
    /// That itself, as it was. Never sent: a device's copy has only what it
    /// saw go, and is told the rest by what `Op::Back` makes of the server's.
    #[serde(skip)]
    pub back: Option<Box<Session>>,
    /// What is rehearsed, while that plays. After the queue, as it holds
    /// lists. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rehearsal: Option<Rehearsal>,
    /// The room this is the session of; none for a person's own. After the
    /// queue, as it holds text. Absent from servers older than rooms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<InRoom>,
    /// What keeps the output from playing as it should, as it last said:
    /// for the screens of the others too. Absent from servers and outputs
    /// older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<Trouble>,
    /// The server's own: the output of a night is out of reach, see
    /// `Session::out_of_reach`. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away: Option<Away>,
    /// The server's own: a night is paused as its output was back only long
    /// after, away since then, in Unix seconds. Until it plays again. Absent
    /// from servers older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away_since: Option<i64>,
    /// The last command taken of each device, so that one knows whether a
    /// session it is sent is from before what it did since. Absent from
    /// servers older than it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reached: Vec<Reached>,
    /// What others asked of what plays that the output has not taken yet,
    /// each with the `version` it made. The server's own, never sent: an
    /// output that was cut off says where it is, and these are done from
    /// there, see `Op::Resume`.
    #[serde(skip)]
    pub unheard: Vec<(u64, Asked)>,
    /// The device that last put something on, or emptied the queue, since the
    /// server started: no other's from before then takes its place, see
    /// `Op::Resume`. The server's own, never sent.
    #[serde(skip)]
    pub chosen: Option<i64>,
}

/// The part of a track that is heard, in its own seconds, and why it is
/// suggested, in words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub track: i64,
    pub from: f64,
    pub until: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

impl Part {
    pub fn length(&self) -> f64 {
        self.until - self.from
    }
}

/// The one thing that plays: what it is, and its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct What {
    pub name: String,
    pub kind: Kind,
}

/// What kind of thing plays, and where it came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Kind {
    Album { id: String },
    Playlist { id: i64 },
    /// The person's liked tracks.
    Likes,
    /// One track, by itself.
    Track,
    Artist { id: i64 },
    /// Goes on by itself, near its end the server adds more.
    Radio,
    /// The best part of one track after the other, going on as a radio does.
    Dig,
    /// A mix played as one stream.
    Mix,
    /// A set, played for good.
    Night { set: i64 },
    /// A set heard before its night, or two tracks going into each other.
    Rehearsal {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<i64>,
    },
    /// Tracks out of any other list, or a kind this build does not know.
    #[serde(other)]
    List,
}

impl What {
    pub fn new(kind: Kind, name: impl Into<String>) -> Self {
        What { name: name.into(), kind }
    }

    /// `track` by itself.
    pub fn track(track: &RemoteTrack) -> Self {
        What::new(Kind::Track, track.title.clone())
    }

    /// What `kind` made, by the titles `title` knows.
    pub fn made(kind: &GroupKind, title: impl Fn(i64) -> Option<String>) -> Option<Self> {
        Some(match kind {
            GroupKind::Album { album_id, title, .. } => What::new(Kind::Album { id: album_id.clone() }, title.clone()),
            GroupKind::Generated { recipe } => What::new(if matches!(recipe, Recipe::Path { .. }) { Kind::List } else { Kind::Radio }, recipe.name(title)),
            GroupKind::Mix(mix) if mix.from.is_empty() => What::new(Kind::Mix, "Mix"),
            GroupKind::Mix(mix) => What::new(Kind::Mix, format!("Mix from {}", mix.from)),
            GroupKind::Added | GroupKind::Other => return None,
        })
    }

    pub fn goes_on(&self) -> bool {
        matches!(self.kind, Kind::Radio | Kind::Dig)
    }
}

/// What the output has to say of the sound, when it is not simply playing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Trouble {
    /// No sound comes out while the queue should play: the output keeps
    /// trying, and the position holds still until it does.
    Silent,
    /// The tracks of these titles could not play, and the queue went on past
    /// them.
    Skipped { titles: Vec<String> },
    /// No track left in the queue can play, so it stopped.
    NothingPlays,
    /// What is rehearsed is not rendered yet where it is: the position holds
    /// still until it is.
    Rendering,
    /// A rehearsal's tracks play as they are, their mix not being rendered
    /// yet, or never to be when it `failed`.
    Unmixed {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        failed: bool,
    },
    /// It paused by itself: this device slept since then, Unix seconds, and
    /// nothing is to sound when it wakes. Not known to apps older than it.
    Slept { since: i64 },
    #[serde(other)]
    Other,
}

impl Trouble {
    /// Nothing comes out while it lasts, though it should.
    pub fn holds_still(&self) -> bool {
        matches!(self, Trouble::Silent | Trouble::Rendering)
    }
}

/// The device a night plays on, when nothing is known of it any more: what it
/// played last may still sound there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Away {
    /// As it was paired, empty when that is not known.
    pub name: String,
    /// It is connected and says nothing, though it should: asleep, or stuck.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// It was paused when it went, and nobody pressed play since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

/// What a room's session says of the room. The server's own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InRoom {
    pub id: i64,
    pub name: String,
    /// The devices that make its sound, connected or not. No other ever is
    /// its output.
    pub speakers: Vec<i64>,
    /// Who started the list or the set playing, by user id: what Stelly adds
    /// is on their behalf, and while a set plays it is theirs to run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<i64>,
    /// Who put each track in, by track and user id: the queue's and the
    /// crate's. A track nobody is known to have added is not here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<(i64, i64)>,
    /// The names of the people in `host` and `added`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<(i64, String)>,
}

impl InRoom {
    pub fn name_of(&self, user: i64) -> Option<&str> {
        self.people.iter().find(|(id, _)| *id == user).map(|(_, name)| name.as_str())
    }

    /// Who put `track` in.
    pub fn adder(&self, track: i64) -> Option<&str> {
        let (_, user) = self.added.iter().find(|(id, _)| *id == track)?;
        self.name_of(*user)
    }
}

/// What a device may do with the session it follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum May {
    /// Everything: always, with one's own.
    #[default]
    All,
    /// Request tracks, while someone else's set plays in a room.
    Request,
}

/// A saved set as started in Live: which one, its slot and curve, and the
/// revision it was at, as they were when it started; then what of it has
/// played, and whether it has ended.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playing {
    pub id: i64,
    pub name: String,
    pub slot: Option<Slot>,
    pub curve: Option<Curve>,
    pub revision: u64,
    /// The track of the set's last row, whose end is the set's: the one
    /// that took its row when a swap took it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<i64>,
    /// The tracks that have played since the set started, in order, each
    /// once: every track that was the one playing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub played: Vec<i64>,
    /// The tracks put in by hand since it started: requests. Absent from
    /// servers older than it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<i64>,
    /// Its last row ended, or it was stopped, see `Op::EndSet`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// The track it is to end after, see `Op::EndNight`. This and what follows
    /// are absent from servers older than them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closing: Option<i64>,
    /// How long a track of it is heard, on average, as it was prepared: what
    /// one not mixed again yet counts for once it is steered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<f64>,
    /// What played of it, kept as a set by the server once it ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<KeptAs>,
}

/// The set the server kept what played of another as.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeptAs {
    pub id: i64,
    pub name: String,
}

/// When a night ends, see `Op::EndNight`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ends {
    /// The music stops.
    Now,
    /// The music stops once the track playing has.
    AfterThis,
    /// Not yet after all: it goes on as planned.
    AsPlanned,
}

impl Playing {
    /// The set as started from `doc`.
    pub fn of(doc: &SetDoc) -> Self {
        Playing {
            id: doc.id,
            name: doc.name.clone(),
            slot: doc.slot.clone(),
            curve: doc.curve.clone(),
            revision: doc.revision,
            ..Playing::default()
        }
    }

    /// Whether the saved set, at revision `saved`, was edited since it was
    /// started.
    pub fn edited_since(&self, saved: u64) -> bool {
        saved > self.revision
    }
}

/// One piece of a set as *Start set* loads it, see `sets::render_runs`: its
/// rows, and the mix segment that streams them, or none for a piece of one
/// track, which plays as a plain row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetPiece {
    pub tracks: Vec<RemoteTrack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<GroupKind>,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn is_zero_len(value: &usize) -> bool {
    *value == 0
}

/// How many tracks the crate keeps, the oldest dropped for a new one.
pub const CRATE_KEPT: usize = 50;

/// How many edits the session keeps to undo.
pub const UNDO_KEPT: usize = 10;

/// How many seconds ahead of the position the queue is locked, see
/// `Session::lock_row`.
pub const LOCK_AHEAD: f64 = 600.0;

/// How many seconds ahead of the position Auto and Steer look.
pub const STEER_AHEAD: f64 = 1200.0;

/// The way the listener picked from track `from` into track `to` in a
/// mixed queue, or a cut between them when there is none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub from: i64,
    pub to: i64,
    #[serde(default)]
    pub way: Option<MixWay>,
}

/// How to undo one edit: the ops that put back what it changed, applied in
/// order, and the track each row the edit left must still hold for them to
/// mean what they meant, by row and track id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Undo {
    pub label: String,
    pub ops: Vec<Op>,
    #[serde(default)]
    pub expect: Vec<(usize, i64)>,
    /// What the edit did to `Session::next` and to `Playing::asked`, which
    /// its ops alone would not give back. The session's own, never sent.
    #[serde(skip)]
    pub marks: [Marks; 2],
}

/// The tracks an edit marked as put in by hand, and those it unmarked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Marks {
    marked: Vec<i64>,
    unmarked: Vec<i64>,
}

impl Marks {
    fn between(before: &[i64], after: &[i64]) -> Self {
        let but = |all: &[i64], without: &[i64]| all.iter().copied().filter(|track| !without.contains(track)).collect();
        Marks { marked: but(after, before), unmarked: but(before, after) }
    }

    /// `now` as it was before the edit.
    fn undone(&self, mut now: Vec<i64>) -> Vec<i64> {
        now.retain(|track| !self.marked.contains(track));
        now.extend(&self.unmarked);
        now
    }
}

/// Which way the energy of the queue is steered, see `Session::steer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Steer {
    Calmer,
    Hold,
    More,
}

/// How a mixed queue cuts its tracks into each other, see `Session::mixed`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cut {
    /// Tracks played nearly whole: only from a track's last phrases into the
    /// next one's first.
    Whole,
    /// As a DJ does, and as a mix segment is planned: from the best way out
    /// of a track to the best way into the next, wherever those are, so each
    /// track plays in part. A style this build does not know reads as this.
    #[default]
    #[serde(other)]
    Dj,
}

/// A run of the queue's neighbours the server mixed into one stream while
/// the queue is mixed: rendered as a mix segment's plan is, and played the
/// same way, its `from` and `like` left empty.
pub type MixRun = MixSegment;

/// Tracks of the queue that belong together. Rows can be dragged in and out
/// of one, so its tracks need not be a single run; the queue holds a track
/// once, so its id is enough to say which row is a member.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// Unique for as long as the session lives: the session's version when
    /// the group was made.
    pub id: u64,
    pub kind: GroupKind,
    /// The members still in the queue, in no particular order: the queue's
    /// is theirs.
    pub tracks: Vec<i64>,
    /// Added by the server to keep an endless queue going, rather than asked
    /// for. Absent from servers older than it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continued: bool,
}

/// One run of a group's rows in the queue, see `Session::segments`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Segment {
    pub group: u64,
    /// The rows of the queue it covers.
    pub rows: std::ops::Range<usize>,
    /// The group's tracks in all, played or not.
    pub total: usize,
    /// How many of them are behind the current track.
    pub played: usize,
    /// The current track is one of them.
    pub playing: bool,
    /// Seconds still to play of the group, as far as durations are known.
    pub seconds_left: f64,
    /// Every track still to play has a known duration, so `seconds_left`
    /// is the whole of it.
    pub timed: bool,
    /// How long the current track plays for, when it is one of them and
    /// that is known: its part of the stream in a mix, see `Session::length`.
    pub length: Option<f64>,
}

/// What brought a group in, which is what its header says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum GroupKind {
    Album {
        album_id: String,
        title: String,
        artist: String,
        #[serde(default)]
        image: Option<String>,
    },
    /// What generating made, from `recipe`, which a reroll runs again.
    Generated { recipe: Recipe },
    /// A DJ mix the server renders as one stream, see `MixSegment`.
    Mix(MixSegment),
    /// Tracks queued one by one, a play next or an add to queue, or a queue
    /// loaded from a plain list: every track is in a segment, and these are
    /// the ones nothing else made.
    Added,
    /// A kind this build does not know, from a newer app or server. Read as
    /// a plain segment rather than failing the whole session, which is what
    /// every new kind did to the apps from before it.
    #[serde(other)]
    Other,
}

impl GroupKind {
    pub fn is_station(&self) -> bool {
        matches!(self, GroupKind::Generated { recipe: Recipe::Station { .. } })
    }
}

/// How many tracks may be left after the current one before an endless
/// queue gets more: enough that a slow generate never runs it dry.
pub const ENDLESS_AHEAD: usize = 3;

/// How many tracks may be left before an endless queue that ends with a mix
/// joins more onto it: more than `ENDLESS_AHEAD`, since the joined mix is a
/// new render, which has to get from its first track to where the old one is
/// playing before it can take over. A track of a mix plays for three or four
/// minutes, so this leaves a quarter of an hour or so.
pub const MIX_AHEAD: usize = 5;

/// How many tracks a mix may hold for more to be joined onto it. Past that a
/// new mix starts after it instead, with a cut where the two streams meet:
/// the joined mix is rendered again from its first track, so the longer it
/// is the longer it takes to catch up, and this keeps that well inside the
/// `MIX_AHEAD` tracks left, and a mix well under what the server renders.
pub const MIX_JOINED_UP_TO: usize = 60;

impl Recipe {
    /// What a list it made is called, by the titles `title` knows.
    pub fn name(&self, title: impl Fn(i64) -> Option<String>) -> String {
        let radio = |from: Option<String>| match from {
            Some(from) if from.to_lowercase().ends_with("radio") => from,
            Some(from) if !from.is_empty() => format!("{from} radio"),
            _ => "Radio".to_string(),
        };
        match self {
            Recipe::Radio { seed } | Recipe::Neighbours { seed } | Recipe::Steer { seed, .. } => radio(title(*seed)),
            Recipe::Station { name, .. } | Recipe::Artist { name, .. } => radio(Some(name.clone())),
            Recipe::Favourites { .. } => "Favourites radio".into(),
            Recipe::Mood { phrase } | Recipe::Drift { phrase, .. } => radio(Some(phrase.clone())),
            Recipe::Excursion { .. } => "Somewhere new".into(),
            Recipe::Wave { .. } => "Wave".into(),
            Recipe::Path { a, b, .. } => match (title(*a), title(*b)) {
                (Some(a), Some(b)) => format!("{a} to {b}"),
                _ => "Path".into(),
            },
            Recipe::Source { source, name } => source.name(name, title),
            Recipe::Other => "Radio".into(),
        }
    }

    /// What carries a list made by this recipe on from `last`, its last
    /// track: more of the same from there, or radio for a path, which has no
    /// destination left. Favourites go on as favourites from it, and an
    /// artist radio as that artist's.
    pub fn carried_on(&self, last: i64) -> Recipe {
        match self {
            Recipe::Drift { phrase, .. } => Recipe::Drift { seed: last, phrase: phrase.clone() },
            Recipe::Mood { phrase } => Recipe::Mood { phrase: phrase.clone() },
            Recipe::Excursion { .. } => Recipe::Excursion { seed: Some(last), skip: 0 },
            Recipe::Wave { shape, reach, .. } => Recipe::Wave { seed: Some(last), shape: *shape, reach: *reach, skip: 0 },
            Recipe::Favourites { .. } => Recipe::Favourites { seed: Some(last), skip: 0 },
            Recipe::Artist { artist, name, .. } => {
                Recipe::Artist { artist: *artist, name: name.clone(), seed: Some(last), skip: 0 }
            }
            Recipe::Station { name, styles, phrase, new, energy, .. } => Recipe::Station {
                name: name.clone(),
                styles: styles.clone(),
                phrase: phrase.clone(),
                new: *new,
                energy: *energy,
                seed: Some(last),
                skip: 0,
            },
            Recipe::Neighbours { .. } => Recipe::Neighbours { seed: last },
            Recipe::Source { .. } => self.clone(),
            Recipe::Steer { steer, .. } => Recipe::Steer { seed: last, steer: *steer, from_energy: None },
            // A mode this build cannot make goes on as radio, as one with
            // nowhere further to go does.
            Recipe::Radio { .. } | Recipe::Path { .. } | Recipe::Other => Recipe::Radio { seed: last },
        }
    }
}

/// How the queue goes on after one of its tracks, see `Session::onward`.
#[derive(Clone, Debug, PartialEq)]
pub struct Onward {
    /// The track it goes on from.
    pub from: i64,
    /// The segment whose mode it follows: the last generated list or mix up
    /// to that track, in queue order. None when there is none, and it goes
    /// on as radio.
    pub navigation: Option<u64>,
    pub carry: Carry,
}

/// What goes on after a track, see `Onward`.
#[derive(Clone, Debug, PartialEq)]
pub enum Carry {
    /// A list generated by this recipe.
    Generate(Recipe),
    /// More of the mix `Onward::navigation`, whose last track is the one it
    /// goes on from: a set planned on from that track and joined onto the
    /// mix's plan, so that track mixes into the first new one.
    JoinMix,
    /// A new mix, sounding like `like`, planned on from the track it goes on
    /// from and starting with the one after it, that one being queued
    /// already. For a mix followed by other segments, since a mix can only
    /// be joined onto at its own end, and for one grown too long to join.
    NewMix { like: Option<String> },
}

impl GroupKind {

    pub fn album(album: &RemoteAlbum) -> Self {
        GroupKind::Album {
            album_id: album.id.clone(),
            title: album.title.clone(),
            artist: album.artist.clone(),
            image: album.image.clone(),
        }
    }
}

/// A planned mix, as the server renders it, with what a device needs to play
/// it without asking again: the stream, and where each track is along it.
/// Its group's rows are the mix's tracks in plan order, as plain tracks, so
/// the queue shows and moves them as any other; a row that still follows the
/// plan plays from the stream, see `Session::mixed`.
///
/// Where the stream passes from one track to the next is the bass swap of the
/// transition between them: before it the outgoing track carries the mix,
/// after it the incoming one does. So a track inside a mix starts at the swap
/// into it, or at the top of the stream for the first, and ends at the swap
/// out of it, or at the end of the stream for the last. That part of the
/// stream is the track as far as the queue goes: its position is the seconds
/// since that start, its length that part's, which is what the seek bar,
/// the card's progress and the time left all count.
///
/// Every field has a default, so a mix written by a build that shaped it
/// otherwise still reads, as a mix with nothing to play from the stream,
/// whose rows play as plain tracks, rather than failing the session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MixSegment {
    /// The track it was planned from, by name, for its card's heading.
    pub from: String,
    /// What it was asked to sound like, if anything.
    pub like: Option<String>,
    /// The render's key, the same for the same plan.
    pub key: String,
    /// The stream's path on the server, as it was when the mix was made. A
    /// render nobody listened to for a while is thrown away, and one asked
    /// for again has another, so a device asks for it before it plays.
    pub stream: String,
    /// The stream's length.
    pub seconds: f64,
    /// Each track along the stream, in plan order.
    pub cues: Vec<MixCue>,
    /// The ways from each track into the next, one fewer than the tracks:
    /// with the cues' tracks, the plan the render is asked for again by.
    pub ways: Vec<MixWay>,
}

impl MixSegment {
    /// The mix's tracks in order.
    pub fn tracks(&self) -> Vec<i64> {
        self.cues.iter().map(|cue| cue.track_id).collect()
    }

    /// Where each track has the stream, start and end in its seconds, from
    /// the bass swap into it to the swap out of it. A transition without a
    /// swap hands over at its middle, and one without even that where the
    /// next track starts to be heard. Never backwards, never past the end.
    pub fn spans(&self) -> Vec<(f64, f64)> {
        let end = self.seconds.max(0.0);
        let mut out: Vec<(f64, f64)> = Vec::with_capacity(self.cues.len());
        let mut start = 0.0;
        for (k, cue) in self.cues.iter().enumerate() {
            let swap = match self.cues.get(k + 1) {
                None => end,
                Some(next) => cue
                    .swap
                    .or(cue.transition.map(|(from, to)| (from + to) / 2.0))
                    .unwrap_or(next.enters),
            };
            let swap = swap.clamp(start, end);
            out.push((start, swap));
            start = swap;
        }
        out
    }

    /// Which cue of the mix a track is, and its part of the stream.
    pub fn span_of(&self, track_id: i64) -> Option<(usize, (f64, f64))> {
        let cue = self.cues.iter().position(|cue| cue.track_id == track_id)?;
        Some((cue, self.spans()[cue]))
    }

    /// Where track `track_id` is at second `at` of the stream, when it has a
    /// part of it. Read against the render it is about: an edited mix is
    /// another render, whose parts may lie elsewhere.
    pub fn place(&self, track_id: i64, at: f64) -> Option<InMix> {
        let (cue, (start, end)) = self.span_of(track_id)?;
        // The last track's part ends with the stream, which the element
        // says itself, as it does at the end of any track.
        let past = at >= end && cue + 1 < self.cues.len();
        Some(InMix { position: (at - start).clamp(0.0, end - start), length: end - start, past })
    }

    /// The track whose part of the stream holds second `at` of it: the
    /// first's before the stream starts, the last's past its end.
    pub fn cue_at(&self, at: f64) -> Option<usize> {
        let spans = self.spans();
        let last = spans.len().checked_sub(1)?;
        Some(spans.iter().position(|&(_, end)| at < end).unwrap_or(last))
    }
}

/// A row of the queue played from its mix's stream: whose, which of the
/// mix's tracks it is, and its part of the stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mixed {
    pub group: u64,
    pub cue: usize,
    pub start: f64,
    pub end: f64,
}

impl Mixed {
    /// How long the track plays for in the mix.
    pub fn length(&self) -> f64 {
        self.end - self.start
    }
}

/// How a row goes on into the next, see `Session::gap`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Gap<'a> {
    /// Mixed into it, both being one stream's tracks one after the other,
    /// by this way when the stream says.
    Mixed(Option<&'a MixWay>),
    /// Cut into it, for this reason: the mixed queue found no way.
    Cut(CutWhy),
    /// The queue is mixed and the mixer has not said of the queue as it is.
    Waiting,
    /// Played whole, then the next: the queue is not mixed.
    Whole,
}

/// A moment of a mix's stream as the current track's, see
/// `Session::place_in_mix`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InMix {
    /// Seconds into the track's part of the stream.
    pub position: f64,
    /// How long that part is.
    pub length: f64,
    /// The moment is past the part's end, the swap into the next track.
    /// Never for the last track, whose part ends with the stream.
    pub past: bool,
}

/// Whether the row at `row` plays from its mix's stream, and where: see
/// `Session::mixed`. Apart from the session, so a view holding only the
/// queue and its groups asks it without copying them into one.
pub fn mixed_at(queue: &[RemoteTrack], groups: &[Group], row: usize) -> Option<Mixed> {
    let track = queue.get(row)?;
    let group = groups.iter().find(|group| group.tracks.contains(&track.id))?;
    let GroupKind::Mix(mix) = &group.kind else { return None };
    let (cue, (start, end)) = mix.span_of(track.id)?;
    follows(queue, mix, row, cue, |id| group.tracks.contains(&id)).then_some(Mixed { group: group.id, cue, start, end })
}

/// Whether the row at `row`, track `cue` of `mix`, still follows its plan
/// both ways, so that its part of the stream holds it between the right
/// neighbours. `held` says which of the mix's tracks are among the stream's
/// rows.
fn follows(queue: &[RemoteTrack], mix: &MixSegment, row: usize, cue: usize, held: impl Fn(i64) -> bool) -> bool {
    let id_at = |at: Option<usize>| at.and_then(|at| queue.get(at)).map(|track| track.id);
    // Come to from the track before it in the plan, or the first of the
    // mix's tracks the queue holds: the first, or the one after a first that
    // was already playing when the mix was queued, and so not queued again.
    let entered = cue == 0
        || id_at(row.checked_sub(1)) == Some(mix.cues[cue - 1].track_id)
        || !mix.cues[..cue].iter().any(|before| held(before.track_id));
    // Going on to the track after it in the plan, unless it is the last.
    let leaves = cue + 1 == mix.cues.len() || id_at(Some(row + 1)) == Some(mix.cues[cue + 1].track_id);
    entered && leaves
}

/// A row of the queue played from a rendered stream, a mix segment's or a
/// mixed queue's run's, see `Session::streamed`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Streamed<'a> {
    /// The render whose stream it plays from.
    pub render: &'a MixSegment,
    /// Which of the render's tracks it is.
    pub cue: usize,
    /// Its part of the stream.
    pub start: f64,
    pub end: f64,
}

impl Streamed<'_> {
    /// What names the stream across its renders, see `anchor_of`.
    pub fn anchor(&self) -> i64 {
        anchor_of(self.render)
    }

    pub fn length(&self) -> f64 {
        self.end - self.start
    }
}

/// What names a stream across its renders: its first track. Two renders
/// that start with other tracks have other tempos and never sound alike,
/// while one edited or carried on keeps its first track, and sounds as the
/// old one did up to where they part, see `MixSegment::agrees_with`.
pub fn anchor_of(render: &MixSegment) -> i64 {
    render.cues.first().map_or(0, |cue| cue.track_id)
}

/// The run of `mixing` the row at `row` plays from, when one holds it and it
/// still follows the run's order.
pub fn run_at<'a>(queue: &[RemoteTrack], mixing: &'a [MixRun], row: usize) -> Option<Streamed<'a>> {
    let track = queue.get(row)?;
    mixing.iter().find_map(|run| {
        let (cue, (start, end)) = run.span_of(track.id)?;
        let held = |id: i64| queue.iter().any(|track| track.id == id);
        follows(queue, run, row, cue, held).then_some(Streamed { render: run, cue, start, end })
    })
}

/// Where the row at `row` plays from, when it is a stream: a run of the
/// mixed queue that holds it, else its mix segment's, see `Session::streamed`.
pub fn streamed_at<'a>(queue: &[RemoteTrack], groups: &'a [Group], mixing: &'a [MixRun], row: usize) -> Option<Streamed<'a>> {
    run_at(queue, mixing, row).or_else(|| {
        let mixed = mixed_at(queue, groups, row)?;
        let GroupKind::Mix(render) = &groups.iter().find(|group| group.id == mixed.group)?.kind else { return None };
        Some(Streamed { render, cue: mixed.cue, start: mixed.start, end: mixed.end })
    })
}

/// How long the row at `row` plays for: its part of the stream it plays
/// from, a mix's or a run's, when it does, else the track's own length,
/// when that is known.
pub fn length_at(queue: &[RemoteTrack], groups: &[Group], mixing: &[MixRun], row: usize) -> Option<f64> {
    match streamed_at(queue, groups, mixing, row) {
        Some(streamed) => Some(streamed.length()),
        None => queue.get(row)?.duration.map(|seconds| seconds as f64),
    }
}

/// How the queue goes from one row into the next while it is mixed, as far
/// as the server has said, see `Session::join`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    /// Mixed into it: the two are in one run's stream, one after the other.
    Mixed,
    /// Cut into it without a gap, the two not mixing.
    Cut,
}

/// See `Session::join`.
pub fn join_at(queue: &[RemoteTrack], mixing: &[MixRun], cuts: &[i64], row: usize) -> Option<Join> {
    let track = queue.get(row)?;
    queue.get(row + 1)?;
    match (run_at(queue, mixing, row), run_at(queue, mixing, row + 1)) {
        (Some(here), Some(next)) if std::ptr::eq(here.render, next.render) && next.cue == here.cue + 1 => Some(Join::Mixed),
        _ if cuts.contains(&track.id) => Some(Join::Cut),
        _ => None,
    }
}

/// One change to the session, as a device asks for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Op {
    /// Replace the queue and play from `index`, which points into `tracks`
    /// as given, before duplicates are dropped. With a `group`, the new queue
    /// is one, an album played whole, say. Each `group` is left out when
    /// `None`, so a server older than groups still reads the op.
    Load {
        tracks: Vec<RemoteTrack>,
        index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<GroupKind>,
        /// What it is, which also says whether it goes on at its end. Not
        /// said by an app older than it, whose *Keep going* decides.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        what: Option<What>,
        /// The track to play, if it is the one playing, plays on.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        on: bool,
    },
    /// `Load` of what `recipe` found, each track heard by its part of `parts`,
    /// called `name`. What plays is kept to come back to, see `Op::Back`,
    /// unless it is a dig too, or has nothing left to play. Not read by
    /// servers older than it.
    Dig { tracks: Vec<RemoteTrack>, parts: Vec<Part>, name: String, recipe: Recipe },
    /// Rehearse: `pieces` become the queue as `StartSet` makes them, and none
    /// of what a set playing has. Heard from `second` of the night, or from
    /// just before the transition into track `into`; a track of `parts` by its
    /// part. What plays is kept to come back to, as with `Dig`. Not read by
    /// servers older than it.
    Rehearse {
        rehearsal: Rehearsal,
        name: String,
        pieces: Vec<SetPiece>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        parts: Vec<Part>,
        second: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        into: Option<i64>,
    },
    /// Hear only the transitions of what is rehearsed, or all of it.
    Only { on: bool },
    /// Play the row at `index` from this second of it.
    At { index: usize, position: f64 },
    /// The track playing is heard whole, from its start.
    Whole,
    /// Put back what the dig took the place of, where it was, playing if it
    /// did.
    Back,
    /// Add to the end, starting playback if the queue was empty. A track
    /// that has played goes there again, its row moved, as the queue holds
    /// each track once; one playing or still to come stays where it is, see
    /// `Session::stays`. Servers before this left out any queued track.
    Append {
        tracks: Vec<RemoteTrack>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<GroupKind>,
    },
    /// Insert after the current track and what was put next before, see
    /// `Session::next`. With a `group`, the tracks are
    /// one, an album played next, say. Without one they join the segment of
    /// the track playing, whatever made it, so a track put next never cuts
    /// the segment it lands in into two: an album, a generated list, a mix,
    /// whose stream then plays the rows either side of it as plain tracks.
    /// The app puts a track next into a mix through the mix's own edit
    /// instead, which keeps it mixed. Servers before this put such tracks in
    /// an `Added` segment of their own there, unless the track playing was in
    /// one, which cut any other segment in two.
    ///
    /// A track queued already, still to come or played, is moved there, but
    /// for those that stay where they are, see `Session::stays`. Servers
    /// before this left out any queued track.
    PlayNext {
        tracks: Vec<RemoteTrack>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<GroupKind>,
    },
    /// Queue a group in place of the upcoming rest of `replace`, a reroll,
    /// or else after the last upcoming generated group, or after the rest of
    /// the group playing, or right after the current track: generated lists
    /// queue up one after the other, without cutting into an album. What it
    /// repeats of the rest of the queue stays where it is and is left out of
    /// it, except in a mix, which takes the rows of its tracks still to come
    /// into its own; what has played or is playing is not queued again.
    Section {
        tracks: Vec<RemoteTrack>,
        kind: GroupKind,
        #[serde(default)]
        replace: Option<u64>,
        /// The track a device puts in with it by hand, see `Session::next`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        put: Option<i64>,
    },
    /// Move every row of a group, in their order, to just before the row now
    /// at `to`, or to the end when `to` is the queue's length.
    MoveGroup { group: u64, to: usize },
    /// Take a group's rows still to come out of the queue, and forget it:
    /// those already played, and the one playing, stay as plain rows.
    DropGroup { group: u64 },
    /// Replace everything after the current track, the drawer's sort.
    Upcoming { tracks: Vec<RemoteTrack> },
    /// More of a group: `tracks` go in right after its last row and join it.
    /// Its rows elsewhere stay where they are.
    Extend { group: u64, tracks: Vec<RemoteTrack> },
    /// On to whatever follows a group: play the row after its last one.
    SkipGroup { group: u64 },
    /// Keep the queue going, or stop doing so, see `Session::endless`.
    /// Stopping it stops Auto too, which keeps it going, see `Op::Auto`.
    Endless { on: bool },
    /// Turn Auto on or off, see `Session::auto`, which also makes the queue
    /// endless, or not.
    Auto { on: bool },
    /// Steer the energy of what is queued, or stop, see `Session::steer`.
    Steer { steer: Option<Steer> },
    /// The server's own: how far steering has got, see `Session::steered_to`.
    Steered { to: i64 },
    /// Mix every two neighbours of the queue, or stop doing so, see
    /// `Session::mixed`.
    Mixed { on: bool },
    /// How a mixed queue cuts its tracks into each other, see `Cut`.
    Cut { cut: Cut },
    /// The server's own: the runs it has mixed, the tracks it cuts out of
    /// and why, and those whose pick it set aside, see `Session::mixing`.
    /// Taken only while the queue is mixed.
    Mixing {
        runs: Vec<MixRun>,
        cuts: Vec<i64>,
        #[serde(default)]
        why: Vec<(i64, CutWhy)>,
        #[serde(default)]
        unfit: Vec<i64>,
    },
    /// The server's own: an endless queue's next segment, at the end, marked
    /// as continued. A mix takes the rows of its tracks still to come into
    /// itself, as with `Section`.
    Carry {
        tracks: Vec<RemoteTrack>,
        kind: GroupKind,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        parts: Vec<Part>,
    },
    /// A new segment right after a group's last row: a new mix a segment's
    /// extend goes on with, see `Session::onward`. A mix takes the rows of
    /// its tracks still to come into itself, as with `Section`.
    After { group: u64, tracks: Vec<RemoteTrack>, kind: GroupKind },
    /// A track picked by hand for a spot of the queue, put in at row `at`:
    /// in place of the row there when `replace`, else just before it, the
    /// queue's length putting it at the end. Only among the rows still to
    /// come: nothing takes the place of the track playing or one played, and
    /// nothing goes in before the track playing. It joins the segment where
    /// it lands, the replaced row's, or else the row's before it. A track
    /// the queue holds already is not put in again.
    Place { track: RemoteTrack, at: usize, replace: bool },
    /// Put `tracks` in place of the rows strictly between rows `from` and
    /// `to`, whatever segments those were in, both of which stay: a planned
    /// mix between two pins, say. With a `kind` they are one new group of
    /// it, else plain rows joining the segment of row `from`. Only among the
    /// rows still to come, `from` the track playing at the earliest, and
    /// never over what is being heard: the track playing, or the next while
    /// the stream mixes into it. A track the queue holds elsewhere is not
    /// put in again. `kind` is left out when `None`.
    Fill {
        from: usize,
        to: usize,
        tracks: Vec<RemoteTrack>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<GroupKind>,
    },
    Clear,
    Remove { at: usize },
    Move { from: usize, to: usize },
    Shift { at: usize, delta: i64 },
    Jump { index: usize },
    Step { delta: i64 },
    /// The output finished, or skipped, the track at `index`. Carries the
    /// index so a late or repeated report cannot skip twice.
    Ended { index: usize },
    Play,
    Pause,
    Seek { position: f64 },
    /// What the output's audio element is actually doing. Ignored from any
    /// other device.
    Report {
        index: usize,
        playing: bool,
        position: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trouble: Option<Trouble>,
    },
    /// The output is back after its connection was gone, and played on
    /// meanwhile: it is still the output, and here is where it is. What it
    /// went through was never heard of, and the session had let it go and
    /// stopped where it last was, see `Session::resume_of`. Its element is
    /// already there, so nothing is cued.
    /// Paused there since, it says so. With `row`, the track itself, put back
    /// in should the queue have lost it meanwhile: it is what plays. An older
    /// server reads neither.
    Resume {
        track: i64,
        index: usize,
        position: f64,
        #[serde(default = "yes")]
        playing: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<Box<RemoteTrack>>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        played: Vec<Played>,
        /// The server was started again since, and another device gave it a
        /// queue: this one plays, and takes the sound from one that is
        /// paused. Not read by servers older than it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        over: bool,
    },
    /// The output is back to a server that was started again, whose session
    /// is empty: here is the one that was playing, set and all. Taken only
    /// by a session nothing was ever queued in.
    ///
    /// With `over`, also over one in use, when no other device plays: the
    /// queue was replaced here while the connection was gone, a set started
    /// from the copy on the device, say, and nobody changed it there.
    Restore {
        session: Box<Session>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        over: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        played: Vec<Played>,
    },
    /// Send the sound to another device, or nowhere.
    Output { device_id: Option<i64> },
    /// Set the output's volume. From the output, what its system says it is;
    /// from any other device, a request the output follows.
    Volume { level: f64 },
    /// Pick a way between two tracks of a mixed queue, in place of any
    /// picked for them before, see `Session::picks`.
    Pick { pick: Pick },
    /// Forget the way picked from `from` into `to`.
    Unpick { from: i64, to: i64 },
    /// Pick each of `picks` as `Op::Pick` would, so that keeping many gaps as
    /// planned is one edit.
    Picks { picks: Vec<Pick> },
    /// Forget the ways picked for each of the `(from, to)` pairs, as
    /// `Op::Unpick` would.
    Unpicks { pairs: Vec<(i64, i64)> },
    /// Put a track in the crate, see `Session::crate_tracks`, unless it is
    /// there already or the queue holds it, played or to come.
    Crate { track: RemoteTrack },
    /// Take a track out of the crate.
    Uncrate { track_id: i64 },
    /// Lay the mixed queue out and render it as far as `track`, see
    /// `Session::plan_until`, or only the usual ten minutes for `None` or a
    /// track not still to come.
    PlanUntil { track: Option<i64> },
    /// Pin a track the queue holds, or unpin it, see `Session::pins`.
    Pin { track: i64, on: bool },
    /// Make the edit `edit` as it would be made alone, and keep `undo` on
    /// top of the undo stack only when it was made and changed the queue,
    /// its groups, picks or pins, leaving the rows `undo` expects: an edit
    /// skipped as stale or refused leaves nothing to undo.
    Edit { edit: Box<Op>, undo: Undo },
    /// Undo the edit on top of the undo stack, which leaves it either way:
    /// only when the rows it left are still as it left them and none of its
    /// ops is refused, else nothing changes. `Session::undone` says which.
    Undo,
    /// Start a saved set: its pieces, back to back, become the queue,
    /// played from row `at`, and `playing` the session's `set`, which leads
    /// with its curve: a steer lit is put out. The queue's mixing is left as it was. `locked` are its tracks not
    /// marked open, locked as a device's own are.
    StartSet {
        playing: Playing,
        pieces: Vec<SetPiece>,
        #[serde(default)]
        at: usize,
        locked: Vec<i64>,
    },
    /// Stop the set playing, see `Playing::ended`: the queue plays on.
    EndSet,
    /// End the set playing, and its music with it. Not read by servers older
    /// than it, see `Update::nights`.
    EndNight { when: Ends },
}

impl Op {
    /// Whether a device that may do `may` may send it: a request is asked of
    /// the server, not sent as an op, and an undo it looks at further, as
    /// only one's own request may be undone.
    pub fn within(&self, may: May) -> bool {
        may == May::All || matches!(self, Op::Undo)
    }

    /// Whether the op names a row by index, and so only means what it meant
    /// against the queue it was made from.
    fn addresses_rows(&self) -> bool {
        matches!(
            self,
            Op::Upcoming { .. }
                | Op::Remove { .. }
                | Op::Place { .. }
                | Op::Fill { .. }
                | Op::Move { .. }
                | Op::Shift { .. }
                | Op::Jump { .. }
                | Op::At { .. }
                | Op::MoveGroup { .. }
        )
    }

    /// Whether the op may change the queue, its groups, picks or pins, or
    /// the undo stack, after which what the last undo came to is old news.
    /// The output's reports and the transport leave it, so a device a few
    /// seconds behind still sees it.
    fn edits(&self) -> bool {
        matches!(
            self,
            Op::Load { .. }
                | Op::Dig { .. }
                | Op::Rehearse { .. }
                | Op::Back
                | Op::Append { .. }
                | Op::PlayNext { .. }
                | Op::Section { .. }
                | Op::MoveGroup { .. }
                | Op::DropGroup { .. }
                | Op::Upcoming { .. }
                | Op::Extend { .. }
                | Op::Carry { .. }
                | Op::After { .. }
                | Op::Place { .. }
                | Op::Fill { .. }
                | Op::Clear
                | Op::Remove { .. }
                | Op::Move { .. }
                | Op::Shift { .. }
                | Op::Pick { .. }
                | Op::Unpick { .. }
                | Op::Picks { .. }
                | Op::Unpicks { .. }
                | Op::Crate { .. }
                | Op::Uncrate { .. }
                | Op::PlanUntil { .. }
                | Op::Pin { .. }
                | Op::Auto { .. }
                | Op::Steer { .. }
                | Op::Undo
                | Op::StartSet { .. }
                | Op::EndSet
                | Op::EndNight { .. }
        )
    }

    /// Whether an undo could make the op: one of the edits the app undoes,
    /// or puts back with, a crate track queued going back in the crate and a
    /// played one put next going back among those played, and nothing else.
    /// Only such an op goes in an undo entry, or in an `Op::Edit`.
    fn undo_could_make(&self) -> bool {
        matches!(
            self,
            Op::PlayNext { .. }
                | Op::Section { .. }
                | Op::Place { .. }
                | Op::Fill { .. }
                | Op::Remove { .. }
                | Op::Move { .. }
                | Op::Pick { .. }
                | Op::Unpick { .. }
                | Op::Picks { .. }
                | Op::Unpicks { .. }
                | Op::Pin { .. }
                | Op::Crate { .. }
        )
    }
}

/// Why an undo is refused: the rows it names are not what it left.
const QUEUE_CHANGED: &str = "the queue has changed since";
/// Why an undo is refused: it would cut into what is being heard.
const WOULD_CHANGE_PLAYING: &str = "it would change what is playing";
/// Why an undo is refused: it holds an op no undo makes.
const NOT_AN_UNDO: &str = "it is not an edit an undo makes";

/// What a device sends: the op, and the queue it was looking at.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Command {
    pub queue_version: u64,
    pub op: Op,
    /// Absent from apps older than it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Stamp>,
}

/// Which of a device's commands one is, and what the device knew then. A
/// command given up on may still be carried out, long after and in any order:
/// by its number, one that a later one overtook is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    /// The run of the app, whose count starts afresh.
    pub run: u64,
    pub number: u64,
    /// The `version` of the last session it had taken from the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<u64>,
}

/// A track the output played and left with the connection gone, for the set's
/// record and the history, neither of which heard of it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Played {
    /// Which of those of this run of the app it is: told again until the
    /// server has answered, it is taken once.
    pub number: u64,
    pub track: i64,
    /// How long ago it started, and how much of it was heard, seconds.
    pub ago: f64,
    pub seconds: f64,
    /// It ended, rather than being left for another.
    pub ended: bool,
}

/// How far the server has got with the commands of `device`, see `Stamp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reached {
    pub device: i64,
    pub run: u64,
    pub number: u64,
}

/// What `op`, from another device than the output, asks of what plays, before
/// what it comes to is known.
fn asks(op: &Op) -> Option<Asked> {
    Some(match op {
        Op::Report { .. } | Op::Resume { .. } | Op::Ended { .. } | Op::Output { device_id: Some(_) } => return None,
        Op::Step { delta } => Asked::Step(*delta),
        Op::Seek { position } => Asked::Seek(0, *position),
        Op::Play | Op::Pause | Op::Output { device_id: None } => Asked::Playing(false),
        // A copy of the queue given back is nobody's choice.
        Op::Restore { over: false, .. } => return None,
        Op::Load { .. } | Op::Dig { .. } | Op::Rehearse { .. } | Op::Back | Op::StartSet { .. } | Op::Clear | Op::Restore { .. } => Asked::Queue,
        // A row picked, or whatever else went to another track.
        _ => Asked::Track(0),
    })
}

fn yes() -> bool {
    true
}

/// What another device asked of what plays, before the output has heard of
/// it, see `Session::unheard`.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    Step(i64),
    /// This track, wherever it is.
    Track(i64),
    /// A second of this track, for as long as it plays.
    Seek(i64, f64),
    Playing(bool),
    /// Another queue altogether.
    Queue,
}

/// The op pointed at rows of a queue that has changed since.
#[derive(Debug, PartialEq, Eq)]
pub struct Stale;

/// One pushed copy of the session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Update {
    /// The device this stream belongs to, so the app knows which entry in
    /// `devices` it is.
    pub you: i64,
    /// Whether `session.queue` was left empty because it has not changed
    /// since the previous update on this stream. A queue is most of the
    /// bytes, and a position report every few seconds should not resend it.
    pub same_queue: bool,
    /// The queue as a change to the one this stream sent before, for an app
    /// that asked for changes: `session.queue` is left empty then. Absent
    /// from servers older than it, and from updates to apps that did not ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splice: Option<Splice>,
    /// What this stream's device may do. Absent from servers older than
    /// rooms, where that is everything.
    #[serde(default, skip_serializing_if = "is_all")]
    pub may: May,
    /// The server knows of digs, `Op::Dig` and what goes with it. Absent from
    /// servers older than it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub digs: bool,
    /// The server knows of rehearsals, `Op::Rehearse` and what goes with it.
    /// Absent from servers older than it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rehearses: bool,
    /// The server knows of `Op::EndNight`, keeps what played of a set, says
    /// where a request would go, and holds a session of a device's own. Absent
    /// from servers older than it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nights: bool,
    pub session: Session,
}

fn is_all(may: &May) -> bool {
    *may == May::All
}

/// A queue as a change to an earlier one: `removed` entries at `at` replaced
/// by `tracks`. An append, a removal, a drag or a play-next each come down to
/// one, a few tracks rather than the whole queue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Splice {
    /// The `queue_version` of the queue it changes. Only that queue, exactly,
    /// gives the right result, which is what makes the change safe to send.
    pub base: u64,
    pub at: usize,
    pub removed: usize,
    pub tracks: Vec<RemoteTrack>,
}

impl Splice {
    /// The change from `before`, at `base`, to `after`: whatever lies between
    /// what the two start and end with in common.
    pub fn between(base: u64, before: &[RemoteTrack], after: &[RemoteTrack]) -> Self {
        let head = before.iter().zip(after).take_while(|(a, b)| a == b).count();
        let tail = before[head..]
            .iter()
            .rev()
            .zip(after[head..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        Splice {
            base,
            at: head,
            removed: before.len() - head - tail,
            tracks: after[head..after.len() - tail].to_vec(),
        }
    }

    /// Make the change to `queue`, which has to be the one at `base`. False,
    /// and `queue` left alone, when the change does not fit it.
    pub fn apply(&self, queue: &mut Vec<RemoteTrack>) -> bool {
        let Some(end) = self.at.checked_add(self.removed).filter(|&end| end <= queue.len()) else {
            return false;
        };
        queue.splice(self.at..end, self.tracks.iter().cloned());
        true
    }
}

/// Drop tracks already spoken for, keeping the first of each.
///
/// A queue never holds the same recording twice, so every path into it comes
/// through here. `seen` carries whatever the queue already holds, so a list
/// being appended is filtered both against the queue and against itself.
fn unduplicated(tracks: Vec<RemoteTrack>, seen: &mut HashSet<TrackIdentity>) -> Vec<RemoteTrack> {
    tracks
        .into_iter()
        .filter(|track| seen.insert(track.identity()))
        .collect()
}

fn identities(tracks: &[RemoteTrack]) -> HashSet<TrackIdentity> {
    tracks.iter().map(|track| track.identity()).collect()
}

fn ids(tracks: &[RemoteTrack]) -> Vec<i64> {
    tracks.iter().map(|track| track.id).collect()
}

/// Where the entry at `index` ends up once the one at `from` is taken out and
/// put back at `to`.
///
/// The whole of what a reorder can get wrong: the queue is only a `Vec`, but
/// `index` has to keep pointing at the track that is actually playing.
pub fn index_after_move(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        // The moved entry itself.
        to
    } else if from < index && to >= index {
        // Removed from above it and put back at or below it: it rises one.
        index - 1
    } else if from > index && to <= index {
        // Removed from below it and put back at or above it: it sinks one.
        index + 1
    } else {
        // The move happened entirely on one side of it.
        index
    }
}

impl Playing {
    /// Whether what played makes a set to keep: one track is none.
    pub fn is_kept(&self) -> bool {
        self.played.len() > 1
    }
}

impl Session {
    pub fn current(&self) -> Option<&RemoteTrack> {
        self.queue.get(self.index)
    }

    /// Apply `op` from device `from`, made against the queue at
    /// `queue_version`.
    pub fn apply(&mut self, op: Op, queue_version: u64, from: i64) -> Result<(), Stale> {
        if let Op::Edit { edit, undo } = op {
            return self.edit(*edit, undo, queue_version, from);
        }
        if op.addresses_rows() && queue_version != self.queue_version {
            return Err(Stale);
        }

        if op.edits() {
            self.undone = None;
        }
        let queue_version = self.queue_version;
        let index = self.index;
        let playback = (self.cue, self.playing);
        let reported = matches!(op, Op::Report { .. });
        let output = self.output;
        let back = matches!(op, Op::Resume { .. } | Op::Restore { .. });
        let asked = Some(&op).filter(|_| from != 0 && output != Some(from)).and_then(asks);
        let gone = self.output_gone(from);
        let puts_on = matches!(op, Op::Load { .. } | Op::Dig { .. } | Op::Rehearse { .. } | Op::Back | Op::StartSet { .. });
        if from != 0 && (puts_on || matches!(op, Op::Clear | Op::Restore { over: true, .. })) {
            self.chosen = Some(from);
        }
        // The queue as it was, for how far steering got to follow its row.
        let steered_row = self
            .steered_to
            .and_then(|to| self.queue.iter().position(|track| track.id == to))
            .map(|row| (row, ids(&self.queue)));
        // And where the set's last row was, to follow it the same way.
        let set_last_row = self
            .set
            .as_ref()
            .and_then(|set| set.last)
            .and_then(|last| self.queue.iter().position(|track| track.id == last))
            .map(|row| (row, ids(&self.queue)));
        match op {
            Op::Load { tracks, index, group, what, on } => {
                self.parts.clear();
                self.forget_back();
                let wanted = tracks.get(index).map(|track| track.identity());
                let mut tracks = unduplicated(tracks, &mut HashSet::new());
                // Clicking the third row still plays the third row, not
                // whatever slid into its place when a duplicate dropped out.
                let start = wanted
                    .and_then(|id| tracks.iter().position(|track| track.identity() == id))
                    .unwrap_or(0);
                self.groups.clear();
                self.leave_live();
                self.unlend();
                self.forget_edits();
                let station = group.as_ref().is_some_and(GroupKind::is_station);
                match &what {
                    Some(what) => (self.endless, self.lent) = (what.goes_on(), what.goes_on()),
                    None if station && !self.endless => (self.endless, self.lent) = (true, true),
                    None => {}
                }
                self.next.clear();
                self.what = what;
                let heard = self.current().filter(|heard| on && self.output.is_some() && tracks.get(start).is_some_and(|track| track.identity() == heard.identity()));
                let heard = heard.cloned();
                if let Some(heard) = &heard {
                    tracks[start] = heard.clone();
                }
                if let Some(kind) = group {
                    self.group(kind, None, ids(&tracks));
                }
                self.queue = tracks;
                self.queue_changed();
                if heard.is_some() {
                    self.index = start;
                    self.playing = true;
                } else {
                    self.jump(start, from);
                }
            }
            Op::Dig { tracks, parts, name, recipe } => self.dig(tracks, parts, What::new(Kind::Dig, name), recipe, from),
            Op::Rehearse { rehearsal, name, pieces, parts, second, into } => self.rehearse(rehearsal, name, pieces, parts, (second, into), from),
            Op::Only { on } => self.hear_only(on),
            Op::At { index, position } => {
                if index < self.queue.len() {
                    let index = self.keep_by_hand(index);
                    self.go_to(index, position.max(0.0), from);
                }
            }
            Op::Whole => {
                if let Some(track) = self.current().map(|track| track.id) {
                    self.parts.retain(|part| part.track != track);
                    self.jump(self.index, from);
                }
            }
            Op::Back => self.go_back(from),
            Op::Append { tracks, group } => {
                self.hear_whole(&tracks, from);
                let start = self.queue.len();
                let tracks = self.take_again(tracks, false);
                if !tracks.is_empty() {
                    match group {
                        Some(kind) => self.group(kind, None, ids(&tracks)),
                        None => self.ungroup(&ids(&tracks)),
                    }
                    self.lock_by_hand(&tracks, from);
                    self.queue.extend(tracks);
                    self.queue_changed();
                    if start == 0 {
                        self.jump(0, from);
                    }
                }
            }
            Op::PlayNext { tracks, group } => {
                let before = self.queue.clone();
                self.hear_whole(&tracks, from);
                let tracks = self.take_again(tracks, true);
                let at = self.by_hand().end;
                self.queue.splice(at..at, tracks.iter().cloned());
                if self.queue != before {
                    let joining = ids(&tracks);
                    self.next.extend(&joining);
                    if let Some(set) = self.set_on().filter(|_| from != 0) {
                        set.asked.extend(&joining);
                    }
                    match group {
                        Some(kind) => self.group(kind, None, joining),
                        None => {
                            if let Some(playing) = self.current().map(|track| track.id) {
                                self.join_after(playing, joining);
                            }
                        }
                    }
                    self.lock_by_hand(&tracks, from);
                    self.queue_changed();
                    if before.is_empty() {
                        self.jump(0, from);
                    }
                }
            }
            Op::Upcoming { tracks } => {
                let keep = (self.index + 1).min(self.queue.len());
                self.queue.truncate(keep);
                let tracks = unduplicated(tracks, &mut identities(&self.queue));
                self.queue.extend(tracks);
                self.queue_changed();
            }
            Op::Section { tracks, kind, replace, put } => {
                self.section(tracks, kind, replace, from);
                if let Some(put) = put.filter(|&put| from != 0 && self.to_come(put)) {
                    self.put_by_hand(put);
                }
            }
            Op::Extend { group, tracks } => self.extend(group, tracks),
            Op::SkipGroup { group } => {
                if let Some(last) = self.last_row_of(group) {
                    if last + 1 < self.queue.len() {
                        self.jump(last + 1, from);
                    }
                }
            }
            Op::Endless { on } => {
                self.endless = on;
                self.lent = false;
                // Auto keeps the queue endless: stopped, Auto stops too.
                self.auto &= on;
            }
            Op::Auto { on } => {
                self.auto = on;
                self.endless = on;
                self.lent = false;
            }
            Op::Steer { steer } => {
                self.steer = steer;
                self.steered_to = None;
            }
            Op::Steered { to } => self.steered_to = Some(to),
            Op::Mixed { on } => self.mix(on),
            Op::Cut { cut } => self.cut = cut,
            Op::Mixing { runs, cuts, why, unfit } => {
                if self.mixed {
                    self.mixing = runs;
                    self.cuts = cuts;
                    self.cut_why = why;
                    self.unfit = unfit;
                    // The server lays it over the queue it was laid out
                    // from, see `Playback::mix`.
                    self.laid_for = queue_version;
                }
            }
            Op::Carry { tracks, kind, parts } => {
                if let Some(last) = self.queue.len().checked_sub(1) {
                    self.parts.extend(parts.into_iter().filter(|part| !self.queue.iter().any(|track| track.id == part.track)));
                    self.put_after(last, tracks, kind, true);
                }
            }
            Op::After { group, tracks, kind } => {
                if let Some(last) = self.last_row_of(group) {
                    self.put_after(last, tracks, kind, false);
                }
            }
            Op::MoveGroup { group, to } => self.move_group(group, to),
            Op::DropGroup { group } => {
                self.drop_group(group);
                let to_come = self.queue.iter().skip(self.index + 1).any(|track| self.group_of(track.id).is_some_and(|group| group.kind.is_station()));
                if !to_come {
                    self.unlend();
                }
            }
            Op::Clear => {
                self.forget_back();
                self.unlend();
                self.what = None;
                self.queue.clear();
                self.leave_live();
                self.queue_changed();
                self.index = 0;
                self.stop();
            }
            Op::Remove { at } => self.remove(at),
            Op::Place { track, at, replace } => {
                let id = track.id;
                self.place(track, at, replace);
                if from != 0 && self.queue.get(at).is_some_and(|placed| placed.id == id) {
                    self.parts.retain(|part| part.track != id);
                    self.lock(id);
                    self.put_by_hand(id);
                }
            }
            Op::Fill { from: row, to, tracks, kind } => self.fill(row, to, tracks, kind),
            Op::Move { from: at, to } => {
                let length = self.queue.len();
                if at < length && to < length && at != to {
                    let track = self.queue.remove(at);
                    self.queue.insert(to, track);
                    self.index = index_after_move(self.index, at, to);
                    self.queue_changed();
                }
            }
            Op::Shift { at, delta } => {
                let target = at as i64 + delta;
                if at < self.queue.len() && target >= 0 && (target as usize) < self.queue.len() {
                    let target = target as usize;
                    let (by_hand, id) = (self.by_hand(), self.queue[at].id);
                    match (by_hand.contains(&at), by_hand.contains(&target)) {
                        (true, false) => self.next.retain(|next| *next != id),
                        (false, true) => self.next.push(id),
                        _ => {}
                    }
                    self.queue.swap(at, target);
                    if self.index == at {
                        self.index = target;
                    } else if self.index == target {
                        self.index = at;
                    }
                    self.queue_changed();
                }
            }
            Op::Jump { index } => {
                let index = self.keep_by_hand(index);
                let (index, position) = self.picked(index);
                self.jump(index, from);
                self.position = position;
            }
            Op::Step { delta } => {
                // Stops at the ends rather than wrapping, so a finished queue
                // stays finished.
                if let Some((next, position)) = self.step_to(delta, self.position) {
                    self.jump(next, from);
                    self.position = position;
                }
            }
            Op::Ended { index } => {
                // One that comes back after another took over says it too.
                if index == self.index && (from == 0 || self.output == Some(from)) {
                    let ending = self.current().map(|track| track.id);
                    let closes = ending.is_some() && self.set_on().is_some_and(|set| set.closing == ending);
                    if let Some(set) = self.set_on().filter(|set| closes || set.last.is_some() && set.last == ending) {
                        set.ended = true;
                    }
                    if closes {
                        // Pressed again, it is heard from its start: past its
                        // part of its stream, that is into the next one.
                        self.playing = false;
                        self.position = 0.0;
                        self.cue += 1;
                    } else if index + 1 < self.queue.len() {
                        self.jump(index + 1, from);
                        // Paused elsewhere as it ended, which it has not heard.
                        let asked = self.unheard.iter().rev().find_map(|(_, asked)| if let Asked::Playing(playing) = asked { Some(*playing) } else { None });
                        self.playing &= asked.unwrap_or(true);
                    } else {
                        self.playing = false;
                        self.position = self.part_at(index).map_or(self.position, |part| part.until);
                    }
                }
            }
            Op::Play => {
                if !self.queue.is_empty() {
                    // A part heard to its end is heard again, not past it.
                    if let Some(from) = self.part_at(self.index).filter(|part| self.position >= part.until - 0.5).map(|part| part.from) {
                        self.position = from;
                        self.cue += 1;
                    }
                    // Nor a transition heard by itself, nor a night rehearsed.
                    self.rehearse_again();
                    if self.output.is_none() {
                        // Nothing was sounding anywhere, so this device starts
                        // where the session left off.
                        self.output = self.claimant(from);
                        self.cue += 1;
                    }
                    self.playing = self.output.is_some();
                }
            }
            Op::Pause => self.playing = false,
            Op::Seek { position } => {
                self.position = position.max(0.0);
                self.cue += 1;
                self.hear_only(self.only());
            }
            Op::Report {
                index,
                playing,
                position,
                trouble,
            } => {
                if self.output == Some(from) && index == self.index {
                    // From before what someone else asked, which it is yet
                    // to do.
                    if self.unheard.is_empty() {
                        self.playing = playing;
                        self.position = position.max(0.0);
                    }
                    self.trouble = trouble;
                }
            }
            Op::Resume { track, index, position, playing, row, played, over } => {
                // Unless another device took the sound meanwhile, or someone
                // wants another queue.
                let free = self.output.is_none_or(|output| output == from) || (over && !self.playing);
                let elsewhere = over && self.chosen.is_some_and(|device| device != from);
                let chosen = elsewhere || self.unheard.iter().any(|(_, asked)| *asked == Asked::Queue);
                if over && free && !chosen && !self.playing {
                    // Asked of a queue that was not the one heard.
                    self.unheard.clear();
                }
                if free && !chosen && self.may_sound(from) {
                    let at = self.nearest(track, index).or_else(|| {
                        let at = index.min(self.queue.len());
                        self.queue.insert(at, *row?);
                        self.queue_changed();
                        Some(at)
                    });
                    if let Some(at) = at {
                        if let Some(set) = self.set_on() {
                            for past in played {
                                if !set.played.contains(&past.track) {
                                    set.played.push(past.track);
                                }
                            }
                        }
                        if self.output != Some(from) {
                            // The other one's, until this one says its own.
                            self.volume = None;
                        }
                        self.output = Some(from);
                        self.index = at;
                        self.position = position.max(0.0);
                        self.playing = playing;
                        self.do_unheard(from);
                    }
                }
            }
            Op::Restore { session, over, played: _ } => {
                let free = self.output.is_none_or(|output| output == from);
                if (self.is_fresh() || (over && free)) && !session.queue.is_empty() && self.may_sound(from) {
                    let queue_version = self.queue_version.max(session.queue_version) + 1;
                    let unheard = std::mem::take(&mut self.unheard);
                    *self = Session {
                        version: self.version,
                        queue_version,
                        cue: self.cue,
                        devices: std::mem::take(&mut self.devices),
                        // Paused, and played by none: whoever plays it next.
                        output: session.output.map(|_| from),
                        undo: Vec::new(),
                        undo_top: None,
                        undo_len: 0,
                        chosen: self.chosen,
                        // What it was is lost with the server that had it.
                        back_to: None,
                        back: None,
                        reached: std::mem::take(&mut self.reached),
                        unheard,
                        // The room as it is now, but who added what, which
                        // only the copy knows.
                        room: self.room.take().map(|room| match session.room {
                            Some(ref copy) if copy.id == room.id => {
                                InRoom { host: copy.host.or(room.host), added: copy.added.clone(), people: copy.people.clone(), ..room }
                            }
                            _ => room,
                        }),
                        ..*session
                    };
                    self.do_unheard(from);
                }
            }
            Op::Output { device_id } => {
                if device_id != self.output && device_id.is_none_or(|id| self.may_sound(id)) {
                    self.output = device_id;
                    // The new output has a level of its own, and says so.
                    self.volume = None;
                    if device_id.is_none() {
                        self.playing = false;
                    }
                    self.cue += 1;
                }
            }
            Op::Volume { level } => {
                if level.is_finite() {
                    self.volume = Some(level.clamp(0.0, 1.0));
                }
            }
            Op::Pick { pick } => self.set_pick(pick),
            Op::Unpick { from, to } => self.picks.retain(|pick| (pick.from, pick.to) != (from, to)),
            Op::Picks { picks } => {
                for pick in picks {
                    self.set_pick(pick);
                }
            }
            Op::Unpicks { pairs } => self.picks.retain(|pick| !pairs.contains(&(pick.from, pick.to))),
            Op::Crate { track } => {
                if !self.holds(track.id) && !self.crate_tracks.iter().any(|kept| kept.id == track.id) {
                    self.crate_tracks.push(track);
                    let over = self.crate_tracks.len().saturating_sub(CRATE_KEPT);
                    self.crate_tracks.drain(..over);
                }
            }
            Op::Uncrate { track_id } => self.crate_tracks.retain(|track| track.id != track_id),
            Op::PlanUntil { track } => self.plan_until = track.filter(|&track| self.to_come(track)),
            Op::Pin { track, on } => {
                if !on {
                    self.pins.retain(|pinned| *pinned != track);
                } else if self.holds(track) && !self.pins.contains(&track) {
                    self.pins.push(track);
                }
            }
            // Taken by `edit`, above.
            Op::Edit { .. } => {}
            Op::Undo => {
                self.undo_last(from);
                self.undone_at = self.version;
            }
            Op::StartSet { playing, pieces, at, locked } => self.start_set(playing, pieces, at, locked, from),
            Op::EndSet => {
                if let Some(set) = self.set_on() {
                    set.ended = true;
                }
            }
            Op::EndNight { when } => {
                let after = self.would_end_after(self.position).map(|track| track.id);
                if let Some(set) = self.set_on() {
                    set.closing = after.filter(|_| when == Ends::AfterThis);
                    set.ended = when == Ends::Now;
                    self.playing &= when != Ends::Now;
                }
            }
        }

        if self.queue_version != queue_version {
            self.tidy_groups();
            self.forget_unqueued();
            if let Some((row, old)) = steered_row {
                self.follow_steered(row, &old);
            }
            if let Some((row, old)) = set_last_row {
                let gone = self.set.as_ref().and_then(|set| set.last).is_some_and(|last| !self.holds(last));
                if gone {
                    let last = self.followed(row, &old);
                    if let Some(set) = self.set.as_mut() {
                        set.last = last;
                    }
                }
            }
        }
        if gone && self.output == output && self.playing && (puts_on || !playback.1) {
            self.output = Some(from);
            self.volume = None;
            self.cue += 1;
        }
        if self.output != output {
            self.away = None;
        }
        if self.playing || self.output != output {
            self.away_since = None;
        }
        let cued = self.cue != playback.0;
        if self.output != output && self.output.is_some() && !back {
            // Another device plays, which starts from what was asked.
            self.unheard.clear();
        } else if let Some(asked) = asked {
            let asked = match asked {
                // As it came out, or nothing if it came to nothing.
                Asked::Playing(_) => Some(Asked::Playing(self.playing)),
                Asked::Seek(_, position) => self.current().map(|track| Asked::Seek(track.id, position)),
                Asked::Track(_) => self.current().filter(|_| cued).map(|track| Asked::Track(track.id)),
                Asked::Step(_) if !cued => None,
                asked => Some(asked),
            };
            self.unheard.extend(asked.map(|asked| (self.version + 1, asked)));
        }
        self.note_played();
        // Of what played before: the output says so again if it is still so.
        if !reported && playback != (self.cue, self.playing) {
            self.trouble = None;
        }
        if self.queue_version != queue_version || self.index != index {
            let kept = std::mem::take(&mut self.crate_tracks);
            self.crate_tracks = kept.into_iter().filter(|track| !self.to_come(track.id)).collect();
            self.plan_until = self.plan_until.filter(|&track| self.to_come(track));
            let next = std::mem::take(&mut self.next);
            self.next = next.into_iter().filter(|&track| self.to_come(track)).collect();
        }
        self.version += 1;
        Ok(())
    }

    /// `from` makes a command knowing the session at version `seen`: what was
    /// asked up to it is no news to the output any more. An app that does not
    /// say is taken to know it all.
    pub fn hears(&mut self, from: i64, op: &Op, seen: Option<u64>) {
        if self.output == Some(from) || matches!(op, Op::Resume { .. } | Op::Restore { .. }) {
            self.unheard.retain(|(version, _)| seen.is_some_and(|seen| *version > seen));
        }
    }

    /// Do what others asked while the output `from` was cut off, from where
    /// it says it is. Still unheard, until it has seen what that made.
    fn do_unheard(&mut self, from: i64) {
        for (_, asked) in self.unheard.clone() {
            let current = self.current().map(|track| track.id);
            match asked {
                Asked::Step(delta) => {
                    if let Some(at) = self.index.checked_add_signed(delta as isize) {
                        self.jump(at, from);
                    }
                }
                Asked::Track(track) if current != Some(track) => {
                    if let Some(at) = self.nearest(track, self.index) {
                        self.jump(at, from);
                    }
                }
                Asked::Seek(track, position) if current == Some(track) => {
                    self.position = position.max(0.0);
                    self.cue += 1;
                }
                Asked::Playing(playing) => self.playing = playing,
                _ => {}
            }
        }
        for (version, _) in &mut self.unheard {
            *version = self.version + 1;
        }
    }

    /// Note that the command `stamp` of `device` is here. False when a later
    /// one was before it, and this one is to be left out.
    pub fn reaches(&mut self, device: i64, stamp: &Stamp) -> bool {
        let Stamp { run, number, .. } = *stamp;
        let reached = Reached { device, run, number };
        match self.reached.iter_mut().find(|reached| reached.device == device) {
            Some(last) if last.run == run && last.number >= number => return false,
            Some(last) => *last = reached,
            None => self.reached.push(reached),
        }
        true
    }

    /// How far this session has got with the commands of `run` of `device`.
    pub fn reached_by(&self, device: i64, run: u64) -> Option<u64> {
        self.reached.iter().find(|reached| (reached.device, reached.run) == (device, run)).map(|reached| reached.number)
    }

    /// See `Op::Edit`. Only an op an undo could make is made this way: any
    /// other, the server's own say, changes nothing.
    fn edit(&mut self, op: Op, undo: Undo, queue_version: u64, from: i64) -> Result<(), Stale> {
        if !op.undo_could_make() {
            return Ok(());
        }
        let before = (self.queue.clone(), self.groups.clone(), self.picks.clone(), self.pins.clone());
        let marks = self.marks();
        self.apply(op, queue_version, from)?;
        let changed = (&self.queue, &self.groups, &self.picks, &self.pins) != (&before.0, &before.1, &before.2, &before.3);
        let left = undo.expect.iter().all(|&(row, id)| self.queue.get(row).is_some_and(|track| track.id == id));
        if changed && left {
            let [next, asked] = self.marks();
            let marks = [Marks::between(&marks[0], &next), Marks::between(&marks[1], &asked)];
            self.remember(Undo { marks, ..undo });
        }
        Ok(())
    }

    /// The tracks put next, and those asked for in the set.
    fn marks(&self) -> [Vec<i64>; 2] {
        [self.next.clone(), self.set.as_ref().map(|set| set.asked.clone()).unwrap_or_default()]
    }

    /// Put `undo` on top of the undo stack, keeping the last `UNDO_KEPT`.
    /// A device's copy, holding only the edits it made itself, counts on
    /// from what the server said.
    fn remember(&mut self, undo: Undo) {
        self.undo_top = Some(undo.label.clone());
        self.undo_len = (self.undo_len + 1).min(UNDO_KEPT);
        self.undo.push(undo);
        let over = self.undo.len().saturating_sub(UNDO_KEPT);
        self.undo.drain(..over);
    }

    /// Another queue is put on: the edits of the one before can't be undone.
    fn forget_edits(&mut self) {
        self.undo.clear();
        self.undo_top = None;
        self.undo_len = 0;
    }

    fn queue_changed(&mut self) {
        self.queue_version += 1;
    }

    /// The started set's tracks that played, once it has ended, as a set
    /// of its own to keep: named "<its name> as played", the tracks in the
    /// order they played, each with the way it was mixed into, where the
    /// queue still says, see `way_heard`.
    pub fn as_played(&self) -> Option<(String, crate::api::MixPlan)> {
        self.set.as_ref().filter(|set| set.ended)?;
        self.played_so_far()
    }

    /// `as_played`, of a set that may still be on.
    pub fn played_so_far(&self) -> Option<(String, crate::api::MixPlan)> {
        let set = self.set.as_ref()?;
        let ways = set.played.windows(2).filter_map(|pair| self.way_heard(pair[0], pair[1])).collect();
        let plan = crate::api::MixPlan { tracks: set.played.clone(), ways, ..crate::api::MixPlan::default() };
        // One kept so and played again is called the same.
        let name = set.name.trim_end_matches(" as played");
        Some((format!("{name} as played"), plan))
    }

    /// The way track `from` was mixed into `to` by: the two one after the
    /// other in a stream, a mixed queue's run or a mix segment's, else the
    /// way picked for them. None for a cut, or two not heard together.
    fn way_heard(&self, from: i64, to: i64) -> Option<MixWay> {
        let mixes = self.groups.iter().filter_map(|group| match &group.kind {
            GroupKind::Mix(mix) => Some(mix),
            _ => None,
        });
        self.mixing
            .iter()
            .chain(mixes)
            .find_map(|render| {
                let at = render.cues.windows(2).position(|pair| (pair[0].track_id, pair[1].track_id) == (from, to))?;
                render.ways.get(at).cloned()
            })
            .or_else(|| self.picks.iter().find(|pick| (pick.from, pick.to) == (from, to)).and_then(|pick| pick.way.clone()))
            .map(|way| MixWay { to, ..way })
    }

    /// The energy the started set's curve asks for `ahead` seconds after
    /// the unix time `unix`, where that falls in its slot, see
    /// `Slot::fraction_at`: what the keepers fill its open rows with. None
    /// while a steer is lit, which leads instead, and when no set is
    /// playing or it has no slot or no curve.
    pub fn curve_energy(&self, unix: i64, ahead: f64) -> Option<f32> {
        if self.steer.is_some() {
            return None;
        }
        let set = self.set.as_ref().filter(|set| !set.ended)?;
        let (slot, curve) = (set.slot.as_ref()?, set.curve.as_ref()?);
        let x = slot.fraction_at((unix as f64 + ahead.max(0.0)).round() as i64)?;
        Some(curve.at(x))
    }

    /// The one thing that plays, what was put next by hand aside: the set,
    /// what was put on as whoever did called it, or failing that as what made
    /// it says. None for an empty queue.
    pub fn what_plays(&self) -> Option<What> {
        let current = self.current()?;
        if let Some(set) = &self.set {
            return Some(What::new(Kind::Night { set: set.id }, set.name.clone()));
        }
        if self.what.is_some() {
            return self.what.clone();
        }
        let titled = |id: i64| self.queue.iter().find(|track| track.id == id).map(|track| track.title.clone());
        if let Some(made) = self.group_of(current.id).and_then(|group| What::made(&group.kind, titled)) {
            return Some(made);
        }
        let mut rest = self.queue.iter().filter(|track| !self.next.contains(&track.id));
        Some(match (rest.next(), rest.next()) {
            (Some(only), None) => What::track(only),
            _ => What::new(Kind::List, "Queued tracks"),
        })
    }

    /// The rows put next by hand: the run of them right after the track
    /// playing.
    pub fn by_hand(&self) -> std::ops::Range<usize> {
        let start = (self.index + 1).min(self.queue.len());
        let run = self.queue[start..].iter().take_while(|track| self.next.contains(&track.id)).count();
        start..start + run
    }

    /// Note that a device put `track`, still to come, in by hand: it is one of
    /// those put next when it is right after them, or after the row already
    /// being mixed into, and in a set it was asked for.
    fn put_by_hand(&mut self, track: i64) {
        let first = self.index + 1;
        let mut before = self.queue.iter().enumerate().skip(first).take_while(|(_, queued)| queued.id != track);
        let mixing_out = self.mixing_out();
        if before.all(|(row, queued)| self.next.contains(&queued.id) || (row == first && mixing_out)) {
            self.next.push(track);
        }
        if let Some(set) = self.set_on() {
            set.asked.push(track);
        }
    }

    /// Row `index` is picked: what was put next by hand and is gone past
    /// still comes next, after it. Where the row is then. Not out of a mix,
    /// whose stream plays its rows in its order.
    fn keep_by_hand(&mut self, index: usize) -> usize {
        let by_hand = self.by_hand();
        let past = by_hand.start..by_hand.end.min(index);
        if past.is_empty() || index >= self.queue.len() || past.clone().any(|row| self.mixed(row).is_some()) {
            return index;
        }
        let kept: Vec<RemoteTrack> = self.queue.drain(past).collect();
        let index = index - kept.len();
        self.join_after(self.queue[index].id, ids(&kept));
        self.queue.splice(index + 1..index + 1, kept);
        self.queue_changed();
        index
    }

    /// Nothing was ever queued in it: a server's just started.
    fn is_fresh(&self) -> bool {
        self.queue.is_empty() && self.queue_version == 0
    }

    /// The row holding track `id`, the nearest to `index` when several do.
    fn nearest(&self, id: i64, index: usize) -> Option<usize> {
        (0..self.queue.len()).filter(|&row| self.queue[row].id == id).min_by_key(|row| row.abs_diff(index))
    }

    /// What this copy, the output `me`'s, has to say to `server`, the
    /// session as the server has it once the connection is back: that it
    /// played on, and where. The device making the sound knows best, and to
    /// take the server's word stopped the music and took it back to where
    /// the connection was lost. None when the server has it right, or
    /// another device plays now. `begun_here` when it was this device that
    /// replaced its own queue, with the connection gone, and nobody the
    /// server's. A server started again has lost the queue, which any copy of
    /// it not playing elsewhere gives back, paused or not. Another device may
    /// have been first to: the server then knows nothing of this one, or
    /// counts from less than it had, `again`, and what sounds here wins over
    /// what is paused there.
    ///
    /// A server that says how far it has `reached` does on top what others
    /// asked meanwhile, and is told whatever it has. An older one is told only
    /// when it is wrong, and nothing of a pause or of a track no longer in
    /// the queue, neither of which it could take.
    pub fn resume_of(&self, server: &Session, me: i64, begun_here: bool, again: bool) -> Option<Op> {
        if server.is_fresh() && !self.queue.is_empty() && self.output.is_none_or(|output| output == me) {
            return Some(Op::Restore { session: Box::new(self.clone()), over: begun_here, played: Vec::new() });
        }
        let known = server.reached.iter().any(|reached| reached.device == me);
        let over = again || (!known && !server.reached.is_empty());
        let taken = server.output.is_some_and(|output| output != me);
        if self.output != Some(me) || (taken && !(over && self.playing && !server.playing)) {
            return None;
        }
        let track = self.current()?;
        let same = server.current().is_some_and(|current| current.id == track.id);
        if !self.playing && (!known || over || (!server.playing && same && !begun_here)) {
            return None;
        }
        if begun_here {
            return Some(Op::Restore { session: Box::new(self.clone()), over: begun_here, played: Vec::new() });
        }
        if known || over {
            let row = Some(Box::new(track.clone()));
            return Some(Op::Resume { track: track.id, index: self.index, position: self.position, playing: self.playing, row, played: Vec::new(), over });
        }
        // Silent, it is still where the sound stopped, and the server's clock
        // ran on.
        let right = server.output == Some(me) && !self.trouble.as_ref().is_some_and(Trouble::holds_still) && server.playing && same;
        let index = server.nearest(track.id, self.index).filter(|_| !right)?;
        Some(Op::Resume { track: track.id, index, position: self.position, playing: true, row: None, played: Vec::new(), over: false })
    }

    /// The set playing, while it is and has not ended.
    fn set_on(&mut self) -> Option<&mut Playing> {
        self.set.as_mut().filter(|set| !set.ended)
    }

    /// See `lent`.
    fn unlend(&mut self) {
        self.endless &= !self.lent;
        self.lent = false;
    }

    fn mix(&mut self, on: bool) {
        self.mixed = on;
        if !on {
            self.mixing.clear();
            self.cuts.clear();
            self.cut_why.clear();
            self.unfit.clear();
            self.laid_for = 0;
        }
    }

    /// What Live was told is about the queue it was told of: another one
    /// plays as it was chosen, no track of it changed for a stronger one or
    /// one that mixes better. After a set it is not mixed either, which
    /// steering the set turns on.
    fn leave_live(&mut self) {
        self.endless &= !self.auto;
        self.auto = false;
        self.steer = None;
        self.steered_to = None;
        self.rehearsal = None;
        if self.set.take().is_some() {
            self.mix(false);
        }
    }

    /// See `Op::StartSet`.
    fn start_set(&mut self, mut playing: Playing, pieces: Vec<SetPiece>, at: usize, locked: Vec<i64>, from: i64) {
        self.parts.clear();
        self.rehearsal = None;
        self.forget_back();
        self.unlend();
        self.forget_edits();
        self.next.clear();
        self.what = None;
        self.queue_pieces(pieces);
        playing.last = self.queue.last().map(|track| track.id);
        playing.part = self.mean_laid();
        playing.played.clear();
        playing.asked.clear();
        playing.ended = false;
        playing.closing = None;
        playing.kept = None;
        // Locked as what a device puts in by hand is: never by the server.
        self.locked = if from != 0 { locked.into_iter().filter(|&id| self.holds(id)).collect() } else { Vec::new() };
        self.set = Some(playing);
        self.steer = None;
        self.steered_to = None;
        // `mixed` stays as it was: the mixer would join the set's pieces
        // across their seams and cuts, and the prepared renders go unused.
        if self.queue.is_empty() {
            self.index = 0;
            self.stop();
        } else {
            self.jump(at.min(self.queue.len() - 1), from);
        }
    }

    /// Make `pieces`, back to back, the queue, each a segment of its own.
    fn queue_pieces(&mut self, pieces: Vec<SetPiece>) {
        let mut seen = HashSet::new();
        self.groups.clear();
        let mut queue = Vec::new();
        for piece in pieces {
            let tracks = unduplicated(piece.tracks, &mut seen);
            if tracks.is_empty() {
                continue;
            }
            if let Some(kind) = piece.kind {
                self.group(kind, None, ids(&tracks));
            }
            queue.extend(tracks);
        }
        self.queue = queue;
        self.queue_changed();
    }

    /// Keep the set's record up to date after an op: it ends once the row
    /// playing is past its last row, else the track playing has played.
    fn note_played(&mut self) {
        let current = self.current().map(|track| track.id);
        let past = |session: &Session, last: i64| {
            session.queue.iter().position(|track| track.id == last).is_some_and(|row| row < session.index)
        };
        let ended = self.set.as_ref().and_then(|set| set.last).is_some_and(|last| past(self, last));
        // Gone past it by hand, it is after the one now playing.
        let closing = self.set.as_ref().and_then(|set| set.closing).map(|after| {
            let row = self.queue.iter().position(|track| track.id == after);
            current.filter(|_| row.is_none_or(|row| row < self.index)).unwrap_or(after)
        });
        let Some(set) = self.set_on() else { return };
        set.closing = closing;
        if ended {
            set.ended = true;
        } else if let Some(current) = current.filter(|id| !set.played.contains(id)) {
            set.played.push(current);
        }
    }

    /// Whether a row at or after the current one, still to come or playing,
    /// holds the track.
    pub fn to_come(&self, track_id: i64) -> bool {
        self.queue.iter().skip(self.index).any(|track| track.id == track_id)
    }

    /// Whether any row, played, playing or to come, holds the track.
    pub fn holds(&self, track_id: i64) -> bool {
        self.queue.iter().any(|track| track.id == track_id)
    }

    /// Pick `pick` in place of any for the same two tracks, when the queue
    /// holds both.
    fn set_pick(&mut self, pick: Pick) {
        if self.holds(pick.from) && self.holds(pick.to) {
            self.picks.retain(|old| (old.from, old.to) != (pick.from, pick.to));
            self.picks.push(pick);
        }
    }

    /// Forget the picks and pins of tracks that left the queue, replaced or
    /// taken out.
    fn forget_unqueued(&mut self) {
        let queued: HashSet<i64> = self.queue.iter().map(|track| track.id).collect();
        self.picks.retain(|pick| queued.contains(&pick.from) && queued.contains(&pick.to));
        self.pins.retain(|track| queued.contains(track));
        self.locked.retain(|track| queued.contains(track));
        self.parts.retain(|part| queued.contains(&part.track));
    }

    /// What of the row at `row` is heard, when that is not all of it.
    pub fn part_at(&self, row: usize) -> Option<&Part> {
        let id = self.queue.get(row)?.id;
        self.parts.iter().find(|part| part.track == id)
    }

    /// The second of its track the row at `row` starts at.
    fn starts_at(&self, row: usize) -> f64 {
        self.part_at(row).map_or(0.0, |part| part.from)
    }

    /// The second of its track the row at `row` ends at, when it is known.
    pub fn ends_at(&self, row: usize) -> Option<f64> {
        let last = self.set.as_ref().filter(|set| !set.ended).and_then(|set| set.closing);
        if last.is_some() && last == self.queue.get(row).map(|track| track.id) {
            return self.closing_length();
        }
        self.part_at(row).map(|part| part.until).or_else(|| self.length(row))
    }

    /// What a device puts in by hand is heard whole, a dig's too: `tracks`, but
    /// for the one playing.
    fn hear_whole(&mut self, tracks: &[RemoteTrack], from: i64) {
        let playing = self.current().map(|track| track.identity());
        let by_hand: HashSet<TrackIdentity> = tracks.iter().map(|track| track.identity()).filter(|_| from != 0).collect();
        let ids: HashSet<i64> = self.queue.iter().filter(|track| by_hand.contains(&track.identity()) && Some(track.identity()) != playing).map(|track| track.id).collect();
        self.parts.retain(|part| !ids.contains(&part.track));
    }

    /// See `Op::Dig`.
    fn dig(&mut self, tracks: Vec<RemoteTrack>, parts: Vec<Part>, what: What, recipe: Recipe, from: i64) {
        self.set_aside();
        self.groups.clear();
        self.leave_live();
        // A part is heard as it is, not mixed into the next.
        self.mix(false);
        self.forget_edits();
        self.next.clear();
        (self.endless, self.lent) = (true, true);
        let tracks = unduplicated(tracks, &mut HashSet::new());
        self.group(GroupKind::Generated { recipe }, None, ids(&tracks));
        self.what = Some(what);
        self.queue = tracks;
        self.parts = parts;
        self.queue_changed();
        self.index = 0;
        if self.queue.is_empty() {
            self.stop();
        } else {
            self.jump(0, from);
        }
    }

    /// Keep what plays, for what takes its place now to come back to: not a
    /// night, nor another dig or rehearsal, which keep what was before them.
    fn set_aside(&mut self) {
        if self.what.as_ref().is_some_and(|what| matches!(what.kind, Kind::Dig | Kind::Rehearsal { .. })) {
            return;
        }
        self.forget_back();
        let live = self.set.as_ref().is_some_and(|set| !set.ended);
        if let Some(what) = self.what_plays().filter(|_| !live && self.is_busy()) {
            self.back_to = Some(what.name);
            self.back = Some(Box::new(self.clone()));
        }
    }

    fn forget_back(&mut self) {
        self.back_to = None;
        self.back = None;
    }

    /// See `Op::Back`. Nothing on a copy that never saw what it was: the
    /// server's comes.
    fn go_back(&mut self, from: i64) {
        let Some(back) = self.back.take() else { return };
        let now = std::mem::take(self);
        *self = Session {
            version: now.version,
            queue_version: now.queue_version + 1,
            cue: now.cue + 1,
            output: now.output,
            devices: now.devices,
            volume: now.volume,
            reached: now.reached,
            unheard: now.unheard,
            chosen: now.chosen,
            crate_tracks: now.crate_tracks,
            back_to: None,
            back: None,
            trouble: None,
            // The room as it is now, with whose what comes back was.
            room: now.room.map(|room| match back.room.clone() {
                Some(was) => {
                    let since = room.added.into_iter().filter(|(track, _)| !was.added.iter().any(|(known, _)| known == track));
                    let people = room.people.into_iter().filter(|(id, _)| !was.people.iter().any(|(known, _)| known == id));
                    InRoom { host: was.host, added: was.added.iter().copied().chain(since).collect(), people: was.people.iter().cloned().chain(people).collect(), ..room }
                }
                None => room,
            }),
            ..*back
        };
        self.forget_edits();
        self.undone = None;
        if self.playing && self.output.is_none() {
            self.output = self.claimant(from);
            self.playing = self.output.is_some();
        }
    }

    /// Keep `steered_to` on the row it was on, `row` of the queue `old`,
    /// when its track left the queue: on the track that took its place, the
    /// last put in when fewer were; on the row before when none did and
    /// that row is still to come or playing; else nowhere.
    fn follow_steered(&mut self, row: usize, old: &[i64]) {
        if self.steered_to.is_none_or(|to| self.holds(to)) {
            return;
        }
        self.steered_to = self.followed(row, old);
    }

    /// The track now on the row `row` of the queue `old` held, its own
    /// track having left the queue, as `follow_steered` says.
    fn followed(&self, row: usize, old: &[i64]) -> Option<i64> {
        let now = |id: i64| self.queue.iter().position(|track| track.id == id);
        let (old_prev, new_prev) = (0..row).rev().find_map(|at| now(old[at]).map(|new| (at, new)))?;
        // Where what followed it, still queued, is now: the rows between are
        // what took its place.
        let next = (row + 1..old.len()).find_map(|at| now(old[at])).filter(|&new| new > new_prev).unwrap_or(self.queue.len());
        let same = new_prev + (row - old_prev);
        if same < next {
            Some(self.queue[same].id)
        } else if new_prev + 1 < next {
            Some(self.queue[next - 1].id)
        } else {
            (new_prev >= self.index).then(|| self.queue[new_prev].id)
        }
    }

    /// Why `track`, queued already, stays where it is when put `next`, or
    /// else added to the end: words to go after its title. `None` when it
    /// goes there, moved or not queued yet.
    pub fn stays(&self, track: &RemoteTrack, next: bool) -> Option<&'static str> {
        let row = self.row_of(track)?;
        if next && row == self.index + 1 {
            return Some("plays next already");
        }
        self.stays_at(row, next)
    }

    /// The row that holds `track`'s recording, under whichever id.
    pub fn row_of(&self, track: &RemoteTrack) -> Option<usize> {
        let identity = track.identity();
        self.queue.iter().position(|queued| queued.identity() == identity)
    }

    fn rows_by_identity(&self) -> HashMap<TrackIdentity, usize> {
        self.queue.iter().enumerate().map(|(row, track)| (track.identity(), row)).collect()
    }

    /// `stays`, of the track at `row`, but for one right after the track
    /// playing, which a list put next takes along.
    fn stays_at(&self, row: usize, next: bool) -> Option<&'static str> {
        if row == self.index {
            return Some("is playing now");
        }
        if row < self.index {
            // Out from before the one playing, that one would no longer
            // follow its stream, nor be mixed into the next.
            let leads_in = row + 1 == self.index && self.streamed(self.index).is_some_and(|playing| playing.cue > 0);
            return (!next && leads_in).then_some("was just mixed into this one, add it again when this one is over");
        }
        if !next {
            return Some("is in the queue already");
        }
        if self.by_hand().contains(&row) {
            return Some("plays next already");
        }
        if self.mixed(row).is_some() {
            return Some("is in a mix further on, and moving it would break the mix");
        }
        let ends_set = self.set.as_ref().is_some_and(|set| !set.ended && set.last == Some(self.queue[row].id));
        ends_set.then_some("ends the set that is playing")
    }

    /// `tracks` to put `next`, or else at the end, each once, without those
    /// that stay where they are, see `stays`. The rows of the others are
    /// taken out of the queue and given as they were, picks and pins knowing
    /// them by those ids.
    fn take_again(&mut self, tracks: Vec<RemoteTrack>, next: bool) -> Vec<RemoteTrack> {
        let rows = self.rows_by_identity();
        let mut seen = HashSet::new();
        let mut taken = HashSet::new();
        let mut going = Vec::new();
        for track in tracks {
            let row = rows.get(&track.identity()).copied();
            if !seen.insert(track.identity()) || row.is_some_and(|row| self.stays_at(row, next).is_some()) {
                continue;
            }
            taken.extend(row);
            going.push(row.map_or(track, |row| self.queue[row].clone()));
        }
        self.index -= taken.iter().filter(|&&row| row < self.index).count();
        let mut row = 0;
        self.queue.retain(|_| {
            row += 1;
            !taken.contains(&(row - 1))
        });
        going
    }

    /// Lock the track, see `Session::locked`.
    fn lock(&mut self, track: i64) {
        if !self.locked.contains(&track) {
            self.locked.push(track);
        }
    }

    /// Lock what a device adds when it is exactly one track.
    fn lock_by_hand(&mut self, added: &[RemoteTrack], from: i64) {
        if let [only] = added {
            if from != 0 {
                self.lock(only.id);
            }
        }
    }

    /// The last row that is locked by time at `position` seconds into the
    /// current track: the next one, or the one after while the next is being
    /// mixed into at that moment, or the last that starts within `LOCK_AHEAD` seconds. A
    /// row of unknown length counts for `UNKNOWN_LENGTH`.
    pub fn lock_row(&self, position: f64) -> usize {
        let last = self.queue.len().saturating_sub(1);
        let mut row = self.index + if self.mixing_out_at(position) { 2 } else { 1 };
        for (at, start) in (self.index..=last).zip(self.row_starts(position)) {
            if start > LOCK_AHEAD {
                break;
            }
            row = row.max(at);
        }
        row.min(last)
    }

    /// When each row from the one playing starts, in seconds from now, at
    /// `position` seconds into it, and last when the queue ends: each row
    /// played for its length, see `length`, one of unknown length counting
    /// for `UNKNOWN_LENGTH`. What the keepers' windows, the lock row and a
    /// request's gaps are measured by. Empty for an empty queue.
    pub fn row_starts(&self, position: f64) -> Vec<f64> {
        if self.index >= self.queue.len() {
            return Vec::new();
        }
        let mut start = -position;
        let mut starts = vec![start];
        for row in self.index..self.queue.len() {
            start += self.length(row).unwrap_or(UNKNOWN_LENGTH);
            starts.push(start);
        }
        starts
    }

    /// Whether the row is one a keeper must not change: locked by time, see
    /// `lock_row`, or held by hand.
    pub fn is_locked(&self, row: usize, position: f64) -> bool {
        row <= self.lock_row(position) || self.held_by_hand(row)
    }

    /// Whether the row plays from its mix segment's stream while the queue
    /// is not mixed, so that a keeper changing it would break the stream
    /// into whole plays with nothing to lay them out again, see `mixed`.
    /// Its neighbours outside the segment are free: the segment's first
    /// and last tracks follow their plan whatever is either side of it.
    pub fn holds_mix(&self, row: usize) -> bool {
        !self.mixed && self.mixed(row).is_some()
    }

    /// How long the rows that have a stream are heard, on average.
    fn mean_laid(&self) -> Option<f64> {
        let laid: Vec<f64> = (0..self.queue.len()).filter_map(|row| Some(self.streamed(row)?.length())).collect();
        (!laid.is_empty()).then(|| laid.iter().sum::<f64>() / laid.len() as f64)
    }

    /// `row_starts` as far as a night can be told ahead: in a mixed queue, a
    /// row no stream has yet counts for as long as the set's were prepared to
    /// be heard, or those that have one are, on average, being cut into the
    /// next as they are. And whether any was so counted.
    pub fn night_starts(&self, position: f64) -> (Vec<f64>, bool) {
        let prepared = self.set.as_ref().and_then(|set| set.part);
        let Some(mean) = prepared.or_else(|| self.mean_laid()).filter(|_| self.mixed) else {
            return (self.row_starts(position), false);
        };
        let mut guessed = false;
        let mut start = -position;
        let mut starts = vec![start];
        for row in self.index..self.queue.len() {
            start += match self.streamed(row) {
                Some(streamed) => streamed.length(),
                None if self.cuts.contains(&self.queue[row].id) || row == self.index => self.length(row).unwrap_or(mean),
                None => {
                    guessed = true;
                    mean.min(self.length(row).unwrap_or(mean))
                }
            };
            starts.push(start);
        }
        (starts, guessed)
    }

    /// The track the set would end after, asked to at `position` of the one
    /// playing: that one, or the one coming in, which is heard already.
    pub fn would_end_after(&self, position: f64) -> Option<&RemoteTrack> {
        let row = self.index + usize::from(self.mixing_out_at(position));
        self.queue.get(row).or(self.current())
    }

    /// How long the track the set is to end after plays: to its own end, not
    /// only its part of the stream, which stops where the next comes in.
    pub fn closing_length(&self) -> Option<f64> {
        let row = self.queue.iter().position(|track| Some(track.id) == self.set.as_ref().and_then(|set| set.closing))?;
        let itself = self.streamed(row).and_then(|streamed| {
            let (at, rate) = streamed.render.cues.get(streamed.cue)?.own?;
            Some(at + self.queue[row].duration? as f64 * rate - streamed.start)
        });
        itself.or(self.length(row))
    }

    /// Whether the row's track was put in by hand: locked, pinned, or the
    /// start or end of a way picked.
    pub fn held_by_hand(&self, row: usize) -> bool {
        self.queue.get(row).is_some_and(|track| {
            self.locked.contains(&track.id)
                || self.pins.contains(&track.id)
                || self.picks.iter().any(|pick| pick.from == track.id || pick.to == track.id)
        })
    }

    /// See `Op::Undo`. The entry's ops are tried on a copy, each against the
    /// queue as the ones before it left it, and the copy kept only when
    /// every one of them was taken.
    fn undo_last(&mut self, from: i64) {
        // A device's copy without the whole stack leaves it to the server,
        // whose answer says what it came to.
        if self.undo.len() < self.undo_len {
            return;
        }
        let Some(entry) = self.undo.pop() else {
            self.undone = Some("nothing to undo".into());
            return;
        };
        self.undo_len = self.undo.len();
        self.undo_top = self.undo.last().map(|entry| entry.label.clone());
        let held = entry.expect.iter().all(|&(row, id)| self.queue.get(row).is_some_and(|track| track.id == id));
        if !held {
            self.undone = Some(format!("can't undo {}: the queue has changed since", entry.label));
            return;
        }
        let mut undone = self.clone();
        let [next, asked] = self.marks();
        for op in entry.ops {
            let queue_version = undone.queue_version;
            let why = match undone.refuses(&op) {
                Some(why) => Some(why),
                None => undone.apply(op, queue_version, from).err().map(|Stale| QUEUE_CHANGED),
            };
            if let Some(why) = why {
                self.undone = Some(format!("can't undo {}: {why}", entry.label));
                return;
            }
        }
        undone.next = entry.marks[0].undone(next);
        undone.next.retain(|&track| undone.queue.iter().skip(undone.index).any(|queued| queued.id == track));
        if let Some(set) = &mut undone.set {
            set.asked = entry.marks[1].undone(asked);
            set.asked.retain(|&track| undone.queue.iter().any(|queued| queued.id == track));
        }
        undone.undone = Some(format!("undone: {}", entry.label));
        *self = undone;
    }

    /// Why an undo's `op` is refused, if it is: it would change the track
    /// playing or where it is, or the next one while the stream is mixing
    /// into it, it names a row played or not there, or it is not an edit, an
    /// undo or the server's own say.
    fn refuses(&self, op: &Op) -> Option<&'static str> {
        let length = self.queue.len();
        let heard = |row: usize| row == self.index || (row == self.index + 1 && self.mixing_out());
        let row = |row: usize| match row {
            row if heard(row) => Some(WOULD_CHANGE_PLAYING),
            row if row < self.index || row >= length => Some(QUEUE_CHANGED),
            _ => None,
        };
        match op {
            Op::Load { .. } | Op::Dig { .. } | Op::Whole | Op::Back | Op::Clear | Op::Jump { .. } | Op::Step { .. } | Op::Ended { .. } | Op::Seek { .. } | Op::Resume { .. } | Op::Restore { .. } => Some(WOULD_CHANGE_PLAYING),
            op if !op.undo_could_make() => Some(NOT_AN_UNDO),
            Op::Remove { at } => row(*at),
            // Only a played track put next goes back this way.
            Op::Move { from, to } => row(*from).or((*to > self.index).then_some(QUEUE_CHANGED)),
            // Put in at the end, after the track playing.
            Op::Place { at, replace: false, .. } if *at == length && *at > self.index => None,
            Op::Place { at, .. } => row(*at),
            Op::Section { kind, replace, .. } => self.changes_heard(kind, *replace).then_some(WOULD_CHANGE_PLAYING),
            Op::Fill { from, to, tracks, kind } => self.fill_refused(*from, *to, tracks, kind.as_ref()),
            _ => None,
        }
    }

    /// Why a fill between rows `from` and `to` is refused, if it is, see
    /// `Op::Fill`: a row it replaces is being heard, or the way out of the
    /// track playing is when it fills right after it, else it names a row
    /// played or not there, or rows the wrong way round, or it is a mix one
    /// of whose tracks the queue holds outside the rows it replaces: its
    /// stream would play a track its rows leave out.
    fn fill_refused(&self, from: usize, to: usize, tracks: &[RemoteTrack], kind: Option<&GroupKind>) -> Option<&'static str> {
        if to <= from || to >= self.queue.len() {
            return Some(QUEUE_CHANGED);
        }
        if matches!(kind, Some(GroupKind::Mix(_))) {
            let kept = self.kept_by_fill(from, to);
            if tracks.iter().any(|track| kept.contains(&track.identity())) {
                return Some(QUEUE_CHANGED);
            }
        }
        let heard = |row: usize| row == self.index || (row == self.index + 1 && self.mixing_out());
        if (from + 1..to).any(heard) || (from == self.index && self.mixing_out()) {
            return Some(WOULD_CHANGE_PLAYING);
        }
        (from < self.index).then_some(QUEUE_CHANGED)
    }

    /// Whether the stream the track playing plays from is mixing it out
    /// into the next row, whose way in is then being heard.
    fn mixing_out(&self) -> bool {
        self.mixing_out_at(self.position)
    }

    /// `mixing_out`, at `position` seconds into the track playing.
    fn mixing_out_at(&self, position: f64) -> bool {
        self.streamed(self.index).is_some_and(|streamed| {
            let at = streamed.start + position.clamp(0.0, streamed.length());
            streamed.render.open_from(at) > streamed.cue
        })
    }

    /// Whether a mix planned anew in place of mix `replace` changes the way
    /// out of a track the mix has already moved on past, which would cut
    /// into what is being heard: the same check an edit to a mix makes
    /// before it is sent, see `Session::mix_open_from`.
    fn changes_heard(&self, kind: &GroupKind, replace: Option<u64>) -> bool {
        let (GroupKind::Mix(new), Some(group)) = (kind, replace) else {
            return false;
        };
        let Some(GroupKind::Mix(old)) = self.groups.iter().find(|candidate| candidate.id == group).map(|group| &group.kind) else {
            return false;
        };
        let Some(changed) = first_change(&old.plan(), &new.plan()) else {
            return false;
        };
        self.mix_open_from(group, old).is_some_and(|open| open > changed)
    }

    /// The group the track with this id is in.
    pub fn group_of(&self, track_id: i64) -> Option<&Group> {
        self.groups.iter().find(|group| group.tracks.contains(&track_id))
    }

    /// Make `tracks` a group of `kind`, or add them to `into` when it is
    /// still around. A track is in one group at most, so they leave any
    /// other.
    fn group(&mut self, kind: GroupKind, into: Option<u64>, tracks: Vec<i64>) {
        self.ungroup(&tracks);
        match into.and_then(|id| self.groups.iter_mut().find(|group| group.id == id)) {
            Some(group) => {
                group.kind = kind;
                group.tracks.extend(tracks);
            }
            None if !tracks.is_empty() => {
                let id = self.fresh_group_id();
                self.groups.push(Group { id, kind, tracks, continued: false });
            }
            None => {}
        }
    }

    /// Take `tracks` out of whatever groups they are in.
    fn ungroup(&mut self, tracks: &[i64]) {
        let leaving: HashSet<i64> = tracks.iter().copied().collect();
        for group in &mut self.groups {
            group.tracks.retain(|id| !leaving.contains(id));
        }
    }

    /// Put `tracks` in the group of track `after`, right after it among its
    /// members, taking them out of any other: what a track put next does,
    /// see `Op::PlayNext`. Nothing when `after` is in no group, the tracks
    /// being left to `adopt` then.
    fn join_after(&mut self, after: i64, tracks: Vec<i64>) {
        self.ungroup(&tracks);
        if let Some(group) = self.groups.iter_mut().find(|group| group.tracks.contains(&after)) {
            let at = group.tracks.iter().position(|id| *id == after).map_or(group.tracks.len(), |p| p + 1);
            group.tracks.splice(at..at, tracks);
        }
    }

    /// An id no group has: the op's own, as ids always were, unless an op
    /// makes more than one, as `adopt` can.
    fn fresh_group_id(&self) -> u64 {
        let taken = self.groups.iter().map(|group| group.id + 1).max().unwrap_or(0);
        (self.version + 1).max(taken)
    }

    /// Forget members that left the queue, and groups left with none, then
    /// put every track that is in no group into one, see `adopt`.
    fn tidy_groups(&mut self) {
        let queued: HashSet<i64> = self.queue.iter().map(|track| track.id).collect();
        for group in &mut self.groups {
            group.tracks.retain(|id| queued.contains(id));
        }
        self.groups.retain(|group| !group.tracks.is_empty());
        self.adopt();
    }

    /// Every run of tracks in no group joins the `Added` segment just
    /// before it, or else becomes one. One rule for everything that adds a
    /// track without saying what made it, an add to queue, a queue loaded
    /// from a list, a play next with nothing playing in a segment, and for
    /// sessions from before every track had a segment. A play next joins
    /// the segment of the track playing before it gets here, see
    /// `Op::PlayNext`.
    fn adopt(&mut self) {
        let grouped: HashSet<i64> = self.groups.iter().flat_map(|group| group.tracks.iter().copied()).collect();
        let mut at = 0;
        while at < self.queue.len() {
            if grouped.contains(&self.queue[at].id) {
                at += 1;
                continue;
            }
            let end = (at..self.queue.len()).find(|&i| grouped.contains(&self.queue[i].id)).unwrap_or(self.queue.len());
            let stray: Vec<i64> = self.queue[at..end].iter().map(|track| track.id).collect();
            let before = at.checked_sub(1).map(|i| self.queue[i].id);
            match before.and_then(|id| self.groups.iter_mut().find(|group| group.tracks.contains(&id))) {
                Some(group) if group.kind == GroupKind::Added => group.tracks.extend(stray),
                _ => {
                    let id = self.fresh_group_id();
                    self.groups.push(Group { id, kind: GroupKind::Added, tracks: stray, continued: false });
                }
            }
            at = end;
        }
    }

    /// The queue as its segments: each run of rows of one group, in queue
    /// order, with how far along that group is. A group whose rows were
    /// pulled apart shows as several runs, each with the group's progress.
    pub fn segments(&self) -> Vec<Segment> {
        let group_at: Vec<Option<&Group>> = self.queue.iter().map(|track| self.group_of(track.id)).collect();
        let mut out: Vec<Segment> = Vec::new();
        for (row, group) in group_at.iter().enumerate() {
            let Some(group) = group else { continue };
            match out.last_mut() {
                Some(last) if last.group == group.id && last.rows.end == row => last.rows.end = row + 1,
                _ => out.push(Segment { group: group.id, rows: row..row + 1, ..Segment::default() }),
            }
        }
        for segment in &mut out {
            let members: Vec<usize> = group_at
                .iter()
                .enumerate()
                .filter(|(_, group)| group.is_some_and(|group| group.id == segment.group))
                .map(|(row, _)| row)
                .collect();
            segment.total = members.len();
            segment.played = members.iter().filter(|&&row| row < self.index).count();
            segment.playing = members.contains(&self.index);
            segment.length = if segment.playing { self.length(self.index) } else { None };
            // What is left, the current track's remainder included.
            let lengths: Vec<Option<f64>> = members.iter().filter(|&&row| row >= self.index).map(|&row| self.length(row)).collect();
            segment.seconds_left = lengths.iter().flatten().sum::<f64>()
                - if segment.playing { self.position.min(segment.length.unwrap_or(0.0)) } else { 0.0 };
            segment.timed = lengths.iter().all(Option::is_some);
        }
        out
    }

    /// Whether the row at `row` plays from its mix's stream, and where.
    ///
    /// It does when it is one of a mix's tracks and still follows the plan
    /// both ways: the row before it is the track before it in the plan,
    /// unless it is the first of the mix the queue holds, and the row after
    /// it the track after it, unless it is the last. A row moved, or next to
    /// one moved or removed, plays as a plain track instead, whole, since
    /// its part of the stream would carry its old neighbours into and out of
    /// it.
    pub fn mixed(&self, row: usize) -> Option<Mixed> {
        mixed_at(&self.queue, &self.groups, row)
    }

    /// Where the row at `row` plays from, when it is a part of a rendered
    /// stream: a run of the mixed queue that holds it in its order, see
    /// `mixing`, or else its mix segment, see `mixed`. A run laid over a mix
    /// segment's rows carries the segment's plan on from its first track, so
    /// it sounds as the segment's own stream does up to where it goes on
    /// differently, and the player goes from one to the other as it does
    /// for an edit.
    pub fn streamed(&self, row: usize) -> Option<Streamed<'_>> {
        streamed_at(&self.queue, &self.groups, &self.mixing, row)
    }

    /// The render of the stream named `anchor`, see `anchor_of`, as the
    /// session has it now: the current row's, when it plays from that
    /// stream, else a run's or a mix segment's that starts with that track.
    pub fn render_for(&self, anchor: i64) -> Option<&MixSegment> {
        if let Some(streamed) = self.streamed(self.index).filter(|streamed| streamed.anchor() == anchor) {
            return Some(streamed.render);
        }
        let segments = self.groups.iter().filter_map(|group| match &group.kind {
            GroupKind::Mix(mix) => Some(mix),
            _ => None,
        });
        self.mixing.iter().chain(segments).find(|render| anchor_of(render) == anchor)
    }

    /// How the row at `row` goes into the next while the queue is mixed:
    /// mixed, cut, or not known yet, the server not having got there.
    pub fn join(&self, row: usize) -> Option<Join> {
        join_at(&self.queue, &self.mixing, &self.cuts, row)
    }

    /// How the row at `row` goes on into the next, `None` past the queue's
    /// second-last row: the one reader of a gap, for the app's timeline and
    /// Live and for Auto.
    ///
    /// Mixed, by the way the stream says, when the two play one after the
    /// other from one stream, a run of the mixed queue or a mix segment
    /// that plans them so, see `streamed`. Else played whole into it when
    /// the queue is not mixed, or cut, and why, when the mixer said so.
    /// What the mixer lays out, its runs and cuts, holds only for the queue
    /// it was laid out for, see `laid_for`: after an edit such a gap reads
    /// `Waiting` until it lays the queue out again, as one it has not got to
    /// does. All but the way out of the row playing, which the player goes
    /// on with meanwhile. A mix segment's plan is its own, and holds.
    pub fn gap(&self, row: usize) -> Option<Gap<'_>> {
        let track = self.queue.get(row)?;
        self.queue.get(row + 1)?;
        let laid = self.laid_for == self.queue_version || row == self.index;
        if let (Some(here), Some(next)) = (self.streamed(row), self.streamed(row + 1)) {
            if std::ptr::eq(here.render, next.render) && next.cue == here.cue + 1 {
                let run = self.mixing.iter().any(|run| std::ptr::eq(run, here.render));
                return Some(if run && !laid { Gap::Waiting } else { Gap::Mixed(here.render.ways.get(here.cue)) });
            }
        }
        Some(if !self.mixed {
            Gap::Whole
        } else if laid && self.cuts.contains(&track.id) {
            Gap::Cut(self.cut_why.iter().find(|(id, _)| *id == track.id).map_or(CutWhy::Unknown, |(_, why)| *why))
        } else {
            Gap::Waiting
        })
    }

    /// How long the row at `row` plays for, see `length_at`.
    pub fn length(&self, row: usize) -> Option<f64> {
        length_at(&self.queue, &self.groups, &self.mixing, row)
    }

    /// Where the current track is at second `at` of mix `group`'s stream,
    /// when it has a part of that stream. Asked by the output playing the
    /// stream, which may go on doing so for a track that has stopped
    /// following the plan while it played.
    pub fn place_in_mix(&self, group: u64, at: f64) -> Option<InMix> {
        let GroupKind::Mix(mix) = &self.groups.iter().find(|candidate| candidate.id == group)?.kind else {
            return None;
        };
        mix.place(self.current()?.id, at)
    }

    /// Where the current track is in mix `group`'s stream, when it plays
    /// from it: the start of its part and how far into that the session is.
    pub fn stream_at(&self, group: u64) -> Option<f64> {
        let mixed = self.mixed(self.index).filter(|mixed| mixed.group == group)?;
        Some(mixed.start + self.position.clamp(0.0, mixed.length()))
    }

    fn members(&self, group: u64) -> HashSet<i64> {
        self.groups
            .iter()
            .find(|candidate| candidate.id == group)
            .map(|group| group.tracks.iter().copied().collect())
            .unwrap_or_default()
    }

    /// See `Op::Section`.
    fn section(&mut self, tracks: Vec<RemoteTrack>, kind: GroupKind, replace: Option<u64>, from: i64) {
        if self.changes_heard(&kind, replace) {
            return;
        }
        if self.queue.is_empty() {
            let tracks = unduplicated(tracks, &mut HashSet::new());
            if !tracks.is_empty() {
                self.groups.clear();
                self.group(kind, None, ids(&tracks));
                self.queue = tracks;
                self.queue_changed();
                self.jump(0, from);
            }
            return;
        }

        let index = self.index.min(self.queue.len() - 1);
        let into = replace.filter(|group| self.groups.iter().any(|candidate| candidate.id == *group));
        let old = into.map(|group| self.members(group)).unwrap_or_default();
        // A new list never takes a track from another segment: what is
        // queued already stays where it is, and the list goes without it.
        // Only the rows still to come of the group it replaces make way. A
        // mix is the exception: its stream plays its tracks in its order, so
        // a row of it left elsewhere would break it in two, and a track added
        // to a mix from the queue is moved into it.
        let mut leaving = old.clone();
        if matches!(kind, GroupKind::Mix(_)) {
            leaving.extend(tracks.iter().map(|track| track.id));
        }
        let staying: Vec<RemoteTrack> = self
            .queue
            .iter()
            .enumerate()
            .filter(|&(row, track)| row <= index || !leaving.contains(&track.id))
            .map(|(_, track)| track.clone())
            .collect();
        let new = unduplicated(tracks, &mut identities(&staying));
        // A mix with no rows still to come, its last the one playing or one
        // played, goes on right after it: its stream plays on from there,
        // and what it takes back, cut off as a mix of its own, was there.
        let ended = matches!(kind, GroupKind::Mix(_)) && self.queue[..=index].iter().any(|track| old.contains(&track.id));

        let upcoming = self.queue.split_off(index + 1);
        let at = upcoming
            .iter()
            .position(|track| old.contains(&track.id))
            .unwrap_or_else(|| if ended { 0 } else { self.landing(&upcoming) });
        let keep = |tracks: &[RemoteTrack]| -> Vec<RemoteTrack> {
            tracks
                .iter()
                .filter(|track| !leaving.contains(&track.id))
                .cloned()
                .collect()
        };
        let new = self.with_strays(&upcoming[at..], |id| old.contains(&id), new);
        let mut placed = keep(&upcoming[..at]);
        placed.extend(new.iter().cloned());
        placed.extend(keep(&upcoming[at..]));
        self.queue.extend(placed);
        // The old rows still to come have left the queue, and leave the
        // group with it, below; the played ones stay in it.
        self.group(kind, into, ids(&new));
        self.queue_changed();
    }

    /// `new`, which takes the place of those of `rows` that are `leaving`,
    /// with the strays among them, see `is_stray`, kept: each after the track
    /// it followed, or as many rows in when that one goes. What someone asked
    /// for stays when the list around it is planned anew.
    fn with_strays(&self, rows: &[RemoteTrack], leaving: impl Fn(i64) -> bool, mut new: Vec<RemoteTrack>) -> Vec<RemoteTrack> {
        let old: Vec<&RemoteTrack> = rows.iter().filter(|track| leaving(track.id)).collect();
        for (row, stray) in old.iter().enumerate().filter(|(_, track)| self.is_stray(track.id)) {
            let position = |id: i64| new.iter().position(|track| track.id == id);
            if position(stray.id).is_some() {
                continue;
            }
            let at = match row.checked_sub(1) {
                Some(before) => position(old[before].id).map_or(row.min(new.len()), |at| at + 1),
                None => 0,
            };
            new.insert(at, (*stray).clone());
        }
        new
    }

    /// Whether the track was put by hand into a segment something else made:
    /// it is in a mix whose plan does not have it, a request say, or locked
    /// in a generated list.
    fn is_stray(&self, track_id: i64) -> bool {
        self.group_of(track_id).is_some_and(|group| match &group.kind {
            GroupKind::Mix(mix) => mix.span_of(track_id).is_none(),
            GroupKind::Generated { .. } => self.locked.contains(&track_id),
            _ => false,
        })
    }

    /// Where in `upcoming` a new generated group goes: after the last
    /// generated one or mix still to come, or else after the rest of the
    /// group playing, unless that is one added by hand.
    fn landing(&self, upcoming: &[RemoteTrack]) -> usize {
        let generated: HashSet<i64> = self
            .groups
            .iter()
            .filter(|group| matches!(group.kind, GroupKind::Generated { .. } | GroupKind::Mix(_)))
            .flat_map(|group| group.tracks.iter().copied())
            .collect();
        if let Some(last) = upcoming.iter().rposition(|track| generated.contains(&track.id)) {
            return last + 1;
        }
        // What was added by hand is not a whole to finish first: a new list
        // goes right after the current track, as it did when those tracks
        // were in no group at all.
        match self.current().and_then(|track| self.group_of(track.id)) {
            Some(playing) if playing.kind != GroupKind::Added => {
                upcoming.iter().take_while(|track| playing.tracks.contains(&track.id)).count()
            }
            _ => 0,
        }
    }

    /// The last row of a group's, in queue order.
    fn last_row_of(&self, group: u64) -> Option<usize> {
        let members = self.members(group);
        self.queue.iter().rposition(|track| members.contains(&track.id))
    }

    /// See `Op::Extend`.
    fn extend(&mut self, group: u64, tracks: Vec<RemoteTrack>) {
        let Some(last) = self.last_row_of(group) else { return };
        let tracks = unduplicated(tracks, &mut identities(&self.queue));
        if tracks.is_empty() {
            return;
        }
        let new = ids(&tracks);
        self.queue.splice(last + 1..last + 1, tracks);
        if let Some(group) = self.groups.iter_mut().find(|candidate| candidate.id == group) {
            group.tracks.extend(new);
        }
        self.queue_changed();
    }

    /// `tracks` as a new segment of `kind` right after row `after`, see
    /// `Op::Carry` and `Op::After`. A mix's stream plays its tracks in its
    /// order, so it takes the rows of them still to come from wherever they
    /// are; anything else leaves out what is queued already.
    fn put_after(&mut self, after: usize, tracks: Vec<RemoteTrack>, kind: GroupKind, continued: bool) {
        let Some(anchor) = self.queue.get(after).map(|track| track.id) else { return };
        let length = self.queue.len();
        if matches!(kind, GroupKind::Mix(_)) {
            let taking: HashSet<i64> = tracks.iter().map(|track| track.id).filter(|id| *id != anchor).collect();
            let index = self.index;
            let mut row = 0;
            // Only rows after the current one go, so it keeps its index.
            self.queue.retain(|track| {
                row += 1;
                row - 1 <= index || !taking.contains(&track.id)
            });
        }
        let tracks = unduplicated(tracks, &mut identities(&self.queue));
        let Some(at) = self.queue.iter().position(|track| track.id == anchor) else { return };
        if tracks.is_empty() && self.queue.len() == length {
            return;
        }
        if !tracks.is_empty() {
            self.group(kind, None, ids(&tracks));
            if let Some(group) = self.groups.last_mut() {
                group.continued = continued;
            }
            self.queue.splice(at + 1..at + 1, tracks);
        }
        self.queue_changed();
    }

    /// What an endless queue needs next: when it is on and three tracks or
    /// fewer are left after the current one, how it goes on from its last
    /// track, see `onward`; five for a mix to be joined onto, see
    /// `MIX_AHEAD`. Nothing when the queue is empty, there being nothing to
    /// go on from.
    pub fn wants_more(&self) -> Option<Onward> {
        if !self.endless || self.queue.is_empty() {
            return None;
        }
        let left = self.queue.len().saturating_sub(self.index + 1);
        let onward = self.onward(self.queue.len() - 1)?;
        let ahead = if onward.carry == Carry::JoinMix { MIX_AHEAD } else { ENDLESS_AHEAD };
        (left <= ahead).then_some(onward)
    }

    /// How the queue goes on after its row `row`, as an endless queue does
    /// after its last and a segment's extend after its own: in the mode of
    /// the last generated list or mix up to that row, in queue order, from
    /// that row's track. An album or tracks added by hand after it change
    /// nothing, and so a radio goes on as radio, a list of neighbours as the
    /// track's neighbours, and a wave, an excursion, a favourites radio, an
    /// artist radio, a mood or a drift as they do; a path, whose destination
    /// is behind it, as radio, and so does a queue that has neither. A mix
    /// goes on mixing: joined onto when that track is its last, otherwise as
    /// a new mix after it.
    pub fn onward(&self, row: usize) -> Option<Onward> {
        let from = self.queue.get(row)?.id;
        let navigation = self.queue[..=row].iter().rev().find_map(|track| {
            self.group_of(track.id)
                .filter(|group| matches!(group.kind, GroupKind::Generated { .. } | GroupKind::Mix(_)))
        });
        let carry = match navigation.map(|group| &group.kind) {
            Some(GroupKind::Generated { recipe }) => Carry::Generate(recipe.carried_on(from)),
            Some(GroupKind::Mix(mix)) => {
                let ends_here = mix.cues.last().is_some_and(|cue| cue.track_id == from);
                if ends_here && mix.cues.len() < MIX_JOINED_UP_TO {
                    Carry::JoinMix
                } else {
                    Carry::NewMix { like: mix.like.clone() }
                }
            }
            _ => Carry::Generate(Recipe::Radio { seed: from }),
        };
        Some(Onward { from, navigation: navigation.map(|group| group.id), carry })
    }

    /// See `Op::MoveGroup`.
    fn move_group(&mut self, group: u64, to: usize) {
        let members = self.members(group);
        if members.is_empty() || to > self.queue.len() {
            return;
        }
        let before = self.queue[..to].iter().filter(|track| !members.contains(&track.id)).count();
        let current = self.current().map(|track| track.id);
        let (moving, mut rest): (Vec<RemoteTrack>, Vec<RemoteTrack>) =
            self.queue.iter().cloned().partition(|track| members.contains(&track.id));
        rest.splice(before..before, moving);
        if rest == self.queue {
            return;
        }
        self.queue = rest;
        if let Some(current) = current {
            self.index = self.queue.iter().position(|track| track.id == current).unwrap_or(self.index);
        }
        self.queue_changed();
    }

    /// See `Op::DropGroup`. Its rows already played, and the one playing,
    /// stay in it: they are still what made them, and the history says so.
    fn drop_group(&mut self, group: u64) {
        let members = self.members(group);
        let keep = (self.index + 1).min(self.queue.len());
        let kept: HashSet<i64> = self.queue[..keep].iter().map(|track| track.id).collect();
        for candidate in &mut self.groups {
            if candidate.id == group {
                candidate.tracks.retain(|id| kept.contains(id));
            }
        }
        self.groups.retain(|candidate| !candidate.tracks.is_empty());
        let length = self.queue.len();
        let mut at = 0;
        self.queue.retain(|track| {
            at += 1;
            at <= keep || !members.contains(&track.id)
        });
        if self.queue.len() != length {
            self.queue_changed();
        }
    }

    /// Play the entry at `index` from its start. Claims the output for `from`
    /// when nothing is sounding anywhere, so a fresh session plays where it
    /// was started.
    fn jump(&mut self, index: usize, from: i64) {
        if index >= self.queue.len() {
            return;
        }
        self.index = index;
        self.position = self.starts_at(index);
        self.cue += 1;
        if self.output.is_none() {
            self.output = self.claimant(from);
        }
        self.playing = self.output.is_some();
    }

    /// Whether anything is left to play: a queue there is, not one that
    /// stopped at its end.
    pub fn is_busy(&self) -> bool {
        let at_end = || {
            let length = self.ends_at(self.index).unwrap_or(f64::INFINITY);
            self.index + 1 >= self.queue.len() && self.position >= length - 5.0
        };
        !self.queue.is_empty() && (self.playing || !at_end())
    }

    /// Whether device `id` may make this session's sound: in a room, only
    /// its speakers.
    pub fn may_sound(&self, id: i64) -> bool {
        self.room.as_ref().is_none_or(|room| room.speakers.contains(&id))
    }

    /// The device that takes the sound when `from` presses play and nothing
    /// has it: `from` itself, or in a room one of its speakers that is
    /// connected, if any is.
    pub fn claimant(&self, from: i64) -> Option<i64> {
        if self.may_sound(from) {
            return Some(from);
        }
        self.devices.iter().map(|device| device.device_id).find(|&id| self.may_sound(id))
    }

    fn stop(&mut self) {
        self.position = 0.0;
        self.playing = false;
        self.cue += 1;
    }

    /// Whether the output is not connected and `from` is, so that music `from`
    /// starts is to sound there: waiting for the output, it would sound
    /// nowhere. Not while a set is live, nor in a room, where the output may
    /// only have lost its line and still sounds.
    fn output_gone(&self, from: i64) -> bool {
        let here = |id: i64| self.devices.iter().any(|device| device.device_id == id);
        let live = self.set.as_ref().is_some_and(|set| !set.ended);
        !live && self.room.is_none() && here(from) && self.output.is_some_and(|output| !here(output))
    }

    /// Whether the set started is still on.
    pub fn is_night(&self) -> bool {
        self.set.as_ref().is_some_and(|set| !set.ended)
    }

    /// The device the night plays on, when `me` is another and that one is out
    /// of reach. It may only have lost its line, so it keeps the sound until
    /// someone says otherwise. A server older than `away`, which has not
    /// `told`, leaves it out of `devices`, without a name.
    pub fn out_of_reach(&self, me: i64, told: bool) -> Option<Away> {
        let output = self.output.filter(|&output| output != me && self.is_night())?;
        let listed = told || self.devices.is_empty() || self.devices.iter().any(|device| device.device_id == output);
        self.away.clone().or((!listed).then(Away::default))
    }

    /// Drop one entry, keeping `index` on whatever is playing.
    ///
    /// Removing the playing track hands over to whatever slides into its
    /// place. When nothing does, it was last, playback stops and `index` stays
    /// on the track before it, which is where reaching the end of a queue
    /// leaves it too.
    /// See `Op::Place`.
    fn place(&mut self, track: RemoteTrack, at: usize, replace: bool) {
        let length = self.queue.len();
        let spot = if replace { at < length } else { at <= length };
        if !spot || at <= self.index {
            return;
        }
        let mut held = identities(&self.queue);
        if replace {
            if self.queue[at].identity() == track.identity() {
                return;
            }
            held.remove(&self.queue[at].identity());
        }
        if held.contains(&track.identity()) {
            return;
        }
        // The row it takes the place of, or the one it goes in after, whose
        // segment it joins. There is always one: `at` is past the current
        // row.
        let neighbour = self.queue[if replace { at } else { at - 1 }].id;
        let id = track.id;
        if replace {
            self.queue[at] = track;
        } else {
            self.queue.insert(at, track);
        }
        for group in &mut self.groups {
            group.tracks.retain(|member| *member != id);
        }
        if let Some(group) = self.groups.iter_mut().find(|group| group.tracks.contains(&neighbour)) {
            let after = group.tracks.iter().position(|member| *member == neighbour).map_or(group.tracks.len(), |p| p + 1);
            group.tracks.insert(after, id);
        }
        self.queue_changed();
    }

    /// What a fill between rows `from` and `to` keeps: every row but those
    /// strictly between.
    fn kept_by_fill(&self, from: usize, to: usize) -> HashSet<TrackIdentity> {
        self.queue[..=from].iter().chain(&self.queue[to..]).map(|track| track.identity()).collect()
    }

    /// See `Op::Fill`.
    fn fill(&mut self, from: usize, to: usize, tracks: Vec<RemoteTrack>, kind: Option<GroupKind>) {
        if self.fill_refused(from, to, &tracks, kind.as_ref()).is_some() {
            return;
        }
        let anchor = self.queue[from].id;
        let mut kept = self.kept_by_fill(from, to);
        let new = unduplicated(tracks, &mut kept);
        let new = self.with_strays(&self.queue[from + 1..to], |_| true, new);
        self.queue.splice(from + 1..to, new.iter().cloned());
        match kind {
            Some(kind) => self.group(kind, None, ids(&new)),
            None => self.join_after(anchor, ids(&new)),
        }
        self.queue_changed();
    }

    fn remove(&mut self, at: usize) {
        let length = self.queue.len();
        if at >= length {
            return;
        }
        self.queue.remove(at);
        self.queue_changed();

        if at < self.index {
            self.index -= 1;
        } else if at == self.index {
            if at < length - 1 {
                self.position = self.starts_at(at);
                self.playing = true;
                self.cue += 1;
            } else {
                self.index = at.saturating_sub(1);
                self.stop();
            }
        }
    }
}

/// A session and the moment its `position` was true, so the position can be
/// carried forward while it plays without anyone reporting it.
#[derive(Clone, Debug)]
pub struct Clocked {
    pub session: Session,
    since: Instant,
}

impl Default for Clocked {
    fn default() -> Self {
        Self::new(Session::default())
    }
}

impl Clocked {
    pub fn new(session: Session) -> Self {
        Self {
            session,
            since: Instant::now(),
        }
    }

    /// Where the current track is now.
    pub fn position(&self) -> f64 {
        let session = &self.session;
        if !session.playing || session.trouble.as_ref().is_some_and(Trouble::holds_still) {
            return session.position;
        }
        let moved = session.position + self.since.elapsed().as_secs_f64();
        match session.ends_at(session.index) {
            Some(length) if length > 0.0 => moved.min(length),
            _ => moved,
        }
    }

    /// Fold the time played so far into `position`. Done before every change,
    /// so a pause freezes the position where it actually was.
    pub fn settle(&mut self) {
        self.session.position = self.position();
        self.since = Instant::now();
    }

    pub fn apply(&mut self, op: Op, queue_version: u64, from: i64) -> Result<(), Stale> {
        self.settle();
        self.session.apply(op, queue_version, from)
    }

    /// A copy with the position brought up to now.
    pub fn snapshot(&self) -> Session {
        let mut session = self.session.clone();
        session.position = self.position();
        session
    }
}

/// Where a request goes: of `fits`, each candidate row with how well the
/// track would mix in there, the best after the lock row, and whether it
/// mixes there, its score at least `OK_FROM`; when none does, the row after
/// the lock row, cut in.
pub fn request_spot(session: &Session, position: f64, fits: &[(usize, f64)]) -> (usize, bool) {
    let lock_row = session.lock_row(position);
    let mut best: Option<(usize, f64)> = None;
    for &(row, score) in fits.iter().filter(|(row, _)| *row > lock_row) {
        if best.is_none_or(|(_, best)| score > best) {
            best = Some((row, score));
        }
    }
    match best {
        Some((row, score)) if score >= OK_FROM => (row, true),
        _ => ((lock_row + 1).min(session.queue.len()), false),
    }
}

/// The rows a request may go in at, before each: those of the gaps after
/// the lock row that start within `STEER_AHEAD` seconds, the queue's end
/// included, measured as the keepers measure their window, see
/// `Session::row_starts`.
pub fn request_rows(session: &Session, position: f64) -> Vec<usize> {
    let starts = session.row_starts(position);
    let lock_row = session.lock_row(position);
    (lock_row + 1..=session.queue.len())
        .take_while(|row| starts.get(row - session.index).is_some_and(|start| *start <= STEER_AHEAD))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: i64 = 1;
    const PHONE: i64 = 2;

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack {
            id,
            title: format!("track {id}"),
            streamable: true,
            ..Default::default()
        }
    }

    fn tracks(ids: &[i64]) -> Vec<RemoteTrack> {
        ids.iter().copied().map(track).collect()
    }

    fn ids(session: &Session) -> Vec<i64> {
        session.queue.iter().map(|track| track.id).collect()
    }

    fn apply(session: &mut Session, op: Op) {
        let queue_version = session.queue_version;
        session.apply(op, queue_version, ME).unwrap();
    }

    /// `session` as it is sent, without what only the server keeps.
    fn sent(session: &Session) -> Session {
        Session { chosen: None, back: None, ..session.clone() }
    }

    fn loaded(ids: &[i64], index: usize) -> Session {
        let mut session = Session::default();
        apply(
            &mut session,
            Op::Load {
                tracks: tracks(ids),
                index,
                group: None,
                what: None,
                on: false,
            },
        );
        session
    }

    /// The oracle: actually reorder a list and look up where the marked entry
    /// went. `index_after_move` has to agree with this for every move, and
    /// checking against a real `Vec` beats restating the arithmetic.
    fn reorder_and_find(length: usize, index: usize, from: usize, to: usize) -> usize {
        let mut queue: Vec<usize> = (0..length).collect();
        let moved = queue.remove(from);
        queue.insert(to, moved);
        queue.iter().position(|&entry| entry == index).unwrap()
    }

    #[test]
    fn agrees_with_an_actual_reorder_for_every_move() {
        const LENGTH: usize = 7;
        for index in 0..LENGTH {
            for from in 0..LENGTH {
                for to in 0..LENGTH {
                    assert_eq!(
                        index_after_move(index, from, to),
                        reorder_and_find(LENGTH, index, from, to),
                        "index {index} after moving {from} -> {to}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_dragged_entry_lands_where_it_was_dropped() {
        assert_eq!(index_after_move(3, 3, 0), 0);
        assert_eq!(index_after_move(3, 3, 6), 6);
    }

    #[test]
    fn a_move_on_one_side_leaves_the_playing_track_alone() {
        assert_eq!(index_after_move(5, 1, 3), 5);
        assert_eq!(index_after_move(5, 7, 9), 5);
    }

    #[test]
    fn dragging_past_the_playing_track_shifts_it_by_one() {
        assert_eq!(index_after_move(5, 2, 8), 4);
        assert_eq!(index_after_move(5, 8, 2), 6);
    }

    #[test]
    fn loading_starts_on_the_clicked_row_even_when_duplicates_drop_out() {
        let mut list = tracks(&[1, 2, 3]);
        list.insert(1, track(1));
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: list, index: 3, group: None, what: None, on: false });
        assert_eq!(ids(&session), vec![1, 2, 3]);
        assert_eq!(session.current().map(|t| t.id), Some(3));
        assert!(session.playing);
    }

    #[test]
    fn the_first_device_to_play_becomes_the_output() {
        let mut session = Session::default();
        session
            .apply(Op::Load { tracks: tracks(&[1]), index: 0, group: None, what: None, on: false }, 0, PHONE)
            .unwrap();
        assert_eq!(session.output, Some(PHONE));

        // Another device loading a queue does not take the sound away.
        let queue_version = session.queue_version;
        session
            .apply(Op::Load { tracks: tracks(&[2]), index: 0, group: None, what: None, on: false }, queue_version, ME)
            .unwrap();
        assert_eq!(session.output, Some(PHONE));
    }

    #[test]
    fn appending_to_an_empty_queue_starts_playing() {
        let mut session = Session::default();
        apply(&mut session, Op::Append { tracks: tracks(&[1, 2]), group: None });
        assert!(session.playing);
        assert_eq!(session.index, 0);

        apply(&mut session, Op::Append { tracks: tracks(&[2, 3]), group: None });
        assert_eq!(ids(&session), vec![1, 2, 3]);
    }

    #[test]
    fn play_next_goes_right_after_the_current_track() {
        let mut session = loaded(&[1, 2, 3], 1);
        apply(&mut session, Op::PlayNext { tracks: tracks(&[9, 8]), group: None });
        assert_eq!(ids(&session), vec![1, 2, 9, 8, 3]);
        assert_eq!(session.index, 1);
    }

    fn put_next(ids: &[i64]) -> Op {
        Op::PlayNext { tracks: tracks(ids), group: None }
    }

    #[test]
    fn what_is_put_next_keeps_the_order_it_was_put_in() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        for id in [8, 9, 4, 8] {
            apply(&mut session, put_next(&[id]));
        }
        assert_eq!((ids(&session), session.by_hand()), (vec![1, 8, 9, 4, 2, 3, 5], 1..4));
        assert_eq!(session.stays(&track(9), true), Some("plays next already"));
        // Each leaves it as it plays, and can be taken out.
        apply(&mut session, Op::Step { delta: 1 });
        apply(&mut session, Op::Step { delta: 1 });
        assert_eq!(session.by_hand(), 3..4);
        apply(&mut session, put_next(&[7]));
        apply(&mut session, Op::Remove { at: 3 });
        assert_eq!((ids(&session), session.by_hand()), (vec![1, 8, 9, 7, 2, 3, 5], 3..4));
        // Another thing put on leaves nothing of it.
        apply(&mut session, Op::Load { tracks: tracks(&[1, 7]), index: 0, group: None, what: None, on: false });
        assert!(session.next.is_empty() && session.by_hand().is_empty());
    }

    #[test]
    fn a_row_picked_further_on_leaves_what_was_put_next_next() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        apply(&mut session, put_next(&[8]));
        apply(&mut session, put_next(&[9]));
        // The third of the list.
        apply(&mut session, Op::Jump { index: 4 });
        assert_eq!((ids(&session), session.index, session.by_hand()), (vec![1, 2, 3, 8, 9, 4], 2, 3..5));
        // The second of those put next: the first comes after it.
        apply(&mut session, Op::Jump { index: 4 });
        assert_eq!((ids(&session), session.index, session.by_hand()), (vec![1, 2, 3, 9, 8, 4], 3, 4..5));
    }

    #[test]
    fn a_row_picked_past_what_a_mix_took_in_leaves_the_mix_as_it_is() {
        let mut session = mixing();
        session.next = vec![12];
        let queue = ids(&session);
        apply(&mut session, Op::Jump { index: 4 });
        assert_eq!((ids(&session), session.index), (queue, 4));
        assert!(session.mixed(4).is_some());
    }

    #[test]
    fn a_row_shifted_across_what_was_put_next_changes_sides() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, put_next(&[8]));
        apply(&mut session, put_next(&[9]));
        apply(&mut session, Op::Shift { at: 3, delta: -1 });
        assert_eq!((ids(&session), session.by_hand()), (vec![1, 8, 2, 9, 3], 1..4), "2 moved up into it");
        apply(&mut session, Op::Shift { at: 3, delta: 1 });
        assert_eq!((ids(&session), session.by_hand()), (vec![1, 8, 2, 3, 9], 1..3), "9 moved down out of it");
        apply(&mut session, Op::Shift { at: 1, delta: 1 });
        assert_eq!((ids(&session), session.by_hand()), (vec![1, 2, 8, 3, 9], 1..3), "within it");
    }

    #[test]
    fn a_track_mixed_in_by_hand_is_put_next_and_asked_for() {
        let mut session = mixing();
        session.set = Some(Playing::default());
        let group = session.group_of(11).unwrap().id;
        let row = |id: i64| if id == 9 { track(9) } else { track(id) };
        let put = |put| Op::Section { tracks: [9, 12, 13, 14].map(row).to_vec(), kind: GroupKind::Mix(MixSegment { key: "k2".into(), cues: Vec::new(), ..mix() }), replace: Some(group), put };
        let mut by_server = session.clone();
        by_server.apply(put(Some(9)), by_server.queue_version, 0).unwrap();
        assert!(by_server.next.is_empty(), "a device's hand only");
        apply(&mut session, put(Some(9)));
        assert_eq!((session.by_hand(), session.set.as_ref().unwrap().asked.clone()), (session.index + 1..session.index + 2, vec![9]));
        // Put next plainly in a set, it was asked for too.
        let mut plain = loaded(&[1, 2], 0);
        plain.set = Some(Playing::default());
        apply(&mut plain, put_next(&[8]));
        assert_eq!(plain.set.unwrap().asked, [8]);
        let old: Op = serde_json::from_str(r#"{"op":"section","tracks":[],"kind":{"kind":"added"}}"#).unwrap();
        assert_eq!(old, Op::Section { tracks: vec![], kind: GroupKind::Added, replace: None, put: None });
    }

    #[test]
    fn undoing_a_removal_asks_for_nothing() {
        let mut session = loaded(&[1, 2, 3], 0);
        session.set = Some(Playing::default());
        apply(&mut session, put_next(&[8]));
        let before = session.clone();
        for at in [1, 2] {
            let undo = crate::mix_edit::undo_of(&session, &Op::Remove { at }, "drop".into()).unwrap();
            apply(&mut session, Op::Edit { edit: Box::new(Op::Remove { at }), undo });
            apply(&mut session, Op::Undo);
            assert_eq!((ids(&session), &session.next), (ids(&before), &before.next), "{at}");
            assert_eq!(session.set.as_ref().unwrap().asked, [8]);
        }
        // A request undone is one no more.
        let op = Op::Place { track: track(7), at: 3, replace: false };
        let undo = crate::mix_edit::undo_of(&session, &op, "request".into()).unwrap();
        apply(&mut session, Op::Edit { edit: Box::new(op), undo });
        assert_eq!(session.set.as_ref().unwrap().asked, [8, 7]);
        apply(&mut session, Op::Undo);
        assert_eq!(session.set.unwrap().asked, [8]);
    }

    /// A phone and the output, which is no longer there.
    fn left_by_the_output() -> Session {
        let mut session = loaded(&[1, 2, 3], 1);
        session.position = 30.0;
        session.devices = vec![Output { device_id: PHONE, name: "phone".into() }];
        session
    }

    #[test]
    fn what_is_put_on_while_the_output_is_gone_sounds_where_it_was_asked() {
        let load = |on| Op::Load { tracks: tracks(&[2, 9]), index: 0, group: None, what: None, on };
        let start = || Op::StartSet { playing: Playing::default(), pieces: vec![SetPiece { tracks: tracks(&[5]), kind: None }], at: 0, locked: vec![] };
        for op in [load(false), load(true), start()] {
            let mut session = left_by_the_output();
            let cue = session.cue;
            let kept = if op == load(true) { 30.0 } else { 0.0 };
            session.apply(op, 0, PHONE).unwrap();
            assert_eq!((session.output, session.playing, session.position), (Some(PHONE), true, kept));
            assert!(session.cue > cue);
        }
        // Paused there, it is played on here.
        let mut session = Session { playing: false, ..left_by_the_output() };
        session.apply(Op::Play, 0, PHONE).unwrap();
        assert_eq!((session.output, session.playing, session.position), (Some(PHONE), true, 30.0));
        // The old one, back, finds that and stops.
        assert_eq!(left_by_the_output().resume_of(&session, ME, false, false), None);
    }

    #[test]
    fn only_the_output_says_a_track_ended() {
        let mut session = loaded(&[1, 2, 3], 0);
        session.apply(Op::Ended { index: 0 }, 0, PHONE).unwrap();
        assert_eq!((session.index, session.playing), (0, true));
        session.apply(Op::Ended { index: 0 }, 0, ME).unwrap();
        assert_eq!(session.index, 1);
        // The server itself may.
        session.apply(Op::Ended { index: 1 }, 0, 0).unwrap();
        assert_eq!(session.index, 2);
    }

    #[test]
    fn with_nothing_playing_whatever_starts_music_starts_it_where_it_was_asked() {
        let silent = || Session { playing: false, volume: Some(0.4), ..left_by_the_output() };
        for op in [Op::Jump { index: 2 }, Op::Step { delta: 1 }, Op::Play] {
            let mut session = silent();
            session.apply(op, session.queue_version, PHONE).unwrap();
            assert_eq!((session.output, session.playing, session.volume), (Some(PHONE), true, None));
        }
        for op in [put_next(&[4]), Op::Append { tracks: tracks(&[4]), group: None }] {
            let mut session = Session { queue: vec![], index: 0, ..silent() };
            session.apply(op.clone(), session.queue_version, PHONE).unwrap();
            assert_eq!((session.output, session.playing), (Some(PHONE), true));
            // Put in a queue there is, it starts nothing.
            let mut session = silent();
            session.apply(op, session.queue_version, PHONE).unwrap();
            assert_eq!((session.output, session.playing), (Some(ME), false));
        }
    }

    #[test]
    fn a_sound_taken_back_does_not_bring_the_other_ones_volume() {
        let take = Op::Resume { track: 1, index: 0, position: 9.0, playing: true, row: None, played: vec![], over: true };
        let mut session = Session { playing: false, output: Some(PHONE), volume: Some(0.4), ..loaded(&[1, 2], 0) };
        apply(&mut session, take.clone());
        assert_eq!((session.output, session.volume), (Some(ME), None));
        // Its own is kept.
        let mut session = Session { volume: Some(0.4), ..loaded(&[1, 2], 0) };
        apply(&mut session, take);
        assert_eq!(session.volume, Some(0.4));
    }

    #[test]
    fn a_queue_chosen_since_wins_over_what_sounds() {
        let mut server = Session::default();
        let chosen = Session { queue: tracks(&[5, 6]), output: Some(PHONE), ..Session::default() };
        server.apply(Op::Restore { session: Box::new(chosen), over: true, played: vec![] }, 0, PHONE).unwrap();
        let mine = Session { position: 40.0, ..loaded(&[1, 2], 0) };
        let said = mine.resume_of(&server, ME, false, true).expect("it sounds");
        apply(&mut server, said);
        assert_eq!((server.output, server.playing, ids(&server)), (Some(PHONE), false, vec![5, 6]));
    }

    #[test]
    fn an_output_out_of_sight_keeps_the_sound_of_all_else() {
        // It may only have lost its line: a next, a pause, a seek.
        for op in [Op::Step { delta: 1 }, Op::Pause, Op::Play, Op::Seek { position: 3.0 }] {
            let mut session = left_by_the_output();
            session.apply(op, 0, PHONE).unwrap();
            assert_eq!(session.output, Some(ME));
        }
        let load = || Op::Load { tracks: tracks(&[7]), index: 0, group: None, what: None, on: false };
        let live = Session { set: Some(Playing::default()), ..left_by_the_output() };
        let in_room = Session { room: Some(InRoom { speakers: vec![ME], ..InRoom::default() }), ..left_by_the_output() };
        let mut there = left_by_the_output();
        there.devices.push(Output { device_id: ME, name: "speaker".into() });
        for mut session in [live, in_room, there] {
            session.apply(load(), 0, PHONE).unwrap();
            assert_eq!(session.output, Some(ME));
        }
    }

    #[test]
    fn a_night_whose_output_is_out_of_reach_says_so_until_another_plays_it() {
        let mut night = Session { set: Some(Playing::default()), ..left_by_the_output() };
        // By an older server, which does not name it.
        assert_eq!(night.out_of_reach(PHONE, false), Some(Away::default()));
        assert_eq!(night.out_of_reach(PHONE, true), None, "it is to say so itself");
        assert_eq!(night.out_of_reach(ME, false), None);
        let away = Away { name: "computer".into(), quiet: true, paused: false };
        night.away = Some(away.clone());
        assert_eq!(night.out_of_reach(PHONE, true), Some(away));
        // Nothing is guessed: a pause and a play leave the sound there.
        for op in [Op::Pause, Op::Play] {
            night.apply(op, 0, PHONE).unwrap();
            assert_eq!((night.output, night.away.is_some()), (Some(ME), true));
        }
        night.apply(Op::Output { device_id: Some(PHONE) }, 0, PHONE).unwrap();
        assert_eq!((night.output, night.playing, night.position, night.out_of_reach(ME, true)), (Some(PHONE), true, 30.0, None));
        // Any other music is let go of by the server.
        assert_eq!(left_by_the_output().out_of_reach(PHONE, false), None);
    }

    /// The server was started again and another device was first to give it a
    /// queue, an older one: the one that sounds is heard on, whoever spoke
    /// first.
    #[test]
    fn what_sounds_wins_over_a_queue_given_back_paused() {
        let mut mine = loaded(&[1, 2, 7], 2);
        mine.position = 40.0;
        let given_back = |output| {
            let mut server = Session::default();
            let copy = Session { queue: tracks(&[1, 2]), index: 0, playing: false, output, position: 5.0, ..Session::default() };
            server.reaches(PHONE, &Stamp { run: 1, number: 1, seen: None });
            server.apply(Op::Restore { session: Box::new(copy), over: false, played: vec![] }, 0, PHONE).unwrap();
            server
        };
        // Held by nobody, or by a device that was itself the paused output.
        for output in [None, Some(PHONE)] {
            let mut server = given_back(output);
            assert_eq!(server.output, output);
            let said = mine.resume_of(&server, ME, false, false).expect("it sounds");
            let wire: Op = serde_json::from_str(&serde_json::to_string(&said).unwrap()).unwrap();
            apply(&mut server, wire);
            assert_eq!((server.output, server.playing, server.position), (Some(ME), true, 40.0));
            assert_eq!(server.current().unwrap().id, 7, "put back in");
        }
        // It got a word in before it was heard: the count says it was
        // started again.
        let mut server = given_back(Some(PHONE));
        server.reaches(ME, &Stamp { run: 1, number: 9, seen: None });
        assert!(mine.resume_of(&server, ME, false, true).is_some());
        // Taken and paused by another device while it was cut off, it is not
        // taken back, nor from one that sounds.
        assert_eq!(mine.resume_of(&server, ME, false, false), None);
        assert_eq!(mine.resume_of(&Session { playing: true, ..given_back(Some(PHONE)) }, ME, false, false), None);
        // Paused too, it has nothing to add.
        assert_eq!(Session { playing: false, ..mine.clone() }.resume_of(&given_back(None), ME, false, false), None);
        // The server lets no plain word through to a paused output's place.
        let mut server = given_back(Some(PHONE));
        apply(&mut server, Op::Resume { track: 1, index: 0, position: 1.0, playing: true, row: None, played: vec![], over: false });
        assert_eq!(server.output, Some(PHONE));
    }

    #[test]
    fn a_track_dropped_among_those_put_next_is_one_of_them() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, put_next(&[8]));
        apply(&mut session, Op::Place { track: track(7), at: 1, replace: false });
        assert_eq!((ids(&session), session.by_hand()), (vec![1, 7, 8, 2, 3], 1..3));
        apply(&mut session, Op::Place { track: track(6), at: 4, replace: false });
        assert_eq!(session.by_hand(), 1..3);
    }

    #[test]
    fn what_plays_has_a_name_whoever_put_it_on() {
        let mut session = Session::default();
        assert_eq!(session.what_plays(), None);
        let likes = What::new(Kind::Likes, "Liked tracks");
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2]), index: 1, group: None, what: Some(likes.clone()), on: false });
        assert_eq!(session.what_plays(), Some(likes.clone()));
        apply(&mut session, put_next(&[9]));
        assert_eq!(session.what_plays(), Some(likes), "what is put next is not it");
        // An app that does not say: what made it does.
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2]), index: 0, group: Some(album("a")), what: None, on: false });
        assert!(matches!(session.what_plays().unwrap().kind, Kind::Album { .. }));
        let station = Recipe::Station { name: "Dance".into(), styles: vec![], phrase: None, new: 0.5, energy: 0.0, seed: None, skip: 0 };
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2]), index: 0, group: Some(GroupKind::Generated { recipe: station }), what: None, on: false });
        assert_eq!(session.what_plays(), Some(What::new(Kind::Radio, "Dance radio")));
        apply(&mut session, Op::Load { tracks: tracks(&[4]), index: 0, group: None, what: None, on: false });
        apply(&mut session, put_next(&[5]));
        assert_eq!(session.what_plays().map(|what| what.kind), Some(Kind::Track));
        start(&mut session, &set_doc(&[1, 2], &[]), clock(20, 0));
        assert!(matches!(session.what_plays().unwrap().kind, Kind::Night { .. }));
    }

    fn dig(name: &str, ids: &[i64]) -> Op {
        let part = |&track: &i64| Part { track, from: 60.0, until: 90.0, why: format!("because {track}") };
        Op::Dig { tracks: tracks(ids), parts: ids.iter().map(part).collect(), name: name.into(), recipe: Recipe::Source { source: crate::api::Source::New, name: String::new() } }
    }

    /// An album, on its second track for 40 seconds.
    fn album_on() -> Session {
        let mut session = Session::default();
        let what = What::new(Kind::Album { id: "a".into() }, "Bepolar");
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3]), index: 1, group: None, what: Some(what), on: false });
        apply(&mut session, Op::Seek { position: 40.0 });
        session
    }

    #[test]
    fn a_dig_plays_the_part_of_each_and_goes_on() {
        let mut session = album_on();
        apply(&mut session, dig("New to you", &[7, 8, 9]));
        assert_eq!(session.what_plays(), Some(What::new(Kind::Dig, "New to you")));
        assert_eq!((session.position, session.ends_at(0), session.endless, session.playing), (60.0, Some(90.0), true, true));
        apply(&mut session, Op::Ended { index: 0 });
        assert_eq!((session.index, session.position), (1, 60.0));
        apply(&mut session, Op::Step { delta: -1 });
        assert_eq!((session.index, session.position), (0, 60.0), "back to the last one");
        // Whole: from its own start, and the dig goes on after it.
        apply(&mut session, Op::Whole);
        assert_eq!((session.position, session.part_at(0), session.part_at(1).is_some()), (0.0, None, true));
        assert_eq!(session.ends_at(0), session.length(0));
        // More of it, with its parts, and those of what leaves gone.
        let more = Part { track: 5, from: 10.0, until: 40.0, why: String::new() };
        session.apply(Op::Carry { tracks: tracks(&[5]), kind: GroupKind::Generated { recipe: Recipe::Other }, parts: vec![more] }, 0, 0).unwrap();
        assert_eq!(session.part_at(3).map(|part| part.from), Some(10.0));
        apply(&mut session, Op::Remove { at: 3 });
        assert_eq!(session.parts.len(), 2);
        let read: Session = serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!(read, sent(&session));
    }

    #[test]
    fn the_last_part_over_is_played_again_from_its_start() {
        let mut session = album_on();
        apply(&mut session, dig("Just out", &[7]));
        session.position = 88.0;
        apply(&mut session, Op::Ended { index: 0 });
        assert_eq!((session.playing, session.position), (false, 90.0));
        let cue = session.cue;
        apply(&mut session, Op::Play);
        assert_eq!((session.playing, session.position), (true, 60.0));
        assert!(session.cue > cue);
        // Paused within it, it goes on from there.
        session.position = 70.0;
        apply(&mut session, Op::Pause);
        apply(&mut session, Op::Play);
        assert_eq!(session.position, 70.0);
    }

    #[test]
    fn a_track_of_a_dig_put_next_by_hand_is_heard_whole() {
        for op in [put_next(&[9]), Op::Append { tracks: tracks(&[7]), group: None }] {
            let mut session = album_on();
            apply(&mut session, dig("New to you", &[7, 8, 9]));
            apply(&mut session, Op::Step { delta: 1 });
            let by_hand = if let Op::PlayNext { .. } = &op { 9 } else { 7 };
            apply(&mut session, op);
            assert!(session.parts.iter().all(|part| part.track != by_hand), "{by_hand}");
            assert_eq!(session.parts.len(), 2, "the others by their part");
        }
    }

    #[test]
    fn what_a_dig_took_the_place_of_comes_back_as_it_was() {
        let mut session = album_on();
        apply(&mut session, dig("New to you", &[7, 8]));
        // Another dig is still a dig.
        apply(&mut session, dig("Just out", &[9]));
        assert_eq!(session.back_to.as_deref(), Some("Bepolar"));
        apply(&mut session, Op::PlayNext { tracks: tracks(&[4]), group: None });
        let (version, cue) = (session.version, session.cue);
        apply(&mut session, Op::Back);
        assert_eq!((ids(&session), session.index, session.position, session.playing), (vec![1, 2, 3], 1, 40.0, true));
        assert_eq!((session.what_plays().unwrap().name.as_str(), session.back_to.clone(), session.endless), ("Bepolar", None, false));
        assert!(session.version > version && session.cue > cue && session.parts.is_empty());
        // Once.
        let was = session.queue.clone();
        apply(&mut session, Op::Back);
        assert_eq!(session.queue, was);
        // Paused, it comes back paused.
        apply(&mut session, Op::Pause);
        apply(&mut session, dig("New to you", &[7]));
        assert!(session.playing);
        apply(&mut session, Op::Back);
        assert!(!session.playing);
    }

    #[test]
    fn anything_else_put_on_forgets_what_to_come_back_to() {
        let start = Op::StartSet { playing: Playing::default(), pieces: vec![SetPiece { tracks: tracks(&[5]), kind: None }], at: 0, locked: vec![] };
        for op in [Op::Load { tracks: tracks(&[4]), index: 0, group: None, what: None, on: false }, Op::Clear, start] {
            let mut session = album_on();
            apply(&mut session, dig("New to you", &[7]));
            apply(&mut session, op);
            assert_eq!((session.back_to.clone(), session.back.is_none(), session.parts.len()), (None, true, 0));
        }
        // A server started again never had it, so nothing is offered.
        let mut session = album_on();
        apply(&mut session, dig("New to you", &[7]));
        let mut server = Session::default();
        apply(&mut server, Op::Restore { session: Box::new(session), over: false, played: vec![] });
        assert_eq!((server.back_to.clone(), server.parts.len()), (None, 1));
        // An album played out, nothing, or a night: nothing to come back to.
        let mut over = loaded(&[1], 0);
        over.playing = false;
        over.position = 1e6;
        let live = Session { set: Some(Playing::default()), ..album_on() };
        for mut session in [over, Session::default(), live] {
            session.queue.iter_mut().for_each(|track| track.duration = Some(200));
            apply(&mut session, dig("New to you", &[7]));
            assert_eq!(session.back_to, None);
        }
    }

    #[test]
    fn a_radio_from_the_track_a_dig_plays_plays_it_on_to_its_end() {
        let mut session = album_on();
        apply(&mut session, dig("New to you", &[7, 8]));
        session.position = 70.0;
        let what = What::new(Kind::Radio, "t7 radio");
        apply(&mut session, Op::Load { tracks: tracks(&[7, 3]), index: 0, group: None, what: Some(what), on: true });
        assert_eq!((session.position, session.part_at(0)), (70.0, None));
    }

    #[test]
    fn what_was_put_on_since_the_server_started_is_not_replaced_by_what_still_sounds() {
        let mut server = Session::default();
        let mine = Session { position: 40.0, ..loaded(&[1, 2], 0) };
        // The phone gives back its paused queue, is the output, picks an
        // album itself and pauses it.
        let paused = Session { queue: tracks(&[5]), output: Some(PHONE), ..Session::default() };
        server.apply(Op::Restore { session: Box::new(paused), over: false, played: vec![] }, 0, PHONE).unwrap();
        let load = Op::Load { tracks: tracks(&[8, 9]), index: 0, group: None, what: None, on: false };
        server.apply(load, 0, PHONE).unwrap();
        server.apply(Op::Pause, 0, PHONE).unwrap();
        let said = mine.resume_of(&server, ME, false, true).expect("it sounds");
        apply(&mut server, said);
        assert_eq!((server.output, server.playing, ids(&server)), (Some(PHONE), false, vec![8, 9]));
    }

    #[test]
    fn what_plays_is_optional_to_read_both_ways() {
        let old: Op = serde_json::from_str(r#"{"op":"load","tracks":[],"index":0}"#).unwrap();
        assert_eq!(old, Op::Load { tracks: vec![], index: 0, group: None, what: None, on: false });
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"op":"load","tracks":[],"index":0}"#);
        let newer: What = serde_json::from_str(r#"{"name":"Friday","kind":{"is":"cinema","set":3}}"#).unwrap();
        assert_eq!(newer, What::new(Kind::List, "Friday"));
        let mut session = loaded(&[1], 0);
        let json = serde_json::to_string(&session).unwrap();
        assert!(!json.contains(r#""what""#) && !json.contains(r#""next""#));
        session.what = Some(What::new(Kind::Playlist { id: 4 }, "\"queue\":[]"));
        let json = serde_json::to_string(&session).unwrap();
        assert!(json.find(r#""what""#) > json.find(r#""queue":"#), "it holds text");
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), sent(&session));
    }

    #[test]
    fn only_a_radio_goes_on_once_what_plays_is_said() {
        let say = |kind| Op::Load { tracks: tracks(&[1, 2]), index: 0, group: None, what: Some(What::new(kind, "it")), on: false };
        let mut session = Session::default();
        apply(&mut session, Op::Endless { on: true });
        apply(&mut session, say(Kind::Likes));
        assert!(!session.endless, "whatever Keep going was left at");
        apply(&mut session, say(Kind::Radio));
        assert!(session.endless);
        apply(&mut session, Op::Load { tracks: tracks(&[1]), index: 0, group: None, what: None, on: false });
        assert!(!session.endless, "an older app's album stops too");
    }

    #[test]
    fn a_radio_from_the_track_playing_plays_it_on() {
        let mut session = loaded(&[1, 2, 3], 1);
        session.position = 40.0;
        let cue = session.cue;
        let on = |ids: &[i64]| Op::Load { tracks: tracks(ids), index: 0, group: None, what: Some(What::new(Kind::Radio, "2 radio")), on: true };
        apply(&mut session, on(&[2, 8, 9]));
        assert_eq!((ids(&session), session.index, session.position, session.cue), (vec![2, 8, 9], 0, 40.0, cue));
        apply(&mut session, on(&[7, 8]));
        assert_eq!((session.position, session.cue), (0.0, cue + 1), "another track starts");
    }

    fn append(ids: &[i64]) -> Op {
        Op::Append { tracks: tracks(ids), group: None }
    }

    #[test]
    fn play_next_of_a_queued_track_moves_it_up() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 1);
        apply(&mut session, put_next(&[5]));
        assert_eq!((ids(&session), session.index), (vec![1, 2, 5, 3, 4], 1));
        // One that has played plays again, its row moved.
        apply(&mut session, put_next(&[1]));
        assert_eq!((ids(&session), session.index), (vec![2, 5, 1, 3, 4], 0));
        assert_eq!(added(&session), vec![vec![2, 5, 1, 3, 4]]);
    }

    #[test]
    fn play_next_of_the_track_playing_or_next_changes_nothing() {
        let mut session = loaded(&[1, 2, 3], 1);
        let before = session.queue_version;
        apply(&mut session, put_next(&[2]));
        apply(&mut session, put_next(&[3]));
        assert_eq!((ids(&session), session.queue_version), (vec![1, 2, 3], before));
        assert_eq!(session.stays(&track(2), true), Some("is playing now"));
        assert_eq!(session.stays(&track(3), true), Some("plays next already"));
        assert_eq!(session.stays(&track(1), true), None);
        assert_eq!(session.stays(&track(9), true), None);
    }

    #[test]
    fn a_list_put_next_plays_in_its_order_whatever_of_it_was_queued() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 2);
        apply(&mut session, put_next(&[5, 9, 4, 3, 1, 9]));
        assert_eq!((ids(&session), session.index), (vec![2, 3, 5, 9, 4, 1], 1));
    }

    #[test]
    fn adding_a_queued_track_moves_it_only_once_played() {
        let mut session = loaded(&[1, 2, 3, 4], 1);
        apply(&mut session, append(&[2, 4]));
        assert_eq!(ids(&session), vec![1, 2, 3, 4]);
        assert_eq!(session.stays(&track(4), false), Some("is in the queue already"));
        apply(&mut session, append(&[1]));
        assert_eq!((ids(&session), session.index), (vec![2, 3, 4, 1], 0));
    }

    #[test]
    fn a_played_track_added_leaves_its_old_segment() {
        let mut session = loaded(&[1, 2, 3], 0);
        session.groups = vec![
            Group { id: 1, kind: album("a"), tracks: vec![1, 2], continued: false },
            Group { id: 2, kind: GroupKind::Added, tracks: vec![3], continued: false },
        ];
        apply(&mut session, Op::Jump { index: 2 });
        apply(&mut session, append(&[1]));
        assert_eq!((runs(&session), added(&session)), (vec![vec![2]], vec![vec![3, 1]]));
    }

    #[test]
    fn a_track_of_a_mix_to_come_is_not_pulled_out_of_it() {
        let mut session = mixing();
        let mix: Vec<Option<usize>> = mixed_rows(&session);
        let to_come = session.queue.iter().enumerate().position(|(row, _)| row > session.index + 1 && mix[row].is_some()).unwrap();
        let (queue, wanted) = (ids(&session), session.queue[to_come].clone());
        assert!(session.stays(&wanted, true).is_some_and(|why| why.contains("mix")));
        apply(&mut session, Op::PlayNext { tracks: vec![wanted], group: None });
        assert_eq!((ids(&session), mixed_rows(&session)), (queue, mix));
    }

    #[test]
    fn the_last_track_of_the_set_playing_is_not_put_next() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        session.set = Some(Playing { last: Some(4), ..Playing::of(&set_doc(&[1, 2, 3, 4], &[])) });
        apply(&mut session, put_next(&[4, 3]));
        assert_eq!(ids(&session), vec![1, 3, 2, 4]);
        session.set.as_mut().unwrap().ended = true;
        apply(&mut session, put_next(&[4]));
        assert_eq!(ids(&session), vec![1, 3, 4, 2]);
    }

    #[test]
    fn a_track_just_mixed_into_the_one_playing_is_not_taken_from_before_it() {
        let mut session = mixing();
        let second = mixed_rows(&session).iter().position(|cue| *cue == Some(1)).unwrap();
        apply(&mut session, Op::Jump { index: second });
        let (queue, before) = (ids(&session), session.queue[second - 1].clone());
        assert!(session.stays(&before, false).is_some());
        apply(&mut session, Op::Append { tracks: vec![before], group: None });
        assert_eq!(ids(&session), queue);
        assert!(session.streamed(second).is_some());
    }

    #[test]
    fn removing_the_playing_track_hands_over_to_the_next() {
        let mut session = loaded(&[1, 2, 3], 1);
        let cue = session.cue;
        apply(&mut session, Op::Remove { at: 1 });
        assert_eq!(session.current().map(|t| t.id), Some(3));
        assert!(session.cue > cue);
    }

    #[test]
    fn removing_the_last_playing_track_stops() {
        let mut session = loaded(&[1, 2], 1);
        apply(&mut session, Op::Remove { at: 1 });
        assert_eq!(session.index, 0);
        assert!(!session.playing);
    }

    #[test]
    fn a_row_op_against_an_old_queue_is_refused() {
        let mut session = loaded(&[1, 2, 3], 0);
        let seen = session.queue_version;
        apply(&mut session, Op::Append { tracks: tracks(&[4]), group: None });
        assert_eq!(session.apply(Op::Remove { at: 2 }, seen, ME), Err(Stale));
        assert_eq!(ids(&session), vec![1, 2, 3, 4]);
    }

    #[test]
    fn a_transport_op_does_not_care_about_the_queue_version() {
        let mut session = loaded(&[1, 2, 3], 0);
        assert_eq!(session.apply(Op::Pause, 0, ME), Ok(()));
        assert!(!session.playing);
    }

    #[test]
    fn a_repeated_end_skips_only_once() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Ended { index: 0 });
        apply(&mut session, Op::Ended { index: 0 });
        assert_eq!(session.index, 1);
    }

    #[test]
    fn the_end_of_the_queue_stops_it() {
        let mut session = loaded(&[1, 2], 1);
        apply(&mut session, Op::Ended { index: 1 });
        assert_eq!(session.index, 1);
        assert!(!session.playing);
    }

    #[test]
    fn only_the_output_reports_its_position() {
        let mut session = loaded(&[1, 2], 0);
        session
            .apply(Op::Report { index: 0, playing: true, position: 40.0, trouble: None }, 0, PHONE)
            .unwrap();
        assert_eq!(session.position, 0.0);

        apply(&mut session, Op::Report { index: 0, playing: true, position: 40.0, trouble: None });
        assert_eq!(session.position, 40.0);
    }

    #[test]
    fn a_silent_output_holds_the_position_until_it_plays_again() {
        let mut clocked = Clocked::new(loaded(&[1, 2], 0));
        clocked.session.output = Some(PHONE);
        let report = |trouble| Op::Report { index: 0, playing: true, position: 40.0, trouble };
        clocked.apply(report(Some(Trouble::Rendering)), 0, PHONE).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(clocked.position(), 40.0);
        // Back to a server whose clock ran on: from where the sound stopped.
        let server = Session { position: 90.0, trouble: None, ..clocked.session.clone() };
        assert_eq!(clocked.snapshot().resume_of(&server, PHONE, false, false), Some(Op::Resume { track: 1, index: 0, position: 40.0, playing: true, row: None, played: vec![], over: false }));
        clocked.apply(report(None), 0, PHONE).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(clocked.position() > 40.0);

        // A change of track leaves the word behind, and one of a newer
        // output reads.
        clocked.apply(report(Some(Trouble::Silent)), 0, PHONE).unwrap();
        clocked.apply(Op::Step { delta: 1 }, 0, PHONE).unwrap();
        assert_eq!(clocked.session.trouble, None);
        assert_eq!(serde_json::from_str::<Trouble>(r#"{"is":"louder"}"#).unwrap(), Trouble::Other);
        let old = r#"{"op":"report","index":0,"playing":true,"position":1.0}"#;
        assert_eq!(serde_json::from_str::<Op>(old).unwrap(), Op::Report { index: 0, playing: true, position: 1.0, trouble: None });
    }

    #[test]
    fn a_report_does_not_move_the_cue() {
        let mut session = loaded(&[1], 0);
        let cue = session.cue;
        apply(&mut session, Op::Report { index: 0, playing: false, position: 3.0, trouble: None });
        assert_eq!(session.cue, cue);
    }

    #[test]
    fn changing_output_keeps_the_position_and_moves_the_cue() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Seek { position: 30.0 });
        let cue = session.cue;
        apply(&mut session, Op::Output { device_id: Some(PHONE) });
        assert_eq!(session.output, Some(PHONE));
        assert_eq!(session.position, 30.0);
        assert!(session.cue > cue);
    }

    const SPEAKER: i64 = 90;

    /// A room's session, `connected` following it.
    fn room(connected: &[i64]) -> Session {
        Session {
            room: Some(InRoom { id: 1, name: "Living room".into(), speakers: vec![SPEAKER], ..InRoom::default() }),
            devices: connected.iter().map(|&device_id| Output { device_id, name: String::new() }).collect(),
            ..Session::default()
        }
    }

    #[test]
    fn in_a_room_a_phone_never_takes_the_sound() {
        let mut session = room(&[PHONE, SPEAKER]);
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2]), index: 0, group: None, what: None, on: false });
        assert_eq!((session.output, session.playing), (Some(SPEAKER), true));
        apply(&mut session, Op::Output { device_id: Some(PHONE) });
        assert_eq!(session.output, Some(SPEAKER));
        apply(&mut session, Op::Output { device_id: None });
        apply(&mut session, Op::Play);
        assert_eq!((session.output, session.playing), (Some(SPEAKER), true));
    }

    #[test]
    fn a_room_with_no_speaker_connected_does_not_play() {
        let mut session = room(&[PHONE]);
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2]), index: 1, group: None, what: None, on: false });
        assert_eq!((session.output, session.playing, session.index), (None, false, 1));
        apply(&mut session, Op::Play);
        assert_eq!((session.output, session.playing), (None, false));
    }

    #[test]
    fn a_room_taken_back_from_its_speakers_copy_stays_the_room() {
        let mut copy = room(&[SPEAKER]);
        apply(&mut copy, Op::Load { tracks: tracks(&[1, 2]), index: 0, group: None, what: None, on: false });
        let kept = copy.room.as_mut().unwrap();
        (kept.name, kept.host, kept.added) = ("Old name".into(), Some(5), vec![(1, 5)]);
        let mut session = room(&[SPEAKER]);
        let restore = Op::Restore { session: Box::new(copy), over: false, played: vec![] };
        session.apply(restore.clone(), 0, PHONE).unwrap();
        assert!(session.queue.is_empty(), "only a speaker's copy counts");
        session.apply(restore, 0, SPEAKER).unwrap();
        let after = session.room.unwrap();
        assert_eq!((after.name.as_str(), after.host, after.added), ("Living room", Some(5), vec![(1, 5)]));
    }

    #[test]
    fn who_may_only_request_sends_nothing_else() {
        assert!(Op::Undo.within(May::Request));
        for op in [Op::Play, Op::Pause, Op::Clear, Op::EndSet, Op::Volume { level: 0.1 }, Op::Step { delta: 1 }, Op::Place { track: track(1), at: 1, replace: false }] {
            assert!(!op.within(May::Request) && op.within(May::All), "{op:?}");
        }
        let old: Update = serde_json::from_str(&format!(r#"{{"you":1,"same_queue":false,"session":{}}}"#, serde_json::to_string(&Session::default()).unwrap())).unwrap();
        assert_eq!((old.may, old.session.room), (May::All, None));
    }

    #[test]
    fn the_volume_is_kept_in_range_and_dropped_with_the_output() {
        let mut session = loaded(&[1], 0);
        let cue = session.cue;
        apply(&mut session, Op::Volume { level: 1.5 });
        assert_eq!(session.volume, Some(1.0));
        assert_eq!(session.cue, cue);

        apply(&mut session, Op::Output { device_id: Some(PHONE) });
        assert_eq!(session.volume, None);
    }

    #[test]
    fn a_session_from_an_older_server_has_no_volume() {
        let json = r#"{"version":1,"queue_version":0,"queue":[],"index":0,"playing":false,
            "position":0.0,"cue":0,"output":null,"devices":[]}"#;
        let session: Session = serde_json::from_str(json).unwrap();
        assert_eq!(session.volume, None);
        assert!(session.groups.is_empty());
    }

    #[test]
    fn a_placed_track_joins_the_segment_where_it_lands() {
        // An album of 1 to 3, playing 2, then 4 and 5 added by hand.
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3]), index: 1, group: Some(album("x")), what: None, on: false });
        apply(&mut session, Op::Append { tracks: tracks(&[4, 5]), group: None });
        let album_id = session.group_of(1).unwrap().id;
        let added = session.group_of(4).unwrap().id;
        assert_ne!(album_id, added);

        // Between 3 and 4, the album's last row and the added ones' first:
        // it joins the album, the row before it.
        apply(&mut session, Op::Place { track: track(9), at: 3, replace: false });
        assert_eq!(ids(&session), vec![1, 2, 3, 9, 4, 5]);
        assert_eq!(session.group_of(9).unwrap().id, album_id);
        assert_eq!(session.group_of(1).unwrap().tracks, vec![1, 2, 3, 9]);

        // In place of 5: the added segment's, and 5 is gone from it.
        apply(&mut session, Op::Place { track: track(8), at: 5, replace: true });
        assert_eq!(ids(&session), vec![1, 2, 3, 9, 4, 8]);
        assert_eq!(session.group_of(8).unwrap().id, added);
        assert!(session.group_of(5).is_none());

        // At the end, after 8.
        apply(&mut session, Op::Place { track: track(7), at: 6, replace: false });
        assert_eq!(ids(&session), vec![1, 2, 3, 9, 4, 8, 7]);
        assert_eq!(session.group_of(7).unwrap().id, added);
        assert_eq!(session.index, 1);
    }

    #[test]
    fn a_placed_track_goes_only_among_what_is_still_to_come() {
        let mut session = loaded(&[1, 2, 3, 4], 1);
        let version = session.queue_version;
        // Not in place of what is playing or has played, nor before it.
        for (at, replace) in [(1, true), (0, true), (1, false), (0, false), (4, true), (5, false)] {
            apply(&mut session, Op::Place { track: track(9), at, replace });
        }
        // Nor a track the queue holds already, except in its own place.
        apply(&mut session, Op::Place { track: track(4), at: 2, replace: false });
        apply(&mut session, Op::Place { track: track(3), at: 2, replace: true });
        assert_eq!(ids(&session), vec![1, 2, 3, 4]);
        assert_eq!(session.queue_version, version);
        // Right after the current track is fine: it plays next.
        apply(&mut session, Op::Place { track: track(9), at: 2, replace: false });
        assert_eq!(ids(&session), vec![1, 2, 9, 3, 4]);
        // Against a queue that has changed since, refused.
        assert_eq!(session.apply(Op::Place { track: track(8), at: 3, replace: true }, version, ME), Err(Stale));
    }

    #[test]
    fn upcoming_replaces_only_what_follows_the_current_track() {
        let mut session = loaded(&[1, 2, 3, 4], 1);
        apply(&mut session, Op::Upcoming { tracks: tracks(&[4, 3, 1]) });
        assert_eq!(ids(&session), vec![1, 2, 4, 3]);
    }

    /// Every queue op, from one queue, and the splice between before and
    /// after rebuilding the after from the before.
    #[test]
    fn a_splice_rebuilds_the_queue_after_any_op() {
        let ops = [
            Op::Append { tracks: tracks(&[9, 1]), group: None },
            Op::PlayNext { tracks: tracks(&[8, 7]), group: Some(album("x")) },
            Op::Section { tracks: tracks(&[9, 4]), kind: radio(1), replace: None, put: None },
            Op::MoveGroup { group: 0, to: 0 },
            Op::DropGroup { group: 0 },
            Op::Upcoming { tracks: tracks(&[6, 5, 4]) },
            Op::Remove { at: 0 },
            Op::Remove { at: 3 },
            Op::Remove { at: 5 },
            Op::Move { from: 1, to: 4 },
            Op::Move { from: 5, to: 0 },
            Op::Shift { at: 2, delta: 1 },
            Op::Place { track: track(9), at: 4, replace: false },
            Op::Place { track: track(9), at: 4, replace: true },
            Op::Load { tracks: tracks(&[3, 2]), index: 0, group: None, what: None, on: false },
            Op::Clear,
        ];
        for op in ops {
            let mut session = loaded(&[1, 2, 3, 4, 5, 6], 2);
            let before = session.queue.clone();
            let base = session.queue_version;
            apply(&mut session, op.clone());
            let splice = Splice::between(base, &before, &session.queue);
            let mut rebuilt = before.clone();
            assert!(splice.apply(&mut rebuilt), "{op:?}");
            assert_eq!(rebuilt, session.queue, "{op:?}");
        }
    }

    #[test]
    fn a_splice_is_only_the_part_that_changed() {
        let before = tracks(&[1, 2, 3, 4, 5]);
        let splice = Splice::between(4, &before, &tracks(&[1, 2, 3, 4, 5, 6]));
        assert_eq!((splice.at, splice.removed, splice.tracks), (5, 0, tracks(&[6])));
        let splice = Splice::between(4, &before, &tracks(&[1, 4, 2, 3, 5]));
        assert_eq!((splice.at, splice.removed, splice.tracks), (1, 3, tracks(&[4, 2, 3])));
        // A repeated track at the seam is not counted twice.
        let splice = Splice::between(4, &tracks(&[1, 1]), &tracks(&[1, 1, 1]));
        assert_eq!((splice.at, splice.removed, splice.tracks.len()), (2, 0, 1));
    }

    #[test]
    fn a_splice_that_does_not_fit_leaves_the_queue_alone() {
        let splice = Splice { base: 1, at: 3, removed: 2, tracks: tracks(&[9]) };
        let mut queue = tracks(&[1, 2, 3, 4]);
        assert!(!splice.apply(&mut queue));
        assert_eq!(queue, tracks(&[1, 2, 3, 4]));
    }

    #[test]
    fn an_update_from_an_older_server_has_no_splice() {
        let json = r#"{"you":1,"same_queue":true,"session":{"version":1,"queue_version":0,
            "queue":[],"index":0,"playing":false,"position":0.0,"cue":0,"output":null,"devices":[]}}"#;
        let update: Update = serde_json::from_str(json).unwrap();
        assert_eq!(update.splice, None);
    }

    fn album(title: &str) -> GroupKind {
        GroupKind::Album {
            album_id: title.into(),
            title: title.into(),
            artist: "someone".into(),
            image: None,
        }
    }

    fn radio(seed: i64) -> GroupKind {
        GroupKind::Generated {
            recipe: Recipe::Radio { seed },
        }
    }

    /// The groups something made, an album or a generated list, as the
    /// rows they cover, in queue order. What was added by hand is in a
    /// segment too, see `added`.
    fn runs(session: &Session) -> Vec<Vec<i64>> {
        session
            .groups
            .iter()
            .filter(|group| group.kind != GroupKind::Added)
            .map(|group| ids(session).into_iter().filter(|id| group.tracks.contains(id)).collect())
            .collect()
    }

    /// The rows of each segment of what was added by hand.
    fn added(session: &Session) -> Vec<Vec<i64>> {
        session
            .groups
            .iter()
            .filter(|group| group.kind == GroupKind::Added)
            .map(|group| ids(session).into_iter().filter(|id| group.tracks.contains(id)).collect())
            .collect()
    }

    fn last_group(session: &Session) -> u64 {
        session.groups.last().expect("a group").id
    }

    #[test]
    fn an_album_played_whole_is_one_group() {
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3]), index: 0, group: Some(album("a")), what: None, on: false });
        assert_eq!(runs(&session), vec![vec![1, 2, 3]]);

        // A new queue forgets the old one's groups.
        apply(&mut session, Op::Load { tracks: tracks(&[4]), index: 0, group: None, what: None, on: false });
        assert!(runs(&session).is_empty());
        assert_eq!(added(&session), vec![vec![4]]);
    }

    #[test]
    fn a_queued_album_groups_only_what_it_added() {
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[2, 3, 4]), group: Some(album("a")) });
        assert_eq!(runs(&session), vec![vec![3, 4]]);
    }

    #[test]
    fn generated_groups_queue_one_after_the_other() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Section { tracks: tracks(&[7, 8]), kind: radio(1), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 7, 8, 2, 3]);
        apply(&mut session, Op::Section { tracks: tracks(&[9]), kind: radio(7), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 7, 8, 9, 2, 3]);
        assert_eq!(runs(&session), vec![vec![7, 8], vec![9]]);
    }

    #[test]
    fn a_generated_group_does_not_cut_into_the_album_playing() {
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3, 4]), index: 0, group: Some(album("a")), what: None, on: false });
        apply(&mut session, Op::Section { tracks: tracks(&[7]), kind: radio(1), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 2, 3, 4, 7]);
    }

    #[test]
    fn a_generated_group_into_an_empty_queue_plays() {
        let mut session = Session::default();
        apply(&mut session, Op::Section { tracks: tracks(&[7, 8]), kind: radio(1), replace: None, put: None });
        assert_eq!(ids(&session), vec![7, 8]);
        assert!(session.playing);
        assert_eq!(runs(&session), vec![vec![7, 8]]);
    }

    /// Playing 1, then the user's 2, the old group's 5 and 6, then the
    /// user's 9.
    #[test]
    fn a_reroll_takes_the_old_groups_place_and_keeps_its_id() {
        let mut session = loaded(&[1, 2, 9], 0);
        apply(&mut session, Op::Section { tracks: tracks(&[5, 6]), kind: radio(1), replace: None, put: None });
        let group = last_group(&session);
        apply(&mut session, Op::Move { from: 3, to: 1 });
        assert_eq!(ids(&session), vec![1, 2, 5, 6, 9]);

        apply(&mut session, Op::Section { tracks: tracks(&[7, 8]), kind: radio(1), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 2, 7, 8, 9]);
        assert!(session.groups.iter().any(|candidate| candidate.id == group));
        assert_eq!(runs(&session), vec![vec![7, 8]]);
    }

    #[test]
    fn a_reroll_keeps_the_rows_already_played() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Section { tracks: tracks(&[5, 6]), kind: radio(1), replace: None, put: None });
        let group = last_group(&session);
        apply(&mut session, Op::Jump { index: 1 });
        apply(&mut session, Op::Section { tracks: tracks(&[7, 5]), kind: radio(1), replace: Some(group), put: None });
        // 5 is playing, so it is not queued again behind itself.
        assert_eq!(ids(&session), vec![1, 5, 7]);
        assert_eq!(runs(&session), vec![vec![5, 7]]);
    }

    #[test]
    fn a_new_list_leaves_what_is_queued_where_it_is() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Section { tracks: tracks(&[3, 4]), kind: radio(1), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 4, 2, 3]);
        assert_eq!(added(&session), vec![vec![1, 2, 3]], "the segment it was in keeps it");
    }

    #[test]
    fn a_new_list_does_not_take_from_an_album() {
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3]), index: 0, group: Some(album("a")), what: None, on: false });
        apply(&mut session, Op::Section { tracks: tracks(&[3, 4]), kind: radio(1), replace: None, put: None });
        assert_eq!(runs(&session), vec![vec![1, 2, 3], vec![4]]);
    }

    #[test]
    fn moving_a_group_moves_all_its_rows_and_keeps_the_playing_track() {
        let mut session = loaded(&[1, 2, 3], 1);
        apply(&mut session, Op::Append { tracks: tracks(&[4, 5]), group: Some(album("a")) });
        let group = last_group(&session);
        apply(&mut session, Op::MoveGroup { group, to: 0 });
        assert_eq!(ids(&session), vec![4, 5, 1, 2, 3]);
        assert_eq!(session.current().map(|t| t.id), Some(2));

        // Back down, before the row now at 4.
        apply(&mut session, Op::MoveGroup { group, to: 4 });
        assert_eq!(ids(&session), vec![1, 2, 4, 5, 3]);
        assert_eq!(session.current().map(|t| t.id), Some(2));

        apply(&mut session, Op::MoveGroup { group, to: 5 });
        assert_eq!(ids(&session), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn moving_a_group_against_an_old_queue_is_refused() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[4, 5]), group: Some(album("a")) });
        let group = last_group(&session);
        let seen = session.queue_version;
        apply(&mut session, Op::Append { tracks: tracks(&[6]), group: None });
        assert_eq!(session.apply(Op::MoveGroup { group, to: 0 }, seen, ME), Err(Stale));
    }

    #[test]
    fn dropping_a_group_keeps_what_has_played_and_is_playing() {
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3]), index: 1, group: Some(album("a")), what: None, on: false });
        apply(&mut session, Op::Append { tracks: tracks(&[4]), group: None });
        let group = session.groups[0].id;
        apply(&mut session, Op::DropGroup { group });
        assert_eq!(ids(&session), vec![1, 2, 4]);
        assert_eq!(session.current().map(|t| t.id), Some(2));
        assert_eq!(runs(&session), vec![vec![1, 2]], "what has played stays the album's");
        assert_eq!(added(&session), vec![vec![4]]);
    }

    #[test]
    fn stopping_the_playing_group_goes_on_to_what_follows() {
        // What the queue card's Stop and Remove do on the segment playing:
        // its rows to come out, then on to the next segment, so nothing of
        // it is left to come and it folds into what has played.
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3]), index: 1, group: Some(album("a")), what: None, on: false });
        apply(&mut session, Op::Append { tracks: tracks(&[4, 5]), group: None });
        let group = session.groups[0].id;
        apply(&mut session, Op::DropGroup { group });
        apply(&mut session, Op::SkipGroup { group });
        assert_eq!(ids(&session), vec![1, 2, 4, 5]);
        assert_eq!(session.current().map(|t| t.id), Some(4));
        assert_eq!(runs(&session), vec![vec![1, 2]], "only what has played is left of it");
    }

    #[test]
    fn a_group_whose_rows_all_left_is_forgotten() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[4, 5]), group: Some(album("a")) });
        apply(&mut session, Op::Remove { at: 1 });
        assert_eq!(runs(&session), vec![vec![5]]);
        apply(&mut session, Op::Remove { at: 1 });
        assert!(runs(&session).is_empty());
    }

    #[test]
    fn groups_outlive_a_trip_through_json() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Section { tracks: tracks(&[5, 6]), kind: radio(1), replace: None, put: None });
        let json = serde_json::to_string(&session).unwrap();
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(back.groups, session.groups);
    }

    #[test]
    fn an_op_without_a_group_still_reads() {
        let op: Op = serde_json::from_str(r#"{"op":"append","tracks":[]}"#).unwrap();
        assert_eq!(op, Op::Append { tracks: vec![], group: None });
        // And is sent without one, for a server older than groups.
        assert_eq!(serde_json::to_string(&op).unwrap(), r#"{"op":"append","tracks":[]}"#);
    }

    #[test]
    fn a_paused_position_holds_still() {
        let mut clocked = Clocked::new(loaded(&[1], 0));
        clocked.apply(Op::Pause, 0, ME).unwrap();
        let held = clocked.position();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(clocked.position(), held);
    }

    /// A track put next joins the segment it lands in, whatever made it,
    /// rather than cutting it in two with an `Added` segment of its own.
    #[test]
    fn a_track_put_next_joins_the_segment_playing() {
        let mut session = Session::default();
        apply(&mut session, Op::Append { tracks: tracks(&[1, 2, 3]), group: Some(album("a")) });
        apply(&mut session, Op::Append { tracks: tracks(&[4, 5]), group: Some(radio(4)) });
        apply(&mut session, Op::Jump { index: 1 });
        apply(&mut session, Op::PlayNext { tracks: tracks(&[9, 8]), group: None });
        assert_eq!(ids(&session), vec![1, 2, 9, 8, 3, 4, 5]);
        assert_eq!(runs(&session), vec![vec![1, 2, 9, 8, 3], vec![4, 5]]);
        assert!(added(&session).is_empty(), "no segment of its own");
        assert_eq!(session.segments().len(), 2, "the album is still one run");

        // A generated list takes it the same way, with those not played yet.
        apply(&mut session, Op::Jump { index: 5 });
        apply(&mut session, Op::PlayNext { tracks: tracks(&[7]), group: None });
        assert_eq!(runs(&session), vec![vec![1, 2, 3], vec![4, 9, 8, 7, 5]]);

        // Played next with a kind of its own, it is a segment of its own.
        apply(&mut session, Op::PlayNext { tracks: tracks(&[6]), group: Some(album("b")) });
        assert_eq!(runs(&session).len(), 3);

        // Into an empty queue: what was added by hand.
        let mut session = Session::default();
        apply(&mut session, Op::PlayNext { tracks: tracks(&[1]), group: None });
        assert_eq!(added(&session), vec![vec![1]]);
    }

    #[test]
    fn what_is_added_by_hand_joins_the_segment_beside_it() {
        let mut session = loaded(&[1, 2], 0);
        assert_eq!(added(&session), vec![vec![1, 2]], "a plain queue is one segment");
        apply(&mut session, Op::Append { tracks: tracks(&[3]), group: None });
        assert_eq!(added(&session), vec![vec![1, 2, 3]]);

        // After an album, a new one: the album sits between them.
        apply(&mut session, Op::Append { tracks: tracks(&[4, 5]), group: Some(album("a")) });
        apply(&mut session, Op::Append { tracks: tracks(&[6]), group: None });
        assert_eq!(added(&session), vec![vec![1, 2, 3], vec![6]]);

        // Played next, right after the current track, which is one of them.
        apply(&mut session, Op::PlayNext { tracks: tracks(&[9]), group: None });
        assert_eq!(ids(&session), vec![1, 9, 2, 3, 4, 5, 6]);
        assert_eq!(added(&session), vec![vec![1, 9, 2, 3], vec![6]]);
    }

    /// Two runs taken in at once, by one op, still get an id each.
    #[test]
    fn segments_made_together_have_ids_of_their_own() {
        let mut session = Session {
            queue: tracks(&[1, 2, 3, 4, 5]),
            groups: vec![Group { id: 0, kind: album("a"), tracks: vec![3], continued: false }],
            ..Session::default()
        };
        apply(&mut session, Op::Append { tracks: tracks(&[6]), group: None });
        assert_eq!(added(&session), vec![vec![1, 2], vec![4, 5, 6]]);
        let ids: HashSet<u64> = session.groups.iter().map(|group| group.id).collect();
        assert_eq!(ids.len(), 3);
    }

    /// What a later build adds is read as a plain segment, not a reason to
    /// fail the whole session.
    #[test]
    fn a_mode_not_known_yet_reads_as_other() {
        let group: Group = serde_json::from_str(r#"{"id":4,"kind":{"kind":"generated","recipe":{"mode":"jukebox","seed":7}},"tracks":[7]}"#).unwrap();
        assert_eq!(group.kind, GroupKind::Generated { recipe: Recipe::Other });
        assert_eq!(Recipe::Other.carried_on(7), Recipe::Radio { seed: 7 });
    }

    #[test]
    fn a_station_is_endless_only_while_it_plays() {
        let recipe = Recipe::Station { name: "Trance".into(), styles: vec![], phrase: None, new: 0.5, energy: 0.0, seed: None, skip: 0 };
        let station = || Op::Load { tracks: tracks(&[1, 2, 3]), index: 0, group: Some(GroupKind::Generated { recipe: recipe.clone() }), what: None, on: false };
        let plain = || Op::Load { tracks: tracks(&[7, 8]), index: 0, group: None, what: None, on: false };
        let mut session = Session::default();
        apply(&mut session, station());
        assert!(session.endless);
        apply(&mut session, plain());
        assert!(!session.endless, "off again for what comes after it");
        apply(&mut session, station());
        let group = session.groups[0].id;
        apply(&mut session, Op::DropGroup { group });
        assert!(!session.endless, "stopped, nothing carries it on");
        // On by hand, before or during, it stays on.
        apply(&mut session, Op::Endless { on: true });
        apply(&mut session, station());
        apply(&mut session, plain());
        assert!(session.endless);
    }

    #[test]
    fn auto_on_makes_the_queue_endless_and_off_stops_it() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Auto { on: true });
        assert!(session.auto && session.endless);
        apply(&mut session, Op::Auto { on: false });
        assert!(!session.auto && !session.endless);
        // Endless stopped while Auto is on stops Auto with it, Auto
        // keeping the queue endless; started, it leaves Auto off.
        apply(&mut session, Op::Auto { on: true });
        apply(&mut session, Op::Endless { on: false });
        assert!(!session.auto && !session.endless);
        apply(&mut session, Op::Endless { on: true });
        assert!(!session.auto && session.endless);
    }

    #[test]
    fn steer_clears_how_far_it_had_steered() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Steer { steer: Some(Steer::More) });
        apply(&mut session, Op::Steered { to: 3 });
        assert_eq!((session.steer, session.steered_to), (Some(Steer::More), Some(3)));
        apply(&mut session, Op::Steer { steer: Some(Steer::Calmer) });
        assert_eq!((session.steer, session.steered_to), (Some(Steer::Calmer), None));
        apply(&mut session, Op::Steer { steer: None });
        assert_eq!(session.steer, None);
    }

    #[test]
    fn a_queue_played_after_a_set_is_not_steered_nor_mixed_as_the_set_was() {
        let live = || {
            let mut session = loaded(&[1, 2], 0);
            start(&mut session, &set_doc(&[3, 4, 5], &[]), clock(20, 0));
            for op in [Op::Auto { on: true }, Op::Steer { steer: Some(Steer::More) }, Op::Steered { to: 4 }, Op::Mixed { on: true }] {
                apply(&mut session, op);
            }
            session
        };
        for op in [Op::Load { tracks: tracks(&[6, 7]), index: 0, group: None, what: None, on: false }, Op::Clear] {
            let mut session = live();
            apply(&mut session, op);
            assert_eq!((session.steer, session.steered_to), (None, None));
            assert!(!session.auto && !session.endless && !session.mixed && session.set.is_none());
        }
        // A station goes on by itself, whatever Auto had done.
        let mut session = live();
        let station = GroupKind::Generated { recipe: Recipe::Station { name: "Trance".into(), styles: vec![], phrase: None, new: 0.5, energy: 0.0, seed: None, skip: 0 } };
        apply(&mut session, Op::Load { tracks: tracks(&[6, 7]), index: 0, group: Some(station), what: None, on: false });
        assert!(session.endless && session.lent && !session.auto);
        // Mixing turned on for ordinary music is kept from one list to the next.
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Mixed { on: true });
        apply(&mut session, Op::Load { tracks: tracks(&[6, 7]), index: 0, group: None, what: None, on: false });
        assert!(session.mixed);
    }

    #[test]
    fn how_far_steering_got_follows_a_steered_track_swapped_out() {
        let mut session = loaded(&[1, 2, 3, 4, 5, 6], 0);
        apply(&mut session, Op::Steer { steer: Some(Steer::More) });
        apply(&mut session, Op::Steered { to: 4 });
        // Auto's swap of the row.
        apply(&mut session, Op::Place { track: track(40), at: 3, replace: true });
        assert_eq!(session.steered_to, Some(40));
        // A fill over it and the row after: the track now on that row.
        apply(&mut session, Op::Fill { from: 1, to: 5, tracks: tracks(&[7, 8, 9]), kind: None });
        assert_eq!(ids(&session), vec![1, 2, 7, 8, 9, 6]);
        assert_eq!(session.steered_to, Some(8));
        // A fill of fewer rows: the last track put in.
        apply(&mut session, Op::Fill { from: 1, to: 5, tracks: tracks(&[10]), kind: None });
        assert_eq!(session.steered_to, Some(10));
        // Moved, it is still held: nothing to follow.
        apply(&mut session, Op::Move { from: 2, to: 1 });
        assert_eq!(session.steered_to, Some(10));
    }

    #[test]
    fn how_far_steering_got_steps_back_when_its_track_is_dropped() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        apply(&mut session, Op::Steered { to: 4 });
        apply(&mut session, Op::Remove { at: 3 });
        assert_eq!(session.steered_to, Some(3));
        // Dropped back past the track playing: cleared.
        let mut session = loaded(&[1, 2, 3, 4, 5], 2);
        apply(&mut session, Op::Steered { to: 4 });
        apply(&mut session, Op::Jump { index: 3 });
        apply(&mut session, Op::Remove { at: 3 });
        assert_eq!(session.steered_to, None);
        // The whole queue loaded anew: cleared.
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Steered { to: 3 });
        apply(&mut session, Op::Load { tracks: tracks(&[7, 8]), index: 0, group: None, what: None, on: false });
        assert_eq!(session.steered_to, None);
    }

    /// Review Focus 5: an older build reads a session with the new fields.
    #[test]
    fn a_session_with_auto_and_steer_reads_in_an_older_shape() {
        #[derive(Deserialize)]
        struct Older {
            queue: Vec<RemoteTrack>,
            endless: bool,
        }
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Auto { on: true });
        apply(&mut session, Op::Steer { steer: Some(Steer::Hold) });
        apply(&mut session, Op::Steered { to: 2 });
        let json = serde_json::to_string(&session).unwrap();
        assert!(json.contains("\"auto\":true") && json.contains("\"steer\":\"hold\"") && json.contains("\"steered_to\":2"));
        let older: Older = serde_json::from_str(&json).unwrap();
        assert!(older.endless);
        assert_eq!(older.queue.len(), 2);
        let again: Session = serde_json::from_str(&json).unwrap();
        assert_eq!((again.auto, again.steer, again.steered_to), (true, Some(Steer::Hold), Some(2)));
    }

    #[test]
    fn an_unknown_recipe_still_reads_as_other() {
        let group: Group = serde_json::from_str(r#"{"id":4,"kind":{"kind":"generated","recipe":{"mode":"steer-sideways","seed":7}},"tracks":[7]}"#).unwrap();
        assert_eq!(group.kind, GroupKind::Generated { recipe: Recipe::Other });
        let steer = Recipe::Steer { seed: 7, steer: Steer::More, from_energy: Some(0.4) };
        let json = serde_json::to_string(&steer).unwrap();
        assert_eq!(serde_json::from_str::<Recipe>(&json).unwrap(), steer);
        assert_eq!(steer.carried_on(9), Recipe::Steer { seed: 9, steer: Steer::More, from_energy: None });
    }

    #[test]
    fn a_kind_not_known_yet_reads_as_other() {
        let kind: GroupKind = serde_json::from_str(r#"{"kind":"jukebox","plan":{"tracks":[1,2]}}"#).unwrap();
        assert_eq!(kind, GroupKind::Other);
        let group: Group = serde_json::from_str(r#"{"id":3,"kind":{"kind":"something-new"},"tracks":[7]}"#).unwrap();
        assert_eq!(group.kind, GroupKind::Other);
    }

    #[test]
    fn a_segment_knows_how_far_along_it_is() {
        let mut session = Session::default();
        let timed = |ids: &[i64]| -> Vec<RemoteTrack> {
            tracks(ids).into_iter().map(|mut track| { track.duration = Some(100); track }).collect()
        };
        apply(&mut session, Op::Load { tracks: timed(&[1, 2, 3]), index: 1, group: Some(album("a")), what: None, on: false });
        apply(&mut session, Op::Append { tracks: timed(&[4, 5]), group: Some(radio(1)) });
        session.position = 40.0;
        let segments = session.segments();
        assert_eq!(segments.len(), 2);
        let (album, radio) = (&segments[0], &segments[1]);
        assert_eq!((album.rows.clone(), album.total, album.played, album.playing), (0..3, 3, 1, true));
        assert_eq!(album.seconds_left, 160.0, "the rest of 2, and 3");
        assert!(album.timed);
        assert_eq!((radio.rows.clone(), radio.total, radio.played, radio.playing), (3..5, 2, 0, false));
        assert_eq!(radio.seconds_left, 200.0);
    }

    #[test]
    fn a_segment_extends_after_its_last_row() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[2, 3]), group: Some(radio(1)) });
        apply(&mut session, Op::Append { tracks: tracks(&[4]), group: None });
        let group = session.groups.iter().find(|g| g.kind == radio(1)).unwrap().id;
        apply(&mut session, Op::Extend { group, tracks: tracks(&[5, 2, 6]) });
        assert_eq!(ids(&session), vec![1, 2, 3, 5, 6, 4], "2 is queued already");
        assert_eq!(runs(&session), vec![vec![2, 3, 5, 6]]);
    }

    #[test]
    fn skipping_a_segment_plays_what_follows_it() {
        let mut session = Session::default();
        apply(&mut session, Op::Load { tracks: tracks(&[1, 2, 3]), index: 0, group: Some(album("a")), what: None, on: false });
        apply(&mut session, Op::Append { tracks: tracks(&[4]), group: None });
        let group = session.groups[0].id;
        apply(&mut session, Op::SkipGroup { group });
        assert_eq!(session.current().map(|t| t.id), Some(4));
        // Nothing after the last one: it stays.
        let last = session.group_of(4).unwrap().id;
        apply(&mut session, Op::SkipGroup { group: last });
        assert_eq!(session.current().map(|t| t.id), Some(4));
    }

    #[test]
    fn an_endless_queue_wants_more_near_its_end_in_its_last_mode() {
        let mut session = loaded(&[1, 2, 3, 4, 5, 6], 0);
        let wave = GroupKind::Generated {
            recipe: Recipe::Wave { seed: None, shape: crate::api::Shape::Saw, reach: 0.5, skip: 2 },
        };
        apply(&mut session, Op::Append { tracks: tracks(&[7, 8]), group: Some(wave) });
        assert_eq!(session.wants_more(), None, "not endless");
        apply(&mut session, Op::Endless { on: true });
        assert_eq!(session.wants_more(), None, "seven tracks to go");
        apply(&mut session, Op::Jump { index: 4 });
        let onward = session.wants_more().expect("three to go");
        assert_eq!(onward.navigation, Some(session.group_of(8).unwrap().id));
        assert_eq!(onward.from, 8);
        let recipe = Recipe::Wave { seed: Some(8), shape: crate::api::Shape::Saw, reach: 0.5, skip: 0 };
        assert_eq!(onward.carry, Carry::Generate(recipe.clone()));

        apply(&mut session, Op::Carry { tracks: tracks(&[9, 8, 10]), kind: GroupKind::Generated { recipe }, parts: vec![] });
        assert_eq!(ids(&session), vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
        assert!(session.group_of(10).unwrap().continued);
        assert_eq!(session.wants_more(), None, "five to go again");
    }

    #[test]
    fn the_queue_goes_on_in_its_last_navigation_mode() {
        let generate = |session: &Session, row| session.onward(row).map(|onward| onward.carry);
        let neighbours = GroupKind::Generated { recipe: Recipe::Neighbours { seed: 1 } };
        let mut session = loaded(&[1, 2], 0);
        assert_eq!(generate(&session, 1), Some(Carry::Generate(Recipe::Radio { seed: 2 })), "nothing navigated");
        apply(&mut session, Op::Append { tracks: tracks(&[3, 4]), group: Some(neighbours) });
        apply(&mut session, Op::Append { tracks: tracks(&[5, 6]), group: Some(album("a")) });
        apply(&mut session, Op::Append { tracks: tracks(&[7]), group: None });
        // The album and what was added after the neighbours change nothing.
        let onward = session.onward(6).unwrap();
        assert_eq!(onward.carry, Carry::Generate(Recipe::Neighbours { seed: 7 }));
        assert_eq!(onward.navigation, Some(session.group_of(3).unwrap().id));
        // Up to the album's last row, the same: an album's extend.
        assert_eq!(generate(&session, 5), Some(Carry::Generate(Recipe::Neighbours { seed: 6 })));
        // Up to the tracks before the neighbours, there was none.
        assert_eq!(generate(&session, 1), Some(Carry::Generate(Recipe::Radio { seed: 2 })));
        assert_eq!(generate(&session, 9), None);

        // A path has no destination left past its end.
        apply(&mut session, Op::Append { tracks: tracks(&[8]), group: Some(GroupKind::Generated { recipe: Recipe::Path { a: 1, b: 2, even: true } }) });
        apply(&mut session, Op::Append { tracks: tracks(&[9]), group: Some(album("b")) });
        assert_eq!(generate(&session, 8), Some(Carry::Generate(Recipe::Radio { seed: 9 })));
        let mood = Recipe::Mood { phrase: "rain".into() };
        assert_eq!(mood.carried_on(4), mood);
        // A station as it was tuned, and as the same one.
        let station = |seed, skip| Recipe::Station { name: "Trance".into(), styles: vec![crate::styles::Style::Trance], phrase: None, new: 0.8, energy: -0.5, seed, skip };
        assert_eq!(station(None, 3).carried_on(4), station(Some(4), 0));
        assert!(station(None, 3).same_station(&station(Some(4), 0)) && !station(None, 0).same_station(&mood));
        // Favourites go on as favourites from the last track, opening on it
        // rather than on another like.
        let favourites = Recipe::Favourites { seed: None, skip: 3 };
        assert_eq!(favourites.carried_on(4), Recipe::Favourites { seed: Some(4), skip: 0 });
        apply(&mut session, Op::Append { tracks: tracks(&[10]), group: Some(GroupKind::Generated { recipe: favourites }) });
        assert_eq!(generate(&session, 9), Some(Carry::Generate(Recipe::Favourites { seed: Some(10), skip: 0 })));
        // An artist radio goes on as the same artist's, from the last track.
        let artist = Recipe::Artist { artist: 5, name: "Low".into(), seed: None, skip: 2 };
        let onward = Recipe::Artist { artist: 5, name: "Low".into(), seed: Some(11), skip: 0 };
        assert_eq!(artist.carried_on(11), onward);
        apply(&mut session, Op::Append { tracks: tracks(&[11]), group: Some(GroupKind::Generated { recipe: artist }) });
        assert_eq!(generate(&session, 10), Some(Carry::Generate(onward)));
    }

    /// A mix of tracks 11 to 14 over 400 seconds, the third transition
    /// without a swap.
    fn mix() -> MixSegment {
        let cue = |track_id, enters, leaves, transition, swap| MixCue { own: None, track_id, enters, leaves, transition, swap };
        MixSegment {
            from: "track 11".into(),
            like: None,
            key: "k".into(),
            stream: "/api/mix/render/k/stream/s".into(),
            seconds: 400.0,
            cues: vec![
                cue(11, 0.0, 130.0, Some((100.0, 130.0)), Some(115.0)),
                cue(12, 100.0, 250.0, Some((220.0, 250.0)), Some(235.0)),
                cue(13, 220.0, 330.0, Some((300.0, 330.0)), None),
                cue(14, 300.0, 400.0, None, None),
            ],
            ways: vec![MixWay::default(); 3],
        }
    }

    /// A mix whose plan is these tracks.
    fn mix_of(ids: &[i64]) -> GroupKind {
        let cues = ids.iter().map(|&track_id| MixCue { own: None, track_id, enters: 0.0, leaves: 0.0, transition: None, swap: None }).collect();
        GroupKind::Mix(MixSegment { cues, ..MixSegment::default() })
    }

    /// Tracks 1 and 2 played whole, then the mix, playing its first track.
    fn mixing() -> Session {
        let mut session = loaded(&[1, 2], 1);
        apply(&mut session, Op::Section { tracks: tracks(&[11, 12, 13, 14]), kind: GroupKind::Mix(mix()), replace: None, put: None });
        apply(&mut session, Op::Jump { index: 2 });
        session
    }

    fn mixed_rows(session: &Session) -> Vec<Option<usize>> {
        (0..session.queue.len()).map(|row| session.mixed(row).map(|mixed| mixed.cue)).collect()
    }

    #[test]
    fn a_mixs_tracks_hand_over_at_their_bass_swaps() {
        let mix = mix();
        assert_eq!(mix.spans(), vec![(0.0, 115.0), (115.0, 235.0), (235.0, 315.0), (315.0, 400.0)]);
        assert_eq!(mix.span_of(13), Some((2, (235.0, 315.0))));
        assert_eq!(mix.span_of(99), None);
        assert_eq!(mix.cue_at(0.0), Some(0));
        assert_eq!(mix.cue_at(114.9), Some(0));
        assert_eq!(mix.cue_at(115.0), Some(1), "the swap is the next track's");
        assert_eq!(mix.cue_at(500.0), Some(3));
        assert_eq!(MixSegment::default().cue_at(1.0), None);
    }

    #[test]
    fn a_mixs_spans_never_run_backwards() {
        let mut mix = mix();
        // A swap before the one into it, and one past the end.
        mix.cues[1].swap = Some(50.0);
        mix.cues[2].swap = Some(900.0);
        assert_eq!(mix.spans(), vec![(0.0, 115.0), (115.0, 115.0), (115.0, 400.0), (400.0, 400.0)]);
    }

    #[test]
    fn a_mix_in_plan_order_plays_from_its_stream() {
        let session = mixing();
        assert_eq!(mixed_rows(&session), vec![None, None, Some(0), Some(1), Some(2), Some(3)]);
        let second = session.mixed(3).unwrap();
        assert_eq!((second.start, second.end, second.length()), (115.0, 235.0, 120.0));
        assert_eq!(second.group, session.group_of(12).unwrap().id);
    }

    #[test]
    fn a_mix_lands_after_the_generated_ones() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Section { tracks: tracks(&[11, 12, 13, 14]), kind: GroupKind::Mix(mix()), replace: None, put: None });
        apply(&mut session, Op::Section { tracks: tracks(&[5, 6]), kind: radio(1), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 11, 12, 13, 14, 5, 6]);
    }

    #[test]
    fn a_mix_with_no_rows_to_come_takes_them_back_right_after_its_last() {
        // 12 playing, the mix cut after it, 13 and 14 a mix of their own,
        // and radio after.
        let mut session = mixing();
        apply(&mut session, Op::Jump { index: 3 });
        apply(&mut session, Op::Section { tracks: tracks(&[7, 8]), kind: radio(1), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 13, 14, 7, 8]);
        let group = session.group_of(11).unwrap().id;
        let mut head = mix();
        head.key = "head".into();
        head.cues.truncate(2);
        head.ways.truncate(1);
        let mut tail = mix();
        tail.key = "tail".into();
        tail.cues.drain(..2);
        tail.ways.drain(..2);
        apply(&mut session, Op::Section { tracks: tracks(&[11, 12]), kind: GroupKind::Mix(head), replace: Some(group), put: None });
        apply(&mut session, Op::After { group, tracks: tracks(&[13, 14]), kind: GroupKind::Mix(tail) });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 13, 14, 7, 8]);
        assert_ne!(session.group_of(13).map(|tail| tail.id), Some(group));

        // The whole mix again: 13 and 14 go back right after 12.
        apply(&mut session, Op::Section { tracks: tracks(&[13, 14]), kind: GroupKind::Mix(mix()), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 13, 14, 7, 8]);
        assert_eq!(session.group_of(13).map(|mix| mix.id), Some(group));
    }

    #[test]
    fn rows_that_leave_the_plan_play_as_plain_tracks() {
        // 13 moved to the end: it, and those it was between, deviate.
        let mut session = mixing();
        apply(&mut session, Op::Move { from: 4, to: 5 });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 14, 13]);
        assert_eq!(mixed_rows(&session), vec![None, None, Some(0), None, None, None]);

        // 12 removed: 11 no longer goes on into it, 13 no longer comes from
        // it, and 14 still follows 13.
        let mut session = mixing();
        apply(&mut session, Op::Remove { at: 3 });
        assert_eq!(mixed_rows(&session), vec![None, None, None, None, Some(3)]);

        // A track played next in the middle of it joins it as a plain row:
        // the mix stays one segment, its rows either side of it plain.
        let mut session = mixing();
        apply(&mut session, Op::Jump { index: 3 });
        let mix = session.group_of(12).unwrap().id;
        apply(&mut session, Op::PlayNext { tracks: tracks(&[7]), group: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 7, 13, 14]);
        assert_eq!(session.group_of(7).unwrap().id, mix);
        assert_eq!(mixed_rows(&session), vec![None, None, Some(0), None, None, None, Some(3)]);
    }

    #[test]
    fn a_mix_whose_first_track_was_playing_starts_from_its_second() {
        // The mix was made from the track playing, which is not queued
        // twice: the next of the mix plays from the stream, from the swap.
        let mut session = loaded(&[1, 11], 1);
        apply(&mut session, Op::Section { tracks: tracks(&[11, 12, 13, 14]), kind: GroupKind::Mix(mix()), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 11, 12, 13, 14]);
        assert_eq!(mixed_rows(&session), vec![None, None, Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn a_mixed_track_is_as_long_as_its_part_of_the_stream() {
        let mut session = mixing();
        session.queue[0].duration = Some(200);
        session.queue[1].duration = Some(300);
        assert_eq!(session.length(1), Some(300.0));
        assert_eq!(session.length(3), Some(120.0));
        apply(&mut session, Op::Jump { index: 3 });
        session.position = 20.0;
        let segments = session.segments();
        let mix = segments.iter().find(|segment| segment.playing).unwrap();
        assert_eq!(mix.length, Some(120.0));
        assert!(mix.timed);
        assert_eq!(mix.seconds_left, 400.0 - 115.0 - 20.0, "the rest of the stream");

        // The clock stops at the swap, not at the track's own length.
        let clocked = Clocked::new(Session { playing: true, position: 500.0, ..session });
        assert_eq!(clocked.position(), 120.0);
    }

    #[test]
    fn the_output_places_the_stream_in_the_current_track() {
        let mut session = mixing();
        apply(&mut session, Op::Jump { index: 3 });
        let group = session.group_of(12).unwrap().id;
        let place = |at| session.place_in_mix(group, at).map(|placed| (placed.position, placed.length, placed.past));
        assert_eq!(place(135.0), Some((20.0, 120.0, false)));
        assert_eq!(place(100.0), Some((0.0, 120.0, false)), "not there yet");
        assert_eq!(place(235.0), Some((120.0, 120.0, true)), "on into 13");
        assert_eq!(session.place_in_mix(group + 100, 135.0), None);

        // The last track's end is the stream's own.
        let mut last = session.clone();
        apply(&mut last, Op::Jump { index: 5 });
        assert_eq!(last.place_in_mix(group, 400.5).map(|placed| placed.past), Some(false));

        // Crossing ends the track as the end of a track does, once.
        apply(&mut session, Op::Ended { index: 3 });
        apply(&mut session, Op::Ended { index: 3 });
        assert_eq!(session.current().map(|t| t.id), Some(13));
        assert_eq!(session.mixed(4).map(|mixed| mixed.start), Some(235.0));
    }

    #[test]
    fn a_mix_survives_a_trip_through_json() {
        let session = mixing();
        let read: Session = serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!(read, sent(&session));
        // One shaped otherwise reads as a mix with nothing to play from.
        let group: Group = serde_json::from_str(r#"{"id":3,"kind":{"kind":"mix","plan":[1]},"tracks":[7]}"#).unwrap();
        assert_eq!(group.kind, GroupKind::Mix(MixSegment::default()));
    }

    /// A run of 1, 2 and 3 over 300 seconds, each handing over 100 seconds
    /// after the one before.
    fn run() -> MixRun {
        let cue = |track_id, enters, transition: Option<(f64, f64)>| MixCue {
            own: None,
            track_id,
            enters,
            leaves: transition.map_or(300.0, |(_, end)| end),
            transition,
            swap: transition.map(|(a, b)| (a + b) / 2.0),
        };
        MixSegment {
            key: "run".into(),
            seconds: 300.0,
            cues: vec![cue(1, 0.0, Some((90.0, 110.0))), cue(2, 90.0, Some((190.0, 210.0))), cue(3, 190.0, None)],
            ways: vec![MixWay::default(); 2],
            ..MixSegment::default()
        }
    }

    #[test]
    fn a_gap_is_its_runs_way_or_its_cut_or_waiting() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        let scored = |score| MixWay { score, ..MixWay::default() };
        let run = MixSegment { ways: vec![scored(0.6), scored(0.2)], ..run() };
        // Not mixed: each played whole into the next.
        assert_eq!(session.gap(2), Some(Gap::Whole));
        apply(&mut session, Op::Mixed { on: true });
        // Mixed, and nothing laid out yet.
        assert_eq!(session.gap(2), Some(Gap::Waiting));
        let why = vec![(3, CutWhy::Tempo)];
        apply(&mut session, Op::Mixing { runs: vec![run], cuts: vec![3, 4], why, unfit: Vec::new() });
        // Mixed: the run's way out of the row.
        assert_eq!(session.gap(0), Some(Gap::Mixed(Some(&scored(0.6)))));
        assert_eq!(session.gap(1), Some(Gap::Mixed(Some(&scored(0.2)))));
        // Cut: why, as the mixer said, or unknown when it did not.
        assert_eq!(session.gap(2), Some(Gap::Cut(CutWhy::Tempo)));
        assert_eq!(session.gap(3), Some(Gap::Cut(CutWhy::Unknown)));
        // Nothing past the last row.
        assert_eq!(session.gap(4), None);
        assert_eq!(session.gap(5), None);

        // An edit leaves the layout speaking of the queue before: its runs
        // and cuts wait for the next, but for the way out of the row
        // playing, which the player goes on with meanwhile.
        apply(&mut session, Op::Append { tracks: tracks(&[6]), group: None });
        assert_eq!(session.gap(0), Some(Gap::Mixed(Some(&scored(0.6)))), "being played");
        assert_eq!(session.gap(1), Some(Gap::Waiting));
        assert_eq!(session.gap(2), Some(Gap::Waiting));
        assert_eq!(session.gap(4), Some(Gap::Waiting));

        // Not mixed, each plays whole again.
        apply(&mut session, Op::Mixed { on: false });
        assert_eq!(session.gap(2), Some(Gap::Whole));
    }

    #[test]
    fn a_gap_out_of_the_row_playing_reads_an_old_cut() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Mixed { on: true });
        apply(&mut session, Op::Mixing { runs: Vec::new(), cuts: vec![1, 2], why: vec![(1, CutWhy::Playing)], unfit: Vec::new() });
        apply(&mut session, Op::Append { tracks: tracks(&[4]), group: None });
        assert_eq!(session.gap(0), Some(Gap::Cut(CutWhy::Playing)));
        assert_eq!(session.gap(1), Some(Gap::Waiting));
    }

    #[test]
    fn a_layout_says_which_queue_it_was_laid_for() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        assert_eq!(session.laid_for, 0);
        apply(&mut session, Op::Mixed { on: true });
        let version = session.queue_version;
        apply(&mut session, Op::Mixing { runs: Vec::new(), cuts: vec![2], why: Vec::new(), unfit: Vec::new() });
        assert_eq!(session.laid_for, version);
        // An edit leaves it behind, until the next layout.
        apply(&mut session, Op::Remove { at: 3 });
        assert_ne!(session.laid_for, session.queue_version);
        // Read back, and left out when never laid.
        let read: Session = serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!(read.laid_for, version);
        let never = serde_json::to_value(loaded(&[1], 0)).unwrap();
        assert!(never.get("laid_for").is_none());
        // Off, it goes with the rest of the layout.
        apply(&mut session, Op::Mixed { on: false });
        assert_eq!(session.laid_for, 0);
    }

    #[test]
    fn a_gap_in_a_mix_segment_is_its_plan_whether_mixed_or_laid_out() {
        let mut session = loaded(&[1], 0);
        let plan = MixSegment { key: "seg".into(), ..run() };
        let ways = vec![MixWay { score: 0.4, ..MixWay::default() }, MixWay { score: 0.7, ..MixWay::default() }];
        let mix = MixSegment { ways: ways.clone(), cues: plan.cues.iter().map(|cue| MixCue { track_id: cue.track_id + 10, ..cue.clone() }).collect(), ..plan };
        apply(&mut session, Op::Append { tracks: [11, 12, 13].map(|id| RemoteTrack { id, ..Default::default() }).to_vec(), group: Some(GroupKind::Mix(mix)) });
        assert_eq!(session.gap(1), Some(Gap::Mixed(Some(&ways[0]))));
        assert_eq!(session.gap(2), Some(Gap::Mixed(Some(&ways[1]))));
        assert_eq!(session.gap(0), Some(Gap::Whole), "into the segment from a plain track");
        // Its plan is its own, not a layout's: an edit leaves it known.
        apply(&mut session, Op::Mixed { on: true });
        apply(&mut session, Op::Append { tracks: tracks(&[5]), group: None });
        assert_ne!(session.laid_for, session.queue_version);
        assert_eq!(session.gap(2), Some(Gap::Mixed(Some(&ways[1]))));
    }

    #[test]
    fn a_mix_segments_rows_are_held_while_the_queue_is_not_mixed() {
        let mut session = loaded(&[1], 0);
        let mix = MixSegment { key: "seg".into(), cues: run().cues.iter().map(|cue| MixCue { track_id: cue.track_id + 10, ..cue.clone() }).collect(), ..run() };
        apply(&mut session, Op::Append { tracks: tracks(&[11, 12, 13]), group: Some(GroupKind::Mix(mix)) });
        apply(&mut session, Op::Append { tracks: tracks(&[2]), group: None });
        assert_eq!((0..5).map(|row| session.holds_mix(row)).collect::<Vec<_>>(), vec![false, true, true, true, false]);
        // Mixed, the mixer lays its rows out whatever is changed.
        apply(&mut session, Op::Mixed { on: true });
        assert!((0..5).all(|row| !session.holds_mix(row)));
    }

    fn streamed_rows(session: &Session) -> Vec<Option<(i64, usize)>> {
        (0..session.queue.len()).map(|row| session.streamed(row).map(|streamed| (streamed.anchor(), streamed.cue))).collect()
    }

    #[test]
    fn a_mixed_queue_plays_its_runs_rows_from_their_streams() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        session.queue[3].duration = Some(200);
        // Taken only while the queue is mixed.
        apply(&mut session, Op::Mixing { runs: vec![run()], cuts: vec![3], why: Vec::new(), unfit: Vec::new() });
        assert!(session.mixing.is_empty());
        apply(&mut session, Op::Mixed { on: true });
        apply(&mut session, Op::Mixing { runs: vec![run()], cuts: vec![3], why: Vec::new(), unfit: Vec::new() });
        assert_eq!(streamed_rows(&session), vec![Some((1, 0)), Some((1, 1)), Some((1, 2)), None]);
        assert_eq!((0..4).map(|row| session.length(row)).collect::<Vec<_>>(), vec![Some(100.0), Some(100.0), Some(100.0), Some(200.0)]);
        assert_eq!((0..4).map(|row| session.join(row)).collect::<Vec<_>>(), vec![Some(Join::Mixed), Some(Join::Mixed), Some(Join::Cut), None]);
        assert_eq!(session.render_for(1).map(|render| render.key.as_str()), Some("run"));

        // A row moved out of the run's order plays plainly, and so do those
        // it was between; nothing is said of how they join any more.
        let mut moved = session.clone();
        apply(&mut moved, Op::Move { from: 1, to: 3 });
        assert_eq!(streamed_rows(&moved), vec![None, None, None, None]);
        assert_eq!(moved.join(0), None);

        // Off, the runs go with it.
        session.cut_why = vec![(3, CutWhy::Tempo)];
        session.unfit = vec![1];
        apply(&mut session, Op::Mixed { on: false });
        assert!(session.mixing.is_empty() && session.cuts.is_empty() && session.cut_why.is_empty() && session.unfit.is_empty());
        assert_eq!(streamed_rows(&session), vec![None; 4]);
    }

    #[test]
    fn a_run_laid_over_a_mix_segment_is_what_its_rows_play() {
        let mut session = mixing();
        apply(&mut session, Op::Mixed { on: true });
        let segment = mix();
        // The run carries the segment's plan on into track 1, which is queued
        // before it here; what matters is the order of its own rows.
        let mut carried = segment.clone();
        carried.key = "carried".into();
        apply(&mut session, Op::Mixing { runs: vec![carried], cuts: Vec::new(), why: Vec::new(), unfit: Vec::new() });
        let streamed = session.streamed(3).unwrap();
        assert_eq!((streamed.anchor(), streamed.cue, streamed.render.key.as_str()), (11, 1, "carried"));
        assert_eq!(session.mixed(3).map(|mixed| mixed.cue), Some(1), "the segment's own mapping stays");
        assert_eq!(session.render_for(11).map(|render| render.key.as_str()), Some("carried"));
        // Without the run, the segment's own.
        session.mixing.clear();
        assert_eq!(session.render_for(11).map(|render| render.key.as_str()), Some("k"));
        assert_eq!(session.render_for(99), None);
    }

    #[test]
    fn a_mixed_session_reads_in_older_and_newer_builds() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Mixed { on: true });
        apply(&mut session, Op::Cut { cut: Cut::Whole });
        let why = vec![(3, CutWhy::NotAnalysed(4))];
        apply(&mut session, Op::Mixing { runs: vec![run()], cuts: vec![3], why: why.clone(), unfit: vec![1] });
        assert_eq!((&session.cut_why, &session.unfit), (&why, &vec![1]));
        let json = serde_json::to_string(&session).unwrap();
        let read: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(read, sent(&session));
        // The server cuts the JSON at the queue: nothing with text before it.
        let queue = json.find(r#""queue":"#).unwrap();
        for field in ["cut", "mixing", "cut_why", "unfit"] {
            assert!(!json[..queue].contains(&format!(r#""{field}""#)), "{field}");
        }
        // A reason a newer build gives reads as unknown.
        let mut newer: serde_json::Value = serde_json::to_value(&session).unwrap();
        newer["cut_why"] = serde_json::json!([[3, { "too-far": 2 }]]);
        assert_eq!(serde_json::from_value::<Session>(newer).unwrap().cut_why, vec![(3, CutWhy::Unknown)]);
        // An op from a build before the reasons.
        let op: Op = serde_json::from_str(r#"{"op":"mixing","runs":[],"cuts":[3]}"#).unwrap();
        assert_eq!(op, Op::Mixing { runs: Vec::new(), cuts: vec![3], why: Vec::new(), unfit: Vec::new() });

        // From a build before it, and one with a style this one does not know.
        let mut old: serde_json::Value = serde_json::to_value(&session).unwrap();
        for field in ["mixed", "cut", "mixing", "cuts", "cut_why", "unfit"] {
            old.as_object_mut().unwrap().remove(field);
        }
        let read: Session = serde_json::from_value(old.clone()).unwrap();
        assert!(!read.mixed && read.cut == Cut::Dj && read.mixing.is_empty());
        old["cut"] = "by-ear".into();
        assert_eq!(serde_json::from_value::<Session>(old).unwrap().cut, Cut::Dj);
        let op: Op = serde_json::from_str(r#"{"op":"cut","cut":"whole"}"#).unwrap();
        assert_eq!(op, Op::Cut { cut: Cut::Whole });
    }

    /// `mix()` kept to track `through` and going on into `rest`, each
    /// track 100 seconds after the one before, as a render of it would.
    fn replanned(through: i64, rest: &[i64]) -> MixSegment {
        let old = mix();
        let keep = old.cues.iter().position(|cue| cue.track_id == through).unwrap();
        let mut cues = old.cues[..keep].to_vec();
        let mut at = old.cues[keep].enters;
        for (k, &track_id) in std::iter::once(&through).chain(rest).enumerate() {
            let last = k == rest.len();
            let out = (at + 90.0, at + 120.0);
            cues.push(MixCue {
                own: None,
                track_id,
                enters: at,
                leaves: if last { at + 120.0 } else { out.1 },
                transition: (!last).then_some(out),
                swap: (!last).then_some(out.0 + 15.0),
            });
            at = out.0;
        }
        let mut ways = old.ways[..keep].to_vec();
        ways.extend(rest.iter().map(|&to| MixWay { to, ..MixWay::default() }));
        let seconds = cues.last().unwrap().leaves;
        MixSegment { key: format!("to {through}"), seconds, cues, ways, ..old }
    }

    #[test]
    fn replanning_a_mix_never_cuts_the_track_playing() {
        let mut session = mixing();
        apply(&mut session, Op::Jump { index: 3 });
        session.position = 30.0;
        let (group, cue) = (session.group_of(12).unwrap().id, session.cue);
        let new = replanned(13, &[8, 9]);
        // Sent: the new plan but what has played and is playing.
        apply(&mut session, Op::Section { tracks: tracks(&[13, 8, 9]), kind: GroupKind::Mix(new.clone()), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 13, 8, 9]);
        assert_eq!((session.index, session.cue, session.position), (3, cue, 30.0), "nothing jumps or seeks");
        assert_eq!(session.group_of(12).unwrap().id, group, "the same segment");
        assert_eq!(session.group_of(12).unwrap().kind, GroupKind::Mix(new.clone()));
        assert_eq!(mixed_rows(&session), vec![None, None, Some(0), Some(1), Some(2), Some(3), Some(4)]);
        // The track playing is where it was in the old stream, and the old
        // and new streams sound alike until 13 mixes out.
        assert_eq!(session.stream_at(group), Some(115.0 + 30.0));
        assert_eq!(mix().agrees_with(&new), 300.0);
        assert!(new.open_from(145.0) <= 1, "12's way out can still change");
    }

    #[test]
    fn a_mix_replanned_from_the_track_playing_keeps_it_and_what_has_played() {
        let mut session = mixing();
        apply(&mut session, Op::Jump { index: 3 });
        let group = session.group_of(12).unwrap().id;
        apply(&mut session, Op::Section { tracks: tracks(&[8, 9]), kind: GroupKind::Mix(replanned(12, &[8, 9])), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 8, 9]);
        assert_eq!(session.index, 3);
        let mut members = session.group_of(12).unwrap().tracks.clone();
        members.sort();
        assert_eq!(members, vec![8, 9, 11, 12], "what has played stays in it");
        assert_eq!(mixed_rows(&session), vec![None, None, Some(0), Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn a_mix_takes_its_tracks_from_the_rest_of_the_queue() {
        // 7 was added by hand after the mix, then added to it after 12.
        let mut session = mixing();
        apply(&mut session, Op::Append { tracks: tracks(&[7, 5]), group: None });
        let group = session.group_of(12).unwrap().id;
        apply(&mut session, Op::Section { tracks: tracks(&[12, 7, 13, 14]), kind: GroupKind::Mix(replanned(12, &[7, 13, 14])), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 7, 13, 14, 5]);
        assert_eq!(session.group_of(7).unwrap().id, group);
        assert_eq!(session.group_of(5).unwrap().kind, GroupKind::Added);
        assert!(mixed_rows(&session)[2..7].iter().all(Option::is_some));

        // A list still leaves what is queued where it is.
        let mut session = mixing();
        apply(&mut session, Op::Append { tracks: tracks(&[7]), group: None });
        apply(&mut session, Op::Section { tracks: tracks(&[7, 8]), kind: radio(1), replace: None, put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 13, 14, 8, 7]);
    }

    #[test]
    fn a_track_dropped_from_a_mix_leaves_its_neighbours_mixed() {
        let mut session = mixing();
        let group = session.group_of(12).unwrap().id;
        // 13 out, 12 mixed straight into 14.
        let mut new = mix();
        new.key = "without 13".into();
        new.cues.remove(2);
        new.ways.remove(2);
        apply(&mut session, Op::Section { tracks: tracks(&[12, 14]), kind: GroupKind::Mix(new), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 14]);
        assert_eq!(mixed_rows(&session), vec![None, None, Some(0), Some(1), Some(2)]);
    }

    /// A request goes into a mix's rows without being of its plan: whatever
    /// the mix is planned into later, it stays, and an undo puts all back.
    #[test]
    fn a_request_outlives_any_later_edit_of_the_mix() {
        let mut session = mixing();
        let group = session.group_of(12).unwrap().id;
        let version = session.queue_version;
        session.apply(Op::Place { track: track(50), at: 4, replace: false }, version, 7).unwrap();
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 50, 13, 14]);
        let asked = session.clone();
        let edit = |rows: &[i64], mix: MixSegment| Op::Section { tracks: tracks(rows), kind: GroupKind::Mix(mix), replace: Some(group), put: None };

        // 13 dropped: it stays after 12, which it followed.
        let mut without = mix();
        without.key = "without 13".into();
        without.cues.remove(2);
        without.ways.remove(2);
        let drop = edit(&[11, 12, 14], without.clone());
        let undo = crate::mix_edit::undo_of(&session, &drop, "drop 13".into()).unwrap();
        session.apply(Op::Edit { edit: Box::new(drop), undo }, session.queue_version, 7).unwrap();
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 50, 14]);
        assert_eq!(session.group_of(50).unwrap().id, group);
        apply(&mut session, Op::Undo);
        assert_eq!(ids(&session), ids(&asked), "undone, it is still there, once");

        // Dropped with it the one it followed: as far in as it was.
        let mut without = mix();
        without.cues.remove(1);
        without.ways.remove(1);
        let mut session = asked.clone();
        apply(&mut session, edit(&[11, 13, 14], without));
        assert_eq!(ids(&session), vec![1, 2, 11, 13, 50, 14]);

        // Taken into the plan, it is where the plan has it.
        let mut session = asked.clone();
        apply(&mut session, edit(&[11, 12, 13, 50], replanned(13, &[50])));
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 13, 50]);

        // Taken out by hand, it goes.
        let mut session = asked;
        apply(&mut session, Op::Remove { at: 4 });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 13, 14]);
    }

    #[test]
    fn a_request_outlives_a_reroll_and_a_fill() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[2, 3, 4]), group: Some(radio(1)) });
        let group = session.group_of(2).unwrap().id;
        session.apply(Op::Place { track: track(50), at: 2, replace: false }, session.queue_version, 7).unwrap();
        apply(&mut session, Op::Section { tracks: tracks(&[5, 6, 7]), kind: radio(2), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 5, 50, 6, 7]);
        apply(&mut session, Op::Fill { from: 0, to: 4, tracks: tracks(&[8, 9, 10]), kind: Some(radio(3)) });
        assert_eq!(ids(&session), vec![1, 8, 50, 9, 10, 7]);
    }

    #[test]
    fn a_mix_ending_the_queue_is_joined_onto_and_one_followed_starts_another() {
        let mut session = mixing();
        let group = session.group_of(11).unwrap().id;
        apply(&mut session, Op::Endless { on: true });
        // Three tracks left after 11: a mix asks earlier than the rest.
        let onward = session.wants_more().expect("within five of the end");
        assert_eq!(onward, Onward { from: 14, navigation: Some(group), carry: Carry::JoinMix });

        // An album after it: a new mix from its last track, like the old one.
        apply(&mut session, Op::Append { tracks: tracks(&[20, 21]), group: Some(album("a")) });
        let onward = session.onward(7).unwrap();
        assert_eq!(onward, Onward { from: 21, navigation: Some(group), carry: Carry::NewMix { like: None } });
        // But the mix's own extend still joins onto it.
        assert_eq!(session.onward(5).unwrap().carry, Carry::JoinMix);

        // One grown too long starts another rather than be joined onto.
        let mut long = mix();
        long.cues = (0..MIX_JOINED_UP_TO as i64).map(|k| MixCue { own: None, track_id: 100 + k, enters: 0.0, leaves: 0.0, transition: None, swap: None }).collect();
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Append {
            tracks: tracks(&(100..100 + MIX_JOINED_UP_TO as i64).collect::<Vec<_>>()),
            group: Some(GroupKind::Mix(long)),
        });
        assert_eq!(session.onward(MIX_JOINED_UP_TO).unwrap().carry, Carry::NewMix { like: None });
    }

    #[test]
    fn a_new_mix_after_the_last_track_takes_its_tracks_still_to_come() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 1);
        let mut new = mix();
        new.cues.retain(|cue| [3, 5, 6].contains(&cue.track_id));
        apply(&mut session, Op::Carry { tracks: tracks(&[1, 3, 6]), kind: GroupKind::Mix(new), parts: vec![] });
        // 3 moves into it; 1 has played and stays where it is.
        assert_eq!(ids(&session), vec![1, 2, 4, 5, 3, 6]);
        let carried = session.group_of(6).unwrap();
        assert!(carried.continued);
        assert_eq!(session.group_of(3).unwrap().id, carried.id);
        assert_ne!(session.group_of(4).unwrap().id, carried.id);

        // After a group, from an extend: in right after its last row.
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[3, 4]), group: Some(album("a")) });
        apply(&mut session, Op::Append { tracks: tracks(&[5]), group: Some(radio(1)) });
        let album = session.group_of(3).unwrap().id;
        apply(&mut session, Op::After { group: album, tracks: tracks(&[5, 7]), kind: GroupKind::Mix(mix()) });
        assert_eq!(ids(&session), vec![1, 2, 3, 4, 5, 7]);
        assert!(!session.group_of(7).unwrap().continued);
        assert_eq!(session.group_of(5).unwrap().id, session.group_of(7).unwrap().id);
    }

    fn pick(from: i64, to: i64, way: Option<MixWay>) -> Pick {
        Pick { from, to, way }
    }

    fn way_to(to: i64, out: usize) -> MixWay {
        MixWay { to, out, ..MixWay::default() }
    }

    fn undo(label: &str, ops: Vec<Op>, expect: Vec<(usize, i64)>) -> Undo {
        Undo { label: label.into(), ops, expect, marks: Default::default() }
    }

    /// Keep `undo` on top of the undo stack as an edit does, by an edit
    /// that in the end changes nothing: a pin of the queue's last track,
    /// taken back by a plain unpin.
    fn remember(session: &mut Session, undo: Undo) {
        let track = session.queue.last().unwrap().id;
        let on = !session.pins.contains(&track);
        let kept = session.undo.len();
        apply(session, Op::Edit { edit: Box::new(Op::Pin { track, on }), undo });
        assert_eq!(session.undo.len(), (kept + 1).min(UNDO_KEPT), "kept");
        apply(session, Op::Pin { track, on: !on });
    }

    fn timed_queue(ids: &[i64], seconds: i64, index: usize) -> Session {
        let mut session = loaded(ids, index);
        for track in &mut session.queue {
            track.duration = Some(seconds);
        }
        session
    }

    #[test]
    fn a_track_placed_by_a_device_is_locked() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        let version = session.queue_version;
        session.apply(Op::Place { track: track(9), at: 2, replace: false }, version, 7).unwrap();
        assert_eq!(session.locked, vec![9]);
        let version = session.queue_version;
        session.apply(Op::Place { track: track(8), at: 3, replace: false }, version, 0).unwrap();
        assert_eq!(session.locked, vec![9]);
    }

    #[test]
    fn play_next_of_one_track_locks_it_but_an_album_does_not() {
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::PlayNext { tracks: tracks(&[5]), group: None });
        apply(&mut session, Op::Append { tracks: tracks(&[6]), group: None });
        assert_eq!(session.locked, vec![5, 6]);
        apply(&mut session, Op::PlayNext { tracks: tracks(&[7, 8]), group: Some(album("a")) });
        apply(&mut session, Op::Append { tracks: tracks(&[9, 10]), group: None });
        assert_eq!(session.locked, vec![5, 6]);
    }

    #[test]
    fn the_lock_row_reaches_ten_minutes_ahead() {
        let session = timed_queue(&[1, 2, 3, 4, 5, 6], 240, 0);
        assert_eq!(session.lock_row(0.0), 2);
        assert_eq!(session.lock_row(200.0), 3);
        assert!(session.is_locked(2, 0.0) && !session.is_locked(3, 0.0));
    }

    #[test]
    fn the_lock_row_is_never_before_next() {
        let session = timed_queue(&[1, 2, 3, 4], 1000, 1);
        assert_eq!(session.lock_row(0.0), 2);
        // Clamped to the queue.
        let session = timed_queue(&[1, 2], 1000, 1);
        assert_eq!(session.lock_row(0.0), 1);
    }

    #[test]
    fn the_lock_row_covers_the_track_being_mixed_into() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        apply(&mut session, Op::Mixed { on: true });
        // 1 plays for 950 s and mixes out into 2 from 900, 2 playing on for
        // a thousand: by time alone only the next row is locked.
        let cue = |track_id, enters, leaves, transition| MixCue { own: None, track_id, enters, leaves, transition, swap: None };
        let long = MixSegment {
            key: "long".into(),
            seconds: 1900.0,
            cues: vec![cue(1, 0.0, 950.0, Some((900.0, 950.0))), cue(2, 900.0, 1900.0, None)],
            ways: vec![MixWay::default()],
            ..MixSegment::default()
        };
        apply(&mut session, Op::Mixing { runs: vec![long], cuts: vec![], why: Vec::new(), unfit: Vec::new() });
        session.position = 100.0;
        assert!(!session.mixing_out());
        assert_eq!(session.lock_row(100.0), 1);
        session.position = 920.0;
        assert!(session.mixing_out());
        assert_eq!(session.lock_row(920.0), 2);
        // Asked of another moment than the session's, it reads that one.
        session.position = 100.0;
        assert_eq!(session.lock_row(920.0), 2);
        session.position = 920.0;
        assert_eq!(session.lock_row(100.0), 1);
    }

    #[test]
    fn rows_of_unknown_length_count_for_four_minutes() {
        let session = loaded(&[1, 2, 3, 4, 5, 6], 0);
        assert!(session.queue.iter().all(|track| track.duration.is_none()));
        // Rows start at 0, 240 and 480 s, within ten minutes, the fourth at 720.
        assert_eq!(session.lock_row(0.0), 2);
        assert!(!session.is_locked(3, 0.0));
    }

    #[test]
    fn rows_start_one_after_another_from_now_and_the_queue_ends_last() {
        let mut session = timed_queue(&[1, 2, 3, 4], 300, 1);
        session.queue[2].duration = None;
        // From the row playing, 100 s into it: the next, of unknown length,
        // at 200, counting four minutes, the last at 440, then the end.
        assert_eq!(session.row_starts(100.0), vec![-100.0, 200.0, 440.0, 740.0]);
        assert_eq!(Session::default().row_starts(0.0), Vec::<f64>::new());
    }

    #[test]
    fn single_tracks_from_a_device_stay_locked_once_landed() {
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::PlayNext { tracks: tracks(&[5]), group: None });
        apply(&mut session, Op::Append { tracks: tracks(&[6]), group: None });
        assert_eq!(ids(&session), vec![1, 5, 2, 6]);
        assert_eq!(session.locked, vec![5, 6]);
        // Not added a second time, nor when it does not land.
        apply(&mut session, Op::PlayNext { tracks: tracks(&[5]), group: None });
        apply(&mut session, Op::Append { tracks: tracks(&[6]), group: None });
        assert_eq!(session.locked, vec![5, 6]);
        session.lock(5);
        assert_eq!(session.locked, vec![5, 6]);
    }

    #[test]
    fn a_place_past_the_end_locks_only_a_track_that_landed() {
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Place { track: track(9), at: 7, replace: false });
        assert_eq!(ids(&session), vec![1, 2]);
        assert!(session.locked.is_empty());
        apply(&mut session, Op::Place { track: track(8), at: 2, replace: false });
        assert_eq!(ids(&session), vec![1, 2, 8]);
        assert_eq!(session.locked, vec![8]);
    }

    #[test]
    fn pins_and_picks_lock_their_tracks() {
        let mut session = timed_queue(&[1, 2, 3, 4, 5], 1000, 0);
        apply(&mut session, Op::Pin { track: 3, on: true });
        apply(&mut session, Op::Pick { pick: pick(4, 5, None) });
        assert_eq!(session.lock_row(0.0), 1);
        assert!(session.is_locked(2, 0.0));
        assert!(session.is_locked(3, 0.0) && session.is_locked(4, 0.0));
    }

    #[test]
    fn held_by_hand_counts_pinned_picked_and_placed_tracks() {
        let mut session = timed_queue(&[1, 2, 3, 4, 5], 1000, 0);
        apply(&mut session, Op::Pin { track: 2, on: true });
        apply(&mut session, Op::Pick { pick: pick(3, 4, None) });
        apply(&mut session, Op::Place { track: track(9), at: 5, replace: false });
        let held: Vec<bool> = (0..6).map(|row| session.held_by_hand(row)).collect();
        assert_eq!(held, vec![false, true, true, true, false, true]);
        assert!(!session.held_by_hand(6));
    }

    #[test]
    fn a_locked_track_that_leaves_the_queue_is_forgotten() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Place { track: track(9), at: 2, replace: false });
        assert_eq!(session.locked, vec![9]);
        apply(&mut session, Op::Remove { at: 2 });
        assert!(session.locked.is_empty());
    }

    #[test]
    fn a_pick_replaces_the_one_for_the_same_pair() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Pick { pick: pick(1, 2, Some(way_to(2, 1))) });
        apply(&mut session, Op::Pick { pick: pick(2, 3, None) });
        apply(&mut session, Op::Pick { pick: pick(1, 2, Some(way_to(2, 4))) });
        assert_eq!(session.picks, vec![pick(2, 3, None), pick(1, 2, Some(way_to(2, 4)))]);
    }

    #[test]
    fn unpick_removes_it() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Pick { pick: pick(1, 2, None) });
        apply(&mut session, Op::Pick { pick: pick(2, 3, None) });
        apply(&mut session, Op::Unpick { from: 1, to: 2 });
        assert_eq!(session.picks, vec![pick(2, 3, None)]);
        apply(&mut session, Op::Unpick { from: 7, to: 8 });
        assert_eq!(session.picks, vec![pick(2, 3, None)]);
    }

    #[test]
    fn a_replaced_track_forgets_its_picks_and_pin() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        apply(&mut session, Op::Pick { pick: pick(1, 2, None) });
        apply(&mut session, Op::Pick { pick: pick(2, 3, None) });
        apply(&mut session, Op::Pick { pick: pick(3, 4, None) });
        apply(&mut session, Op::Pin { track: 2, on: true });
        apply(&mut session, Op::Pin { track: 4, on: true });
        // Moved apart and back, a pair keeps its pick.
        apply(&mut session, Op::Move { from: 3, to: 1 });
        apply(&mut session, Op::Move { from: 1, to: 3 });
        assert_eq!(session.picks.len(), 3);

        apply(&mut session, Op::Place { track: track(9), at: 1, replace: true });
        assert_eq!(session.picks, vec![pick(3, 4, None)]);
        assert_eq!(session.pins, vec![4]);

        apply(&mut session, Op::Remove { at: 3 });
        assert!(session.picks.is_empty() && session.pins.is_empty());

        // A section taking the rows of the group it replaces forgets them too.
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[5, 6]), group: Some(radio(1)) });
        apply(&mut session, Op::Pin { track: 6, on: true });
        apply(&mut session, Op::Pick { pick: pick(5, 6, None) });
        let group = session.group_of(5).unwrap().id;
        apply(&mut session, Op::Section { tracks: tracks(&[7, 8]), kind: radio(1), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 7, 8]);
        assert!(session.picks.is_empty() && session.pins.is_empty());
    }

    #[test]
    fn pins_toggle() {
        let mut session = loaded(&[1, 2, 3], 0);
        apply(&mut session, Op::Pin { track: 2, on: true });
        apply(&mut session, Op::Pin { track: 3, on: true });
        apply(&mut session, Op::Pin { track: 2, on: true });
        assert_eq!(session.pins, vec![2, 3]);
        apply(&mut session, Op::Pin { track: 2, on: false });
        assert_eq!(session.pins, vec![3]);
        // Only what the queue holds is pinned.
        apply(&mut session, Op::Pin { track: 9, on: true });
        assert_eq!(session.pins, vec![3]);
    }

    /// The output's connection drops for a few tracks: the server lets it go
    /// and stops where it was, the output plays on. Back, it says where it
    /// is, and the server takes its word, without cueing it.
    #[test]
    fn an_output_back_from_an_outage_plays_on() {
        let mut server = Session::default();
        apply(&mut server, Op::Load { tracks: tracks(&[1, 2, 3, 4]), index: 0, group: None, what: None, on: false });
        assert_eq!(server.output, Some(ME));
        let mut mine = server.clone();
        assert_eq!(mine.resume_of(&server, ME, false, false), None, "nothing was missed");

        apply(&mut server, Op::Output { device_id: None });
        apply(&mut mine, Op::Ended { index: 0 });
        apply(&mut mine, Op::Ended { index: 1 });
        mine.position = 42.0;
        let said = mine.resume_of(&server, ME, false, false).expect("it played on");
        assert_eq!(said, Op::Resume { track: 3, index: 2, position: 42.0, playing: true, row: None, played: vec![], over: false });
        let cue = server.cue;
        apply(&mut server, said);
        assert_eq!((server.index, server.position, server.playing, server.output), (2, 42.0, true, Some(ME)));
        assert_eq!(server.cue, cue, "its element is already there");
    }

    /// The server was started again and knows nothing: the output hands it
    /// the session back. One that was emptied by someone stays empty.
    #[test]
    fn a_server_started_again_takes_the_session_back() {
        let mut mine = Session::default();
        apply(&mut mine, Op::Load { tracks: tracks(&[1, 2, 3]), index: 1, group: Some(album("a")), what: None, on: false });
        mine.set = Some(Playing { name: "Friday".into(), ..Playing::default() });
        mine.position = 30.0;
        let mut server = Session::default();
        let said = mine.resume_of(&server, ME, false, false).expect("the server lost it");
        let wire: Op = serde_json::from_str(&serde_json::to_string(&said).unwrap()).unwrap();
        apply(&mut server, wire);
        assert_eq!((&server.queue, server.index, server.position, server.playing), (&mine.queue, 1, 30.0, true));
        assert_eq!((&server.groups, server.output), (&mine.groups, Some(ME)));
        assert_eq!(server.set.as_ref().map(|set| set.name.as_str()), Some("Friday"));
        // Paused, it is as lost, and stays paused.
        for output in [Some(ME), None] {
            let paused = Session { playing: false, output, ..mine.clone() };
            let mut server = Session::default();
            let said = paused.resume_of(&server, ME, false, false).expect("the server lost it");
            apply(&mut server, said);
            assert_eq!((server.queue.len(), server.index, server.position, server.playing, server.output), (3, 1, 30.0, false, output));
        }
        // Another device has it, and says so itself.
        assert_eq!(Session { output: Some(PHONE), ..mine.clone() }.resume_of(&Session::default(), ME, false, false), None);
        // Not over a session in use.
        let mut cleared = Session::default();
        apply(&mut cleared, Op::Load { tracks: tracks(&[5]), index: 0, group: None, what: None, on: false });
        apply(&mut cleared, Op::Clear);
        assert_eq!(mine.resume_of(&Session { output: None, ..cleared.clone() }, ME, false, false), None);
        let before = cleared.clone();
        apply(&mut cleared, Op::Restore { session: Box::new(mine), over: false, played: vec![] });
        assert_eq!(cleared.queue, before.queue);
    }

    /// A set started with no connection replaces what the server had, once
    /// it is back, unless another device plays there by then.
    #[test]
    fn a_set_begun_while_cut_off_is_the_session() {
        let mut server = Session::default();
        apply(&mut server, Op::Load { tracks: tracks(&[1, 2]), index: 0, group: None, what: None, on: false });
        apply(&mut server, Op::Output { device_id: None });
        let mut mine = Session::default();
        apply(&mut mine, Op::Load { tracks: tracks(&[7, 8, 9]), index: 1, group: None, what: None, on: false });
        let said = mine.resume_of(&server, ME, true, false).expect("begun here");
        let version = server.queue_version;
        let mut elsewhere = server.clone();
        apply(&mut server, said.clone());
        assert_eq!((server.queue.len(), server.index, server.output), (3, 1, Some(ME)));
        assert!(server.queue_version > version, "every device takes the new queue");
        apply(&mut elsewhere, Op::Output { device_id: Some(PHONE) });
        apply(&mut elsewhere, said);
        assert_eq!(elsewhere.queue.len(), 2, "the phone plays: it keeps its queue");
    }

    #[test]
    fn an_outage_never_takes_the_sound_back() {
        let mut server = Session::default();
        apply(&mut server, Op::Load { tracks: tracks(&[1, 2, 3]), index: 0, group: None, what: None, on: false });
        let mine = server.clone();
        // Another device picked it up meanwhile.
        apply(&mut server, Op::Output { device_id: Some(PHONE) });
        assert_eq!(mine.resume_of(&server, ME, false, false), None);
        apply(&mut server, Op::Resume { track: 2, index: 1, position: 9.0, playing: true, row: None, played: vec![], over: false });
        assert_eq!((server.output, server.index), (Some(PHONE), 0), "nor when it is said all the same");
        // Paused here while it was out: the server is right that it stopped.
        let mut paused = mine.clone();
        apply(&mut paused, Op::Pause);
        apply(&mut server, Op::Output { device_id: None });
        assert_eq!(paused.resume_of(&server, ME, false, false), None);
        // The queue was replaced: what plays is no longer in it.
        let mut replaced = Session::default();
        apply(&mut replaced, Op::Load { tracks: tracks(&[7, 8]), index: 0, group: None, what: None, on: false });
        apply(&mut replaced, Op::Output { device_id: None });
        assert_eq!(mine.resume_of(&replaced, ME, false, false), None);
        // A track put in before it moved its row: found where it is now.
        let mut moved = mine.clone();
        moved.queue = tracks(&[9, 1, 2, 3]);
        apply(&mut moved, Op::Output { device_id: None });
        assert_eq!(mine.resume_of(&moved, ME, false, false), Some(Op::Resume { track: 1, index: 1, position: mine.position, playing: true, row: None, played: vec![], over: false }));
    }

    #[test]
    fn the_undo_stack_keeps_ten() {
        let mut session = loaded(&[1, 2], 0);
        for k in 0..12 {
            remember(&mut session, undo(&format!("edit {k}"), vec![], vec![]));
        }
        let labels: Vec<&str> = session.undo.iter().map(|entry| entry.label.as_str()).collect();
        assert_eq!(labels, (2..12).map(|k| format!("edit {k}")).collect::<Vec<_>>());
    }

    #[test]
    fn undo_applies_the_top_entry_and_pops_it() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        remember(&mut session, undo("an older edit", vec![], vec![]));
        // Row 2's 3 replaced by 9, with the way into it picked.
        apply(&mut session, Op::Place { track: track(9), at: 2, replace: true });
        apply(&mut session, Op::Pick { pick: pick(2, 9, None) });
        let back = vec![
            Op::Unpick { from: 2, to: 9 },
            Op::Place { track: track(3), at: 2, replace: true },
            Op::Pin { track: 3, on: true },
        ];
        remember(&mut session, undo("replace 3", back, vec![(2, 9)]));
        apply(&mut session, Op::Undo);
        assert_eq!(ids(&session), vec![1, 2, 3, 4]);
        assert!(session.picks.is_empty());
        assert_eq!(session.pins, vec![3]);
        assert_eq!(session.undone.as_deref(), Some("undone: replace 3"));
        assert_eq!(session.undo.len(), 1, "the one below stays");
        // The output's reports and the transport leave what undo said; the
        // next edit clears it.
        session.output = Some(ME);
        apply(&mut session, Op::Report { index: 0, playing: true, position: 12.0, trouble: None });
        apply(&mut session, Op::Volume { level: 0.5 });
        apply(&mut session, Op::Pause);
        assert_eq!(session.undone.as_deref(), Some("undone: replace 3"));
        apply(&mut session, Op::Place { track: track(7), at: 4, replace: false });
        assert_eq!(session.undone, None);
    }

    #[test]
    fn an_edit_is_kept_to_undo_only_when_it_was_made() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        let edit = |op: Op, label: &str, expect| Op::Edit { edit: Box::new(op), undo: undo(label, vec![Op::Remove { at: 2 }], expect) };
        apply(&mut session, edit(Op::Place { track: track(9), at: 2, replace: false }, "put in 9", vec![(2, 9)]));
        assert_eq!(ids(&session), vec![1, 2, 9, 3, 4]);
        assert_eq!(session.undo.len(), 1);

        // Stale: refused as it would be alone, and nothing kept.
        let seen = session.queue_version;
        apply(&mut session, Op::Append { tracks: tracks(&[5]), group: None });
        let stale = edit(Op::Remove { at: 3 }, "drop 3", vec![]);
        assert_eq!(session.apply(stale, seen, ME), Err(Stale));
        assert_eq!(session.undo.len(), 1);
        // Made, but changing nothing: a track the queue holds already.
        apply(&mut session, edit(Op::Place { track: track(3), at: 2, replace: false }, "put in 3", vec![]));
        assert_eq!(session.undo.len(), 1);
        // Made, but not leaving the rows its undo expects.
        apply(&mut session, edit(Op::Place { track: track(8), at: 2, replace: false }, "put in 8", vec![(3, 8)]));
        assert_eq!(ids(&session), vec![1, 2, 8, 9, 3, 4, 5]);
        assert_eq!(session.undo.len(), 1);
        // Not an op an undo makes: nothing made, nothing kept.
        let before = session.clone();
        apply(&mut session, edit(Op::Undo, "undo", vec![]));
        let mixing = Op::Mixing { runs: vec![], cuts: vec![1, 2], why: vec![], unfit: vec![] };
        session.mixed = true;
        apply(&mut session, edit(mixing, "mixed", vec![]));
        let nested = edit(Op::Remove { at: 2 }, "drop 8", vec![]);
        apply(&mut session, edit(nested, "drop 8 again", vec![]));
        // Nor anything else no undo is made of: the output, the transport.
        apply(&mut session, edit(Op::Output { device_id: None }, "output", vec![]));
        assert_eq!(session.output, before.output, "the output stays");
        apply(&mut session, edit(Op::Jump { index: 3 }, "jump", vec![]));
        assert_eq!((&session.queue, &session.undo, &session.cuts), (&before.queue, &before.undo, &before.cuts));
        assert_eq!((session.index, session.output), (before.index, before.output));
        remember(&mut session, undo("older", vec![], vec![]));
        apply(&mut session, Op::Undo);
        apply(&mut session, Op::Undo);
        assert!(session.undo.is_empty());

        // An edit clears what the last undo said, and is no undo's op.
        remember(&mut session, undo("nested", vec![edit(Op::Remove { at: 2 }, "drop", vec![])], vec![]));
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("can't undo nested: it is not an edit an undo makes"));
        apply(&mut session, edit(Op::Pin { track: 4, on: true }, "pin 4", vec![]));
        assert_eq!(session.undone, None);
        assert_eq!(session.undo.len(), 1);
    }

    #[test]
    fn each_undo_says_when_it_was_asked_for() {
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Undo);
        let first = session.undone_at;
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("nothing to undo"));
        assert!(session.undone_at > first, "the same word, a second undo");
    }

    #[test]
    fn undo_refuses_when_the_rows_changed_and_drops_the_entry() {
        let mut session = loaded(&[1, 2, 3, 4, 5, 6], 0);
        remember(&mut session, undo("an older edit", vec![], vec![]));
        apply(&mut session, Op::Place { track: track(9), at: 5, replace: true });
        let back = vec![Op::Place { track: track(6), at: 5, replace: true }];
        remember(&mut session, undo("replace 6", back, vec![(5, 9)]));
        // Another device puts a track in before row 5 since.
        apply(&mut session, Op::Place { track: track(8), at: 2, replace: false });
        let before = session.queue.clone();
        apply(&mut session, Op::Undo);
        assert_eq!(session.queue, before, "rows untouched");
        assert_eq!(session.undone.as_deref(), Some("can't undo replace 6: the queue has changed since"));
        assert_eq!(session.undo.len(), 1, "the entry dropped, the one below kept");
    }

    #[test]
    fn undo_that_would_fail_midway_changes_nothing() {
        let mut session = loaded(&[1, 2, 3, 4], 1);
        apply(&mut session, Op::Pick { pick: pick(3, 4, None) });
        // Its first op would apply, its second takes out the track playing.
        let back = vec![Op::Unpick { from: 3, to: 4 }, Op::Place { track: track(8), at: 3, replace: false }, Op::Remove { at: 1 }];
        remember(&mut session, undo("drop 8", back, vec![(1, 2)]));
        let before = session.clone();
        apply(&mut session, Op::Undo);
        assert_eq!((&session.queue, &session.picks, session.index), (&before.queue, &before.picks, before.index));
        assert!(session.undo.is_empty());
        assert_eq!(session.undone.as_deref(), Some("can't undo drop 8: it would change what is playing"));

        // A row played or not there is a queue changed since.
        for back in [Op::Remove { at: 9 }, Op::Place { track: track(8), at: 0, replace: false }] {
            remember(&mut session, undo("drop 8", vec![back], vec![]));
            apply(&mut session, Op::Undo);
            assert_eq!(session.undone.as_deref(), Some("can't undo drop 8: the queue has changed since"));
        }
        // The server's own ops are no undo's.
        remember(&mut session, undo("mixed", vec![Op::Mixing { runs: vec![], cuts: vec![], why: vec![], unfit: vec![] }], vec![]));
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("can't undo mixed: it is not an edit an undo makes"));

        // Nothing to undo says so.
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("nothing to undo"));
    }

    #[test]
    fn undo_never_changes_a_mix_already_heard() {
        let mut session = mixing();
        apply(&mut session, Op::Jump { index: 3 });
        session.position = 30.0;
        let group = session.group_of(12).unwrap().id;
        // Back to a plan where 11 went straight into 13: 12, playing, gone.
        let mut old = mix();
        old.key = "without 12".into();
        old.cues.remove(1);
        old.ways.remove(1);
        let back = vec![Op::Section { tracks: tracks(&[11, 13, 14]), kind: GroupKind::Mix(old.clone()), replace: Some(group), put: None }];
        remember(&mut session, undo("put 12 in", back, vec![(3, 12)]));
        let before = session.clone();
        apply(&mut session, Op::Undo);
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
        assert_eq!(session.undone.as_deref(), Some("can't undo put 12 in: it would change what is playing"));

        // Sent as an edit, the same plan is refused too.
        apply(&mut session, Op::Section { tracks: tracks(&[11, 13, 14]), kind: GroupKind::Mix(old), replace: Some(group), put: None });
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
    }

    #[test]
    fn undo_never_pulls_out_the_track_a_run_is_mixing_into() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        apply(&mut session, Op::Mixed { on: true });
        apply(&mut session, Op::Mixing { runs: vec![run()], cuts: vec![3], why: Vec::new(), unfit: Vec::new() });
        // Each undo, kept with a pin, takes 2 out from under 1 or puts a
        // track in before it.
        let backs = [Op::Remove { at: 1 }, Op::Place { track: track(8), at: 1, replace: false }];
        let edit = |back: &Op| Op::Edit { edit: Box::new(Op::Pin { track: 4, on: true }), undo: undo("pin 4", vec![back.clone(), Op::Pin { track: 4, on: false }], vec![]) };
        // 1 mixing out into 2 from 90: 2 is being heard.
        session.position = 95.0;
        for back in &backs {
            apply(&mut session, edit(back));
            let before = session.clone();
            apply(&mut session, Op::Undo);
            assert_eq!((&session.queue, &session.pins), (&before.queue, &before.pins));
            assert_eq!(session.undone.as_deref(), Some("can't undo pin 4: it would change what is playing"));
            apply(&mut session, Op::Pin { track: 4, on: false });
        }
        // Before it mixes out, 2 is still to come and may change.
        session.position = 50.0;
        apply(&mut session, edit(&backs[0]));
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("undone: pin 4"));
        assert_eq!(ids(&session), vec![1, 3, 4]);
    }

    #[test]
    fn an_edit_to_the_mix_playing_lands_when_the_way_out_it_changes_is_still_ahead() {
        let mut session = mixing();
        apply(&mut session, Op::Jump { index: 3 });
        session.position = 30.0;
        let group = session.group_of(12).unwrap().id;
        assert_eq!(session.stream_at(group), Some(145.0));
        // 12 now mixes out into 8 from 130, before where the stream is: the
        // old stream plays on into the new one at 12's way out, which has not
        // been heard yet.
        let mut new = replanned(12, &[8, 9]);
        new.cues[1].transition = Some((130.0, 160.0));
        new.cues[2].enters = 130.0;
        assert!(mix().agrees_with(&new) <= 145.0);
        apply(&mut session, Op::Section { tracks: tracks(&[8, 9]), kind: GroupKind::Mix(new.clone()), replace: Some(group), put: None });
        assert_eq!(ids(&session), vec![1, 2, 11, 12, 8, 9]);
        assert_eq!(session.group_of(12).unwrap().kind, GroupKind::Mix(new));
    }

    fn fill(from: usize, to: usize, ids: &[i64], kind: Option<GroupKind>) -> Op {
        Op::Fill { from, to, tracks: tracks(ids), kind }
    }

    #[test]
    fn a_fill_puts_a_mix_in_place_of_the_rows_between() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        apply(&mut session, Op::Pin { track: 3, on: true });
        apply(&mut session, Op::Pin { track: 5, on: true });
        apply(&mut session, Op::Pick { pick: pick(2, 3, None) });
        apply(&mut session, fill(1, 4, &[7, 8], Some(GroupKind::Mix(mix()))));
        assert_eq!(ids(&session), vec![1, 2, 7, 8, 5]);
        let group = session.group_of(7).unwrap();
        assert_eq!((&group.kind, &group.tracks), (&GroupKind::Mix(mix()), &vec![7, 8]));
        assert_eq!(session.group_of(2).unwrap().id, session.group_of(5).unwrap().id, "2 and 5 kept where they were");
        assert_eq!((session.pins.clone(), session.picks.clone()), (vec![5], vec![]), "3 forgotten");

        // Nothing changes for rows the wrong way round, past the end, or
        // from a row played.
        let mut session = loaded(&[1, 2, 3, 4, 5], 1);
        let before = session.queue.clone();
        for (from, to) in [(3, 3), (3, 2), (2, 5), (0, 3)] {
            apply(&mut session, fill(from, to, &[7], Some(radio(1))));
            assert_eq!(session.queue, before, "{from} to {to}");
        }
    }

    #[test]
    fn a_fill_with_no_kind_joins_the_segment_before() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[2, 3, 4]), group: Some(album("A")) });
        apply(&mut session, Op::Append { tracks: tracks(&[5]), group: None });
        apply(&mut session, fill(1, 4, &[7, 8], None));
        assert_eq!(ids(&session), vec![1, 2, 7, 8, 5]);
        let group = session.group_of(7).unwrap();
        assert_eq!((&group.kind, &group.tracks), (&album("A"), &vec![2, 7, 8]));
        // Next to each other, the rows go in between.
        apply(&mut session, fill(3, 4, &[9], None));
        assert_eq!(ids(&session), vec![1, 2, 7, 8, 9, 5]);
        assert_eq!(session.group_of(9).unwrap().id, session.group_of(2).unwrap().id);
    }

    #[test]
    fn a_fill_on_a_stale_queue_is_refused() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        let version = session.queue_version;
        // Another device drops a row between the two since.
        apply(&mut session, Op::Remove { at: 2 });
        let before = session.clone();
        assert_eq!(session.apply(fill(1, 3, &[7, 8], Some(radio(1))), version, ME), Err(Stale));
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
    }

    #[test]
    fn a_fill_over_a_row_being_heard_is_refused() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        apply(&mut session, Op::Mixed { on: true });
        apply(&mut session, Op::Mixing { runs: vec![run()], cuts: vec![3], why: Vec::new(), unfit: Vec::new() });
        // 1 mixing out into 2 from 90: 2 is being heard, and so is the way
        // into whatever follows 1.
        session.position = 95.0;
        let before = session.clone();
        for (from, to) in [(0, 2), (0, 1)] {
            apply(&mut session, fill(from, to, &[7], None));
            assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups), "{from} to {to}");
        }
        // Past 2, a fill is still to come.
        apply(&mut session, fill(1, 3, &[7], None));
        assert_eq!(ids(&session), vec![1, 2, 7, 4]);

        // Filled across segments, then the first new track plays: its undo
        // would take out what is being heard.
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Append { tracks: tracks(&[3, 4]), group: Some(album("A")) });
        apply(&mut session, Op::Append { tracks: tracks(&[5]), group: None });
        let back = vec![fill(1, 4, &[3, 4], None)];
        let edit = Op::Edit { edit: Box::new(fill(1, 4, &[7, 8], Some(GroupKind::Mix(mix())))), undo: undo("fill to 5", back, vec![(1, 2), (4, 5)]) };
        apply(&mut session, edit);
        apply(&mut session, Op::Jump { index: 2 });
        let before = session.clone();
        apply(&mut session, Op::Undo);
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
        assert_eq!(session.undone.as_deref(), Some("can't undo fill to 5: it would change what is playing"));
    }

    #[test]
    fn a_mix_filled_in_with_a_track_queued_elsewhere_is_refused() {
        // 1 played, 5 to come: either one in the mix is refused.
        let mut session = loaded(&[1, 2, 3, 4, 5, 6], 1);
        let before = session.clone();
        for queued in [1, 5] {
            apply(&mut session, fill(2, 4, &[7, queued], Some(GroupKind::Mix(mix()))));
            assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups), "{queued}");
            assert_eq!(session.refuses(&fill(2, 4, &[7, queued], Some(GroupKind::Mix(mix())))), Some(QUEUE_CHANGED));
        }
        // A track of the rows it replaces may come back in it.
        apply(&mut session, fill(2, 5, &[7, 4], Some(mix_of(&[7, 4]))));
        assert_eq!(ids(&session), vec![1, 2, 3, 7, 4, 6]);
        // Anything but a mix goes on without the track queued elsewhere.
        apply(&mut session, fill(3, 5, &[8, 6], Some(radio(1))));
        assert_eq!(ids(&session), vec![1, 2, 3, 7, 8, 6]);
        apply(&mut session, fill(4, 5, &[9, 1], None));
        assert_eq!(ids(&session), vec![1, 2, 3, 7, 8, 9, 6]);
    }

    #[test]
    fn an_edit_of_a_fill_is_kept_to_undo() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        let back = vec![fill(1, 4, &[3, 4], None)];
        let edit = Op::Edit { edit: Box::new(fill(1, 4, &[7, 8], Some(mix_of(&[7, 8])))), undo: undo("fill to 5", back, vec![(1, 2), (4, 5)]) };
        apply(&mut session, edit);
        assert_eq!(ids(&session), vec![1, 2, 7, 8, 5]);
        assert_eq!((session.undo.len(), session.undo_top.as_deref()), (1, Some("fill to 5")));
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("undone: fill to 5"));
        assert_eq!(ids(&session), vec![1, 2, 3, 4, 5]);
        assert_eq!(session.group_of(3).unwrap().id, session.group_of(2).unwrap().id, "back ungrouped, in the segment before");

        // Without a kind, the op leaves it out.
        let json = serde_json::to_string(&fill(1, 4, &[3], None)).unwrap();
        assert!(json.contains(r#""op":"fill""#) && !json.contains("kind"));
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), fill(1, 4, &[3], None));
    }

    #[test]
    fn a_session_without_the_new_fields_reads() {
        let mut session = loaded(&[1, 2, 3], 0);
        let json = serde_json::to_string(&session).unwrap();
        for field in ["picks", "pins", "undo", "undo_top", "undo_len", "undone"] {
            assert!(!json.contains(&format!(r#""{field}""#)), "{field} left out when empty");
        }
        let read: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(read, sent(&session));

        apply(&mut session, Op::Pick { pick: pick(1, 2, Some(way_to(2, 3))) });
        apply(&mut session, Op::Pin { track: 3, on: true });
        remember(&mut session, undo("pin 3", vec![Op::Pin { track: 3, on: false }], vec![(2, 3)]));
        remember(&mut session, undo("again", vec![], vec![]));
        apply(&mut session, Op::Undo);
        let json = serde_json::to_string(&session).unwrap();
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), Session { undo: Vec::new(), ..sent(&session) });
        // The server cuts the JSON at the queue: nothing with text before it.
        let queue = json.find(r#""queue":"#).unwrap();
        for field in ["picks", "pins", "undo_top", "undo_len", "undone", "undone_at"] {
            assert!(json[queue..].contains(&format!(r#""{field}""#)) && !json[..queue].contains(&format!(r#""{field}""#)));
        }
    }

    #[test]
    fn a_session_from_before_dj_controls_reads() {
        let json = r#"{"version":8,"queue_version":3,"queue":[{"id":1,"title":"one","artist":"","artist_id":null,"album":"","album_id":null,"duration":200,"streamable":true,"hires":false,"image":null,"isrc":null,"released":null,"performers":null,"liked_at":null},{"id":2,"title":"two","artist":"","artist_id":null,"album":"","album_id":null,"duration":180,"streamable":true,"hires":false,"image":null,"isrc":null,"released":null,"performers":null,"liked_at":null}],"index":1,"playing":true,"position":12.5,"cue":2,"output":7,"devices":[{"device_id":7,"name":"phone"}],"volume":0.8,"endless":true,"groups":[{"id":1,"kind":{"kind":"added"},"tracks":[1,2],"continued":false}],"mixed":true,"cut":"dj","cuts":[1]}"#;
        let session: Session = serde_json::from_str(json).unwrap();
        assert_eq!((session.version, session.index, session.position, session.output), (8, 1, 12.5, Some(7)));
        assert_eq!((ids(&session), session.cuts.clone(), session.mixed), (vec![1, 2], vec![1], true));
        assert!(session.picks.is_empty() && session.pins.is_empty() && session.cut_why.is_empty() && session.unfit.is_empty());
        assert!(session.undo.is_empty() && session.undo_top.is_none() && session.undo_len == 0);
        assert_eq!((session.undone, session.undone_at), (None, 0));
        assert!(session.crate_tracks.is_empty() && session.plan_until.is_none());
    }

    #[test]
    fn a_session_from_before_planning_ahead_reads() {
        let json = r#"{"version":9,"queue_version":4,"queue":[{"id":1,"title":"one","artist":"","artist_id":null,"album":"","album_id":null,"duration":200,"streamable":true,"hires":false,"image":null,"isrc":null,"released":null,"performers":null,"liked_at":null},{"id":2,"title":"two","artist":"","artist_id":null,"album":"","album_id":null,"duration":180,"streamable":true,"hires":false,"image":null,"isrc":null,"released":null,"performers":null,"liked_at":null}],"index":0,"playing":true,"position":3.0,"cue":2,"output":7,"devices":[{"device_id":7,"name":"phone"}],"volume":0.8,"endless":false,"groups":[{"id":1,"kind":{"kind":"added"},"tracks":[1,2],"continued":false}],"mixed":true,"cut":"dj","cuts":[],"picks":[{"from":1,"to":2,"way":null}],"pins":[2],"undo_top":"pin two","undo_len":1}"#;
        let session: Session = serde_json::from_str(json).unwrap();
        assert_eq!((ids(&session), session.index, session.mixed), (vec![1, 2], 0, true));
        assert_eq!((session.picks.clone(), session.pins.clone()), (vec![Pick { from: 1, to: 2, way: None }], vec![2]));
        assert_eq!((session.undo_top.as_deref(), session.undo_len), (Some("pin two"), 1));
        assert!(session.crate_tracks.is_empty() && session.plan_until.is_none());
    }

    #[test]
    fn the_undo_stack_is_never_sent_nor_read() {
        let mut session = loaded(&[1, 2, 3], 0);
        remember(&mut session, undo("first", vec![Op::Pin { track: 2, on: true }], vec![]));
        remember(&mut session, undo("second", vec![], vec![(1, 2)]));
        let mut json: serde_json::Value = serde_json::to_value(&session).unwrap();
        assert!(json.get("undo").is_none(), "the entries stay where they are kept");
        assert_eq!((json["undo_top"].as_str(), json["undo_len"].as_u64()), (Some("second"), Some(2)));
        // Whatever an older or a newer build wrote there is left unread.
        for written in [serde_json::json!([{ "label": "newer", "ops": [{ "op": "warp", "speed": 9 }], "expect": [] }]), serde_json::json!("not a list")] {
            json["undo"] = written;
            let read: Session = serde_json::from_value(json.clone()).unwrap();
            assert!(read.undo.is_empty());
            assert_eq!((read.undo_top.as_deref(), read.undo_len), (Some("second"), 2));
        }
    }

    #[test]
    fn a_copy_without_the_stack_counts_on_and_leaves_undoing_to_the_server() {
        let mut server = loaded(&[1, 2, 3], 0);
        remember(&mut server, undo("first", vec![], vec![]));
        let mut device: Session = serde_json::from_str(&serde_json::to_string(&server).unwrap()).unwrap();
        remember(&mut device, undo("second", vec![], vec![]));
        assert_eq!((device.undo_top.as_deref(), device.undo_len), (Some("second"), 2));
        let before = device.clone();
        apply(&mut device, Op::Undo);
        assert_eq!((device.undo_top.clone(), device.undo_len, device.undone.clone()), (before.undo_top, 2, None), "the server says");
        // Undone on the server, the top is the one below.
        remember(&mut server, undo("second", vec![], vec![]));
        apply(&mut server, Op::Undo);
        assert_eq!((server.undo_top.as_deref(), server.undo_len), (Some("first"), 1));
        apply(&mut server, Op::Undo);
        assert_eq!((server.undo_top, server.undo_len), (None, 0));
    }

    #[test]
    fn many_picks_at_once_are_one_edit_and_one_undo() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        apply(&mut session, Op::Pick { pick: pick(1, 2, None) });
        let picks = vec![pick(1, 2, Some(way_to(2, 1))), pick(2, 3, None), pick(3, 9, None)];
        let back = undo("keep as planned", vec![Op::Unpicks { pairs: vec![(2, 3)] }, Op::Picks { picks: vec![pick(1, 2, None)] }], vec![]);
        apply(&mut session, Op::Edit { edit: Box::new(Op::Picks { picks }), undo: back });
        // The pair that is not queued is ignored, a repeated pair replaced.
        assert_eq!(session.picks, vec![pick(1, 2, Some(way_to(2, 1))), pick(2, 3, None)]);
        assert_eq!((session.undo.len(), session.undo_len), (1, 1));
        apply(&mut session, Op::Undo);
        assert_eq!(session.picks, vec![pick(1, 2, None)]);
        assert_eq!(session.undone.as_deref(), Some("undone: keep as planned"));
        apply(&mut session, Op::Picks { picks: vec![pick(2, 3, None), pick(3, 4, None)] });
        apply(&mut session, Op::Unpicks { pairs: vec![(1, 2), (3, 4), (7, 8)] });
        assert_eq!(session.picks, vec![pick(2, 3, None)]);
        assert!(Op::Picks { picks: vec![] }.undo_could_make() && Op::Unpicks { pairs: vec![] }.undo_could_make());
    }

    #[test]
    fn the_crate_keeps_fifty_and_no_twice() {
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, Op::Crate { track: track(100) });
        apply(&mut session, Op::Crate { track: track(100) });
        assert_eq!(session.crate_tracks.len(), 1);
        for id in 101..160 {
            apply(&mut session, Op::Crate { track: track(id) });
        }
        assert_eq!(session.crate_tracks.len(), CRATE_KEPT);
        assert_eq!((session.crate_tracks[0].id, session.crate_tracks[CRATE_KEPT - 1].id), (110, 159));
        // A track the queue holds, still to come or played, is not added:
        // the queue holds each track once, so it could never be put back.
        apply(&mut session, Op::Crate { track: track(2) });
        assert!(!session.crate_tracks.iter().any(|kept| kept.id == 2));
        let mut session = loaded(&[1, 2], 1);
        apply(&mut session, Op::Crate { track: track(1) });
        assert!(session.crate_tracks.is_empty());
        // Both are edits; an undo puts a track it takes out of the queue
        // back in the crate, see `Op::undo_could_make`.
        assert!(Op::Crate { track: track(1) }.undo_could_make() && !Op::Uncrate { track_id: 1 }.undo_could_make());
        assert!(Op::Crate { track: track(1) }.edits() && Op::Uncrate { track_id: 1 }.edits());
    }

    #[test]
    fn a_crate_track_leaves_once_queued_or_played() {
        let mut session = loaded(&[1, 2], 0);
        for id in [5, 6, 7, 8] {
            apply(&mut session, Op::Crate { track: track(id) });
        }
        apply(&mut session, Op::Append { tracks: tracks(&[5]), group: None });
        assert_eq!(session.crate_tracks.iter().map(|track| track.id).collect::<Vec<_>>(), vec![6, 7, 8]);
        apply(&mut session, Op::PlayNext { tracks: tracks(&[7]), group: None });
        assert_eq!(session.crate_tracks.iter().map(|track| track.id).collect::<Vec<_>>(), vec![6, 8]);
        // A track on an earlier, played row stays through a queue change.
        apply(&mut session, Op::Load { tracks: tracks(&[6, 9]), index: 1, group: None, what: None, on: false });
        assert_eq!(session.crate_tracks.iter().map(|track| track.id).collect::<Vec<_>>(), vec![6, 8]);
    }

    #[test]
    fn a_crate_track_leaves_when_a_jump_or_the_end_of_a_track_reaches_it() {
        // A crate that holds a played track (as one a new queue leaves may)
        // loses it on a jump onto it.
        let mut session = loaded(&[1, 2, 3, 4], 2);
        session.crate_tracks = tracks(&[1]);
        apply(&mut session, Op::Jump { index: 0 });
        assert!(session.crate_tracks.is_empty());
        // The end of a track starts the next: a crate that holds it (as one
        // from before this rule may) loses it.
        let mut session = loaded(&[1, 2, 3], 0);
        session.crate_tracks = tracks(&[2, 5]);
        apply(&mut session, Op::Ended { index: 0 });
        assert_eq!(session.index, 1);
        assert_eq!(session.crate_tracks.iter().map(|track| track.id).collect::<Vec<_>>(), vec![5]);
    }

    #[test]
    fn uncrate_removes_it() {
        let mut session = loaded(&[1], 0);
        apply(&mut session, Op::Crate { track: track(5) });
        apply(&mut session, Op::Crate { track: track(6) });
        apply(&mut session, Op::Uncrate { track_id: 5 });
        apply(&mut session, Op::Uncrate { track_id: 99 });
        assert_eq!(session.crate_tracks.iter().map(|track| track.id).collect::<Vec<_>>(), vec![6]);
    }

    #[test]
    fn plan_until_is_cleared_once_played_past_or_gone() {
        let mut session = loaded(&[1, 2, 3, 4], 0);
        apply(&mut session, Op::PlanUntil { track: Some(3) });
        assert_eq!(session.plan_until, Some(3));
        // Playing it still plans as far as it; past it, nothing is.
        apply(&mut session, Op::Jump { index: 2 });
        assert_eq!(session.plan_until, Some(3));
        apply(&mut session, Op::Ended { index: 2 });
        assert_eq!(session.plan_until, None);
        // A track that leaves the queue plans nothing, and one not to come
        // is not planned to.
        let mut session = loaded(&[1, 2, 3, 4], 1);
        apply(&mut session, Op::PlanUntil { track: Some(4) });
        apply(&mut session, Op::Remove { at: 3 });
        assert_eq!(session.plan_until, None);
        apply(&mut session, Op::PlanUntil { track: Some(1) });
        assert_eq!(session.plan_until, None);
        apply(&mut session, Op::PlanUntil { track: Some(3) });
        apply(&mut session, Op::PlanUntil { track: None });
        assert_eq!(session.plan_until, None);
        // An edit, but not one an undo makes, nor one that names a row.
        let op = Op::PlanUntil { track: Some(3) };
        assert!(op.edits() && !op.undo_could_make() && !op.addresses_rows());
    }

    #[test]
    fn a_session_without_a_plan_reads() {
        let mut session = loaded(&[1, 2], 0);
        let json = serde_json::to_string(&session).unwrap();
        assert!(!json.contains(r#""plan_until""#), "left out when empty");
        apply(&mut session, Op::PlanUntil { track: Some(2) });
        let json = serde_json::to_string(&session).unwrap();
        assert!(json[json.find(r#""queue":"#).unwrap()..].contains(r#""plan_until":2"#));
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), sent(&session));
    }

    #[test]
    fn a_session_without_a_crate_reads() {
        let mut session = loaded(&[1, 2], 0);
        let json = serde_json::to_string(&session).unwrap();
        assert!(!json.contains(r#""crate""#), "left out when empty");
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), sent(&session));
        apply(&mut session, Op::Crate { track: track(5) });
        let json = serde_json::to_string(&session).unwrap();
        assert!(json[json.find(r#""queue":"#).unwrap()..].contains(r#""crate":["#));
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), sent(&session));
    }

    // ---------------------------------------------------------- a started set

    use crate::sets::{starting, CrateEntry, SetEdit, SetTrack, Starting};

    /// A way into `to`, mixed out of the track before at its second `out`.
    fn into(to: i64, out: f64) -> MixWay {
        MixWay { to, out_at: (out, out + 15.0), into_at: (0.0, 15.0), score: 0.8, ..MixWay::default() }
    }

    /// A set of `ids` called Friday, each mixed into the next half an hour
    /// in, 23:00 to 02:00 on no day at UTC, `open` its open tracks.
    fn set_doc(ids: &[i64], open: &[i64]) -> SetDoc {
        let ways = ids.iter().skip(1).map(|&to| into(to, 1800.0)).collect();
        SetDoc {
            id: 9,
            name: "Friday".into(),
            revision: 4,
            slot: Some(Slot { date: None, start: 23 * 60, end: 2 * 60, utc_offset: 0 }),
            curve: Some(Curve::preset(crate::sets::Shape::BuildAllNight)),
            tracks: ids.iter().map(|&id| SetTrack { id, open: open.contains(&id), ..SetTrack::default() }).collect(),
            plan: crate::api::MixPlan { tracks: ids.to_vec(), ways, ..Default::default() },
            ..SetDoc::default()
        }
    }

    /// The unix time `hours:minutes` on 2026-12-14 at UTC, past midnight
    /// being the 15th when `hours` is under 12.
    fn clock(hours: i64, minutes: i64) -> i64 {
        let day = 20_801; // 2026-12-14
        let day = if hours < 12 { day + 1 } else { day };
        day * 86_400 + hours * 3600 + minutes * 60
    }

    /// The pieces of `starting` as the app lands them: a stream for each
    /// run of more than one track, its parts 1800 seconds each, and a
    /// plain row for one of one.
    fn pieces(starting: &Starting) -> Vec<SetPiece> {
        starting
            .runs
            .iter()
            .map(|run| {
                let n = run.tracks.len();
                let cues = run
                    .tracks
                    .iter()
                    .enumerate()
                    .map(|(at, &track_id)| {
                        let start = at as f64 * 1800.0;
                        let transition = (at + 1 < n).then_some((start + 1800.0, start + 1815.0));
                        MixCue { track_id, enters: start, leaves: start + 1815.0, transition, swap: None, own: None }
                    })
                    .collect();
                let kind = (n > 1).then(|| {
                    GroupKind::Mix(MixSegment {
                        key: format!("{:?}", run.tracks),
                        seconds: n as f64 * 1800.0,
                        cues,
                        ways: run.ways.clone(),
                        ..MixSegment::default()
                    })
                });
                SetPiece { tracks: tracks(&run.tracks), kind }
            })
            .collect()
    }

    fn start(session: &mut Session, doc: &SetDoc, unix: i64) -> Starting {
        let starting = starting(doc, unix);
        let op = Op::StartSet { playing: Playing::of(doc), pieces: pieces(&starting), at: starting.at, locked: starting.locked.clone() };
        apply(session, op);
        starting
    }

    #[test]
    fn start_set_loads_its_runs_and_locks_what_is_not_open() {
        let mut doc = set_doc(&[1, 2, 3, 4, 5, 6], &[2, 5]);
        doc.seams = vec![3];
        // A cut into 5.
        doc.plan.ways.retain(|way| way.to != 5);
        let mut session = loaded(&[40, 41], 1);
        apply(&mut session, Op::Pin { track: 41, on: true });
        apply(&mut session, Op::Steer { steer: Some(Steer::More) });
        // 20:00, before the slot: from its first track.
        let starting = start(&mut session, &doc, clock(20, 0));
        assert_eq!(starting.from, 0);
        assert_eq!(ids(&session), vec![1, 2, 3, 4, 5, 6]);
        assert_eq!((session.index, session.playing), (0, true));
        let kinds: Vec<(Vec<i64>, bool)> = session
            .segments()
            .iter()
            .map(|segment| {
                let group = session.groups.iter().find(|group| group.id == segment.group).unwrap();
                (ids(&session)[segment.rows.clone()].to_vec(), matches!(group.kind, GroupKind::Mix(_)))
            })
            .collect();
        assert_eq!(kinds, vec![(vec![1, 2, 3], true), (vec![4], false), (vec![5, 6], true)]);
        assert!(session.mixed(0).is_some() && session.mixed(4).is_some(), "each run plays from its stream");
        assert_eq!(session.locked, vec![1, 3, 4, 6]);
        assert!(session.pins.is_empty(), "the old queue is gone");
        assert_eq!(session.steer, None, "the set's curve leads");
        assert!(!session.mixed, "starting a set leaves the queue's mixing as it was");
        assert!(session.mixing.is_empty(), "nothing joins the set's pieces");
        let set = session.set.clone().unwrap();
        assert_eq!((set.id, set.name.as_str(), set.revision, set.last, set.played), (9, "Friday", 4, Some(6), vec![1]));
        // Locked as a device's own: a keeper may not change them.
        assert!(session.held_by_hand(3) && !session.held_by_hand(4));
        // Another queue loaded leaves the set.
        apply(&mut session, Op::Load { tracks: tracks(&[7]), index: 0, group: None, what: None, on: false });
        assert_eq!(session.set, None);
    }

    #[test]
    fn starting_late_starts_at_the_track_due_now_across_midnight() {
        // Tracks start at 23:00, 23:30, 00:00, 00:30, 01:00 and 01:30 and a
        // little: each half an hour, plus half the transition.
        let doc = set_doc(&[1, 2, 3, 4, 5, 6], &[]);
        let mut session = Session::default();
        // 00:20 is 80 minutes in: the third track started at 00:00.
        let starting = start(&mut session, &doc, clock(0, 20));
        assert_eq!((starting.from, starting.at), (2, 2));
        // Its piece is loaded whole, as rendered ahead, the rows before it
        // behind the one playing.
        assert_eq!(starting.runs, crate::sets::render_runs(&doc));
        assert_eq!(ids(&session), vec![1, 2, 3, 4, 5, 6]);
        assert_eq!((session.index, session.position), (2, 0.0), "from its beginning");
        assert!(session.mixed(2).is_some(), "played from the stream made for it");
        assert_eq!(starting.locked, vec![3, 4, 5, 6]);
        assert_eq!(session.locked, vec![3, 4, 5, 6]);
        assert_eq!(session.set.as_ref().unwrap().played, vec![3]);
        // A piece before the one it starts in is not loaded.
        let mut seamed = doc.clone();
        // Cut there, 1 plays out rather than being mixed into 2.
        seamed.lengths = vec![Some(seamed.plan.ways[0].out_at.1); 6];
        seamed.seams = vec![1];
        let late = crate::sets::starting(&seamed, clock(0, 20));
        assert_eq!((late.at, late.runs.len()), (1, 1));
        assert_eq!(late.runs[0], crate::sets::render_runs(&seamed)[1]);
        // Dated, the 14th's slot: 00:20 on the 15th is still in it.
        let dated = SetDoc { slot: Some(Slot { date: Some("2026-12-14".into()), ..doc.slot.clone().unwrap() }), ..doc.clone() };
        assert_eq!(starting_from(&dated, clock(0, 20)), 2);
        assert_eq!(starting_from(&dated, clock(0, 40)), 3);
        // A day early, the 13th's slot is not on.
        assert_eq!(starting_from(&dated, clock(0, 20) - 86_400), 0);
        // 01:59 is the last track's; 02:00 is past the slot, from the top.
        assert_eq!(starting_from(&doc, clock(1, 59)), 5);
        assert_eq!(starting_from(&doc, clock(2, 0)), 0);
        assert_eq!(starting_from(&doc, clock(22, 0)), 0);
        // No slot, a former saved mix: from the top.
        assert_eq!(starting_from(&SetDoc { slot: None, ..doc }, clock(0, 40)), 0);
    }

    fn starting_from(doc: &SetDoc, unix: i64) -> usize {
        starting(doc, unix).from
    }

    #[test]
    fn editing_the_saved_set_changes_nothing_heard() {
        let mut doc = set_doc(&[1, 2, 3, 4], &[3]);
        let mut session = Session::default();
        start(&mut session, &doc, clock(20, 0));
        let heard = session.clone();
        doc.apply(SetEdit::Remove { track: 2 }).unwrap();
        doc.apply(SetEdit::Lock { track: 4, open: true }).unwrap();
        doc.apply(SetEdit::Curve { curve: Some(Curve::preset(crate::sets::Shape::Steady)) }).unwrap();
        doc.apply(SetEdit::CrateAdd { track: 8, anchor: Some(30) }).unwrap();
        assert_eq!(doc.crate_tracks, vec![CrateEntry { track: 8, anchor: Some(30) }]);
        assert_eq!(session, heard, "the session's copy is its own");
        let set = session.set.as_ref().unwrap();
        assert!(set.edited_since(doc.revision));
        assert!(!set.edited_since(4));
        assert_eq!(set.curve, Some(Curve::preset(crate::sets::Shape::BuildAllNight)));
    }

    #[test]
    fn as_played_saves_what_played() {
        let doc = set_doc(&[1, 2, 3, 4, 5], &[]);
        let mut session = Session::default();
        start(&mut session, &doc, clock(20, 0));
        apply(&mut session, Op::Ended { index: 0 });
        // 3 is skipped over, 4 played.
        apply(&mut session, Op::Jump { index: 3 });
        apply(&mut session, Op::Ended { index: 3 });
        assert!(!session.set.as_ref().unwrap().ended);
        assert_eq!(session.as_played(), None, "only once it has ended");
        // The last row ends: the set has.
        apply(&mut session, Op::Ended { index: 4 });
        let set = session.set.clone().unwrap();
        assert!(set.ended);
        assert_eq!(set.played, vec![1, 2, 4, 5]);
        let (name, plan) = session.as_played().unwrap();
        assert_eq!(name, "Friday as played");
        assert_eq!(plan.tracks, vec![1, 2, 4, 5]);
        // The ways heard: 1 into 2 and 4 into 5 from the stream; 2 to 4 was
        // a jump, no way.
        assert_eq!(plan.ways, vec![into(2, 1800.0), into(5, 1800.0)]);

        // Stopped by hand: what played so far, and the queue plays on.
        let mut session = Session::default();
        start(&mut session, &doc, clock(20, 0));
        apply(&mut session, Op::Ended { index: 0 });
        apply(&mut session, Op::EndSet);
        assert!(session.playing);
        assert_eq!(session.as_played().unwrap().1.tracks, vec![1, 2]);
        apply(&mut session, Op::Ended { index: 1 });
        assert_eq!(session.set.as_ref().unwrap().played, vec![1, 2], "nothing more once it ended");
        // What carries on past the set's last row is not the set's.
        let mut session = Session::default();
        start(&mut session, &doc, clock(20, 0));
        apply(&mut session, Op::Append { tracks: tracks(&[20]), group: None });
        apply(&mut session, Op::Jump { index: 4 });
        apply(&mut session, Op::Ended { index: 4 });
        assert_eq!(session.current().map(|track| track.id), Some(20));
        assert_eq!(session.as_played().unwrap().1.tracks, vec![1, 5]);
    }

    #[test]
    fn a_night_not_all_mixed_yet_is_counted_as_it_will_be() {
        let mut session = loaded(&[1, 2, 3, 4, 5], 0);
        session.queue.iter_mut().for_each(|track| track.duration = Some(240));
        assert_eq!(session.night_starts(10.0), (session.row_starts(10.0), false), "played whole, and told so");
        session.mixed = true;
        let cue = |track_id: i64, enters: f64| MixCue { track_id, enters, leaves: enters + 110.0, transition: None, swap: None, own: None };
        let mix = MixSegment { key: "run".into(), seconds: 200.0, cues: vec![cue(1, 0.0), cue(2, 100.0)], ways: vec![into(2, 90.0)], ..MixSegment::default() };
        session.mixing = vec![mix];
        let laid: Vec<f64> = [0, 1].map(|row| session.streamed(row).unwrap().length()).to_vec();
        let mean = (laid[0] + laid[1]) / 2.0;
        session.cuts = vec![3];
        let (starts, guessed) = session.night_starts(0.0);
        assert!(guessed);
        assert_eq!(starts, vec![0.0, laid[0], laid[0] + laid[1], laid[0] + laid[1] + 240.0, laid[0] + laid[1] + 240.0 + mean, laid[0] + laid[1] + 240.0 + 2.0 * mean]);
    }

    #[test]
    fn a_set_steered_is_still_counted_as_it_was_prepared() {
        let doc = set_doc(&[1, 2, 3, 4, 5], &[]);
        let mut session = Session::default();
        start(&mut session, &doc, clock(20, 0));
        let prepared = session.row_starts(0.0);
        let part = session.set.as_ref().unwrap().part.unwrap();
        assert!((part * 5.0 - prepared[5]).abs() < 1.0);
        // Its stream broken, and one short row laid again: the others are not
        // as short for that.
        session.groups.clear();
        session.mixed = true;
        let cue = |track_id: i64, enters: f64| MixCue { track_id, enters, leaves: enters + 110.0, transition: None, swap: None, own: None };
        session.mixing = vec![MixSegment { key: "run".into(), seconds: 200.0, cues: vec![cue(1, 0.0), cue(2, 100.0)], ways: vec![into(2, 90.0)], ..MixSegment::default() }];
        let (starts, guessed) = session.night_starts(0.0);
        assert!(guessed);
        let each = part.min(crate::mixing::UNKNOWN_LENGTH);
        assert!(starts[5] - starts[2] >= 3.0 * each - 1.0, "{starts:?} {part}");
    }

    #[test]
    fn a_night_ends_now_or_after_the_track_playing() {
        let doc = set_doc(&[1, 2, 3, 4, 5], &[]);
        let end = |when| Op::EndNight { when };
        let night = || {
            let mut session = Session::default();
            start(&mut session, &doc, clock(20, 0));
            apply(&mut session, Op::Ended { index: 0 });
            session
        };
        let set = |session: &Session| session.set.clone().unwrap();
        let mut session = night();
        apply(&mut session, end(Ends::Now));
        assert_eq!((session.playing, set(&session).ended, session.index), (false, true, 1));
        assert_eq!(session.as_played().unwrap().1.tracks, vec![1, 2]);
        session.set.as_mut().unwrap().name = "Friday as played".into();
        assert_eq!(session.as_played().unwrap().0, "Friday as played");

        // It stops when that track has ended, the rest of it still there: at
        // its own end, not where its stream would have gone on.
        let mut session = night();
        session.queue[1].duration = Some(2000);
        if let GroupKind::Mix(mix) = &mut session.groups[0].kind {
            mix.cues[1].own = Some((1790.0, 1.0));
        }
        let part = session.ends_at(1).unwrap();
        apply(&mut session, end(Ends::AfterThis));
        assert!(session.ends_at(1).unwrap() > part + 100.0, "{part} {:?}", session.ends_at(1));
        assert_eq!((session.playing, set(&session).ended, set(&session).closing), (true, false, Some(2)));
        apply(&mut session, Op::Ended { index: 1 });
        assert_eq!((session.playing, set(&session).ended, session.index, session.queue.len(), session.position), (false, true, 1, 5, 0.0));

        // Thought better of, it goes on.
        let mut session = night();
        apply(&mut session, end(Ends::AfterThis));
        apply(&mut session, end(Ends::AsPlanned));
        apply(&mut session, Op::Ended { index: 1 });
        assert_eq!((session.playing, set(&session).ended, session.index), (true, false, 2));

        // Gone on by hand, it ends after the one gone on to.
        apply(&mut session, end(Ends::AfterThis));
        apply(&mut session, Op::Step { delta: 1 });
        assert_eq!(set(&session).closing, Some(4));
        apply(&mut session, Op::Ended { index: 3 });
        assert!(set(&session).ended && !session.playing);

        // Pressed while the next one comes in, that is the one.
        let mut session = night();
        session.position = 1805.0;
        let mixes = session.mixing_out_at(1805.0);
        assert_eq!(session.would_end_after(1805.0).unwrap().id, 3);
        apply(&mut session, end(Ends::AfterThis));
        assert_eq!((mixes, set(&session).closing), (true, Some(3)));
        apply(&mut session, Op::Ended { index: 1 });
        assert_eq!((session.playing, session.index, set(&session).closing), (true, 2, Some(3)));

        // With no set on, there is nothing to end.
        let mut session = loaded(&[1, 2], 0);
        apply(&mut session, end(Ends::Now));
        assert!(session.playing);
    }

    #[test]
    fn the_sets_last_row_swapped_is_still_its_end() {
        let doc = set_doc(&[1, 2, 3], &[3]);
        let mut session = Session::default();
        start(&mut session, &doc, clock(20, 0));
        session.apply(Op::Place { track: track(30), at: 2, replace: true }, session.queue_version, 0).unwrap();
        assert_eq!(session.set.as_ref().unwrap().last, Some(30));
        apply(&mut session, Op::Jump { index: 2 });
        apply(&mut session, Op::Ended { index: 2 });
        assert!(session.set.as_ref().unwrap().ended);
    }

    #[test]
    fn a_started_sets_curve_leads_at_the_clock_until_a_steer_is_lit() {
        let doc = set_doc(&[1, 2, 3], &[2, 3]);
        let mut session = Session::default();
        assert_eq!(session.curve_energy(clock(23, 0), 0.0), None, "no set");
        start(&mut session, &doc, clock(20, 0));
        let curve = doc.curve.clone().unwrap();
        // 00:30 is half way through a slot of three hours.
        assert_eq!(session.curve_energy(clock(0, 30), 0.0), Some(curve.at(0.5)));
        // An hour on from 23:30 is the same moment.
        assert_eq!(session.curve_energy(clock(23, 30), 3600.0), Some(curve.at(0.5)));
        // Before the slot is its start, past it its end.
        assert_eq!(session.curve_energy(clock(21, 0), 0.0), Some(curve.at(0.0)));
        assert_eq!(session.curve_energy(clock(3, 0), 0.0), Some(curve.at(1.0)));
        apply(&mut session, Op::Steer { steer: Some(Steer::More) });
        assert_eq!(session.curve_energy(clock(0, 30), 0.0), None, "a lit steer leads");
        apply(&mut session, Op::Steer { steer: None });
        apply(&mut session, Op::EndSet);
        assert_eq!(session.curve_energy(clock(0, 30), 0.0), None, "the set ended");
        // No slot, no curve to follow.
        let mut session = Session::default();
        start(&mut session, &SetDoc { slot: None, ..doc }, clock(20, 0));
        assert_eq!(session.curve_energy(clock(0, 30), 0.0), None);
    }

    #[test]
    fn a_session_with_a_set_reads_and_one_without_leaves_it_out() {
        let mut session = loaded(&[1, 2], 0);
        let json = serde_json::to_string(&session).unwrap();
        assert!(!json.contains(r#""set""#));
        start(&mut session, &set_doc(&[1, 2], &[]), clock(20, 0));
        let json = serde_json::to_string(&session).unwrap();
        assert!(json[json.find(r#""queue":"#).unwrap()..].contains(r#""set":{"#), "after the queue: it holds text");
        assert_eq!(serde_json::from_str::<Session>(&json).unwrap(), sent(&session));
        let op = Op::EndSet;
        assert!(op.edits() && !op.undo_could_make() && !op.addresses_rows());
    }
}
