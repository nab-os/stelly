//! Tracks that disappear from a set: found days before the night rather
//! than on it, told to whose set it is, and settled by them. The set plays
//! around a track gone, see `sets::render_runs`; no other song is ever put
//! in its place but by hand. The same one from another release is, and said.
//!
//! What no provider plays is asked of them once a day for the sets to come,
//! and a render that fails on a track says so at once. One miss is not
//! enough: a track is gone when it is still missing hours later.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::Result;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use stelly_core::api::{MixWay, Offer, SetAlert, TrackMeta, Unavailable, SET_STRETCH};
use stelly_core::mixing::OK_FROM;
use stelly_core::sets::{rows_in_runs, SetDoc, SetEdit};
use tokio::sync::Notify;

use crate::{AppState, Failure};

/// How often the sets are looked over, and how long a track that plays is
/// left before it is asked of again.
const EVERY: Duration = Duration::from_secs(300);
const PLAYS_FOR: i64 = 86_400;
/// The same of one missing, until it is gone, and since.
const MISSING_FOR: i64 = MISSING_SOON;
const GONE_FOR: i64 = 6 * 3_600;
/// Between two asks of the provider, which has the music to play too.
const PACE: Duration = Duration::from_millis(1_500);
/// The most asked in one look.
const AT_ONCE: usize = 60;
/// How long a track is missing before it is gone, and how long when the set
/// starts within `SOON`, seconds.
const MISSING: i64 = 3 * 3_600;
const MISSING_SOON: i64 = 600;
const SOON: i64 = 12 * 3_600;
/// How many tracks are offered in its place, and how many are weighed.
const OFFERS: usize = 3;
const WEIGHED: usize = 200;

diesel::table! {
    set_gone (set_id, track_id) {
        set_id -> BigInt,
        track_id -> BigInt,
        first -> BigInt,
        gone -> Bool,
        swapped_to -> Nullable<BigInt>,
        answered -> Bool,
        undone -> Bool,
        told -> BigInt,
    }
}

diesel::table! {
    notices (user_id) {
        user_id -> BigInt,
        url -> Text,
    }
}

const TABLE: &str = "CREATE TABLE IF NOT EXISTS set_gone (
    set_id     INTEGER NOT NULL,
    track_id   INTEGER NOT NULL,
    -- When it was first missing, Unix seconds.
    first      INTEGER NOT NULL,
    -- Missing long enough to be gone, rather than for now.
    gone       BOOLEAN NOT NULL DEFAULT 0,
    -- The same song from another release, put in its place.
    swapped_to INTEGER,
    -- The person has seen it, or leaves the hole.
    answered   BOOLEAN NOT NULL DEFAULT 0,
    -- They put it back, so it is not swapped again.
    undone     BOOLEAN NOT NULL DEFAULT 0,
    -- What was sent of it: 1 when found, 2 on the day.
    told       INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (set_id, track_id)
);
CREATE TABLE IF NOT EXISTS notices (
    user_id INTEGER PRIMARY KEY,
    -- An ntfy topic's address.
    url     TEXT NOT NULL
);";

pub fn ensure_schema(conn: &mut SqliteConnection) -> Result<()> {
    conn.batch_execute(TABLE)?;
    Ok(())
}

/// A track missing from a set, as it is kept.
#[derive(Clone, Debug, PartialEq, Queryable, Selectable)]
#[diesel(table_name = set_gone)]
pub struct Row {
    pub set_id: i64,
    pub track_id: i64,
    pub first: i64,
    pub gone: bool,
    pub swapped_to: Option<i64>,
    pub answered: bool,
    pub undone: bool,
    pub told: i64,
}

/// What is known missing from set `set`.
pub fn rows(conn: &mut SqliteConnection, set: i64) -> Result<Vec<Row>> {
    Ok(set_gone::table.filter(set_gone::set_id.eq(set)).order(set_gone::track_id).select(Row::as_select()).load(conn)?)
}

/// The tracks `doc` plays around. Asked of a database from before there
/// were any, none.
pub fn of(conn: &mut SqliteConnection, doc: &SetDoc) -> Vec<i64> {
    let gone: HashSet<i64> = rows(conn, doc.id).unwrap_or_default().into_iter().filter(|row| row.gone && row.swapped_to.is_none()).map(|row| row.track_id).collect();
    doc.tracks.iter().map(|row| row.id).filter(|id| gone.contains(id)).collect()
}

/// `track` of `set` is missing at `now`, the set starting at `starts_at`
/// when it has a day. Whether that makes it gone, when it was not.
fn missing(conn: &mut SqliteConnection, set: i64, track: i64, starts_at: Option<i64>, now: i64) -> Result<bool> {
    diesel::insert_or_ignore_into(set_gone::table).values((set_gone::set_id.eq(set), set_gone::track_id.eq(track), set_gone::first.eq(now))).execute(conn)?;
    let row: Row = set_gone::table.find((set, track)).select(Row::as_select()).first(conn)?;
    if row.gone || !is_gone(row.first, starts_at, now) {
        return Ok(false);
    }
    diesel::update(set_gone::table.find((set, track))).set(set_gone::gone.eq(true)).execute(conn)?;
    Ok(true)
}

/// Whether a track first missing at `first` and still at `now` is gone, not
/// for now only.
fn is_gone(first: i64, starts_at: Option<i64>, now: i64) -> bool {
    let soon = starts_at.is_some_and(|start| start - now < SOON);
    now - first >= if soon { MISSING_SOON } else { MISSING }
}

/// `track` plays: forgotten, unless it was swapped, which stays said.
fn plays(conn: &mut SqliteConnection, set: i64, track: i64) -> Result<()> {
    diesel::delete(set_gone::table.find((set, track)).filter(set_gone::swapped_to.is_null())).execute(conn)?;
    Ok(())
}

/// Forget what is missing of sets deleted, and of tracks no longer in one.
fn tidy(conn: &mut SqliteConnection, sets: &[SetDoc]) -> Result<()> {
    let known: Vec<Row> = set_gone::table.select(Row::as_select()).load(conn)?;
    for row in known {
        let doc = sets.iter().find(|doc| doc.id == row.set_id);
        let held = |id: i64| doc.is_some_and(|doc| doc.tracks.iter().any(|track| track.id == id));
        if !held(row.swapped_to.unwrap_or(row.track_id)) {
            diesel::delete(set_gone::table.find((row.set_id, row.track_id))).execute(conn)?;
        }
    }
    Ok(())
}

pub fn notice_url(conn: &mut SqliteConnection, user: i64) -> Result<Option<String>> {
    Ok(notices::table.find(user).select(notices::url).first(conn).optional()?)
}

/// Where to send `user` what is told, or nowhere.
pub fn set_notice_url(conn: &mut SqliteConnection, user: i64, url: Option<&str>) -> Result<()> {
    diesel::delete(notices::table.find(user)).execute(conn)?;
    if let Some(url) = url {
        diesel::insert_into(notices::table).values((notices::user_id.eq(user), notices::url.eq(url))).execute(conn)?;
    }
    Ok(())
}

pub fn forget_user(conn: &mut SqliteConnection, user: i64) -> Result<()> {
    set_notice_url(conn, user, None)
}

/// What a provider says of a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Says {
    Plays,
    Missing,
    /// It failed otherwise: nothing of the track.
    Nothing,
}

fn says(found: Result<String>, track: i64) -> Says {
    match found {
        Ok(_) => Says::Plays,
        Err(err) => match stelly_core::api::unplayable(&format!("{}{track}: {err:#}", stelly_core::api::FETCHING)) {
            Some(it) if it.why != Unavailable::Unknown => Says::Missing,
            _ => Says::Nothing,
        },
    }
}

/// The tracks of `doc` to ask about at `now`: those of its stretches not
/// rendered, `ready` telling which are, last asked of long enough ago.
fn to_ask(doc: &SetDoc, ready: &[bool], known: &[Row], asked: &HashMap<i64, i64>, now: i64) -> Vec<i64> {
    let rendered: HashSet<i64> = rows_in_runs(doc).iter().zip(ready).filter(|(_, ready)| **ready).flat_map(|((_, run), _)| run.tracks.iter().copied()).collect();
    let missing: HashMap<i64, bool> = known.iter().map(|row| (row.track_id, row.gone)).collect();
    let every = |id: &i64| match missing.get(id) {
        None => PLAYS_FOR,
        Some(false) => MISSING_FOR,
        Some(true) => GONE_FOR,
    };
    let due = |id: &i64| !rendered.contains(id) && asked.get(id).is_none_or(|&at| now - at >= every(id));
    // What is missing first: it is what the night waits on.
    let mut due: Vec<i64> = doc.tracks.iter().map(|row| row.id).filter(due).collect();
    due.sort_by_key(|id| !missing.contains_key(id));
    due
}

/// The offers for each hole, by set, track and the set's revision they were
/// weighed at, found by the loop: weighing and asking takes seconds.
type Found = HashMap<(i64, i64), (u64, Vec<Weighed>)>;

/// An offer, with the ways it was weighed by: a swap for it plays those.
#[derive(Clone, Debug)]
struct Weighed {
    offer: Offer,
    into: Option<MixWay>,
    out: Option<MixWay>,
}
static FOUND: LazyLock<Mutex<Found>> = LazyLock::new(Default::default);
/// Wakes the loop: someone waits for offers.
static WANTED: LazyLock<Notify> = LazyLock::new(Notify::new);

/// Look again now: a render just failed on a track.
pub fn wake() {
    WANTED.notify_one();
}

/// Look after the sets to come, for as long as the server runs.
pub fn start(state: AppState) {
    tokio::spawn(async move {
        // When each track was last asked of the providers.
        let mut asked: HashMap<i64, i64> = HashMap::new();
        loop {
            if let Err(err) = look(&state, &mut asked).await {
                eprintln!("the sets' tracks are not checked: {}", err.message());
            }
            tokio::select! {
                () = tokio::time::sleep(EVERY) => {}
                () = WANTED.notified() => {}
            }
        }
    });
}

async fn look(state: &AppState, asked: &mut HashMap<i64, i64>) -> Result<(), Failure> {
    let now = crate::likes::now();
    let mut sets = crate::set_renders::sets_by_user(state).await?;
    let starts_at = |doc: &SetDoc| doc.slot.as_ref().and_then(|slot| slot.starts_at());
    sets.sort_by_key(|(_, doc)| (starts_at(doc).unwrap_or(i64::MAX), -doc.opened_at));
    let docs: Vec<SetDoc> = sets.iter().map(|(_, doc)| doc.clone()).collect();
    state.hub.gone(move |conn| tidy(conn, &docs)).await?;
    let mut left = AT_ONCE;
    // What a render failed on, of any set, before the rest of the first.
    let suspects: HashSet<i64> = sets.iter().flat_map(|(_, doc)| crate::set_renders::failed_on(doc)).collect();
    sets.sort_by_key(|(_, doc)| !doc.tracks.iter().any(|row| suspects.contains(&row.id)));
    for (user, doc) in sets.into_iter().filter(|(_, doc)| crate::set_renders::is_to_come(doc, now)) {
        let starts_at = starts_at(&doc);
        let set = doc.id;
        let known: Vec<Row> = state.hub.gone(move |conn| rows(conn, set)).await?;
        let mut asks = to_ask(&doc, &crate::set_renders::ready_runs(state, &doc), &known, asked, now);
        asks.sort_by_key(|id| !suspects.contains(id));
        let mut lost = Vec::new();
        let mut any = false;
        // The suspects' sets are gone through first, and only for those.
        let sure = asks.iter().filter(|id| suspects.contains(id)).count();
        for track in asks.into_iter().take(if sure > 0 { sure } else { left }) {
            left = left.saturating_sub(1);
            asked.insert(track, now);
            match says(state.hub.playable(track).await, track) {
                Says::Plays => {
                    any = true;
                    state.hub.gone(move |conn| plays(conn, set, track)).await?;
                }
                Says::Missing => lost.push(track),
                Says::Nothing => {}
            }
            tokio::time::sleep(PACE).await;
        }
        // Nothing plays at all: it is the provider that is away.
        if !lost.is_empty() && !any && !something_plays(state, &doc, &lost).await {
            continue;
        }
        for track in lost {
            if state.hub.gone(move |conn| missing(conn, set, track, starts_at, now)).await? {
                eprintln!("set {set}: track {track} is gone, and is played around");
            }
        }
        settle(state, user, set, now).await?;
    }
    Ok(())
}

/// Whether some other track plays, of `doc` or that its person likes.
async fn something_plays(state: &AppState, doc: &SetDoc, lost: &[i64]) -> bool {
    let others = doc.tracks.iter().map(|row| row.id).filter(|id| !lost.contains(id));
    for track in others.take(3) {
        if says(state.hub.playable(track).await, track) == Says::Plays {
            return true;
        }
    }
    false
}

/// Do for each track gone of set `set` what needs nobody: the same song from
/// another release put in, the offers found, and the person told.
async fn settle(state: &AppState, user: i64, set: i64, now: i64) -> Result<(), Failure> {
    let open = |row: &Row| row.gone && row.swapped_to.is_none();
    for row in state.hub.gone(move |conn| rows(conn, set)).await?.into_iter().filter(open) {
        if !row.undone {
            if let Some(with) = same_song(state, user, set, row.track_id).await? {
                swap(state, user, set, row.track_id, with, true).await?;
                state.hub.gone(move |conn| Ok(diesel::update(set_gone::table.find((set, row.track_id))).set((set_gone::swapped_to.eq(with), set_gone::answered.eq(false))).execute(conn)?)).await?;
                continue;
            }
        }
        let Some(doc) = state.hub.set(user, set).await? else { return Ok(()) };
        let known = FOUND.lock().unwrap_or_else(|e| e.into_inner()).get(&(set, row.track_id)).is_some_and(|(at, _)| *at == doc.revision);
        if !known && !row.answered {
            let offers = offers(state, user, &doc, row.track_id).await?;
            FOUND.lock().unwrap_or_else(|e| e.into_inner()).insert((set, row.track_id), (doc.revision, offers));
        }
    }
    tell(state, user, set, now).await
}

/// How alike two releases sound to be one recording, for `same_recording`.
/// Under `dedupe`'s own, whose pairs are one track already and play from
/// whichever is there: this is for a remaster, or a longer silence.
const ALIKE: f32 = 0.98;

/// Whether two releases of a title are one recording, by how alike they
/// sound and how long each is: anything less is another song, which is not
/// put in without asking.
fn same_recording(alike: f32, seconds: f64, other: f64) -> bool {
    alike >= ALIKE && (seconds - other).abs() <= crate::dedupe::LENGTH_SLACK as f64
}

/// Another release of `track` that plays and can be mixed, not in the set.
async fn same_song(state: &AppState, user: i64, set: i64, track: i64) -> Result<Option<i64>, Failure> {
    let service = state.hub.mix().clone();
    let (Some(doc), None) = (state.hub.set(user, set).await?, service.not_ready()) else { return Ok(None) };
    let mix = service.mix().await?;
    let seconds = |id: i64| mix.track(id).map(|track| crate::mix::summary(track).seconds);
    let Some(length) = seconds(track) else { return Ok(None) };
    for (id, alike) in state.hub.space().releases(track) {
        let held = doc.tracks.iter().any(|row| row.id == id);
        if !held && seconds(id).is_some_and(|other| same_recording(alike, length, other)) && says(state.hub.playable(id).await, id) == Says::Plays {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// What goes in `track`'s place in `doc`, the best first: of the set's
/// styles, mixing ok or better with what plays on either side, and playing.
async fn offers(state: &AppState, user: i64, doc: &SetDoc, track: i64) -> Result<Vec<Weighed>, Failure> {
    let service = state.hub.mix().clone();
    let Some(at) = doc.tracks.iter().position(|row| row.id == track).filter(|_| service.not_ready().is_none()) else { return Ok(Vec::new()) };
    let stays = |row: &&stelly_core::sets::SetTrack| !doc.gone.contains(&row.id);
    let (from, to) = (doc.tracks[..at].iter().rfind(stays).map(|row| row.id), doc.tracks[at + 1..].iter().find(stays).map(|row| row.id));
    if from.is_none() && to.is_none() {
        return Ok(Vec::new());
    }
    let wanted = crate::routes::wanted_by_set(state, user, doc.id).await?;
    let mix = service.mix().await?;
    let mut except: HashSet<i64> = wanted.tracks.iter().copied().collect();
    except.extend(state.hub.refused(user).await?);
    // At the tempo the stretch it lands in plays at, as the set plans it.
    let tempo = from.and_then(|_| doc.run_first(at.saturating_sub(1))).and_then(|first| mix.track(first)).and_then(|track| track.bpm());
    let ask = crate::bridges::Ask { from, to, stretch: SET_STRETCH, tempo, limit: WEIGHED, except, ..Default::default() };
    let of = mix.clone();
    let found = tokio::task::spawn_blocking(move || crate::bridges::between(&of, service.scale(&of), &ask)).await.map_err(anyhow::Error::from)?;
    let ok = |way: &Option<MixWay>, side: Option<i64>| side.is_none() || way.as_ref().is_some_and(|way| way.score >= OK_FROM);
    let fits: Vec<_> = found.unwrap_or_default().into_iter().filter(|bridge| ok(&bridge.into, from) && ok(&bridge.out, to) && !wanted.sung.contains(&bridge.track_id)).collect();
    let ids: Vec<i64> = fits.iter().map(|bridge| bridge.track_id).collect();
    let metas = crate::routes::on_space(state, move |space| {
        let styles = space.styles()?;
        let mask = stelly_core::styles::mask(&wanted.styles);
        let of_the_set = |track: &TrackMeta| if mask == 0 { !crate::discover::karaoke(track) } else { crate::stations::plays(&styles, mask, track) };
        Some(space.tracks(&ids)?.into_iter().filter(of_the_set).collect::<Vec<_>>())
    })
    .await?;
    let mut offers: Vec<Weighed> = Vec::new();
    for bridge in fits {
        let Some(meta) = metas.iter().find(|meta| meta.track_id == bridge.track_id) else { continue };
        if offers.iter().any(|weighed| weighed.offer.track.artist_id == meta.artist_id) || says(state.hub.playable(bridge.track_id).await, bridge.track_id) != Says::Plays {
            continue;
        }
        let (from, until) = crate::discover_routes::part_of(state, &mix, bridge.track_id).await;
        let score = |way: &Option<MixWay>| way.as_ref().map(|way| way.score);
        let offer = Offer { track: meta.clone(), into: score(&bridge.into), out: score(&bridge.out), from, until };
        offers.push(Weighed { offer, into: bridge.into, out: bridge.out });
        if offers.len() == OFFERS {
            break;
        }
    }
    Ok(offers)
}

/// The edits that put `with` where `track` is in `doc`: its place in the
/// set, whose it is and whether it is locked, and its place aside.
/// `ways` are those it was weighed by, into it and out of it, in place of
/// what the server plans there.
fn edits(doc: &SetDoc, track: i64, with: i64, theirs: bool, ways: (Option<MixWay>, Option<MixWay>)) -> Vec<SetEdit> {
    let Some(at) = doc.tracks.iter().position(|row| row.id == track) else { return Vec::new() };
    let row = &doc.tracks[at];
    // By hand, it is the person's, as any they pick.
    let mine = row.mine || theirs;
    let mut edits = Vec::new();
    let aside = doc.crate_tracks.iter().find(|entry| entry.track == track);
    if let Some(entry) = aside {
        edits.extend([SetEdit::CrateAdd { track: with, anchor: entry.anchor }, SetEdit::CrateRemove { track }]);
    }
    edits.push(SetEdit::Place { track: with, at, stellys: !mine });
    edits.push(SetEdit::Remove { track });
    if !mine && !row.open {
        edits.push(SetEdit::Lock { track: with, open: false });
    }
    if let (Some(before), Some(way)) = (at.checked_sub(1).map(|before| doc.tracks[before].id), ways.0) {
        edits.push(SetEdit::Way { from: before, to: with, way: MixWay { to: with, ..way } });
    }
    if let (Some(after), Some(way)) = (doc.tracks.get(at + 1).map(|after| after.id), ways.1) {
        edits.push(SetEdit::Way { from: with, to: after, way: MixWay { to: after, ..way } });
    }
    edits
}

/// Put `with` in `track`'s place in one of `user`'s sets; `same` when it is
/// the same song, which changes nothing else of the row.
async fn swap(state: &AppState, user: i64, set: i64, track: i64, with: i64, same: bool) -> Result<(), Failure> {
    let doc = state.hub.set(user, set).await?.ok_or_else(|| Failure::not_found("no such set"))?;
    let mut revision = doc.revision;
    // Weighed against the tracks on either side: gone too, it is not those.
    let by = |id: Option<i64>| id.is_some_and(|id| !doc.gone.contains(&id));
    let at = doc.tracks.iter().position(|row| row.id == track).unwrap_or_default();
    let (before, after) = (by(at.checked_sub(1).map(|row| doc.tracks[row].id)), by(doc.tracks.get(at + 1).map(|row| row.id)));
    let weighed = FOUND.lock().unwrap_or_else(|e| e.into_inner()).get(&(set, track)).filter(|(at, _)| *at == doc.revision).and_then(|(_, offers)| offers.iter().find(|weighed| weighed.offer.track.track_id == with).cloned());
    let ways = weighed.map_or((None, None), |weighed| (weighed.into.filter(|_| before), weighed.out.filter(|_| after)));
    for edit in edits(&doc, track, with, !same, ways) {
        let planner = crate::routes::planning(state, true).await;
        let way = matches!(edit, SetEdit::Way { .. });
        match state.hub.edit_set(user, set, revision, edit, planner).await {
            Ok(crate::mixes::Saved::Done(doc)) => revision = doc.revision,
            Ok(crate::mixes::Saved::Stale(_)) => return Err(Failure::conflict("the set was edited meanwhile: try again")),
            // In already: the way the server planned there stays.
            Err(_) if way => {}
            Err(err) => return Err(Failure::from(err)),
        }
    }
    crate::routes::on_set_edited(state, user, set);
    Ok(())
}

/// What of `user`'s sets waits for an answer, the soonest set first.
pub async fn alerts(state: &AppState, user: i64) -> Result<Vec<SetAlert>, Failure> {
    let now = crate::likes::now();
    let mut alerts = Vec::new();
    for summary in state.hub.sets(user).await? {
        let id = summary.id;
        let mut open: Vec<Row> = state.hub.gone(move |conn| rows(conn, id)).await?.into_iter().filter(|row| row.gone && !row.answered).collect();
        if open.is_empty() {
            continue;
        }
        let Some(doc) = state.hub.set(user, id).await?.filter(|doc| crate::set_renders::is_to_come(doc, now)) else { continue };
        open.retain(|row| doc.tracks.iter().any(|track| track.id == row.swapped_to.unwrap_or(row.track_id)));
        let ids: Vec<i64> = open.iter().flat_map(|row| [Some(row.track_id), row.swapped_to]).flatten().collect();
        let metas = crate::routes::on_space(state, move |space| space.tracks(&ids)).await.unwrap_or_default();
        let named = |id: i64| metas.iter().find(|meta| meta.track_id == id).cloned().unwrap_or_else(|| TrackMeta { track_id: id, title: format!("Track {id}"), ..TrackMeta::default() });
        for row in open {
            let offers = match row.swapped_to {
                Some(_) => Some(Vec::new()),
                None => FOUND.lock().unwrap_or_else(|e| e.into_inner()).get(&(id, row.track_id)).filter(|(at, _)| *at == doc.revision).map(|(_, offers)| offers.iter().map(|weighed| weighed.offer.clone()).collect()),
            };
            if offers.is_none() {
                WANTED.notify_one();
            }
            alerts.push(SetAlert {
                set: id,
                name: doc.name.clone(),
                starts_at: doc.slot.as_ref().and_then(|slot| slot.starts_at()),
                track: named(row.track_id),
                swapped: row.swapped_to.map(named),
                offers,
            });
        }
    }
    alerts.sort_by_key(|alert| (alert.starts_at.unwrap_or(i64::MAX), alert.set));
    Ok(alerts)
}

/// What a person answers of a track gone.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Answer {
    /// `with` goes in its place.
    Swap { with: i64 },
    /// The hole stays, or the swap is seen.
    Leave,
    /// The track that was swapped goes back.
    Undo,
}

pub async fn answer(state: &AppState, user: i64, set: i64, track: i64, answer: Answer) -> Result<(), Failure> {
    // Theirs, before anything is kept of it.
    state.hub.set(user, set).await?.ok_or_else(|| Failure::not_found("no such set"))?;
    let row = state.hub.gone(move |conn| rows(conn, set)).await?.into_iter().find(|row| row.track_id == track).ok_or_else(|| Failure::not_found("that track is not missing"))?;
    match answer {
        // The row goes with the track, see `tidy`.
        Answer::Swap { with } => {
            swap(state, user, set, track, with, false).await?;
            state.hub.gone(move |conn| Ok(diesel::delete(set_gone::table.find((set, track))).execute(conn)?)).await?;
        }
        Answer::Leave => {
            state.hub.gone(move |conn| Ok(diesel::update(set_gone::table.find((set, track))).set(set_gone::answered.eq(true)).execute(conn)?)).await?;
        }
        Answer::Undo => {
            let with = row.swapped_to.ok_or_else(|| Failure::unprocessable("nothing was put in its place"))?;
            swap(state, user, set, with, track, true).await?;
            let back = (set_gone::swapped_to.eq(None::<i64>), set_gone::undone.eq(true), set_gone::answered.eq(false));
            state.hub.gone(move |conn| Ok(diesel::update(set_gone::table.find((set, track))).set(back).execute(conn)?)).await?;
            WANTED.notify_one();
        }
    }
    Ok(())
}

/// The hour, where the set plays, from which its day's message is sent.
const MORNING: i64 = 9 * 3_600;

/// Which message is due of a row told `told` already: 1 when it is found, 2
/// on the day of the set while it is open.
fn due(told: i64, starts_at: Option<i64>, offset: i64, now: i64) -> Option<i64> {
    if told & 1 == 0 {
        return Some(1);
    }
    let day = |at: i64| (at + offset).div_euclid(86_400);
    let start = starts_at.filter(|&start| start > now && told & 2 == 0)?;
    // Found on the day itself, once is enough.
    (day(now) == day(start) && (now + offset).rem_euclid(86_400) >= MORNING).then_some(2)
}

/// Send `user` what is not told yet of set `set`, when they want it sent.
async fn tell(state: &AppState, user: i64, set: i64, now: i64) -> Result<(), Failure> {
    let Some(url) = state.hub.gone(move |conn| notice_url(conn, user)).await? else { return Ok(()) };
    let known = state.hub.gone(move |conn| rows(conn, set)).await?;
    let Some(doc) = state.hub.set(user, set).await? else { return Ok(()) };
    let offset = doc.slot.as_ref().map_or(0, |slot| i64::from(slot.utc_offset) * 60);
    for alert in alerts(state, user).await?.into_iter().filter(|alert| alert.set == set) {
        let Some(row) = known.iter().find(|row| row.track_id == alert.track.track_id) else { continue };
        let Some(which) = due(row.told, alert.starts_at, offset, now) else { continue };
        let sent = reqwest::Client::new().post(&url).header("Title", "Stelly").timeout(Duration::from_secs(20)).body(alert.words()).send().await;
        match sent.and_then(reqwest::Response::error_for_status) {
            Ok(_) => {
                let (track, mut told) = (row.track_id, row.told | which);
                if alert.starts_at.is_some_and(|start| (start + offset).div_euclid(86_400) == (now + offset).div_euclid(86_400)) {
                    told |= 2;
                }
                state.hub.gone(move |conn| Ok(diesel::update(set_gone::table.find((set, track))).set(set_gone::told.eq(told)).execute(conn)?)).await?;
            }
            // The address may hold a secret: not in the log.
            Err(err) => eprintln!("a message about set {set} was not sent: {}", err.without_url()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::api::MixPlan;
    use stelly_core::sets::{CrateEntry, SetTrack};

    const NOW: i64 = 1_800_000_000;

    fn conn() -> SqliteConnection {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        ensure_schema(&mut conn).unwrap();
        conn
    }

    /// 1 to 5, a cut before 4.
    fn doc() -> SetDoc {
        SetDoc {
            id: 9,
            tracks: (1..=5).map(|id| SetTrack { id, ..SetTrack::default() }).collect(),
            plan: MixPlan { tracks: (1..=5).collect(), ways: [2, 3, 5].map(|to| MixWay { to, ..MixWay::default() }).to_vec(), ..MixPlan::default() },
            ..SetDoc::default()
        }
    }

    #[test]
    fn one_miss_is_not_gone_and_hours_of_it_is() {
        let mut conn = conn();
        assert!(!missing(&mut conn, 9, 3, None, NOW).unwrap());
        assert!(of(&mut conn, &doc()).is_empty());
        assert!(!missing(&mut conn, 9, 3, None, NOW + 3_600).unwrap());
        assert!(missing(&mut conn, 9, 3, None, NOW + MISSING).unwrap());
        assert!(!missing(&mut conn, 9, 3, None, NOW + 2 * MISSING).unwrap(), "said once");
        assert_eq!(of(&mut conn, &doc()), [3]);
        // With the set close, sooner; and playing again, forgotten.
        assert!(is_gone(NOW, Some(NOW + 3_600), NOW + MISSING_SOON) && !is_gone(NOW, Some(NOW + 3_600), NOW + 60));
        plays(&mut conn, 9, 3).unwrap();
        assert!(rows(&mut conn, 9).unwrap().is_empty());
    }

    #[test]
    fn what_is_missing_is_forgotten_with_its_set_or_its_track() {
        let mut conn = conn();
        for (set, track) in [(9, 3), (9, 77), (10, 3)] {
            missing(&mut conn, set, track, None, NOW).unwrap();
        }
        tidy(&mut conn, &[doc()]).unwrap();
        assert_eq!(rows(&mut conn, 9).unwrap().iter().map(|row| row.track_id).collect::<Vec<_>>(), [3]);
        assert!(rows(&mut conn, 10).unwrap().is_empty());
        // Swapped, it is there by what took its place.
        diesel::update(set_gone::table.find((9, 3))).set((set_gone::gone.eq(true), set_gone::swapped_to.eq(5))).execute(&mut conn).unwrap();
        plays(&mut conn, 9, 3).unwrap();
        tidy(&mut conn, &[doc()]).unwrap();
        assert_eq!(rows(&mut conn, 9).unwrap().len(), 1);
        assert!(of(&mut conn, &doc()).is_empty());
    }

    #[test]
    fn a_rendered_stretch_is_left_alone_and_what_is_missing_asked_first() {
        let asked = HashMap::from([(4, NOW - 1_000), (5, NOW - 2 * PLAYS_FOR)]);
        assert_eq!(to_ask(&doc(), &[false, false], &[], &asked, NOW), [1, 2, 3, 5]);
        assert_eq!(to_ask(&doc(), &[true, false], &[], &asked, NOW), [5]);
        let row = Row { set_id: 9, track_id: 4, first: NOW - 60, gone: false, swapped_to: None, answered: false, undone: false, told: 0 };
        assert_eq!(to_ask(&doc(), &[true, false], std::slice::from_ref(&row), &asked, NOW), [4, 5]);
        assert_eq!(to_ask(&doc(), &[true, false], &[Row { gone: true, ..row }], &asked, NOW), [5], "gone, seldom");
    }

    #[test]
    fn a_provider_says_missing_only_of_a_track() {
        let err = |words: &str| Err(anyhow::anyhow!(words.to_string()));
        assert_eq!(says(Ok("https://a".into()), 7), Says::Plays);
        assert_eq!(says(err("HTTP 404: track 7 is not streamable, likely delisted"), 7), Says::Missing);
        assert_eq!(says(err("no music provider that is answering has track 7"), 7), Says::Missing);
        assert_eq!(says(err("operation timed out"), 7), Says::Nothing);
    }

    #[test]
    fn a_swap_keeps_the_row_as_it_was() {
        let mut set = doc();
        set.tracks[2] = SetTrack { id: 3, open: false, ..SetTrack::default() };
        for edit in edits(&set.clone(), 3, 30, false, (None, None)) {
            set.apply(edit).unwrap();
        }
        assert_eq!(set.tracks.iter().map(|row| row.id).collect::<Vec<_>>(), [1, 2, 30, 4, 5]);
        assert!(!set.tracks[2].mine && !set.tracks[2].open);
        // Picked by hand, it is theirs; and one set aside at an hour stays so.
        let mut set = doc();
        set.crate_tracks = vec![CrateEntry { track: 3, anchor: Some(20) }];
        let way = |score| Some(MixWay { score, ..MixWay::default() });
        for edit in edits(&set.clone(), 3, 30, true, (way(0.6), way(0.7))) {
            set.apply(edit).unwrap();
        }
        assert!(set.tracks[2].id == 30 && set.tracks[2].mine);
        let score = |to: i64| set.plan.ways.iter().find(|way| way.to == to).map(|way| way.score);
        assert_eq!((score(30), score(4)), (Some(0.6), Some(0.7)), "mixed as it was weighed");
        assert_eq!(set.crate_tracks, [CrateEntry { track: 30, anchor: Some(20) }]);
        assert!(edits(&doc(), 99, 30, true, (None, None)).is_empty());
    }

    #[test]
    fn one_title_by_one_artist_is_not_one_recording() {
        assert!(same_recording(0.99, 240.0, 241.5));
        // "Mirage" and "Mirage", 7 minutes and 2; "Satisfaction" and its remix.
        assert!(!same_recording(0.99, 436.0, 124.0) && !same_recording(0.99, 355.0, 286.0));
        assert!(!same_recording(0.9, 240.0, 240.0));
    }

    #[test]
    fn it_is_told_when_found_and_on_the_morning() {
        // 20:00 on some day, where the set plays an hour ahead of UTC.
        let day = NOW - NOW.rem_euclid(86_400);
        let start = Some(day + 19 * 3_600);
        assert_eq!(due(0, start, 3_600, day - 2 * 86_400), Some(1));
        assert_eq!(due(1, start, 3_600, day - 2 * 86_400), None);
        assert_eq!(due(1, start, 3_600, day + 7 * 3_600), None, "eight in the morning");
        assert_eq!(due(1, start, 3_600, day + 8 * 3_600), Some(2));
        assert_eq!(due(3, start, 3_600, day + 9 * 3_600), None);
        assert_eq!(due(1, None, 3_600, day + 9 * 3_600), None, "a set with no day has no morning");
    }

    #[test]
    fn a_topic_is_one_persons() {
        let mut conn = conn();
        set_notice_url(&mut conn, 1, Some("https://ntfy.example/a")).unwrap();
        assert_eq!((notice_url(&mut conn, 1).unwrap().as_deref(), notice_url(&mut conn, 2).unwrap()), (Some("https://ntfy.example/a"), None));
        forget_user(&mut conn, 1).unwrap();
        assert_eq!(notice_url(&mut conn, 1).unwrap(), None);
    }
}
