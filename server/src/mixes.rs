//! Saved mixes: the mixes each member of the family kept, listed under their
//! Library, played again and exported from.
//!
//! What is kept is a mix's plan, its tracks in order and the way from each
//! into the next, never its render. A render is thrown away once nobody has
//! listened to it for a while, and the same plan asked for again is rendered
//! again the same, so the plan is the mix. It is also what a DJ export is
//! made from, with the tracks' own analyses.
//!
//! A plan names the phrases it mixes at by their place in each track's
//! analysis, so one saved before a track was analysed again may no longer
//! render: the render says so, and the app offers to plan it again from its
//! first track. Nobody sees anyone else's mixes.

use anyhow::{Context, Result};
use diesel::prelude::*;
use stelly_core::api::{MixPlan, SaveMix, SavedMix};

// Made by schema.sql.
diesel::table! {
    mixes (id) {
        id -> BigInt,
        user_id -> BigInt,
        name -> Text,
        sounds_like -> Nullable<Text>,
        plan_json -> Text,
        first_track -> BigInt,
        track_count -> BigInt,
        seconds -> Double,
        created_at -> BigInt,
    }
}

/// The longest name kept, in characters: a name is a line in a list.
const NAME_CHARS: usize = 200;

/// The name a mix is kept under: trimmed, never empty, never past
/// `NAME_CHARS`.
fn name_of(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.chars().take(NAME_CHARS).collect())
}

/// Why a mix cannot be kept as it was sent, if it cannot: a name, a track at
/// least, no more than a render takes, and one way into each track after the
/// first. Whether its ways still match the tracks' analyses is the render's
/// to say, when it is played.
pub fn check(mix: &SaveMix) -> Result<(), String> {
    let MixPlan { tracks, ways, .. } = &mix.plan;
    if name_of(&mix.name).is_none() {
        return Err("a saved mix wants a name".into());
    }
    if tracks.is_empty() {
        return Err("a mix wants a track at least".into());
    }
    if tracks.len() > crate::render::MAX_TRACKS {
        return Err(format!("a mix of {} tracks is over the {} rendered", tracks.len(), crate::render::MAX_TRACKS));
    }
    if ways.len() + 1 != tracks.len() {
        return Err(format!("a mix wants one way fewer than tracks, not {} for {}", ways.len(), tracks.len()));
    }
    if let Some(k) = ways.iter().zip(&tracks[1..]).position(|(way, &to)| way.to != to) {
        return Err(format!("way {k} goes into track {} rather than {}", ways[k].to, tracks[k + 1]));
    }
    if !mix.seconds.is_finite() || mix.seconds < 0.0 {
        return Err("a mix's length is a number of seconds".into());
    }
    Ok(())
}

#[derive(Queryable)]
struct Row {
    id: i64,
    name: String,
    like: Option<String>,
    first: i64,
    tracks: i64,
    seconds: f64,
    created_at: i64,
}

impl From<Row> for SavedMix {
    fn from(row: Row) -> Self {
        SavedMix {
            id: row.id,
            name: row.name,
            like: row.like,
            first: row.first,
            tracks: row.tracks.max(0) as usize,
            seconds: row.seconds,
            created_at: row.created_at,
            plan: None,
        }
    }
}

macro_rules! rows {
    () => {
        mixes::table.select((
            mixes::id,
            mixes::name,
            mixes::sounds_like,
            mixes::first_track,
            mixes::track_count,
            mixes::seconds,
            mixes::created_at,
        ))
    };
}

/// Keep a mix for `user_id`, checked by `check` first, at `now` in Unix
/// seconds. What was kept, without its plan, which the caller sent.
pub fn save(conn: &mut SqliteConnection, user_id: i64, mix: &SaveMix, now: i64) -> Result<SavedMix> {
    let name = name_of(&mix.name).context("a saved mix wants a name")?;
    let first = *mix.plan.tracks.first().context("a mix wants a track at least")?;
    // Only what the render takes: a plan's score and planned length are the
    // planner's and say nothing once it is kept.
    let plan = MixPlan { tracks: mix.plan.tracks.clone(), ways: mix.plan.ways.clone(), ..Default::default() };
    let like = mix.like.as_deref().map(str::trim).filter(|like| !like.is_empty()).map(str::to_string);
    let id = diesel::insert_into(mixes::table)
        .values((
            mixes::user_id.eq(user_id),
            mixes::name.eq(&name),
            mixes::sounds_like.eq(&like),
            mixes::plan_json.eq(serde_json::to_string(&plan)?),
            mixes::first_track.eq(first),
            mixes::track_count.eq(plan.tracks.len() as i64),
            mixes::seconds.eq(mix.seconds),
            mixes::created_at.eq(now),
        ))
        .returning(mixes::id)
        .get_result(conn)?;
    Ok(SavedMix {
        id,
        name,
        like,
        first,
        tracks: plan.tracks.len(),
        seconds: mix.seconds,
        created_at: now,
        plan: None,
    })
}

/// Everything `user_id` kept, the newest first, without the plans.
pub fn list(conn: &mut SqliteConnection, user_id: i64) -> Result<Vec<SavedMix>> {
    let rows: Vec<Row> = rows!()
        .filter(mixes::user_id.eq(user_id))
        .order((mixes::created_at.desc(), mixes::id.desc()))
        .load(conn)?;
    Ok(rows.into_iter().map(SavedMix::from).collect())
}

/// One of `user_id`'s mixes with its plan, `None` when they have no such
/// mix. A plan that no longer reads is said as an error rather than taken
/// for none, so that it is not quietly lost.
pub fn get(conn: &mut SqliteConnection, user_id: i64, id: i64) -> Result<Option<SavedMix>> {
    let found: Option<(Row, String)> = mixes::table
        .filter(mixes::id.eq(id).and(mixes::user_id.eq(user_id)))
        .select((
            (mixes::id, mixes::name, mixes::sounds_like, mixes::first_track, mixes::track_count, mixes::seconds, mixes::created_at),
            mixes::plan_json,
        ))
        .first(conn)
        .optional()?;
    let Some((row, plan)) = found else { return Ok(None) };
    let plan: MixPlan = serde_json::from_str(&plan).with_context(|| format!("reading saved mix {id}'s plan"))?;
    Ok(Some(SavedMix { plan: Some(plan), ..row.into() }))
}

/// Call one of `user_id`'s mixes something else. Whether they had it.
pub fn rename(conn: &mut SqliteConnection, user_id: i64, id: i64, name: &str) -> Result<bool> {
    let name = name_of(name).context("a saved mix wants a name")?;
    let changed = diesel::update(mixes::table.filter(mixes::id.eq(id).and(mixes::user_id.eq(user_id))))
        .set(mixes::name.eq(name))
        .execute(conn)?;
    Ok(changed > 0)
}

/// Forget one of `user_id`'s mixes. Whether they had it.
pub fn delete(conn: &mut SqliteConnection, user_id: i64, id: i64) -> Result<bool> {
    let gone = diesel::delete(mixes::table.filter(mixes::id.eq(id).and(mixes::user_id.eq(user_id)))).execute(conn)?;
    Ok(gone > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::api::MixWay;

    fn conn() -> SqliteConnection {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        crate::db::ensure_schema(&mut conn).unwrap();
        conn
    }

    fn mix(name: &str, tracks: &[i64]) -> SaveMix {
        let ways = tracks[1..]
            .iter()
            .map(|&to| MixWay { to, out: 3, out_at: (120.0, 135.0), into: 1, into_at: (15.0, 30.0), ..Default::default() })
            .collect();
        SaveMix {
            name: name.into(),
            like: Some("  deep rolling techno ".into()),
            plan: MixPlan { tracks: tracks.to_vec(), ways, seconds: 900.0, mean_score: 0.7 },
            seconds: 1234.5,
        }
    }

    #[test]
    fn a_saved_mix_comes_back_with_its_plan() {
        let conn = &mut conn();
        let sent = mix("  Mix from Lune ", &[7, 8, 9]);
        let saved = save(conn, 1, &sent, 1000).unwrap();
        assert_eq!((saved.name.as_str(), saved.first, saved.tracks), ("Mix from Lune", 7, 3));
        assert_eq!(saved.like.as_deref(), Some("deep rolling techno"));

        let listed = list(conn, 1).unwrap();
        assert_eq!(listed, vec![saved.clone()], "listed without its plan");

        let got = get(conn, 1, saved.id).unwrap().unwrap();
        let plan = got.plan.clone().unwrap();
        assert_eq!(plan.tracks, vec![7, 8, 9]);
        assert_eq!(plan.ways, sent.plan.ways, "the ways as the render takes them");
        assert_eq!((plan.seconds, plan.mean_score), (0.0, 0.0), "not the planner's figures");
        assert_eq!(SavedMix { plan: None, ..got }, saved);
    }

    #[test]
    fn a_kept_plan_is_what_the_render_takes() {
        let conn = &mut conn();
        let saved = save(conn, 1, &mix("again", &[7, 8, 9]), 1000).unwrap();
        let plan = get(conn, 1, saved.id).unwrap().unwrap().plan.unwrap();
        let asked: crate::render::RenderRequest = serde_json::from_value(serde_json::to_value(&plan).unwrap()).unwrap();
        assert_eq!(asked.tracks, vec![7, 8, 9]);
        assert_eq!(asked.ways.iter().map(|way| (way.to, way.out, way.into)).collect::<Vec<_>>(), [(8, 3, 1), (9, 3, 1)]);
        assert_eq!(asked.ways[0].out_at, (120.0, 135.0));
    }

    #[test]
    fn nobody_sees_anyone_elses() {
        let conn = &mut conn();
        let sams = save(conn, 1, &mix("sam's", &[1, 2]), 10).unwrap();
        assert!(list(conn, 2).unwrap().is_empty());
        assert!(get(conn, 2, sams.id).unwrap().is_none());
        assert!(!rename(conn, 2, sams.id, "mine now").unwrap());
        assert!(!delete(conn, 2, sams.id).unwrap());
        assert_eq!(list(conn, 1).unwrap()[0].name, "sam's");
    }

    #[test]
    fn the_newest_is_listed_first() {
        let conn = &mut conn();
        save(conn, 1, &mix("old", &[1, 2]), 10).unwrap();
        save(conn, 1, &mix("new", &[3, 4]), 20).unwrap();
        // Saved in the same second, the later one first still.
        save(conn, 1, &mix("newer", &[5, 6]), 20).unwrap();
        let names: Vec<String> = list(conn, 1).unwrap().into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["newer", "new", "old"]);
    }

    #[test]
    fn renamed_and_deleted() {
        let conn = &mut conn();
        let saved = save(conn, 1, &mix("first", &[1, 2]), 10).unwrap();
        assert!(rename(conn, 1, saved.id, " second ").unwrap());
        assert_eq!(get(conn, 1, saved.id).unwrap().unwrap().name, "second");
        assert!(rename(conn, 1, saved.id, "   ").is_err(), "never no name");
        assert!(delete(conn, 1, saved.id).unwrap());
        assert!(get(conn, 1, saved.id).unwrap().is_none());
        assert!(!delete(conn, 1, saved.id).unwrap());
    }

    #[test]
    fn a_plan_that_does_not_hold_together_is_not_kept() {
        assert!(check(&mix("fine", &[1, 2, 3])).is_ok());
        assert!(check(&mix("one track", &[1])).is_ok());
        assert!(check(&mix(" ", &[1, 2])).is_err());
        assert!(check(&SaveMix { plan: MixPlan::default(), ..mix("none", &[1]) }).is_err());

        let mut short = mix("short a way", &[1, 2, 3]);
        short.plan.ways.pop();
        assert!(check(&short).is_err());

        let mut astray = mix("astray", &[1, 2, 3]);
        astray.plan.ways[1].to = 9;
        assert!(check(&astray).unwrap_err().contains("way 1"));

        let long: Vec<i64> = (0..=crate::render::MAX_TRACKS as i64).collect();
        assert!(check(&mix("long", &long)).is_err());
        assert!(check(&SaveMix { seconds: f64::NAN, ..mix("nan", &[1, 2]) }).is_err());
    }

    #[test]
    fn a_long_name_is_cut() {
        let conn = &mut conn();
        let saved = save(conn, 1, &mix(&"é".repeat(300), &[1, 2]), 10).unwrap();
        assert_eq!(saved.name.chars().count(), NAME_CHARS);
    }
}
