//! What a person said of a track in Dig: heard, so not to be brought back
//! for a while, or not for them, so never picked for them again by anything
//! that picks: the walks over the space, endless queues and mixes, Auto and
//! the builds of their sets.
//!
//! A refused track stays where it is: in searches, on its album, and in a
//! queue or a set it is in already.

use std::collections::HashSet;

use anyhow::Result;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use stelly_core::api::DigAnswer;
use stelly_core::styles::Style;

// Created by `AuthStore::ensure_schema`, with the users it points at.
diesel::table! {
    dug (user_id, track_id) {
        user_id -> BigInt,
        track_id -> BigInt,
        never -> Bool,
        at -> BigInt,
    }
}

diesel::table! {
    tastes (user_id) {
        user_id -> BigInt,
        styles_json -> Text,
    }
}

diesel::table! {
    stations (id) {
        id -> BigInt,
        user_id -> BigInt,
        phrase -> Text,
    }
}

const TABLE: &str = "CREATE TABLE IF NOT EXISTS tastes (
    user_id     INTEGER PRIMARY KEY,
    -- The styles picked for a start, as a JSON array.
    styles_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dug (
    user_id  INTEGER NOT NULL,
    track_id INTEGER NOT NULL,
    -- Not for them, rather than only heard.
    never    BOOLEAN NOT NULL,
    -- Unix seconds.
    at       INTEGER NOT NULL,
    PRIMARY KEY (user_id, track_id)
);
-- The stations each made from words.
CREATE TABLE IF NOT EXISTS stations (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id INTEGER NOT NULL,
    phrase  TEXT NOT NULL,
    UNIQUE (user_id, phrase)
);";

pub fn ensure_schema(conn: &mut SqliteConnection) -> Result<()> {
    conn.batch_execute(TABLE)?;
    Ok(())
}

#[derive(QueryableByName)]
struct Id {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    id: i64,
}

/// The track `track` was merged into, or itself: a Dig opened before a merge
/// still holds the old one.
fn kept(conn: &mut SqliteConnection, track: i64) -> i64 {
    let found = diesel::sql_query("SELECT into_id AS id FROM track_merges WHERE from_id = ?").bind::<diesel::sql_types::BigInt, _>(track).get_result::<Id>(conn);
    found.map_or(track, |kept| kept.id)
}

/// The tracks merged into any of `tracks`, which a space from before still
/// holds.
pub fn merged_from(conn: &mut SqliteConnection, tracks: &[i64]) -> Vec<i64> {
    let from = |&track: &i64| diesel::sql_query("SELECT from_id AS id FROM track_merges WHERE into_id = ?").bind::<diesel::sql_types::BigInt, _>(track).load::<Id>(conn).unwrap_or_default();
    tracks.iter().flat_map(from).map(|from| from.id).collect()
}

/// Keep what `user` said of `track`. Heard again, one that is not for them
/// still is not: only taking it back changes that.
pub fn note(conn: &mut SqliteConnection, user: i64, track: i64, answer: DigAnswer, now: i64) -> Result<()> {
    let track = kept(conn, track);
    let never = answer == DigAnswer::Never;
    if !never && dug::table.find((user, track)).select(dug::never).first::<bool>(conn).optional()?.unwrap_or(false) {
        return Ok(());
    }
    diesel::replace_into(dug::table)
        .values((dug::user_id.eq(user), dug::track_id.eq(track), dug::never.eq(never), dug::at.eq(now)))
        .execute(conn)?;
    Ok(())
}

/// Take back what `user` said of `track`.
pub fn take_back(conn: &mut SqliteConnection, user: i64, track: i64) -> Result<()> {
    let track = kept(conn, track);
    diesel::delete(dug::table.find((user, track))).execute(conn)?;
    Ok(())
}

/// The tracks that are not for `user`, the last refused first.
pub fn refused(conn: &mut SqliteConnection, user: i64) -> Result<Vec<i64>> {
    Ok(dug::table.filter(dug::user_id.eq(user)).filter(dug::never.eq(true)).order(dug::at.desc()).select(dug::track_id).load(conn)?)
}

/// Every track `user` has answered since `since`, or refused ever.
pub fn answered(conn: &mut SqliteConnection, user: i64, since: i64) -> Result<HashSet<i64>> {
    let found = dug::table.filter(dug::user_id.eq(user)).filter(dug::at.ge(since).or(dug::never.eq(true))).select(dug::track_id);
    Ok(found.load(conn)?.into_iter().collect())
}

/// `from` is now `into`, the same recording: what was said of it goes along,
/// a refusal before anything else.
pub fn merged(conn: &mut SqliteConnection, from: i64, into: i64) -> Result<()> {
    let said: Vec<(i64, bool, i64)> = dug::table.filter(dug::track_id.eq(from)).select((dug::user_id, dug::never, dug::at)).load(conn)?;
    for (user, never, at) in said {
        // Of the same answer twice, the later.
        let had: Option<(bool, i64)> = dug::table.find((user, into)).select((dug::never, dug::at)).first(conn).optional()?;
        let at = had.filter(|(theirs, _)| *theirs == never).map_or(at, |(_, theirs)| theirs.max(at));
        note(conn, user, into, if never { DigAnswer::Never } else { DigAnswer::Heard }, at)?;
    }
    diesel::delete(dug::table.filter(dug::track_id.eq(from))).execute(conn)?;
    Ok(())
}

/// The styles `user` picked for a start.
pub fn styles(conn: &mut SqliteConnection, user: i64) -> Result<Vec<Style>> {
    let json: Option<String> = tastes::table.find(user).select(tastes::styles_json).first(conn).optional()?;
    Ok(json.and_then(|json| serde_json::from_str(&json).ok()).unwrap_or_default())
}

pub fn pick_styles(conn: &mut SqliteConnection, user: i64, styles: &[Style]) -> Result<()> {
    diesel::replace_into(tastes::table).values((tastes::user_id.eq(user), tastes::styles_json.eq(serde_json::to_string(styles)?))).execute(conn)?;
    Ok(())
}

/// Keep a station of `user`'s made from `phrase`, by its number; the one
/// there is when they made it before.
pub fn add_station(conn: &mut SqliteConnection, user: i64, phrase: &str) -> Result<i64> {
    diesel::insert_or_ignore_into(stations::table).values((stations::user_id.eq(user), stations::phrase.eq(phrase))).execute(conn)?;
    Ok(stations::table.filter(stations::user_id.eq(user)).filter(stations::phrase.eq(phrase)).select(stations::id).first(conn)?)
}

/// The stations `user` made, the last first.
pub fn stations_of(conn: &mut SqliteConnection, user: i64) -> Result<Vec<(i64, String)>> {
    Ok(stations::table.filter(stations::user_id.eq(user)).order(stations::id.desc()).select((stations::id, stations::phrase)).load(conn)?)
}

pub fn remove_station(conn: &mut SqliteConnection, user: i64, id: i64) -> Result<()> {
    diesel::delete(stations::table.find(id).filter(stations::user_id.eq(user))).execute(conn)?;
    Ok(())
}

pub fn forget(conn: &mut SqliteConnection, user: i64) -> Result<()> {
    diesel::delete(stations::table.filter(stations::user_id.eq(user))).execute(conn)?;
    diesel::delete(tastes::table.find(user)).execute(conn)?;
    diesel::delete(dug::table.filter(dug::user_id.eq(user))).execute(conn)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use DigAnswer::{Heard, Never};

    fn conn() -> SqliteConnection {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        ensure_schema(&mut conn).unwrap();
        conn
    }

    #[test]
    fn a_merged_track_is_answered_for_by_either_id() {
        let mut conn = conn();
        conn.batch_execute("CREATE TABLE track_merges (from_id INTEGER PRIMARY KEY, into_id INTEGER, similarity REAL, merged_at TEXT); INSERT INTO track_merges VALUES (7, 8, 1.0, '');").unwrap();
        note(&mut conn, 1, 7, Never, 100).unwrap();
        assert_eq!(refused(&mut conn, 1).unwrap(), [8]);
        assert_eq!(merged_from(&mut conn, &[8]), [7]);
        take_back(&mut conn, 1, 7).unwrap();
        assert!(refused(&mut conn, 1).unwrap().is_empty());
        note(&mut conn, 1, 9, Heard, 500).unwrap();
        note(&mut conn, 1, 6, Heard, 100).unwrap();
        merged(&mut conn, 6, 9).unwrap();
        assert_eq!(answered(&mut conn, 1, 400).unwrap(), HashSet::from([9]), "heard lately stays so");
    }

    #[test]
    fn what_is_not_for_someone_outlives_hearing_it_again() {
        let mut conn = conn();
        note(&mut conn, 1, 7, Never, 100).unwrap();
        note(&mut conn, 1, 7, Heard, 200).unwrap();
        note(&mut conn, 1, 8, Heard, 100).unwrap();
        note(&mut conn, 2, 9, Never, 100).unwrap();
        assert_eq!(refused(&mut conn, 1).unwrap(), [7]);
        assert_eq!(answered(&mut conn, 1, 0).unwrap(), HashSet::from([7, 8]));
        assert_eq!(answered(&mut conn, 1, 150).unwrap(), HashSet::from([7]), "heard long ago, it may come back; refused, never");
        take_back(&mut conn, 1, 7).unwrap();
        assert!(refused(&mut conn, 1).unwrap().is_empty());
        pick_styles(&mut conn, 2, &[Style::Techno, Style::Trance]).unwrap();
        assert_eq!((styles(&mut conn, 2).unwrap(), styles(&mut conn, 1).unwrap()), (vec![Style::Techno, Style::Trance], vec![]));
        let jazz = add_station(&mut conn, 2, "rainy jazz").unwrap();
        let loud = add_station(&mut conn, 2, "loud").unwrap();
        assert_eq!(add_station(&mut conn, 2, "rainy jazz").unwrap(), jazz);
        assert_eq!(stations_of(&mut conn, 2).unwrap(), [(loud, "loud".to_string()), (jazz, "rainy jazz".to_string())]);
        remove_station(&mut conn, 1, loud).unwrap();
        assert_eq!(stations_of(&mut conn, 2).unwrap().len(), 2, "not theirs to remove");
        remove_station(&mut conn, 2, loud).unwrap();
        assert_eq!(stations_of(&mut conn, 2).unwrap().len(), 1);
        forget(&mut conn, 2).unwrap();
        assert!(stations_of(&mut conn, 2).unwrap().is_empty());
        assert!(styles(&mut conn, 2).unwrap().is_empty());
        assert!(refused(&mut conn, 2).unwrap().is_empty());
    }

    #[test]
    fn a_merged_track_keeps_what_was_said_of_it() {
        let mut conn = conn();
        note(&mut conn, 1, 7, Never, 100).unwrap();
        note(&mut conn, 1, 8, Heard, 200).unwrap();
        note(&mut conn, 2, 7, Heard, 100).unwrap();
        merged(&mut conn, 7, 8).unwrap();
        assert_eq!(refused(&mut conn, 1).unwrap(), [8]);
        assert_eq!(answered(&mut conn, 2, 0).unwrap(), HashSet::from([8]));
    }
}
