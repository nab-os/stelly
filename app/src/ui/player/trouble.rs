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

use super::*;
use crate::offline::{self, What};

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
}

impl From<anyhow::Error> for Fault {
    fn from(err: anyhow::Error) -> Self {
        if crate::backend::is_unreachable(&err) {
            Fault::Unreachable
        } else if crate::backend::is_refused(&err) {
            Fault::Refused(format!("{err:#}"))
        } else {
            Fault::Unsure(format!("{err:#}"))
        }
    }
}

impl Fault {
    fn words(&self) -> String {
        match self {
            Fault::Refused(why) => why.clone(),
            Fault::Unreachable => "Couldn't reach the server, trying again…".into(),
            Fault::Unsure(why) => format!("{why}, trying again…"),
        }
    }
}

/// How often the element failed on the same row, and when last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Faults {
    at: (u64, i64),
    count: u32,
    last: Instant,
}

/// Failing this often on the same row, each less than `FAULTS_APART` after
/// the one before, what the element is given is taken for unplayable.
const FAULTS: u32 = 3;
const FAULTS_APART: Duration = Duration::from_secs(60);
/// Between two tries of what does not load.
const TRY_EVERY: Duration = Duration::from_secs(2);
/// How many tries of a track the server is unsure of before the ones after
/// it are asked for, and how many of those.
const UNSURE_TRIES: u32 = 3;
const UNSURE_ROWS: usize = 3;
/// How long a track gone past stays said.
const SKIPPED_FOR: Duration = Duration::from_secs(60);
/// How long the element is left to get the rest of its stream from a server
/// that answers before it is sent there again, then twice that each time.
const STALLED_FOR: Duration = Duration::from_secs(10);
/// How near the end of its part a stream that ends has played it, seconds.
const NEAR_THE_END: f64 = 10.0;

/// What the output says of the sound now, see `Session::trouble`.
pub(super) fn said(mirror: &Mirror) -> Option<Trouble> {
    if mirror.silent {
        return Some(Trouble::Silent);
    }
    let (titles, _) = mirror.skipped.as_ref().filter(|(_, at)| at.elapsed() < SKIPPED_FOR)?;
    Some(Trouble::Skipped { titles: titles.clone() })
}

/// Whether what the element is given for the current row fails each time.
pub(super) fn keeps_failing(mirror: &Mirror) -> bool {
    let at = mirror.session().current().map(|track| (mirror.session().cue, track.id));
    mirror.faults.is_some_and(|faults| Some(faults.at) == at && faults.count >= FAULTS && faults.last.elapsed() < FAULTS_APART)
}

/// Whether the stream the element holds has ended well before the current
/// track's part of it has: its connection was lost, not the track over.
pub(super) fn cut_short(mirror: &Mirror) -> bool {
    if mirror.loaded.is_none_or(|loaded| loaded.mix.is_none()) || mirror.standing_in.is_some() {
        return false;
    }
    held_place(mirror, f64::INFINITY).is_some_and(|end| mirror.streamed + NEAR_THE_END < end)
}

/// Whether the load of `ticket` is still the one under way.
fn wanted(ticket: u64) -> bool {
    mirror().loading == Some(ticket)
}

/// Give the element `track`, the row `index`: from its mix's stream when
/// `mixed`, else itself, and see to it when that fails, see the module.
pub(super) async fn start(mut player: Player, track: RemoteTrack, index: usize, ticket: u64, mixed: bool) {
    let from = mirror().clocked.position();
    let mut unsure = 0;
    loop {
        let broken = !mixed && keeps_failing(&mirror());
        let came = match mixed {
            true => load_mix(player, &track, index, ticket).await,
            false if broken => Err(Fault::Refused("its audio does not play".into())),
            false => load(player, &track, index, ticket).await,
        };
        let Err(fault) = came else { return };
        if !wanted(ticket) {
            return;
        }
        crate::timings::end("play-failed", "play", "");
        eprintln!("“{}” does not load: {}", track.title, fault.words());
        player.status.set(Some(fault.words()));
        transport("stellyHush");
        mirror().sounding = false;
        if !mirror().session().playing {
            // Nobody waits for it: tried again once play is pressed.
            mirror().silent = false;
            while !mirror().session().playing {
                tokio::time::sleep(Duration::from_millis(300)).await;
                if !wanted(ticket) {
                    return;
                }
            }
            continue;
        }
        match &fault {
            Fault::Refused(_) => match next_that_plays(player, index, usize::MAX).await {
                Next::Row(row) => return go_past(player, ticket, index, row),
                Next::None => {
                    stop(player, ticket, from);
                    continue;
                }
                Next::Unsure => {}
            },
            Fault::Unsure(_) => {
                unsure += 1;
                if unsure % UNSURE_TRIES == 0 {
                    // One that plays says it was the track after all.
                    if let Next::Row(row) = next_that_plays(player, index, UNSURE_ROWS).await {
                        return go_past(player, ticket, index, row);
                    }
                }
            }
            Fault::Unreachable => {}
        }
        if !wanted(ticket) {
            return;
        }
        fall_silent(player, from);
        tokio::time::sleep(TRY_EVERY).await;
        if !wanted(ticket) {
            return;
        }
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

/// The first row past `index` that plays, of `among` rows at most, each asked
/// for in turn.
async fn next_that_plays(player: Player, index: usize, among: usize) -> Next {
    let session = mirror().session().clone();
    let mut unsure = false;
    for (row, track) in session.queue.iter().enumerate().skip(index + 1).take(among) {
        match plays(player, &session, row, track).await {
            Ok(()) => return Next::Row(row),
            Err(Fault::Refused(_)) => {}
            Err(Fault::Unreachable) => return Next::Unsure,
            Err(Fault::Unsure(_)) => unsure = true,
        }
    }
    if unsure || session.queue.len() > (index + 1).saturating_add(among) { Next::Unsure } else { Next::None }
}

/// Whether the row plays: from its mix's stream, rendered, or itself.
async fn plays(player: Player, session: &Session, row: usize, track: &RemoteTrack) -> Result<(), Fault> {
    if let Some(streamed) = session.streamed(row) {
        let key = &streamed.render.key;
        if offline::render(key).is_some() || backend().mix_render_status(key, None).await?.is_some_and(|render| render.done) {
            return Ok(());
        }
    }
    if !track.streamable || track.artist_id.is_some_and(is_hidden) {
        return Err(Fault::Refused("not streamable here".into()));
    }
    stream_url(track.id, *player.quality.peek()).await?;
    Ok(())
}

/// Go on from row `index` to row `row`, the ones from the first to before the
/// other not playing.
fn go_past(player: Player, ticket: u64, index: usize, row: usize) {
    let titles = {
        let mut mirror = mirror();
        if mirror.loading != Some(ticket) {
            return;
        }
        let titles: Vec<String> = mirror.session().queue[index..row].iter().map(|track| track.title.clone()).collect();
        mirror.silent = false;
        mirror.heard = 0.0;
        mirror.skipped = Some((titles.clone(), Instant::now()));
        titles
    };
    eprintln!("gone past {titles:?}, which can't play");
    commit(player, Op::Jump { index: row });
    report_position(player);
}

/// Nothing left in the queue plays: stop where it is, at second `position`,
/// and say so. Pressing play tries again.
fn stop(player: Player, ticket: u64, position: f64) {
    let index = {
        let mut mirror = mirror();
        if mirror.loading != Some(ticket) {
            return;
        }
        mirror.silent = false;
        mirror.session().index
    };
    commit(player, Op::Report { index, playing: false, position, trouble: Some(Trouble::NothingPlays) });
}

/// The element sounds nothing though the session plays, which stays at second
/// `position` of the track until it does, and says so.
fn fall_silent(player: Player, position: f64) {
    {
        let mut mirror = mirror();
        if mirror.silent || !mirror.is_output() || !mirror.session().playing {
            return;
        }
        mirror.silent = true;
        mirror.heard = position;
    }
    report_position(player);
}

/// The element plays, heard again when it was silent.
pub(super) fn sounds_again(player: Player) {
    {
        let mut mirror = mirror();
        if !mirror.silent || mirror.loading.is_some() {
            return;
        }
        mirror.silent = false;
    }
    report_position(player);
}

/// The element failed on what it was given: given it afresh, a URL signed
/// anew or a render asked for again. Failing over and over, the row is taken
/// for one that can't play, see `keeps_failing`.
pub(super) fn element_failed(player: Player) {
    {
        let mut mirror = mirror();
        let Some(track) = mirror.session().current().map(|track| track.id) else { return };
        let at = (mirror.session().cue, track);
        let before = mirror.faults.filter(|faults| faults.at == at && faults.last.elapsed() < FAULTS_APART);
        mirror.faults = Some(Faults { at, count: before.map_or(0, |faults| faults.count) + 1, last: Instant::now() });
        mirror.loading = None;
        mirror.loaded = None;
        mirror.sounding = false;
        signed().urls.retain(|&(id, _), _| id != track);
    }
    follow(player);
}

/// The element says it plays and has stood still for a few seconds. When the
/// server is gone, or what it needs is held here, it is given that afresh,
/// see `start`; else left a while to get there by itself.
pub(super) fn gone_quiet(player: Player) {
    let heard = {
        let mirror = mirror();
        if !mirror.is_output() || mirror.silent {
            return;
        }
        mirror.heard
    };
    fall_silent(player, heard);
    RENDER_ASK.notify_one();
    spawn_forever(async move {
        let since = Instant::now();
        let mut patience = STALLED_FOR;
        loop {
            let (what, at) = {
                let mirror = mirror();
                if !mirror.silent || !mirror.is_output() || !mirror.session().playing {
                    return;
                }
                let Some(loaded) = mirror.loaded else { return };
                let render = mirror.held.as_ref().filter(|_| loaded.mix.is_some() && mirror.standing_in.is_none());
                (render.map_or(What::Track(loaded.track), |render| What::Mix(render.key.clone())), mirror.streamed)
            };
            let lost = match &what {
                _ if offline::url(&what).is_some() => true,
                What::Mix(key) => backend().mix_render_status(key, Some(at)).await.is_err(),
                What::Track(_) => backend().rooms().await.is_err(),
            };
            if lost || since.elapsed() >= patience {
                patience *= 2;
                {
                    let mut mirror = mirror();
                    if !mirror.silent {
                        return;
                    }
                    mirror.loading = None;
                    mirror.loaded = None;
                    mirror.sounding = false;
                }
                follow(player);
                if lost {
                    return;
                }
            }
            tokio::time::sleep(TRY_EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_is_the_tracks_or_the_servers() {
        let unsure = Fault::from(anyhow::anyhow!("server returned 500: provider down"));
        assert!(matches!(unsure, Fault::Unsure(_)));
        assert!(unsure.words().ends_with("trying again…"), "{}", unsure.words());
        assert_eq!(Fault::Refused("gone".into()).words(), "gone");
    }

    fn output(ids: &[i64]) -> Mirror {
        let mut mirror = Mirror { me: 7, ..Mirror::default() };
        let track = |&id: &i64| RemoteTrack { id, title: format!("t{id}"), duration: Some(1000), streamable: true, ..Default::default() };
        mirror.clocked.session = Session { queue: ids.iter().map(track).collect(), output: Some(7), mixed: true, ..Session::default() };
        mirror
    }

    #[test]
    fn a_row_that_keeps_failing_is_told_from_one_that_failed_once() {
        let mut mirror = output(&[1, 2]);
        let faults = |count| Some(Faults { at: (0, 1), count, last: Instant::now() });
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
        mirror.silent = true;
        assert_eq!(said(&mirror), Some(Trouble::Silent));
    }
}
