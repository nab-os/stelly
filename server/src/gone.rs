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
use stelly_core::api::{MixWay, Offer, SetAlert, TrackMeta, SET_STRETCH};
use stelly_core::mixing::OK_FROM;
use stelly_core::sets::{rows_in_runs, SetDoc, SetEdit};
use tokio::sync::Notify;

use crate::provider::Plays;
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
/// How many tracks are offered in its place, how many are weighed, and how
/// many of those are asked whether they play.
const OFFERS: usize = 3;
const WEIGHED: usize = 200;
const TRIED: usize = 12;
/// How long offers stand, and how soon after others they are looked for
/// again when the set is edited, seconds.
const STAND: i64 = 12 * 3_600;
const AFTER_EDIT: i64 = 60;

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
    // In another set, it has been missing for as long here.
    let first: Option<i64> = set_gone::table.filter(set_gone::track_id.eq(track)).select(diesel::dsl::min(set_gone::first)).first(conn)?;
    let first = first.unwrap_or(now);
    diesel::insert_or_ignore_into(set_gone::table).values((set_gone::set_id.eq(set), set_gone::track_id.eq(track), set_gone::first.eq(first))).execute(conn)?;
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

/// `track` plays: forgotten in every set, unless it was swapped, which stays
/// said.
fn plays(conn: &mut SqliteConnection, track: i64) -> Result<()> {
    diesel::delete(set_gone::table.filter(set_gone::track_id.eq(track)).filter(set_gone::swapped_to.is_null())).execute(conn)?;
    Ok(())
}

/// Forget what is missing of sets deleted, and of tracks no longer in one. One
/// that is gone is kept: an Undo can bring it back.
fn tidy(conn: &mut SqliteConnection, sets: &[SetDoc]) -> Result<()> {
    let known: Vec<Row> = set_gone::table.select(Row::as_select()).load(conn)?;
    for row in known {
        let doc = sets.iter().find(|doc| doc.id == row.set_id);
        let held = |id: i64| doc.is_some_and(|doc| doc.tracks.iter().any(|track| track.id == id));
        let may_return = doc.is_some() && row.gone && row.swapped_to.is_none();
        if !may_return && !held(row.swapped_to.unwrap_or(row.track_id)) {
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

/// What was last said of a track, and when.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Said {
    at: i64,
    plays: Plays,
}

/// What is due of `doc` at `now`: the tracks to ask of the providers, and
/// those missing already by what was said lately, for another set maybe.
/// Only of its stretches not rendered, `ready` telling which are. A track a
/// render failed on, among `suspects`, is asked again whatever was said.
fn to_ask(doc: &SetDoc, ready: &[bool], known: &[Row], suspects: &HashSet<i64>, said: &HashMap<i64, Said>, now: i64) -> (Vec<i64>, Vec<i64>) {
    let rendered: HashSet<i64> = rows_in_runs(doc).iter().zip(ready).filter(|(_, ready)| **ready).flat_map(|((_, run), _)| run.tracks.iter().copied()).collect();
    let (mut ask, mut lost) = (Vec::new(), Vec::new());
    for id in doc.tracks.iter().map(|row| row.id).filter(|id| !rendered.contains(id)) {
        let row = known.iter().find(|row| row.track_id == id);
        let last = said.get(&id);
        let every = match row {
            Some(row) if row.gone => GONE_FOR,
            Some(_) => MISSING_FOR,
            None if suspects.contains(&id) || last.is_some_and(|last| last.plays != Plays::Yes) => MISSING_FOR,
            None => PLAYS_FOR,
        };
        match last {
            Some(last) if now - last.at < every => {
                if last.plays == Plays::No {
                    lost.push(id);
                }
            }
            _ => ask.push(id),
        }
    }
    // What the night waits on first.
    ask.sort_by_key(|id| !(suspects.contains(id) || known.iter().any(|row| row.track_id == *id)));
    (ask, lost)
}

/// The offers for each hole, by set and track, found by the loop: weighing
/// and asking takes seconds.
type Found = HashMap<(i64, i64), Offers>;
static FOUND: LazyLock<Mutex<Found>> = LazyLock::new(Default::default);

/// The offers for one hole, for the set at `revision`, found at `at`.
#[derive(Clone, Debug)]
struct Offers {
    revision: u64,
    at: i64,
    offers: Vec<Weighed>,
}

impl Offers {
    /// Whether they are to be looked for again, for the set at `revision`.
    fn is_due(&self, revision: u64, now: i64) -> bool {
        let since = now - self.at;
        since >= STAND || (self.revision != revision && since >= AFTER_EDIT)
    }
}

/// An offer, with the ways it was weighed by: a swap for it plays those.
#[derive(Clone, Debug)]
struct Weighed {
    offer: Offer,
    into: Option<MixWay>,
    out: Option<MixWay>,
}

fn found() -> std::sync::MutexGuard<'static, Found> {
    FOUND.lock().unwrap_or_else(|e| e.into_inner())
}

/// Wakes the loop: someone waits for offers.
static WANTED: LazyLock<Notify> = LazyLock::new(Notify::new);

/// Look again now: a render just failed on a track.
pub fn wake() {
    WANTED.notify_one();
}

/// What the loop remembers from one look to the next.
#[derive(Default)]
struct Looker {
    said: HashMap<i64, Said>,
    /// When the same song was last looked for, by set and track.
    tried: HashMap<(i64, i64), i64>,
}

/// Look after the sets to come, for as long as the server runs.
pub fn start(state: AppState) {
    tokio::spawn(async move {
        let mut looker = Looker::default();
        loop {
            if let Err(err) = looker.look(&state).await {
                eprintln!("the sets' tracks are not checked: {}", err.message());
            }
            tokio::select! {
                () = tokio::time::sleep(EVERY) => {}
                () = WANTED.notified() => {}
            }
        }
    });
}

impl Looker {
    async fn look(&mut self, state: &AppState) -> Result<(), Failure> {
        let now = crate::likes::now();
        let mut sets = crate::set_renders::sets_by_user(state).await?;
        let docs: Vec<SetDoc> = sets.iter().map(|(_, doc)| doc.clone()).collect();
        self.said.retain(|id, _| docs.iter().any(|doc| doc.tracks.iter().any(|row| row.id == *id)));
        found().retain(|(set, _), _| docs.iter().any(|doc| doc.id == *set));
        state.hub.gone(move |conn| tidy(conn, &docs)).await?;
        // What a render failed on, of any set, before the rest of the first;
        // then the soonest.
        let suspects: HashSet<i64> = sets.iter().flat_map(|(_, doc)| crate::set_renders::failed_on(doc)).collect();
        sets.sort_by_key(|(_, doc)| (!doc.tracks.iter().any(|row| suspects.contains(&row.id)), starts_at(doc).unwrap_or(i64::MAX), -doc.opened_at));
        let mut left = AT_ONCE;
        for (user, doc) in sets.into_iter().filter(|(_, doc)| crate::set_renders::is_to_come(doc, now)) {
            // One that fails keeps none of the others from being looked at.
            if let Err(err) = self.look_at(state, &doc, &suspects, &mut left, now).await {
                eprintln!("set {}'s tracks are not checked: {}", doc.id, err.message());
            }
            if let Err(err) = self.settle(state, user, doc.id, now).await {
                eprintln!("what is gone from set {} is not settled: {}", doc.id, err.message());
            }
            if let Err(err) = tell(state, user, doc.id, now).await {
                eprintln!("what is gone from set {} is not told: {}", doc.id, err.message());
            }
        }
        Ok(())
    }

    /// Ask what is due of `doc`, at most `left` of it, and keep what is gone.
    async fn look_at(&mut self, state: &AppState, doc: &SetDoc, suspects: &HashSet<i64>, left: &mut usize, now: i64) -> Result<(), Failure> {
        let set = doc.id;
        let known: Vec<Row> = state.hub.gone(move |conn| rows(conn, set)).await?;
        let (ask, mut lost) = to_ask(doc, &crate::set_renders::ready_runs(state, doc), &known, suspects, &self.said, now);
        let (mut any, mut missed) = (false, Vec::new());
        // A set looked at for its suspects is gone through for those alone.
        let sure = ask.iter().filter(|id| suspects.contains(id)).count();
        for track in ask.into_iter().take(if sure > 0 { sure } else { *left }) {
            *left = left.saturating_sub(1);
            let plays = state.hub.plays(track).await;
            self.said.insert(track, Said { at: now, plays });
            match plays {
                Plays::Yes => {
                    any = true;
                    state.hub.gone(move |conn| self::plays(conn, track)).await?;
                }
                Plays::No => missed.push(track),
                Plays::Unsure => {}
            }
            tokio::time::sleep(PACE).await;
        }
        // Nothing plays at all: an account lapsed, say, and not the tracks.
        if !missed.is_empty() && !any && !something_plays(state, doc, &missed).await {
            for track in missed.drain(..) {
                self.said.insert(track, Said { at: now, plays: Plays::Unsure });
            }
        }
        lost.append(&mut missed);
        let starts = starts_at(doc);
        for track in lost {
            if state.hub.gone(move |conn| missing(conn, set, track, starts, now)).await? {
                eprintln!("set {set}: track {track} is gone, and is played around");
            }
        }
        Ok(())
    }

    /// Do for each track gone of set `set` what needs nobody: the same song
    /// from another release put in, and the offers found.
    async fn settle(&mut self, state: &AppState, user: i64, set: i64, now: i64) -> Result<(), Failure> {
        let Some(doc) = state.hub.set(user, set).await? else { return Ok(()) };
        for row in state.hub.gone(move |conn| rows(conn, set)).await?.into_iter().filter(|row| doc.gone.contains(&row.track_id)) {
            let track = row.track_id;
            let tried = self.tried.get(&(set, track)).is_some_and(|&at| now - at < GONE_FOR);
            if !row.undone && !tried && state.hub.mix().not_ready().is_none() {
                self.tried.insert((set, track), now);
                if let Some(with) = same_song(state, user, set, track).await? {
                    if swap(state, user, set, track, with, By::Stelly).await? {
                        continue;
                    }
                }
            }
            let Some(doc) = state.hub.set(user, set).await? else { return Ok(()) };
            let due = found().get(&(set, track)).is_none_or(|offers| offers.is_due(doc.revision, now));
            if due && !row.answered {
                if let Some(offers) = offers(state, user, &doc, track).await? {
                    found().insert((set, track), Offers { revision: doc.revision, at: now, offers });
                }
            }
        }
        Ok(())
    }
}

fn starts_at(doc: &SetDoc) -> Option<i64> {
    doc.slot.as_ref().and_then(|slot| slot.starts_at())
}

/// Whether some other track plays, of `doc` or that its person likes.
async fn something_plays(state: &AppState, doc: &SetDoc, lost: &[i64]) -> bool {
    let others = doc.tracks.iter().map(|row| row.id).filter(|id| !lost.contains(id));
    for track in others.take(3) {
        if state.hub.plays(track).await == Plays::Yes {
            return true;
        }
    }
    false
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
        if held || !seconds(id).is_some_and(|other| same_recording(alike, length, other)) {
            continue;
        }
        if state.hub.plays(id).await == Plays::Yes {
            return Ok(Some(id));
        }
        tokio::time::sleep(PACE).await;
    }
    Ok(None)
}

/// What goes in `track`'s place in `doc`, the best first: of the set's
/// styles, mixing ok or better with what plays on either side, and playing.
/// None when it can't be said yet, the library still being read.
async fn offers(state: &AppState, user: i64, doc: &SetDoc, track: i64) -> Result<Option<Vec<Weighed>>, Failure> {
    let service = state.hub.mix().clone();
    let Some(at) = doc.tracks.iter().position(|row| row.id == track).filter(|_| service.not_ready().is_none()) else { return Ok(None) };
    let stays = |row: &&stelly_core::sets::SetTrack| !doc.gone.contains(&row.id);
    let (from, to) = (doc.tracks[..at].iter().rfind(stays).map(|row| row.id), doc.tracks[at + 1..].iter().find(stays).map(|row| row.id));
    if from.is_none() && to.is_none() {
        return Ok(Some(Vec::new()));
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
    let mut left = TRIED;
    for bridge in fits {
        let Some(meta) = metas.iter().find(|meta| meta.track_id == bridge.track_id) else { continue };
        if offers.iter().any(|weighed| weighed.offer.track.artist_id == meta.artist_id) {
            continue;
        }
        if left == 0 {
            break;
        }
        left -= 1;
        let plays = state.hub.plays(bridge.track_id).await;
        tokio::time::sleep(PACE).await;
        if plays != Plays::Yes {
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
    Ok(Some(offers))
}

/// Who puts a track in the place of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    /// Stelly, the same song: said, and with a way back.
    Stelly,
    /// The person, one offered.
    Them,
    /// The person, the old one again.
    Undo,
}

/// Put `with` in `track`'s place in one of `user`'s sets, and keep whose
/// doing it is, in one step: never half of it. Whether it went in: not when
/// the set was edited meanwhile, or can't take it.
async fn swap(state: &AppState, user: i64, set: i64, track: i64, with: i64, by: By) -> Result<bool, Failure> {
    let doc = state.hub.set(user, set).await?.ok_or_else(|| Failure::not_found("no such set"))?;
    let revision = doc.revision;
    let at = doc.tracks.iter().position(|row| row.id == track).unwrap_or_default();
    // Weighed against the tracks on either side: with one of those gone
    // too, it was against others.
    let stays = |row: Option<usize>| row.and_then(|row| doc.tracks.get(row)).is_some_and(|row| !doc.gone.contains(&row.id));
    let weighed = found().get(&(set, track)).filter(|offers| offers.revision == revision).and_then(|offers| offers.offers.iter().find(|weighed| weighed.offer.track.track_id == with).cloned());
    let ways = weighed.map_or((None, None), |weighed| (weighed.into.filter(|_| stays(at.checked_sub(1))), weighed.out.filter(|_| stays(Some(at + 1)))));
    let service = state.hub.mix().clone();
    let seconds = match service.not_ready() {
        None => service.mix().await?.track(with).map(|track| crate::mix::summary(track).seconds),
        Some(_) => None,
    };
    let Some(replaced) = doc.replaced(track, with, by == By::Them, ways, seconds) else { return Ok(false) };
    let planner = crate::routes::planning(state, true).await;
    let done = state
        .hub
        .gone(move |conn| {
            let edit = SetEdit::Replace { doc: Box::new(replaced), whole: true };
            if !matches!(crate::mixes::edit_set(conn, user, set, revision, edit, planner.as_ref())?, crate::mixes::Saved::Done(_)) {
                return Ok(false);
            }
            match by {
                By::Stelly => diesel::update(set_gone::table.find((set, track))).set((set_gone::swapped_to.eq(with), set_gone::answered.eq(false))).execute(conn)?,
                By::Them => 0,
                // The other way round: `with` is the one that was gone.
                By::Undo => diesel::update(set_gone::table.find((set, with))).set((set_gone::swapped_to.eq(None::<i64>), set_gone::undone.eq(true), set_gone::answered.eq(false))).execute(conn)?,
            };
            Ok(true)
        })
        .await?;
    if done {
        crate::routes::on_set_edited(state, user, set);
    }
    Ok(done)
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
                None => found().get(&(id, row.track_id)).filter(|offers| offers.revision == doc.revision).map(|offers| offers.offers.iter().map(|weighed| weighed.offer.clone()).collect()),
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
    let went_in = match answer {
        Answer::Swap { with } => {
            // Found hours ago, it may be gone too, or refused since.
            if state.hub.plays(with).await == Plays::No || state.hub.refused(user).await?.contains(&with) {
                found().remove(&(set, track));
                WANTED.notify_one();
                return Err(Failure::conflict("that one can't be played any more: looking for others"));
            }
            swap(state, user, set, track, with, By::Them).await?
        }
        Answer::Leave => {
            state.hub.gone(move |conn| Ok(diesel::update(set_gone::table.find((set, track))).set(set_gone::answered.eq(true)).execute(conn)?)).await?;
            true
        }
        Answer::Undo => {
            let with = row.swapped_to.ok_or_else(|| Failure::unprocessable("nothing was put in its place"))?;
            let done = swap(state, user, set, with, track, By::Undo).await?;
            WANTED.notify_one();
            done
        }
    };
    if !went_in {
        return Err(Failure::conflict("the set was edited meanwhile: try again"));
    }
    Ok(())
}

/// The hour, where the set plays, its second message is sent from: of the
/// morning before it starts, the same day's for most.
const MORNING: i64 = 9 * 3_600;

/// Which message is due of a row told `told` already: 1 when it is found, 2
/// from the last morning before the set, while it is open. Found after that,
/// one says both.
fn due(told: i64, starts_at: Option<i64>, offset: i64, now: i64) -> i64 {
    let morning = |start: i64| (start + offset - MORNING).div_euclid(86_400) * 86_400 + MORNING - offset;
    let last = starts_at.is_some_and(|start| now < start && now >= morning(start));
    (1 | if last { 2 } else { 0 }) & !told
}

/// Send `user` what is not told yet of set `set`, when they want it sent.
async fn tell(state: &AppState, user: i64, set: i64, now: i64) -> Result<(), Failure> {
    let Some(url) = state.hub.gone(move |conn| notice_url(conn, user)).await? else { return Ok(()) };
    let known = state.hub.gone(move |conn| rows(conn, set)).await?;
    let Some(doc) = state.hub.set(user, set).await? else { return Ok(()) };
    let offset = doc.slot.as_ref().map_or(0, |slot| i64::from(slot.utc_offset) * 60);
    for alert in alerts(state, user).await?.into_iter().filter(|alert| alert.set == set) {
        let Some(row) = known.iter().find(|row| row.track_id == alert.track.track_id) else { continue };
        let which = due(row.told, alert.starts_at, offset, now);
        // Not before it can say what fits.
        if which == 0 || alert.offers.is_none() {
            continue;
        }
        let sent = reqwest::Client::new().post(&url).header("Title", "Stelly").timeout(Duration::from_secs(20)).body(alert.words()).send().await;
        match sent.and_then(reqwest::Response::error_for_status) {
            Ok(_) => {
                let (track, told) = (row.track_id, row.told | which);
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
    use stelly_core::sets::SetTrack;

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
        plays(&mut conn, 3).unwrap();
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
        plays(&mut conn, 3).unwrap();
        tidy(&mut conn, &[doc()]).unwrap();
        assert_eq!(rows(&mut conn, 9).unwrap().len(), 1);
        assert!(of(&mut conn, &doc()).is_empty());
    }

    fn said(at: i64, plays: Plays) -> Said {
        Said { at, plays }
    }

    fn row(track_id: i64, gone: bool) -> Row {
        Row { set_id: 9, track_id, first: NOW - 60, gone, swapped_to: None, answered: false, undone: false, told: 0 }
    }

    #[test]
    fn a_rendered_stretch_is_left_alone_and_what_is_missing_asked_first() {
        let last = HashMap::from([(4, said(NOW - 1_000, Plays::Yes)), (5, said(NOW - 2 * PLAYS_FOR, Plays::Yes))]);
        let ask = |ready: &[bool], known: &[Row], suspects: &[i64]| to_ask(&doc(), ready, known, &suspects.iter().copied().collect(), &last, NOW).0;
        assert_eq!(ask(&[false, false], &[], &[]), [1, 2, 3, 5]);
        assert_eq!(ask(&[true, false], &[], &[]), [5]);
        assert_eq!(ask(&[true, false], &[row(4, false)], &[]), [4, 5]);
        assert_eq!(ask(&[true, false], &[row(4, true)], &[]), [5], "gone, seldom");
        assert_eq!(ask(&[false, false], &[], &[4]), [4, 1, 2, 3, 5], "a render failed on it, whatever it did this morning");
    }

    #[test]
    fn what_is_missing_from_one_set_is_from_every_set_that_has_it() {
        let last = HashMap::from([(3, said(NOW - 60, Plays::No)), (2, said(NOW - 60, Plays::Unsure))]);
        let (ask, lost) = to_ask(&doc(), &[false, true], &[], &HashSet::new(), &last, NOW);
        assert_eq!((ask, lost), (vec![1], vec![3]), "known by another set's asking");
        // And for as long as there.
        let mut conn = conn();
        missing(&mut conn, 9, 3, None, NOW).unwrap();
        assert!(missing(&mut conn, 10, 3, None, NOW + MISSING).unwrap());
    }

    #[test]
    fn offers_are_looked_for_again_after_an_edit_or_half_a_day() {
        let offers = Offers { revision: 4, at: NOW, offers: vec![] };
        assert!(!offers.is_due(4, NOW + 3_600) && offers.is_due(4, NOW + STAND));
        assert!(!offers.is_due(5, NOW + 10) && offers.is_due(5, NOW + AFTER_EDIT));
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
        assert_eq!(due(0, start, 3_600, day - 2 * 86_400), 1);
        assert_eq!(due(1, start, 3_600, day - 2 * 86_400), 0);
        assert_eq!(due(1, start, 3_600, day + 7 * 3_600), 0, "eight in the morning");
        assert_eq!(due(1, start, 3_600, day + 8 * 3_600), 2);
        assert_eq!(due(0, start, 3_600, day + 9 * 3_600), 3, "one message says both");
        assert_eq!(due(3, start, 3_600, day + 9 * 3_600), 0);
        assert_eq!(due(1, start, 3_600, day + 20 * 3_600), 0, "started");
        assert_eq!(due(1, None, 3_600, day + 9 * 3_600), 0, "a set with no day has no morning");
        // At one in the night, the morning before it.
        let late = Some(day + 86_400);
        assert_eq!((due(1, late, 3_600, day + 7 * 3_600), due(1, late, 3_600, day + 8 * 3_600)), (0, 2));
    }

    /// Over HTTP: what is gone is its person's to see and to answer, and a
    /// swap put back is not done again.
    #[tokio::test(flavor = "multi_thread")]
    async fn alerts_and_answers_are_one_persons() {
        use stelly_core::api::Scope;
        let root = std::env::temp_dir().join(format!("stelly-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::pipeline::Paths { model_dir: root.join("no-models"), ..crate::pipeline::Paths::under(&root) };
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let auth = crate::auth::AuthStore::new(&paths.db_path).unwrap();
        let (sam, lou) = (auth.user_for_pairing(None).unwrap(), auth.add_user("lou").unwrap());
        let tokens = [&sam, &lou].map(|user| auth.issue("phone", Scope::Play, user).unwrap().token);
        let (listens, _heard) = tokio::sync::mpsc::unbounded_channel();
        let hub = std::sync::Arc::new(crate::hub::Hub::new(paths));
        let state = AppState { hub: hub.clone(), auth: std::sync::Arc::new(auth), playback: std::sync::Arc::new(crate::playback::Sessions::recording(listens)), drafts: std::sync::Arc::default() };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let served = state.clone();
        tokio::spawn(async move { axum::serve(listener, crate::routes::router(served)).await });
        let client = reqwest::Client::new();

        let set = hub.new_set(sam.id, stelly_core::api::NewSet { name: "Friday".into(), ..Default::default() }).await.unwrap().id;
        for (revision, track) in [(0, 1), (1, 2), (2, 3)] {
            hub.edit_set(sam.id, set, revision, SetEdit::Place { track, at: revision as usize, stellys: false }, Box::new(crate::mixes::NoPlanning)).await.unwrap();
        }
        hub.set_opened(sam.id, set).await.unwrap();
        hub.gone(move |conn| missing(conn, set, 2, None, 0).and_then(|_| missing(conn, set, 2, None, MISSING))).await.unwrap();
        assert_eq!(hub.set(sam.id, set).await.unwrap().unwrap().gone, [2]);

        let alerts = async |token: &str| client.get(format!("{base}/api/sets/alerts")).bearer_auth(token).send().await.unwrap().json::<Vec<SetAlert>>().await.unwrap();
        let answer = async |token: &str, body: serde_json::Value| client.post(format!("{base}/api/sets/{set}/gone/2")).bearer_auth(token).json(&body).send().await.unwrap().status().as_u16();
        let theirs = alerts(&tokens[0]).await;
        assert_eq!((theirs.len(), theirs[0].track.track_id, theirs[0].offers.is_none()), (1, 2, true));
        assert!(alerts(&tokens[1]).await.is_empty());
        assert_eq!(answer(&tokens[1], serde_json::json!({ "do": "leave" })).await, 404);

        // The same song put in, in one step, then the old one back.
        assert!(swap(&state, sam.id, set, 2, 20, By::Stelly).await.is_ok_and(|done| done));
        let ids = async || hub.set(sam.id, set).await.unwrap().unwrap().tracks.iter().map(|row| row.id).collect::<Vec<_>>();
        assert_eq!(ids().await, [1, 20, 3]);
        assert_eq!(alerts(&tokens[0]).await[0].swapped.as_ref().map(|track| track.track_id), Some(20));
        assert_eq!(answer(&tokens[0], serde_json::json!({ "do": "undo" })).await, 200);
        assert_eq!(ids().await, [1, 2, 3]);
        let row = hub.gone(move |conn| rows(conn, set)).await.unwrap().remove(0);
        assert!(row.undone && row.gone && row.swapped_to.is_none());
        assert_eq!(answer(&tokens[0], serde_json::json!({ "do": "leave" })).await, 200);
        assert!(alerts(&tokens[0]).await.is_empty());
        // Another put in by them, and undone on the set's page: still gone.
        assert!(swap(&state, sam.id, set, 2, 20, By::Them).await.is_ok_and(|done| done));
        let gone = async || {
            let doc = hub.set(sam.id, set).await.unwrap().unwrap();
            hub.gone(move |conn| tidy(conn, std::slice::from_ref(&doc)).map(|()| of(conn, &doc))).await.unwrap()
        };
        assert!(gone().await.is_empty());
        let doc = hub.set(sam.id, set).await.unwrap().unwrap();
        let old = doc.replaced(20, 2, false, (None, None), None).unwrap();
        hub.edit_set(sam.id, set, doc.revision, SetEdit::Replace { doc: Box::new(old), whole: true }, Box::new(crate::mixes::NoPlanning)).await.unwrap();
        assert_eq!(gone().await, [2]);
        // Edited since it was read, it goes in not at all.
        assert!(swap(&state, sam.id, set, 99, 20, By::Stelly).await.is_ok_and(|done| !done));
        let _ = std::fs::remove_dir_all(&root);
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
