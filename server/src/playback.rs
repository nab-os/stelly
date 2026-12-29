//! The play sessions: one queue and one output per member of the family,
//! shared by all of their devices, and one per room, shared by everyone who
//! may control it.
//!
//! The rules live in `stelly_core::session`, which the app runs too. This only
//! holds the real copies, knows which devices are listening to each, and
//! pushes every change to them. Someone else's devices are not in your output
//! picker: a speaker several people play on is a room.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use crate::listens::{unix_now, Listen, Moment, Tracker, Untold};
use std::time::{Duration, Instant};
use stelly_core::session::Op;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::watch;
use crate::auth::KeptRoom;
use stelly_core::api::{Device, MixPlan, Scope};
use stelly_core::catalogue::RemoteTrack;
use stelly_core::session::{Away, Clocked, Command, InRoom, KeptAs, May, Output, Session, Splice, Stale};

/// How long an output may be gone before the session stops waiting for it.
/// Long enough to ride out a phone switching networks, short enough that
/// another device can pick up the sound without a trip to the picker.
const GRACE: Duration = Duration::from_secs(10);

/// How long it may be gone before the others are told.
const PATIENCE: Duration = Duration::from_secs(2);

/// How long an output that plays may say nothing before that is said: two and a
/// half of its reports.
const QUIET: Duration = Duration::from_secs(25);

/// How long the output of a night may be away and still play on by itself when
/// it is back, seconds: past it, nobody is waiting for it.
const LEFT_ON: i64 = 10 * 60;

/// How long a set in a room may be paused and still be only its host's to
/// run: past it, nobody is coming back to it.
const GUARDED: Duration = Duration::from_secs(60 * 60);

/// How many tracks taken out of a room their adders are remembered for.
const GONE_KEPT: usize = 500;

/// Whose session it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Person(i64),
    Room(i64),
    /// One device's own, beside its person's: what it plays by itself while
    /// another plays theirs. The device, then its person.
    Device(i64, i64),
}

/// Why a command was not taken.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// The session changed before it reached it.
    Stale,
    /// A set of this name plays, and it is someone else's to run.
    Guarded(String),
    /// Something is queued there, which music brought would replace.
    Busy,
}

impl From<Stale> for Refused {
    fn from(_: Stale) -> Self {
        Refused::Stale
    }
}

/// Everyone's session, each made the first time its user asks for it. Held
/// for as long as the server runs, which for a family is a handful.
#[derive(Default)]
pub struct Sessions {
    all: Mutex<HashMap<Place, Arc<Playback>>>,
    /// Where the speakers and the people around them are.
    pub presence: crate::rooms::Presence,
    /// Told when a room is made, changed or removed: who may follow it may
    /// have changed.
    changed: watch::Sender<()>,
    /// Where the sessions send each listen as it ends; none, not kept.
    listens: Option<UnboundedSender<Listen>>,
}

impl Sessions {
    pub fn recording(listens: UnboundedSender<Listen>) -> Self {
        Sessions { listens: Some(listens), ..Sessions::default() }
    }

    pub fn of(&self, user_id: i64) -> Arc<Playback> {
        self.at(Place::Person(user_id))
    }

    /// The session of `device` alone.
    pub fn alone(&self, device: &Device) -> Arc<Playback> {
        self.at(Place::Device(device.id, device.user_id))
    }

    fn at(&self, place: Place) -> Arc<Playback> {
        self.all
            .lock()
            .unwrap()
            .entry(place)
            .or_insert_with(|| Playback::listened(place, self.listens.clone()))
            .clone()
    }

    /// The session of a room, knowing the room as it is kept now.
    pub fn room(&self, kept: &KeptRoom) -> Arc<Playback> {
        let playback = self.at(Place::Room(kept.room.id));
        playback.know(kept);
        playback
    }

    /// A room was made, changed or, with its `gone` id, removed.
    pub fn rooms_changed(&self, gone: Option<i64>) {
        if let Some(id) = gone {
            self.all.lock().unwrap().remove(&Place::Room(id));
        }
        self.changed.send_replace(());
    }

    pub fn watch_rooms(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }
}

/// What `Playback::wants`.
pub struct Wants {
    pub endless: bool,
    pub mixed: bool,
    pub auto: bool,
    pub steer: bool,
}

pub struct Playback {
    inner: Mutex<Inner>,
    published: watch::Sender<Arc<Published>>,
    place: Place,
    listens: Option<UnboundedSender<Listen>>,
}

#[derive(Default)]
struct Inner {
    clocked: Clocked,
    /// The queue as last published, shared by every version since it last
    /// changed.
    queue: Arc<Queue>,
    /// Open event streams per device, with the name it was paired under.
    /// Counted rather than flagged: a device reconnecting opens its new
    /// stream before the old one is noticed closed.
    connected: HashMap<i64, Following>,
    tracker: Tracker,
    untold: Untold,
    /// Since when nothing plays, see `GUARDED`.
    paused: Option<Instant>,
    /// Since when the output of a night is out of reach, see
    /// `Inner::quiet_or_gone`.
    away: Option<Instant>,
    /// The same by the wall clock, Unix seconds: the other stands still while
    /// this machine sleeps.
    away_at: i64,
    /// It was paused when it went, and nobody asked it to play since.
    stood: bool,
    /// When the output last said anything, or was last asked to.
    heard: Option<Instant>,
    /// What the devices that were here are called.
    names: HashMap<i64, String>,
    /// The requests put in that can still be undone, and who asked each: what
    /// they may undo.
    asked: Vec<(stelly_core::session::Undo, i64)>,
    /// Who had added the tracks taken out lately, for an undo to give back.
    gone: HashMap<i64, i64>,
    /// An endless queue's keeper is running for this session, see
    /// `endless`, so a second one is not started.
    kept: bool,
    /// A mixed queue's mixer is running for this session, see `mixer`.
    mixed: bool,
    /// Auto's keeper is running for this session, see `auto`.
    auto: bool,
    /// Steer's keeper is running for this session, see `steer`.
    steered: bool,
    /// What played of a set that is over, by its name, to be kept as one.
    played: Option<(String, MixPlan)>,
}

/// The tracks a queue and its crate hold.
fn held(queue: &[RemoteTrack], aside: &[RemoteTrack]) -> HashSet<i64> {
    queue.iter().chain(aside).map(|track| track.id).collect()
}

/// A device following a session.
struct Following {
    name: String,
    user: (i64, String),
    streams: usize,
}

impl Inner {
    /// The set playing in a room that only its host runs: until it has ended
    /// or been paused for long.
    fn guarded(&self) -> Option<&str> {
        let session = &self.clocked.session;
        session.room.as_ref()?;
        let set = session.set.as_ref().filter(|set| !set.ended)?;
        let left = [self.paused, self.away].into_iter().flatten().any(|since| since.elapsed() >= GUARDED);
        (!left).then_some(set.name.as_str())
    }

    fn may(&self, device: &Device) -> May {
        let Some(room) = &self.clocked.session.room else { return May::All };
        let runs = room.host == Some(device.user_id) || room.speakers.contains(&device.id) || device.scope == Scope::Admin;
        if runs || self.guarded().is_none() {
            May::All
        } else {
            May::Request
        }
    }

    /// Note, after an op by `who`, or by the server itself, whose what is new
    /// in a room is: what the server adds is its host's. `before` is what it
    /// held: a track there already that nobody is known to have added stays
    /// nobody's. An undo gives what it puts back to who had added it.
    fn attribute(&mut self, who: Option<(i64, &str)>, hosts: bool, undoes: bool, before: &HashSet<i64>) {
        let session = &mut self.clocked.session;
        let Some(room) = &mut session.room else { return };
        if let Some((user, _)) = who.filter(|_| hosts) {
            room.host = Some(user);
        }
        let here = held(&session.queue, &session.crate_tracks);
        let gone = &mut self.gone;
        room.added.retain(|&(track, user)| {
            let stays = here.contains(&track);
            if !stays {
                if gone.len() >= GONE_KEPT {
                    gone.clear();
                }
                gone.insert(track, user);
            }
            stays
        });
        if undoes {
            let known: HashSet<i64> = room.added.iter().map(|(track, _)| *track).collect();
            let back = here.iter().filter(|track| !known.contains(track) && !before.contains(track)).filter_map(|track| Some((*track, *gone.get(track)?)));
            room.added.extend(back.collect::<Vec<_>>());
        }
        if let Some(user) = who.map(|(user, _)| user).or(room.host) {
            let known: HashSet<i64> = room.added.iter().map(|(track, _)| *track).collect();
            let mut new: Vec<i64> = here.into_iter().filter(|track| !known.contains(track) && !before.contains(track)).collect();
            new.sort_unstable();
            room.added.extend(new.into_iter().map(|track| (track, user)));
        }
        if let Some((user, name)) = who {
            match room.people.iter_mut().find(|(id, _)| *id == user) {
                Some(known) => known.1 = name.to_string(),
                None => room.people.push((user, name.to_string())),
            }
        }
        let (added, host) = (&room.added, room.host);
        room.people.retain(|(id, _)| host == Some(*id) || added.iter().any(|(_, user)| user == id) || gone.values().any(|user| user == id));
    }

    /// Whether the output of a night is not connected, or says nothing of what
    /// it should be playing, which it then is `quiet` about.
    fn quiet_or_gone(&self) -> Option<bool> {
        let session = &self.clocked.session;
        let output = session.output.filter(|_| session.is_night())?;
        let holds = session.trouble.as_ref().is_some_and(|trouble| trouble.holds_still());
        let quiet = session.playing && !holds && self.heard.is_some_and(|heard| heard.elapsed() >= QUIET);
        let gone = !self.connected.contains_key(&output);
        (gone || quiet).then_some(!gone)
    }

    /// That, as the devices are told: not of a line that is back at once.
    fn away(&self) -> Option<Away> {
        let quiet = self.quiet_or_gone().filter(|quiet| *quiet || self.away.is_some_and(|since| since.elapsed() >= PATIENCE))?;
        let name = self.clocked.session.output.and_then(|output| self.names.get(&output)).cloned().unwrap_or_default();
        Some(Away { name, quiet, paused: self.stood })
    }

    fn devices(&self) -> Vec<Output> {
        let mut devices: Vec<Output> = self
            .connected
            .iter()
            .map(|(&device_id, following)| Output {
                device_id,
                name: following.name.clone(),
            })
            .collect();
        devices.sort_by(|a, b| a.name.cmp(&b.name).then(a.device_id.cmp(&b.device_id)));
        devices
    }
}

/// Held by an event stream for as long as it is open.
pub struct Listening {
    playback: Arc<Playback>,
    device_id: i64,
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.playback.disconnect(self.device_id);
    }
}

/// One version of the session as the event streams send it. Each part is
/// serialised once, by the first stream that needs it, however many devices
/// are listening.
pub struct Published {
    /// Its queue left empty: `queue` holds that.
    session: Session,
    queue: Arc<Queue>,
    /// The change from the queue published before, when this version changed
    /// it.
    splice: Option<Splice>,
    /// The session as JSON either side of its empty queue.
    halves: OnceLock<(String, String)>,
    splice_json: OnceLock<String>,
}

/// One version of the queue, and its JSON.
#[derive(Default)]
struct Queue {
    version: u64,
    tracks: Vec<RemoteTrack>,
    json: OnceLock<String>,
}

impl Published {
    fn new(session: Session, queue: Arc<Queue>, splice: Option<Splice>) -> Self {
        Published {
            session,
            queue,
            splice,
            halves: OnceLock::new(),
            splice_json: OnceLock::new(),
        }
    }

    pub fn queue_version(&self) -> u64 {
        self.queue.version
    }

    /// The update for a stream that last sent the queue at `sent`, as JSON.
    /// The queue goes only when it changed since; as a splice when the app
    /// reads them and has the queue it applies to, whole otherwise.
    pub fn update(&self, you: i64, may: May, sent: Option<u64>, splices: bool) -> String {
        let (head, tail) = self.halves.get_or_init(|| {
            let json = serde_json::to_string(&self.session).unwrap_or_default();
            // The first match is the field itself: no field before it holds
            // text, and a quote inside a string comes out escaped.
            let (head, tail) = json.split_once(r#""queue":[]"#).unwrap_or((&json, ""));
            (format!(r#"{head}"queue":"#), tail.to_string())
        });
        let empty = "[]";
        let (same_queue, splice, queue) = match &self.splice {
            _ if sent == Some(self.queue.version) => (true, None, empty),
            Some(splice) if splices && sent == Some(splice.base) => {
                let json = self.splice_json.get_or_init(|| serde_json::to_string(splice).unwrap_or_default());
                (false, Some(json.as_str()), empty)
            }
            _ => {
                let json = self.queue.json.get_or_init(|| serde_json::to_string(&self.queue.tracks).unwrap_or_default());
                (false, None, json.as_str())
            }
        };
        let splice = splice.map(|json| format!(r#""splice":{json},"#)).unwrap_or_default();
        let may = if may == May::Request { r#""may":"request","# } else { "" };
        format!(r#"{{"you":{you},"same_queue":{same_queue},"digs":true,"rehearses":true,"nights":true,{may}{splice}"session":{head}{queue}{tail}}}"#)
    }
}

impl Playback {
    #[cfg(test)]
    pub fn new() -> Arc<Self> {
        Self::listened(Place::Person(0), None)
    }

    fn listened(place: Place, listens: Option<UnboundedSender<Listen>>) -> Arc<Self> {
        let (published, _) = watch::channel(Arc::new(Published::new(Session::default(), Arc::default(), None)));
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            published,
            place,
            listens,
        })
    }

    /// Take the room as it is kept now: its name and speakers, and on a
    /// server just started who had started the set it was playing.
    fn know(&self, kept: &KeptRoom) {
        let mut inner = self.inner.lock().unwrap();
        let room = &kept.room;
        match &mut inner.clocked.session.room {
            Some(known) if known.name == room.name && known.speakers == room.speakers => return,
            Some(known) => {
                known.name = room.name.clone();
                known.speakers = room.speakers.clone();
            }
            none => *none = Some(InRoom { id: room.id, name: room.name.clone(), speakers: room.speakers.clone(), host: kept.host, ..InRoom::default() }),
        }
        // A device no longer its speaker falls silent.
        if inner.clocked.session.output.is_some_and(|output| !room.speakers.contains(&output)) {
            let version = inner.clocked.session.queue_version;
            let _ = self.apply(&mut inner, Op::Output { device_id: None }, version, 0, None);
        }
        self.publish(&mut inner);
    }

    /// Who the session is played on behalf of, whose likes and history what
    /// Stelly adds goes by: the person's, or a room's host's.
    pub fn acts_for(&self) -> i64 {
        match self.place {
            Place::Person(user) | Place::Device(_, user) => user,
            Place::Room(_) => self.inner.lock().unwrap().clocked.session.room.as_ref().and_then(|room| room.host).unwrap_or(0),
        }
    }

    /// Which keepers the session wants running.
    pub fn wants(&self) -> Wants {
        let inner = self.inner.lock().unwrap();
        let session = &inner.clocked.session;
        Wants { endless: session.endless, mixed: session.mixed, auto: session.auto, steer: session.steer.is_some() }
    }

    /// The room, and who started the set it plays, while one does.
    pub fn host(&self) -> Option<(i64, i64)> {
        let inner = self.inner.lock().unwrap();
        let session = &inner.clocked.session;
        let room = session.room.as_ref().filter(|_| session.set.as_ref().is_some_and(|set| !set.ended))?;
        Some((room.id, room.host?))
    }

    pub fn may(&self, device: &Device) -> May {
        self.inner.lock().unwrap().may(device)
    }

    /// The set someone else runs, as `device` sees it.
    pub fn guarded(&self, device: &Device) -> Option<String> {
        let inner = self.inner.lock().unwrap();
        inner.guarded().filter(|_| inner.may(device) == May::Request).map(str::to_string)
    }

    /// Whether a speaker of this room is connected.
    pub fn is_ready(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.connected.keys().any(|&id| inner.clocked.session.may_sound(id))
    }

    /// The people following a room, its speakers aside, by name.
    pub fn with(&self) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        let mut names: Vec<String> =
            inner.connected.iter().filter(|(&id, _)| !inner.clocked.session.may_sound(id)).map(|(_, following)| following.user.1.clone()).collect();
        names.sort();
        names.dedup();
        names
    }

    /// Play `music`, another session's as it is now, here instead, brought by
    /// `device`: from where it was, on `output`. What was here is replaced.
    /// Refused over anything left to play unless `over`.
    pub fn bring(&self, device: &Device, music: Session, output: Option<i64>, over: bool) -> Result<(), Refused> {
        let mut inner = self.inner.lock().unwrap();
        if inner.may(device) == May::Request {
            return Err(Refused::Guarded(inner.guarded().unwrap_or_default().to_string()));
        }
        if !over && inner.clocked.snapshot().is_busy() {
            return Err(Refused::Busy);
        }
        // Closes the listen there was as a clear does.
        let version = inner.clocked.session.queue_version;
        self.apply(&mut inner, Op::Clear, version, device.id, None)?;
        let here = &inner.clocked.session;
        // One that is gone would sound nothing.
        let kept = here.output.filter(|id| inner.connected.contains_key(id));
        let output = output.or(kept).filter(|&id| here.may_sound(id)).or_else(|| here.claimant(device.id));
        let was = music.room.clone();
        let session = Session {
            version: here.version + 1,
            queue_version: here.queue_version.max(music.queue_version) + 1,
            cue: here.cue + 1,
            devices: here.devices.clone(),
            volume: here.volume.filter(|_| output == here.output),
            reached: here.reached.clone(),
            unheard: Vec::new(),
            chosen: Some(device.id),
            back_to: None,
            back: None,
            playing: music.playing && output.is_some(),
            output,
            undo: Vec::new(),
            undo_top: None,
            undo_len: 0,
            undone: None,
            room: here.room.clone().map(|room| InRoom { added: Vec::new(), people: Vec::new(), ..room }),
            ..music
        };
        inner.clocked = Clocked::new(session);
        inner.asked.clear();
        inner.gone.clear();
        inner.paused = if inner.clocked.session.playing { None } else { Some(Instant::now()) };
        // From one room to another, who added what goes along.
        if let (Some(room), Some(was)) = (&mut inner.clocked.session.room, was) {
            (room.added, room.people) = (was.added, was.people);
        }
        inner.attribute(Some((device.user_id, &device.user)), true, false, &HashSet::new());
        self.publish(&mut inner);
        Ok(())
    }

    /// Fall silent, the queue and the place in it kept.
    pub fn hush(&self) {
        let mut inner = self.inner.lock().unwrap();
        let version = inner.clocked.session.queue_version;
        if self.apply(&mut inner, Op::Output { device_id: None }, version, 0, None).is_ok() {
            self.publish(&mut inner);
        }
    }

    /// Mix the queue, unless it is already: the server's own, for a request.
    pub fn turn_mixed(&self) {
        let mut inner = self.inner.lock().unwrap();
        let version = inner.clocked.session.queue_version;
        if !inner.clocked.session.mixed && self.apply(&mut inner, Op::Mixed { on: true }, version, 0, None).is_ok() {
            self.publish(&mut inner);
        }
    }

    /// Put `op`, what `device` asked for, in as an edit called `label`,
    /// whatever else it may do here: a request the server placed.
    pub fn request(&self, device: &Device, op: Op, label: String, queue_version: u64) -> Result<(), Stale> {
        let mut inner = self.inner.lock().unwrap();
        let who = Some((device.user_id, device.user.as_str()));
        if matches!(op, Op::Crate { .. }) {
            self.apply(&mut inner, op, queue_version, device.id, who)?;
            self.publish(&mut inner);
            return Ok(());
        }
        let session = inner.clocked.snapshot();
        let undo = stelly_core::mix_edit::undo_of(&session, &op, label).ok_or(Stale)?;
        let edits = session.undo_len;
        self.apply(&mut inner, Op::Edit { edit: Box::new(op), undo }, queue_version, device.id, who)?;
        let undo = inner.clocked.session.undo.last().cloned();
        // At the most it keeps, one more leaves as many.
        if inner.clocked.session.undo_len > edits || edits == stelly_core::session::UNDO_KEPT {
            inner.asked.extend(undo.map(|undo| (undo, device.user_id)));
            let still = inner.clocked.session.undo.clone();
            inner.asked.retain(|(undo, _)| still.contains(undo));
        }
        self.publish(&mut inner);
        Ok(())
    }

    /// Apply `op`, telling the tracker what it did to the listen.
    fn apply(&self, inner: &mut Inner, mut op: Op, queue_version: u64, from: i64, who: Option<(i64, &str)>) -> Result<(), Stale> {
        let before = Moment::of(&inner.clocked);
        let in_room = inner.clocked.session.room.is_some();
        // What an undo in a room would undo says whose it was.
        if let (true, Some((_, name)), Op::Edit { undo, .. }) = (in_room, who, &mut op) {
            undo.label = format!("{} ({name})", undo.label);
        }
        let empty = inner.clocked.session.queue.is_empty();
        let restored = matches!(op, Op::Restore { .. });
        // Not for a report, which comes every few seconds and adds nothing.
        let had = if in_room && !matches!(op, Op::Report { .. }) {
            held(&inner.clocked.session.queue, &inner.clocked.session.crate_tracks)
        } else {
            HashSet::new()
        };
        let hosts = matches!(op, Op::Load { .. } | Op::Dig { .. } | Op::Rehearse { .. } | Op::StartSet { .. });
        let back = matches!(op, Op::Back);
        let undoes = matches!(op, Op::Undo);
        let was = (inner.clocked.session.queue_version, inner.clocked.session.crate_tracks.len());
        let ignored = matches!(op, Op::Ended { .. }) && from != 0 && inner.clocked.session.output != Some(from);
        // An edit sent with its undo is the edit, to the tracker too.
        let watched = self.listens.as_ref().filter(|_| !ignored).map(|_| match &op {
            Op::Edit { edit, .. } => (**edit).clone(),
            op => op.clone(),
        });
        inner.clocked.apply(op, queue_version, from)?;
        if let (Some(op), Some(listens)) = (watched, &self.listens) {
            let after = Moment::of(&inner.clocked);
            let (now, unix) = (Instant::now(), unix_now());
            let closed = inner.tracker.observe(0, &op, &before, &after, now, unix);
            let played = match &op {
                Op::Resume { played, .. } | Op::Restore { played, .. } => played.as_slice(),
                _ => &[],
            };
            let queue = &inner.clocked.session.queue;
            let seconds = |id| queue.iter().find(|track| track.id == id).and_then(|track| track.duration).filter(|&seconds| seconds > 0).map(|seconds| seconds as f64);
            for mut listen in inner.untold.settle(closed, played, from, seconds, now, unix) {
                // In a room, whoever put the track in listened to it.
                let whose = match (self.place, &inner.clocked.session.room) {
                    (Place::Person(user) | Place::Device(_, user), _) => Some(user),
                    (Place::Room(_), room) => room.as_ref().and_then(|room| room.added.iter().find(|(track, _)| *track == listen.track_id)).map(|(_, user)| *user),
                };
                if let Some(user) = whose {
                    listen.user_id = user;
                    let _ = listens.send(listen);
                }
            }
        }
        inner.paused = if inner.clocked.session.playing { None } else { inner.paused.or_else(|| Some(Instant::now())) };
        let now = (inner.clocked.session.queue_version, inner.clocked.session.crate_tracks.len());
        if in_room && hosts {
            // A new list is its loader's, whoever had some of it in before.
            if let Some(room) = &mut inner.clocked.session.room {
                room.added.clear();
            }
            inner.attribute(who, true, false, &HashSet::new());
        } else if in_room && back {
            // All of it was somebody's already.
            let all = held(&inner.clocked.session.queue, &inner.clocked.session.crate_tracks);
            inner.attribute(None, false, false, &all);
        } else if in_room && restored {
            // A copy that does not say whose it is, an app's from before
            // rooms or a device's own music, is whoever's device brings it,
            // unless the server knows who started it.
            if was != now && inner.clocked.session.room.as_ref().is_some_and(|room| room.host.is_none()) {
                inner.attribute(who, true, false, &HashSet::new());
            }
        } else if in_room && was != now {
            inner.attribute(who, empty && !inner.clocked.session.queue.is_empty(), undoes, &had);
        }
        Ok(())
    }

    /// Every change from now on, as the devices see them.
    pub fn subscribe(&self) -> watch::Receiver<Arc<Published>> {
        self.published.subscribe()
    }

    /// Become this session's endless keeper, unless one already is.
    pub fn claim_keeper(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        !std::mem::replace(&mut inner.kept, true)
    }

    pub fn release_keeper(&self) {
        self.inner.lock().unwrap().kept = false;
    }

    /// Become this session's mixer, unless one already is.
    pub fn claim_mixer(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        !std::mem::replace(&mut inner.mixed, true)
    }

    pub fn release_mixer(&self) {
        self.inner.lock().unwrap().mixed = false;
    }

    /// Become this session's Auto keeper, unless one already is.
    pub fn claim_auto(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        !std::mem::replace(&mut inner.auto, true)
    }

    pub fn release_auto(&self) {
        self.inner.lock().unwrap().auto = false;
    }

    /// Become this session's Steer keeper, unless one already is.
    pub fn claim_steer(&self) -> bool {
        let mut inner = self.inner.lock().unwrap();
        !std::mem::replace(&mut inner.steered, true)
    }

    pub fn release_steer(&self) {
        self.inner.lock().unwrap().steered = false;
    }

    /// Record that steering `steer` has got as far as track `to`, see
    /// `Op::Steered`, unless another steer is lit by now. Not an edit:
    /// nothing to undo.
    pub fn steered(&self, steer: stelly_core::session::Steer, to: i64) {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.clocked.session.queue_version;
        if inner.clocked.session.steer != Some(steer) {
            return;
        }
        if self.apply(&mut inner, Op::Steered { to }, before, 0, None).is_ok() {
            self.publish(&mut inner);
        }
    }

    /// Lay a mixed queue's runs, its cuts and why, and the tracks whose pick
    /// is set aside over it, see `Op::Mixing`, as laid out from the queue at
    /// `queue_version` playing row `index`. Refused
    /// when the queue or the row playing has moved since, or when a run
    /// would change the way out of a track the stream it carries on is
    /// already at or past, which the player could not hand over from without
    /// a cut, see `MixSegment::open_from`. Whether it holds now.
    pub fn mix(
        &self,
        queue_version: u64,
        index: usize,
        runs: Vec<stelly_core::session::MixRun>,
        why: Vec<(i64, stelly_core::mixing::CutWhy)>,
        unfit: Vec<i64>,
    ) -> bool {
        use stelly_core::session::anchor_of;
        let mut inner = self.inner.lock().unwrap();
        let session = inner.clocked.snapshot();
        if !session.mixed || session.queue_version != queue_version || session.index != index {
            return false;
        }
        if let Some(heard) = session.streamed(index) {
            let at = heard.start + session.position.clamp(0.0, heard.length());
            let open = heard.render.open_from(at);
            let carried = runs.iter().find(|run| anchor_of(run) == heard.anchor() && run.key != heard.render.key);
            let changes = carried.and_then(|run| stelly_core::mix_edit::first_change(&heard.render.plan(), &run.plan()));
            if changes.is_some_and(|first| first < open) {
                return false;
            }
        }
        let cuts: Vec<i64> = why.iter().map(|(track, _)| *track).collect();
        // The same layout again is still said to be for this queue, see
        // `Session::laid_for`.
        let same = session.mixing == runs && session.cuts == cuts && session.cut_why == why && session.unfit == unfit;
        if same && session.laid_for == queue_version {
            return true;
        }
        if self.apply(&mut inner, Op::Mixing { runs, cuts, why, unfit }, queue_version, 0, None).is_err() {
            return false;
        }
        self.publish(&mut inner);
        true
    }

    /// Put an endless queue's next segment at its end, see `Op::Carry`.
    /// Whether the queue changed: it does not when every track was in it
    /// already.
    pub fn carry(&self, tracks: Vec<stelly_core::catalogue::RemoteTrack>, kind: stelly_core::session::GroupKind, parts: Vec<stelly_core::session::Part>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.clocked.session.queue_version;
        // No device made it: the server's own, `0`, is never one's id.
        if self.apply(&mut inner, Op::Carry { tracks, kind, parts }, before, 0, None).is_err() {
            return false;
        }
        let changed = inner.clocked.session.queue_version != before;
        self.publish(&mut inner);
        changed
    }

    /// Make an edit of the server's own, as a keeper does: undone like a
    /// listener's, under `label`, see `undo_of`. `queue_version` is the one
    /// the edit was worked out against. Whether the queue changed: not when it
    /// is stale, or the edit would change nothing.
    pub fn edit(&self, op: Op, label: String, queue_version: u64) -> bool {
        self.edit_if(op, label, queue_version, |_| true)
    }

    /// `edit`, made only when `still` holds of the session as it is when the
    /// edit lands: a keeper's check that what it worked the edit out for
    /// still stands, the track playing not having moved on, say, which
    /// leaves `queue_version` as it was.
    pub fn edit_if(&self, op: Op, label: String, queue_version: u64, still: impl FnOnce(&Session) -> bool) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let session = inner.clocked.snapshot();
        if !still(&session) {
            return false;
        }
        let Some(undo) = stelly_core::mix_edit::undo_of(&session, &op, label) else { return false };
        let before = session.queue_version;
        if self.apply(&mut inner, Op::Edit { edit: Box::new(op), undo }, queue_version, 0, None).is_err() {
            return false;
        }
        let changed = inner.clocked.session.queue_version != before;
        self.publish(&mut inner);
        changed
    }

    /// Put an endless queue's mix carried on in place of what is left of mix
    /// `group`, see `Op::Section`: `mix` is its new plan and render, `tracks`
    /// its rows, and `changed` the first of its tracks whose way out differs
    /// from the old plan's, whose key was `old_key`. Refused when the mix has
    /// been edited meanwhile, or the stream has got to where the two differ,
    /// which the new one would cut into. Whether it landed.
    pub fn rejoin(&self, group: u64, old_key: &str, changed: usize, tracks: Vec<RemoteTrack>, mix: stelly_core::session::MixSegment) -> bool {
        use stelly_core::session::GroupKind;
        let mut inner = self.inner.lock().unwrap();
        let session = inner.clocked.snapshot();
        let old = session.groups.iter().find(|candidate| candidate.id == group).and_then(|group| match &group.kind {
            GroupKind::Mix(old) if old.key == old_key => Some(old.clone()),
            _ => None,
        });
        let Some(old) = old else { return false };
        if session.mix_open_from(group, &old).is_none_or(|open| open > changed) {
            return false;
        }
        let played = (session.index + 1).min(session.queue.len());
        let played: std::collections::HashSet<i64> = session.queue[..played].iter().map(|track| track.id).collect();
        let tracks = tracks.into_iter().filter(|track| !played.contains(&track.id)).collect();
        let before = session.queue_version;
        let op = Op::Section { tracks, kind: GroupKind::Mix(mix), replace: Some(group), put: None };
        if self.apply(&mut inner, op, before, 0, None).is_err() {
            return false;
        }
        self.publish(&mut inner);
        true
    }

    pub fn snapshot(&self) -> Session {
        self.inner.lock().unwrap().clocked.snapshot()
    }

    pub fn command(&self, device: &Device, mut command: Command) -> Result<(), Refused> {
        let mut inner = self.inner.lock().unwrap();

        // Someone else's set: one's own request may be undone while it is
        // the last change, and that is all.
        if inner.may(device) == May::Request {
            let theirs = inner.asked.iter().any(|(undo, user)| *user == device.user_id && inner.clocked.session.undo.last() == Some(undo));
            if !(command.op.within(May::Request) && theirs) {
                return Err(Refused::Guarded(inner.guarded().unwrap_or_default().to_string()));
            }
        }

        // The picker only offers connected devices, but it can be out of date
        // by the time the choice lands. Refused rather than ignored, so the
        // device that asked catches up instead of showing an output that
        // nothing is playing on.
        if let stelly_core::session::Op::Output {
            device_id: Some(target),
        } = command.op
        {
            if !inner.connected.contains_key(&target) || !inner.clocked.session.may_sound(target) {
                return Err(Refused::Stale);
            }
        }

        // Given up on by its device, which has done more since.
        if command.stamp.is_some_and(|stamp| !inner.clocked.session.reaches(device.id, &stamp)) {
            return Ok(());
        }
        if let Some(stamp) = command.stamp {
            inner.untold.take(device.id, stamp.run, &mut command.op);
        }
        inner.clocked.session.hears(device.id, &command.op, command.stamp.and_then(|stamp| stamp.seen));
        inner.names.insert(device.id, device.name.clone());
        // Pressed on an app that knows nothing of `away`, or it would have
        // asked: it plays there, as nothing else does.
        let session = &inner.clocked.session;
        let left = inner.away.is_some_and(|since| since.elapsed() >= GRACE);
        if left && !session.playing && matches!(command.op, Op::Play) {
            if let Some(here) = session.claimant(device.id).filter(|here| Some(*here) != session.output && inner.connected.contains_key(here)) {
                self.apply(&mut inner, Op::Output { device_id: Some(here) }, command.queue_version, device.id, None)?;
            }
        }
        let was = (inner.clocked.session.output, inner.clocked.session.cue, inner.clocked.session.playing);

        let who = Some((device.user_id, device.user.as_str()));
        let restores = matches!(command.op, Op::Restore { .. });
        let replaces = matches!(command.op, Op::StartSet { .. });
        // The set on, which this may end or put something else in place of.
        let session = &inner.clocked.session;
        let on = session.set.as_ref().is_some_and(|set| !set.ended) && !matches!(command.op, Op::Report { .. });
        let night = on.then(|| session.clone());
        self.apply(&mut inner, command.op, command.queue_version, device.id, who)?;
        let session = &inner.clocked.session;
        if session.output == Some(device.id) || (session.output, session.cue, session.playing) != was {
            inner.heard = Some(Instant::now());
        }
        let session = &inner.clocked.session;
        let played = match (&session.set, night) {
            // Over while this server was away, on the device that played it.
            (Some(set), None) if restores && set.kept.is_none() => session.as_played(),
            (Some(set), Some(_)) if set.ended => session.as_played(),
            (Some(_), Some(night)) if replaces => night.played_so_far(),
            (None, Some(night)) => night.played_so_far(),
            _ => None,
        };
        // One track is no set.
        inner.played = played.filter(|(_, plan)| plan.tracks.len() > 1).or(inner.played.take());
        self.publish(&mut inner);
        Ok(())
    }

    /// What played of a set that is over and is not kept yet, given out once.
    pub fn take_played(&self) -> Option<(String, MixPlan)> {
        self.inner.lock().unwrap().played.take()
    }

    /// What played is kept as set `id`, called `name`: said of the set that is
    /// over, if it is still there and played `tracks`.
    pub fn kept(&self, id: i64, name: String, tracks: &[i64]) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(set) = inner.clocked.session.set.as_mut().filter(|set| set.ended && set.played == tracks) {
            set.kept = Some(KeptAs { id, name });
            inner.clocked.session.version += 1;
            self.publish(&mut inner);
        }
    }

    /// Start listening for `device`. The returned guard stops it when dropped.
    pub fn connect(self: &Arc<Self>, device: &Device) -> (watch::Receiver<Arc<Published>>, Listening) {
        let mut inner = self.inner.lock().unwrap();
        // Opened again the next day, it would sound by itself in the room. One
        // that had only lost its line plays on, and says so.
        let since = inner.away_at;
        let left = inner.away.is_some() && unix_now() - since >= LEFT_ON;
        let session = &inner.clocked.session;
        if left && session.output == Some(device.id) && session.playing && !inner.connected.contains_key(&device.id) {
            let queue_version = session.queue_version;
            if self.apply(&mut inner, Op::Pause, queue_version, 0, None).is_ok() {
                inner.clocked.session.away_since = Some(since);
            }
        }
        inner
            .connected
            .entry(device.id)
            .or_insert_with(|| Following { name: device.name.clone(), user: (device.user_id, device.user.clone()), streams: 0 })
            .streams += 1;
        inner.names.insert(device.id, device.name.clone());
        self.publish(&mut inner);

        let mut receiver = self.published.subscribe();
        // So the first `changed` resolves at once and the stream opens with
        // the whole session.
        receiver.mark_changed();

        let guard = Listening {
            playback: self.clone(),
            device_id: device.id,
        };
        (receiver, guard)
    }

    fn disconnect(self: &Arc<Self>, device_id: i64) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(following) = inner.connected.get_mut(&device_id) {
            following.streams -= 1;
            if following.streams == 0 {
                inner.connected.remove(&device_id);
            }
        }
        self.publish(&mut inner);

        if inner.clocked.session.output == Some(device_id)
            && !inner.connected.contains_key(&device_id)
        {
            let playback = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(PATIENCE).await;
                playback.look();
                tokio::time::sleep(GRACE - PATIENCE).await;
                playback.release(device_id);
            });
        }
    }

    /// Say it when the output of a night has gone quiet since, or is back.
    pub fn look(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.away() != inner.clocked.session.away {
            self.publish(&mut inner);
        }
    }

    /// Let go of an output that has not come back. The position stays, so
    /// whichever device plays next picks up where it went quiet. Not of a
    /// night's, which may play on there without its line: that is said, and
    /// someone there decides, see `Session::out_of_reach`.
    fn release(&self, device_id: i64) {
        let mut inner = self.inner.lock().unwrap();
        if inner.connected.contains_key(&device_id) || inner.clocked.session.output != Some(device_id) {
            return;
        }
        inner.tracker.leaves();
        if inner.clocked.session.is_night() {
            // The clock runs on, and nobody knows whether the song does.
            let ago = inner.away.map_or(Duration::ZERO, |since| since.elapsed());
            let position = inner.clocked.position() - ago.as_secs_f64();
            inner.tracker.stops_at(position, Instant::now().checked_sub(ago).unwrap_or_else(Instant::now));
            return;
        }
        let queue_version = inner.clocked.session.queue_version;
        let released = self.apply(&mut inner, Op::Output { device_id: None }, queue_version, device_id, None);
        if released.is_ok() {
            self.publish(&mut inner);
        }
    }

    /// Hand the streams the session as it is now. Only a changed queue is
    /// copied: a position report every few seconds used to copy it whole
    /// here, under the lock, and again for every listening device.
    fn publish(&self, inner: &mut Inner) {
        inner.clocked.session.devices = inner.devices();
        let out = inner.quiet_or_gone().is_some();
        inner.stood = out && !inner.clocked.session.playing && (inner.away.is_none() || inner.stood);
        if out && inner.away.is_none() {
            inner.away_at = unix_now();
        }
        inner.away = out.then(|| inner.away.unwrap_or_else(Instant::now));
        inner.clocked.session.away = inner.away();
        let mut splice = None;
        if inner.queue.version != inner.clocked.session.queue_version {
            let tracks = inner.clocked.session.queue.clone();
            splice = Some(Splice::between(inner.queue.version, &inner.queue.tracks, &tracks));
            inner.queue = Arc::new(Queue {
                version: inner.clocked.session.queue_version,
                tracks,
                json: OnceLock::new(),
            });
        }

        // The snapshot without its queue, taken out and put back rather than
        // copied.
        let position = inner.clocked.position();
        let queue = std::mem::take(&mut inner.clocked.session.queue);
        let mut session = inner.clocked.session.clone();
        inner.clocked.session.queue = queue;
        session.position = position;

        self.published.send_replace(Arc::new(Published::new(session, inner.queue.clone(), splice)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::api::Scope;
    use stelly_core::session::{Op, Part, Update};

    fn device(id: i64) -> Device {
        Device {
            id,
            name: format!("device {id}"),
            scope: Scope::Play,
            created_at: String::new(),
            last_seen: None,
            user_id: 1,
            user: String::new(),
        }
    }

    fn tracks(ids: std::ops::Range<i64>) -> Vec<RemoteTrack> {
        ids.map(|id| RemoteTrack { id, title: format!("\"queue\":[] {id}"), ..Default::default() })
            .collect()
    }

    fn command(playback: &Playback, op: Op) {
        let queue_version = playback.snapshot().queue_version;
        playback.command(&device(1), Command { queue_version, op, stamp: None }).unwrap();
    }

    /// What a stream sends next, read the way the app reads it.
    fn next(receiver: &mut watch::Receiver<Arc<Published>>, sent: &mut Option<u64>, splices: bool) -> Update {
        let published = receiver.borrow_and_update().clone();
        let update = published.update(1, May::All, *sent, splices);
        *sent = Some(published.queue_version());
        serde_json::from_str(&update).unwrap()
    }

    fn person(id: i64, user_id: i64, user: &str) -> Device {
        Device { user_id, user: user.into(), ..device(id) }
    }

    const SPEAKER: i64 = 9;

    /// The living room, its speaker and two phones following it.
    fn room(sessions: &Sessions) -> (Arc<Playback>, Device, Device, Vec<Listening>) {
        let kept = KeptRoom { room: stelly_core::api::Room { id: 1, name: "Living room".into(), speakers: vec![SPEAKER], people: vec![], home: true }, host: None, addresses: vec![] };
        let playback = sessions.room(&kept);
        let (sam, lou) = (person(1, 1, "Sam"), person(2, 2, "Lou"));
        let speaker = person(SPEAKER, 3, "House");
        let streams = [&sam, &lou, &speaker].map(|device| playback.connect(device).1).into();
        (playback, sam, lou, streams)
    }

    fn send(playback: &Playback, device: &Device, op: Op) -> Result<(), Refused> {
        let queue_version = playback.snapshot().queue_version;
        playback.command(device, Command { queue_version, op, stamp: None })
    }

    fn set() -> Op {
        let pieces = vec![stelly_core::session::SetPiece { tracks: tracks(0..4), kind: None }];
        let playing = stelly_core::session::Playing { name: "Friday".into(), ..Default::default() };
        Op::StartSet { playing, pieces, at: 0, locked: vec![] }
    }

    #[test]
    fn what_played_of_a_set_is_given_out_once_however_it_ended() {
        use stelly_core::session::Ends;
        let played = |ops: Vec<Op>| {
            let playback = Playback::new();
            for op in std::iter::once(set()).chain(ops) {
                command(&playback, op);
            }
            let given = playback.take_played().map(|(name, plan)| (name, plan.tracks));
            assert_eq!(playback.take_played().map(|(name, _)| name), None);
            (playback, given)
        };
        let two = |more: Op| vec![Op::Ended { index: 0 }, more];
        let friday = |tracks: &[i64]| Some(("Friday as played".to_string(), tracks.to_vec()));
        let load = Op::Load { tracks: tracks(8..9), index: 0, group: None, what: None, on: false };
        for over in [Op::EndNight { when: Ends::Now }, Op::EndSet, load, Op::Clear, set()] {
            assert_eq!(played(two(over.clone())).1, friday(&[0, 1]), "{over:?}");
        }
        assert_eq!(played((0..4).map(|index| Op::Ended { index }).collect()).1, friday(&[0, 1, 2, 3]), "played out");
        assert_eq!(played(vec![Op::EndNight { when: Ends::Now }]).1, None, "one track is no set");
        assert_eq!(played(two(Op::Pause)).1, None, "still on");

        // It says what it is kept as, once, and only of that set.
        let (playback, given) = played(two(Op::EndNight { when: Ends::Now }));
        playback.kept(7, "Friday as played".into(), &given.unwrap().1);
        let kept = playback.snapshot().set.unwrap().kept.unwrap();
        assert_eq!((kept.id, kept.name.as_str()), (7, "Friday as played"));
        command(&playback, Op::Play);
        assert!(playback.take_played().is_none());
        // Told by its device after the server was away, it is kept too, but
        // not again.
        let mut over = playback.snapshot();
        let restored = |session: Session| {
            let playback = Playback::new();
            command(&playback, Op::Restore { session: Box::new(session), over: false, played: vec![] });
            playback.take_played().map(|(_, plan)| plan.tracks)
        };
        assert_eq!(restored(over.clone()), None);
        over.set.as_mut().unwrap().kept = None;
        assert_eq!(restored(over), Some(vec![0, 1]));
    }

    #[tokio::test]
    async fn a_device_has_a_session_of_its_own_beside_its_persons() {
        let sessions = Sessions::default();
        let (phone, laptop) = (person(1, 1, "Sam"), person(2, 1, "Sam"));
        let ours = sessions.of(1);
        let _laptop = ours.connect(&laptop).1;
        send(&ours, &laptop, set()).unwrap();
        let before = ours.snapshot();
        let own = sessions.alone(&phone);
        let _phone = own.connect(&phone).1;
        send(&own, &phone, Op::Load { tracks: tracks(8..9), index: 0, group: None, what: None, on: false }).unwrap();
        assert_eq!((own.snapshot().output, own.snapshot().playing, own.acts_for()), (Some(1), true, 1));
        let after = ours.snapshot();
        assert_eq!((after.version, after.playing, after.output, after.set), (before.version, true, Some(2), before.set));
        // Nor can the night be sent to it, or its sound to another device.
        assert_eq!(send(&ours, &laptop, Op::Output { device_id: Some(1) }), Err(Refused::Stale));
        assert_eq!(send(&own, &phone, Op::Output { device_id: Some(2) }), Err(Refused::Stale));
        assert!(!Arc::ptr_eq(&own, &sessions.alone(&laptop)));
    }

    #[tokio::test]
    async fn a_room_is_everyones_and_says_who_added_what() {
        let sessions = Sessions::default();
        let (room, sam, lou, _streams) = room(&sessions);
        send(&room, &sam, Op::Load { tracks: tracks(0..2), index: 0, group: None, what: None, on: false }).unwrap();
        send(&room, &lou, Op::Append { tracks: tracks(2..3), group: None }).unwrap();
        let session = room.snapshot();
        assert_eq!((session.output, session.playing), (Some(SPEAKER), true));
        let of = session.room.clone().unwrap();
        assert_eq!([0, 1, 2].map(|track| of.adder(track).unwrap().to_string()), ["Sam", "Sam", "Lou"]);
        assert_eq!((of.host, room.acts_for(), room.with()), (Some(1), 1, vec!["Lou".to_string(), "Sam".into()]));
        // What Stelly adds is on behalf of who started the list.
        assert!(room.carry(tracks(5..6), stelly_core::session::GroupKind::Added, vec![]));
        assert_eq!(room.snapshot().room.unwrap().adder(5), Some("Sam"));
        send(&room, &lou, Op::Step { delta: 1 }).unwrap();
        assert!(sessions.of(1).snapshot().queue.is_empty(), "their own queues are not touched");
        // Taken out by Lou and put back, it is Sam's still.
        let undo = stelly_core::mix_edit::undo_of(&room.snapshot(), &Op::Remove { at: 3 }, "drop 5".into()).unwrap();
        send(&room, &lou, Op::Edit { edit: Box::new(Op::Remove { at: 3 }), undo }).unwrap();
        assert_eq!(room.snapshot().room.unwrap().adder(5), None);
        send(&room, &lou, Op::Undo).unwrap();
        assert_eq!(room.snapshot().room.unwrap().adder(5), Some("Sam"));
        // The same tracks loaded by Lou are Lou's.
        send(&room, &lou, Op::Load { tracks: tracks(0..2), index: 0, group: None, what: None, on: false }).unwrap();
        let of = room.snapshot().room.unwrap();
        assert_eq!((of.host, of.adder(0), of.adder(1)), (Some(2), Some("Lou"), Some("Lou")));
    }

    #[tokio::test]
    async fn what_comes_back_after_a_dig_is_still_whose_it_was() {
        let sessions = Sessions::default();
        let (room, sam, lou, _streams) = room(&sessions);
        send(&room, &sam, Op::Load { tracks: tracks(0..2), index: 0, group: None, what: None, on: false }).unwrap();
        send(&room, &lou, Op::Append { tracks: tracks(2..3), group: None }).unwrap();
        let recipe = stelly_core::api::Recipe::Other;
        send(&room, &lou, Op::Dig { tracks: tracks(5..7), parts: vec![], name: "New to you".into(), recipe }).unwrap();
        let of = room.snapshot().room.unwrap();
        assert_eq!((of.host, of.adder(5)), (Some(2), Some("Lou")));
        send(&room, &lou, Op::Back).unwrap();
        let of = room.snapshot().room.unwrap();
        assert_eq!([0, 1, 2].map(|track| of.adder(track).map(str::to_string)), [Some("Sam".into()), Some("Sam".into()), Some("Lou".into())]);
        assert_eq!((of.host, of.adder(5)), (Some(1), None));
    }

    #[tokio::test]
    async fn someone_elses_set_takes_requests_and_nothing_else() {
        let sessions = Sessions::default();
        let (room, sam, lou, _streams) = room(&sessions);
        send(&room, &sam, set()).unwrap();
        assert_eq!((room.may(&lou), room.may(&sam), room.host()), (May::Request, May::All, Some((1, 1))));
        let guarded = Err(Refused::Guarded("Friday".into()));
        for op in [Op::Pause, Op::Clear, Op::Step { delta: 1 }, Op::Volume { level: 0.1 }, Op::EndSet, Op::Undo, Op::Load { tracks: tracks(7..8), index: 0, group: None, what: None, on: false }] {
            assert_eq!(send(&room, &lou, op.clone()), guarded, "{op:?}");
        }
        assert!(room.bring(&lou, Session { queue: tracks(7..8), ..Session::default() }, None, true).is_err());
        // The speaker and an admin device run it too.
        assert_eq!(room.may(&person(SPEAKER, 3, "House")), May::All);
        assert_eq!(room.may(&Device { scope: Scope::Admin, ..lou.clone() }), May::All);
        // Lou's request goes in, and only Lou's is Lou's to undo.
        let version = room.snapshot().queue_version;
        let place = |id| Op::Place { track: tracks(id..id + 1).remove(0), at: 2, replace: false };
        room.request(&lou, place(8), "request 8".into(), version).unwrap();
        assert!(room.snapshot().holds(8));
        assert_eq!(room.snapshot().undo_top.as_deref(), Some("request 8 (Lou)"));
        // Asked twice, both are Lou's to take back, the last first.
        room.request(&lou, place(9), "request 9".into(), room.snapshot().queue_version).unwrap();
        send(&room, &lou, Op::Undo).unwrap();
        send(&room, &lou, Op::Undo).unwrap();
        assert!(!room.snapshot().holds(8) && !room.snapshot().holds(9));
        assert_eq!(send(&room, &lou, Op::Undo), guarded);
        // Paused, it is still Sam's; ended, anyone's.
        send(&room, &sam, Op::Pause).unwrap();
        assert_eq!(room.may(&lou), May::Request);
        room.inner.lock().unwrap().paused = Instant::now().checked_sub(GUARDED);
        assert_eq!(room.may(&lou), May::All, "left paused for an hour");
        send(&room, &sam, Op::Play).unwrap();
        assert_eq!(room.may(&lou), May::Request);
        send(&room, &sam, Op::EndSet).unwrap();
        send(&room, &lou, Op::Clear).unwrap();
    }

    #[tokio::test]
    async fn music_brought_to_a_room_goes_on_there_and_stays_in_ones_queue() {
        let sessions = Sessions::default();
        let (room, sam, _, _streams) = room(&sessions);
        let own = sessions.of(1);
        send(&own, &sam, Op::Load { tracks: tracks(0..3), index: 1, group: None, what: None, on: false }).unwrap();
        send(&own, &sam, Op::Seek { position: 42.0 }).unwrap();
        room.bring(&sam, own.snapshot(), None, false).unwrap();
        assert_eq!(room.bring(&sam, own.snapshot(), None, false), Err(Refused::Busy));
        own.hush();
        let (there, here) = (room.snapshot(), own.snapshot());
        assert_eq!((there.index, there.playing, there.output), (1, true, Some(SPEAKER)));
        assert!((there.position - 42.0).abs() < 1.0);
        assert_eq!(there.room.unwrap().adder(2), Some("Sam"));
        assert_eq!((here.queue.len(), here.index, here.playing, here.output, here.room), (3, 1, false, None, None));
        // And back: the room's name does not come along.
        own.bring(&sam, room.snapshot(), Some(sam.id), true).unwrap();
        let back = own.snapshot();
        assert_eq!((back.output, back.playing, back.room), (Some(sam.id), true, None));
    }

    #[tokio::test]
    async fn music_brought_back_is_not_left_with_an_output_that_is_gone() {
        let playback = Playback::new();
        let (first, phone) = (device(1), device(2));
        let (_, speaks) = playback.connect(&first);
        let (_, _follows) = playback.connect(&phone);
        let load = Op::Load { tracks: tracks(0..2), index: 0, group: None, what: None, on: false };
        send(&playback, &first, load).unwrap();
        let music = playback.snapshot();
        playback.bring(&phone, music.clone(), None, true).unwrap();
        assert_eq!(playback.snapshot().output, Some(1), "there, it is kept");
        drop(speaks);
        playback.bring(&phone, music, None, true).unwrap();
        assert_eq!((playback.snapshot().output, playback.snapshot().playing), (Some(2), true));
    }

    #[tokio::test]
    async fn a_room_whose_speaker_changes_falls_silent_and_keeps_its_queue() {
        let sessions = Sessions::default();
        let (room, sam, _, _streams) = room(&sessions);
        send(&room, &sam, Op::Load { tracks: tracks(0..3), index: 0, group: None, what: None, on: false }).unwrap();
        let kept = KeptRoom { room: stelly_core::api::Room { id: 1, name: "Salon".into(), speakers: vec![10], ..Default::default() }, host: None, addresses: vec![] };
        assert!(Arc::ptr_eq(&sessions.room(&kept), &room));
        let session = room.snapshot();
        assert_eq!((session.output, session.playing, session.queue.len()), (None, false, 3));
        assert_eq!((session.room.as_ref().unwrap().name.as_str(), room.is_ready()), ("Salon", false));
        // A server started again in the middle of a set knows whose it was,
        // but not who added what, when the speaker's copy does not say: what
        // Lou adds next is all that is Lou's.
        let again = Sessions::default().room(&KeptRoom { host: Some(1), ..kept });
        assert_eq!(again.acts_for(), 1);
        let speaker = person(10, 3, "House");
        let _stream = again.connect(&speaker);
        let copy = Session { room: None, output: Some(10), playing: true, ..session.clone() };
        send(&again, &speaker, Op::Restore { session: Box::new(copy), over: false, played: vec![] }).unwrap();
        send(&again, &person(2, 2, "Lou"), Op::Append { tracks: tracks(7..8), group: None }).unwrap();
        assert_eq!((again.acts_for(), again.snapshot().room.unwrap().added), (1, vec![(7, 2)]));
    }

    #[tokio::test]
    async fn a_server_edit_is_undone_first_and_says_so() {
        let playback = Playback::new();
        command(&playback, Op::Load { tracks: tracks(0..6), index: 0, group: None, what: None, on: false });
        command(&playback, Op::Pause);
        // A device's edit, undoable, then the server's.
        let remove = |at| Op::Remove { at };
        let version = playback.snapshot().queue_version;
        let undo = stelly_core::mix_edit::undo_of(&playback.snapshot(), &remove(4), "drop 4".into()).unwrap();
        playback.command(&device(1), Command { queue_version: version, op: Op::Edit { edit: Box::new(remove(4)), undo }, stamp: None }).unwrap();
        let version = playback.snapshot().queue_version;
        assert!(playback.edit(remove(2), "Auto replaced 2".into(), version));
        assert_eq!(playback.snapshot().undo_top.as_deref(), Some("Auto replaced 2"));
        let ids = |playback: &Playback| playback.snapshot().queue.iter().map(|track| track.id).collect::<Vec<_>>();
        assert_eq!(ids(&playback), vec![0, 1, 3, 5]);
        command(&playback, Op::Undo);
        assert_eq!(ids(&playback), vec![0, 1, 2, 3, 5]);
        assert_eq!(playback.snapshot().undo_top.as_deref(), Some("drop 4"));
    }

    #[tokio::test]
    async fn a_server_edit_whose_check_fails_changes_nothing() {
        let playback = Playback::new();
        command(&playback, Op::Load { tracks: tracks(0..6), index: 0, group: None, what: None, on: false });
        let before = playback.snapshot();
        assert!(!playback.edit_if(Op::Remove { at: 4 }, "drop 4".into(), before.queue_version, |now| now.index == 1));
        assert_eq!((playback.snapshot().queue, playback.snapshot().undo_len), (before.queue.clone(), 0));
        assert!(playback.edit_if(Op::Remove { at: 4 }, "drop 4".into(), before.queue_version, |now| now.index == 0));
        assert_eq!(playback.snapshot().queue.len(), 5);
    }

    #[tokio::test]
    async fn a_stale_server_edit_changes_nothing() {
        let playback = Playback::new();
        command(&playback, Op::Load { tracks: tracks(0..6), index: 0, group: None, what: None, on: false });
        let stale = playback.snapshot().queue_version;
        command(&playback, Op::Remove { at: 5 });
        let before = playback.snapshot();
        assert!(!playback.edit(Op::Remove { at: 2 }, "Auto replaced 2".into(), stale));
        let same = |playback: &Playback| {
            let now = playback.snapshot();
            (now.queue_version, now.queue, now.undo_len)
        };
        let kept = (before.queue_version, before.queue.clone(), before.undo_len);
        assert_eq!(same(&playback), kept);
        // An edit that would change nothing is not applied either.
        assert!(!playback.edit(Op::Remove { at: 0 }, "drop 0".into(), before.queue_version));
        assert_eq!(same(&playback), kept);
    }

    #[tokio::test]
    async fn the_session_tells_each_listen_as_it_ends() {
        let (listens, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let sessions = Sessions::recording(listens);
        let playback = sessions.of(1);
        let (_receiver, _listening) = playback.connect(&device(1));
        command(&playback, Op::Load { tracks: tracks(0..3), index: 0, group: None, what: None, on: false });
        command(&playback, Op::Play);
        command(&playback, Op::Step { delta: 1 });
        let listen = heard.try_recv().unwrap();
        assert_eq!((listen.user_id, listen.track_id, listen.device_id), (1, 0, Some(1)));
        assert_eq!(listen.ended, crate::listens::Ended::Skipped);
        command(&playback, Op::Clear);
        let listen = heard.try_recv().unwrap();
        assert_eq!((listen.track_id, listen.ended), (1, crate::listens::Ended::Stopped));
        assert!(heard.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_stream_sends_the_queue_only_when_it_changed() {
        let playback = Playback::new();
        let (mut receiver, _listening) = playback.connect(&device(1));
        command(&playback, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
        command(&playback, Op::Pause);
        let mut sent = None;

        // Joining: everything, as an app from before splices reads it too.
        let update = next(&mut receiver, &mut sent, true);
        assert!(!update.same_queue && update.splice.is_none());
        assert_eq!(update.session, Session { chosen: None, ..playback.snapshot() });

        command(&playback, Op::Seek { position: 4.0 });
        let update = next(&mut receiver, &mut sent, true);
        assert!(update.same_queue && update.session.queue.is_empty());
        assert_eq!(update.session.position, 4.0);

        command(&playback, Op::Append { tracks: tracks(5..6), group: None });
        let update = next(&mut receiver, &mut sent, true);
        let splice = update.splice.unwrap();
        assert_eq!((splice.at, splice.removed, splice.tracks), (5, 0, tracks(5..6)));
        assert!(update.session.queue.is_empty());
    }

    #[tokio::test]
    async fn an_app_without_splices_gets_what_it_always_did() {
        let playback = Playback::new();
        let (mut receiver, _listening) = playback.connect(&device(1));
        command(&playback, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
        command(&playback, Op::Pause);
        let mut sent = None;
        next(&mut receiver, &mut sent, false);

        for (op, same_queue) in [(Op::Seek { position: 2.0 }, true), (Op::Remove { at: 3 }, false)] {
            command(&playback, op);
            let published = receiver.borrow_and_update().clone();
            let mut session = playback.snapshot();
            if same_queue {
                session.queue = Vec::new();
            }
            let old = serde_json::to_string(&Update { you: 1, same_queue, splice: None, may: May::All, digs: true, rehearses: true, nights: true, session }).unwrap();
            assert_eq!(published.update(1, May::All, sent, false), old);
            sent = Some(published.queue_version());
        }
    }

    #[tokio::test]
    async fn the_devices_hear_what_an_undo_would_undo_not_how() {
        use stelly_core::session::Undo;
        let playback = Playback::new();
        let (mut receiver, _listening) = playback.connect(&device(1));
        command(&playback, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
        let back = vec![Op::Place { track: tracks(3..4).remove(0), at: 3, replace: false }];
        let undo = Undo { label: "drop three".into(), ops: back, expect: vec![(3, 4)], marks: Default::default() };
        command(&playback, Op::Edit { edit: Box::new(Op::Remove { at: 3 }), undo });
        let published = receiver.borrow_and_update().clone();
        let json: serde_json::Value = serde_json::from_str(&published.update(1, May::All, None, true)).unwrap();
        let session = &json["session"];
        assert!(session.get("undo").is_none(), "the entries stay on the server");
        assert_eq!((session["undo_top"].as_str(), session["undo_len"].as_u64()), (Some("drop three"), Some(1)));
        // Asked whole, the same.
        let whole = serde_json::to_value(playback.snapshot()).unwrap();
        assert!(whole.get("undo").is_none() && whole["undo_top"] == "drop three");
        // The server undoes it from the entries it kept.
        command(&playback, Op::Undo);
        let snapshot = playback.snapshot();
        assert_eq!(snapshot.queue.len(), 5);
        assert_eq!((snapshot.undo_top, snapshot.undo_len), (None, 0));
    }

    #[tokio::test]
    async fn a_stream_that_missed_a_queue_gets_it_whole() {
        let playback = Playback::new();
        let (mut receiver, _listening) = playback.connect(&device(1));
        command(&playback, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
        let mut sent = None;
        next(&mut receiver, &mut sent, true);

        // Two changes before the stream gets to look: the splice is from the
        // one in between, which it never sent.
        command(&playback, Op::Remove { at: 4 });
        command(&playback, Op::Remove { at: 3 });
        let update = next(&mut receiver, &mut sent, true);
        assert!(update.splice.is_none() && !update.same_queue);
        assert_eq!(update.session.queue, tracks(0..3));
    }

    /// A command of `from`'s run, its `number`th, made knowing version `seen`.
    fn stamped(playback: &Playback, from: i64, number: u64, seen: u64, op: Op) {
        let queue_version = playback.snapshot().queue_version;
        let stamp = Some(stelly_core::session::Stamp { run: 1, number, seen: Some(seen) });
        playback.command(&device(from), Command { queue_version, op, stamp }).unwrap();
    }

    fn back(track: i64, position: f64) -> Op {
        Op::Resume { track, index: track as usize, position, playing: true, row: Some(Box::new(tracks(track..track + 1).remove(0))), played: vec![], over: false }
    }

    #[test]
    fn a_command_carried_out_late_is_left_out_once_a_later_one_was() {
        let playback = Playback::new();
        stamped(&playback, 1, 1, 0, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
        let seen = playback.snapshot().version;
        stamped(&playback, 1, 6, seen, back(2, 40.0));
        for (number, op) in [(3, Op::Ended { index: 2 }), (4, Op::Step { delta: 1 }), (5, Op::Report { index: 2, playing: true, position: 3.0, trouble: None }), (6, Op::Step { delta: 1 })] {
            stamped(&playback, 1, number, seen, op);
        }
        let session = playback.snapshot();
        assert_eq!((session.index, session.position.round()), (2, 40.0));
        let reached = |device| session.reached.iter().find(|reached| reached.device == device).map(|reached| reached.number);
        assert_eq!((reached(1), reached(2)), (Some(6), None));
        // Another run of the app counts afresh.
        let stamp = Some(stelly_core::session::Stamp { run: 2, number: 1, seen: None });
        playback.command(&device(1), Command { queue_version: 0, op: Op::Pause, stamp }).unwrap();
        assert!(!playback.snapshot().playing);
    }

    #[test]
    fn what_others_asked_while_the_output_was_cut_off_is_done_from_where_it_is() {
        let asks = |ops: Vec<Op>| {
            let playback = Playback::new();
            stamped(&playback, 1, 1, 0, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
            let seen = playback.snapshot().version;
            stamped(&playback, 1, 2, seen, Op::Report { index: 0, playing: true, position: 9.0, trouble: None });
            for (n, op) in ops.into_iter().enumerate() {
                stamped(&playback, 2, n as u64 + 1, 0, op);
            }
            stamped(&playback, 1, 9, seen, back(2, 40.0));
            // Said again, as its answer may be lost: the same.
            stamped(&playback, 1, 10, seen, back(2, 40.0));
            let session = playback.snapshot();
            (session.current().unwrap().id, session.position.round(), session.playing)
        };
        assert_eq!(asks(vec![]), (2, 40.0, true));
        assert_eq!(asks(vec![Op::Step { delta: 1 }]), (3, 0.0, true));
        assert_eq!(asks(vec![Op::Pause]), (2, 40.0, false));
        assert_eq!(asks(vec![Op::Pause, Op::Play]), (2, 40.0, true));
        assert_eq!(asks(vec![Op::Jump { index: 4 }]), (4, 0.0, true));
        assert_eq!(asks(vec![Op::Jump { index: 2 }]), (2, 40.0, true), "there already");
        assert_eq!(asks(vec![Op::Seek { position: 100.0 }]), (2, 40.0, true), "of a song that is over");
        assert_eq!(asks(vec![Op::Remove { at: 2 }]), (2, 40.0, true), "it plays, whatever the queue became");
        assert_eq!(asks(vec![Op::PlayNext { tracks: tracks(8..9), group: None }]), (2, 40.0, true));
        assert_eq!(asks(vec![Op::Load { tracks: tracks(2..4), index: 1, group: None, what: None, on: false }]), (3, 0.0, true), "another queue is what they want");
        assert_eq!(asks(vec![Op::Output { device_id: None }]), (2, 40.0, false));
    }

    #[test]
    fn a_report_from_before_a_pause_does_not_undo_it() {
        let playback = Playback::new();
        stamped(&playback, 1, 1, 0, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
        let seen = playback.snapshot().version;
        stamped(&playback, 2, 1, seen, Op::Pause);
        let report = |playing| Op::Report { index: 0, playing, position: 9.0, trouble: None };
        stamped(&playback, 1, 2, seen, report(true));
        assert!(!playback.snapshot().playing);
        stamped(&playback, 1, 3, playback.snapshot().version, report(true));
        assert!(playback.snapshot().playing, "and one from after it says what is");
    }

    #[test]
    fn a_pause_asked_as_the_song_ends_holds_at_the_next() {
        let playback = Playback::new();
        stamped(&playback, 1, 1, 0, Op::Load { tracks: tracks(0..5), index: 0, group: None, what: None, on: false });
        let seen = playback.snapshot().version;
        stamped(&playback, 2, 1, seen, Op::Pause);
        stamped(&playback, 1, 2, seen, Op::Ended { index: 0 });
        let session = playback.snapshot();
        assert_eq!((session.index, session.playing), (1, false));
        stamped(&playback, 1, 3, seen, Op::Report { index: 1, playing: true, position: 1.0, trouble: None });
        assert!(!playback.snapshot().playing);
        stamped(&playback, 2, 2, seen, Op::Play);
        stamped(&playback, 1, 4, seen, Op::Ended { index: 1 });
        assert!(playback.snapshot().playing, "and one taken back does not");
    }

    #[tokio::test]
    async fn music_put_on_while_the_output_is_gone_sounds_where_it_was_asked() {
        let playback = Playback::new();
        let (first, phone) = (device(1), device(2));
        let load = |id| Op::Load { tracks: tracks(id..id + 2), index: 0, group: None, what: None, on: false };
        let (_, speaks) = playback.connect(&first);
        let (_, _follows) = playback.connect(&phone);
        send(&playback, &first, load(1)).unwrap();
        // While it is there, the sound stays where it is.
        send(&playback, &phone, load(3)).unwrap();
        assert_eq!(playback.snapshot().output, Some(1));
        drop(speaks);
        send(&playback, &phone, Op::Step { delta: 1 }).unwrap();
        assert_eq!(playback.snapshot().output, Some(1), "it may still sound");
        send(&playback, &phone, load(5)).unwrap();
        assert_eq!((playback.snapshot().output, playback.snapshot().playing), (Some(2), true));
        // At the end of the grace, and once it is back, nothing changes.
        playback.release(1);
        let (_, _back) = playback.connect(&first);
        let resume = Op::Resume { track: 1, index: 0, position: 9.0, playing: true, row: None, played: vec![], over: false };
        send(&playback, &first, resume).unwrap();
        let session = playback.snapshot();
        assert_eq!((session.output, session.playing, session.current().unwrap().id), (Some(2), true, 5));
    }

    fn night() -> Op {
        let pieces = vec![stelly_core::session::SetPiece { tracks: tracks(1..7), kind: None }];
        Op::StartSet { playing: stelly_core::session::Playing { name: "Friday".into(), ..Default::default() }, pieces, at: 0, locked: vec![] }
    }

    #[tokio::test]
    async fn a_night_whose_output_is_gone_says_so_and_goes_on_there() {
        let playback = Playback::new();
        let (laptop, phone) = (device(1), device(2));
        let (_, speaks) = playback.connect(&laptop);
        let (_, _follows) = playback.connect(&phone);
        send(&playback, &laptop, night()).unwrap();
        assert_eq!(playback.snapshot().away, None);
        drop(speaks);
        let gone_a_while = || {
            playback.inner.lock().unwrap().away = Instant::now().checked_sub(PATIENCE);
            playback.look();
        };
        assert_eq!(playback.snapshot().away, None, "it may be back at once");
        gone_a_while();
        let away = Some(Away { name: laptop.name.clone(), ..Away::default() });
        playback.release(1);
        let session = playback.snapshot();
        assert_eq!((session.output, session.playing, session.away), (Some(1), true, away.clone()));
        // Just gone, a pause and a play from elsewhere leave it there.
        send(&playback, &phone, Op::Pause).unwrap();
        send(&playback, &phone, Op::Play).unwrap();
        assert_eq!(playback.snapshot().output, Some(1));
        // Back, there is nothing to say.
        let (_, speaks) = playback.connect(&laptop);
        assert_eq!(playback.snapshot().away, None);
        // Paused before it went, it is known not to play, until someone asks.
        send(&playback, &laptop, Op::Pause).unwrap();
        drop(speaks);
        gone_a_while();
        let paused = || playback.snapshot().away.unwrap().paused;
        assert!(paused());
        send(&playback, &phone, Op::Play).unwrap();
        send(&playback, &phone, Op::Pause).unwrap();
        assert!(!paused(), "it may have heard the play and not the pause");
        let (_, speaks) = playback.connect(&laptop);
        // Gone for longer, play is an app's that can't ask: it is done there.
        drop(speaks);
        send(&playback, &phone, Op::Pause).unwrap();
        playback.inner.lock().unwrap().away = Instant::now().checked_sub(GRACE);
        send(&playback, &phone, Op::Play).unwrap();
        let session = playback.snapshot();
        assert_eq!((session.output, session.playing, session.away), (Some(2), true, None));
        // The old one, back, finds that.
        let (_, _speaks) = playback.connect(&laptop);
        let resume = Op::Resume { track: 1, index: 0, position: 9.0, playing: true, row: None, played: vec![], over: false };
        send(&playback, &laptop, resume).unwrap();
        assert_eq!(playback.snapshot().output, Some(2));
    }

    #[tokio::test]
    async fn a_night_left_on_does_not_sound_by_itself_the_next_day() {
        let playback = Playback::new();
        let laptop = device(1);
        let (_, speaks) = playback.connect(&laptop);
        send(&playback, &laptop, night()).unwrap();
        let back_after = |speaks: Listening, minutes: i64| {
            drop(speaks);
            playback.inner.lock().unwrap().away_at -= minutes * 60;
            playback.connect(&laptop).1
        };
        // A crash, and started again.
        let speaks = back_after(speaks, 9);
        assert!(playback.snapshot().playing);
        let speaks = back_after(speaks, 10);
        let session = playback.snapshot();
        assert_eq!((session.playing, session.output), (false, Some(1)));
        assert!((unix_now() - session.away_since.unwrap() - 600).abs() <= 1);
        // It had only lost its line, and says where it is.
        let resume = || Op::Resume { track: 1, index: 0, position: 9.0, playing: true, row: None, played: vec![], over: false };
        send(&playback, &laptop, resume()).unwrap();
        assert_eq!((playback.snapshot().playing, playback.snapshot().away_since), (true, None));
        drop(speaks);
    }

    #[tokio::test]
    async fn a_song_cut_by_a_crash_is_not_heard_to_its_end() {
        let (listens, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let playback = Playback::listened(Place::Person(1), Some(listens));
        let (laptop, phone) = (device(1), device(2));
        let (_, speaks) = playback.connect(&laptop);
        let long: Vec<RemoteTrack> = tracks(1..7).into_iter().map(|track| RemoteTrack { duration: Some(200), ..track }).collect();
        let pieces = vec![stelly_core::session::SetPiece { tracks: long, kind: None }];
        send(&playback, &laptop, Op::StartSet { playing: Default::default(), pieces, at: 0, locked: vec![] }).unwrap();
        send(&playback, &laptop, Op::Seek { position: 60.0 }).unwrap();
        drop(speaks);
        playback.release(1);
        // The clock runs on, here to the song's end.
        playback.inner.lock().unwrap().clocked.session.position = 200.0;
        send(&playback, &phone, Op::Steer { steer: None }).unwrap();
        send(&playback, &phone, Op::Step { delta: 1 }).unwrap();
        let listen = heard.try_recv().unwrap();
        assert_eq!((listen.track_id, listen.ended), (1, crate::listens::Ended::Stopped));
        assert!(listen.listened_seconds < 1.0, "{}", listen.listened_seconds);
    }

    #[tokio::test]
    async fn a_night_whose_output_says_nothing_says_so_until_it_speaks() {
        let playback = Playback::new();
        let (laptop, phone) = (device(1), device(2));
        let (_, _speaks) = playback.connect(&laptop);
        let (_, _follows) = playback.connect(&phone);
        send(&playback, &laptop, night()).unwrap();
        let long_ago = || playback.inner.lock().unwrap().heard = Instant::now().checked_sub(QUIET);
        let quiet = || {
            playback.look();
            playback.snapshot().away.map(|away| away.quiet)
        };
        assert_eq!(quiet(), None);
        long_ago();
        assert_eq!(quiet(), Some(true));
        let report = |trouble| Op::Report { index: 0, playing: true, position: 9.0, trouble };
        send(&playback, &laptop, report(None)).unwrap();
        assert_eq!(quiet(), None);
        // It has said why it plays nothing, or is not to.
        send(&playback, &laptop, report(Some(stelly_core::session::Trouble::Silent))).unwrap();
        long_ago();
        assert_eq!(quiet(), None);
        send(&playback, &phone, Op::Pause).unwrap();
        long_ago();
        assert_eq!(quiet(), None);
    }

    #[test]
    fn an_end_told_by_another_device_is_not_in_the_history() {
        let (listens, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let playback = Playback::listened(Place::Person(1), Some(listens));
        send(&playback, &device(1), Op::Load { tracks: tracks(1..3), index: 0, group: None, what: None, on: false }).unwrap();
        send(&playback, &device(2), Op::Ended { index: 0 }).unwrap();
        assert!(heard.try_recv().is_err());
        send(&playback, &device(1), Op::Ended { index: 0 }).unwrap();
        assert!(heard.try_recv().is_ok());
    }

    #[test]
    fn a_part_heard_in_a_dig_is_no_listen_and_no_skip() {
        let (listens, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let playback = Playback::listened(Place::Person(1), Some(listens));
        let of = device(1);
        send(&playback, &of, Op::Load { tracks: tracks(1..3), index: 0, group: None, what: None, on: false }).unwrap();
        let part = |track| Part { track, from: 60.0, until: 90.0, why: String::new() };
        let recipe = stelly_core::api::Recipe::Other;
        send(&playback, &of, Op::Dig { tracks: tracks(5..8), parts: vec![part(5), part(6)], name: "New to you".into(), recipe }).unwrap();
        send(&playback, &of, Op::Step { delta: 1 }).unwrap();
        // Heard whole, it is a listen again, and one more of the same track.
        send(&playback, &of, Op::Whole).unwrap();
        send(&playback, &of, Op::Back).unwrap();
        let mut told = Vec::new();
        while let Ok(listen) = heard.try_recv() {
            told.push((listen.track_id, listen.part));
        }
        assert_eq!(told, [(1, false), (5, true), (6, true), (6, false)]);
        assert_eq!(playback.snapshot().queue.len(), 2);
    }

    #[test]
    fn what_is_rehearsed_is_not_in_the_history() {
        use stelly_core::session::{Rehearsal, SetPiece};
        let (listens, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let playback = Playback::listened(Place::Person(1), Some(listens));
        let of = device(1);
        send(&playback, &of, Op::Load { tracks: tracks(1..3), index: 0, group: None, what: None, on: false }).unwrap();
        let rehearsal = Rehearsal { set: Some(4), ..Rehearsal::default() };
        // The same track as what played before it.
        let pieces = vec![SetPiece { tracks: tracks(1..6), kind: None }];
        send(&playback, &of, Op::Rehearse { rehearsal, name: "Saturday".into(), pieces, parts: vec![], second: 0.0, into: None }).unwrap();
        send(&playback, &of, Op::Ended { index: 0 }).unwrap();
        send(&playback, &of, Op::Step { delta: 1 }).unwrap();
        send(&playback, &of, Op::Back).unwrap();
        send(&playback, &of, Op::Step { delta: 1 }).unwrap();
        let told: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).map(|listen| listen.track_id).collect();
        assert_eq!(told, [1, 1], "what played before it, and after");
    }

    #[test]
    fn a_song_across_an_output_let_go_of_is_in_the_history_once() {
        let (listens, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let playback = Playback::listened(Place::Person(1), Some(listens));
        let song = |id| RemoteTrack { id, duration: Some(200), ..Default::default() };
        stamped(&playback, 1, 1, 0, Op::Load { tracks: vec![song(1), song(2)], index: 0, group: None, what: None, on: false });
        playback.release(1);
        assert_eq!(playback.snapshot().output, None);
        stamped(&playback, 1, 2, 0, Op::Resume { track: 1, index: 0, position: 30.0, playing: true, row: None, played: vec![], over: false });
        stamped(&playback, 1, 3, playback.snapshot().version, Op::Ended { index: 0 });
        let rows: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).map(|listen| listen.track_id).collect();
        assert_eq!(rows, [1]);
    }

    #[test]
    fn what_the_output_played_while_cut_off_is_in_the_sets_record_and_the_history_once() {
        use stelly_core::session::Played;
        let (listens, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let playback = Playback::listened(Place::Person(1), Some(listens));
        let long: Vec<RemoteTrack> = tracks(1..7).into_iter().map(|track| RemoteTrack { duration: Some(200), ..track }).collect();
        let pieces = vec![stelly_core::session::SetPiece { tracks: long.clone(), kind: None }];
        stamped(&playback, 1, 1, 0, Op::StartSet { playing: Default::default(), pieces, at: 0, locked: vec![] });
        let seen = playback.snapshot().version;
        let past = |number, track, ago, seconds, ended| Played { number, track, ago, seconds, ended };
        // 1 was left after half a minute, 2 heard whole; both ends are carried
        // out late, before it says so itself.
        stamped(&playback, 1, 3, seen, Op::Step { delta: 1 });
        stamped(&playback, 1, 5, seen, Op::Ended { index: 1 });
        let played = vec![past(1, 1, 300.0, 30.0, false), past(2, 2, 270.0, 198.0, true), past(3, 3, 72.0, 12.0, false)];
        let back = |played| Op::Resume { track: 4, index: 3, position: 60.0, playing: true, row: None, played, over: false };
        stamped(&playback, 1, 9, seen, back(played.clone()));
        stamped(&playback, 1, 10, seen, back(played));
        let version = playback.snapshot().version;
        stamped(&playback, 1, 11, version, Op::Clear);
        let mut rows: Vec<_> = std::iter::from_fn(|| heard.try_recv().ok()).map(|listen| (listen.track_id, listen.listened_seconds.round(), listen.ended.as_str())).collect();
        rows.sort_by_key(|row| row.0);
        assert_eq!(rows, [(1, 30.0, "skipped"), (2, 198.0, "finished"), (3, 12.0, "skipped"), (4, 60.0, "stopped")]);
        let playback = Playback::new();
        let pieces = vec![stelly_core::session::SetPiece { tracks: long, kind: None }];
        stamped(&playback, 1, 1, 0, Op::StartSet { playing: Default::default(), pieces, at: 0, locked: vec![] });
        stamped(&playback, 1, 2, seen, back(vec![past(1, 1, 300.0, 200.0, true), past(2, 2, 100.0, 5.0, false), past(3, 3, 90.0, 5.0, false)]));
        assert_eq!(playback.snapshot().set.unwrap().played, [1, 2, 3, 4]);
    }
}
