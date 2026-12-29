//! What a person kept for a set to come: a track that caught their ear while
//! none was open. It leaves as it is put in one.

use anyhow::Result;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use stelly_core::api::Kept;

// Created by `AuthStore::ensure_schema`, with the users it points at.
diesel::table! {
    kept (user_id, track_id) {
        user_id -> BigInt,
        track_id -> BigInt,
        at -> BigInt,
        origin -> Text,
        track_json -> Text,
    }
}

const TABLE: &str = "CREATE TABLE IF NOT EXISTS kept (
    user_id    INTEGER NOT NULL,
    track_id   INTEGER NOT NULL,
    -- Unix seconds.
    at         INTEGER NOT NULL,
    -- What played as it was kept, by name.
    origin     TEXT NOT NULL,
    -- The track as it was shown: the space may not hold it.
    track_json TEXT NOT NULL,
    PRIMARY KEY (user_id, track_id)
);";

pub fn ensure_schema(conn: &mut SqliteConnection) -> Result<()> {
    conn.batch_execute(TABLE)?;
    Ok(())
}

/// What `user` kept, the last first.
pub fn list(conn: &mut SqliteConnection, user: i64) -> Result<Vec<Kept>> {
    let rows: Vec<(i64, String, String)> =
        kept::table.filter(kept::user_id.eq(user)).order((kept::at.desc(), kept::track_id)).select((kept::at, kept::origin, kept::track_json)).load(conn)?;
    Ok(rows.into_iter().filter_map(|(at, from, track)| Some(Kept { track: serde_json::from_str(&track).ok()?, at, from })).collect())
}

/// Keep `new` for `user`. Kept already, it stays as it was.
pub fn keep(conn: &mut SqliteConnection, user: i64, new: &Kept) -> Result<()> {
    let track = serde_json::to_string(&new.track)?;
    let row = (kept::user_id.eq(user), kept::track_id.eq(new.track.id), kept::at.eq(new.at), kept::origin.eq(&new.from), kept::track_json.eq(track));
    diesel::insert_or_ignore_into(kept::table).values(row).execute(conn)?;
    Ok(())
}

pub fn drop(conn: &mut SqliteConnection, user: i64, track: i64) -> Result<()> {
    diesel::delete(kept::table.find((user, track))).execute(conn)?;
    Ok(())
}

/// `from` is now `into`, the same recording: whoever kept it kept that.
pub fn merged(conn: &mut SqliteConnection, from: i64, into: i64) -> Result<()> {
    let rows: Vec<(i64, i64, String, String)> = kept::table.filter(kept::track_id.eq(from)).select((kept::user_id, kept::at, kept::origin, kept::track_json)).load(conn)?;
    for (user, at, origin, track) in rows {
        if let Ok(track) = serde_json::from_str::<stelly_core::catalogue::RemoteTrack>(&track) {
            // Kept already, it stays as it was.
            keep(conn, user, &Kept { track: stelly_core::catalogue::RemoteTrack { id: into, ..track }, at, from: origin })?;
        }
    }
    diesel::delete(kept::table.filter(kept::track_id.eq(from))).execute(conn)?;
    Ok(())
}

pub fn forget(conn: &mut SqliteConnection, user: i64) -> Result<()> {
    diesel::delete(kept::table.filter(kept::user_id.eq(user))).execute(conn)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::catalogue::RemoteTrack;

    #[test]
    fn a_track_is_kept_once_and_by_whom_kept_it() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        ensure_schema(&mut conn).unwrap();
        let new = |id, at, from: &str| Kept { track: RemoteTrack { id, title: format!("t{id}"), ..Default::default() }, at, from: from.into() };
        keep(&mut conn, 1, &new(7, 10, "New to you")).unwrap();
        keep(&mut conn, 1, &new(8, 20, "")).unwrap();
        keep(&mut conn, 1, &new(7, 30, "Bepolar")).unwrap();
        keep(&mut conn, 2, &new(7, 5, "")).unwrap();
        assert_eq!(list(&mut conn, 1).unwrap(), [new(8, 20, ""), new(7, 10, "New to you")]);
        // The same recording as one kept already, and as one that is not.
        merged(&mut conn, 7, 8).unwrap();
        assert_eq!((list(&mut conn, 1).unwrap(), list(&mut conn, 2).unwrap()[0].track.id), (vec![new(8, 20, "")], 8));
        merged(&mut conn, 8, 7).unwrap();
        drop(&mut conn, 1, 7).unwrap();
        assert_eq!((list(&mut conn, 1).unwrap().len(), list(&mut conn, 2).unwrap().len()), (0, 1));
        forget(&mut conn, 2).unwrap();
        assert!(list(&mut conn, 2).unwrap().is_empty());
    }
}
