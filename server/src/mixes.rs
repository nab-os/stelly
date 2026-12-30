//! Saved mixes: the mixes each member of the family kept, listed under their
//! Library, played again and exported from.
//!
//! What is kept is a mix's plan, its tracks in order and the way from each
//! into the next, never its render. A render is thrown away once nobody has
//! listened to it for a while, and the same plan asked for again is rendered
//! again the same, so the plan is the mix. It is also what a DJ export is
//! made from, with the tracks' own analyses.
//!
//! A set is a saved mix that also keeps its whole document (`set_json`, see
//! `stelly_core::sets`): its slot, curve, crate and the edits' revision. The
//! mix's own columns are kept in step with it on every save, so the old
//! `/api/mixes` still lists and plays a set, and a mix saved before sets
//! reads as a set with no slot and no curve. A set's cuts, where it has no
//! way, are written into the mix's plan as ways that cut, so an old app and
//! a DJ export render it whole: see `renderable`.
//!
//! A plan names the phrases it mixes at by their place in each track's
//! analysis, so one saved before a track was analysed again may no longer
//! render: the render says so, and the app offers to plan it again from its
//! first track. Nobody sees anyone else's mixes.

use anyhow::{Context, Result};
use diesel::prelude::*;
use stelly_core::api::{MixPlan, MixWay, SaveMix, SavedMix, SetSummary, Unavailable, Unplayable};
use stelly_core::sets::{fit, open_notes, outside_the_slot, played_seconds, risky_and_fine, without_a_place, Curve, Fit, SetDoc, SetEdit, SetTrack, Shape, Slot};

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
        set_json -> Nullable<Text>,
        revision -> Nullable<BigInt>,
        opened_at -> Nullable<BigInt>,
        set_date -> Nullable<Text>,
    }
}

/// Every track a set or a saved mix names, anyone's: all the whole numbers
/// in them, a few of which are not tracks.
pub fn named(conn: &mut SqliteConnection) -> Result<std::collections::HashSet<i64>> {
    #[derive(QueryableByName)]
    struct Id {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        id: i64,
    }
    let ids = diesel::sql_query(
        "SELECT j.atom AS id FROM mixes m, json_tree(m.plan_json) j WHERE j.type = 'integer'
         UNION SELECT j.atom FROM mixes m, json_tree(m.set_json) j WHERE j.type = 'integer'",
    )
    .load::<Id>(conn)?;
    Ok(ids.into_iter().map(|row| row.id).collect())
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
        return Err(format!("a mix of {} tracks is over the {} allowed", tracks.len(), crate::render::MAX_TRACKS));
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

// ------------------------------------------------------------------- sets

/// What an edit or a save of a set can be refused for, besides the
/// database failing.
#[derive(Debug)]
pub enum SetError {
    /// The user has no such set.
    NoSuchSet,
    /// The edit can't be made to the set, and why.
    Refused(&'static str),
}

impl std::fmt::Display for SetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SetError::NoSuchSet => write!(f, "no such set"),
            SetError::Refused(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for SetError {}

/// The outcome of saving or editing a set against a revision.
#[derive(Debug, PartialEq)]
pub enum Saved {
    /// Kept: the set as it now is, one revision on.
    Done(SetDoc),
    /// Not kept, the set had moved on: the set as it now is.
    Stale(SetDoc),
}

/// A row of `mixes`, all of it but the name's search text.
#[derive(Queryable)]
struct SetRow {
    id: i64,
    name: String,
    plan_json: String,
    created_at: i64,
    set_json: Option<String>,
    revision: Option<i64>,
    opened_at: Option<i64>,
}

macro_rules! set_rows {
    () => {
        mixes::table.select((
            mixes::id,
            mixes::name,
            mixes::plan_json,
            mixes::created_at,
            mixes::set_json,
            mixes::revision,
            mixes::opened_at,
        ))
    };
}

impl SetRow {
    /// The set the row is: its document, with the row's own id, name,
    /// revision and times; or, for a mix saved as a plain mix, one built from
    /// its plan with every track the user's own and locked.
    fn doc(self) -> Result<SetDoc> {
        let mut doc = match &self.set_json {
            Some(json) => serde_json::from_str(json).with_context(|| format!("reading set {}", self.id))?,
            None => {
                let plan: MixPlan =
                    serde_json::from_str(&self.plan_json).with_context(|| format!("reading saved mix {}'s plan", self.id))?;
                SetDoc {
                    tracks: plan.tracks.iter().map(|&id| SetTrack { id, mine: true, open: false, asked_at: None }).collect(),
                    plan,
                    ..SetDoc::default()
                }
            }
        };
        doc.id = self.id;
        doc.name = self.name;
        doc.revision = self.revision.unwrap_or(0).max(0) as u64;
        doc.opened_at = self.opened_at.unwrap_or(0);
        doc.created_at = self.created_at;
        Ok(doc)
    }
}

/// A render's failure `failed` of `doc` as the set list says it: a track
/// of the set that can't be fetched named, and why in a few words, rather
/// than in all the provider said, which the keeper logs. Only one that is
/// gone or on no provider is said as unplayable, to be swapped: one that
/// failed otherwise, a timeout say, may fetch next time.
fn failure_of(doc: &SetDoc, failed: Option<String>) -> (Option<String>, Option<Unplayable>) {
    let unplayable = failed
        .as_deref()
        .and_then(crate::render::unplayable)
        .filter(|unplayable| doc.tracks.iter().any(|row| row.id == unplayable.track));
    match unplayable {
        Some(unplayable) => {
            let words = Some(format!("track {} {}", unplayable.track, unplayable.why.words()));
            (words, Some(unplayable).filter(|unplayable| unplayable.why != Unavailable::Unknown))
        }
        None => (failed, None),
    }
}

/// Every track of `doc` that the render's failures `failed` say can't be
/// fetched, gone or on no provider, once each, in the order they failed.
fn unplayables_of(doc: &SetDoc, failed: &[String]) -> Vec<Unplayable> {
    let mut unplayables: Vec<Unplayable> = Vec::new();
    for unplayable in failed.iter().filter_map(|failed| crate::render::unplayable(failed)) {
        let of_the_set = doc.tracks.iter().any(|row| row.id == unplayable.track);
        if of_the_set && unplayable.why != Unavailable::Unknown && !unplayables.iter().any(|known| known.track == unplayable.track) {
            unplayables.push(unplayable);
        }
    }
    unplayables
}

fn summary(doc: &SetDoc) -> SetSummary {
    let (render, failed) = crate::set_renders::readiness(doc, crate::likes::now());
    let (render_failed, _) = failure_of(doc, failed.first().cloned());
    let mut unplayables = unplayables_of(doc, &failed);
    // Played around, a track gone fails no render: said all the same.
    for &track in doc.gone.iter().filter(|&&track| !unplayables.iter().any(|known| known.track == track)).collect::<Vec<_>>() {
        unplayables.push(Unplayable { track, why: Unavailable::Gone });
    }
    let [risky, accepted] = risky_and_fine(doc);
    let Fit { short_by, over_by } = fit(doc);
    SetSummary {
        id: doc.id,
        name: doc.name.clone(),
        revision: Some(doc.revision),
        slot: doc.slot.clone(),
        tracks: doc.tracks.len(),
        seconds: played_seconds(doc),
        risky: risky.len(),
        accepted: accepted.len(),
        render,
        render_failed,
        unplayable: unplayables.first().copied(),
        unplayables,
        short_by,
        over_by,
        outside: outside_the_slot(doc).len(),
        no_place: without_a_place(doc).len(),
        yours: doc.crate_tracks.len(),
        open_notes: open_notes(doc).len(),
        created_at: doc.created_at,
    }
}

/// Every set of `user_id`'s at `now` (unix seconds), old saved mixes among
/// them: those still to come, or on, soonest first; then those with no
/// day, the newest first; then those played, the latest first.
pub fn sets(conn: &mut SqliteConnection, user_id: i64, now: i64) -> Result<Vec<SetSummary>> {
    let rows: Vec<SetRow> = set_rows!().filter(mixes::user_id.eq(user_id)).load(conn)?;
    let mut docs = rows.into_iter().map(SetRow::doc).collect::<Result<Vec<_>>>()?;
    docs.sort_by_key(|doc| {
        let slot = doc.slot.as_ref();
        match (slot.and_then(|slot| slot.starts_at()), slot.and_then(|slot| slot.ends_at())) {
            (Some(start), Some(end)) if end > now => (0, start, 0),
            (Some(start), _) => (2, -start, -doc.id),
            _ => (1, -doc.created_at, -doc.id),
        }
    });
    for doc in &mut docs {
        known_of(conn, doc)?;
    }
    Ok(docs.iter().map(summary).collect())
}

/// What the server knows of `doc`'s tracks, which is not part of the set.
fn known_of(conn: &mut SqliteConnection, doc: &mut SetDoc) -> Result<()> {
    doc.gone = crate::gone::of(conn, doc);
    doc.music = crate::peaks::music_of(conn, doc)?;
    Ok(())
}

/// One of `user_id`'s sets, `None` when they have no such one. A saved mix is
/// a set with no slot, no curve, and every track its own and locked.
pub fn set(conn: &mut SqliteConnection, user_id: i64, id: i64) -> Result<Option<SetDoc>> {
    let row: Option<SetRow> = set_rows!().filter(mixes::id.eq(id).and(mixes::user_id.eq(user_id))).first(conn).optional()?;
    let Some(mut doc) = row.map(SetRow::doc).transpose()? else { return Ok(None) };
    known_of(conn, &mut doc)?;
    Ok(Some(doc))
}

/// The summary of one of `user_id`'s sets, as the set list has it; `None`
/// when they have no such one.
pub fn set_summary(conn: &mut SqliteConnection, user_id: i64, id: i64) -> Result<Option<SetSummary>> {
    Ok(set(conn, user_id, id)?.as_ref().map(summary))
}

/// What the server plans into a set as it keeps it, from the library: see
/// `draft::Planning`. `NoPlanning` plans nothing, while the library isn't
/// there.
pub trait Planner {
    /// Plans, in the edit, what the edit from `before` left open in `after`.
    fn fill(&self, _before: &SetDoc, _after: &mut SetDoc) {}
    /// The way that cuts from `from` into `to`, for the plan old apps read.
    fn cut(&self, _from: i64, _to: i64) -> Option<MixWay> {
        None
    }
}

/// Plans nothing.
pub struct NoPlanning;

impl Planner for NoPlanning {}

/// The plan old apps and a DJ export render, a way into every track after
/// the first: the set's own, and at a cut, where it has none, `planner`'s
/// way that cuts, or, when it can't say, the one the plan written `before`
/// had there between the same two tracks. Short of a way only where
/// neither has one.
fn renderable(doc: &SetDoc, planner: &dyn Planner, before: Option<&MixPlan>) -> MixPlan {
    let kept = |from: i64, to: i64| {
        let before = before?;
        let at = before.tracks.windows(2).position(|pair| pair[0] == from && pair[1] == to)?;
        before.ways.get(at).filter(|way| way.to == to && before.ways.len() + 1 == before.tracks.len()).cloned()
    };
    let ways = doc
        .tracks
        .windows(2)
        .filter_map(|pair| {
            let (from, to) = (pair[0].id, pair[1].id);
            doc.plan.ways.iter().find(|way| way.to == to).cloned().or_else(|| planner.cut(from, to)).or_else(|| kept(from, to))
        })
        .collect();
    MixPlan { tracks: doc.plan.tracks.clone(), ways, ..Default::default() }
}

/// Write `doc` over set `id` as revision `revision`, with the mix columns
/// old apps read kept in step, its plan made whole, see `renderable`.
fn write(conn: &mut SqliteConnection, id: i64, doc: &SetDoc, revision: u64, planner: &dyn Planner) -> Result<SetDoc> {
    let mut doc = doc.clone();
    doc.id = id;
    doc.revision = revision;
    // Not the set's to keep: see `known_of`. Its length is as it is heard.
    doc.gone.clear();
    doc.music = crate::peaks::music_of(conn, &doc)?;
    // Fine pairs no longer neighbours are forgotten, and how short it is
    // is worked out afresh, whatever the document brought.
    doc.tidy();
    doc.short_by = fit(&doc).short_by;
    // The plan mirrors the tracks, as the document says.
    doc.plan.tracks = doc.tracks.iter().map(|track| track.id).collect();
    let written: Option<String> = mixes::table.find(id).select(mixes::plan_json).first(conn).optional()?;
    let before: Option<MixPlan> = written.and_then(|json| serde_json::from_str(&json).ok());
    let plan = renderable(&doc, planner, before.as_ref());
    let date = doc.slot.as_ref().and_then(|slot| slot.date.clone());
    let seconds = played_seconds(&doc);
    doc.music.clear();
    diesel::update(mixes::table.filter(mixes::id.eq(id)))
        .set((
            mixes::name.eq(&doc.name),
            mixes::plan_json.eq(serde_json::to_string(&plan)?),
            mixes::first_track.eq(doc.tracks.first().map_or(0, |track| track.id)),
            mixes::track_count.eq(doc.tracks.len() as i64),
            mixes::seconds.eq(seconds),
            mixes::set_json.eq(serde_json::to_string(&doc)?),
            mixes::revision.eq(revision as i64),
            mixes::set_date.eq(date),
        ))
        .execute(conn)?;
    known_of(conn, &mut doc)?;
    Ok(doc)
}

/// Start a set for `user_id` at `now` (Unix seconds): no tracks yet, a curve
/// of `shape`, in `slot` if one is given.
pub fn new_set(conn: &mut SqliteConnection, user_id: i64, name: &str, slot: Option<Slot>, shape: Shape, now: i64) -> Result<SetDoc> {
    let name = name_of(name).context("a set wants a name")?;
    let doc = SetDoc { name, slot, curve: Some(Curve::preset(shape)), ..SetDoc::default() };
    let id = diesel::insert_into(mixes::table)
        .values((
            mixes::user_id.eq(user_id),
            mixes::name.eq(&doc.name),
            mixes::plan_json.eq(serde_json::to_string(&MixPlan::default())?),
            mixes::first_track.eq(0),
            mixes::track_count.eq(0),
            mixes::seconds.eq(0.0),
            mixes::created_at.eq(now),
            mixes::opened_at.eq(now),
        ))
        .returning(mixes::id)
        .get_result(conn)?;
    let mut saved = write(conn, id, &doc, 0, &NoPlanning)?;
    saved.created_at = now;
    saved.opened_at = now;
    Ok(saved)
}

/// Keep what played of a set, `plan`'s tracks in order and the ways they were
/// mixed by, as a new set of `user_id`'s called `name`, with no slot and no
/// curve.
pub fn keep_played(conn: &mut SqliteConnection, user_id: i64, name: &str, plan: MixPlan, planner: &dyn Planner, now: i64) -> Result<SetDoc> {
    conn.immediate_transaction(|conn| {
        let made = new_set(conn, user_id, name, None, Shape::default(), now)?;
        let tracks = plan.tracks.iter().map(|&id| SetTrack { id, ..SetTrack::default() }).collect();
        let mut kept = write(conn, made.id, &SetDoc { curve: None, tracks, plan, ..made }, 1, planner)?;
        (kept.created_at, kept.opened_at) = (now, now);
        Ok(kept)
    })
}

/// Keep `doc` as `user_id`'s set `doc.id` if it is still at
/// `expected_revision`, one revision on; else the set as it is now. A set
/// the user does not have is `SetError::NoSuchSet`.
// Drafts save whole documents through it, under the name the row has now:
// an old app's rename changes the row without a new revision.
pub fn save_set(conn: &mut SqliteConnection, user_id: i64, doc: &SetDoc, expected_revision: u64, planner: &dyn Planner) -> Result<Saved> {
    conn.immediate_transaction(|conn| {
        let current = set(conn, user_id, doc.id)?.ok_or(SetError::NoSuchSet)?;
        if current.revision != expected_revision {
            return Ok(Saved::Stale(current));
        }
        let doc = SetDoc { name: current.name.clone(), ..doc.clone() };
        let mut saved = write(conn, doc.id, &doc, expected_revision + 1, planner)?;
        saved.created_at = current.created_at;
        saved.opened_at = current.opened_at;
        Ok(Saved::Done(saved))
    })
}

/// Make `edit` to `user_id`'s set `id` if it is still at `revision`; else the
/// set as it is now, and nothing is merged. An edit the document refuses is
/// `SetError::Refused`. `planner` plans, in the same edit, what it left
/// open, see `draft::fill_dropped`, and the cuts of the plan old apps read.
pub fn edit_set(conn: &mut SqliteConnection, user_id: i64, id: i64, revision: u64, edit: SetEdit, planner: &dyn Planner) -> Result<Saved> {
    conn.immediate_transaction(|conn| {
        let mut doc = set(conn, user_id, id)?.ok_or(SetError::NoSuchSet)?;
        if doc.revision != revision {
            return Ok(Saved::Stale(doc));
        }
        let before = doc.clone();
        doc.apply(edit).map_err(SetError::Refused)?;
        planner.fill(&before, &mut doc);
        let mut saved = write(conn, id, &doc, revision + 1, planner)?;
        saved.created_at = doc.created_at;
        saved.opened_at = doc.opened_at;
        Ok(Saved::Done(saved))
    })
}

/// Copy `user_id`'s set `id` under a new name, "<name> copy", at `now`.
/// `None` when they have no such set. The copy starts again at revision 0.
pub fn duplicate(conn: &mut SqliteConnection, user_id: i64, id: i64, now: i64) -> Result<Option<SetDoc>> {
    let Some(source) = set(conn, user_id, id)? else { return Ok(None) };
    let name = name_of(&format!("{} copy", source.name)).context("a set wants a name")?;
    // The source's plan, cuts and all, which the copy's is written from.
    let plan: String = mixes::table.find(id).select(mixes::plan_json).first(conn)?;
    let id = diesel::insert_into(mixes::table)
        .values((
            mixes::user_id.eq(user_id),
            mixes::name.eq(&name),
            mixes::plan_json.eq(plan),
            mixes::first_track.eq(0),
            mixes::track_count.eq(0),
            mixes::seconds.eq(0.0),
            mixes::created_at.eq(now),
            mixes::opened_at.eq(now),
        ))
        .returning(mixes::id)
        .get_result(conn)?;
    let copy = SetDoc { name, ..source };
    let mut saved = write(conn, id, &copy, 0, &NoPlanning)?;
    saved.created_at = now;
    saved.opened_at = now;
    Ok(Some(saved))
}

/// Note that `user_id` opened set `id` at `now`. Whether they had it.
pub fn opened(conn: &mut SqliteConnection, user_id: i64, id: i64, now: i64) -> Result<bool> {
    let changed = diesel::update(mixes::table.filter(mixes::id.eq(id).and(mixes::user_id.eq(user_id))))
        .set(mixes::opened_at.eq(now))
        .execute(conn)?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use diesel::connection::SimpleConnection;
    use stelly_core::api::{MixWay, Unavailable};

    /// The set list names the set's track that can't be fetched, in a few
    /// words; any other failure is said as it was.
    #[test]
    fn a_track_that_cant_be_fetched_is_named_short() {
        let doc = SetDoc { tracks: [3, 2369922].map(|id| SetTrack { id, ..SetTrack::default() }).to_vec(), ..SetDoc::default() };
        let raw = "fetching track 2369922: HTTP 404: track 2369922 is not streamable, likely delisted: no url in the answer: {} (provider 404)";
        assert_eq!(
            failure_of(&doc, Some(raw.into())),
            (Some("track 2369922 is no longer available".into()), Some(Unplayable { track: 2369922, why: Unavailable::Gone }))
        );
        // Not one of the set's, as the set is now: said as it was.
        let other = raw.replace("2369922", "11");
        assert_eq!(failure_of(&doc, Some(other.clone())), (Some(other), None));
        assert_eq!(failure_of(&doc, Some("track 3 has no mix analysis".into())), (Some("track 3 has no mix analysis".into()), None));
        assert_eq!(failure_of(&doc, None), (None, None));
        // A fetch that failed otherwise, a timeout say, may not fail next
        // time: said short, but no swap asked for.
        let timeout = "fetching track 2369922: error sending request: operation timed out";
        assert_eq!(failure_of(&doc, Some(timeout.into())), (Some("track 2369922 can't be fetched".into()), None));
    }

    #[test]
    fn every_track_that_cant_be_fetched_is_listed() {
        let doc = SetDoc { tracks: [3, 2369922, 41].map(|id| SetTrack { id, ..SetTrack::default() }).to_vec(), ..SetDoc::default() };
        let gone = "fetching track 2369922: HTTP 404: track 2369922 is not streamable, likely delisted: no url in the answer: {} (provider 404)";
        let nowhere = "fetching track 41: no music provider that is answering has track 41";
        let timeout = "fetching track 3: error sending request: operation timed out";
        let other = "fetching track 11: HTTP 404 (provider 404)";
        assert_eq!(
            unplayables_of(&doc, &[timeout.into(), gone.into(), nowhere.into(), gone.into(), other.into()]),
            vec![Unplayable { track: 2369922, why: Unavailable::Gone }, Unplayable { track: 41, why: Unavailable::NoProvider }]
        );
        assert!(unplayables_of(&doc, &[]).is_empty());
    }

    #[test]
    fn a_sets_summary_counts_what_is_fine_apart_and_says_how_short() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        let doc = set_tracks(conn, made.id, &[4, 5, 6]);
        let summary = set_summary(conn, 1, made.id).unwrap().unwrap();
        // Starts 0, 127.5 and 232.5 s, the last 240 s: 7.9 of 240 minutes.
        assert_eq!((summary.short_by, summary.over_by, summary.risky), (Some(232), None, 0));
        assert_eq!(set(conn, 1, made.id).unwrap().unwrap().short_by, Some(232), "refreshed on every save");
        let mut doc = doc;
        doc.plan.ways[1].score = 0.2; // 5 → 6 weak
        doc.plan.ways.remove(0); // 4 → 5 a cut
        let Saved::Done(doc) = save_set(conn, 1, &doc, doc.revision, &NoPlanning).unwrap() else { panic!("stale") };
        assert_eq!(set_summary(conn, 1, made.id).unwrap().map(|s| (s.risky, s.accepted)), Some((2, 0)));
        edit_set(conn, 1, made.id, doc.revision, SetEdit::Fine { from: 5, to: 6, fine: true }, &NoPlanning).unwrap();
        assert_eq!(set_summary(conn, 1, made.id).unwrap().map(|s| (s.risky, s.accepted)), Some((1, 1)));
        assert_eq!(sets(conn, 1, NOW).unwrap()[0].risky, 1, "the list says the same");
        // Swapped away: fine forgotten, risky again.
        let now = set(conn, 1, made.id).unwrap().unwrap();
        edit_set(conn, 1, made.id, now.revision, SetEdit::Remove { track: 6 }, &NoPlanning).unwrap();
        assert!(set(conn, 1, made.id).unwrap().unwrap().fine.is_empty());
        assert!(set_summary(conn, 2, made.id).unwrap().is_none(), "nobody else's");
    }

    /// A track of the person's set at a time the slot no longer holds is
    /// counted in the summary, as Prep lists it.
    #[test]
    fn a_sets_summary_counts_tracks_set_outside_the_slot() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        let doc = set_tracks(conn, made.id, &[4, 5, 6]);
        assert_eq!(set_summary(conn, 1, made.id).unwrap().unwrap().outside, 0);
        let doc = edit_set(conn, 1, made.id, doc.revision, SetEdit::CrateAdd { track: 9, anchor: Some(200) }, &NoPlanning).unwrap();
        let Saved::Done(doc) = doc else { panic!("stale") };
        let slot = Slot { end: 23 * 60, ..dated("2026-12-18").unwrap() };
        edit_set(conn, 1, made.id, doc.revision, SetEdit::Slot { slot: Some(slot) }, &NoPlanning).unwrap();
        assert_eq!(set_summary(conn, 1, made.id).unwrap().unwrap().outside, 1);
        assert_eq!(sets(conn, 1, NOW).unwrap()[0].outside, 1, "the list says the same");
    }

    #[test]
    fn a_silence_is_risky_even_where_its_cut_was_called_fine() {
        use stelly_core::sets::Music;
        let doc = SetDoc { tracks: [1, 2].map(|id| SetTrack { id, ..SetTrack::default() }).to_vec(), lengths: vec![Some(600.0); 2], fine: vec![(1, 2)], ..SetDoc::default() };
        let counts = |doc: &SetDoc| (summary(doc).risky, summary(doc).accepted);
        assert_eq!(counts(&doc), (0, 1));
        assert_eq!(counts(&SetDoc { music: vec![Music { track: 1, starts: 0.0, ends: 540.0, whole: true }], ..doc }), (1, 0));
    }

    #[test]
    fn a_sets_summary_counts_tracks_with_no_place() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        let doc = set_tracks(conn, made.id, &[4, 5, 6]);
        assert_eq!(summary(&doc).no_place, 0);
        let doc = SetDoc { crate_tracks: vec![stelly_core::sets::CrateEntry { track: 9, anchor: None }], doesnt_fit: vec![9], ..doc };
        assert_eq!(summary(&doc).no_place, 1);
    }

    /// The set's open notes are counted in the summary, a note done no more.
    #[test]
    fn a_sets_summary_counts_its_open_notes() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        let doc = set_tracks(conn, made.id, &[4, 5, 6]);
        assert_eq!(set_summary(conn, 1, made.id).unwrap().unwrap().open_notes, 0);
        let Saved::Done(doc) = edit_set(conn, 1, made.id, doc.revision, SetEdit::NoteAdd { minute: 3, text: None }, &NoPlanning).unwrap() else { panic!("stale") };
        let Saved::Done(doc) = edit_set(conn, 1, made.id, doc.revision, SetEdit::NoteAdd { minute: 9, text: Some("muddy".into()) }, &NoPlanning).unwrap() else { panic!("stale") };
        assert_eq!(set_summary(conn, 1, made.id).unwrap().unwrap().open_notes, 2);
        let id = doc.notes[0].id;
        edit_set(conn, 1, made.id, doc.revision, SetEdit::NoteDone { id, done: true }, &NoPlanning).unwrap();
        assert_eq!(set_summary(conn, 1, made.id).unwrap().unwrap().open_notes, 1);
        assert_eq!(sets(conn, 1, NOW).unwrap()[0].open_notes, 1, "the list says the same");
    }

    /// A whole document saved, as a draft saves one, keeps only the fine
    /// pairs whose tracks are still neighbours.
    #[test]
    fn a_saved_set_forgets_fine_pairs_no_longer_neighbours() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        let mut doc = set_tracks(conn, made.id, &[4, 5, 6]);
        doc.fine = vec![(4, 5), (5, 7), (6, 4)];
        let Saved::Done(saved) = save_set(conn, 1, &doc, doc.revision, &NoPlanning).unwrap() else { panic!("stale") };
        assert_eq!(saved.fine, vec![(4, 5)]);
        assert_eq!(set(conn, 1, made.id).unwrap().unwrap().fine, vec![(4, 5)]);
    }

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

    fn set_tracks(conn: &mut SqliteConnection, id: i64, ids: &[i64]) -> SetDoc {
        let mut doc = set(conn, 1, id).unwrap().unwrap();
        doc.tracks = ids.iter().map(|&id| SetTrack { id, open: true, ..Default::default() }).collect();
        doc.plan.ways = ids[1..]
            .iter()
            .map(|&to| MixWay { to, score: 0.8, out_at: (120.0, 135.0), into_at: (15.0, 30.0), ..Default::default() })
            .collect();
        let Saved::Done(doc) = save_set(conn, 1, &doc, doc.revision, &NoPlanning).unwrap() else { panic!("stale") };
        doc
    }

    /// 2026-12-15 12:00 UTC.
    const NOW: i64 = 1_797_336_000;

    fn dated(date: &str) -> Option<Slot> {
        Some(Slot { date: Some(date.into()), start: 22 * 60, end: 2 * 60, utc_offset: 60 })
    }

    #[test]
    fn a_saved_mix_reads_as_a_set_without_a_slot() {
        let conn = &mut conn();
        let saved = save(conn, 1, &mix("Old one", &[7, 8, 9]), 1000).unwrap();
        let doc = set(conn, 1, saved.id).unwrap().unwrap();
        assert_eq!((doc.name.as_str(), doc.revision, doc.created_at), ("Old one", 0, 1000));
        assert_eq!((doc.slot, doc.curve), (None, None));
        assert_eq!(doc.tracks.iter().map(|t| (t.id, t.mine, t.open)).collect::<Vec<_>>(), [(7, true, false), (8, true, false), (9, true, false)]);
        assert_eq!(doc.plan.ways.len(), 2);
        assert!(set(conn, 2, saved.id).unwrap().is_none(), "nobody else's");
        let listed = sets(conn, 1, NOW).unwrap();
        assert_eq!((listed[0].tracks, listed[0].slot.clone()), (3, None));
    }

    #[test]
    fn an_edit_on_an_older_revision_is_refused_with_the_current_set() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        let Saved::Done(first) = edit_set(conn, 1, made.id, 0, SetEdit::Rename { name: "Friday late".into() }, &NoPlanning).unwrap() else {
            panic!("refused")
        };
        assert_eq!((first.revision, first.name.as_str()), (1, "Friday late"));
        // A second device still at revision 0.
        let Saved::Stale(current) = edit_set(conn, 1, made.id, 0, SetEdit::Rename { name: "Other".into() }, &NoPlanning).unwrap() else {
            panic!("took an old revision")
        };
        assert_eq!(current, first);
        assert_eq!(set(conn, 1, made.id).unwrap().unwrap().name, "Friday late", "nothing merged");
        // A whole document saved against an old revision is refused too.
        assert!(matches!(save_set(conn, 1, &made, 0, &NoPlanning).unwrap(), Saved::Stale(_)));
        // Refused edits and missing sets are said.
        let refused = edit_set(conn, 1, made.id, 1, SetEdit::Rename { name: " ".into() }, &NoPlanning).unwrap_err();
        assert!(matches!(refused.downcast_ref::<SetError>(), Some(SetError::Refused(_))));
        let missing = edit_set(conn, 2, made.id, 1, SetEdit::Rename { name: "x".into() }, &NoPlanning).unwrap_err();
        assert!(matches!(missing.downcast_ref::<SetError>(), Some(SetError::NoSuchSet)));
    }

    #[test]
    fn a_set_is_still_listed_and_planned_as_a_saved_mix() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        assert!(made.curve.is_some());
        let doc = set_tracks(conn, made.id, &[4, 5, 6]);
        assert_eq!(doc.revision, 1);
        let listed = list(conn, 1).unwrap();
        assert_eq!((listed[0].name.as_str(), listed[0].first, listed[0].tracks), ("Friday", 4, 3));
        assert!(listed[0].seconds > 0.0);
        let old = get(conn, 1, made.id).unwrap().unwrap();
        let plan = old.plan.unwrap();
        assert_eq!(plan.tracks, vec![4, 5, 6]);
        assert_eq!(plan.ways.len(), 2);
        // An edit keeps the columns in step.
        edit_set(conn, 1, made.id, 1, SetEdit::Remove { track: 4 }, &NoPlanning).unwrap();
        let old = get(conn, 1, made.id).unwrap().unwrap();
        assert_eq!((old.first, old.tracks, old.plan.unwrap().tracks), (5, 2, vec![5, 6]));
        // And a rename by the old route shows in the set.
        rename(conn, 1, made.id, "Friday night").unwrap();
        assert_eq!(set(conn, 1, made.id).unwrap().unwrap().name, "Friday night");
    }

    #[test]
    fn a_saved_draft_keeps_the_name_the_row_has_now() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", None, Shape::default(), 10).unwrap();
        // An old app renames without a new revision, while the draft runs.
        rename(conn, 1, made.id, "Friday night").unwrap();
        let Saved::Done(saved) = save_set(conn, 1, &made, made.revision, &NoPlanning).unwrap() else { panic!("stale") };
        assert_eq!((saved.name.as_str(), saved.revision), ("Friday night", 1));
        assert_eq!(set(conn, 1, made.id).unwrap().unwrap().name, "Friday night");
    }

    #[test]
    fn sets_are_listed_to_come_then_undated_then_played() {
        let conn = &mut conn();
        let undated_old = save(conn, 1, &mix("old mix", &[1, 2]), 10).unwrap();
        let later = new_set(conn, 1, "later", dated("2026-12-20"), Shape::default(), 20).unwrap();
        let undated_new = new_set(conn, 1, "undated new", None, Shape::default(), 30).unwrap();
        let sooner = new_set(conn, 1, "sooner", dated("2026-12-18"), Shape::default(), 40).unwrap();
        let played = new_set(conn, 1, "played", dated("2026-12-10"), Shape::default(), 50).unwrap();
        let played_last = new_set(conn, 1, "played last", dated("2026-12-13"), Shape::default(), 60).unwrap();
        let ids: Vec<i64> = sets(conn, 1, NOW).unwrap().into_iter().map(|s| s.id).collect();
        assert_eq!(ids, [sooner.id, later.id, undated_new.id, undated_old.id, played_last.id, played.id]);
        assert!(sets(conn, 2, NOW).unwrap().is_empty());
    }

    #[test]
    fn duplicate_copies_under_a_new_name() {
        let conn = &mut conn();
        let made = new_set(conn, 1, "Friday", dated("2026-12-18"), Shape::default(), 50).unwrap();
        let doc = set_tracks(conn, made.id, &[4, 5]);
        let copy = duplicate(conn, 1, made.id, 90).unwrap().unwrap();
        assert_ne!(copy.id, made.id);
        assert_eq!((copy.name.as_str(), copy.revision, copy.created_at), ("Friday copy", 0, 90));
        assert_eq!((copy.tracks.clone(), copy.slot.clone(), copy.curve.clone()), (doc.tracks, doc.slot, doc.curve));
        assert_eq!(set(conn, 1, copy.id).unwrap().unwrap(), copy);
        assert_eq!(set(conn, 1, made.id).unwrap().unwrap().name, "Friday", "the original is as it was");
        assert!(duplicate(conn, 2, made.id, 90).unwrap().is_none());
        // Opening notes the time.
        assert!(opened(conn, 1, made.id, 123).unwrap());
        assert_eq!(set(conn, 1, made.id).unwrap().unwrap().opened_at, 123);
        assert!(!opened(conn, 2, made.id, 124).unwrap());
    }

    #[test]
    fn migrate_adds_the_columns_once() {
        let mut conn = SqliteConnection::establish(":memory:").unwrap();
        // A database from before sets.
        conn.batch_execute(
            "CREATE TABLE mixes (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, name TEXT NOT NULL, sounds_like TEXT,
              plan_json TEXT NOT NULL, first_track INTEGER NOT NULL, track_count INTEGER NOT NULL, seconds REAL NOT NULL,
              created_at INTEGER NOT NULL);
             INSERT INTO mixes VALUES (1, 1, 'kept', NULL, '{\"tracks\":[3,4],\"ways\":[]}', 3, 2, 400.0, 5);",
        )
        .unwrap();
        for _ in 0..2 {
            crate::db::ensure_schema(&mut conn).unwrap();
            for column in ["set_json", "revision", "opened_at", "set_date"] {
                assert!(crate::db::has_column(&mut conn, "mixes", column).unwrap(), "{column}");
            }
        }
        let doc = set(&mut conn, 1, 1).unwrap().unwrap();
        assert_eq!((doc.name.as_str(), doc.tracks.len()), ("kept", 2));
        assert_eq!(list(&mut conn, 1).unwrap()[0].first, 3);
    }
}
