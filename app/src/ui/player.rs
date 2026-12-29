//! The play queue and the transport.
//!
//! The queue lives in the session this user's devices share, see
//! `crate::session`. Every button here turns into an `Op`, applied to this
//! device's copy at once and sent on to the server, which pushes the result
//! to each of them. Only the device picked as the output makes a sound: its
//! `<audio>` element (see `assets/player.js`) follows the session, and reports
//! back what it is actually doing.

use super::rehearse::At;
use super::screens::toggle_like;
use super::{icons, Cover, Library};
use crate::backend::{backend, Sent, SessionFeed, Whose};
use crate::api::{MixRender, MixSpot};
use crate::catalogue::{Quality, RemoteTrack};
use crate::session::{Away, Clocked, Command, Cut, Ends, Group, GroupKind, HeardOut, InRoom, Kind, May, MixRun, MixSegment, Op, Output, Part, Pick, Played, Playing, Rehearsal, Session, SetPiece, Stamp, Steer, Trouble, Update, What, length_at};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use stelly_core::listen::LEAD;
use stelly_core::mixing::CutWhy;

#[cfg(test)]
mod scenes;
mod trouble;

use trouble::{element_failed, gone_quiet, moves_on, start, Fault, Faults, Silence};

#[derive(Clone, Copy)]
pub struct Player {
    pub queue: Signal<Vec<RemoteTrack>>,
    /// The albums and generated lists the queue holds, each shown, moved and
    /// dropped as one; see `Session::groups`.
    pub groups: Signal<Vec<Group>>,
    /// The queue keeps itself going, see `Session::endless`.
    pub endless: Signal<bool>,
    /// Every two neighbours of the queue are mixed, and how, see
    /// `Session::mixed`.
    pub mixed: Signal<bool>,
    pub cut: Signal<Cut>,
    /// Stelly may change what is not locked, and which way it steers the
    /// energy, see `Session::auto` and `Session::steer`.
    pub auto: Signal<bool>,
    pub steer: Signal<Option<Steer>>,
    /// The saved set started in Live, see `Session::set`.
    pub set: Signal<Option<Playing>>,
    /// The runs the server mixed and the tracks it cuts out of, see
    /// `Session::mixing`.
    pub mixing: Signal<Vec<MixRun>>,
    pub cuts: Signal<Vec<i64>>,
    /// The ways the listener picked between two tracks of the mixed queue,
    /// see `Session::picks`.
    pub picks: Signal<Vec<Pick>>,
    /// The tracks the listener pinned where they are, see `Session::pins`.
    pub pins: Signal<Vec<i64>>,
    /// The tracks kept to play at some point, see `Session::crate_tracks`.
    pub crate_tracks: Signal<Vec<RemoteTrack>>,
    /// The track the server is to render the mixed queue as far as, see
    /// `Session::plan_until`.
    pub plan_until: Signal<Option<i64>>,
    /// Why the server cuts each track of `cuts`, and which picks it set
    /// aside, see `Session::cut_why` and `Session::unfit`.
    pub cut_why: Signal<Vec<(i64, CutWhy)>>,
    pub unfit: Signal<Vec<i64>>,
    /// The queue's version, and the one the mixer laid `mixing` and `cuts`
    /// out for, see `Session::laid_for`: a gap laid out for an older queue
    /// is not taken at its word, see `Session::gap`.
    pub laid: Signal<(u64, u64)>,
    /// The label of the edit an undo would undo, the top of the session's
    /// undo stack, see `Session::undo_top`.
    pub undo: Signal<Option<String>>,
    /// What the last undo came to, see `Session::undone`, with when it was
    /// asked for, `Session::undone_at`.
    pub undone: Signal<Option<(u64, String)>>,
    /// What was put on and what was put next by hand, see `Session::what`
    /// and `Session::next`.
    pub what: Signal<Option<What>>,
    pub next: Signal<Vec<i64>>,
    /// What of the queue's tracks is heard, and what a dig is to give way
    /// to again, see `Session::parts` and `Session::back_to`.
    pub parts: Signal<Vec<Part>>,
    pub back_to: Signal<Option<String>>,
    /// The server digs, see `Update::digs`.
    pub digs: Signal<bool>,
    /// What is rehearsed, see `Session::rehearsal`, and whether the server
    /// knows of that, see `Update::rehearses`.
    pub rehearsal: Signal<Option<Rehearsal>>,
    pub rehearses: Signal<bool>,
    /// The server ends a night, keeps what played, and keeps a device's own
    /// session apart, see `Update::nights`.
    pub nights: Signal<bool>,
    /// What was left to play on this device alone, while it does.
    pub alone: Signal<Option<Alone>>,
    pub index: Signal<usize>,
    pub playing: Signal<bool>,
    /// (position, duration) in seconds. From the audio element on the output,
    /// carried forward from the session's last word everywhere else, where
    /// the duration is left at 0 for the track's own to fill in.
    pub position: Signal<(f64, f64)>,
    pub quality: Signal<Quality>,
    pub status: Signal<Option<String>>,
    /// 0.0 to 1.0, the output's, which is what the slider shows and turns.
    /// This device's own while it is the output, or nothing is: the
    /// `<audio>` element's, or on Android the system's media volume, which is
    /// what its keys turn. `None` while another device is the output and has
    /// not said, or never will against an older server.
    pub volume: Signal<Option<f64>>,
    /// Whether the queue drawer is showing. Lives here rather than in the
    /// shell so the player bar's toggle and the drawer share one switch.
    pub queue_open: Signal<bool>,
    /// Whether the player is over the page, see `playing`.
    pub full_open: Signal<bool>,
    /// The devices following the session, for the output picker.
    pub devices: Signal<Vec<Output>>,
    /// The device the sound comes out of.
    pub output: Signal<Option<i64>>,
    /// This device, as the server knows it. `None` until the session is
    /// joined, and for good against a server that has none.
    pub me: Signal<Option<i64>>,
    /// The room this session is of; none for one's own.
    pub room: Signal<Option<InRoom>>,
    /// What may be done here: only requests while someone else's set plays.
    pub may: Signal<May>,
    /// How the render of the mix playing is getting on, while one is. See
    /// `use_render_watch`.
    pub render: Signal<Option<RenderSeen>>,
    /// What keeps the output from playing as it should, see
    /// `Session::trouble`.
    pub trouble: Signal<Option<Trouble>>,
    /// The device the night plays on is out of reach of this one, see
    /// `Session::out_of_reach`.
    pub away: Signal<Option<Away>>,
    /// Why the night is paused, see `Session::away_since`.
    pub away_since: Signal<Option<i64>>,
}

/// What a device playing something of its own left to the others, see
/// `go_alone`: by its name, and the room it is in, if it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Alone {
    pub night: String,
    pub room: Option<(i64, String)>,
}

/// How far the server has got rendering the mix the session is in, as last
/// asked.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderSeen {
    pub key: String,
    /// The listener is at, or past, what is rendered: the stream waits for
    /// the render rather than playing.
    pub behind: bool,
    /// Why the render stopped, if it did.
    pub failed: Option<String>,
    /// Seconds of the stream rendered and ready to play.
    pub rendered: f64,
}

impl Player {
    /// Nothing queued, nor heard of any session yet.
    pub(crate) fn new() -> Self {
        Player {
            queue: Signal::new(Vec::new()),
            groups: Signal::new(Vec::new()),
            endless: Signal::new(false),
            mixed: Signal::new(false),
            cut: Signal::new(Default::default()),
            auto: Signal::new(false),
            steer: Signal::new(None),
            set: Signal::new(None),
            mixing: Signal::new(Vec::new()),
            cuts: Signal::new(Vec::new()),
            picks: Signal::new(Vec::new()),
            pins: Signal::new(Vec::new()),
            crate_tracks: Signal::new(Vec::new()),
            plan_until: Signal::new(None),
            cut_why: Signal::new(Vec::new()),
            unfit: Signal::new(Vec::new()),
            laid: Signal::new((0, 0)),
            undo: Signal::new(None),
            undone: Signal::new(None),
            what: Signal::new(None),
            next: Signal::new(Vec::new()),
            parts: Signal::new(Vec::new()),
            back_to: Signal::new(None),
            digs: Signal::new(false),
            rehearsal: Signal::new(None),
            rehearses: Signal::new(false),
            nights: Signal::new(false),
            alone: Signal::new(None),
            index: Signal::new(0),
            playing: Signal::new(false),
            position: Signal::new((0.0, 0.0)),
            quality: Signal::new(super::prefs::Prefs::load().quality()),
            status: Signal::new(None),
            volume: Signal::new(None),
            queue_open: Signal::new(false),
            full_open: Signal::new(false),
            devices: Signal::new(Vec::new()),
            output: Signal::new(None),
            me: Signal::new(None),
            room: Signal::new(None),
            may: Signal::new(May::All),
            render: Signal::new(None),
            trouble: Signal::new(None),
            away: Signal::new(None),
            away_since: Signal::new(None),
        }
    }

    /// Move the session to `position` seconds into the track playing.
    pub fn seek(self, position: f64) {
        seek(self, position);
    }

    /// The session the app's edits and the DJ view reason about, as this
    /// device has it: the queue, its groups, the mixed queue's runs, cuts
    /// and why, the picks set aside, the picks, pins and crate, whether it is
    /// mixed, the row playing, and its position, with the queue's version and
    /// the one its layout was laid out for. Read, so a component that
    /// asks for it is drawn again when any of it changes, but the position,
    /// peeked: it need not redraw as the track plays.
    pub fn session(&self) -> Session {
        Session {
            queue: self.queue.read().clone(),
            groups: self.groups.read().clone(),
            mixing: self.mixing.read().clone(),
            cuts: self.cuts.read().clone(),
            cut_why: self.cut_why.read().clone(),
            unfit: self.unfit.read().clone(),
            picks: self.picks.read().clone(),
            pins: self.pins.read().clone(),
            crate_tracks: self.crate_tracks.read().clone(),
            plan_until: *self.plan_until.read(),
            mixed: *self.mixed.read(),
            auto: *self.auto.read(),
            steer: *self.steer.read(),
            set: self.set.read().clone(),
            what: self.what.read().clone(),
            next: self.next.read().clone(),
            parts: self.parts.read().clone(),
            rehearsal: self.rehearsal.read().clone(),
            index: *self.index.read(),
            position: self.position.peek().0,
            queue_version: self.laid.read().0,
            laid_for: self.laid.read().1,
            ..Session::default()
        }
    }

    /// `session`, every part of it peeked: for an edit worked out once, or
    /// a list drawn again only when its own props change.
    pub fn peek_session(&self) -> Session {
        Session {
            queue: self.queue.peek().clone(),
            groups: self.groups.peek().clone(),
            mixing: self.mixing.peek().clone(),
            cuts: self.cuts.peek().clone(),
            cut_why: self.cut_why.peek().clone(),
            unfit: self.unfit.peek().clone(),
            picks: self.picks.peek().clone(),
            pins: self.pins.peek().clone(),
            crate_tracks: self.crate_tracks.peek().clone(),
            plan_until: *self.plan_until.peek(),
            mixed: *self.mixed.peek(),
            auto: *self.auto.peek(),
            steer: *self.steer.peek(),
            set: self.set.peek().clone(),
            what: self.what.peek().clone(),
            next: self.next.peek().clone(),
            parts: self.parts.peek().clone(),
            rehearsal: self.rehearsal.peek().clone(),
            index: *self.index.peek(),
            position: self.position.peek().0,
            queue_version: self.laid.peek().0,
            laid_for: self.laid.peek().1,
            ..Session::default()
        }
    }

    /// What is playing, peeked: a list reading it is not drawn again on
    /// every change of track. Its rows' highlight is moved instead, see
    /// `use_playing_highlight`.
    pub fn current(&self) -> Option<RemoteTrack> {
        let index = *self.index.peek();
        self.queue.peek().get(index).cloned()
    }
}

// ------------------------------------------------------------- the mirror

/// Who this device is before it has joined a session, or when the server has
/// none. Device ids start at 1, so it cannot be mistaken for one.
const SOLO: i64 = 0;

/// How often the output tells the others where it is, so a position carried
/// forward on another screen does not drift far from the one being heard.
const REPORT_EVERY: Duration = Duration::from_secs(10);

/// This device's copy of the session, and what its audio element is doing.
///
/// A global rather than a signal: the audio channel, the session stream and
/// the buttons all write it, and none of it should re-render anything until
/// `show` has decided what changed.
struct Mirror {
    clocked: Clocked,
    me: i64,
    /// The session followed, and a number new
    /// at each change of it: what was asked in one place is not another's.
    whose: Whose,
    stay: u64,
    /// A room was picked and has not said anything yet: nothing is done in
    /// it until then.
    joining: bool,
    may: May,
    /// See `Update::digs` and `Update::rehearses`.
    digs: bool,
    rehearses: bool,
    nights: bool,
    /// Whether changes go to a server. Off until the session is joined, and
    /// for good against a server that has none.
    shared: bool,
    /// Commands sent and not yet answered. While there are any, this copy
    /// may be ahead of what the server has pushed.
    pending: usize,
    /// The number of the last command made here, see `Stamp`.
    said: u64,
    /// The highest of them the server has answered as done: a push that has
    /// not got as far was made before it, however late it comes.
    answered: u64,
    /// The `version` of the last session taken from the server, 0 for none
    /// of the one there is now.
    seen: u64,
    /// The last command that said where this device is, by its number: a
    /// report, and what it said after a connection lost, whole or not, see
    /// `overtaken`.
    placed: u64,
    resumed: u64,
    restored: u64,
    /// What this device plays, as the output, and what it played before that
    /// the server may not know of, see `Played`, with when each started.
    song: Option<Song>,
    past: Vec<(Played, Instant)>,
    pasts: u64,
    /// The queue as the server last sent it, and its `queue_version`: what an
    /// update that leaves the queue out, or sends a splice of it, is read
    /// against. This copy's own may have moved on since.
    confirmed: Option<(u64, Vec<RemoteTrack>)>,
    /// What the audio element was last pointed at. `None` when it holds
    /// nothing.
    loaded: Option<Loaded>,
    /// Where the element is in the stream of the mix it holds, as it last
    /// said or was sent to: what the session's place is compared with, to
    /// tell a hand-over the stream made by itself from a jump to seek for.
    streamed: f64,
    /// The second of the stream the element's own begins at, 0 for all of it:
    /// a rehearsal is given the stream from where it is asked for, as
    /// WebKitGTK gets to a place by reading all there is before it, which in
    /// a render begun elsewhere is not there. So is a night far into its
    /// stream, see `FAR`.
    begins: f64,
    /// How far each render can be sought in, by key: to the second it was last
    /// said to be there with nothing missing before, or all of it.
    reached: HashMap<String, f64>,
    /// Bumped each time the element is sent somewhere in a mix's stream. Its
    /// reports carry the one they were made under, so one from before a seek
    /// is not read as coming from after it.
    mark: u64,
    /// Where marks come from: each one new, whichever element it is for.
    marks: u64,
    /// The render whose stream the element holds, what its time is read
    /// against. The session's mix may have been edited into another render
    /// since, which the element is handed over to, see `hand_over`.
    held: Option<MixSegment>,
    /// The second of the track it stops at, 0 at its end, see `played_part`.
    until: f64,
    /// How much earlier in its track's file the element is than the session
    /// says, see `Mirror::shifted`.
    shift: f64,
    /// The track the screens were last told the place of.
    shown: Option<i64>,
    /// The one it is being handed over from, for as long as that may fail.
    handed_from: Option<MixSegment>,
    /// What the element is to go on to when it ends, while the queue is
    /// mixed: set up in a second element ahead of the end, see `queue_next`.
    queued: Option<Queued>,
    /// What it went on to: the element ended and the second one took over,
    /// which the session's next row is found in rather than loaded.
    taken: Option<Queued>,
    /// The element plays the current track itself while its stream is not
    /// rendered there yet, see `stand_in`.
    standing_in: Option<StandIn>,
    /// `standing_in` as it will be once the track the night ends after has
    /// taken over from its stream, see `play_out`.
    playing_out: Option<StandIn>,
    /// Set from handing the element a new track until it has started, or
    /// given up. The element's own events in between are about the swap.
    loading: Option<u64>,
    tickets: u64,
    /// What the element last said about itself.
    sounding: bool,
    heard: f64,
    reported: Option<Instant>,
    /// This device's own volume, as its system last said. `None` until then.
    local: Option<f64>,
    /// The server could not read a volume op, being older than it, so there
    /// is no sending another.
    volume_refused: bool,
    /// The connection to the server was lost, and what it says next may be
    /// older than what is playing here, see `Session::resume_of`.
    outage: bool,
    /// The server could not read an edit sent with its undo, being older
    /// than undo, so edits go to it bare from then on.
    edit_refused: bool,
    /// No sound comes out while the queue should play, see `trouble`.
    silence: Option<Silence>,
    /// It is the render that is waited for.
    rendering: bool,
    /// Paused as this device slept, since then, Unix seconds, until it is
    /// played again.
    slept: Option<i64>,
    /// The tracks gone past as they could not play, and when: said for a
    /// while.
    skipped: Option<(Vec<String>, Instant)>,
    /// How often in a row the element failed on what it was given.
    faults: Option<Faults>,
    /// The track playing itself as its render, of this key, failed over and
    /// over: not gone back to while it plays.
    damaged: Option<(i64, String)>,
    /// The renders the server had thrown away and made again as another, by
    /// the key the session has them under, see `take_render`.
    renewed: HashMap<String, MixSegment>,
    /// Since the connection was lost, the render the element was moved to this
    /// device's own file of, empty when there was none to move it to, see
    /// `trouble::move_here`.
    moved_here: Option<String>,
    /// The volume slider is held. This device's level follows it, but is
    /// only told to the others, or overruled by them, once it is let go.
    turning: bool,
}

impl Default for Mirror {
    fn default() -> Self {
        Self {
            clocked: Clocked::default(),
            me: SOLO,
            whose: Whose::Ours,
            stay: 0,
            joining: false,
            may: May::All,
            digs: false,
            rehearses: false,
            nights: false,
            shared: false,
            pending: 0,
            said: 0,
            answered: 0,
            seen: 0,
            placed: 0,
            resumed: 0,
            restored: 0,
            song: None,
            past: Vec::new(),
            pasts: 0,
            confirmed: None,
            loaded: None,
            streamed: 0.0,
            begins: 0.0,
            reached: HashMap::new(),
            mark: 0,
            marks: 0,
            held: None,
            until: 0.0,
            shift: 0.0,
            shown: None,
            handed_from: None,
            queued: None,
            taken: None,
            standing_in: None,
            playing_out: None,
            loading: None,
            tickets: 0,
            sounding: false,
            heard: 0.0,
            reported: None,
            local: None,
            volume_refused: false,
            outage: false,
            edit_refused: false,
            silence: None,
            rendering: false,
            slept: None,
            skipped: None,
            faults: None,
            damaged: None,
            renewed: HashMap::new(),
            moved_here: None,
            turning: false,
        }
    }
}

impl Mirror {
    fn session(&self) -> &Session {
        &self.clocked.session
    }

    fn is_output(&self) -> bool {
        self.session().output == Some(self.me)
    }

    /// Whether the sound is another device's, whose volume is the session's.
    fn is_remote(&self) -> bool {
        self.session().output.is_some_and(|output| output != self.me)
    }

    /// The stamp of `op`, a command made now.
    fn stamp(&mut self, op: &Op) -> Option<Stamp> {
        self.said += 1;
        match op {
            Op::Report { .. } => self.placed = self.said,
            Op::Resume { .. } => self.resumed = self.said,
            Op::Restore { .. } => self.restored = self.said,
            _ => {}
        }
        Some(Stamp { run: *RUN, number: self.said, seen: Some(self.seen) })
    }

    /// Count what is heard here, after any change: more of the song playing,
    /// or another in its place, the one before having `ended` or been left.
    fn tally(&mut self, ended: bool) {
        let sounds = self.should_sound() && self.silence.is_none();
        // A part heard in a dig is no listen, nor is anything rehearsed.
        let whole = self.session().part_at(self.session().index).is_none() && !self.rehearsing();
        let current = self.session().current().filter(|_| self.is_output() && whole).map(|track| track.id);
        if let Some(song) = &mut self.song {
            if song.sounds {
                song.seconds += song.at.elapsed().as_secs_f64();
            }
            (song.sounds, song.at) = (sounds, Instant::now());
        }
        if self.song.as_ref().map(|song| song.track) == current {
            return;
        }
        if let Some(song) = self.song.take().filter(|song| song.seconds > 0.0) {
            self.pasts += 1;
            self.past.push((Played { number: self.pasts, track: song.track, ago: 0.0, seconds: song.seconds, ended }, song.started));
        }
        self.song = current.filter(|_| sounds).map(|track| Song { track, started: Instant::now(), seconds: 0.0, sounds, at: Instant::now() });
    }

    /// Whether a later command says all that `op`, of number `number` and
    /// still to be sent, does: a pile of them waits after a connection was
    /// gone, each older than what plays.
    fn overtaken(&self, number: u64, op: &Op) -> bool {
        let of_the_place = matches!(
            op,
            Op::Report { .. } | Op::Ended { .. } | Op::Step { .. } | Op::Jump { .. } | Op::At { .. } | Op::SkipGroup { .. } | Op::Seek { .. } | Op::Play | Op::Pause | Op::Resume { .. }
        );
        number < self.restored || (of_the_place && number < self.resumed) || (matches!(op, Op::Report { .. }) && number < self.placed)
    }

    /// `op`, which says where this device is, said as it is sent: it may have
    /// waited, and played on.
    fn brought_up(&self, mut op: Op) -> Op {
        let here = self.session();
        let same = match &op {
            Op::Report { index, .. } => *index == here.index,
            Op::Resume { track, .. } => here.current().is_some_and(|current| current.id == *track),
            _ => false,
        };
        if let Op::Report { position, .. } | Op::Resume { position, .. } = &mut op {
            if same && self.is_output() {
                *position = self.clocked.position();
            }
        }
        op
    }

    /// Take `session`, the server's, for this device's own. Where the sound
    /// is, the device that makes it knows, unless it was sent elsewhere.
    fn take(&mut self, session: Session) {
        let here = self.place().filter(|_| self.is_output());
        let position = self.clocked.position();
        // It has all that was said here, and so what played.
        if session.reached_by(self.me, *RUN).is_none_or(|number| number >= self.said) {
            self.past.clear();
        }
        self.seen = session.version;
        let mut session = session;
        // What it took the place of, which only this copy saw go.
        if session.back_to.is_some() && session.back_to == self.session().back_to {
            session.back = self.clocked.session.back.take();
        }
        self.clocked = Clocked::new(session);
        let Some((was, now)) = here.zip(self.place()).filter(|(was, now)| was.1 == now.1 && self.is_output()) else { return };
        let here = was.0 == now.0;
        // Another cue of the place it is at already, its own word gone round.
        let near = (self.session().position - position).abs() < NEAR;
        if here || near {
            self.clocked.session.position = position;
        }
        if let Some(loaded) = self.loaded.as_mut().filter(|loaded| near && !here && (loaded.cue, loaded.track) == was) {
            loaded.cue = now.0;
        }
    }

    fn rehearsing(&self) -> bool {
        self.session().rehearsal.is_some()
    }

    /// The session is at `position` as of now, no later: where the element is
    /// sent, however long what it is given took to come.
    fn stands_at(&mut self, position: f64) {
        let mut session = std::mem::take(&mut self.clocked.session);
        session.position = position;
        self.clocked = Clocked::new(session);
        self.heard = position;
    }

    /// Where in its file the element plays second `position` of the track from,
    /// that being heard up to `until`. With only the transitions rehearsed,
    /// what is heard before a cut is counted back from the end of the music,
    /// not of the file, and is that much earlier until the track is over.
    fn shifted(&mut self, position: f64, until: f64) -> f64 {
        let only = self.session().rehearsal.as_ref().is_some_and(|rehearsal| rehearsal.only);
        let from = if only && until > 0.0 { position.min((until - LEAD).max(0.0)) } else { position };
        self.shift = position - from;
        from
    }

    /// How far the stream the element holds has to be rendered for it to play
    /// from second `at`: with only the transitions rehearsed, to the end of the
    /// one it is in, as far as that is in this stream.
    fn needs(&self, at: f64) -> f64 {
        let ends = self.session().passage_ends(self.clocked.position()).and_then(|(row, until)| {
            let (_, (start, _)) = self.held.as_ref()?.span_of(self.session().queue.get(row)?.id)?;
            Some(start + until)
        });
        ends.unwrap_or(at + RENDER_MARGIN).max(at + RENDER_MARGIN)
    }

    /// Whether the element goes on in what it holds, or is sent elsewhere in it
    /// as it is. A rehearsal's is given the stream again from there, see
    /// `begins`, unless it is there already or, on Android, that is a file of
    /// this device: WebKitGTK reads its way through one too.
    /// The night after it is given it anew, even there. On a computer
    /// a stream is not sought in past what is known to be there either, but
    /// looked at again: see `as_read`. Nor far in one that is there whole, which
    /// is given again from there, but with the connection lost.
    fn goes_on(&self) -> bool {
        if self.standing_in.is_some() || self.loaded.is_none_or(|loaded| loaded.mix.is_none()) {
            return true;
        }
        let Some((at, held)) = held_place(self, self.clocked.position()).zip(self.held.as_ref()) else { return !self.rehearsing() && self.begins == 0.0 };
        let whole = self.reached.get(&held.key) == Some(&f64::INFINITY);
        if !self.rehearsing() && self.begins != 0.0 && !(whole && at >= self.begins) {
            return false;
        }
        // Until a hand-over is done, it is the old stream that is sought in.
        let there = || [Some(held), self.handed_from.as_ref()].into_iter().flatten().all(|held| self.is_there(&held.key, at));
        let far = whole && !self.outage && (self.rehearses || is_here(&held.key)) && (at - self.streamed).abs() > FAR;
        let sought = !self.rehearsing() && (cfg!(target_os = "android") || !far && there());
        sought || (at - self.streamed).abs() <= NEAR || cfg!(target_os = "android") && is_here(&held.key)
    }

    /// Whether the stream of `render` at `url`, see `source`, is given to the
    /// element from second `at` on, see `begins`. A server that does not
    /// rehearse is from before `?at=`: it would send its stream from the top,
    /// taken for the place asked for. A file of this device is always cut.
    fn cuts(&self, url: &str, render: &MixRender, at: f64) -> bool {
        let here = crate::offline::is_here(url);
        match cfg!(target_os = "android") {
            true => self.rehearsing() && !here,
            // One is only rehearsed on a server that does.
            false => self.rehearsing() || render.done && self.reads_through(at) && (here || self.rehearses),
        }
    }

    /// Whether the element gets to second `at` of a stream only by reading all
    /// there is before it, for longer than is not heard.
    fn reads_through(&self, at: f64) -> bool {
        cfg!(not(target_os = "android")) && at > FAR
    }

    /// The track playing when it is to end the night: it is heard to its own
    /// end, not to where its stream mixes the next one in.
    fn closes(&self) -> bool {
        let current = self.session().current().map(|track| track.id);
        current.is_some() && self.session().set.as_ref().is_some_and(|set| !set.ended && set.closing == current)
    }

    /// Whether the render `key` is known to be there up to second `at`, and a
    /// little past it.
    fn is_there(&self, key: &str, at: f64) -> bool {
        self.reached.get(key).is_some_and(|&reached| at + RENDER_MARGIN < reached)
    }

    /// Take in that `render` is there from its top on, as far as it says. A
    /// rehearsal's says it from where that listens, with maybe a part missing
    /// before.
    fn reaches(&mut self, render: &MixRender) {
        if self.rehearsing() {
            return;
        }
        self.reached.insert(render.key.clone(), if render.done { f64::INFINITY } else { render.rendered });
    }

    /// Whether sound is to come out here.
    fn should_sound(&self) -> bool {
        self.is_output() && self.session().playing
    }

    /// The session's place: its cue and the track playing.
    fn place(&self) -> Option<(u64, i64)> {
        self.session().current().map(|track| (self.session().cue, track.id))
    }

    /// Whether the render `key` is not to be given to the element for the
    /// track playing.
    fn is_damaged(&self, key: &str) -> bool {
        self.damaged.as_ref().is_some_and(|(track, bad)| bad == key && self.session().current().is_some_and(|now| now.id == *track))
    }

    /// Whatever the element holds or is being given is of no use any more:
    /// the next `follow` gives it the current row afresh.
    fn let_go(&mut self) {
        self.loading = None;
        self.loaded = None;
        self.sounding = false;
    }

    /// Put back what this device knows better than whoever last changed the
    /// session, an op or a push: which render the server made again, and
    /// that nothing sounds, the place standing still until it does.
    fn settle(&mut self) {
        let session = &mut self.clocked.session;
        let in_groups = session.groups.iter_mut().filter_map(|group| match &mut group.kind {
            GroupKind::Mix(mix) => Some(mix),
            _ => None,
        });
        for mix in session.mixing.iter_mut().chain(in_groups) {
            while let Some(renewed) = self.renewed.get(&mix.key) {
                *mix = renewed.clone();
            }
        }
        let Some((silence, at)) = self.silence.zip(self.place()).filter(|_| self.should_sound()) else {
            self.silence = None;
            return;
        };
        if silence.at != at {
            // Sent elsewhere meanwhile, and as silent there.
            self.silence = Some(Silence::new(at, self.clocked.position()));
            self.reported = None;
        }
        self.heard = self.silence.map_or(self.heard, |silence| silence.position);
        self.clocked.session.position = self.heard;
        self.clocked.session.trouble = trouble::said(self);
    }

    /// A mark no element has been sent with before.
    fn fresh_mark(&mut self) -> u64 {
        self.marks += 1;
        self.marks
    }

    /// The element is sent somewhere new in the stream it holds, or to
    /// another source: what it says from now on carries this mark.
    fn remark(&mut self) -> u64 {
        self.mark = self.fresh_mark();
        self.mark
    }
}

/// The song this device plays, see `Mirror::tally`.
struct Song {
    track: i64,
    started: Instant,
    /// How much of it was heard by `at`, and whether it sounds since.
    seconds: f64,
    at: Instant,
    sounds: bool,
}

/// What the audio element holds: the session's cue and track it was
/// pointed at, and the stream it plays them from, if it does, by its first
/// track, see `Streamed::anchor`: a mix segment's or a mixed queue's run's,
/// and any later render of either, which starts with the same track.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Loaded {
    cue: u64,
    track: i64,
    mix: Option<i64>,
}

/// The source a mixed queue goes on to from the current row, set up in a
/// second element before the first ends, so the next row starts without a
/// gap: a plain track, or the stream of a run or mix that does not go on
/// from the one the element holds, which goes on by itself.
#[derive(Clone, Debug, PartialEq)]
struct Queued {
    /// The cue and the track it goes on from.
    after: (u64, i64),
    /// The track it goes on to, and its stream's first track if it is one.
    track: i64,
    mix: Option<i64>,
    /// That stream's render, and where in it the track starts.
    held: Option<MixSegment>,
    start: f64,
    /// What the second element's reports carry, once it is the element.
    mark: u64,
}

/// How far apart the session's place in a mix and the stream's may be
/// without a seek, seconds: a hand-over reported a moment late, or a jump to
/// the next track just as the stream gets there, is not worth a skip back.
const NEAR: f64 = 1.5;

/// How far into a stream, or on from where it is, WebKitGTK is not sent by
/// itself, seconds: it reads all there is up to there first, silent for as
/// long as that takes. Short of it, that is not heard.
const FAR: f64 = 600.0;

/// This run of the app, see `Stamp`: the standard hasher is keyed from the
/// system's randomness.
static RUN: LazyLock<u64> = LazyLock::new(|| {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
});

static MIRROR: LazyLock<Mutex<Mirror>> = LazyLock::new(Default::default);

/// Where commands wait to be sent, one at a time, so they reach the server in
/// the order they were made.
static OUTBOX: Mutex<Option<tokio::sync::mpsc::UnboundedSender<Sending>>> = Mutex::new(None);

/// A command on its way to the server.
struct Sending {
    command: Command,
    /// Where to say what came of it, for an edit that waits on that: taken,
    /// or why not.
    reply: Option<tokio::sync::oneshot::Sender<Result<(), String>>>,
    /// The place it was made in, see `Mirror::whose` and `Mirror::stay`.
    whose: Whose,
    stay: u64,
    made: Instant,
}

/// What a refused edit says when the queue it named rows of has changed.
const QUEUE_CHANGED: &str = "the queue changed while asking, try again";

fn mirror() -> MutexGuard<'static, Mirror> {
    MIRROR.lock().unwrap_or_else(|e| e.into_inner())
}

/// Make a change: to this copy now, to the shared one as soon as it arrives.
fn commit(player: Player, op: Op) {
    let command = {
        let mut mirror = mirror();
        if mirror.joining {
            return;
        }
        if !op.within(mirror.may) {
            drop(mirror);
            super::place::only_requests(player);
            return;
        }
        let queue_version = mirror.session().queue_version;
        let me = mirror.me;
        // A copy cannot be stale against itself.
        let _ = mirror.clocked.apply(op.clone(), queue_version, me);
        mirror.tally(matches!(op, Op::Ended { .. }));
        if mirror.shared {
            mirror.pending += 1;
            let stamp = mirror.stamp(&op);
            Some(Sending { command: Command { queue_version, op, stamp }, reply: None, whose: mirror.whose, stay: mirror.stay, made: Instant::now() })
        } else {
            None
        }
    };

    if let Some(command) = command {
        send(command);
    }
    show(player);
}

/// Hand a command to the outbox, `pending` counted back down when there is
/// none to take it. Whether it was taken.
fn send(sending: Sending) -> bool {
    let sent = OUTBOX
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|outbox| outbox.send(sending).is_ok());
    if !sent {
        let mut mirror = mirror();
        mirror.pending = mirror.pending.saturating_sub(1);
    }
    sent
}

/// Commit `command`, an edit the listener can undo, called `label`, against
/// the queue at its own `queue_version` rather than this copy's: refused,
/// and nothing changed, when the queue has moved on since, here or on the
/// server, and that said. Waits for the server's answer.
async fn commit_undoable_at(player: Player, command: Command, label: String) -> Result<(), String> {
    let Command { queue_version, op, .. } = command;
    let (sending, answer) = {
        let mut mirror = mirror();
        if mirror.joining || !op.within(mirror.may) {
            return Err(super::place::ONLY_REQUESTS.into());
        }
        let before = mirror.session().clone();
        if before.queue_version != queue_version {
            return Err(QUEUE_CHANGED.into());
        }
        let op = match super::mix_edit::undo_of(&before, &op, label).filter(|_| !mirror.edit_refused) {
            Some(undo) => Op::Edit { edit: Box::new(op), undo },
            None => op,
        };
        let me = mirror.me;
        mirror.clocked.apply(op.clone(), queue_version, me).map_err(|_| QUEUE_CHANGED.to_string())?;
        if mirror.shared {
            mirror.pending += 1;
            let (reply, answer) = tokio::sync::oneshot::channel();
            let stamp = mirror.stamp(&op);
            (Some(Sending { command: Command { queue_version, op, stamp }, reply: Some(reply), whose: mirror.whose, stay: mirror.stay, made: Instant::now() }), Some(answer))
        } else {
            (None, None)
        }
    };
    let sent = sending.is_none_or(send);
    show(player);
    if !sent {
        return Err("not connected to the server".into());
    }
    match answer {
        Some(answer) => answer.await.unwrap_or(Ok(())),
        None => Ok(()),
    }
}

/// Commit `op` as an edit the listener can undo, called `label` on the undo
/// button: how to undo it is worked out from the session as it is just
/// before, see `mix_edit::undo_of`, and sent with it as one `Op::Edit`, so
/// that it is kept only where the edit is made.
fn commit_undoable(player: Player, op: Op, label: String) {
    let (before, refused) = {
        let mirror = mirror();
        (mirror.session().clone(), mirror.edit_refused)
    };
    match super::mix_edit::undo_of(&before, &op, label).filter(|_| !refused) {
        Some(undo) => commit(player, Op::Edit { edit: Box::new(op), undo }),
        None => commit(player, op),
    }
}

/// The edit of `command` sent bare, when it went with its undo and the
/// server could not read it, being older than undo: the edit still made,
/// only not undoable. `None` for any other command or answer.
fn bare_edit(command: &Command, sent: &anyhow::Result<Sent>) -> Option<Command> {
    match (&command.op, sent) {
        (Op::Edit { edit, .. }, Ok(Sent::Unknown)) => Some(Command { queue_version: command.queue_version, op: (**edit).clone(), stamp: command.stamp }),
        _ => None,
    }
}

/// Undo the last edit, see `Op::Undo`.
pub fn undo_edit(player: Player) {
    commit(player, Op::Undo);
}

/// Told of each change of place, for the stream to be opened there.
static STAY: LazyLock<tokio::sync::watch::Sender<u64>> = LazyLock::new(|| tokio::sync::watch::channel(0).0);

/// The room last in, for the next start.
const ROOM_CACHE: &str = "room.json";

/// Follow another place from now on: `whose`, a room by its name. What the
/// audio element holds is known still, everything of the place left forgotten.
fn enter(mirror: &mut Mirror, whose: Whose, name: String) {
    let left = std::mem::take(mirror);
    *mirror = Mirror {
        me: left.me,
        local: left.local,
        loaded: left.loaded,
        mark: left.mark,
        marks: left.marks,
        tickets: left.tickets,
        said: left.said,
        pasts: left.pasts,
        stay: left.stay + 1,
        whose,
        joining: matches!(whose, Whose::Room(_)),
        ..Mirror::default()
    };
    // The same server, and nobody else's session: what is done there is sent
    // before it has said a word.
    if whose == Whose::Alone {
        (mirror.shared, mirror.nights, mirror.digs, mirror.rehearses) = (true, true, left.digs, left.rehearses);
    }
    // The room before it says so itself, so that nothing plays here.
    if let Whose::Room(id) = whose {
        mirror.clocked.session.room = Some(InRoom { id, name, ..InRoom::default() });
    }
}

/// Go to `room`, by id and name, or back to this device's own place. Music
/// playing on this device stops: it follows what plays there now.
pub fn go(player: Player, room: Option<(i64, String)>) {
    let whose = room.as_ref().map_or(Whose::Ours, |(id, _)| Whose::Room(*id));
    if mirror().whose == whose {
        return;
    }
    crate::cache::write_soon(ROOM_CACHE, room.as_ref().map(|(id, _)| *id));
    go_to(player, whose, room.map(|(_, name)| name).unwrap_or_default());
}

fn go_to(player: Player, whose: Whose, name: String) {
    let sounds = {
        let mirror = mirror();
        mirror.is_output() && mirror.session().playing
    };
    if sounds {
        send_output(player, None);
    }
    enter(&mut mirror(), whose, name);
    let mut alone = player.alone;
    if whose != Whose::Alone {
        alone.set(None);
    }
    show(player);
    STAY.send_modify(|stay| *stay += 1);
}

/// Whether the session followed has said its first word, waited for a while:
/// what is done before then is only done here.
pub async fn joined() -> bool {
    for _ in 0..50 {
        if mirror().shared {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    false
}

/// How long the server is waited for to say what plays elsewhere.
const SAYS_WITHIN: Duration = Duration::from_secs(5);

/// The session a device playing alone left to the others, as the server has
/// it now.
pub async fn left_to_others(player: Player) -> Result<Session, ()> {
    let room = player.alone.peek().as_ref().and_then(|alone| alone.room.as_ref().map(|(id, _)| *id));
    let session = backend().session(room.map_or(Whose::Ours, Whose::Room));
    tokio::time::timeout(SAYS_WITHIN, session).await.ok().and_then(Result::ok).ok_or(())
}

/// Whether this device may play something of its own beside what is on: it is
/// another that plays, and the server keeps them apart.
pub fn may_go_alone(player: Player) -> bool {
    let another = player.output.read().zip(*player.me.read()).is_some_and(|(output, me)| output != me);
    // A room's speaker has none of its own.
    let speaks = player.room.read().as_ref().is_some_and(|room| player.me.read().is_some_and(|me| room.speakers.contains(&me)));
    *player.nights.read() && another && !speaks && player.alone.read().is_none()
}

/// Leave the night to the device that plays it, and do `ops` on this one
/// alone, in a session of its own: nothing done from then on reaches the night,
/// nor does its sound come here, until `rejoin`.
pub fn go_alone(player: Player, ops: Vec<Op>) {
    let night = player.set.peek().as_ref().map_or_else(|| "what was on".to_string(), |set| set.name.clone());
    let room = player.room.peek().as_ref().map(|room| (room.id, room.name.clone()));
    let mut alone = player.alone;
    alone.set(Some(Alone { night, room }));
    go_to(player, Whose::Alone, String::new());
    for op in ops {
        commit(player, op);
    }
}

/// Back from playing alone to the night, which other devices went on with.
pub fn rejoin(player: Player) {
    let Some(Alone { room, .. }) = player.alone.peek().clone() else { return };
    go_to(player, room.as_ref().map_or(Whose::Ours, |(id, _)| Whose::Room(*id)), room.map(|(_, name)| name).unwrap_or_default());
}

/// Take what the server pushed.
fn receive(player: Player, update: Update) {
    let mut resync = false;
    let mut resumed = None;
    let slept;
    {
        let mut mirror = mirror();
        // Playing since before the session was ever joined, from a copy on
        // this device: the sound is still this device's, by its real number.
        if mirror.me != update.you && mirror.is_output() {
            mirror.clocked.session.output = Some(update.you);
        }
        mirror.me = update.you;
        mirror.may = update.may;
        mirror.digs = update.digs;
        mirror.rehearses = update.rehearses;
        mirror.nights = update.nights;
        // A server gone back to an older one takes what is this device's alone
        // for everyone's.
        if mirror.whose == Whose::Alone && !update.nights {
            drop(mirror);
            return rejoin(player);
        }
        mirror.joining = false;
        // The queue here is not the one the server last sent, and nobody has
        // changed that one: what was done with the connection gone.
        let begun_here = match &mirror.confirmed {
            Some((at, _)) => mirror.session().queue_version != *at && update.session.queue_version == *at,
            None => !mirror.shared,
        };

        let mut session = update.session;
        // The queue first, even from a push skipped below: the next one may
        // be a splice of it.
        let confirmed = |version: u64| match &mirror.confirmed {
            Some((at, queue)) if *at == version => Some(queue.clone()),
            _ => None,
        };
        let queue = match &update.splice {
            Some(splice) => confirmed(splice.base).and_then(|mut queue| splice.apply(&mut queue).then_some(queue)),
            None if update.same_queue => confirmed(session.queue_version),
            None => Some(std::mem::take(&mut session.queue)),
        };
        match queue {
            Some(queue) => {
                mirror.confirmed = Some((session.queue_version, queue.clone()));
                session.queue = queue;
            }
            None => {
                // The stream thinks this copy has a queue it does not: an
                // update that carried it went unread, or came while a full
                // fetch was out. Only another full fetch can say which.
                resync = true;
                mirror.confirmed = None;
                session.queue = mirror.session().queue.clone();
            }
        }

        // Overtaken by the answer to a command, which it knows nothing of.
        if session.reached_by(mirror.me, *RUN).is_some_and(|number| number < mirror.answered) {
            return;
        }

        // Back after the connection was gone: this device is what is heard,
        // and says where it is rather than going where the server was.
        // Not when it is another place now: made a room's speaker, or no
        // longer one, what it played is not what plays there.
        let place = |session: &Session| session.room.as_ref().map(|room| room.id);
        let outage = std::mem::take(&mut mirror.outage);
        slept = outage && mirror.slept.is_some();
        if outage && place(mirror.session()) == place(&session) {
            resumed = mirror.clocked.snapshot().resume_of(&session, mirror.me, begun_here, session.version < mirror.seen);
        }
        if let Some(mut resume) = resumed {
            if let Op::Resume { played, .. } | Op::Restore { played, .. } = &mut resume {
                *played = mirror.past.iter().map(|(past, started)| Played { ago: started.elapsed().as_secs_f64(), ..*past }).collect();
            }
            // A server started again counts from nothing, and none of what it
            // has been asked since was heard of here.
            if session.version < mirror.seen {
                mirror.seen = 0;
            }
            let volume = mirror.session().volume.filter(|_| session.volume.is_none());
            mirror.shared = true;
            let was = mirror.place();
            let cue = session.cue;
            mirror.clocked = Clocked::new(session);
            if let Some(loaded) = mirror.loaded.as_mut().filter(|loaded| Some((loaded.cue, loaded.track)) == was) {
                loaded.cue = cue;
            }
            drop(mirror);
            // Made here before anything is shown, so the element is never
            // sent where the server had it.
            commit(player, resume);
            if let Some(level) = volume {
                commit(player, Op::Volume { level });
            }
            say_slept(player);
            if resync {
                spawn_forever(catch_up(player));
            }
            return;
        }

        // With commands still in flight this copy is ahead, and a push from
        // before them would only undo them for a moment, or for good what
        // this device did with the connection gone.
        let behind = match session.reached_by(mirror.me, *RUN) {
            Some(number) => number < mirror.said,
            // This device's alone, left from another time: nobody else is to
            // have changed it since.
            None if mirror.whose == Whose::Alone => true,
            None => session.version < mirror.session().version,
        };
        if mirror.pending > 0 && behind {
            return;
        }
        let first = !mirror.shared;
        mirror.shared = true;
        if mirror.whose == Whose::Ours && session.room.is_none() && (first || moved(mirror.session(), &session)) {
            crate::cache::write_soon(SESSION_CACHE, CachedSession::of(&session));
        }
        mirror.take(session);
        if slept && mirror.is_output() {
            mirror.clocked.session.playing = false;
        }
    }
    show(player);
    // Why it is paused is known to nobody else yet.
    if slept {
        say_slept(player);
    }
    if resync {
        spawn_forever(catch_up(player));
    }
}

/// The queue and the track as the session last had them, for the next start
/// to show while the stream is joined. Shown only, never played.
#[derive(serde::Serialize, serde::Deserialize)]
struct CachedSession {
    queue: Vec<RemoteTrack>,
    /// Absent from a cache written before there were groups.
    #[serde(default)]
    groups: Vec<Group>,
    index: usize,
    position: f64,
    /// What it was, absent from a cache written before it was said.
    #[serde(default)]
    what: Option<What>,
    #[serde(default)]
    set: Option<Playing>,
}

impl CachedSession {
    fn of(session: &Session) -> Self {
        CachedSession {
            queue: session.queue.clone(),
            groups: session.groups.clone(),
            index: session.index,
            position: session.position,
            what: session.what.clone(),
            set: session.set.clone(),
        }
    }

    /// As it is shown before the server has answered: a set that was playing
    /// may be over since, and is only named.
    fn unsure(mut self) -> Self {
        if let Some(set) = self.set.take_if(|set| !set.ended) {
            self.what = Some(What::new(Kind::List, set.name));
        }
        self
    }
}

const SESSION_CACHE: &str = "session.json";

/// Whether the session moved to another queue, grouping, track or set, which is
/// all the cache keeps: a position report every few seconds is not worth a
/// write.
fn moved(before: &Session, after: &Session) -> bool {
    before.queue_version != after.queue_version || before.index != after.index || before.groups != after.groups || before.set != after.set
}

/// Fetch the whole session, after a refusal or a push that could not be
/// placed.
async fn catch_up(player: Player) {
    let (whose, stay, seen) = {
        let mirror = mirror();
        (mirror.whose, mirror.stay, mirror.seen)
    };
    match backend().session(whose).await {
        // Asked of a place left meanwhile.
        _ if mirror().stay != stay => {}
        // One pushed meanwhile was taken, which is no older.
        _ if mirror().seen != seen => {}
        Ok(session) => {
            let (you, may, digs, rehearses, nights) = {
                let mirror = mirror();
                (mirror.me, mirror.may, mirror.digs, mirror.rehearses, mirror.nights)
            };
            receive(
                player,
                Update {
                    you,
                    same_queue: false,
                    splice: None,
                    may,
                    digs,
                    rehearses,
                    nights,
                    session,
                },
            );
        }
        // Nobody asked for it, and the stream brings it all once it is back.
        Err(err) => eprintln!("the session is not fetched: {err:#}"),
    }
}

fn set_if_changed<T: PartialEq + 'static>(mut signal: Signal<T>, value: T) {
    if *signal.peek() != value {
        signal.set(value);
    }
}

/// Bring the signals, and the audio element, into line with the mirror.
fn show(mut player: Player) {
    let (session, position, me, shared, volume, may, digs, rehearses, nights) = {
        let mut mirror = mirror();
        if mirror.session().playing || mirror.is_remote() {
            mirror.slept = None;
        }
        mirror.settle();
        mirror.tally(false);
        let volume = if mirror.is_remote() {
            mirror.session().volume.filter(|_| !mirror.volume_refused)
        } else {
            mirror.local
        };
        (
            mirror.session().clone(),
            mirror.clocked.position(),
            mirror.me,
            mirror.shared || mirror.joining,
            volume,
            mirror.may,
            mirror.digs,
            mirror.rehearses,
            mirror.nights,
        )
    };

    set_if_changed(player.queue, session.queue.clone());
    set_if_changed(player.groups, session.groups.clone());
    set_if_changed(player.endless, session.endless);
    set_if_changed(player.mixed, session.mixed);
    set_if_changed(player.cut, session.cut);
    set_if_changed(player.auto, session.auto);
    set_if_changed(player.steer, session.steer);
    if player.set.peek().as_ref().and_then(|set| set.closing) != session.set.as_ref().and_then(|set| set.closing) {
        RENDER_ASK.notify_one();
    }
    set_if_changed(player.set, session.set.clone());
    set_if_changed(player.mixing, session.mixing.clone());
    set_if_changed(player.cuts, session.cuts.clone());
    set_if_changed(player.picks, session.picks.clone());
    set_if_changed(player.pins, session.pins.clone());
    set_if_changed(player.crate_tracks, session.crate_tracks.clone());
    set_if_changed(player.plan_until, session.plan_until);
    set_if_changed(player.cut_why, session.cut_why.clone());
    set_if_changed(player.unfit, session.unfit.clone());
    set_if_changed(player.laid, (session.queue_version, session.laid_for));
    set_if_changed(player.undo, session.undo_top.clone());
    set_if_changed(player.undone, session.undone.clone().map(|said| (session.undone_at, said)));
    set_if_changed(player.what, session.what.clone());
    set_if_changed(player.next, session.next.clone());
    set_if_changed(player.parts, session.parts.clone());
    set_if_changed(player.back_to, session.back_to.clone());
    set_if_changed(player.digs, digs);
    set_if_changed(player.rehearsal, session.rehearsal.clone());
    set_if_changed(player.rehearses, rehearses);
    set_if_changed(player.nights, nights);
    set_if_changed(player.index, session.index);
    set_if_changed(player.playing, session.playing);
    set_if_changed(player.output, session.output);
    set_if_changed(player.devices, session.devices.clone());
    set_if_changed(player.me, shared.then_some(me));
    set_if_changed(player.volume, volume);
    set_if_changed(player.room, session.room.clone());
    set_if_changed(player.may, may);
    // The server may have let go of this device meanwhile, or be older than
    // the word.
    let slept = mirror().slept.map(|since| Trouble::Slept { since });
    set_if_changed(player.trouble, slept.or(session.trouble.clone()));
    set_if_changed(player.away, session.out_of_reach(me, nights));
    set_if_changed(player.away_since, session.away_since.filter(|_| session.is_night()));

    let current = session.current().map(|track| track.id);
    // Of the one before, on the output, until the element says better.
    let another = std::mem::replace(&mut mirror().shown, current) != current;
    if session.output != Some(me) || another || at_its_end(&session) {
        player.position.set((position, 0.0));
    }
    follow(player);
    follow_volume(player);
    #[cfg(target_os = "android")]
    announce();
}

/// Whether the night ended with its track, which is back at its start: what the
/// element says last is still of where it stopped.
fn at_its_end(session: &Session) -> bool {
    !session.playing && session.position == 0.0 && session.set.as_ref().is_some_and(|set| set.ended)
}

// ------------------------------------------------------------- the output

/// Point the audio element at whatever the session says, when this device is
/// the output, and silence it when it is not.
///
/// A row that plays from its mix's stream, see `Session::mixed`, has the
/// element hold the stream rather than the track. When the stream crosses
/// from one track into the next, the output ends the one it leaves, see
/// `heard_in_stream`, and the session moves on to the next row as at the end
/// of any track; here that row is found in the stream already, at the place
/// the session wants it, and the element is left alone. That is all there
/// is to a mix playing on without a gap: nothing reloads or seeks the
/// element while the session follows the stream. A jump or a seek puts the
/// session somewhere the stream is not, and only then is it seeked.
///
/// The streams are a mix segment's and, while the queue is mixed, the runs
/// the server mixed, see `Session::streamed`, each named by its first track,
/// so a run that carries a mix segment's plan on is the same stream to the
/// element, handed over to as an edit is. Where the queue goes from one
/// source to another, a run's end into a plain track say, the next one is
/// set up ahead in a second element, see `queue_next`, and taken over at
/// the end of this one without a gap.
fn follow(player: Player) {
    let mut mirror = mirror();
    let current = mirror.session().current().cloned();
    let output = mirror.is_output();
    let index = mirror.session().index;
    let mix = mirror.session().streamed(index).map(|streamed| streamed.anchor());

    let Some(track) = current.clone().filter(|_| output) else {
        let stopped = mirror.loaded.is_some();
        mirror.let_go();
        mirror.queued = None;
        mirror.taken = None;
        mirror.standing_in = None;
        drop(mirror);
        if stopped {
            transport("stellyHush");
            announce();
        }
        // A track in a mix's stream has no URL of its own to sign.
        // Nor is a room's ever played here.
        if let Some(track) = current.filter(|_| mix.is_none() && player.room.peek().is_none()) {
            presign(player, &track);
        }
        return;
    };

    let cue = mirror.session().cue;
    let goes_on = mirror.loaded.is_none_or(|loaded| loaded.cue == cue) || mirror.loading.is_some() || mirror.goes_on();
    match mirror.loaded {
        // The stream the element holds goes on: into the next track of the
        // mix in plan order, or for the track it was already playing, which
        // keeps its stream to the end of its part even when the queue around
        // it has been edited meanwhile, since playing it afresh as a plain
        // track would cut it off and start it again. A track playing itself
        // in place of the stream, see `stand_in`, goes on only as itself.
        Some(loaded)
            if goes_on && loaded.mix.is_some_and(|anchor| {
                let same = if mirror.standing_in.is_some() { loaded.track == track.id } else { mix == Some(anchor) || loaded.track == track.id };
                same && held_place(&mirror, 0.0).is_some()
            }) =>
        {
            // Still loading, it is given the latest place, or sent there
            // once it has started.
            if mirror.loading.is_none() && (loaded.cue != cue || loaded.track != track.id) {
                mirror.loaded = Some(Loaded { cue, track: track.id, ..loaded });
                let wanted = held_place(&mirror, mirror.clocked.position());
                if let Some(wanted) = wanted.filter(|wanted| (wanted - mirror.streamed).abs() > NEAR) {
                    let mark = mirror.remark();
                    mirror.streamed = wanted;
                    let time = element_time(&mirror, wanted);
                    document::eval(&format!("window.stellySeekTo && window.stellySeekTo({time}, {mark});"));
                }
                if loaded.track != track.id {
                    describe_now(&track);
                }
            }
        }
        Some(loaded) if loaded.mix.is_none() && mix.is_none() && loaded.track == track.id => {
            // Heard whole from now on, or by a part.
            let (_, until) = played_part(&mirror, track.id);
            if mirror.loading.is_none() && until != mirror.until {
                mirror.until = until;
                document::eval(&format!("window.stellyEndsAt && window.stellyEndsAt({until});"));
            }
            if mirror.loading.is_none() && loaded.cue != cue {
                mirror.loaded = Some(Loaded { cue, ..loaded });
                let position = mirror.clocked.position();
                let position = mirror.shifted(position, until);
                document::eval(&format!(
                    "window.stellySeekTo && window.stellySeekTo({position});"
                ));
            }
        }
        // The second element took over at the end of the last one, already
        // playing what the session went on to: it is the element now.
        _ if mirror.taken.as_ref().is_some_and(|taken| taken.track == track.id && taken.mix == mix) => {
            let taken = mirror.taken.take().expect("just looked at");
            mirror.loaded = Some(Loaded { cue, track: track.id, mix });
            mirror.held = taken.held;
            mirror.begins = 0.0;
            mirror.mark = taken.mark;
            mirror.streamed = taken.start;
            mirror.until = if mix.is_none() { played_part(&mirror, track.id).1 } else { 0.0 };
            mirror.shift = 0.0;
            mirror.loading = None;
            mirror.standing_in = None;
            describe_now(&track);
        }
        _ => {
            crate::timings::start("play");
            let leaves = mirror.loaded.is_some_and(|loaded| loaded.track != track.id);
            mirror.taken = None;
            mirror.standing_in = None;
            mirror.playing_out = None;
            mirror.rendering = false;
            mirror.loaded = Some(Loaded { cue, track: track.id, mix });
            // The render the session has for the stream now, which the
            // element is about to hold.
            mirror.handed_from = None;
            mirror.held = mix.and_then(|anchor| mirror.session().render_for(anchor).cloned());
            // What the element says until it has the new source is about
            // the old one, and must not be read as a place in this stream.
            mirror.remark();
            mirror.tickets += 1;
            let ticket = mirror.tickets;
            mirror.loading = Some(ticket);
            mirror.sounding = false;
            drop(mirror);
            if leaves {
                transport("stellyLeave");
            }
            spawn_forever(start(player, ticket));
            return;
        }
    }

    if mirror.loading.is_none() {
        let playing = mirror.session().playing;
        if playing && !mirror.sounding {
            crate::timings::begin("play");
            transport("stellyResume");
        } else if !playing && mirror.sounding {
            transport("stellyPause");
        }
        // Once this one has started, so the two requests do not race. A
        // next track in a stream has no URL of its own to sign.
        let next = upcoming(mirror.session()).filter(|_| mirror.session().streamed(index + 1).is_none()).cloned();
        let queued = queue_next(&mut mirror);
        drop(mirror);
        presign_next(player, &track, next.as_ref());
        if let Some((queued, track)) = queued {
            spawn_forever(set_up_next(player, queued, track));
        }
    }
}

/// What the element goes on to from the current row while the queue is
/// mixed, when that is another source than the one it holds: a plain track,
/// or another stream, from the start of the next row's part of it. The row
/// after, still in the stream the element holds, is nothing to set up: the
/// stream goes on into it. With the queue not mixed, or nothing after, or
/// the same as already set up, nothing.
fn next_source(session: &Session, loaded: Loaded) -> Option<Queued> {
    // Mixed, or a dig, whose parts follow each other, or a rehearsal, whose
    // cuts are to be heard as such.
    if !session.mixed && session.part_at(session.index + 1).is_none() && session.rehearsal.is_none() {
        return None;
    }
    // Nothing comes after the one the night ends with.
    if session.set.as_ref().is_some_and(|set| !set.ended && set.closing == session.current().map(|track| track.id)) {
        return None;
    }
    let next = session.queue.get(session.index + 1)?;
    let streamed = session.streamed(session.index + 1);
    let mix = streamed.as_ref().map(|streamed| streamed.anchor());
    if mix.is_some() && mix == loaded.mix {
        return None;
    }
    Some(Queued {
        after: (loaded.cue, loaded.track),
        track: next.id,
        mix,
        held: streamed.as_ref().map(|streamed| streamed.render.clone()),
        start: streamed.map_or(0.0, |streamed| streamed.start),
        mark: 0,
    })
}

/// Set up what the element goes on to, see `next_source`, when it is not
/// set up already: the new one, and the track it is, for `set_up_next` to
/// find the URL of. Whatever was set up before and is no longer wanted is
/// let go.
fn queue_next(mirror: &mut Mirror) -> Option<(Queued, RemoteTrack)> {
    let wanted = mirror.loaded.and_then(|loaded| next_source(mirror.session(), loaded));
    // Another render of the same run is another source: the one before may no
    // longer be there when it is gone on to.
    let key = |queued: &Queued| queued.held.as_ref().map(|held| held.key.clone());
    let same = |a: &Queued, b: &Queued| a.after == b.after && a.track == b.track && a.mix == b.mix && key(a) == key(b);
    match (&mirror.queued, wanted) {
        (Some(queued), Some(wanted)) if same(queued, &wanted) => None,
        (_, Some(mut wanted)) => {
            wanted.mark = mirror.fresh_mark();
            mirror.queued = Some(wanted.clone());
            let track = mirror.session().queue.get(mirror.session().index + 1)?.clone();
            Some((wanted, track))
        }
        (Some(_), None) => {
            mirror.queued = None;
            document::eval("window.stellyQueueNext && window.stellyQueueNext(null);");
            None
        }
        (None, None) => None,
    }
}

/// Find the URL of what the element goes on to, and hand it to player.js to
/// fetch ahead of the end, unless something else has been set up since.
async fn set_up_next(player: Player, queued: Queued, track: RemoteTrack) {
    let url = match &queued.held {
        Some(mix) => match render_of(mix, None).await {
            // Set up again, by where that one has the track.
            Ok(render) if render.key != mix.key => {
                take_render(&mut mirror(), mix, &render);
                return show(player);
            }
            render => render.map(|render| source(&render)),
        },
        None if track.streamable && !track.artist_id.is_some_and(is_hidden) => stream_url(track.id, *player.quality.peek()).await,
        None => return,
    };
    let Ok(url) = url else { return };
    let (starts, until, exact) = {
        let mirror = mirror();
        if mirror.queued.as_ref().is_none_or(|now| now.mark != queued.mark) {
            return;
        }
        let (starts, until) = if queued.held.is_none() { played_part(&mirror, track.id) } else { (queued.start, 0.0) };
        (starts, until, mirror.session().parts.iter().any(|part| part.track == track.id))
    };
    document::eval(&format!(
        "window.stellyQueueNext && window.stellyQueueNext({}, {starts}, {}, {until}, {exact});",
        serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
        queued.mark,
    ));
}

/// Where in the stream the element holds the current track is at
/// `position` seconds into it, when it has a part of that stream.
fn held_place(mirror: &Mirror, position: f64) -> Option<f64> {
    let (_, (start, end)) = mirror.held.as_ref()?.span_of(mirror.session().current()?.id)?;
    Some(start + position.clamp(0.0, end - start))
}

/// Where in the stream named `anchor` the current track is at `position`
/// seconds into it, when it has a part of that stream.
fn stream_place(session: &Session, anchor: i64, position: f64) -> Option<f64> {
    let (_, (start, end)) = session.render_for(anchor)?.span_of(session.current()?.id)?;
    Some(start + position.clamp(0.0, end - start))
}

/// The track that plays when the current one ends, `Op::Ended`'s pick.
fn upcoming(session: &Session) -> Option<&RemoteTrack> {
    session.queue.get(session.index + 1)
}

/// Where a track played on its own starts and ends, 0 for its own start and
/// end: while a set or a mixed queue plays, with its music, the tracks either
/// side being cut into each other. An album plays as it is, a dig by the part
/// of each.
fn played_part(mirror: &Mirror, track: i64) -> (f64, f64) {
    let session = mirror.session();
    if let Some(part) = session.parts.iter().find(|part| part.track == track) {
        return (part.from, part.until);
    }
    let cut = session.mixed || session.rehearsal.is_some() || session.set.as_ref().is_some_and(|set| !set.ended);
    signed().heard.get(&track).copied().filter(|_| cut).unwrap_or_default()
}

/// How long the file of a part may take before the clock that runs meanwhile
/// is taken for a place someone went to, seconds.
const FROM_ITS_START: f64 = 8.0;

/// The row the element is being given by the load `ticket`, as the session
/// had it when it was looked at.
struct Row {
    ticket: u64,
    cue: u64,
    queue_version: u64,
    index: usize,
    track: RemoteTrack,
    /// Second of the track the session was at.
    position: f64,
    /// It plays from its mix's stream.
    mixed: bool,
}

impl Row {
    /// The one to give now. None once the load is no longer the one under
    /// way.
    fn now(mirror: &Mirror, ticket: u64) -> Option<Row> {
        let session = mirror.session();
        let loaded = mirror.loaded.filter(|_| mirror.loading == Some(ticket))?;
        Some(Row {
            ticket,
            cue: session.cue,
            queue_version: session.queue_version,
            index: session.index,
            track: session.current()?.clone(),
            position: mirror.clocked.position(),
            mixed: loaded.mix.is_some(),
        })
    }

    /// Whether the session is still there with the same queue, and this load
    /// under way.
    fn is_now(&self, mirror: &Mirror) -> bool {
        let same = mirror.session().queue_version == self.queue_version && mirror.place() == Some((self.cue, self.track.id));
        mirror.loading == Some(self.ticket) && same
    }

    /// Note that the element is given it. False when it is not to be, the
    /// session having gone elsewhere meanwhile.
    fn give(&self, mirror: &mut Mirror) -> bool {
        let now = self.is_now(mirror);
        if let Some(loaded) = mirror.loaded.as_mut().filter(|_| now) {
            (loaded.cue, loaded.track) = (self.cue, self.track.id);
        }
        now
    }
}

/// Hand the audio element the row's track, starting from wherever the session
/// is by the time its URL is signed. An error when it can't, and nothing done
/// when the session has moved on, see `trouble::start`.
async fn load(mut player: Player, row: &Row) -> Result<(), Fault> {
    let track = &row.track;
    // A queue built before a block still holds the hidden artist's tracks.
    if track.artist_id.is_some_and(is_hidden) {
        mirror().let_go();
        player.status.set(Some(format!("skipped {}", track.artist)));
        commit(player, Op::Ended { index: row.index });
        return Ok(());
    }
    if !track.streamable {
        return Err(Fault::Refused(format!("“{}” is not streamable here", track.title)));
    }

    player.status.set(Some(format!("loading {}…", track.title)));
    player.position.set((row.position, track.duration.unwrap_or(0) as f64));
    let quality = *player.quality.peek();

    let presigned = crate::timings::enabled() && signed().fresh((track.id, quality)).is_some();
    let url = stream_url(track.id, quality).await?;
    crate::timings::span("play-url", "play", if presigned { "presigned" } else { "signed" });

    // The session may have moved on while the URL was being signed.
    let (start, autoplay) = {
        let mut mirror = mirror();
        if !row.give(&mut mirror) {
            return Ok(());
        }
        (mirror.clocked.position(), mirror.session().playing)
    };
    let (starts, until, part, rehearsed) = {
        let mut mirror = mirror();
        let (starts, until) = played_part(&mirror, track.id);
        mirror.until = until;
        (starts, until, mirror.session().part_at(row.index).is_some(), mirror.session().rehearsal.clone())
    };
    // Rehearsed, it is heard from where it was asked for.
    let start = if rehearsed.is_some() { row.position } else { start };
    // A part is heard from its start, however long its file took to come, and
    // again when it was over by then: never past its end.
    let within = start - starts >= FROM_ITS_START && start < until - NEAR;
    let start = if part && !within { starts } else { start };
    let exact = part || rehearsed.is_some();
    let start = {
        let mut mirror = mirror();
        if rehearsed.is_some() {
            mirror.stands_at(start);
        }
        mirror.shifted(start, until)
    };
    if !autoplay {
        // Cued paused, as at startup: the next press of play is its own span.
        crate::timings::end("play-cued", "play", "");
    }

    player.status.set(None);
    // The signed URL is short-lived and this is the app's own webview, so
    // there is nothing to proxy it away from.
    document::eval(&format!(
        "window.stellyPlayUrl && window.stellyPlayUrl({}, {start}, {autoplay}, {}, undefined, {starts}, {until}, {exact});",
        serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
        row.ticket,
    ));
    describe_now(track);
    Ok(())
}

/// Hand the audio element the stream of the mix the row is in, at the row's
/// place in it and as far into that as the session is by then. An error when
/// it can't, as `load`: a render that fails is not one, while the track can
/// play itself.
async fn load_mix(mut player: Player, row: &Row) -> Result<(), Fault> {
    let mix = {
        let mirror = mirror();
        player.position.set((row.position, mirror.session().length(row.index).unwrap_or(0.0)));
        mirror.held.clone()
    };
    let Some(mix) = mix else {
        return Err(Fault::Unsure("the mix is no longer in the queue".into()));
    };
    player.status.set(Some("loading the mix…".into()));

    // Asked where the listener is to be, so the server renders there first
    // when it has not yet, and says how far it has from there.
    let (place, rehearsed) = {
        let mirror = mirror();
        let rehearsed = mirror.session().rehearsal.clone();
        let position = if rehearsed.is_some() { row.position } else { mirror.clocked.position() };
        (held_place(&mirror, position), rehearsed)
    };
    let broken = {
        let mut mirror = mirror();
        if trouble::keeps_failing(&mirror) {
            mirror.damaged = Some((row.track.id, mix.key.clone()));
        }
        mirror.is_damaged(&mix.key)
    };
    let render = match render_of(&mix, place).await {
        Ok(render) => as_read(render).await,
        // With no server the track itself plays only when it is held here.
        Err(err) => return if stand_in(player, row, &mix, false).await? { Ok(()) } else { Err(err.into()) },
    };
    let mix = {
        let mut mirror = mirror();
        mirror.reaches(&render);
        let mix = take_render(&mut mirror, &mix, &render);
        if row.is_now(&mirror) {
            mirror.held = Some(mix.clone());
        }
        mix
    };
    seen_render(player, &render, None);
    let url = source(&render);
    // The track by itself in its place would cut where the mix does not: a
    // transition is waited for instead.
    let needs = place.map(|at| mirror().needs(at)).filter(|_| rehearsed.as_ref().is_some_and(|rehearsal| rehearsal.only));
    if !broken && render.failed.is_none() && !render.done && needs.is_some_and(|needs| render.rendered < needs.min(render.seconds)) {
        return Err(Fault::Rendering);
    }
    // Not rendered there yet, or never to be: the track itself plays.
    let unready = place.is_some_and(|at| waits_for(&render, at));
    if (unready || broken || render.failed.is_some()) && stand_in(player, row, &mix, broken || render.failed.is_some()).await? {
        return Ok(());
    }
    if broken {
        return Err(Fault::Broken);
    }

    let (start, autoplay, mark) = {
        let mut mirror = mirror();
        if !row.give(&mut mirror) {
            return Ok(());
        }
        if rehearsed.is_some() {
            mirror.stands_at(row.position);
        }
        let position = mirror.clocked.position();
        let Some(start) = held_place(&mirror, position) else {
            return Err(Fault::Unsure("the track is no longer in the mix".into()));
        };
        let mark = mirror.remark();
        mirror.streamed = start;
        mirror.begins = if mirror.cuts(&url, &render, start) { start } else { 0.0 };
        (start - mirror.begins, mirror.session().playing, mark)
    };
    let url = match mirror().begins {
        0.0 => url,
        begins => format!("{url}?at={begins:.3}"),
    };
    if !autoplay {
        crate::timings::end("play-cued", "play", "");
    }

    player.status.set(None);
    document::eval(&format!(
        "window.stellyPlayUrl && window.stellyPlayUrl({}, {start}, {autoplay}, {}, {mark}, undefined, undefined, {});",
        serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
        row.ticket,
        rehearsed.is_some(),
    ));
    describe_now(&row.track);
    Ok(())
}

/// `render` as far as the element can play it. WebKitGTK gets to a place in a
/// stream by reading all there is before it, so on a computer what counts is
/// what is there from the top without a gap, not from where the listener is:
/// sent past a part that is missing, it waits there without a sound. Not of a
/// rehearsal, which is given its stream from the place on, see
/// `Mirror::begins`.
async fn as_read(render: MixRender) -> MixRender {
    if cfg!(target_os = "android") || render.done || render.failed.is_some() || is_here(&render.key) || mirror().rehearsing() {
        return render;
    }
    let top = backend().mix_render_status(&render.key, None).await;
    let rendered = top.ok().flatten().map_or(0.0, |top| top.rendered);
    MixRender { rendered, ..render }
}

/// The player's word while the track plays itself in place of a stream not
/// rendered there yet, see `stand_in`.
const MIXING_IN: &str = "mixing in…";

/// The element playing the current row's track itself, from the provider,
/// while the stream the row is part of is not rendered there yet: its time
/// is the track's own, which the cue maps to the stream's.
#[derive(Clone, Copy, Debug, PartialEq)]
struct StandIn {
    /// The stream's second at the track's own second `x` is
    /// `own.0 + x * own.1`, see `MixCue::own`.
    own: (f64, f64),
    /// The mark the stream's element is to carry once it has taken over.
    mark: Option<u64>,
    /// It never will, as things stand: the render failed.
    failed: bool,
}

/// The stream's second at the element's `time`: the same, unless the
/// element plays the track itself in its place.
fn stream_time(mirror: &Mirror, time: f64) -> f64 {
    match mirror.standing_in {
        Some(StandIn { own: (offset, rate), .. }) => offset + time * rate,
        None => mirror.begins + time,
    }
}

/// The element's time at the stream's second `at`, see `stream_time`.
fn element_time(mirror: &Mirror, at: f64) -> f64 {
    match mirror.standing_in {
        Some(StandIn { own: (offset, rate), .. }) if rate > 0.0 => ((at - offset) / rate).max(0.0),
        _ => (at - mirror.begins).max(0.0),
    }
}

/// Play the row's track itself where the session is in it, in place of the stream
/// of `mix` that is not rendered there yet, so nothing waits on the render:
/// the server renders there first, and the element is handed over to the
/// stream once it has, see `stand_down`. False when it cannot: a server that
/// does not say where a track lies along the stream, or a track that does
/// not stream here; an error when its file is not to be had.
async fn stand_in(mut player: Player, row: &Row, mix: &MixSegment, failed: bool) -> Result<bool, Fault> {
    let track = &row.track;
    let Some(own) = mix.cues.iter().find(|cue| cue.track_id == track.id).and_then(|cue| cue.own) else { return Ok(false) };
    if !track.streamable || track.artist_id.is_some_and(is_hidden) {
        return Ok(false);
    }
    let url = stream_url(track.id, *player.quality.peek()).await?;
    let (start, autoplay, mark) = {
        let mut mirror = mirror();
        if !row.give(&mut mirror) {
            return Ok(true);
        }
        if mirror.rehearsing() {
            mirror.stands_at(row.position);
        }
        let Some(at) = held_place(&mirror, mirror.clocked.position()) else { return Ok(false) };
        mirror.standing_in = Some(StandIn { own, mark: None, failed });
        let start = element_time(&mirror, at);
        let mark = mirror.remark();
        mirror.streamed = at;
        (start, mirror.session().playing, mark)
    };
    if !autoplay {
        crate::timings::end("play-cued", "play", "");
    }
    let comes = !mirror().is_damaged(&mix.key);
    // Of a rehearsal, the bar's own line says so.
    player.status.set((comes && !failed && player.rehearsal.peek().is_none()).then(|| MIXING_IN.into()));
    document::eval(&format!(
        "window.stellyPlayUrl && window.stellyPlayUrl({}, {start}, {autoplay}, {}, {mark}, undefined, undefined, {});",
        serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
        row.ticket,
        player.rehearsal.peek().is_some(),
    ));
    describe_now(track);
    Ok(true)
}

/// The track the night ends after plays itself from here to its own end, in
/// place of the stream, which mixes the next one in: handed over to as a
/// stream is, see `hand_over`. Tried again at the next look while it can't be;
/// never there, the stream is left where the next one takes over from it.
async fn play_out(player: Player) {
    // Playing itself already, it goes on so: no stream is on its way.
    if mirror().closes() {
        clear_mixing_in(player);
    }
    let ready = |mirror: &Mirror| {
        let settled = mirror.is_output() && mirror.loading.is_none() && mirror.sounding && mirror.standing_in.is_none() && mirror.handed_from.is_none() && mirror.playing_out.is_none();
        settled && mirror.closes() && mirror.loaded.is_some_and(|loaded| loaded.mix.is_some())
    };
    let Some(track) = ({
        let mirror = mirror();
        mirror.session().current().cloned().filter(|track| ready(&mirror) && track.streamable)
    }) else {
        return;
    };
    let Ok(url) = stream_url(track.id, *player.quality.peek()).await else { return };
    let handing = {
        let mut mirror = mirror();
        let own = mirror.held.as_ref().and_then(|held| held.cues.iter().find(|cue| cue.track_id == track.id)?.own);
        let Some((offset, rate)) = own.filter(|(_, rate)| *rate > 0.0 && ready(&mirror) && mirror.session().current() == Some(&track)) else { return };
        let mark = mirror.fresh_mark();
        mirror.playing_out = Some(StandIn { own: (offset, rate), mark: Some(mark), failed: false });
        // The element's time as the track's own.
        let until = track.duration.map_or(f64::MAX, |seconds| seconds as f64) - HANDOVER_DEADLINE;
        (until, (mirror.begins - offset) / rate, 1.0 / rate, mark)
    };
    let (until, offset, rate, mark) = handing;
    document::eval(&format!(
        "window.stellyHandOver && window.stellyHandOver({}, {until}, {offset}, {rate}, {mark}, false);",
        serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
    ));
}

/// Hand the element over from the track playing itself to `render`'s
/// stream, once that is rendered far enough past where it is, as a mix
/// edited is handed over: a second element starts the stream a little
/// ahead, at the moment the track will be at, and takes over when the track
/// gets there. Not quite seamless, the track itself being at its own tempo
/// and level and the stream at the mix's, but without a gap. The stream
/// carries a new mark from then on, which says it has taken over.
fn stand_down(player: Player, render: &MixRender) {
    let url = source(render);
    let handing = {
        let mut mirror = mirror();
        let Some(stand_in) = mirror.standing_in.filter(|stand_in| stand_in.mark.is_none()) else { return };
        let Some(anchor) = mirror.loaded.and_then(|loaded| loaded.mix).filter(|_| mirror.is_output() && mirror.loading.is_none()) else {
            return;
        };
        // The stream as the session has it now, which may have been carried
        // on since the track started playing itself: nothing of the old one
        // is heard, so it is taken as it is.
        let Some(wanted) = mirror.session().render_for(anchor).filter(|wanted| wanted.key == render.key).cloned() else {
            return;
        };
        if mirror.is_damaged(&render.key) {
            return;
        }
        if render.failed.is_some() || !(render.done || render.rendered >= mirror.streamed + HANDOVER_AHEAD) {
            return;
        }
        mirror.reaches(render);
        mirror.held = Some(wanted);
        let Some((_, (_, end))) = mirror.held.as_ref().zip(mirror.session().current()).and_then(|(held, track)| held.span_of(track.id)) else {
            return;
        };
        let mark = mirror.fresh_mark();
        mirror.standing_in = Some(StandIn { mark: Some(mark), ..stand_in });
        let cut = mirror.cuts(&url, render, mirror.streamed);
        (mirror.session().playing && mirror.sounding).then_some((end - HANDOVER_DEADLINE, stand_in.own, mark, cut))
    };
    match handing {
        Some((until, (offset, rate), mark, cut)) => {
            document::eval(&format!(
                "window.stellyHandOver && window.stellyHandOver({}, {until}, {offset}, {rate}, {mark}, {cut});",
                serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
            ));
        }
        // Paused: sent to the stream itself, which nobody hears.
        None => {
            clear_mixing_in(player);
            reload_stream(player);
        }
    }
}

/// The stream has taken over from the track playing itself, see
/// `stand_down`.
fn stood_down(player: Player, mark: u64, begins: f64) {
    let mut mirror = mirror();
    if let Some(out) = mirror.playing_out.take_if(|out| out.mark == Some(mark)) {
        mirror.standing_in = Some(StandIn { mark: None, ..out });
        mirror.begins = 0.0;
        mirror.mark = mark;
        return;
    }
    if mirror.standing_in.is_some_and(|stand_in| stand_in.mark == Some(mark)) {
        mirror.standing_in = None;
        mirror.begins = begins;
        mirror.mark = mark;
        let rehearsing = mirror.rehearsing();
        drop(mirror);
        clear_mixing_in(player);
        if rehearsing {
            // The others were told it plays unmixed.
            report_position(player);
        }
    }
}

fn clear_mixing_in(mut player: Player) {
    if player.status.peek().as_deref() == Some(MIXING_IN) {
        player.status.set(None);
    }
}

/// Whether the render `key` is a file of this device.
fn is_here(key: &str) -> bool {
    crate::offline::url(&crate::offline::What::Mix(key.to_string())).is_some()
}

/// Where the element plays `render` from: the copy on this device when it is
/// kept, else the server's stream.
fn source(render: &MixRender) -> String {
    crate::offline::url(&crate::offline::What::Mix(render.key.clone())).unwrap_or_else(|| format!("{}{}", backend().base(), render.stream))
}

/// A render as the server has it now: the one it renders or has rendered,
/// or else, the render having been thrown away or having failed, a new one,
/// asked for from the plan the segment keeps. Asked with `at`, where in the
/// stream the listener is, the server renders there first and says how far
/// it has from there.
async fn render_of(mix: &MixSegment, at: Option<f64>) -> anyhow::Result<MixRender> {
    // On this device: played from here, whether or not there is a server.
    if let Some(render) = crate::offline::render(&mix.key) {
        return Ok(render);
    }
    match backend().mix_render_status(&mix.key, at).await? {
        Some(render) if render.failed.is_none() => Ok(render),
        _ => {
            let plan = crate::api::MixPlan { tracks: mix.tracks(), ways: mix.ways.clone(), ..Default::default() };
            // Only what is rehearsed is begun elsewhere than at its top.
            let at = at.filter(|_| mirror().rehearsing());
            backend().mix_render_at(&plan, at).await
        }
    }
}

/// `mix` as `render_of` has it now: itself, or when the server had thrown it
/// away and what it makes of the plan has changed since, another render, whose
/// tracks may lie elsewhere. The session takes that in its place, here only,
/// see `Mirror::settle`.
fn take_render(mirror: &mut Mirror, mix: &MixSegment, render: &MixRender) -> MixSegment {
    if render.key == mix.key {
        return mix.clone();
    }
    let made = MixSegment { key: render.key.clone(), stream: render.stream.clone(), seconds: render.seconds, cues: render.tracks.clone(), ..mix.clone() };
    mirror.renewed.remove(&made.key);
    mirror.renewed.insert(mix.key.clone(), made.clone());
    mirror.settle();
    made
}

/// What the OS shows as "now playing", see `stellySetMetadata`'s doc comment
/// in player.js for why this is the same fix as the hardware/mouse
/// previous-next buttons. Said again at each track of a mix, which the
/// element sees as one long file.
fn describe_now(track: &RemoteTrack) {
    document::eval(&format!(
        "window.stellySetMetadata && window.stellySetMetadata({}, {}, {}, {});",
        serde_json::to_string(&track.title).unwrap_or_else(|_| "''".into()),
        serde_json::to_string(&track.artist).unwrap_or_else(|_| "''".into()),
        serde_json::to_string(&track.album).unwrap_or_else(|_| "''".into()),
        serde_json::to_string(&track.image).unwrap_or_else(|_| "null".into()),
    ));
}

/// What the element's time in a mix's stream means for the session: how far
/// into the current track that is, and how long the track's part is. Past
/// its end, the stream has handed over to the next track, and the current
/// one is ended for the session to move on, as at the end of any track. A
/// report from before the element was last sent somewhere is left out.
fn heard_in_stream(player: Player, at: f64, mark: Option<u64>) -> Option<(f64, f64)> {
    let place = || {
        let mut mirror = mirror();
        mirror.loaded.and_then(|loaded| loaded.mix)?;
        if mark != Some(mirror.mark) {
            return None;
        }
        // The track's own time while it plays itself in the stream's place.
        let at = stream_time(&mirror, at);
        mirror.streamed = at;
        let track = mirror.session().current()?.id;
        let mut placed = mirror.held.as_ref()?.place(track, at)?;
        // By itself, to its own end, which the element says.
        if placed.past && mirror.closes() && mirror.standing_in.is_some() {
            let (_, (start, _)) = mirror.held.as_ref()?.span_of(track)?;
            placed = crate::session::InMix { position: at - start, length: mirror.session().closing_length()?, past: false };
        }
        mirror.heard = placed.position;
        Some((placed, mirror.session().index))
    };
    let (placed, index) = place()?;
    if handover_overdue(&mirror()) {
        reload_stream(player);
        return None;
    }
    if !placed.past {
        return Some((placed.position, placed.length));
    }
    commit(player, Op::Ended { index });
    // Placed again in the track the session went on to, which is where the
    // stream is, so what is reported next is about that one.
    place().map(|(placed, _)| (placed.position, placed.length))
}

/// The element has started what it was given with `ticket`, or has settled
/// on not starting. Either way the swap is over and its events mean what they
/// say again.
fn loaded(player: Player, ticket: Option<u64>) {
    let rehearsing = {
        let mut mirror = mirror();
        if mirror.loading.is_none() || mirror.loading != ticket {
            return;
        }
        mirror.loading = None;
        mirror.rehearsing()
    };
    follow(player);
    if rehearsing {
        // Where it really is, and how: the clock ran on while it loaded.
        report_position(player);
    }
}

/// The element's own play and pause, of what load `ticket` gave it, which on
/// the output are the truth.
fn sounding(player: Player, ticket: Option<u64>, playing: bool, position: f64) {
    let report = {
        let mut mirror = mirror();
        // Of what was before the load under way.
        if mirror.loading.is_some() && mirror.loading != ticket {
            return;
        }
        mirror.sounding = playing;
        mirror.heard = position;
        if !mirror.is_output() || (mirror.loading.is_some() && !playing) {
            return;
        }
        // A load that has only now got to play, not someone pressing it.
        let started = mirror.loading.take().is_some();
        if started && !mirror.session().playing {
            drop(mirror);
            // Paused meanwhile, which is what stands.
            return follow(player);
        }
        if !playing {
            mirror.silence = None;
        }
        mirror.session().playing != playing
    };
    if report {
        // Paused from outside the app: a media key, a headset unplugged.
        report_position(player);
    }
}

/// Nothing was seen of the element since then, Unix seconds, while `passed`
/// went by on the page's clock: this device slept, and does not go on by itself
/// as it wakes, whatever it takes its connection for. Unless it is only the
/// clock that was put right.
fn slept(player: Player, since: f64, passed: f64) {
    let asleep = asleep_for();
    let was = std::mem::replace(&mut *ASLEEP.lock().unwrap_or_else(|e| e.into_inner()), asleep);
    if passed + (asleep - was) < SLEPT {
        return;
    }
    {
        let mut mirror = mirror();
        if !mirror.is_output() || !mirror.session().playing {
            return;
        }
        mirror.slept = Some(since as i64);
        if let Some(silence) = mirror.silence.take() {
            mirror.heard = silence.position;
        }
        // At once, and back where it was: some of the time asleep goes by for
        // the element too. Words of its own still on their way say it plays.
        mirror.sounding = false;
        if mirror.loading.is_none() {
            let (at, mark) = match mirror.loaded.and_then(|loaded| loaded.mix) {
                Some(_) => (element_time(&mirror, mirror.streamed), mirror.remark()),
                None => (mirror.heard - mirror.shift, mirror.mark),
            };
            document::eval(&format!("window.stellyPause && (window.stellyPause(), window.stellySeekTo({at}, {mark}));"));
        }
    }
    say_slept(player);
}

/// Tell the others, the server first, that it is paused and since when.
fn say_slept(player: Player) {
    let op = {
        let mirror = mirror();
        let Some(since) = mirror.slept.filter(|_| mirror.is_output()) else { return };
        let position = if mirror.loading.is_some() { mirror.session().position } else { mirror.heard };
        Op::Report { index: mirror.session().index, playing: false, position, trouble: Some(Trouble::Slept { since }) }
    };
    commit(player, op);
}

/// The shortest sleep that counts as one, seconds: player.js's ten minutes,
/// but for the moment it takes.
const SLEPT: f64 = 590.0;

/// `asleep_for`, when the element was last heard of.
static ASLEEP: LazyLock<Mutex<f64>> = LazyLock::new(|| Mutex::new(asleep_for()));

/// How long the machine has been suspended in all, seconds.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn asleep_for() -> f64 {
    let read = |clock| {
        let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: it writes the time to the struct it is given, and no more.
        unsafe { libc::clock_gettime(clock, &mut time) };
        time.tv_sec as f64 + time.tv_nsec as f64 / 1e9
    };
    read(libc::CLOCK_BOOTTIME) - read(libc::CLOCK_MONOTONIC)
}

/// Not known elsewhere: every wake is taken for one.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn asleep_for() -> f64 {
    f64::INFINITY
}

fn report_position(player: Player) {
    let op = {
        let mut mirror = mirror();
        if !mirror.is_output() {
            return;
        }
        mirror.reported = Some(Instant::now());
        // On its way to sounding, or trying to: as playing as it is asked
        // to be.
        let trying = mirror.silence.is_some() || mirror.loading.is_some();
        Op::Report {
            index: mirror.session().index,
            playing: mirror.slept.is_none() && if trying { mirror.session().playing } else { mirror.sounding },
            position: mirror.silence.map_or(mirror.heard, |silence| silence.position),
            trouble: trouble::said(&mirror),
        }
    };
    commit(player, op);
}

/// The part of the track playing that is heard, if not all of it is.
#[cfg(target_os = "android")]
fn heard_part() -> Option<Part> {
    let mirror = mirror();
    mirror.session().part_at(mirror.session().index).cloned()
}

/// `track` as long as what is heard of it, and `position` in that.
#[cfg(target_os = "android")]
fn as_heard(mirror: &Mirror, track: Option<RemoteTrack>, position: f64) -> (Option<RemoteTrack>, f64) {
    match mirror.session().part_at(mirror.session().index) {
        Some(part) => (track.map(|track| RemoteTrack { duration: Some(part.length().round() as i64), ..track }), (position - part.from).clamp(0.0, part.length())),
        None => (track, position),
    }
}

/// Tell the system what the element holds, for the notification and the lock
/// screen. Only Android needs telling, see `now_playing`.
///
/// While another device is the output, what it is playing instead, so that
/// the volume keys reach it.
fn announce() {
    #[cfg(target_os = "android")]
    {
        let mirror = mirror();
        if mirror.is_remote() {
            let track = mirror.session().current().cloned();
            let playing = mirror.session().playing;
            let (track, position) = as_heard(&mirror, track, mirror.clocked.position());
            // Until the output has said, the keys stay on this device's own.
            let volume = mirror.session().volume.filter(|_| !mirror.volume_refused);
            drop(mirror);
            super::now_playing::show(track.as_ref(), playing, position, volume);
            return;
        }
        if mirror.loading.is_some() {
            return;
        }
        let track = mirror
            .session()
            .current()
            .filter(|track| mirror.loaded.is_some_and(|loaded| loaded.track == track.id))
            .cloned();
        let playing = mirror.sounding;
        let (track, heard) = as_heard(&mirror, track, mirror.heard);
        drop(mirror);
        super::now_playing::show(track.as_ref(), playing, heard, None);
    }
}

// ------------------------------------------------------------- the volume

/// Levels this close are the same one, so a level set and reported back does
/// not go round again.
const SAME_LEVEL: f64 = 0.005;

fn same_level(a: f64, b: f64) -> bool {
    (a - b).abs() < SAME_LEVEL
}

/// Turn this device's own volume. It comes back as `heard_volume` once the
/// system has it.
fn set_local(level: f64) {
    #[cfg(target_os = "android")]
    super::now_playing::set_volume(level);
    #[cfg(not(target_os = "android"))]
    document::eval(&format!(
        "window.stellyVolume && window.stellyVolume({level});"
    ));
}

/// This device's own volume moved: from here, from its keys, from the
/// system's mixer. As the output it tells the others.
fn heard_volume(player: Player, level: f64) {
    let report = {
        let mut mirror = mirror();
        mirror.local = Some(level);
        if mirror.turning {
            return;
        }
        if !mirror.shared && mirror.session().queue.is_empty() {
            // Nothing else is known yet: the queue in view is last time's.
            drop(mirror);
            return set_if_changed(player.volume, Some(level));
        }
        mirror.is_output()
            && !mirror.volume_refused
            && !mirror.session().volume.is_some_and(|wanted| same_level(wanted, level))
    };
    if report {
        commit(player, Op::Volume { level });
    } else {
        show(player);
    }
}

/// As the output, take up a level another device asked for, or say what this
/// one's is on taking over.
fn follow_volume(player: Player) {
    let op = {
        let mut mirror = mirror();
        if !mirror.is_output() || mirror.volume_refused || mirror.turning {
            return;
        }
        let local = mirror.local;
        match mirror.session().volume {
            None if mirror.shared => local.map(|level| Op::Volume { level }),
            Some(wanted) if !local.is_some_and(|local| same_level(wanted, local)) => {
                // Taken as done, so the next push does not set it again
                // before the system has answered.
                mirror.local = Some(wanted);
                drop(mirror);
                set_local(wanted);
                set_if_changed(player.volume, Some(wanted));
                None
            }
            _ => None,
        }
    };
    if let Some(op) = op {
        commit(player, op);
    }
}

/// How loud a computer nothing was played on yet starts, and what unmuting goes
/// to when no level is known: half, as full can be far too loud.
const FIRST_LEVEL: f64 = 0.5;

/// Turn the output's volume, from the slider, the wheel or the keys.
pub fn set_volume(player: Player, level: f64) {
    let level = level.clamp(0.0, 1.0);
    let remote = {
        let mirror = mirror();
        if mirror.is_remote() && mirror.volume_refused {
            return;
        }
        mirror.is_remote()
    };
    if remote {
        commit(player, Op::Volume { level });
    } else {
        set_local(level);
        // Android's volume comes in steps, so it waits for the one the system
        // landed on.
        #[cfg(not(target_os = "android"))]
        heard_volume(player, level);
    }
}

/// The volume slider moved under a finger or the mouse. Heard at once when
/// the sound is this device's, so the level can be found by ear; another
/// device's is only asked for on release, see `let_go_volume`.
fn turn_volume(level: f64) {
    let local = {
        let mut mirror = mirror();
        if mirror.is_remote() {
            false
        } else {
            mirror.turning = true;
            true
        }
    };
    if local {
        set_local(level.clamp(0.0, 1.0));
    }
}

/// The volume slider let go at `level`: the one change the others hear of.
fn let_go_volume(player: Player, level: f64) {
    mirror().turning = false;
    let before = *player.volume.peek();
    if let Some(before) = before.filter(|&before| level <= 0.0 && before > 0.0) {
        muted_from(before);
    }
    set_volume(player, level);
}

/// Turns the output's volume off from `level`, or back to what it was.
fn mute(player: Player, level: f64) {
    if level > 0.0 {
        muted_from(level);
        set_volume(player, 0.0);
    } else {
        set_volume(player, super::prefs::Prefs::load().unmuted.unwrap_or(FIRST_LEVEL));
    }
}

/// The wheel over the slider: the level it was turned from, and its last notch.
type Wheeled = Option<(f64, Instant)>;

/// Notches closer together than this are one turn.
const ONE_TURN: Duration = Duration::from_secs(2);

/// Turns the volume by a notch of the wheel.
fn wheel_volume(player: Player, wheeled: &mut Wheeled, up: bool) {
    let Some(level) = *player.volume.peek() else { return };
    let now = Instant::now();
    let from = wheeled.filter(|(_, last)| now - *last < ONE_TURN).map_or(level, |(from, _)| from);
    *wheeled = Some((from, now));
    // In whole hundredths, or the last notch down stops a hair over nothing.
    let to = ((level + if up { 0.05 } else { -0.05 }) * 100.0).round() / 100.0;
    if to <= 0.0 && level > 0.0 {
        muted_from(from);
    }
    set_volume(player, to);
}

/// Kept past a restart, or unmuting then would go to a level nobody chose.
fn muted_from(level: f64) {
    super::prefs::update(|prefs| prefs.unmuted = Some(level));
}

pub fn quality_label(quality: Quality) -> &'static str {
    match quality {
        Quality::Lossy => "Lossy",
        Quality::Lossless => "CD quality",
        Quality::Hires => "Hi-res",
    }
}

/// Stream URLs signed earlier, by (track, quality). A provider's may expire,
/// Qobuz's after an hour, so they are kept for less, and one handed to the
/// audio element still has time to run.
#[derive(Default)]
struct Signed {
    urls: HashMap<(i64, Quality), (String, Instant)>,
    signing: HashSet<(i64, Quality)>,
    /// What the output signed as the next track. Let go of once the queue
    /// says something else comes next.
    ahead: Option<(i64, Quality)>,
    /// From where to where a track is played between two cuts, those that
    /// have silences to leave out, as the server said with their URLs.
    heard: HashMap<i64, (f64, f64)>,
}

const SIGNED_FOR: Duration = Duration::from_secs(40 * 60);

static SIGNED: LazyLock<Mutex<Signed>> = LazyLock::new(Default::default);

fn signed() -> MutexGuard<'static, Signed> {
    SIGNED.lock().unwrap_or_else(|e| e.into_inner())
}

impl Signed {
    fn fresh(&mut self, key: (i64, Quality)) -> Option<String> {
        self.urls.retain(|_, (_, at)| at.elapsed() < SIGNED_FOR);
        self.urls.get(&key).map(|(url, _)| url.clone())
    }

    fn keep(&mut self, key: (i64, Quality), (url, heard): (String, Option<(f64, f64)>)) {
        self.urls.retain(|_, (_, at)| at.elapsed() < SIGNED_FOR);
        self.heard.extend(heard.map(|heard| (key.0, heard)));
        self.urls.insert(key, (url, Instant::now()));
    }

    /// Mark `next` as the track coming up, dropping the one that was unless
    /// it is `current`, which is playing from it. Says whether `next` is to
    /// be signed now, and marks it as signing if so. Only once per change: a
    /// request that failed is not sent again on every push, the load will
    /// ask for itself.
    fn ahead(&mut self, next: Option<(i64, Quality)>, current: Option<(i64, Quality)>) -> bool {
        if self.ahead == next {
            return false;
        }
        if let Some(old) = self.ahead.take().filter(|old| Some(*old) != current) {
            self.urls.remove(&old);
        }
        self.ahead = next;
        next.is_some_and(|key| self.fresh(key).is_none() && self.signing.insert(key))
    }
}

/// Said each time a presign is done, for a load waiting on it.
static SIGNED_NOW: tokio::sync::Notify = tokio::sync::Notify::const_new();

async fn stream_url(track_id: i64, quality: Quality) -> anyhow::Result<String> {
    if let Some(url) = crate::offline::url(&crate::offline::What::Track(track_id)) {
        return Ok(url);
    }
    let key = (track_id, quality);
    loop {
        // Registered before looking, so a presign ending in between still
        // wakes it.
        let done = SIGNED_NOW.notified();
        tokio::pin!(done);
        done.as_mut().enable();
        {
            let mut signed = signed();
            if let Some(url) = signed.fresh(key) {
                return Ok(url);
            }
            if !signed.signing.contains(&key) {
                break;
            }
        }
        // Already on its way: a second request would only arrive later.
        done.await;
    }
    let file = backend().file(track_id, quality).await?;
    let url = file.0.clone();
    signed().keep(key, file);
    Ok(url)
}

/// Sign the session's current track on a device that is not making the
/// sound, so that taking it over starts without a round trip to the server
/// and on to the provider. One request per track per device, the account's
/// budget can spare it.
fn presign(player: Player, track: &RemoteTrack) {
    if !track.streamable {
        return;
    }
    let key = (track.id, *player.quality.peek());
    {
        let mut signed = signed();
        if signed.fresh(key).is_some() || !signed.signing.insert(key) {
            return;
        }
    }
    sign(key);
}

/// Sign the next queued track on the output, so that the end of this one
/// goes straight to the next without waiting on the provider.
fn presign_next(player: Player, current: &RemoteTrack, next: Option<&RemoteTrack>) {
    let quality = *player.quality.peek();
    let next = next.filter(|track| track.streamable).map(|track| (track.id, quality));
    let ahead = signed().ahead(next, Some((current.id, quality)));
    if let Some(key) = next.filter(|_| ahead) {
        sign(key);
    }
}

/// How long a URL asked for ahead may take.
const SIGNING: Duration = Duration::from_secs(10);

/// Ask for `key`'s URL in the background, already marked as signing.
fn sign(key: (i64, Quality)) {
    spawn_forever(async move {
        // Left there by a connection that died, a load would wait for it.
        let file = tokio::time::timeout(SIGNING, backend().file(key.0, key.1)).await;
        {
            let mut signed = signed();
            signed.signing.remove(&key);
            if let Ok(Ok(file)) = file {
                signed.keep(key, file);
            }
        }
        SIGNED_NOW.notify_waiters();
    });
}

/// Whether a queued track belongs to a hidden artist. Peeked: this runs in
/// the task loading a track, which has nothing to redraw when it changes.
fn is_hidden(artist_id: i64) -> bool {
    try_consume_context::<super::Blocklist>().is_some_and(|blocklist| {
        blocklist.artists.peek().iter().any(|entry| entry.artist_id == artist_id)
    })
}

/// Fire a transport command at the audio element. Guarded because the first
/// click can land before player.js has finished installing its handles.
fn transport(command: &str) {
    document::eval(&format!("window.{command} && window.{command}();"));
}

// ---------------------------------------------------------- the gestures

/// Make `op`, which replaces the whole queue, or hold it and ask first when
/// a set is playing, see `set_guard`.
fn replacing(player: Player, op: Op) {
    super::place::wish();
    if *player.may.peek() == May::Request {
        if may_go_alone(player) {
            let theirs = player.set.peek().as_ref().map(|set| set.name.clone()).unwrap_or_default();
            *super::set_guard::HELD.write() = Some(super::set_guard::Held { over: super::set_guard::Over::Theirs(theirs), op, then: Vec::new() });
            return;
        }
        match op {
            Op::Load { mut tracks, index, .. } if index < tracks.len() => super::place::ask(player, tracks.swap_remove(index)),
            _ => super::place::only_requests(player),
        }
        return;
    }
    put_on(player, op, Vec::new());
}

/// `op`, and `then`, unless it is asked about first.
fn put_on(player: Player, op: Op, mut then: Vec<Op>) {
    // Only sets are mixed: left on, by an older app or a night steered, it
    // would go on to this.
    if mirror().session().mixed && !matches!(op, Op::Clear) {
        then.push(Op::Mixed { on: false });
    }
    let over = super::set_guard::over(mirror().session(), &op);
    match over {
        // What follows waits for the answer too: keeping what plays changes
        // nothing.
        Some(over) => *super::set_guard::HELD.write() = Some(super::set_guard::Held { over, op, then }),
        None => std::iter::once(op).chain(then).for_each(|op| commit(player, op)),
    }
}

/// Play `tracks`, which `kind` made: a radio, a mix. In place of the queue,
/// but for the track playing, which plays on when it is the one they start
/// from; called `name`, or as what made it says. A steer lit is put out, which would take over from it at its end.
/// Asks first while a set plays; where someone else's does, it says only
/// requests are taken.
pub fn play_made(player: Player, tracks: Vec<RemoteTrack>, kind: GroupKind, name: Option<String>) {
    super::place::wish();
    if *player.may.peek() == May::Request {
        return super::place::only_requests(player);
    }
    let titles: HashMap<i64, String> = tracks.iter().map(|track| (track.id, track.title.clone())).collect();
    let what = What::made(&kind, |id| titles.get(&id).cloned()).map(|what| What { name: name.unwrap_or(what.name), ..what });
    put_on(player, Op::Load { tracks, index: 0, group: Some(kind), what, on: true }, vec![Op::Steer { steer: None }]);
}

/// Rehearse, see `Op::Rehearse`.
pub fn rehearse(player: Player, op: Op) {
    replacing(player, op);
}

/// Hear only the transitions of what is rehearsed, or all of it.
pub fn hear_only(player: Player, on: bool) {
    commit(player, Op::Only { on });
}

/// Go to `at` in what is rehearsed.
pub fn rehearse_to(player: Player, at: At) {
    let place = {
        let mirror = mirror();
        let session = mirror.session();
        match at {
            At::Second(second) => session.place_at(second),
            At::Into(track) => session.queue.iter().position(|row| row.id == track).and_then(|row| session.passage_start(row)),
        }
    };
    if let Some((index, position)) = place {
        commit(player, Op::At { index, position });
    }
}

/// Dig through what `recipe` found, each track by its part, called `name`.
/// Asks first over a set, and in a room, where everyone hears it.
pub fn play_dig(player: Player, tracks: Vec<RemoteTrack>, parts: Vec<Part>, name: String, recipe: crate::api::Recipe) {
    replacing(player, Op::Dig { tracks, parts, name, recipe });
}

/// On from the track playing, which is not to be heard: with nothing after it,
/// it stops.
pub fn turn_down(player: Player) {
    let last = {
        let mirror = mirror();
        mirror.session().index + 1 >= mirror.session().queue.len()
    };
    if last {
        commit(player, Op::Pause);
    } else {
        step(player, 1);
    }
}

/// Hear the track playing whole, from its start.
pub fn play_whole(player: Player) {
    commit(player, Op::Whole);
}

/// Back to what the dig took the place of.
pub fn go_back(player: Player) {
    super::place::wish();
    commit(player, Op::Back);
}

/// `replacing`, answered: the set ends. For `set_guard` alone.
pub(super) fn replace_queue(player: Player, op: Op) {
    commit(player, op);
}

/// Replace the queue and start at `index`, which refers to the caller's
/// list, which is called `what`; see `Op::Load`. Asks first while a set
/// plays.
pub fn play_list(player: Player, queue: Vec<RemoteTrack>, index: usize, what: What) {
    replacing(player, Op::Load { tracks: queue, index, group: None, what: Some(what), on: false });
}

/// `play_list`, of one track by itself.
pub fn play_track(player: Player, track: RemoteTrack) {
    let what = What::track(&track);
    play_list(player, vec![track], 0, what);
}

/// `tracks` to add as usual; none where only requests are taken, and one
/// track is then asked for instead.
fn unless_asked(player: Player, mut tracks: Vec<RemoteTrack>) -> Option<Vec<RemoteTrack>> {
    if *player.may.peek() == May::All {
        return Some(tracks);
    }
    match tracks.len() {
        1 => super::place::ask(player, tracks.remove(0)),
        _ => super::place::only_requests(player),
    }
    None
}

/// Insert after whatever is playing and what was put next before, so these
/// come next and the rest of the queue still follows. With nothing playing,
/// they play.
pub fn play_next(player: Player, tracks: Vec<RemoteTrack>) {
    let Some(tracks) = unless_asked(player, tracks) else { return };
    commit(player, Op::PlayNext { tracks, group: None });
}

/// An album's tracks, from the one at `index`.
pub fn play_album(player: Player, tracks: Vec<RemoteTrack>, index: usize, album: GroupKind) {
    let what = What::made(&album, |_| None);
    replacing(player, Op::Load { tracks, index, group: Some(album), what, on: false });
}

pub fn play_album_next(player: Player, tracks: Vec<RemoteTrack>, album: GroupKind) {
    if *player.may.peek() == May::Request {
        return super::place::only_requests(player);
    }
    commit(player, Op::PlayNext { tracks, group: Some(album) });
}

/// Queue a group of `kind`, in place of `replace`'s rows still to come; see
/// `Op::Section`.
pub fn queue_section(player: Player, tracks: Vec<RemoteTrack>, kind: GroupKind, replace: Option<u64>) {
    commit(player, Op::Section { tracks, kind, replace, put: None });
}

/// Put `tracks` of mix `group` in place of its rows still to come, an edit
/// of it the listener can undo as `label`; `put` is the one put in by hand.
pub fn edit_section(player: Player, tracks: Vec<RemoteTrack>, kind: GroupKind, group: u64, label: String, put: Option<i64>) {
    commit_undoable(player, Op::Section { tracks, kind, replace: Some(group), put }, label);
}

/// Put `tracks`, one group of `kind`, in place of the rows strictly between
/// rows `from` and `to`, whatever segments those were in, see `Op::Fill`.
/// The listener can undo it as `label`, the old rows coming back ungrouped.
pub fn fill_rows(player: Player, from: usize, to: usize, tracks: Vec<RemoteTrack>, kind: GroupKind, label: String) {
    commit_undoable(player, Op::Fill { from, to, tracks, kind: Some(kind) }, label);
}

/// Pick the ways a fill across segments planned into and out of its tracks,
/// see `mix_edit::fill_between`: part of that fill, not an edit of its own
/// to undo. Undoing the fill takes its tracks out, and their picks with them.
pub fn pick_with_fill(player: Player, picks: Vec<Pick>) {
    commit(player, Op::Picks { picks });
}

/// Insert one track directly after whatever is playing, see `play_next`, an
/// edit the listener can undo as `label`.
pub fn put_next_undoable(player: Player, track: RemoteTrack, label: String) {
    commit_undoable(player, Op::PlayNext { tracks: vec![track], group: None }, label);
}

/// Take what is left of a group out of the queue.
pub fn drop_group(player: Player, group: u64) {
    commit(player, Op::DropGroup { group });
}

/// Give back a pin or a pick an edit took with the rows it moved, see
/// `mix_edit::kept_through_split`: part of that edit, not one of its own to
/// undo.
pub fn give_back_kept(player: Player, op: Op) {
    commit(player, op);
}

/// A new segment right after a group's last row, see `Op::After`.
pub fn queue_after(player: Player, group: u64, tracks: Vec<RemoteTrack>, kind: GroupKind) {
    commit(player, Op::After { group, tracks, kind });
}

/// Steer the energy of the queue calmer, level or higher, or stop, see
/// `Session::steer`. Lit on a queue not mixed, mixing is turned on first,
/// see `night::mixed_first`.
pub fn set_steer(player: Player, steer: Option<Steer>) {
    let session = mirror().session().clone();
    for op in super::night::mixed_first(&session, Op::Steer { steer }) {
        commit(player, op);
    }
}

/// Start a saved set: `pieces` become the queue, played from row `at`,
/// and `locked` its tracks not marked open, see `Op::StartSet`.
pub fn start_set(player: Player, playing: Playing, pieces: Vec<SetPiece>, at: usize, locked: Vec<i64>) {
    super::place::wish();
    commit(player, Op::StartSet { playing, pieces, at, locked });
}

/// End the night playing, now or after a track, or not yet after all, see
/// `Op::EndNight`. An older server only knows the set to be over, and the
/// music to pause.
pub fn end_night(player: Player, when: Ends) {
    if *player.nights.peek() {
        return commit(player, Op::EndNight { when });
    }
    if when == Ends::Now {
        commit(player, Op::EndSet);
        commit(player, Op::Pause);
    }
}

/// How well `track` would mix in at each row of `session` a request may go in
/// at, see `request_rows`.
pub async fn weigh(session: &Session, position: f64, track: i64) -> Result<Vec<(usize, f64)>, String> {
    let rows = crate::session::request_rows(session, position);
    let spots: Vec<MixSpot> = rows
        .iter()
        .map(|&row| MixSpot { from: session.queue.get(row - 1).map(|before| before.id), to: session.queue.get(row).map(|after| after.id) })
        .collect();
    if spots.is_empty() {
        return Ok(Vec::new());
    }
    let fits = backend().mix_fits(track, spots.clone()).await.map_err(|err| crate::ui::generate::failure(&err))?.unwrap_or_default();
    let score = |(fit, spot): (&crate::api::MixBridge, &MixSpot)| if fit.fits(spot.from.is_some(), spot.to.is_some()) { fit.score } else { 0.0 };
    Ok(rows.iter().zip(fits.iter().zip(&spots)).map(|(&row, weighed)| (row, score(weighed))).collect())
}

/// Put `track` in where it mixes best among the gaps after the lock row
/// that mix within `STEER_AHEAD`, as `/api/mix/fits` weighs them, or cut in
/// after the lock row when it mixes well nowhere, see `night::request_spot`;
/// put in by hand, it is locked there. Says where it went: "plays at 23:42,
/// after Silence", `now` being the clock in seconds since midnight.
pub async fn request(player: Player, track: RemoteTrack, now: Option<f64>) -> Result<String, String> {
    // Where someone else runs the set, the server finds the place.
    if *player.may.peek() == May::Request {
        let (whose, session) = {
            let mirror = mirror();
            (mirror.whose, mirror.session().clone())
        };
        let position = player.position.peek().0;
        let went = backend().request_track(whose, &track).await.map_err(|err| crate::ui::generate::failure(&err))?;
        return Ok(match went.at {
            Some(at) => super::night::request_words(&session, position, now, at, went.mixes),
            None => "is asked for: whoever runs the set decides".into(),
        });
    }
    // The whole session, its queue version with it: the place is sent
    // against the queue its gaps were weighed on.
    let session = mirror().session().clone();
    let position = player.position.peek().0;
    let scored = weigh(&session, position, track.id).await?;
    let label = format!("request {}", track.title);
    let (command, mixes) = super::night::request_command(&session, position, track, &scored);
    let Op::Place { at, .. } = command.op else { unreachable!("a request is a place") };
    let words = super::night::request_words(&session, position, now, at, mixes);
    // On a queue not mixed, mixing first, see `night::mixed_first`: it
    // leaves the queue version as it was.
    let mut ops = super::night::mixed_first(&session, command.op);
    let op = ops.pop().expect("the place itself");
    for first in ops {
        commit(player, first);
    }
    commit_undoable_at(player, Command { op, ..command }, label).await?;
    Ok(words)
}

/// Empty the queue and stop. Asks first while a set plays.
pub fn clear_queue(player: Player) {
    replacing(player, Op::Clear);
}

/// Put a track picked by hand in at row `at`, in place of the row there
/// when `replace`, else just before it; it joins the segment where it lands,
/// see `Op::Place`. The listener can undo it as `label`.
pub fn place_at(player: Player, track: RemoteTrack, at: usize, replace: bool, label: String) {
    commit_undoable(player, Op::Place { track, at, replace }, label);
}

/// Mix two tracks of a mixed queue into each other by the way picked, or
/// cut between them when it has none, see `Session::picks`. The listener
/// can undo it as `label`.
pub fn pick_way(player: Player, pick: Pick, label: String) {
    commit_undoable(player, Op::Pick { pick }, label);
}

/// Give the way between two tracks of a mixed queue back to the mixer's
/// own choice, see `Session::picks`. The listener can undo it as `label`.
pub fn unpick_way(player: Player, from: i64, to: i64, label: String) {
    commit_undoable(player, Op::Unpick { from, to }, label);
}

/// Pick the ways between several pairs of tracks of a mixed queue at once,
/// see `Session::picks`, in one edit the listener can undo as `label`.
pub fn pick_ways(player: Player, picks: Vec<Pick>, label: String) {
    commit_undoable(player, Op::Picks { picks }, label);
}

/// Pin `track` where it is, or unpin it when it is pinned, see
/// `Session::pins`. The listener can undo it as "pin" or "unpin" and its
/// title.
pub fn toggle_pin(player: Player, track: &RemoteTrack) {
    let on = !player.pins.peek().contains(&track.id);
    let label = format!("{} {}", if on { "pin" } else { "unpin" }, track.title);
    commit_undoable(player, Op::Pin { track: track.id, on }, label);
}

/// Take track `track_id` out of the crate.
pub fn uncrate(player: Player, track_id: i64) {
    commit(player, Op::Uncrate { track_id });
}

/// Have the server render the mixed queue as far as track `track`, or only
/// the usual ten minutes for `None`, see `Session::plan_until`: not an edit
/// of the queue, so not one to undo.
pub fn plan_until(player: Player, track: Option<i64>) {
    commit(player, Op::PlanUntil { track });
}

/// Take the row at `at` out of the queue. The listener can undo it as
/// `label`, when it was still to come.
pub fn remove_at(player: Player, at: usize, label: String) {
    commit_undoable(player, Op::Remove { at }, label);
}

/// Move one entry to another position. This is what a drag reports; see
/// `queue-drag.js`.
pub fn move_to(player: Player, from: usize, to: usize) {
    commit(player, Op::Move { from, to });
}

/// Shift one entry by `delta` places. Out-of-range moves are ignored, so the
/// ends simply do nothing.
pub fn move_by(player: Player, at: usize, delta: i64) {
    commit(player, Op::Shift { at, delta });
}

pub fn play_at(player: Player, index: usize) {
    if super::away::asks(player) {
        return;
    }
    commit(player, Op::Jump { index });
}

/// Step through the queue. Stops at the ends rather than wrapping, so a
/// finished queue stays finished.
pub fn step(player: Player, delta: i64) {
    if super::away::asks(player) {
        return;
    }
    commit(player, Op::Step { delta });
}

pub fn toggle(player: Player) {
    if super::away::asks(player) {
        return;
    }
    let op = if mirror().session().playing {
        Op::Pause
    } else {
        Op::Play
    };
    commit(player, op);
}

fn seek(player: Player, position: f64) {
    if super::away::asks(player) {
        return;
    }
    commit(player, Op::Seek { position });
}

/// Play the night on `device`, from where the clock has it, in the place of
/// one that is out of reach.
pub(super) fn resume_on(player: Player, device: i64) {
    send_output(player, Some(device));
    if !mirror().session().playing {
        commit(player, Op::Play);
    }
}

/// Send the sound to another device, or nowhere.
pub(super) fn send_output(player: Player, device_id: Option<i64>) {
    commit(player, Op::Output { device_id });
}

pub fn clock(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "0:00".into();
    }
    let total = seconds as i64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Where the track is and how long it is, in seconds, and how far along as
/// the seek line's 0 to 1000. A held seek line's place stands in for the
/// position. The audio element's own duration is authoritative once it has
/// loaded; `listed`, the provider's, fills the gap before that, and on every
/// device that is not the output.
fn timeline(position: f64, duration: f64, listed: f64, held: Option<f64>) -> (f64, f64, f64) {
    let total = if duration > 0.0 { duration } else { listed };
    let progress = match held {
        Some(held) => held,
        None if total > 0.0 => (position / total * 1000.0).clamp(0.0, 1000.0),
        None => 0.0,
    };
    let position = if held.is_some() { progress / 1000.0 * total } else { position };
    (position, total, progress)
}

/// Where the track playing is, how long it is, and the second of it both are
/// counted from: a dig's from the start of the part heard.
fn place(player: Player) -> (f64, f64, f64) {
    let (position, duration) = *player.position.read();
    let part = player.queue.read().get(*player.index.read()).and_then(|track| player.parts.read().iter().find(|part| part.track == track.id).cloned());
    match part {
        // In whole seconds, as it is cut to fit the track by less than one.
        Some(part) => ((position - part.from).clamp(0.0, part.length()), part.length().round(), part.from),
        None => (position, duration, 0.0),
    }
}

/// Where the track is and, when it is known, how long it is: "5:07 / 7:00",
/// or "5:07" alone while no length is.
fn time_words(position: f64, total: f64) -> String {
    if total > 0.0 {
        format!("{} / {}", clock(position), clock(total))
    } else {
        clock(position)
    }
}

/// The seek line, thin along the top of the player bar, or the player's own.
/// Its own component, with `Clock` and `Times`, so the position updates, twice a second while playing,
/// redraw these alone and not the whole bar.
#[component]
pub fn SeekLine(seeking: Signal<Option<f64>>, listed: f64, #[props(default = "seek-line")] class: &'static str) -> Element {
    let player = use_context::<Player>();
    let (position, duration, from) = place(player);
    let (position, total, progress) = timeline(position, duration, listed, seeking());
    let filled = progress / 10.0;
    // The end of a drag. A range input says so with `change`, but not when
    // it is let go where it was taken, nor when a touch is cancelled, so the
    // pointer and touch ends say it too; whichever comes first sends.
    let mut released = move || {
        if let Some(held) = seeking.take() {
            seek(player, from + held / 1000.0 * total);
        }
    };

    rsx! {
        input {
            class,
            "aria-label": "Where in the track",
            "aria-valuetext": "{time_words(position, total)}",
            r#type: "range",
            min: "0",
            max: "1000",
            value: "{progress}",
            style: "--filled: {filled}%",
            disabled: total <= 0.0,
            oninput: move |event| {
                if let Ok(value) = event.value().parse::<f64>() {
                    seeking.set(Some(value));
                }
            },
            onchange: move |_| released(),
            onpointerup: move |_| released(),
            onpointercancel: move |_| released(),
            ontouchend: move |_| released(),
            ontouchcancel: move |_| released(),
        }
    }
}

/// The time beside the transport, the seek line's other half.
#[component]
fn Clock(seeking: Signal<Option<f64>>, listed: f64) -> Element {
    let player = use_context::<Player>();
    let (position, duration, _) = place(player);
    let (position, total, _) = timeline(position, duration, listed, seeking());
    if player.away.read().is_some() {
        return rsx! {};
    }

    rsx! {
        span { class: "time muted", "{time_words(position, total)}" }
    }
}

/// Where the track is and how long it is, at the two ends of the player's
/// seek line.
#[component]
pub fn Times(seeking: Signal<Option<f64>>, listed: f64) -> Element {
    let player = use_context::<Player>();
    let (position, duration, _) = place(player);
    let (position, total, _) = timeline(position, duration, listed, seeking());

    rsx! {
        div { class: "playing-times muted",
            span { "{clock(position)}" }
            if total > 0.0 {
                span { "{clock(total)}" }
            }
        }
    }
}

/// Keep the "playing" highlight on the rows of the track playing. Lists
/// read `Player::current` without subscribing, as a change of track redrawing
/// every list on screen, up to hundreds of rows each, is a lot for one class
/// on two rows. So this moves the class itself, on whatever rows carry the
/// track's `data-track`. A list drawn later reads the track as it is then.
fn use_playing_highlight(player: Player) {
    let playing = use_memo(move || {
        let index = *player.index.read();
        player.queue.read().get(index).map(|track| track.id)
    });
    use_effect(move || {
        let id = playing().map(|id| id.to_string()).unwrap_or_default();
        document::eval(&format!(
            r#"(() => {{
                const id = "{id}";
                for (const row of document.querySelectorAll("[data-track].playing")) {{
                    if (row.dataset.track !== id) row.classList.remove("playing");
                }}
                if (id) {{
                    for (const row of document.querySelectorAll(`[data-track="${{id}}"]`)) {{
                        row.classList.add("playing");
                    }}
                }}
            }})();"#
        ));
    });
}

/// Whether previous and next go anywhere from where it plays, see
/// `Session::step_to`.
pub fn use_steps(player: Player) -> Memo<(bool, bool)> {
    use_memo(move || {
        // By the position only where they go by it, or it would be asked twice
        // a second for nothing.
        if player.rehearsal.read().as_ref().is_some_and(|rehearsal| rehearsal.only) {
            let position = player.position.read().0;
            let session = player.session();
            return (session.step_to(-1, position).is_some(), session.step_to(1, position).is_some());
        }
        let index = *player.index.read();
        (index > 0, index + 1 < player.queue.read().len())
    })
}

/// The bar along the bottom of the window, the full width of it, under the
/// main area and the generate panel alike.
///
/// A thin seek line runs along its top edge. Below it, left to right: what is
/// playing and what it is from, which open the player, see `playing`; the
/// transport, centred on
/// the bar rather than on whatever space the sides leave; the output picker,
/// the volume, which a scroll wheel turns, and the queue.
#[component]
pub fn PlayerBar() -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();

    use_playing_highlight(player);

    let current = player.current();
    let queue_length = player.queue.read().len();
    let steps = use_steps(player);
    let index = *player.index.read();
    // Out of reach, it is not known to play: what is offered is to.
    let playing = *player.playing.read() && player.away.read().is_none();
    let volume = *player.volume.read();
    let level = volume.unwrap_or(0.0);
    // Where the seek line and the volume are held, while they are: drawn
    // from here rather than from the player, so the position updates do not
    // pull the thumb back under the finger, and nothing is sent until it is
    // let go. See `SeekLine`.
    let seeking = use_signal(|| None::<f64>);
    let mut turning = use_signal(|| None::<f64>);
    let mut wheeled = use_signal(|| None);
    let mut queue_open = player.queue_open;
    let mut full_open = player.full_open;

    library.ensure_liked_loaded();
    let liked = current.as_ref().is_some_and(|t| library.is_liked("track", &t.id.to_string()));
    // In a mix, its part of the stream.
    let listed = length_at(&player.queue.read(), &player.groups.read(), &player.mixing.read(), index).unwrap_or(0.0);

    let level = turning().unwrap_or(level);
    // The end of a drag, as for the seek line.
    let mut volume_released = move || {
        if let Some(held) = turning.take() {
            let_go_volume(player, held);
        }
    };

    rsx! {
        footer { class: "player",
            // Hidden: the transport below drives it, and the native controls
            // would duplicate every button.
            audio { id: "player" }

            SeekLine { seeking, listed }

            div { class: "now",
                if let Some(track) = current.clone() {
                    button {
                        class: "now-open",
                        "aria-label": "Open the player: {track.title}, {track.artist}",
                        "aria-expanded": "{full_open()}",
                        onclick: move |_| full_open.toggle(),
                        // Eager: always on screen, and exactly one of it.
                        Cover { url: track.image.clone(), class: "now-art eager" }
                        span { class: "now-text",
                            span { class: "title", "{track.title}" }
                            span { class: "now-sub", super::playing::FromLine { artist: track.artist.clone() } }
                        }
                    }
                    button {
                        class: if liked { "icon-btn now-like liked" } else { "icon-btn now-like" },
                        title: if liked { "unlike" } else { "like" },
                        onclick: {
                            let id = track.id.to_string();
                            move |_| toggle_like("track", id.clone(), liked, library, player.status)
                        },
                        {icons::heart(liked)}
                    }
                } else {
                    Cover { class: "now-art" }
                    div { class: "now-text muted", "nothing playing" }
                }
            }

            div { class: "transport",
                button {
                    class: "icon-btn previous",
                    title: "previous",
                    disabled: !steps().0,
                    onclick: move |_| step(player, -1),
                    {icons::previous()}
                }
                button {
                    class: "icon-btn play",
                    title: if playing { "pause" } else { "play" },
                    disabled: queue_length == 0,
                    onclick: move |_| toggle(player),
                    if playing { {icons::pause()} } else { {icons::play()} }
                }
                button {
                    class: "icon-btn",
                    title: "next",
                    disabled: !steps().1,
                    onclick: move |_| step(player, 1),
                    {icons::next()}
                }
                Clock { seeking, listed }
            }

            div { class: "player-meta",
                OutputPicker {}
                div {
                    class: "volume",
                    title: if volume.is_some() { "scroll to change the volume" } else { "the output has not said its volume" },
                    onwheel: move |event: WheelEvent| {
                        event.prevent_default();
                        let dy = event.delta().strip_units().y;
                        if dy != 0.0 {
                            wheel_volume(player, &mut wheeled.write(), dy < 0.0);
                        }
                    },
                    button {
                        class: "icon-btn",
                        title: if volume.is_some() && level <= 0.0 { "unmute" } else { "mute" },
                        disabled: volume.is_none(),
                        onclick: move |_| {
                            mute(player, level);
                        },
                        // Not known is not muted.
                        {icons::volume(volume.is_some() && level <= 0.0)}
                    }
                    input {
                        r#type: "range",
                        min: "0",
                        max: "100",
                        step: "1",
                        disabled: volume.is_none(),
                        value: "{(level * 100.0).round() as i64}",
                        style: "--filled: {level * 100.0}%",
                        oninput: move |event| {
                            if let Ok(percent) = event.value().parse::<f64>() {
                                turning.set(Some(percent / 100.0));
                                turn_volume(percent / 100.0);
                            }
                        },
                        onchange: move |_| volume_released(),
                        onpointerup: move |_| volume_released(),
                        onpointercancel: move |_| volume_released(),
                        ontouchend: move |_| volume_released(),
                        ontouchcancel: move |_| volume_released(),
                    }
                }
                button {
                    class: if queue_open() { "icon-btn queue-btn active" } else { "icon-btn queue-btn" },
                    title: "queue",
                    "aria-label": "Queue",
                    "aria-expanded": "{queue_open()}",
                    // Over the screen, which stays: a drawer from the bottom
                    // on a phone, a panel from the right on a wide screen.
                    onclick: move |_| {
                        let next = !*queue_open.peek();
                        queue_open.set(next);
                    },
                    {icons::queue()}
                }
            }

            if let Some(message) = player.status.read().clone() {
                div { class: "player-status", "{message}" }
            }
        }
    }
}

/// Which device the sound comes out of, picked from the ones connected right
/// now, each under the name it was paired with. Names the output on the
/// button itself whenever it is not this device, so a silent screen says why.
///
/// Absent against a server without a session, where this device is the only
/// output there is. With `words`, in the player, it names the device whichever
/// it is, this one too.
#[component]
pub fn OutputPicker(#[props(default)] words: bool) -> Element {
    let player = use_context::<Player>();
    let mut open = use_signal(|| false);

    let Some(me) = *player.me.read() else {
        return rsx! {};
    };
    let devices = player.devices.read().clone();
    let output = *player.output.read();

    // The room, in one, whatever plays there: it is what the buttons are
    // about.
    let room = player.room.read().as_ref().map(|room| room.name.clone());
    let in_room = room.is_some();
    let elsewhere = room.or_else(|| {
        output
            .filter(|&id| id != me)
            .and_then(|id| devices.iter().find(|device| device.device_id == id))
            .map(|device| device.name.clone())
    });
    let here = match output {
        Some(_) if cfg!(target_os = "android") => "This phone",
        Some(_) => "This device",
        None => "Play on…",
    };
    let name = elsewhere.clone().or(words.then(|| here.to_string()));

    rsx! {
        div { class: if in_room { "output-picker in-room" } else { "output-picker" },
            button {
                class: if elsewhere.is_some() { "icon-btn output-btn active" } else { "icon-btn output-btn" },
                // Not while its list is open, where the tooltip would cover it.
                title: match (&elsewhere, open() || words) {
                    (_, true) => String::new(),
                    (Some(name), false) => format!("playing on {name}"),
                    (None, false) => "play on…".to_string(),
                },
                onclick: move |_| open.set(!open()),
                {icons::speaker()}
                if let Some(name) = name {
                    span { class: "output-name", "{name}" }
                }
            }
            if open() {
                div { class: "menu-backdrop", onclick: move |_| open.set(false) }
                div { class: "context-menu output-menu",
                    super::place::PlaceMenu { close: move |_| open.set(false) }
                }
            }
        }
    }
}

/// player.js, told how loud this device was `left`, or, never played on, the
/// level to start from: the system's own is not known until there is sound, and
/// a phone's is told by Android.
fn transport_script(left: Option<f64>) -> String {
    let level = if cfg!(target_os = "android") { String::new() } else { format!("window.stellyLevel = {};", left.unwrap_or(FIRST_LEVEL)) };
    format!("{}{level}{}", crate::timings::script_flag(), include_str!("../../assets/player.js"))
}

/// Long-lived transport channel: installs player.js and folds its events back
/// into the session. Only the output's element ever holds a track, so on any
/// other device these events are the element being told to stop.
pub fn use_transport(player: Player) {
    use_future(move || async move {
        #[cfg(not(target_os = "android"))]
        let mut left = super::prefs::Prefs::load().volume;
        #[cfg(target_os = "android")]
        let left = None;
        let mut handle = document::eval(&transport_script(left));

        while let Ok(message) = handle.recv::<serde_json::Value>().await {
            element_says(player, &message);
            #[cfg(not(target_os = "android"))]
            if message["type"] == "volume" && !mirror().turning {
                let level = message["level"].as_f64();
                if level != left {
                    left = level;
                    super::prefs::update(|prefs| prefs.volume = level);
                }
            }
        }
    });

    // The notification's buttons, which go through the session like the
    // bar's own.
    #[cfg(target_os = "android")]
    use_future(move || async move {
        use super::now_playing::{buttons, Button};
        let mut buttons = buttons().await;
        while let Some(button) = buttons.recv().await {
            match button {
                Button::Play => commit(player, Op::Play),
                Button::Pause => commit(player, Op::Pause),
                Button::Next => step(player, 1),
                Button::Previous => step(player, -1),
                Button::Seek(position) => seek(player, position + heard_part().map_or(0.0, |part| part.from)),
                Button::Volume(level) => set_volume(player, level),
                Button::SystemVolume(level) => heard_volume(player, level),
            }
        }
    });

    #[cfg(target_os = "android")]
    use_hook(super::now_playing::watch_volume);
    #[cfg(target_os = "android")]
    use_hook(super::now_playing::watch_network);
}

/// Take in what player.js says of the element.
fn element_says(mut player: Player, message: &serde_json::Value) {
    let ticket = message.get("ticket").and_then(|v| v.as_u64());
    let number = |key| message.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0);
    match message.get("type").and_then(|v| v.as_str()) {
        Some("time") => {
            *ASLEEP.lock().unwrap_or_else(|e| e.into_inner()) = asleep_for();
            let (mut position, mut duration) = (number("position"), number("duration"));
            let streaming = {
                let mirror = mirror();
                // Said before it is where it was sent: at its top, which is
                // another place of the night.
                if mirror.rehearsing() && mirror.loading.is_some() {
                    return;
                }
                mirror.is_output() && mirror.loaded.is_some_and(|loaded| loaded.mix.is_some())
            };
            if streaming {
                // The stream's time, which is the mix's, as the
                // current track's.
                let mark = message.get("mark").and_then(|v| v.as_u64());
                match heard_in_stream(player, position, mark) {
                    Some((into, length)) => (position, duration) = (into, length),
                    None => return,
                }
            }
            let due = {
                let mut mirror = mirror();
                // Another track on its way, it is the old one's time.
                if !mirror.is_output() || at_its_end(mirror.session()) || (!streaming && mirror.loading.is_some()) {
                    return;
                }
                if !streaming {
                    position += mirror.shift;
                    mirror.heard = position;
                }
                mirror.sounding
                    && mirror
                        .reported
                        .is_none_or(|at| at.elapsed() >= REPORT_EVERY)
            };
            player.position.set((position, duration));
            if message.get("moves").and_then(|v| v.as_bool()).unwrap_or(false) {
                moves_on(player);
            }
            if goes_on_from(player, position) {
                return;
            }
            if due {
                report_position(player);
            }
            announce();
        }
        Some("playing") => {
            let playing = message
                .get("playing")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            // In a mix's stream, as the current track's position.
            let position = {
                let mirror = mirror();
                let at = number("position");
                let current = mirror.session().current().map(|track| track.id);
                match (mirror.loaded.and_then(|loaded| loaded.mix), &mirror.held, current) {
                    (Some(_), Some(held), Some(current)) => {
                        held.place(current, stream_time(&mirror, at)).map_or(mirror.heard, |placed| placed.position)
                    }
                    (Some(_), _, _) => mirror.heard,
                    _ => at + mirror.shift,
                }
            };
            sounding(player, ticket, playing, position);
            announce();
        }
        Some("slept") => slept(player, number("since"), number("passed")),
        Some("heard") => crate::timings::end("play-heard", "play", ""),
        // The second element could not take over the stream in time.
        Some("handover-failed") => not_handed_over(player),
        // The stream has taken over, from the track playing itself with a
        // mark, else from the render before it.
        Some("handed") => {
            if let Some(mark) = message.get("mark").and_then(|v| v.as_u64()) {
                stood_down(player, mark, number("begins"));
            } else {
                let mut mirror = mirror();
                mirror.handed_from = None;
                mirror.begins = number("begins");
            }
        }
        Some("loaded") => {
            loaded(player, ticket);
            announce();
        }
        // Android's comes from the system instead, the element there
        // stays at full.
        #[cfg(not(target_os = "android"))]
        Some("volume") => heard_volume(player, number("level")),
        Some("ended") => {
            // With `next`, the second element set up by `queue_next`
            // has taken over, and plays what the session goes on to.
            let next = message.get("next").and_then(|v| v.as_u64());
            // Of what was before the load under way.
            if next.is_none() && mirror().loading.is_some_and(|loading| Some(loading) != ticket) {
                return;
            }
            if next.is_none() && trouble::cut_short(&mirror()) {
                element_failed(player);
                return;
            }
            let index = {
                let mut mirror = mirror();
                if !mirror.is_output() {
                    return;
                }
                let queued = mirror.queued.take();
                mirror.taken = queued.filter(|queued| Some(queued.mark) == next);
                mirror.sounding = mirror.taken.is_some();
                mirror.session().index
            };
            commit(player, Op::Ended { index });
        }
        // The element waits for more of the stream: in a mix, maybe
        // for the render to get there, which is asked about now.
        Some("waiting") => RENDER_ASK.notify_one(),
        // Said of what the element was given last, which may be on its
        // way out already.
        Some("failed") => {
            let ours = {
                let mirror = mirror();
                mirror.is_output() && mirror.loaded.is_some() && (mirror.loading.is_none() || mirror.loading == ticket)
            };
            if ours {
                element_failed(player);
            }
        }
        Some("silent") => {
            let here = crate::offline::is_here(message.get("src").and_then(|v| v.as_str()).unwrap_or_default());
            gone_quiet(player, ticket, here, message.get("comes").and_then(|v| v.as_bool()).unwrap_or(false));
        }
        // A mouse's side buttons and a keyboard's media keys both
        // arrive as `previoustrack`/`nexttrack` MediaSession actions,
        // not as clicks on the transport bar, see `player.js`, and
        // the system's seeks as `seekto`. They mean "change track" or
        // "move the session", which only the session knows how to
        // do, so this is the one message type that does not just
        // mirror the `<audio>` element's own state.
        Some("transport") => match message.get("action").and_then(|v| v.as_str()) {
            Some("previous") => step(player, -1),
            Some("next") => step(player, 1),
            Some("seek") => seek(player, number("position")),
            // With nothing in the element to play or pause itself.
            Some("play") if mirror().is_output() => commit(player, Op::Play),
            Some("pause") if mirror().is_output() => commit(player, Op::Pause),
            _ => {}
        },
        _ => {}
    }
}

/// Whether the listener did this, and is owed a word when it does not get to
/// the server: the rest the player says of itself.
fn is_asked(op: &Op) -> bool {
    !matches!(op, Op::Report { .. } | Op::Ended { .. } | Op::Resume { .. } | Op::Restore { .. } | Op::Volume { .. } | Op::PlanUntil { .. })
}

/// A command that took this long says a place that was.
const LATE: Duration = Duration::from_secs(2);

/// Send the server what is done here, one command at a time in order, and
/// see to what comes of each.
async fn send_on(player: Player, mut commands: tokio::sync::mpsc::UnboundedReceiver<Sending>) {
    let mut status = player.status;
    while let Some(Sending { mut command, reply, whose, stay, made }) = commands.recv().await {
        {
            let mut mirror = mirror();
            if mirror.stay == stay && command.stamp.is_some_and(|stamp| mirror.overtaken(stamp.number, &command.op)) {
                mirror.pending = mirror.pending.saturating_sub(1);
                if let Some(reply) = reply {
                    let _ = reply.send(Ok(()));
                }
                continue;
            }
            command.op = mirror.brought_up(command.op);
        }
        let mut sent = backend().session_command(whose, &command).await;
        if let Some(bare) = bare_edit(&command, &sent) {
            mirror().edit_refused = true;
            sent = backend().session_command(whose, &bare).await;
        }
        // Made in a place left since: it is what it is there.
        if mirror().stay != stay {
            if let Some(reply) = reply {
                let _ = reply.send(sent.map(|_| ()).map_err(|err| crate::ui::generate::failure(&err)));
            }
            continue;
        }
        let volume = matches!(command.op, Op::Volume { .. });
        {
            let mut mirror = mirror();
            mirror.pending = mirror.pending.saturating_sub(1);
            if let (Ok(Sent::Applied), Some(stamp)) = (&sent, command.stamp) {
                mirror.answered = mirror.answered.max(stamp.number);
            }
            if volume && matches!(sent, Ok(Sent::Unknown)) {
                // Each device keeps its own volume then, as before
                // there was a shared one.
                mirror.volume_refused = true;
            }
        }
        let came = match &sent {
            Ok(Sent::Applied) => Ok(()),
            Ok(Sent::Stale) => Err(QUEUE_CHANGED.to_string()),
            Ok(Sent::Unknown) => Err("the server is older than this app".to_string()),
            Err(err) => Err(crate::ui::generate::failure(err)),
        };
        match sent {
            Ok(Sent::Applied) => {
                super::place::unsay(crate::ui::generate::UNREACHED);
                // It took a while, by which the server's clock is now behind.
                let caught_up = mirror().pending == 0;
                if caught_up && made.elapsed() > LATE && !matches!(command.op, Op::Report { .. }) {
                    report_position(player);
                }
            }
            Ok(Sent::Stale) => catch_up(player).await,
            Ok(Sent::Unknown) if volume => catch_up(player).await,
            Ok(Sent::Unknown) => {
                status.set(Some("the server is older than this app".into()));
                catch_up(player).await;
            }
            // No outage: this copy sent whole to make up for one
            // would be refused too, again and again. Said over the
            // bar, as the track coming back takes the status.
            Err(err) if crate::backend::is_refused(&err) => {
                super::place::say(player, crate::ui::generate::failure(&err));
                catch_up(player).await;
            }
            Err(err) => {
                // What it said may never have got there.
                mirror().outage = true;
                // Said by whoever waits for the answer, if someone does.
                if reply.is_none() && is_asked(&command.op) {
                    super::place::say(player, crate::ui::generate::failure(&err));
                }
                // Not waited for: it may take as long to fail, and what comes
                // next is what puts the server right.
                spawn_forever(catch_up(player));
            }
        }
        if let Some(reply) = reply {
            let _ = reply.send(came);
        }
    }
}

/// Join the shared session: follow what the server pushes, send what this
/// device changes, and keep the position moving on screens that are not
/// making the sound.
pub fn use_session(player: Player) {
    use_future(move || async move {
        // A fresh start, and a fresh outbox, for each pairing. The device's
        // own volume stays, it may have been reported already, and
        // so does the count of commands, which is the run's.
        {
            let mut mirror = mirror();
            *mirror = Mirror {
                local: mirror.local,
                said: mirror.said,
                pasts: mirror.pasts,
                ..Mirror::default()
            };
        }
        // The room it was in, if music still plays there: else one's own.
        let last = tokio::task::spawn_blocking(|| crate::cache::read::<Option<i64>>(ROOM_CACHE)).await.ok().flatten().flatten();
        if let Some(last) = last {
            let rooms = tokio::time::timeout(Duration::from_secs(3), backend().rooms()).await;
            if let Some(rooms) = rooms.ok().and_then(Result::ok) {
                match rooms.into_iter().find(|room| room.room.id == last && room.playing && !room.here) {
                    Some(there) => enter(&mut mirror(), Whose::Room(there.room.id), there.room.name),
                    // Left for good: music there another day is not a reason
                    // to go back.
                    None => crate::cache::write_soon(ROOM_CACHE, None::<i64>),
                }
            }
        }
        let (outbox, commands) = tokio::sync::mpsc::unbounded_channel::<Sending>();
        *OUTBOX.lock().unwrap_or_else(|e| e.into_inner()) = Some(outbox);

        // Last time's queue and track, so the bar is not empty until the
        // stream's first frame. Paused, whatever it was doing then, and only
        // in the signals: the mirror stays empty, so nothing plays from it
        // and the first frame replaces it all.
        spawn(async move {
            let read = tokio::task::spawn_blocking(|| crate::cache::read::<CachedSession>(SESSION_CACHE)).await;
            let Ok(Some(cached)) = read else {
                return;
            };
            let cached = cached.unsure();
            let untouched = {
                let mirror = mirror();
                !mirror.shared && mirror.session().queue.is_empty()
            };
            if untouched && !cached.queue.is_empty() {
                let mut position = player.position;
                set_if_changed(player.index, cached.index.min(cached.queue.len() - 1));
                set_if_changed(player.queue, cached.queue);
                set_if_changed(player.groups, cached.groups);
                set_if_changed(player.what, cached.what);
                set_if_changed(player.set, cached.set);
                set_if_changed(player.playing, false);
                position.set((cached.position, 0.0));
            }
        });

        spawn(send_on(player, commands));

        let mut moved = STAY.subscribe();
        loop {
            moved.borrow_and_update();
            let whose = mirror().whose;
            let mut feed = backend().follow_session(whose);
            loop {
                let event = tokio::select! {
                    // A place left first: a room that puts one out ends its
                    // stream too, which is not the end of following.
                    biased;
                    _ = moved.changed() => break,
                    event = feed.recv() => event,
                };
                match event {
                    Some(SessionFeed::Update(update)) => {
                        super::place::unsay(crate::ui::generate::UNREACHED);
                        receive(player, update);
                    }
                    // Maybe the server is gone: the pipeline poll is what says
                    // so, and between jobs it might not ask for seconds.
                    Some(SessionFeed::Lost) => {
                        mirror().outage = true;
                        super::pace::wake();
                    }
                    // Put out of the room: back to one's own queue.
                    Some(SessionFeed::Refused(why)) => {
                        super::place::say(player, format!("Back on your own queue. {why}"));
                        go(player, None);
                    }
                    Some(SessionFeed::Unsupported) | None => return,
                }
            }
        }
    });

    use_future(move || async move {
        let mut position = player.position;
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let shown = {
                let mirror = mirror();
                (!mirror.is_output() && mirror.session().playing).then(|| mirror.clocked.position())
            };
            if let Some(shown) = shown {
                position.set((shown, 0.0));
            }
        }
    });

    use_future(move || watch_render(player));
    use_future(move || trouble::hold_ahead(player));
    use_future(move || trouble::stay_here(player));
}

/// With only the transitions rehearsed, go on to the next once the one heard
/// is over at `position`, or stop after the last. Whether it was.
fn goes_on_from(player: Player, position: f64) -> bool {
    let heard = mirror().session().heard_out(position);
    match heard {
        Some(HeardOut::On(index, position)) => commit(player, Op::At { index, position }),
        Some(HeardOut::Over) => {
            // Over where it is, so that play hears it again.
            report_position(player);
            commit(player, Op::Pause);
        }
        None => {}
    }
    heard.is_some()
}

/// How often the render of the mix playing is asked about, telling the
/// server where the listener is: often enough that it keeps rendering ahead
/// even when the element has fetched far past where it plays, as WebKitGTK's
/// GStreamer may fetch a whole file.
const RENDER_EVERY: Duration = Duration::from_secs(30);
/// How often while the listener waits for the render.
const RENDER_BEHIND_EVERY: Duration = Duration::from_secs(3);
/// How near what is rendered the listener may get before it counts as
/// waiting for it, seconds.
const RENDER_MARGIN: f64 = 2.0;
/// The player's word while the stream waits for the render.
const RENDERING: &str = "rendering the mix…";

/// Said when the element waits for more of a stream, to ask about the
/// render at once.
static RENDER_ASK: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Keep asking how the render of the mix the session is in is getting on,
/// while it is in one: every half minute, every few seconds while the
/// listener waits for it. On the output, where the stream is, which the
/// render is kept ahead of; elsewhere where the session says it is, without
/// telling the server, for the queue's card to say whether it is behind.
async fn watch_render(mut player: Player) {
    let mut asked: Option<(String, Instant)> = None;
    loop {
        tokio::select! {
            _ = tokio::time::sleep(RENDER_BEHIND_EVERY) => {}
            _ = RENDER_ASK.notified() => asked = None,
        }
        play_out(player).await;
        let wanted = {
            let mirror = mirror();
            let session = mirror.session();
            let held = mirror.loaded.and_then(|loaded| loaded.mix).filter(|_| mirror.is_output());
            // Elsewhere only while it plays: asking keeps a render from
            // being thrown away, which a mix left paused should be.
            let anchor = held.or_else(|| session.streamed(session.index).filter(|_| session.playing).map(|streamed| streamed.anchor()));
            anchor.and_then(|anchor| {
                let mix = session.render_for(anchor)?;
                let at = match held {
                    Some(_) => mirror.streamed,
                    None => stream_place(session, anchor, mirror.clocked.position())?,
                };
                // The mix was edited, or the run carried on, into another
                // render since the element took its stream, and is to be
                // handed over to it.
                let closes = mirror.closes();
                let handing = held.is_some() && !closes && mirror.held.as_ref().is_some_and(|segment| segment.key != mix.key);
                // The track plays itself until the stream is rendered where
                // it is, and is handed over to it then.
                let standing = held.is_some() && !closes && mirror.standing_in.is_some();
                Some((mix.key.clone(), at, held.is_some(), handing, standing))
            })
        };
        let Some((key, at, listening, handing, standing)) = wanted else {
            asked = None;
            if player.render.peek().is_some() {
                player.render.set(None);
                clear_rendering(player);
            }
            continue;
        };
        let behind = player.render.peek().as_ref().is_some_and(|seen| seen.key == key && seen.behind);
        let every = if behind || handing || standing { RENDER_BEHIND_EVERY } else { RENDER_EVERY };
        if asked.as_ref().is_some_and(|(asked, at)| *asked == key && at.elapsed() < every) {
            continue;
        }
        asked = Some((key.clone(), Instant::now()));
        // A copy on this device waits for no render.
        let status = match crate::offline::render(&key).filter(|_| listening) {
            Some(render) => Ok(Some(render)),
            None => backend().mix_render_status(&key, listening.then_some(at)).await,
        };
        match status {
            Ok(Some(render)) if standing => {
                let render = as_read(render).await;
                seen_render(player, &render, None);
                stand_down(player, &render);
            }
            // The listener is in the old stream, and waits for nothing: the
            // new render is told where they are, so it renders up to there,
            // and taken over once it has.
            Ok(Some(render)) if handing => {
                seen_render(player, &render, None);
                hand_over(player, &render);
            }
            Ok(Some(render)) => seen_render(player, &render, Some((at, listening))),
            // Thrown away before it was ever heard: asked for again when the
            // element is sent to it.
            Ok(None) if handing => reload_stream(player),
            _ => {}
        }
    }
}

/// How far past where the element is a new render of the mix must have got
/// before the element is handed over to it, seconds: enough for the second
/// element to fetch and start a little ahead, and to play on from there.
const HANDOVER_AHEAD: f64 = 20.0;
/// How near the end of what the old and new renders share the element may
/// get before it is sent to the new one at once, ready or not, seconds.
const HANDOVER_DEADLINE: f64 = 1.5;
/// How much of what they share must be left for a hand-over without a
/// gap, seconds: the second element starts a few seconds ahead of the first
/// and waits there for it.
const HANDOVER_ROOM: f64 = 15.0;
/// How near that end a new render that is not held here yet is taken from
/// the server after all, seconds.
const HANDOVER_HELD: f64 = 60.0;

/// Hand the element over from the stream it holds to `render`'s, the mix's
/// as it was edited since, once that has got far enough.
///
/// An edit keeps the mix's start, and two renders of plans that start alike
/// sound alike, to the moment, up to where the last track they share starts
/// mixing out, see `MixSegment::agrees_with`: until then either stream is
/// the right one, and the session's place in the mix means the same in
/// both. So the element plays on in the old one while the new one renders
/// from the top, the server told where the listener is, and once it is past
/// them a second element starts the new stream a few seconds ahead and
/// takes over when the first gets there, without a gap, see player.js's
/// `stellyHandOver`. When that fails, or the shared part runs out first, or
/// nothing is playing, the element is sent to the new stream itself, at the
/// same moment, which is a load's short gap, and a wait for the render when
/// it is not there yet. Nothing that was playing is ever cut.
fn hand_over(player: Player, render: &MixRender) {
    let url = source(render);
    let seamless = {
        let mut mirror = mirror();
        let Some(anchor) = mirror.loaded.and_then(|loaded| loaded.mix).filter(|_| mirror.is_output() && mirror.loading.is_none()) else {
            return;
        };
        if mirror.standing_in.is_some() {
            return;
        }
        let Some(wanted) = mirror.session().render_for(anchor).cloned() else {
            return;
        };
        let Some(held) = mirror.held.as_ref().filter(|held| held.key != render.key && wanted.key == render.key) else {
            return;
        };
        if render.failed.is_some() || !(render.done || render.rendered >= mirror.streamed + HANDOVER_AHEAD) {
            return;
        }
        let until = held.agrees_with(&wanted);
        let here = |key: &str| crate::offline::url(&crate::offline::What::Mix(key.to_string())).is_some();
        // From a file of this device to a line that may be slow, which would
        // run dry: the new one is on its way here too, see `hold_ahead`.
        if here(&held.key) && !here(&render.key) && mirror.streamed + HANDOVER_HELD < until {
            return;
        }
        let seamless = !mirror.rehearsing() && mirror.session().playing && mirror.sounding && mirror.streamed + HANDOVER_ROOM < until;
        if seamless {
            // Either stream's time means the same until then, so what the
            // element says from now on is read against the new one's.
            mirror.handed_from = mirror.held.replace(wanted);
            // Up to there it is once the element has taken over, which it
            // does only when nothing is missing before.
            mirror.reaches(render);
        }
        seamless.then_some((until - HANDOVER_DEADLINE, mirror.begins, mirror.cuts(&url, render, mirror.streamed)))
    };
    match seamless {
        Some((until, begins, cut)) => {
            document::eval(&format!(
                "window.stellyHandOver && window.stellyHandOver({}, {until}, {begins}, 1, undefined, {cut});",
                serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
            ));
        }
        None => reload_stream(player),
    }
}

/// The second element was not ready, on a slow line say. The first plays on
/// in the old stream, and it is tried again, see `watch_render`, for as long
/// as that sounds right; else the element is sent to the new one itself.
fn not_handed_over(player: Player) {
    {
        let mut mirror = mirror();
        // The track plays on, and the mix takes over at the next try.
        if let Some(stand_in) = mirror.standing_in.as_mut() {
            stand_in.mark = None;
            return;
        }
        // The stream plays on, and the track is tried again.
        if mirror.playing_out.take().is_some() {
            return;
        }
        if let Some(old) = mirror.handed_from.take() {
            mirror.held = Some(old);
            if !handover_overdue(&mirror) {
                return;
            }
        }
    }
    reload_stream(player);
}

/// Whether the element is about to play past what the stream it holds and
/// the mix's new render share, and must be sent to the new one now.
fn handover_overdue(mirror: &Mirror) -> bool {
    let Some(anchor) = mirror.loaded.and_then(|loaded| loaded.mix).filter(|_| mirror.is_output() && mirror.loading.is_none()) else {
        return false;
    };
    // The track playing itself is handed over by `stand_down`.
    if mirror.standing_in.is_some() {
        return false;
    }
    let Some(wanted) = mirror.session().render_for(anchor) else {
        return false;
    };
    mirror
        .held
        .as_ref()
        .is_some_and(|held| held.key != wanted.key && mirror.streamed >= held.agrees_with(wanted) - HANDOVER_DEADLINE)
}

/// Send the element to the stream of the mix's render as the session has it
/// now, at the same moment, as a load does.
fn reload_stream(player: Player) {
    {
        let mut mirror = mirror();
        if !mirror.is_output() || mirror.loading.is_some() || mirror.loaded.is_none_or(|loaded| loaded.mix.is_none()) {
            return;
        }
        mirror.loaded = None;
    }
    follow(player);
}

/// Take in what the server said of a render: whether the listener, at `at`
/// in the stream when known, is waiting for it, said in the player's status
/// line on the output it is waiting on.
fn seen_render(mut player: Player, render: &MixRender, at: Option<(f64, bool)>) {
    let behind = at.is_some_and(|(at, _)| waits_for(render, at));
    set_if_changed(
        player.render,
        Some(RenderSeen { key: render.key.clone(), behind, failed: render.failed.clone(), rendered: render.rendered }),
    );
    let listening = at.is_some_and(|(_, listening)| listening);
    if listening {
        let mut mirror = mirror();
        mirror.rendering = behind;
        // The element has got to where it is, so nothing before is missing.
        if !behind && render.failed.is_none() {
            mirror.reaches(render);
        }
    }
    if behind && listening {
        // Of a rehearsal, the bar's own line says so.
        if player.status.peek().is_none() && player.rehearsal.peek().is_none() {
            player.status.set(Some(RENDERING.into()));
        }
    } else {
        clear_rendering(player);
    }
}

/// Whether a listener at second `at` of the stream waits for the render to
/// get there: it is still going, and has not got far enough past `at` for
/// the element to play on.
fn waits_for(render: &MixRender, at: f64) -> bool {
    render.failed.is_none() && !render.done && at + RENDER_MARGIN >= render.rendered
}

/// Take the word that the stream waits for the render down, and nothing
/// else that is in its place.
fn clear_rendering(mut player: Player) {
    if player.status.peek().as_deref() == Some(RENDERING) {
        player.status.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_to_a_room_leaves_ones_own_queue_behind_and_plays_nothing_here() {
        let mut mirror = Mirror { me: 7, shared: true, pending: 2, outage: true, tickets: 5, marks: 3, ..Mirror::default() };
        mirror.clocked.session.queue = vec![RemoteTrack { id: 1, ..RemoteTrack::default() }];
        mirror.clocked.session.output = Some(7);
        mirror.may = May::Request;
        enter(&mut mirror, Whose::Room(4), "Kitchen".into());
        assert_eq!((mirror.whose, mirror.joining, mirror.shared, mirror.pending, mirror.outage, mirror.stay), (Whose::Room(4), true, false, 0, false, 1));
        assert!(mirror.session().queue.is_empty() && !mirror.is_output());
        assert!(!mirror.session().may_sound(7), "before the room has said a word");
        assert_eq!((mirror.me, mirror.tickets, mirror.marks, mirror.may), (7, 5, 3, May::All), "the element's own count goes on");
        enter(&mut mirror, Whose::Ours, String::new());
        assert_eq!((mirror.whose, mirror.joining, mirror.stay, mirror.session().room.is_none()), (Whose::Ours, false, 2, true));
    }

    #[test]
    fn the_timeline_prefers_the_elements_duration() {
        assert_eq!(timeline(30.0, 120.0, 100.0, None), (30.0, 120.0, 250.0));
        assert_eq!(timeline(30.0, 0.0, 120.0, None), (30.0, 120.0, 250.0));
        assert_eq!(timeline(30.0, 0.0, 0.0, None), (30.0, 0.0, 0.0));
    }

    /// A length not known reads as no length, not as 0:00.
    #[test]
    fn the_clock_shows_a_length_only_when_it_is_known() {
        assert_eq!(time_words(307.0, 420.0), "5:07 / 7:00");
        assert_eq!(time_words(307.0, 0.0), "5:07");
    }

    #[test]
    fn a_held_seek_line_stands_in_for_the_position() {
        assert_eq!(timeline(30.0, 120.0, 0.0, Some(500.0)), (60.0, 120.0, 500.0));
    }

    const LOSSLESS: Quality = Quality::Lossless;

    fn render(rendered: f64, done: bool) -> MixRender {
        MixRender {
            key: "k".into(),
            stream: "/s".into(),
            seconds: 600.0,
            rendered,
            done,
            failed: None,
            tracks: Vec::new(),
        }
    }

    #[test]
    fn a_listener_at_the_rendered_end_waits_for_the_render() {
        assert!(!waits_for(&render(300.0, false), 100.0));
        assert!(waits_for(&render(300.0, false), 299.0), "too near to play on");
        assert!(waits_for(&render(300.0, false), 400.0), "sought past it");
        assert!(!waits_for(&render(600.0, true), 599.0), "all there");
        let failed = MixRender { failed: Some("gone".into()), ..render(300.0, false) };
        assert!(!waits_for(&failed, 400.0), "nothing more is coming");
    }

    /// Tracks 1 and 2 as a mix over 300 seconds, swapping at 140, then 3
    /// as a plain track.
    fn mix_session(index: usize, position: f64) -> Session {
        use crate::api::MixCue;
        let cue = |track_id, enters, swap: Option<f64>| MixCue { own: None, track_id, enters, leaves: 0.0, transition: None, swap };
        let mix = crate::session::MixSegment {
            seconds: 300.0,
            cues: vec![cue(1, 0.0, Some(140.0)), cue(2, 120.0, None)],
            ways: vec![Default::default()],
            ..Default::default()
        };
        let track = |id| RemoteTrack { id, duration: Some(200), ..Default::default() };
        Session {
            queue: vec![track(1), track(2), track(3)],
            groups: vec![
                Group { id: 1, kind: GroupKind::Mix(mix), tracks: vec![1, 2], continued: false },
                Group { id: 2, kind: GroupKind::Added, tracks: vec![3], continued: false },
            ],
            index,
            position,
            ..Session::default()
        }
    }

    #[test]
    fn the_session_is_placed_in_the_stream_by_its_track() {
        assert_eq!(stream_place(&mix_session(0, 30.0), 1, 30.0), Some(30.0));
        assert_eq!(stream_place(&mix_session(1, 30.0), 1, 30.0), Some(170.0));
        assert_eq!(stream_place(&mix_session(1, 0.0), 1, 500.0), Some(300.0), "not past the end");
        assert_eq!(stream_place(&mix_session(2, 0.0), 1, 0.0), None, "not in the mix");
        assert_eq!(stream_place(&mix_session(0, 0.0), 2, 0.0), None, "not a mix");
    }

    #[test]
    fn the_seek_line_measures_a_mixed_track_by_its_part() {
        let session = mix_session(1, 0.0);
        assert_eq!(length_at(&session.queue, &session.groups, &session.mixing, 0), Some(140.0));
        assert_eq!(length_at(&session.queue, &session.groups, &session.mixing, 1), Some(160.0));
        assert_eq!(length_at(&session.queue, &session.groups, &session.mixing, 2), Some(200.0));
    }

    /// What the element is set up to go on to while the queue is mixed: the
    /// next source, never the stream it holds going on by itself.
    #[test]
    fn a_mixed_queue_sets_up_the_next_source_only() {
        use crate::api::MixCue;
        let cue = |track_id, enters, swap: Option<f64>| MixCue { own: None, track_id, enters, leaves: 0.0, transition: None, swap };
        let run = |first: i64, key: &str| MixSegment {
            key: key.into(),
            seconds: 300.0,
            cues: vec![cue(first, 0.0, Some(140.0)), cue(first + 1, 120.0, None)],
            ways: vec![Default::default()],
            ..Default::default()
        };
        let track = |id| RemoteTrack { id, duration: Some(200), ..Default::default() };
        let mut session = Session {
            queue: vec![track(1), track(2), track(3), track(4), track(5)],
            mixed: true,
            mixing: vec![run(1, "a"), run(4, "b")],
            ..Session::default()
        };
        let loaded = |session: &Session| Loaded { cue: 7, track: session.current().unwrap().id, mix: session.streamed(session.index).map(|s| s.anchor()) };
        let next = |session: &Session| next_source(session, loaded(session)).map(|queued| (queued.track, queued.mix, queued.start));

        assert_eq!(next(&session), None, "1 goes on into 2 in its own stream");
        session.index = 1;
        assert_eq!(next(&session), Some((3, None, 0.0)), "the run's end cut into a plain track");
        session.index = 2;
        assert_eq!(next(&session), Some((4, Some(4), 0.0)), "a plain track cut into the next run");
        session.index = 4;
        assert_eq!(next(&session), None, "nothing after");
        session.index = 1;
        session.mixed = false;
        assert_eq!(next(&session), None, "only while the queue is mixed");
    }

    /// A track playing itself in place of its stream is placed in the
    /// stream by the cue's mapping, and back.
    #[test]
    fn a_track_standing_in_for_its_stream_keeps_the_streams_time() {
        let mut mirror = Mirror::default();
        assert_eq!(stream_time(&mirror, 42.0), 42.0, "the stream's own time");
        mirror.standing_in = Some(StandIn { own: (100.0, 1.02), mark: None, failed: false });
        assert!((stream_time(&mirror, 50.0) - 151.0).abs() < 1e-9);
        assert!((element_time(&mirror, 151.0) - 50.0).abs() < 1e-9);
        assert_eq!(element_time(&mirror, 0.0), 0.0, "not before the track's start");
    }

    #[test]
    fn an_edit_an_older_server_cannot_read_goes_again_bare() {
        let undo = crate::session::Undo { label: "drop 3".into(), ops: vec![], expect: vec![], marks: Default::default() };
        let edit = Command { queue_version: 4, op: Op::Edit { edit: Box::new(Op::Remove { at: 3 }), undo }, stamp: None };
        let bare = bare_edit(&edit, &Ok(Sent::Unknown)).expect("sent again");
        assert_eq!((bare.queue_version, bare.op), (4, Op::Remove { at: 3 }));
        // Read, or refused for another reason: nothing to send again.
        assert!(bare_edit(&edit, &Ok(Sent::Applied)).is_none());
        assert!(bare_edit(&edit, &Ok(Sent::Stale)).is_none());
        assert!(bare_edit(&Command { queue_version: 4, op: Op::Volume { level: 0.5 }, stamp: None }, &Ok(Sent::Unknown)).is_none());
    }

    #[test]
    fn a_set_over_when_it_was_cached_is_still_over() {
        let over = Playing { name: "Friday".into(), ended: true, ..Playing::default() };
        let session = Session { queue: vec![RemoteTrack::default()], set: Some(over.clone()), ..Session::default() };
        let cached: CachedSession = serde_json::from_str(&serde_json::to_string(&CachedSession::of(&session)).unwrap()).unwrap();
        let cached = cached.unsure();
        assert_eq!((cached.set, cached.what), (Some(over.clone()), None));
        // One that was playing may be over too: it is not said to be live.
        let live = Session { set: Some(Playing { ended: false, ..over }), ..session };
        let cached = CachedSession::of(&live).unsure();
        assert_eq!((cached.set, cached.what), (None, Some(What::new(Kind::List, "Friday"))));
    }

    #[test]
    fn only_a_new_queue_or_track_is_cached() {
        let before = Session { queue_version: 3, index: 1, position: 10.0, ..Session::default() };
        let reported = Session { position: 20.0, playing: true, version: 9, ..before.clone() };
        assert!(!moved(&before, &reported));
        assert!(moved(&before, &Session { index: 2, ..before.clone() }));
        assert!(moved(&before, &Session { queue_version: 4, ..before.clone() }));
        let group = Group {
            id: 1,
            kind: GroupKind::Generated { recipe: crate::api::Recipe::Radio { seed: 1 } },
            tracks: vec![1],
            continued: false,
        };
        assert!(moved(&before, &Session { groups: vec![group], ..before.clone() }));
    }

    #[test]
    fn the_next_track_is_signed_once() {
        let mut signed = Signed::default();
        assert!(signed.ahead(Some((2, LOSSLESS)), Some((1, LOSSLESS))));
        assert!(signed.signing.contains(&(2, LOSSLESS)));
        // A later push does not ask again, even after a failure.
        signed.signing.clear();
        assert!(!signed.ahead(Some((2, LOSSLESS)), Some((1, LOSSLESS))));
    }

    #[test]
    fn a_track_already_signed_is_not_signed_again() {
        let mut signed = Signed::default();
        signed.keep((2, LOSSLESS), ("two".into(), None));
        assert!(!signed.ahead(Some((2, LOSSLESS)), Some((1, LOSSLESS))));
        assert_eq!(signed.fresh((2, LOSSLESS)).as_deref(), Some("two"));
    }

    #[test]
    fn a_queue_change_drops_the_old_next() {
        let mut signed = Signed::default();
        signed.ahead(Some((2, LOSSLESS)), Some((1, LOSSLESS)));
        signed.keep((2, LOSSLESS), ("two".into(), None));
        assert!(signed.ahead(Some((3, LOSSLESS)), Some((1, LOSSLESS))));
        assert_eq!(signed.fresh((2, LOSSLESS)), None);
    }

    #[test]
    fn the_next_track_once_playing_keeps_its_url() {
        let mut signed = Signed::default();
        signed.ahead(Some((2, LOSSLESS)), Some((1, LOSSLESS)));
        signed.keep((2, LOSSLESS), ("two".into(), None));
        // Track 2 ended up playing, track 3 is next.
        signed.ahead(Some((3, LOSSLESS)), Some((2, LOSSLESS)));
        assert_eq!(signed.fresh((2, LOSSLESS)).as_deref(), Some("two"));
    }

    #[test]
    fn the_end_of_the_queue_has_nothing_to_sign() {
        let mut signed = Signed::default();
        signed.ahead(Some((2, LOSSLESS)), Some((1, LOSSLESS)));
        signed.keep((2, LOSSLESS), ("two".into(), None));
        assert!(!signed.ahead(None, Some((1, LOSSLESS))));
        assert_eq!(signed.ahead, None);
        assert_eq!(signed.fresh((2, LOSSLESS)), None);
    }
}
