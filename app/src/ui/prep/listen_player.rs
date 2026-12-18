//! The player that listens to a set: `assets/set-player.js`, an element of
//! its own, driven from `listen`'s pure decisions. It is installed once
//! with Prep and kept while the Set screen is up, so switching between Build
//! and Check plays on.
//!
//! Each play asked for has an id, as `mix_preview`'s do: a task drives it,
//! reading the set's runs from `/renders` when there are none of the set's
//! revision, then acting on `what_to_play`. A run's stream or a track's own
//! file is handed to the element, which says where it is, and when it ended
//! or failed; a run not rendered yet is asked for and waited on, saying how
//! far it is; a way of a run not rendered is rehearsed as a mix of two; a
//! track that can't play is marked and passed over. What the element says
//! is routed by id, so a play given up on says nothing more.
//!
//! The session is never sent a command. Listening holds it, see the script:
//! paused if it sounds on this device, and let go when listening stops,
//! when Prep leaves Build and Check or the set, or when a set goes live.
//! The session played meanwhile, or a transition heard on Check, pauses
//! listening where it was. The set edited meanwhile plays on while what
//! plays is the same run; otherwise it starts again from the playhead.

use super::listen::{
    self, after_ended, blocked, heard_key, keep_run, keeps_listening, note_minute, on_over, plan_changed, position, same_run, what_to_play,
    Cursor, Key, Listen, Mode, Now, Play,
};
use super::listen_bar::disabled_words;
use super::steps::{unplayables_in, STEP};
use super::{summary_at, Prepping, OPEN_SET};
use crate::api::{MixPlan, MixRender};
use crate::backend::backend;
use crate::catalogue::Quality;
use crate::ui::dj::TAB;
use crate::ui::mix_preview::{readiness, window, Ready};
use crate::ui::player::Player;
use dioxus::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use stelly_core::api::{SetRenders, SetRun};
use stelly_core::listen::{cant_play, second_at, stretch_at, stretches, track_at, track_named, Piece, Stretch};
use stelly_core::session::Playing;
use stelly_core::sets::{render_runs, SetDoc};

/// How often a render waited for is asked about.
const RENDER_POLL: Duration = Duration::from_millis(1500);
/// How often a render played before it is done is told where the playhead
/// is, so it keeps rendering ahead of it.
const KEEP_AHEAD_EVERY: Duration = Duration::from_secs(5);

/// How many times in a row the runs read may not be the set's as it is
/// before listening gives up, rather than reading them for ever.
const MISMATCHES_MOST: u32 = 3;

/// Why listening gave up on runs that are not the set's.
const NOT_THE_SETS_RUNS: &str = "the server's runs of this set are not the set as it is here: reload the set";

/// Why a set can't be listened to from a server with no `/renders`.
pub const OLD_SERVER: &str = "this server can't play a set here — update it";

/// Listening to the open set, shared by Prep's steps: the listen, and the
/// set and minute of a note being written at the playhead, see `Key::Note`.
#[derive(Clone, Copy, PartialEq)]
pub struct Listening {
    pub listen: Signal<Option<Listen>>,
    pub draft: Signal<Option<(i64, u32)>>,
    prepping: Prepping,
    live: Signal<Option<Playing>>,
    sounding: Signal<Option<Sounding>>,
    /// The mode chosen before anything of the set was played: kept for the
    /// first play, with no playhead yet.
    pub(super) mode: Signal<Mode>,
    /// The key of the render whose stream failed and was read again, see
    /// `ended`: a second failure of it is skipped.
    retried: Signal<Option<String>>,
}

/// What the element holds: the play `id`, of a run or a rehearsal, the
/// stream's second it last said, and the key of a render it plays before
/// it is done, last told where the playhead is at `told`.
#[derive(Clone, Debug, PartialEq)]
struct Sounding {
    id: u64,
    sound: Sound,
    at: f64,
    key: Option<String>,
    told: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Sound {
    Run(usize),
    /// A way rehearsed, into track `to`: the playhead stays at its stretch.
    Rehearsal { to: i64 },
}

/// What the element said.
#[derive(Debug, PartialEq)]
pub(super) enum Said {
    Started(u64),
    At(u64, f64),
    Ended(u64),
    Failed(u64, String),
    Over(String),
    Key(String, String, bool),
}

/// Whether the element is to hear space and N, see `keys`.
static KEYS: AtomicBool = AtomicBool::new(false);

/// Install the player, provide `Listening`, route what the element says,
/// stop listening when Prep leaves Build and Check of the set or a set goes
/// live, read the runs again when the set is edited, and stop with the Set
/// screen.
pub fn use_listening() -> Listening {
    let prepping = use_context::<Prepping>();
    let player = use_context::<Player>();
    let listen = use_signal(|| None::<Listen>);
    let draft = use_signal(|| None::<(i64, u32)>);
    let sounding = use_signal(|| None::<Sounding>);
    let mode = use_signal(Mode::default);
    let retried = use_signal(|| None::<String>);
    let listening = use_context_provider(|| Listening { listen, draft, prepping, live: player.set, sounding, mode, retried });
    use_future(move || async move {
        let mut handle = document::eval(include_str!("../../../assets/set-player.js"));
        // Keys asked for before the player was there, and plays from here on
        // its own, whatever a Set screen before this one left unsaid.
        apply_keys();
        document::eval(&call(&format!("since({})", next_id())));
        while let Ok(message) = handle.recv::<serde_json::Value>().await {
            if let Some(said) = said(&message) {
                heard(listening, said);
            }
        }
    });
    use_effect(move || {
        let (tab, step, open) = (TAB(), STEP(), OPEN_SET());
        let live = listening.live.read().clone();
        let Some(set) = listening.listen.peek().as_ref().filter(|listen| holds(&listen.now)).map(|listen| listen.set) else { return };
        if !keeps_listening(tab, step, open, set) || blocked(live.as_ref()).is_some() {
            stop(listening, "left");
        }
    });
    let revision = use_memo(move || prepping.doc.read().as_ref().map(|doc| (doc.id, doc.revision)));
    use_effect(move || {
        let Some((id, revision)) = revision() else { return };
        // A skip was of the set as it was: the hatching it left goes.
        let mut signal = listening.listen;
        if signal.peek().as_ref().is_some_and(|listen| listen.set == id && !listen.skipped.is_empty()) {
            if let Some(listen) = signal.write().as_mut() {
                listen.skipped.clear();
            }
        }
        let stale = listening.listen.peek().as_ref().is_some_and(|listen| {
            listen.set == id && holds(&listen.now) && listen.renders.as_ref().is_some_and(|renders| renders.revision != revision)
        });
        if stale {
            spawn(async move {
                if let Ok(Some(renders)) = backend().set_renders(id).await {
                    if listening.listen.peek().as_ref().is_some_and(|listen| listen.set == id && holds(&listen.now)) {
                        take_renders(listening, renders);
                    }
                }
            });
        }
    });
    use_drop(move || stop(listening, "left"));
    listening
}

/// Have the element hear space and N, or stop hearing them. Kept for when
/// the player is installed, if it is not yet.
pub fn keys(on: bool) {
    KEYS.store(on, Ordering::Relaxed);
    apply_keys();
}

fn apply_keys() {
    let on = KEYS.load(Ordering::Relaxed);
    document::eval(&call(&format!("keys({on})")));
}

/// A call of the player's, skipped while it is not installed.
fn call(what: &str) -> String {
    format!("window.stellySetPlayer && window.stellySetPlayer.{what};")
}

/// The call that plays `url` from its second `at`, to `end` or its own
/// end, as play `id`.
pub(super) fn play_call(url: &str, at: f64, end: Option<f64>, id: u64) -> String {
    let url = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
    let end = end.map_or("null".to_string(), |end| end.to_string());
    call(&format!("play({url}, {at}, {end}, {id})"))
}

/// A message from the element.
pub(super) fn said(message: &serde_json::Value) -> Option<Said> {
    let id = || message.get("id")?.as_u64();
    let text = |name: &str| message.get(name)?.as_str().map(str::to_string);
    match message.get("type")?.as_str()? {
        "started" => Some(Said::Started(id()?)),
        "at" => Some(Said::At(id()?, message.get("at")?.as_f64()?)),
        "ended" => Some(Said::Ended(id()?)),
        "failed" => Some(Said::Failed(id()?, text("message").unwrap_or_default())),
        "over" => Some(Said::Over(text("reason")?)),
        "key" => Some(Said::Key(text("key")?, text("tag").unwrap_or_default(), message.get("editable")?.as_bool()?)),
        _ => None,
    }
}

/// Whether listening holds the session, playing, paused or waiting.
pub(super) fn holds(now: &Now) -> bool {
    matches!(now, Now::Asking | Now::Rendering { .. } | Now::Starting | Now::Playing | Now::Paused)
}

fn next_id() -> u64 {
    static IDS: AtomicU64 = AtomicU64::new(0);
    IDS.fetch_add(1, Ordering::Relaxed) + 1
}

/// Whether play `id` is still the one asked for.
fn current(listening: Listening, id: u64) -> bool {
    listening.listen.peek().as_ref().is_some_and(|listen| listen.id == id)
}

/// Change the listen while play `id` is the one asked for.
fn update(listening: Listening, id: u64, change: impl FnOnce(&mut Listen)) {
    if !current(listening, id) {
        return;
    }
    let mut signal = listening.listen;
    if let Some(listen) = signal.write().as_mut() {
        change(listen);
    };
}

/// Listen to set `doc` from its second `from`, in `mode`: off while a set
/// is live. The runs are read afresh, the set's renders having moved on
/// meanwhile perhaps.
pub fn play(listening: Listening, doc: &SetDoc, mode: Mode, from: f64) {
    if blocked(listening.live.peek().as_ref()).is_some() {
        return;
    }
    let kept = listening.listen.peek().clone().filter(|listen| listen.set == doc.id);
    let second = from.max(0.0);
    let skipped = skips_kept(kept, second);
    let id = next_id();
    let mut signal = listening.listen;
    signal.set(Some(Listen { set: doc.id, mode, cursor: Cursor::Night(second), second, now: Now::Asking, skipped, id, renders: None }));
    begin(listening, id);
}

/// The skips a play of the set from its second `from` keeps of the listen
/// to it `kept`: none from the top, whose skips are found again as it plays.
pub(super) fn skips_kept(kept: Option<Listen>, from: f64) -> Vec<(i64, String)> {
    kept.filter(|_| from > 0.0).map(|listen| listen.skipped).unwrap_or_default()
}

/// Drive play `id` afresh, the session held and nothing played meanwhile.
fn begin(listening: Listening, id: u64) {
    let mut sounding = listening.sounding;
    sounding.set(None);
    document::eval(&format!("{}{}", call(&format!("hold({id})")), call("wait()")));
    spawn(drive(listening, id));
}

/// Play `doc`, or pause it: on where it was paused, again from the top once
/// it ended, from the playhead once stopped.
pub fn toggle(listening: Listening, doc: &SetDoc) {
    let listen = listening.listen.peek().clone().filter(|listen| listen.set == doc.id);
    match listen {
        Some(listen) if listen.now == Now::Paused => resume(listening, listen),
        Some(listen) if holds(&listen.now) => pause(listening, listen),
        Some(listen) => play(listening, doc, listen.mode, play_from(&listen)),
        None => play(listening, doc, *listening.mode.peek(), 0.0),
    }
}

/// Where playing `listen` again starts: its playhead, or the top once it
/// ended or its playhead is at the end of the set.
pub(super) fn play_from(listen: &Listen) -> f64 {
    let end = listen.renders.as_ref().and_then(|renders| renders.runs.last()).map(|run| run.to);
    if listen.now == Now::Ended || end.is_some_and(|end| listen.second >= end) {
        0.0
    } else {
        listen.second
    }
}

/// Pause, the session still held: the element where it is, or a wait given
/// up, to be driven again on resuming.
fn pause(listening: Listening, listen: Listen) {
    document::eval(&call("pause()"));
    let sounds = listening.sounding.peek().as_ref().is_some_and(|sounding| sounding.id == listen.id);
    let mut signal = listening.listen;
    if let Some(listen) = signal.write().as_mut() {
        if !sounds {
            listen.id = next_id();
        }
        listen.now = Now::Paused;
    };
}

/// Play on from a pause: the element where it was, when it still holds the
/// play; else from the playhead, or the stretch it was on.
fn resume(listening: Listening, listen: Listen) {
    if blocked(listening.live.peek().as_ref()).is_some() {
        return;
    }
    let sounds = listening.sounding.peek().as_ref().is_some_and(|sounding| sounding.id == listen.id);
    let mut signal = listening.listen;
    if sounds {
        document::eval(&format!("{}{}", call(&format!("hold({})", listen.id)), call("resume()")));
        if let Some(listen) = signal.write().as_mut() {
            listen.now = Now::Playing;
        }
        return;
    }
    let id = next_id();
    if let Some(listen) = signal.write().as_mut() {
        if listen.mode == Mode::Night {
            listen.cursor = Cursor::Night(listen.second);
        }
        listen.now = Now::Asking;
        listen.id = id;
    }
    begin(listening, id);
}

/// Play from `second` of the set: there, or the stretch nearest it.
pub fn seek(listening: Listening, second: f64) {
    if blocked(listening.live.peek().as_ref()).is_some() {
        return;
    }
    let id = next_id();
    let mut signal = listening.listen;
    {
        let mut write = signal.write();
        let Some(listen) = write.as_mut() else { return };
        let (cursor, at) = match &listen.renders {
            Some(renders) => {
                let stretches = stretches(&renders.runs);
                let cursor = listen::seek(&renders.runs, &stretches, listen.mode, second);
                (cursor, second_of(&stretches, cursor).unwrap_or(second.max(0.0)))
            }
            None => (Cursor::Night(second.max(0.0)), second.max(0.0)),
        };
        (listen.cursor, listen.second, listen.now, listen.id) = (cursor, at, Now::Asking, id);
    }
    begin(listening, id);
}

/// Stop listening, for `reason`, the session let go; the playhead's second
/// is kept for playing on later. Left, a note being written is dropped.
pub fn stop(listening: Listening, reason: &str) {
    if reason == "left" && listening.draft.peek().is_some() {
        let mut draft = listening.draft;
        draft.set(None);
    }
    let reason = serde_json::to_string(reason).unwrap_or_default();
    document::eval(&call(&format!("stop({reason})")));
    let mut sounding = listening.sounding;
    sounding.set(None);
    let mut signal = listening.listen;
    if signal.peek().is_some() {
        if let Some(listen) = signal.write().as_mut() {
            listen.id = next_id();
            listen.now = Now::Idle;
        }
    }
}

/// Listen to `doc` in `mode` from the playhead, see `listen::set_mode`: a
/// play going on goes on in it, one paused resumes in it. With nothing of
/// the set played yet, the mode is kept for the first play, and there is
/// no playhead to write a note at.
pub fn set_mode(listening: Listening, doc: &SetDoc, mode: Mode) {
    let mut kept = listening.mode;
    kept.set(mode);
    let mut signal = listening.listen;
    let Some(mut listen) = signal.peek().clone().filter(|listen| listen.set == doc.id) else { return };
    if listen.mode == mode {
        return;
    }
    match &listen.renders {
        Some(renders) => {
            let runs = renders.runs.clone();
            listen::set_mode(&mut listen, &runs, &stretches(&runs), mode);
        }
        // No runs yet: the stretch is found once they are in, see `settle`.
        None => (listen.mode, listen.cursor) = (mode, Cursor::Night(listen.second)),
    }
    let again = holds(&listen.now) && listen.now != Now::Paused;
    let id = next_id();
    listen.id = id;
    if again {
        listen.now = Now::Asking;
    }
    signal.set(Some(listen));
    let mut sounding = listening.sounding;
    sounding.set(None);
    if again {
        begin(listening, id);
    }
}

/// The cursor to play at: a second of the set, in *transitions*, is the
/// stretch nearest it, once the runs are in to say.
fn settle(runs: &[SetRun], stretches: &[Stretch], mode: Mode, cursor: Cursor) -> Cursor {
    match (mode, cursor) {
        (Mode::Transitions, Cursor::Night(second)) => listen::seek(runs, stretches, mode, second),
        _ => cursor,
    }
}

/// The set's second a cursor plays from: its own, or its stretch's.
fn second_of(stretches: &[Stretch], cursor: Cursor) -> Option<f64> {
    match cursor {
        Cursor::Night(second) => Some(second),
        Cursor::Stretch(index) => stretches.get(index).map(|stretch| stretch.second),
    }
}

/// Mark `track` skipped for `why`, once.
fn mark(skipped: &mut Vec<(i64, String)>, track: i64, why: String) {
    if !skipped.iter().any(|(marked, said)| *marked == track && *said == why) {
        skipped.push((track, why));
    }
}

/// Mark `track` skipped for `why`, and go on from `then`.
fn skip(listening: Listening, id: u64, stretches: &[Stretch], track: i64, why: String, then: Cursor) {
    update(listening, id, |listen| {
        mark(&mut listen.skipped, track, why);
        listen.cursor = then;
        if let Some(second) = second_of(stretches, then) {
            listen.second = second;
        }
    });
}

/// The tracks the set's summary says can't be fetched.
fn unplayable(listening: Listening, doc: &SetDoc) -> Vec<i64> {
    let summary = summary_at(listening.prepping.summary.peek().as_ref(), doc);
    unplayables_in(doc, summary.as_ref()).into_iter().map(|unplayable| unplayable.track).collect()
}

/// Play `id`: read the runs when they are not of the set as it is, then
/// play, wait or skip as `what_to_play` says, until the element has
/// something to play, the set ends, or another play is asked for.
async fn drive(listening: Listening, id: u64) {
    // The revision the runs were read for: once read, what the server said
    // is played, of the same revision or not, rather than read again.
    let mut read_for = None;
    let mut mismatches = 0;
    loop {
        if !current(listening, id) {
            return;
        }
        let Some(doc) = listening.prepping.doc.peek().clone() else { return };
        let Some(listen) = listening.listen.peek().clone() else { return };
        if listen.set != doc.id {
            return;
        }
        let Some(renders) = listen.renders.clone().filter(|renders| renders.revision == doc.revision || read_for == Some(doc.revision)) else {
            read_for = Some(doc.revision);
            match backend().set_renders(doc.id).await {
                Ok(Some(renders)) if current(listening, id) => take_renders(listening, renders),
                Ok(Some(_)) => return,
                Ok(None) => return fail(listening, id, OLD_SERVER.into()),
                Err(err) => return fail(listening, id, format!("the set's runs could not be read: {err:#}")),
            }
            continue;
        };
        let runs = &renders.runs;
        let stretches = stretches(runs);
        let cursor = settle(runs, &stretches, listen.mode, listen.cursor);
        if cursor != listen.cursor {
            update(listening, id, |listen| {
                listen.cursor = cursor;
                listen.second = second_of(&stretches, cursor).unwrap_or(listen.second);
            });
        }
        let step = what_to_play(runs, &stretches, cursor, &unplayable(listening, &doc));
        // Runs read that are the set's: only waits in a row count.
        if !matches!(step, Play::Render { .. }) {
            mismatches = 0;
        }
        match step {
            Play::Skip { track, why, then } => skip(listening, id, &stretches, track, why, then),
            Play::End => return finish(listening, id, runs),
            Play::Stream { run, at, end } => {
                let Some(render) = runs[run].render.as_ref() else { return };
                let url = format!("{}{}", backend().base(), render.stream);
                let key = (!render.done).then(|| render.key.clone());
                if sound(listening, id, cursor, Sound::Run(run), at, key, second_at(&runs[run], at)) {
                    document::eval(&play_call(&url, at, end, id));
                }
                return;
            }
            Play::Track { run, track, at, end } => match backend().file_url(track, Quality::Lossy).await {
                Ok(url) => {
                    if !current(listening, id) {
                        return;
                    }
                    if sound(listening, id, cursor, Sound::Run(run), at, None, second_at(&runs[run], at)) {
                        document::eval(&play_call(&url, at, end, id));
                    }
                    return;
                }
                Err(err) => skip(listening, id, &stretches, track, format!("{err:#}"), after_ended(runs, cursor, run)),
            },
            Play::Render { run, at, .. } => {
                if wait_for_render(listening, id, &doc, &runs[run], run, at, cursor, &stretches).await {
                    mismatches = 0;
                } else {
                    mismatches += 1;
                    if mismatches >= MISMATCHES_MOST {
                        return fail(listening, id, NOT_THE_SETS_RUNS.into());
                    }
                }
            }
            Play::Rehearse { from, to } => {
                let second = second_of(&stretches, cursor).unwrap_or(listen.second);
                match rehearse(listening, id, &doc, from, to, cursor, second).await {
                    // A rehearsal is a stretch's, whose next `after_ended`
                    // gives whatever the run: there is none to pass.
                    Some((track, why)) => skip(listening, id, &stretches, track, why, after_ended(runs, cursor, 0)),
                    None => return,
                }
            }
        }
    }
}

/// The element plays `sound` from its stream's second `at` for play `id`,
/// at `second` of the set, starting; false when another play was asked
/// for, and nothing is to be handed to it.
fn sound(listening: Listening, id: u64, cursor: Cursor, sound: Sound, at: f64, key: Option<String>, second: f64) -> bool {
    if !current(listening, id) {
        return false;
    }
    update(listening, id, |listen| (listen.cursor, listen.second, listen.now) = (cursor, second, Now::Starting));
    let mut sounding = listening.sounding;
    sounding.set(Some(Sounding { id, sound, at, key, told: Instant::now() }));
    true
}

/// The set ended: the playhead at its end, the session let go.
fn finish(listening: Listening, id: u64, runs: &[SetRun]) {
    if !current(listening, id) {
        return;
    }
    update(listening, id, |listen| {
        listen.second = runs.last().map_or(listen.second, |run| run.to);
        listen.now = Now::Ended;
    });
    let mut sounding = listening.sounding;
    sounding.set(None);
    document::eval(&call("stop(\"ended\")"));
}

/// Listening can't go on, for `why`: said, the session let go.
fn fail(listening: Listening, id: u64, why: String) {
    if !current(listening, id) {
        return;
    }
    update(listening, id, |listen| listen.now = Now::Failed(why));
    let mut sounding = listening.sounding;
    sounding.set(None);
    document::eval(&call("stop(\"stopped\")"));
}

/// One step of waiting for run `run`'s render, from its stream's second
/// `at`: ask for it if there is none, else ask again after `RENDER_POLL`
/// how far it got, saying so. A render that can't be asked for skips the
/// run, marked; the drive then decides again on what it heard. False when
/// the run is not the set's as it is, or the render got is not the run's,
/// and the runs are to be read again.
#[allow(clippy::too_many_arguments)]
async fn wait_for_render(listening: Listening, id: u64, doc: &SetDoc, set_run: &SetRun, run: usize, at: f64, cursor: Cursor, stretches: &[Stretch]) -> bool {
    // The plan to render is the set's own, as the keeper renders it; runs of
    // another set's shape are read again.
    let Some(plan) = render_runs(doc).into_iter().nth(run).filter(|plan| plan.tracks == set_run.tracks) else {
        tokio::time::sleep(RENDER_POLL).await;
        update(listening, id, |listen| listen.renders = None);
        return false;
    };
    let asked = match &set_run.render {
        None => {
            update(listening, id, |listen| listen.now = Now::Asking);
            backend().mix_render(&plan).await
        }
        Some(render) => {
            update(listening, id, |listen| listen.now = Now::Rendering { ahead: (render.rendered - at).max(0.0) });
            tokio::time::sleep(RENDER_POLL).await;
            let still = listening.listen.peek().as_ref().and_then(|listen| listen.renders.as_ref()?.runs.get(run)?.render.as_ref().map(|now| now.key == render.key));
            if !current(listening, id) || still != Some(true) {
                return true;
            }
            asked_again(&render.key, at, &plan).await
        }
    };
    if !current(listening, id) {
        return true;
    }
    match asked {
        Ok(render) => {
            // Not of the run any more: the next step reads the runs again,
            // not at once, and it counts as runs not the set's.
            if !take_render(listening, run, render) {
                tokio::time::sleep(RENDER_POLL).await;
                update(listening, id, |listen| listen.renders = None);
                return false;
            }
        }
        Err(err) => {
            let track = track_at(set_run, at).or(set_run.tracks.first().copied()).unwrap_or_default();
            let runs = listening.listen.peek().as_ref().and_then(|listen| listen.renders.clone()).map(|renders| renders.runs).unwrap_or_default();
            skip(listening, id, stretches, track, format!("could not be rendered: {err:#}"), after_ended(&runs, cursor, run));
        }
    }
    true
}

/// How far the render of `key` got, told the playhead is at `at`; asked for
/// again when it was thrown away meanwhile.
async fn asked_again(key: &str, at: f64, plan: &MixPlan) -> anyhow::Result<MixRender> {
    match backend().mix_render_status(key, Some(at)).await {
        Ok(Some(render)) => Ok(render),
        Ok(None) => backend().mix_render(plan).await,
        Err(err) => Err(err),
    }
}

/// Rehearse the way from `from` to `to` of `doc`, a run not rendered, as
/// a mix of the two: render it, wait for it to reach past the transition,
/// and have the element play round it, the playhead at the stretch's
/// `second`. The track that can't be rehearsed and why, if it can't; none
/// once it plays, or another play was asked for.
async fn rehearse(listening: Listening, id: u64, doc: &SetDoc, from: i64, to: i64, cursor: Cursor, second: f64) -> Option<(i64, String)> {
    let Some(way) = doc.plan.ways.iter().find(|way| way.to == to).cloned() else {
        return Some((to, "no way into it to rehearse".into()));
    };
    update(listening, id, |listen| (listen.now, listen.second) = (Now::Asking, second));
    let plan = MixPlan { tracks: vec![from, to], ways: vec![way], ..MixPlan::default() };
    let mut render = match backend().mix_render(&plan).await {
        Ok(render) => render,
        Err(err) => return Some((to, format!("could not be rendered: {err:#}"))),
    };
    let heard = match window(&render) {
        Ok(heard) => heard,
        Err(why) => return Some((to, why)),
    };
    loop {
        if !current(listening, id) {
            return None;
        }
        match readiness(&render, heard) {
            Ready::Yes => break,
            Ready::Failed(why) => return Some((track_named(&why).unwrap_or(to), why)),
            Ready::Behind { .. } => {
                update(listening, id, |listen| listen.now = Now::Rendering { ahead: (render.rendered - heard.start).max(0.0) })
            }
        }
        tokio::time::sleep(RENDER_POLL).await;
        if !current(listening, id) {
            return None;
        }
        render = match asked_again(&render.key, heard.start, &plan).await {
            Ok(render) => render,
            Err(err) => return Some((to, format!("the render was lost: {err:#}"))),
        };
    }
    let url = format!("{}{}", backend().base(), render.stream);
    if sound(listening, id, cursor, Sound::Rehearsal { to }, heard.start, None, second) {
        document::eval(&play_call(&url, heard.start, Some(heard.end), id));
    }
    None
}

/// Take run `run`'s render, asked for or polled, into the runs held, unless
/// the run is another's by now: other tracks, or another render; or the
/// render plays for no time. Whether it was taken.
fn take_render(listening: Listening, run: usize, render: MixRender) -> bool {
    if render.seconds <= 0.0 {
        return false;
    }
    let Some(mut renders) = listening.listen.peek().as_ref().and_then(|listen| listen.renders.clone()) else { return false };
    let Some(held) = renders.runs.get_mut(run) else { return false };
    let tracks = render.tracks.iter().map(|cue| cue.track_id);
    let other_tracks = !render.tracks.is_empty() && !tracks.eq(held.tracks.iter().copied());
    if held.key.as_ref().is_some_and(|key| *key != render.key) || other_tracks {
        return false;
    }
    held.key = Some(render.key.clone());
    held.render = Some(render);
    take_renders(listening, renders);
    true
}

/// Take the set's runs as last read or rendered. What the element plays
/// plays on while it is of the same run; otherwise listening starts again
/// from the playhead. In *transitions*, the stretch played is found again
/// among the new ones when they moved.
fn take_renders(listening: Listening, mut new: SetRenders) {
    let mut signal = listening.listen;
    let Some(mut listen) = signal.peek().clone() else { return };
    let sounding = listening.sounding.peek().clone().filter(|sounding| sounding.id == listen.id);
    // The run playing, not looked at by the keeper since an edit elsewhere,
    // plays on by its own render.
    if let (Some(old), Some(Sound::Run(run))) = (listen.renders.as_ref(), sounding.as_ref().map(|sounding| sounding.sound)) {
        keep_run(old, &mut new, run);
    }
    let Some(old) = listen.renders.replace(new.clone()) else {
        signal.set(Some(listen));
        return;
    };
    if let (Mode::Transitions, Cursor::Stretch(index), true) = (listen.mode, listen.cursor, plan_changed(&old, &new)) {
        listen.cursor = Cursor::Stretch(carry_stretch(&stretches(&old.runs), &stretches(&new.runs), index));
    }
    let gone = match sounding.as_ref().map(|sounding| sounding.sound) {
        Some(Sound::Run(run)) => !same_run(&old, &new, run),
        _ => false,
    };
    if !gone {
        signal.set(Some(listen));
        return;
    }
    // What plays is of a run changed: again from the playhead.
    let mut sounding = listening.sounding;
    sounding.set(None);
    listen.cursor = Cursor::Night(listen.second);
    let again = listen.now != Now::Paused;
    let id = next_id();
    listen.id = id;
    if again {
        listen.now = Now::Asking;
    }
    signal.set(Some(listen));
    if again {
        begin(listening, id);
    }
}

/// Stretch `index` of `old` among `new`: the one into the same track by
/// the same kind of piece, of the same run, nearest where it was; else the
/// stretch nearest its second. Past the end stays past it.
pub(super) fn carry_stretch(old: &[Stretch], new: &[Stretch], index: usize) -> usize {
    let Some(was) = old.get(index) else { return new.len() };
    let run = |stretch: &Stretch| match stretch.piece {
        Piece::Stream { run, .. } => Some(run),
        Piece::Rehearse { .. } => None,
    };
    let off = |stretch: &Stretch| (stretch.second - was.second).abs();
    let same = new
        .iter()
        .enumerate()
        .filter(|(_, stretch)| stretch.into == was.into && run(stretch) == run(was))
        .min_by(|(_, a), (_, b)| off(a).total_cmp(&off(b)))
        .map(|(index, _)| index);
    same.or_else(|| stretch_at(new, was.second)).unwrap_or(0)
}

/// Act on what the element said, for the play asked for last.
fn heard(listening: Listening, said: Said) {
    match said {
        Said::Started(id) => update(listening, id, |listen| listen.now = sounding_now(&listen.now)),
        Said::At(id, at) => at_heard(listening, id, at),
        Said::Ended(id) => ended(listening, id, None),
        Said::Failed(id, why) => ended(listening, id, Some(why)),
        // Stopped, left or ended are this side's own doing, already shown.
        Said::Over(reason) if reason == "taken" || reason == "replaced" => {
            let mut signal = listening.listen;
            if signal.peek().as_ref().is_some_and(|listen| holds(&listen.now)) {
                if let Some(listen) = signal.write().as_mut() {
                    listen.now = on_over(&listen.now, &reason);
                    listen.id = next_id();
                };
                let mut sounding = listening.sounding;
                sounding.set(None);
            }
            // Plays asked for before this was heard are not to hold the
            // session again; those from here on are.
            document::eval(&call(&format!("since({})", next_id())));
        }
        Said::Over(_) => {}
        Said::Key(key, tag, editable) => {
            let Some(doc) = listening.prepping.doc.peek().clone() else { return };
            // Not while the bar is off, saying why.
            let old_server = listening.listen.peek().as_ref().is_some_and(|listen| listen.set == doc.id && listen.now == Now::Failed(OLD_SERVER.into()));
            let off = disabled_words(&doc, listening.live.peek().as_ref(), old_server);
            match heard_key(&key, &tag, editable, off) {
                Some(Key::Toggle) => toggle(listening, &doc),
                Some(Key::Note) => note(listening, &doc),
                None => {}
            }
        }
    }
}

/// What the player is doing once the element says it sounds: starting is
/// playing; paused, or anything else, stays as it is.
pub(super) fn sounding_now(now: &Now) -> Now {
    match now {
        Now::Starting => Now::Playing,
        other => other.clone(),
    }
}

/// The element is at its stream's second `at`: the playhead follows on the
/// set's clock, and a render played before it is done is told, every
/// `KEEP_AHEAD_EVERY`, to keep ahead of it.
fn at_heard(listening: Listening, id: u64, at: f64) {
    let mut sounding = listening.sounding;
    let Some(mut playing) = sounding.peek().clone().filter(|sounding| sounding.id == id) else { return };
    if !current(listening, id) {
        return;
    }
    playing.at = at;
    update(listening, id, |listen| listen.now = sounding_now(&listen.now));
    if let Sound::Run(run) = playing.sound {
        let set_run = listening.listen.peek().as_ref().and_then(|listen| listen.renders.as_ref()?.runs.get(run).cloned());
        if let Some(set_run) = set_run {
            update(listening, id, |listen| listen.second = second_at(&set_run, at));
        }
        if let Some(key) = playing.key.clone().filter(|_| playing.told.elapsed() >= KEEP_AHEAD_EVERY) {
            playing.told = Instant::now();
            spawn(async move {
                let Ok(Some(render)) = backend().mix_render_status(&key, Some(at)).await else { return };
                if !current(listening, id) {
                    return;
                }
                if render.done {
                    let mut sounding = listening.sounding;
                    if let Some(playing) = sounding.write().as_mut().filter(|sounding| sounding.id == id) {
                        playing.key = None;
                    };
                }
                take_render(listening, run, render);
            });
        }
    }
    sounding.set(Some(playing));
}

/// Play `id` played to its end, or failed with `failed`: a failure is a
/// mark on the track it was at, and a run's render that failed part way is
/// a mark at where it stopped; then on to what comes after, or there once
/// resumed when paused meanwhile. A run's stream that failed is first read
/// again, once, from the playhead: its render may have moved on.
fn ended(listening: Listening, id: u64, failed: Option<String>) {
    let mut sounding = listening.sounding;
    let Some(playing) = sounding.peek().clone().filter(|sounding| sounding.id == id) else { return };
    let Some(listen) = listening.listen.peek().clone().filter(|listen| listen.id == id) else { return };
    sounding.set(None);
    if failed.is_some() && read_again(listening, &listen, playing.sound) {
        return;
    }
    let runs = listen.renders.map(|renders| renders.runs).unwrap_or_default();
    let stretches = stretches(&runs);
    let (track, run) = match playing.sound {
        Sound::Run(run) => (runs.get(run).and_then(|set_run| track_at(set_run, playing.at)), run),
        // Only *transitions* rehearses, and a stretch's `after_ended` is the
        // next stretch whatever the run.
        Sound::Rehearsal { to } => (Some(to), 0),
    };
    let why = match (failed, playing.sound) {
        (Some(why), _) => track.map(|track| (track, why)),
        (None, Sound::Run(run)) => runs.get(run).and_then(stopped_short),
        (None, Sound::Rehearsal { .. }) => None,
    };
    let then = after_ended(&runs, listen.cursor, run);
    let next = next_id();
    let mut again = false;
    update(listening, id, |listen| again = go_on(listen, then, second_of(&stretches, then), why, next));
    if again {
        begin(listening, next);
    }
}

/// Move `listen` on to `then`, at `second` when it has one, marking `why`
/// a track was skipped, as play `next`: whether to drive it now. Paused
/// meanwhile, it stays paused there, driven once resumed.
pub(super) fn go_on(listen: &mut Listen, then: Cursor, second: Option<f64>, why: Option<(i64, String)>, next: u64) -> bool {
    if let Some((track, why)) = why {
        mark(&mut listen.skipped, track, why);
    }
    listen.cursor = then;
    if let Some(second) = second {
        listen.second = second;
    }
    listen.id = next;
    if listen.now == Now::Paused {
        return false;
    }
    listen.now = Now::Asking;
    true
}

/// A run's stream failed in `listen`: read the set's runs again and play on
/// from the playhead, unless its render was read again already. Whether it
/// is read again.
fn read_again(listening: Listening, listen: &Listen, sound: Sound) -> bool {
    let Sound::Run(run) = sound else { return false };
    let Some(key) = listen.renders.as_ref().and_then(|renders| renders.runs.get(run)?.render.as_ref()).map(|render| render.key.clone()) else {
        return false;
    };
    let mut retried = listening.retried;
    if retried.peek().as_deref() == Some(key.as_str()) {
        return false;
    }
    retried.set(Some(key));
    let (set, next) = (listen.set, next_id());
    let paused = listen.now == Now::Paused;
    update(listening, listen.id, |listen| {
        if listen.mode == Mode::Night {
            listen.cursor = Cursor::Night(listen.second);
        }
        listen.id = next;
        if !paused {
            listen.now = Now::Asking;
        }
    });
    spawn(async move {
        if let Ok(Some(renders)) = backend().set_renders(set).await {
            if current(listening, next) {
                take_renders(listening, renders);
            }
        }
        // Paused meanwhile, or before: played once resumed.
        if current(listening, next) && listening.listen.peek().as_ref().is_some_and(|listen| listen.now != Now::Paused) {
            begin(listening, next);
        }
    });
    true
}

/// Why a run's stream stopped short of its end, and the track: its render
/// failed part way, at what it rendered.
fn stopped_short(run: &SetRun) -> Option<(i64, String)> {
    let render = run.render.as_ref()?;
    if render.failed.is_none() || render.rendered >= render.seconds {
        return None;
    }
    cant_play(run, render.rendered)
}

/// Write a note at the playhead: its minute, for the bar's input, wherever
/// the bar has a position, see `listen::position`. Not while a build runs,
/// which any edit would cancel, nor while a set is live.
pub(super) fn note(listening: Listening, doc: &SetDoc) {
    if listening.prepping.drafting.peek().is_some() || blocked(listening.live.peek().as_ref()).is_some() {
        return;
    }
    let Some(minute) = listening.listen.peek().as_ref().filter(|listen| listen.set == doc.id).and_then(position).map(note_minute) else {
        return;
    };
    let mut draft = listening.draft;
    draft.set(Some((doc.id, minute)));
}

#[cfg(test)]
mod tests {
    use super::super::listen::*;
    use super::*;

    #[test]
    fn the_script_is_called_with_its_place() {
        assert_eq!(play_call("http://s/a\"b", 12.5, None, 3), r#"window.stellySetPlayer && window.stellySetPlayer.play("http://s/a\"b", 12.5, null, 3);"#);
        assert!(play_call("u", 182.0, Some(218.0), 4).ends_with(r#"("u", 182, 218, 4);"#));
    }

    #[test]
    fn the_elements_messages_are_read() {
        use serde_json::json;
        assert_eq!(said(&json!({"type": "at", "id": 3, "at": 12.5})), Some(Said::At(3, 12.5)));
        assert_eq!(said(&json!({"type": "ended", "id": 3})), Some(Said::Ended(3)));
        assert_eq!(said(&json!({"type": "failed", "id": 3, "message": "no"})), Some(Said::Failed(3, "no".into())));
        assert_eq!(said(&json!({"type": "over", "reason": "taken"})), Some(Said::Over("taken".into())));
        assert_eq!(said(&json!({"type": "key", "key": "note", "tag": "BODY", "editable": false})), Some(Said::Key("note".into(), "BODY".into(), false)));
        assert_eq!(said(&json!({"type": "at"})), None);
    }

    #[test]
    fn the_script_ignores_the_same_elements_rust_does() {
        let script = include_str!("../../../assets/set-player.js");
        let listed = |name: &str, tags: &[&str]| format!("const {name} = [{}];", tags.iter().map(|tag| format!("\"{tag}\"")).collect::<Vec<_>>().join(", "));
        for listed in [listed("TYPING", &TYPING_TAGS), listed("PRESSABLE", &PRESSABLE_TAGS)] {
            assert!(script.contains(&listed), "{listed}");
        }
        assert!(script.contains("event.repeat") && script.contains("isContentEditable"));
    }

    #[test]
    fn a_session_taken_back_stops_listening() {
        assert_eq!(on_over(&Now::Playing, "taken"), Now::Paused, "the playhead stays");
        assert_eq!(on_over(&Now::Playing, "replaced"), Now::Paused, "a transition heard on Check: paused where it was");
        assert_eq!(on_over(&Now::Rendering { ahead: 3.0 }, "left"), Now::Idle);
    }

    use stelly_core::api::{MixCue, MixRender};

    fn cue(track_id: i64, transition: Option<(f64, f64)>) -> MixCue {
        MixCue { track_id, enters: 0.0, leaves: 0.0, transition, swap: None, own: None }
    }
    fn rendered(seconds: f64, tracks: Vec<MixCue>) -> MixRender {
        MixRender { key: "k".into(), stream: "/s".into(), seconds, rendered: seconds, done: true, failed: None, tracks }
    }
    fn runs() -> Vec<SetRun> {
        vec![
            SetRun { tracks: vec![1, 2], starts: vec![0.0, 200.0], from: 0.0, to: 400.0, key: Some("k".into()),
                     render: Some(rendered(500.0, vec![cue(1, Some((190.0, 210.0))), cue(2, None)])), failed: None },
            SetRun { tracks: vec![3], starts: vec![400.0], from: 400.0, to: 640.0, ..SetRun::default() },
            SetRun { tracks: vec![4, 5], starts: vec![640.0, 820.0], from: 640.0, to: 1000.0, key: Some("c".into()), ..SetRun::default() },
        ]
    }

    #[test]
    fn the_stretch_played_is_found_again_when_the_stretches_move() {
        let old = runs();
        let mut new = old.clone();
        new[2].render = Some(rendered(360.0, vec![cue(4, Some((170.0, 190.0))), cue(5, None)]));
        let (was, now) = (stretches(&old), stretches(&new));
        assert_eq!(carry_stretch(&was, &now, 4), 4, "a join, the same");
        assert!(matches!(was[5].piece, Piece::Rehearse { .. }) && matches!(now[5].piece, Piece::Stream { run: 2, .. }));
        assert_eq!(carry_stretch(&was, &now, 5), 5, "the way rehearsed, rendered now: the nearest");
        let mut fewer = old.clone();
        fewer[0].render.as_mut().unwrap().tracks[0].transition = None;
        let now = stretches(&fewer);
        assert_eq!(carry_stretch(&was, &now, 3), 2, "a stretch before it gone");
        assert_eq!(now[2].into, 4);
        assert_eq!(carry_stretch(&was, &now, 9), now.len(), "past the end stays past it");
    }

    #[test]
    fn a_render_that_failed_part_way_is_marked_where_it_stopped() {
        let mut run = runs().remove(0);
        assert_eq!(stopped_short(&run), None, "rendered whole");
        let render = run.render.as_mut().unwrap();
        (render.rendered, render.done, render.failed) = (300.0, false, Some("the disk is full".into()));
        assert_eq!(stopped_short(&run), Some((2, "the disk is full".into())), "the track it stopped in");
        run.render.as_mut().unwrap().rendered = 500.0;
        assert_eq!(stopped_short(&run), None, "failed only after its end");
    }

    #[test]
    fn a_skip_is_marked_once() {
        let mut skipped = vec![];
        mark(&mut skipped, 5, "no".into());
        mark(&mut skipped, 5, "no".into());
        mark(&mut skipped, 5, "gone".into());
        assert_eq!(skipped, vec![(5, "no".into()), (5, "gone".into())]);
    }

    #[test]
    fn a_play_that_sounds_is_playing_however_it_started() {
        assert_eq!(sounding_now(&Now::Starting), Now::Playing, "a seek in a stream already playing fires no \"playing\": the first \"at\" says it");
        assert_eq!(sounding_now(&Now::Playing), Now::Playing);
        assert_eq!(sounding_now(&Now::Paused), Now::Paused, "paused stays paused");
    }

    #[test]
    fn a_play_ended_while_paused_stays_paused_where_it_goes_on() {
        let listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(100.0), second: 390.0, now: Now::Paused, skipped: vec![], id: 1, renders: None };
        let mut paused = listen.clone();
        assert!(!go_on(&mut paused, Cursor::Night(400.0), Some(400.0), None, 2), "not driven while paused");
        assert_eq!((paused.now.clone(), paused.cursor, paused.second, paused.id), (Now::Paused, Cursor::Night(400.0), 400.0, 2), "moved on, a play of its own");
        let mut failed = listen.clone();
        go_on(&mut failed, Cursor::Night(400.0), Some(400.0), Some((2, "gone".into())), 2);
        assert_eq!(failed.skipped, vec![(2, "gone".into())]);
        let mut playing = Listen { now: Now::Playing, ..listen };
        assert!(go_on(&mut playing, Cursor::Stretch(4), None, None, 2), "playing: on at once");
        assert_eq!((playing.now, playing.cursor, playing.second), (Now::Asking, Cursor::Stretch(4), 390.0));
    }

    #[test]
    fn a_play_from_the_top_forgets_the_skips() {
        let listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(100.0), second: 100.0, now: Now::Idle, skipped: vec![(2, "gone".into())], id: 1, renders: None };
        assert_eq!(skips_kept(Some(listen.clone()), 0.0), vec![], "from the top");
        assert_eq!(skips_kept(Some(listen), 100.0), vec![(2, "gone".into())], "on from the playhead");
        assert_eq!(skips_kept(None, 100.0), vec![]);
    }

    #[test]
    fn a_play_asked_for_silences_the_one_before_while_it_waits() {
        let script = include_str!("../../../assets/set-player.js");
        assert!(script.contains("wait: () => {"), "the script can wait, holding the session");
        assert!(script.contains("if (!wanted || (error && error.name === \"AbortError\")) return;"), "paused while it loads is no failure");
        let begin = include_str!("listen_player.rs").split("fn begin(").nth(1).unwrap().split("\n}").next().unwrap().to_string();
        assert!(begin.contains("call(\"wait()\")"), "{begin}");
    }

    #[test]
    fn playing_again_after_the_end_starts_from_the_top() {
        let renders = SetRenders { revision: 1, runs: runs() };
        let listen = Listen { set: 3, mode: Mode::Night, cursor: Cursor::Night(1000.0), second: 1000.0, now: Now::Ended, skipped: vec![], id: 1, renders: Some(renders) };
        assert_eq!(play_from(&listen), 0.0, "ended");
        assert_eq!(play_from(&Listen { now: Now::Idle, ..listen.clone() }), 0.0, "stopped after it ended: the playhead at the end");
        assert_eq!(play_from(&Listen { now: Now::Idle, second: 700.0, ..listen.clone() }), 700.0, "stopped part way: on from there");
        assert_eq!(play_from(&Listen { now: Now::Idle, second: 700.0, renders: None, ..listen }), 700.0, "no runs read yet");
    }
}
