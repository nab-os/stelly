//! The queue kept sounding when something fails, on the device that makes the
//! sound: no other one decides anything here, they only show what it says,
//! see `Session::trouble`.
//!
//! - A track that can't play is gone past, to the next one that does, and
//!   that is said. Whether the next plays is asked before going there, so a
//!   queue is never run through, and one where nothing plays stops.
//! - With the server or a provider not answering, the same place is tried
//!   again until it plays: it is not the track's fault, and the next would
//!   fare no better. What the element held meanwhile is hushed, being
//!   another song than the one on the screen.
//! - One `Silence` stands from the first that is known of it to the sound's
//!   return, whatever is tried meanwhile. Someone always sees to it: while
//!   the element holds nothing, the load under way, see `start`; once it
//!   holds something, the element, which says every second that it stands
//!   still, see `gone_quiet`.
//! - What follows is held on this device ahead of being played, see
//!   `hold_ahead`, and once that has run out too, a set kept here goes on
//!   from its copy.

use super::*;
use crate::offline::{self, What};
use std::future::Future;

/// Why the element could not be given what the session is at.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Fault {
    /// The track itself: asked again, the answer would be the same.
    Refused(String),
    /// The server did not answer.
    Unreachable,
    /// It answered with an error that may pass: a provider of music down,
    /// say. An older server says so of a track gone too.
    Unsure(String),
    /// What is rehearsed is not rendered there yet, which is waited for.
    Rendering,
    /// The element failed on it over and over: the track's audio, or where
    /// all of them come from.
    Broken,
}

impl From<anyhow::Error> for Fault {
    fn from(err: anyhow::Error) -> Self {
        if crate::backend::is_unreachable(&err) {
            Fault::Unreachable
        } else if crate::backend::is_unplayable(&err) {
            Fault::Refused(format!("{err:#}"))
        } else {
            Fault::Unsure(format!("{err:#}"))
        }
    }
}

impl Fault {
    /// What the player says of it, of the track `title`. Why it is refused is
    /// the provider's own words, for the log.
    fn words(&self, title: &str) -> String {
        match self {
            Fault::Refused(_) => format!("“{title}” can't play"),
            Fault::Unreachable => "Couldn't reach the server, trying again…".into(),
            Fault::Unsure(why) => format!("{why}, trying again…"),
            Fault::Broken => format!("“{title}” does not play, trying again…"),
            Fault::Rendering => String::new(),
        }
    }
}

/// No sound comes out though the queue should play.
#[derive(Clone, Copy, Debug)]
pub(super) struct Silence {
    /// The session's place, and the second of the track it stands still at.
    pub(super) at: (u64, i64),
    pub(super) position: f64,
    /// When the element was last given what it plays, or more of it last came,
    /// and how long it is left from then to get there by itself.
    given: Instant,
    patience: Duration,
    /// When the server was last asked whether it is there, and since when it
    /// has given no answer.
    asked: Option<Instant>,
    unreached: Option<Instant>,
}

impl Silence {
    pub(super) fn new(at: (u64, i64), position: f64) -> Self {
        Silence { at, position, given: Instant::now(), patience: STALLED_FOR, asked: None, unreached: None }
    }
}

/// How often the element failed at a place without playing on in between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Faults {
    at: (u64, i64),
    count: u32,
    /// Where it was first heard again since the last.
    from: Option<f64>,
}

/// Failing this often without `PLAYS_ON` seconds heard in between, what the
/// element is given may be unplayable.
const FAULTS: u32 = 3;
const PLAYS_ON: f64 = 5.0;
/// How long the server is given to answer when nothing sounds: at first, and
/// at most, a slow one being given longer each time.
const ANSWER: Duration = Duration::from_secs(4);
const ANSWER_LATEST: Duration = Duration::from_secs(20);
/// Between two tries of what does not load.
const TRY_EVERY: Duration = Duration::from_secs(2);
/// How long the server is out of reach, each time it is asked, before a set
/// kept on this device goes on from its copy: a restart of it is shorter.
const COPY_AFTER: Duration = Duration::from_secs(4);
/// How many tries of a track the server is unsure of before the ones after
/// it are asked for, and how many of those: one of them played by the server
/// now says that it is the track after all.
const UNSURE_TRIES: u32 = 3;
const UNSURE_ROWS: usize = 3;
/// How long a track gone past stays said.
const SKIPPED_FOR: Duration = Duration::from_secs(60);
/// How long the element is left to get the rest of its stream from a server
/// that answers, once it was sent there again, twice that each time.
const STALLED_FOR: Duration = Duration::from_secs(10);
/// How near the end of its part a stream that ends has played it, seconds.
const NEAR_THE_END: f64 = 10.0;

/// What the output says of the sound now, see `Session::trouble`.
pub(super) fn said(mirror: &Mirror) -> Option<Trouble> {
    if let Some(since) = mirror.slept {
        return Some(Trouble::Slept { since });
    }
    if mirror.silence.is_some() {
        return Some(if mirror.rendering && mirror.rehearsing() { Trouble::Rendering } else { Trouble::Silent });
    }
    if let Some(stand_in) = mirror.standing_in.filter(|_| mirror.rehearsing()) {
        return Some(Trouble::Unmixed { failed: stand_in.failed });
    }
    let (titles, _) = mirror.skipped.as_ref().filter(|(_, at)| at.elapsed() < SKIPPED_FOR)?;
    Some(Trouble::Skipped { titles: titles.clone() })
}

/// Whether what the element is given for the current row fails each time.
pub(super) fn keeps_failing(mirror: &Mirror) -> bool {
    mirror.faults.is_some_and(|faults| Some(faults.at) == mirror.place() && faults.count >= FAULTS)
}

/// Whether the stream the element holds has ended well before the current
/// track's part of it has: its connection was lost, not the track over.
pub(super) fn cut_short(mirror: &Mirror) -> bool {
    if mirror.loaded.is_none_or(|loaded| loaded.mix.is_none()) || mirror.standing_in.is_some() {
        return false;
    }
    held_place(mirror, f64::INFINITY).is_some_and(|end| mirror.streamed + NEAR_THE_END < end)
}

/// What was asked of the server, which not answering `within` is out of reach.
async fn answered<T>(within: Duration, asked: impl Future<Output = Result<T, impl Into<Fault>>>) -> Result<T, Fault> {
    tokio::time::timeout(within, asked).await.map_or(Err(Fault::Unreachable), |came| came.map_err(Into::into))
}

/// Why something was not answered in time: the server gone, or only slow to
/// get at the track, which no copy is to take the queue's place for.
async fn no_answer() -> Fault {
    match answered(ANSWER, backend().rooms()).await {
        Err(Fault::Unreachable) => Fault::Unreachable,
        _ => Fault::Unsure("The server is slow to answer".into()),
    }
}

/// Give the element the current row, by the load `ticket`: from its mix's
/// stream, else the track itself. See to it when that fails, until it is
/// given or another load takes over, see the module.
pub(super) async fn start(mut player: Player, ticket: u64) {
    let mut patience = ANSWER;
    let mut unsure = 0;
    loop {
        // Looked at afresh each time: the queue changes meanwhile.
        let Some(row) = Row::now(&mirror(), ticket) else { return };
        let loading = async {
            match row.mixed {
                true => load_mix(player, &row).await,
                false if keeps_failing(&mirror()) => Err(Fault::Broken),
                false => load(player, &row).await,
            }
        };
        let given = match tokio::time::timeout(patience, loading).await {
            Ok(given) => given,
            Err(_) => {
                fall_silent(player, &row);
                reached(false);
                Err(no_answer().await)
            }
        };
        if mirror().loading != Some(ticket) {
            return;
        }
        if !row.is_now(&mirror()) {
            continue;
        }
        let Err(fault) = given else { return };
        crate::timings::end("play-failed", "play", "");
        if fault != Fault::Rendering {
            eprintln!("“{}” does not load: {fault:?}", row.track.title);
        }
        mirror().rendering = fault == Fault::Rendering;
        // A rehearsal's wait is said by the bar's own line, see `playing::FromLine`.
        player.status.set((fault != Fault::Rendering).then(|| fault.words(&row.track.title)));
        transport("stellyHush");
        mirror().sounding = false;
        if !mirror().session().playing {
            // Nobody waits for it: tried again once play is pressed.
            while !mirror().session().playing {
                tokio::time::sleep(Duration::from_millis(300)).await;
                if mirror().loading != Some(ticket) {
                    return;
                }
            }
            continue;
        }
        if let Fault::Refused(_) = fault {
            let asking = next_that_plays(player, &row, usize::MAX, false);
            tokio::pin!(asking);
            // Found at once most often, with nothing worth saying.
            let next = match tokio::time::timeout(TRY_EVERY, &mut asking).await {
                Ok(next) => next,
                Err(_) => {
                    fall_silent(player, &row);
                    asking.await
                }
            };
            match next {
                Next::Row(next) if go_past(player, &row, next) => return,
                Next::None if stop(player, &row) => continue,
                _ if !row.is_now(&mirror()) => continue,
                _ => {}
            }
        }
        fall_silent(player, &row);
        patience = (patience * 2).min(ANSWER_LATEST);
        let gone = !reached(fault != Fault::Unreachable);
        match fault {
            Fault::Unreachable => {
                if gone && row.is_now(&mirror()) && go_on_from_copy(player) {
                    return;
                }
            }
            Fault::Unsure(_) | Fault::Broken => {
                unsure += 1;
                if fault == Fault::Broken || unsure % UNSURE_TRIES == 0 {
                    match next_that_plays(player, &row, UNSURE_ROWS, true).await {
                        Next::Row(next) if go_past(player, &row, next) => return,
                        // No reason to blame the track: given again.
                        _ => {
                            let mut mirror = mirror();
                            (mirror.faults, mirror.damaged) = (None, None);
                        }
                    }
                }
            }
            Fault::Refused(_) | Fault::Rendering => {}
        }
        tokio::time::sleep(TRY_EVERY).await;
    }
}

/// What comes after a row that can't play.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Next {
    /// The first row after it that does.
    Row(usize),
    /// None of them.
    None,
    /// Not known now: one could not be asked of.
    Unsure,
}

/// The first row past `row` that plays, of `among` rows at most, each asked
/// for in turn, `afresh` or not as `plays` has it.
async fn next_that_plays(player: Player, row: &Row, among: usize, afresh: bool) -> Next {
    let session = mirror().session().clone();
    let mut unsure = false;
    for (next, track) in session.queue.iter().enumerate().skip(row.index + 1).take(among) {
        match plays(player, &session, next, track, afresh).await {
            Ok(()) => return Next::Row(next),
            Err(Fault::Refused(_)) => {}
            Err(Fault::Unreachable) => return Next::Unsure,
            Err(Fault::Unsure(_) | Fault::Broken | Fault::Rendering) => unsure = true,
        }
    }
    if unsure || session.queue.len() > (row.index + 1).saturating_add(among) { Next::Unsure } else { Next::None }
}

/// Whether the row plays: from its mix's stream, rendered, or itself. To say
/// something of another track, it is asked `afresh`: the server has it now,
/// and its audio comes, neither of which a file held here tells.
async fn plays(player: Player, session: &Session, row: usize, track: &RemoteTrack, afresh: bool) -> Result<(), Fault> {
    if let Some(streamed) = session.streamed(row) {
        let key = &streamed.render.key;
        if !afresh && offline::render(key).is_some() {
            return Ok(());
        }
        if let Some(render) = answered(ANSWER, backend().mix_render_status(key, None)).await?.filter(|render| render.done) {
            return match afresh {
                true => answered(ANSWER, backend().audio_comes(&format!("{}{}", backend().base(), render.stream))).await,
                false => Ok(()),
            };
        }
    }
    if !track.streamable || track.artist_id.is_some_and(is_hidden) {
        return Err(Fault::Refused("not streamable here".into()));
    }
    if !afresh && offline::url(&What::Track(track.id)).is_some() {
        return Ok(());
    }
    // Not one signed earlier, which says nothing of now.
    let quality = *player.quality.peek();
    let file = answered(ANSWER, backend().file(track.id, quality)).await?;
    let url = file.0.clone();
    signed().keep((track.id, quality), file);
    if afresh {
        answered(ANSWER, backend().audio_comes(&url)).await?;
    }
    Ok(())
}

/// Go on from `row` to the row `next`, the ones from the first to before the
/// other not playing. False when the queue is no longer the one that was
/// asked about, or was paused, which going there would undo.
fn go_past(player: Player, row: &Row, next: usize) -> bool {
    let (titles, rehearsing) = {
        let mut mirror = mirror();
        if !row.is_now(&mirror) || !mirror.session().playing {
            return false;
        }
        let titles: Vec<String> = mirror.session().queue[row.index..next].iter().map(|track| track.title.clone()).collect();
        mirror.let_go();
        mirror.heard = 0.0;
        mirror.skipped = Some((titles.clone(), Instant::now()));
        (titles, mirror.rehearsing())
    };
    eprintln!("gone past {titles:?}, which can't play");
    // A row picked while only the transitions are heard is heard from the one
    // into it, which begins in the track that can't play.
    commit(player, if rehearsing { Op::At { index: next, position: 0.0 } } else { Op::Jump { index: next } });
    report_position(player);
    true
}

/// Nothing left in the queue plays: stop at `row`, and say so. Pressing play
/// tries again. False when the queue has changed meanwhile.
fn stop(player: Player, row: &Row) -> bool {
    if !row.is_now(&mirror()) {
        return false;
    }
    commit(player, Op::Report { index: row.index, playing: false, position: row.position, trouble: Some(Trouble::NothingPlays) });
    true
}

/// Nothing sounds of `row`, which stays where it was until it does. Said when
/// it begins, and again now and then: whoever changed the session since may
/// not have known.
fn fall_silent(player: Player, row: &Row) {
    if row.is_now(&mirror()) {
        silent_at(player, row.position);
    }
}

fn silent_at(player: Player, position: f64) {
    {
        let mut mirror = mirror();
        let Some(at) = mirror.place().filter(|_| mirror.should_sound()) else { return };
        if mirror.silence.is_none() {
            mirror.silence = Some(Silence::new(at, position));
        } else if mirror.reported.is_some_and(|at| at.elapsed() < REPORT_EVERY) {
            return;
        }
    }
    report_position(player);
}

/// Note that the server answered during this silence, or that it did not.
/// False once it has not for `COPY_AFTER`: one request lost says little.
fn reached(answered: bool) -> bool {
    let mut mirror = mirror();
    let Some(silence) = mirror.silence.as_mut() else { return true };
    if answered {
        silence.unreached = None;
        return true;
    }
    silence.unreached.get_or_insert_with(Instant::now).elapsed() < COPY_AFTER
}

/// The element's time moves, as sound does: heard again when it was silent.
pub(super) fn moves_on(player: Player) {
    {
        let mut mirror = mirror();
        let heard = mirror.heard;
        if mirror.faults.as_mut().is_some_and(|faults| heard > *faults.from.get_or_insert(heard) + PLAYS_ON) {
            mirror.faults = None;
        }
        if mirror.loading.is_some() || mirror.silence.take().is_none() {
            return;
        }
    }
    report_position(player);
}

/// The element failed on what it was given: given it afresh, a URL signed
/// anew or a render asked for again.
pub(super) fn element_failed(player: Player) {
    {
        let mut mirror = mirror();
        let Some(at) = mirror.place() else { return };
        let before = mirror.faults.filter(|faults| faults.at == at).map_or(0, |faults| faults.count);
        mirror.faults = Some(Faults { at, count: before + 1, from: None });
        signed().urls.retain(|&(id, _), _| id != at.1);
    }
    give_afresh(player);
}

fn give_afresh(player: Player) {
    mirror().let_go();
    follow(player);
}

/// The element stands still, or has not got to where it is to start, by what
/// load `ticket` gave it, `here` when that is a file of this device, more of
/// which still `comes` or not: said again every second for as long as it
/// lasts. While it should play, with the server gone or what it needs held
/// here, it is given that afresh, or the copy; with nothing more coming, that
/// once too, then again after a while.
pub(super) fn gone_quiet(player: Player, ticket: Option<u64>, here: bool, comes: bool) {
    let position = {
        let mirror = mirror();
        if !mirror.should_sound() || mirror.loaded.is_none() || (mirror.loading.is_some() && mirror.loading != ticket) {
            return;
        }
        // Still loading, what the element last said was of another place.
        if mirror.loading.is_some() { mirror.clocked.position() } else { mirror.heard }
    };
    silent_at(player, position);
    RENDER_ASK.notify_one();
    let (what, at, load) = {
        let mut mirror = mirror();
        let Some((loaded, silence)) = mirror.loaded.zip(mirror.silence) else { return };
        let render = mirror.held.as_ref().filter(|_| loaded.mix.is_some() && mirror.standing_in.is_none());
        let what = render.map_or(What::Track(loaded.track), |render| What::Mix(render.key.clone()));
        if silence.given.elapsed() >= silence.patience || (!here && offline::url(&what).is_some()) {
            drop(mirror);
            return give_again(player);
        }
        if comes {
            mirror.silence = Some(Silence { given: Instant::now(), ..silence });
            return;
        }
        if here || silence.asked.is_some_and(|at| at.elapsed() < ANSWER + TRY_EVERY) {
            return;
        }
        mirror.silence = Some(Silence { asked: Some(Instant::now()), ..silence });
        (what, mirror.streamed, mirror.tickets)
    };
    spawn_forever(async move {
        loop {
            let again = tokio::time::Instant::now() + TRY_EVERY;
            let answer = match &what {
                What::Mix(key) => answered(ANSWER, backend().mix_render_status(key, Some(at))).await.map(|render| render.is_some_and(|render| !waits_for(&render, at))),
                What::Track(_) => answered(ANSWER, backend().rooms()).await.map(|_| true),
            };
            let (first, started) = {
                let mut mirror = mirror();
                let started = mirror.loading.is_none();
                // It sounds again, or was given something else since.
                let same = mirror.tickets == load;
                let Some(silence) = mirror.silence.as_mut().filter(|_| same) else { return };
                silence.asked = Some(Instant::now());
                (silence.patience == STALLED_FOR, started)
            };
            let unreached = matches!(answer, Err(Fault::Unreachable));
            if unreached && reached(false) {
                tokio::time::sleep_until(again).await;
                continue;
            }
            if !unreached {
                reached(true);
            }
            match answer {
                Err(Fault::Unreachable) if go_on_from_copy(player) => {}
                Err(_) => give_again(player),
                // All there, and still nothing comes: its connection most
                // likely died in a drop that is over. Once, then it is only
                // slow.
                Ok(true) if started && first => give_again(player),
                Ok(_) => {}
            }
            return;
        }
    });
}

/// `give_afresh` during a silence, and leave it longer to get there.
fn give_again(player: Player) {
    if let Some(silence) = mirror().silence.as_mut() {
        (silence.given, silence.patience) = (Instant::now(), silence.patience * 2);
    }
    give_afresh(player);
}

/// With the server gone, a set kept on this device goes on from its copy, at
/// its next track that has not played, whatever the queue had been made into
/// since it started. False with no copy, or nothing of the set left. The
/// server is given this queue once it is back, as for a set started with it
/// gone, see `Session::resume_of`.
fn go_on_from_copy(mut player: Player) -> bool {
    {
        let mut mirror = mirror();
        let Some(set) = mirror.session().set.clone().filter(|set| !set.ended) else { return false };
        let Some(kept) = offline::of(set.id) else { return false };
        let Some(row) = next_unplayed(&kept.doc, &set.played) else { return false };
        let (pieces, at) = crate::ui::sets::copy_from(&kept, row);
        let locked = kept.doc.tracks[row..].iter().filter(|row| !row.open).map(|row| row.id).collect();
        let op = Op::StartSet { playing: Playing { played: Vec::new(), ..set.clone() }, pieces, at, locked };
        let (version, me) = (mirror.session().queue_version, mirror.me);
        // Not sent: the server is not there, and is told of it all at once.
        let _ = mirror.clocked.apply(op, version, me);
        let going_on = mirror.clocked.session.set.as_mut();
        if let Some(going_on) = going_on {
            let first = std::mem::replace(&mut going_on.played, set.played);
            going_on.played.extend(first);
        }
        mirror.outage = true;
        mirror.let_go();
    }
    eprintln!("the server is gone: the set goes on from the copy on this device");
    show(player);
    player.status.set(Some("Playing from the copy on this device".into()));
    true
}

/// The set's first row, after the last of its tracks that played, that has
/// not and is not gone.
fn next_unplayed(doc: &stelly_core::sets::SetDoc, played: &[i64]) -> Option<usize> {
    let from = doc.tracks.iter().rposition(|row| played.contains(&row.id)).map_or(0, |last| last + 1);
    (from..doc.tracks.len()).find(|&row| !doc.gone.contains(&doc.tracks[row].id))
}

/// How much of what follows is held on this device, seconds and bytes: about
/// as much as a prepared set's one stream has the element fetch ahead, and on
/// the disk rather than in memory. Lossless tracks played on their own are
/// what the bytes are for.
const HOLD: f64 = 3600.0;
const HOLD_BYTES: u64 = 600_000_000;
const HOLD_EVERY: Duration = Duration::from_secs(3);
/// How long what could not be held is left before it is tried again.
const MISSED_FOR: Duration = Duration::from_secs(120);

/// Hold what follows on the output, for as long as a set or a mixed queue
/// plays there. The stream playing too, though the element fetches it by
/// itself: how far ahead is the webview's own affair, and nothing can be read
/// back from it, so its bytes come down twice, some 144 MB an hour at
/// 320 kbps. The connection lost, the element is moved to this device's own
/// file of it before what it fetched runs out, see `stay_here`.
pub(super) async fn hold_ahead(player: Player) {
    // What could not be had, and when, so that it does not keep the rest from
    // being held.
    let mut missed: HashMap<What, Instant> = HashMap::new();
    loop {
        tokio::time::sleep(HOLD_EVERY).await;
        let (following, given, wanted, gone) = {
            let mirror = mirror();
            // The mix may have been edited since into other renders than the
            // element was given.
            let given = mirror.held.iter().chain(mirror.queued.iter().filter_map(|queued| queued.held.as_ref()));
            let given: Vec<What> = given.map(|render| What::Mix(render.key.clone())).collect();
            // Only rehearsed, it would have the server render, and this device
            // fetch, more than is listened to.
            (following(&mirror), given, mirror.session().playing && !mirror.rehearsing(), mirror.outage)
        };
        let whats: Vec<What> = following.iter().map(|(what, _)| what.clone()).chain(given).collect();
        offline::hold_only(&whats);
        if !wanted || gone {
            continue;
        }
        missed.retain(|_, at| at.elapsed() < MISSED_FOR);
        let mut asked = false;
        for (what, mix) in following {
            if offline::ahead_bytes() >= HOLD_BYTES {
                break;
            }
            if missed.contains_key(&what) || offline::url(&what).is_some() {
                continue;
            }
            let render = match (&what, mix) {
                // One at a time goes on to its end, the soonest.
                (What::Mix(key), Some(mix)) => {
                    let status = if asked { backend().mix_render_status(key, None).await } else { backend().mix_render_whole(key).await };
                    match status {
                        Ok(Some(render)) if render.done => Some(render),
                        Ok(None) if !asked => {
                            if let Ok(render) = render_of(&mix, None).await {
                                let mut mirror = mirror();
                                // Not the one that plays, which has what it needs.
                                if mirror.held.as_ref().is_none_or(|held| held.key != mix.key) {
                                    take_render(&mut mirror, &mix, &render);
                                } else if render.key != mix.key {
                                    missed.insert(what, Instant::now());
                                }
                            }
                            asked = true;
                            continue;
                        }
                        Ok(_) => {
                            asked = true;
                            continue;
                        }
                        Err(_) => break,
                    }
                }
                _ => None,
            };
            // The queue may have changed meanwhile: looked at again after each.
            let url = match (&render, &what) {
                (Some(render), _) => Ok(format!("{}{}", backend().base(), render.stream)),
                (None, What::Track(id)) => stream_url(*id, *player.quality.peek()).await,
                (None, What::Mix(_)) => continue,
            };
            let held = match url {
                Ok(url) => offline::hold(&what, &url, render).await,
                Err(err) => Err(err),
            };
            if let Err(err) = held {
                eprintln!("what follows is not held here: {err:#}");
                missed.insert(what, Instant::now());
            }
            break;
        }
    }
}

/// What the output plays from the current row on, up to `HOLD` seconds from
/// now, each once: the streams, and the tracks that play on their own.
fn following(mirror: &Mirror) -> Vec<(What, Option<MixSegment>)> {
    let session = mirror.session();
    let set_on = session.set.as_ref().is_some_and(|set| !set.ended);
    if !mirror.is_output() || !(set_on || session.mixed) {
        return Vec::new();
    }
    let mut following: Vec<(What, Option<MixSegment>)> = Vec::new();
    let starts = session.row_starts(mirror.clocked.position());
    for (row, _) in (session.index..session.queue.len()).zip(starts).take_while(|(_, start)| *start < HOLD) {
        let next = match session.streamed(row) {
            Some(streamed) => (What::Mix(streamed.render.key.clone()), Some(streamed.render.clone())),
            None if session.queue[row].streamable => (What::Track(session.queue[row].id), None),
            None => continue,
        };
        if !following.iter().any(|(what, _)| *what == next.0) {
            following.push(next);
        }
    }
    following
}

/// With the connection lost, keep the element on what this device holds.
/// Apart from `hold_ahead`, whose download may hang on that connection.
pub(super) async fn stay_here(player: Player) {
    loop {
        tokio::time::sleep(HOLD_EVERY).await;
        move_here(player);
    }
}

/// The connection lost, hand the element over to this device's own file of
/// the stream it is in, when it holds one: the same sound, so nothing is
/// heard of it. What it goes on to is looked up again once.
pub(super) fn move_here(player: Player) {
    let first = {
        let mut mirror = mirror();
        if !mirror.outage {
            mirror.moved_here = None;
            return;
        }
        let first = mirror.moved_here.is_none();
        if first {
            mirror.moved_here = Some(String::new());
            mirror.queued = None;
        }
        first
    };
    if first {
        follow(player);
    }
    let (url, until, begins, cut) = {
        let mut mirror = mirror();
        let in_stream = mirror.loaded.is_some_and(|loaded| loaded.mix.is_some()) && mirror.standing_in.is_none();
        if !mirror.is_output() || !mirror.sounding || mirror.loading.is_some() || !in_stream {
            return;
        }
        let Some(held) = mirror.held.as_ref().filter(|held| mirror.moved_here.as_ref() != Some(&held.key)) else { return };
        let (key, until) = (held.key.clone(), held.seconds - NEAR);
        let Some(url) = offline::url(&What::Mix(key.clone())) else { return };
        mirror.moved_here = Some(key);
        // It may have begun far into the stream, see `Mirror::begins`: the
        // file is whole, and is begun there too.
        (url, until, mirror.begins, mirror.reads_through(mirror.streamed))
    };
    document::eval(&format!(
        "window.stellyHandOver && window.stellyHandOver({}, {until}, {begins}, 1, undefined, {cut});",
        serde_json::to_string(&url).unwrap_or_else(|_| "''".into()),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::sets::{SetDoc, SetTrack};

    #[test]
    fn a_fault_is_the_tracks_or_the_servers() {
        let unsure = Fault::from(anyhow::anyhow!("server returned 500: provider down"));
        assert!(matches!(unsure, Fault::Unsure(_)));
        assert!(unsure.words("Tune").ends_with("trying again…"), "{}", unsure.words("Tune"));
        assert_eq!(Fault::Refused("HTTP 404".into()).words("Tune"), "“Tune” can't play");
    }

    #[test]
    fn a_set_goes_on_after_the_last_of_its_tracks_that_played() {
        let doc = SetDoc { tracks: (1..=6).map(|id| SetTrack { id, ..SetTrack::default() }).collect(), gone: vec![5], ..SetDoc::default() };
        // Started at 3 by the clock, then a request, 40, and 4.
        assert_eq!(next_unplayed(&doc, &[3, 40, 4]), Some(5), "neither 1 nor 2, passed by the clock, nor 5, gone");
        assert_eq!(next_unplayed(&doc, &[]), Some(0));
        assert_eq!(next_unplayed(&doc, &[6]), None);
    }

    fn output(ids: &[i64]) -> Mirror {
        let mut mirror = Mirror { me: 7, ..Mirror::default() };
        let track = |&id: &i64| RemoteTrack { id, title: format!("t{id}"), duration: Some(1000), streamable: true, ..Default::default() };
        mirror.clocked.session = Session { queue: ids.iter().map(track).collect(), output: Some(7), mixed: true, ..Session::default() };
        mirror
    }

    #[test]
    fn an_hour_of_what_follows_is_held_and_only_where_it_sounds() {
        let mut mirror = output(&[1, 2, 3, 4, 5, 6]);
        let whats = |mirror: &Mirror| following(mirror).into_iter().map(|(what, _)| what).collect::<Vec<_>>();
        assert_eq!(whats(&mirror), [1, 2, 3, 4].map(What::Track), "4 starts within the hour, 5 does not");
        mirror.clocked.session.mixed = false;
        assert!(whats(&mirror).is_empty(), "an album is left to the element");
        mirror.clocked.session.set = Some(Playing::default());
        assert_eq!(whats(&mirror).len(), 4);
        mirror.me = 8;
        assert!(whats(&mirror).is_empty(), "the sound is another device's");
    }

    #[test]
    fn a_row_that_keeps_failing_is_told_from_one_that_failed_once() {
        let mut mirror = output(&[1, 2]);
        let faults = |count| Some(Faults { at: (0, 1), count, from: None });
        mirror.faults = faults(FAULTS - 1);
        assert!(!keeps_failing(&mirror));
        mirror.faults = faults(FAULTS);
        assert!(keeps_failing(&mirror));
        mirror.clocked.session.index = 1;
        assert!(!keeps_failing(&mirror), "another row starts afresh");
    }

    #[test]
    fn silence_is_said_before_what_was_skipped() {
        let mut mirror = output(&[1]);
        assert_eq!(said(&mirror), None);
        mirror.skipped = Some((vec!["Gone".into()], Instant::now()));
        assert_eq!(said(&mirror), Some(Trouble::Skipped { titles: vec!["Gone".into()] }));
        mirror.silence = Some(Silence::new((0, 1), 0.0));
        assert_eq!(said(&mirror), Some(Trouble::Silent));
    }
}
