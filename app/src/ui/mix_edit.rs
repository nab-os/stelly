//! Editing a mix segment from the queue: putting a picked track in place of
//! one or between two, keeping it to a track and planning the rest anew,
//! mixing a track in, dropping one, and the line between two of its rows
//! that says how one mixes into the next.
//!
//! Every edit is a new plan made of the old one's start and something new,
//! see `stelly_core::mix_edit`, rendered by the server as a stream of its
//! own and put in place of the mix's rows still to come with `Op::Section`,
//! the segment keeping its id. What has played and what is playing stay. The
//! player goes on in the old stream, which sounds the same as the new one
//! up to where the edit starts to be heard, and hands over to the new one
//! before then, see `player::hand_over`. An edit that would change what is
//! already being heard, a way out of a track that has started mixing out,
//! is refused.
//!
//! Adding a track mixes it in right after the track the mix is on, as a DJ
//! takes a request: into it from that track by the best way the server
//! ranks, and out of it into the track that followed by the best way there,
//! the rest of the mix as it was. Put anywhere further on, the listener
//! waits for it, and found the best place for by comparing ways in and out
//! everywhere, it would cost a ranking of every track's ways out per track
//! of the mix. When there is no way out of it into the next track, the rest
//! is planned anew from it. Dropping a track mixes the track before it
//! straight into the one after it, or plans anew from the one before when
//! the two do not mix. A track picked for a spot, see `mix_pick`, goes in
//! by the ways the server weighed it there with, the rest as it was.

use super::generate::{mix_failure, mix_rows, Generator, Mode, Pending, MIX_MINUTES_PER_TRACK};
use super::player::{place_at, play_next, queue_after, queue_section, remove_at, Player};
use super::side::title_for;
use crate::api::{MixBridge, MixPlan, MixSetRequest, MixWay};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::{Carry, GroupKind, MixSegment, Onward, Session};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashSet;
use std::future::Future;
use stelly_core::mix_edit::{bridged, dropped, extended, first_change, inserted, joined, rewayed, started_after, unrepeated, way_to, Gap};

/// How many of a track's best ways out are asked for when looking for the
/// way into one track: enough to reach most of those within its tempo.
const WAYS: usize = 400;

/// A replan asks for a few tracks more than it needs, since what it repeats
/// of the queue is cut off.
const SPARE: usize = 3;

/// The session as this device has it, with the playing track's position.
fn snapshot(player: Player) -> Session {
    Session {
        queue: player.queue.peek().clone(),
        groups: player.groups.peek().clone(),
        index: *player.index.peek(),
        position: player.position.peek().0,
        ..Session::default()
    }
}

/// Mix `group` of the session, as it is now.
fn segment(session: &Session, group: u64) -> Option<MixSegment> {
    match &session.groups.iter().find(|candidate| candidate.id == group)?.kind {
        GroupKind::Mix(mix) => Some(mix.clone()),
        _ => None,
    }
}

/// A track's name, as the queue has it when it holds it.
fn name(session: &Session, id: i64) -> String {
    session.queue.iter().find(|track| track.id == id).map_or_else(|| title_for(id), |track| track.title.clone())
}

/// The first of the mix's tracks an edit may still change the way out of,
/// see `Session::mix_open_from`.
fn open_from(session: &Session, group: u64, mix: &MixSegment) -> Option<usize> {
    session.mix_open_from(group, mix)
}

/// The tracks of the queue up to the one playing, which a new plan must not
/// hold again.
fn played(session: &Session) -> HashSet<i64> {
    let end = (session.index + 1).min(session.queue.len());
    session.queue[..end].iter().map(|track| track.id).collect()
}

/// The mix a track is added to: the one playing, else the first one still
/// to come.
fn target(session: &Session) -> Option<u64> {
    let start = session.index.min(session.queue.len());
    session.queue[start..].iter().find_map(|track| {
        let group = session.group_of(track.id)?;
        matches!(group.kind, GroupKind::Mix(_)).then_some(group.id)
    })
}

/// Whether there is a mix in the queue a track can be added to.
pub fn has_mix(player: Player) -> bool {
    let session = Session {
        queue: player.queue.read().clone(),
        groups: player.groups.read().clone(),
        index: *player.index.read(),
        ..Session::default()
    };
    target(&session).is_some()
}

/// A plan from `from` of `count` tracks after it, as the mix's own, cut
/// before anything in `taken`.
async fn planned_on(mix: &MixSegment, from: i64, count: usize, taken: &HashSet<i64>) -> Result<MixPlan, String> {
    let request = MixSetRequest::from(from, mix.like.clone(), (count + SPARE) as f64 * MIX_MINUTES_PER_TRACK);
    let rest = backend().mix_set(&request).await.map_err(|err| mix_failure(from, &err))?;
    let rest = unrepeated(rest, taken).first(count + 1);
    if rest.tracks.len() < 2 {
        return Err(format!("nothing new mixes well enough from {}", title_for(from)));
    }
    Ok(rest)
}

/// A set from `from`, sounding like `like`, of about `count` tracks after it.
async fn set_from(from: i64, like: Option<String>, count: usize) -> Result<MixPlan, String> {
    let request = MixSetRequest::from(from, like, (count + SPARE) as f64 * MIX_MINUTES_PER_TRACK);
    backend().mix_set(&request).await.map_err(|err| mix_failure(from, &err))
}

/// A segment's extend when the mode it goes on in is a mix's, see
/// `Session::onward`, as an endless queue does it on the server: the mix
/// itself has a set planned on from its last track joined onto it, as many
/// tracks as a list holds, rendered and landed as an edit is, the player
/// handing over from the old stream to the new one; any other segment is
/// followed by a new mix planned on from its last track, starting with the
/// one after it. A mix takes what is queued still to come, never what has
/// played or another mix's tracks.
pub fn carry_on(player: Player, generator: Generator, group: u64, onward: Onward) {
    let session = snapshot(player);
    let count = *generator.count.peek();
    let taken = session.not_to_mix();
    let from = onward.from;
    let doing = format!("planning on from {}…", name(&session, from));
    match onward.carry {
        Carry::JoinMix => {
            let Some(mix) = onward.navigation.and_then(|mix| segment(&session, mix)) else { return };
            let plan = async move {
                let rest = set_from(from, mix.like.clone(), count).await?;
                extended(mix.plan(), rest, &taken, count).ok_or_else(|| format!("nothing new mixes well enough from {}", title_for(from)))
            };
            edit(player, generator, onward.navigation.unwrap_or(group), doing, plan, None);
        }
        Carry::NewMix { like } => mix_after(player, generator, group, from, like, count, taken, doing),
        Carry::Generate(_) => {}
    }
}

/// A new mix right after segment `group`, planned on from its last track,
/// `from`, the pending card saying what it is doing meanwhile and the
/// segment's card any failure.
#[allow(clippy::too_many_arguments)]
fn mix_after(player: Player, generator: Generator, group: u64, from: i64, like: Option<String>, count: usize, taken: HashSet<i64>, doing: String) {
    let mut generator = generator;
    let mut player = player;
    generator.status.set(None);
    generator.failed.set(false);
    generator.about.set(Some(group));
    generator.busy.set(true);
    let after = title_for(from);
    let what = match &like {
        Some(like) => format!("Mix · after {after} → “{like}”"),
        None => format!("Mix · after {after}"),
    };
    let image = super::side::cover_for(from);
    generator.pending.set(Some(Pending { mode: Mode::Mix, what, doing, image }));
    player.queue_open.set(true);
    spawn_forever(async move {
        let done = async {
            let rest = set_from(from, like.clone(), count).await?;
            let plan = started_after(rest, &taken, count).ok_or_else(|| format!("nothing new mixes well enough from {after}"))?;
            let mut pending = generator.pending;
            if let Some(pending) = pending.write().as_mut() {
                pending.doing = "rendering it…".into();
            }
            let first = plan.tracks.first().copied().unwrap_or_default();
            let render = backend().mix_render(&plan).await.map_err(|err| mix_failure(first, &err))?;
            let known = player.queue.peek().clone();
            let tracks = mix_rows(&plan.tracks, &known).await;
            let kind = GroupKind::Mix(MixSegment {
                from: tracks.first().map(|track| track.title.clone()).unwrap_or_default(),
                like,
                key: render.key,
                stream: render.stream,
                seconds: render.seconds,
                cues: render.tracks,
                ways: plan.ways,
            });
            queue_after(player, group, tracks, kind);
            Ok::<(), String>(())
        };
        if let Err(message) = done.await {
            generator.status.set(Some(message));
            generator.failed.set(true);
        }
        generator.busy.set(false);
        generator.pending.set(None);
    });
}

/// The best ways out of `from`. `None` when it has no mix analysis.
async fn ways_out(from: i64) -> Result<Option<Vec<MixWay>>, String> {
    backend().mix_next(from, WAYS).await.map_err(|err| super::generate::failure(&err))
}

/// Run an edit of mix `group`: `plan` makes the new plan, which is then
/// rendered and put in place of the mix's rows still to come, the pending
/// card saying what it is doing meanwhile and the mix's card any failure.
/// `otherwise` is done when it fails, a drop's plain removal.
fn edit(
    player: Player,
    generator: Generator,
    group: u64,
    doing: String,
    plan: impl Future<Output = Result<MixPlan, String>> + 'static,
    otherwise: Option<Box<dyn FnOnce(Player)>>,
) {
    let mut generator = generator;
    let mut player = player;
    let Some(old) = segment(&snapshot(player), group) else { return };
    generator.status.set(None);
    generator.failed.set(false);
    generator.about.set(Some(group));
    generator.busy.set(true);
    let what = match &old.like {
        Some(like) => format!("Mix · {} → “{like}”", old.from),
        None => format!("Mix · {}", old.from),
    };
    let image = old.cues.first().and_then(|cue| super::side::cover_for(cue.track_id));
    generator.pending.set(Some(Pending { mode: Mode::Mix, what, doing, image }));
    player.queue_open.set(true);
    spawn_forever(async move {
        let done = async {
            let plan = plan.await?;
            let mut pending = generator.pending;
            if let Some(pending) = pending.write().as_mut() {
                pending.doing = "rendering it…".into();
            }
            land(player, group, &old, plan).await
        };
        if let Err(message) = done.await {
            if let Some(otherwise) = otherwise {
                otherwise(player);
            }
            generator.status.set(Some(message));
            generator.failed.set(true);
        }
        generator.busy.set(false);
        generator.pending.set(None);
    });
}

/// Have `plan` rendered and put in place of what is left of mix `group`,
/// which was `old` when the edit started: unless it has been edited since,
/// or the stream has moved on into what the edit changes, which would cut
/// what is being heard.
async fn land(player: Player, group: u64, old: &MixSegment, plan: MixPlan) -> Result<(), String> {
    let Some(changed) = first_change(&old.plan(), &plan) else {
        return Err("the mix came out as it was".into());
    };
    let first = plan.tracks.first().copied().unwrap_or_default();
    let render = backend().mix_render(&plan).await.map_err(|err| mix_failure(first, &err))?;
    let known = player.queue.peek().clone();
    let rows = mix_rows(&plan.tracks, &known).await;

    let session = snapshot(player);
    if segment(&session, group).is_none_or(|now| now.key != old.key) {
        return Err("the mix was changed meanwhile: try again".into());
    }
    if open_from(&session, group, old).is_some_and(|open| open > changed) {
        return Err(format!("the mix has already moved on past {}", name(&session, old.cues[changed].track_id)));
    }
    let played = played(&session);
    let tracks: Vec<RemoteTrack> = rows.into_iter().filter(|track| !played.contains(&track.id)).collect();
    let kind = GroupKind::Mix(MixSegment {
        from: old.from.clone(),
        like: old.like.clone(),
        key: render.key,
        stream: render.stream,
        seconds: render.seconds,
        cues: render.tracks,
        ways: plan.ways,
    });
    queue_section(player, tracks, kind, Some(group));
    Ok(())
}

/// Keep mix `group` as it is up to `track_id` and plan the rest anew from
/// it, as many tracks as followed it. Kept to the track the stream is on,
/// or the one after when that is already mixing out into it.
pub fn keep_to(player: Player, generator: Generator, group: u64, track_id: i64) {
    let session = snapshot(player);
    let Some(mix) = segment(&session, group) else { return };
    let Some((cue, _)) = mix.span_of(track_id) else { return };
    let keep = open_from(&session, group, &mix).map_or(cue, |open| cue.max(open));
    let Some(after) = mix.cues.len().checked_sub(keep + 1).filter(|after| *after > 0) else {
        let mut generator = generator;
        generator.about.set(Some(group));
        generator.failed.set(false);
        generator.status.set(Some("nothing after it to plan anew".into()));
        return;
    };
    let from = mix.cues[keep].track_id;
    let mut taken = played(&session);
    taken.extend(mix.tracks()[..=keep].iter().copied());
    let doing = format!("planning on from {}…", name(&session, from));
    let plan = async move {
        let rest = planned_on(&mix, from, after, &taken).await?;
        joined(mix.plan().first(keep + 1), rest).ok_or_else(|| "the new plan does not start where the mix was kept to".to_string())
    };
    edit(player, generator, group, doing, plan, None);
}

/// Mix `track` into the mix playing, or the next one to come, right after
/// the track it is on, see the module's comment.
pub fn add_to_mix(player: Player, generator: Generator, track: RemoteTrack) {
    let Some(group) = target(&snapshot(player)) else { return };
    mix_in(player, generator, group, track);
}

/// Mix `track` into mix `group` right after the track it is on: what
/// `add_to_mix` does to the mix it finds, and the queue's strip of what to
/// mix next to the mix playing.
pub fn mix_in(player: Player, generator: Generator, group: u64, track: RemoteTrack) {
    let session = snapshot(player);
    let Some(mix) = segment(&session, group) else { return };
    let mut generator = generator;
    if mix.tracks().contains(&track.id) {
        say(generator, group, format!("{} is in the mix already", track.title));
        return;
    }
    if played(&session).contains(&track.id) {
        say(generator, group, format!("{} has played already", track.title));
        return;
    }
    let Some(anchor) = open_from(&session, group, &mix) else { return };
    let from = mix.cues[anchor].track_id;
    let next = mix.cues.get(anchor + 1).map(|cue| cue.track_id);
    let mut taken = played(&session);
    taken.extend(mix.tracks()[..=anchor].iter().copied());
    let (title, from_title) = (track.title.clone(), name(&session, from));
    generator.status.set(None);
    let doing = format!("mixing {title} in after {from_title}…");
    let id = track.id;
    let plan = async move {
        let into = ways_out(from)
            .await?
            .and_then(|ways| way_to(&ways, id))
            .ok_or_else(|| format!("{title} does not mix in from {from_title}: too far in tempo, or not analysed for mixing yet"))?;
        let kept = mix.plan().first(anchor + 1);
        let Some(next) = next else {
            return inserted(kept, anchor, into, None).ok_or_else(|| format!("{title} could not be put in"));
        };
        let out = ways_out(id)
            .await?
            .ok_or_else(|| format!("{title} has no mix analysis yet: analyse it under “For mixing” on its page first"))?;
        match way_to(&out, next) {
            Some(out) => inserted(mix.plan(), anchor, into, Some(out)).ok_or_else(|| format!("{title} could not be put in")),
            // It goes nowhere the mix went: the rest goes on from it.
            None => {
                let with = inserted(kept, anchor, into, None).ok_or_else(|| format!("{title} could not be put in"))?;
                taken.insert(id);
                let rest = planned_on(&mix, id, mix.cues.len() - anchor - 1, &taken).await?;
                joined(with, rest).ok_or_else(|| "the new plan does not start from the added track".to_string())
            }
        }
    };
    edit(player, generator, group, doing, plan, None);
}

/// Whether the row at `row` is one a drop mixes across: a track of a mix of
/// three or more, still to come.
fn droppable(session: &Session, row: usize) -> Option<(u64, MixSegment, usize)> {
    if row <= session.index {
        return None;
    }
    let track = session.queue.get(row)?;
    let group = session.group_of(track.id)?;
    let GroupKind::Mix(mix) = &group.kind else { return None };
    let (cue, _) = mix.span_of(track.id)?;
    (mix.cues.len() >= 3).then(|| (group.id, mix.clone(), cue))
}

/// Take the row at `row` out of the queue: out of its mix, mixed across,
/// when it is a track of one still to come, else as any row is.
pub fn remove_row(player: Player, generator: Generator, row: usize) {
    let session = snapshot(player);
    let Some((group, mix, cue)) = droppable(&session, row) else {
        remove_at(player, row);
        return;
    };
    let dropping = mix.cues[cue].track_id;
    // Taken out plainly when the edit fails, by track, since the rows may
    // have moved by then.
    let otherwise: Box<dyn FnOnce(Player)> = Box::new(move |player: Player| {
        let at = player.queue.peek().iter().position(|track| track.id == dropping);
        if let Some(at) = at.filter(|at| *at > *player.index.peek()) {
            remove_at(player, at);
        }
    });
    if open_from(&session, group, &mix).is_some_and(|open| cue > 0 && open > cue - 1) {
        say(generator, group, format!("the mix is already mixing into {}", name(&session, dropping)));
        return;
    }
    let doing = format!("dropping {}…", name(&session, dropping));
    let mut taken = played(&session);
    taken.extend(mix.tracks()[..cue].iter().copied());
    taken.insert(dropping);
    let plan = async move {
        let (Some(before), Some(after)) = (cue.checked_sub(1).map(|k| mix.cues[k].track_id), mix.cues.get(cue + 1)) else {
            // The first or the last: cut off, with nothing to mix across.
            return dropped(mix.plan(), cue, None).ok_or_else(|| "it could not be dropped".to_string());
        };
        let across = ways_out(before).await?.and_then(|ways| way_to(&ways, after.track_id));
        match across {
            Some(across) => dropped(mix.plan(), cue, Some(across)).ok_or_else(|| "it could not be dropped".to_string()),
            // The two either side do not mix: on anew from the one before.
            None => {
                let rest = planned_on(&mix, before, mix.cues.len() - cue - 1, &taken).await?;
                joined(mix.plan().first(cue), rest).ok_or_else(|| "the new plan does not start where the mix was kept to".to_string())
            }
        }
    };
    edit(player, generator, group, doing, plan, Some(otherwise));
}

/// Where in a mix a track is being picked for, by its tracks rather than
/// their places, which an edit moves: in place of a track, or after one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Replace(i64),
    After(i64),
}

impl Spot {
    /// The track it is under in the queue.
    pub fn track(self) -> i64 {
        match self {
            Spot::Replace(id) | Spot::After(id) => id,
        }
    }
}

/// What a picker for a spot asks the server with: the gap in the plan, the
/// tracks either side of it, and the tracks a pick may not be, the mix's
/// own and what the queue has played. A spot outside a mix has no gap: the
/// tracks either side are the queue's rows, and a pick may be no track the
/// queue holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub gap: Option<Gap>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub except: Vec<i64>,
}

/// The gap `spot` is in mix `group`, when it can still be changed: a track
/// still to come, following the plan, whose way in is not being heard yet,
/// for a replacement; a track not played, following the plan, not mixing
/// out yet, for one put in after it.
fn gap_of(session: &Session, group: u64, mix: &MixSegment, spot: Spot) -> Option<Gap> {
    let row = session.queue.iter().position(|track| track.id == spot.track())?;
    let here = session.mixed(row).filter(|here| here.group == group)?;
    let gap = match spot {
        Spot::Replace(_) if row > session.index => Gap::Replace(here.cue),
        Spot::After(_) if row >= session.index => Gap::After(here.cue),
        _ => return None,
    };
    open_from(session, group, mix).is_some_and(|open| open <= gap.first_change()).then_some(gap)
}

/// The mix a spot is in, when its row is a track of one that still follows
/// its plan: a pick there goes in by the mix's ways, rendered as an edit.
/// Anywhere else a pick is a plain row of the queue, see `plain_opening`.
pub fn mix_of_spot(session: &Session, spot: Spot) -> Option<u64> {
    let row = session.queue.iter().position(|track| track.id == spot.track())?;
    session.mixed(row).map(|here| here.group)
}

/// What a picker for `spot` asks with, when it can still be changed: in mix
/// `group` when the spot is one of its, else among the queue's rows.
pub fn opening(player: Player, group: u64, spot: Spot) -> Option<Opening> {
    let session = snapshot(player);
    match mix_of_spot(&session, spot) {
        Some(mix) if mix == group => mix_opening(&session, group, spot),
        Some(_) => None,
        None => plain_opening(&session, spot),
    }
}

fn mix_opening(session: &Session, group: u64, spot: Spot) -> Option<Opening> {
    let mix = segment(session, group)?;
    let gap = gap_of(session, group, &mix, spot)?;
    let (from, to) = gap.ends(&mix.plan());
    let mut except = played(session);
    except.extend(mix.tracks());
    let mut except: Vec<i64> = except.into_iter().collect();
    except.sort_unstable();
    Some(Opening { gap: Some(gap), from, to, except })
}

/// A spot among the queue's plain rows: in place of a row still to come,
/// between the row before it and the one after; or after the track playing
/// or one to come, between it and the next row. The tracks either side are
/// what is weighed, whatever their segments, and a pick may be no track the
/// queue holds, since a queue never holds one twice.
pub fn plain_opening(session: &Session, spot: Spot) -> Option<Opening> {
    let row = session.queue.iter().position(|track| track.id == spot.track())?;
    let id = |at: usize| session.queue.get(at).map(|track| track.id);
    let (from, to) = match spot {
        Spot::Replace(_) if row > session.index => (id(row - 1), id(row + 1)),
        Spot::After(_) if row >= session.index => (id(row), id(row + 1)),
        _ => return None,
    };
    let mut except: Vec<i64> = session.queue.iter().map(|track| track.id).collect();
    except.sort_unstable();
    except.dedup();
    Some(Opening { gap: None, from, to, except })
}

/// Where in the queue a plain pick for `spot` goes: the row it replaces, or
/// the one it goes in before, and whether it replaces it.
fn plain_place(session: &Session, spot: Spot) -> Option<(usize, bool)> {
    let row = session.queue.iter().position(|track| track.id == spot.track())?;
    Some(match spot {
        Spot::Replace(_) => (row, true),
        Spot::After(_) => (row + 1, false),
    })
}

/// Put `track` in the queue at a plain `spot`, the picker having been opened
/// with `opened`: unless the queue has changed around the spot since. It
/// joins the segment where it lands, see `Op::Place`.
pub fn place(player: Player, generator: Generator, group: u64, spot: Spot, opened: &Opening, track: RemoteTrack) {
    let session = snapshot(player);
    let now = plain_opening(&session, spot);
    if now.as_ref().map(|now| (now.from, now.to)) != Some((opened.from, opened.to)) {
        say(generator, group, "the queue changed around there meanwhile: pick again".into());
        return;
    }
    if session.queue.iter().any(|queued| queued.id == track.id) {
        say(generator, group, format!("{} is in the queue already", track.title));
        return;
    }
    if let Some((at, replace)) = plain_place(&session, spot) {
        place_at(player, track, at, replace);
    }
}

/// For each row of a run, its mix and whether a track can be picked in its
/// place, and whether it is its mix's last track with one to be put in
/// after it: what an opened mix card offers on its rows, beside the lines
/// `ways_under` gives.
pub fn picks_under(session: &Session, rows: std::ops::Range<usize>) -> Vec<Option<(u64, bool, bool)>> {
    rows.map(|row| {
        let here = session.mixed(row)?;
        let mix = segment(session, here.group)?;
        let id = mix.cues.get(here.cue)?.track_id;
        let replace = gap_of(session, here.group, &mix, Spot::Replace(id)).is_some();
        let end = here.cue + 1 == mix.cues.len() && gap_of(session, here.group, &mix, Spot::After(id)).is_some();
        Some((here.group, replace, end))
    })
    .collect()
}

/// The mix and the track of the row at `row`, when a track can be picked in
/// its place: for its menu.
pub fn replaceable(player: Player, row: usize) -> Option<(u64, i64)> {
    let session = snapshot(player);
    let (group, replace, _) = picks_under(&session, row..row + 1).pop().flatten()?;
    replace.then(|| (group, session.queue[row].id))
}

/// The mix and the track of the row at `row`, when a track can be picked to
/// go in after it, between it and the next: for its menu.
pub fn insertable(player: Player, row: usize) -> Option<(u64, i64)> {
    let session = snapshot(player);
    let here = session.mixed(row)?;
    let mix = segment(&session, here.group)?;
    let id = session.queue.get(row)?.id;
    gap_of(&session, here.group, &mix, Spot::After(id)).map(|_| (here.group, id))
}

/// Put `bridge`'s track in mix `group` at `spot`, by its ways, the picker
/// having been opened with `opened`: unless the mix has changed around the
/// spot since, or moved on into it.
pub fn fill(player: Player, generator: Generator, group: u64, spot: Spot, opened: &Opening, bridge: MixBridge) {
    let session = snapshot(player);
    let Some(mix) = segment(&session, group) else { return };
    let title = name(&session, bridge.track_id);
    let Some(gap) = gap_of(&session, group, &mix, spot) else {
        say(generator, group, format!("the mix has moved on past where {title} was to go"));
        return;
    };
    if gap.ends(&mix.plan()) != (opened.from, opened.to) {
        say(generator, group, "the mix was changed meanwhile: pick again".into());
        return;
    }
    if played(&session).contains(&bridge.track_id) {
        say(generator, group, format!("{title} has played already"));
        return;
    }
    let Some(plan) = bridged(mix.plan(), gap, &bridge) else {
        say(generator, group, format!("{title} does not mix in there"));
        return;
    };
    let doing = match spot {
        Spot::Replace(old) => format!("putting {title} in place of {}…", name(&session, old)),
        Spot::After(after) => format!("putting {title} in after {}…", name(&session, after)),
    };
    edit_plan(player, generator, group, doing, plan);
}

/// What is said of a track whose way out is already being heard, which
/// nothing may change.
pub fn already_mixing_out(title: &str) -> String {
    format!("{title} is already mixing out")
}

/// Mix `group` as it is now with its track at `at` mixing into the next by
/// `way`, its tracks as they were. Refused when the way out of that track is
/// already being heard, or when `way` does not go into the track after it.
fn reway_plan(session: &Session, group: u64, at: usize, way: MixWay) -> Result<(MixSegment, MixPlan), String> {
    let old = segment(session, group).ok_or_else(|| "the mix is no longer queued".to_string())?;
    let Some(cue) = old.cues.get(at) else {
        return Err("the mix was changed meanwhile: choose again".into());
    };
    if open_from(session, group, &old).is_none_or(|open| open > at) {
        return Err(already_mixing_out(&name(session, cue.track_id)));
    }
    let plan = rewayed(old.plan(), at, way).ok_or_else(|| "the mix was changed meanwhile: choose again".to_string())?;
    Ok((old, plan))
}

/// Mix `group`'s track at `at` into the next by `way` from now on, rendered
/// and landed as every edit of a mix is, see `land`, and say so when it
/// fails. A blend changed is the same way with another `blend`.
pub async fn reway(player: Player, group: u64, at: usize, way: MixWay) -> Result<(), String> {
    let (old, plan) = reway_plan(&snapshot(player), group, at, way)?;
    land(player, group, &old, plan).await
}

/// `reway` as the other edits of a mix are run, the pending card saying
/// what it is doing meanwhile and the mix's card any failure, see `edit`.
pub fn reway_in(player: Player, generator: Generator, group: u64, at: usize, way: MixWay) {
    let session = snapshot(player);
    match reway_plan(&session, group, at, way) {
        Ok((old, plan)) => {
            let doing = format!("mixing {} by the way chosen…", name(&session, old.cues[at].track_id));
            edit_plan(player, generator, group, doing, plan);
        }
        Err(message) => say(generator, group, message),
    }
}

/// Run an edit of mix `group` whose plan is already made, see `edit`.
pub fn edit_plan(player: Player, generator: Generator, group: u64, doing: String, plan: MixPlan) {
    edit(player, generator, group, doing, async move { Ok(plan) }, None);
}

/// Put `track` next, as a track's *Play next* and the DJ view's shelf do:
/// into the mix the track playing is a track of, right after it, see
/// `mix_in`, so that the mix stays one stream; anywhere else as a plain play
/// next, which joins the segment playing, see `Op::PlayNext`, and which a
/// mixed queue then mixes.
pub fn put_next(player: Player, generator: Generator, track: RemoteTrack) {
    let session = snapshot(player);
    match session.mixed(session.index) {
        Some(here) => mix_in(player, generator, here.group, track),
        None => play_next(player, vec![track]),
    }
}

/// How a track dropped at row `at` goes in, the row before it being `from`:
/// by mix `group`'s ways, opened there as `Opening`, when `from` is a track
/// of a mix still following its plan, or plainly. `None` when nothing goes
/// in there: before the track playing, or past the end.
#[derive(Clone, Debug, PartialEq)]
pub enum Landing {
    Mix { group: u64, from: i64, opened: Option<Opening> },
    Plain,
}

/// Where a track dropped at row `at` lands, see `Landing`.
pub fn landing(session: &Session, at: usize) -> Option<Landing> {
    if at <= session.index || at > session.queue.len() {
        return None;
    }
    let from = session.queue[at - 1].id;
    let spot = Spot::After(from);
    Some(match mix_of_spot(session, spot) {
        Some(group) => Landing::Mix { group, from, opened: mix_opening(session, group, spot) },
        None => Landing::Plain,
    })
}

/// Drop `track` at row `at`, weighed there as `fit`, as dragging it over
/// the queue does: into a mix by the ways it was weighed with, when the row
/// before is a track of one, refused when it does not mix in there or the
/// mix can no longer change there; anywhere else as a plain row, which joins
/// the segment where it lands.
pub fn drop_at(player: Player, generator: Generator, at: usize, track: RemoteTrack, fit: Option<MixBridge>) {
    let session = snapshot(player);
    let Some(landing) = landing(&session, at) else { return };
    let near = session.group_of(session.queue[at - 1].id).map_or(0, |group| group.id);
    if session.queue.iter().any(|queued| queued.id == track.id) {
        say(generator, near, format!("{} is in the queue already", track.title));
        return;
    }
    match landing {
        Landing::Plain => place_at(player, track, at, false),
        Landing::Mix { group, opened: None, .. } => {
            say(generator, group, format!("the mix can no longer change where {} was dropped", track.title));
        }
        Landing::Mix { group, from, opened: Some(opened) } => {
            // Weighed against the queue's next row; at the mix's end, the
            // mix has none to go out into.
            let bridge = fit.map(|fit| MixBridge { out: fit.out.filter(|_| opened.to.is_some()), ..fit });
            match bridge.filter(|bridge| bridge.fits(opened.from.is_some(), opened.to.is_some())) {
                Some(bridge) => fill(player, generator, group, Spot::After(from), &opened, bridge),
                None => say(generator, group, format!("{} does not mix in there", track.title)),
            }
        }
    }
}

/// Say `message` on segment `group`'s card, as a failure.
fn say(generator: Generator, group: u64, message: String) {
    let mut generator = generator;
    generator.about.set(Some(group));
    generator.failed.set(true);
    generator.status.set(Some(message));
}

/// A tempo ratio as the change heard, signed: the incoming track slowed
/// down, `ratio` above 1, reads as a fall.
fn tempo(ratio: f64) -> String {
    if !ratio.is_finite() || ratio <= 0.0 {
        return "tempo ?".into();
    }
    let change = (1.0 / ratio - 1.0) * 100.0;
    if change.abs() < 0.05 {
        "same tempo".into()
    } else {
        format!("tempo {change:+.1}%")
    }
}

/// Seconds into a track, as its clock reads.
fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as i64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// How one of a mix's tracks goes into the next, in a line: out of it at,
/// into the next at, the tempo change, the key steps and the score.
pub fn way_words(way: &MixWay) -> String {
    let key = match way.key_steps {
        Some(0) => "same key".to_string(),
        Some(1) => "key 1 step".to_string(),
        Some(steps) => format!("key {steps} steps"),
        None => "key ?".to_string(),
    };
    format!(
        "{} → {} · {} · {key} · {:.0}%",
        clock(way.out_at.0),
        clock(way.into_at.0),
        tempo(way.ratio),
        (way.score * 100.0).clamp(0.0, 100.0)
    )
}

/// The line under a row of a mix that goes on into the next row: how it
/// does, in one short line. What can be put in between the two is picked
/// from the row's menu, or in the DJ view. A click on it is not a click on
/// the row.
#[component]
pub fn WayLine(way: MixWay) -> Element {
    let words = way_words(&way);
    let mut hint = format!("out at {} of this track, into the next at {}", clock(way.out_at.0), clock(way.into_at.0));
    if way.cuts_drop {
        hint.push_str("; a drop falls inside the transition");
    }
    rsx! {
        div {
            class: "way-line clickable",
            title: "{hint}",
            onclick: move |event: Event<MouseData>| event.stop_propagation(),
            span { class: "way-mark", "↘" }
            span { class: "muted ellipsis", "{words}" }
            if way.cuts_drop {
                span { class: "way-warn", title: "a drop falls inside the transition", "drop" }
            }
        }
    }
}

/// For each row of a run, the way its mix goes on from it into the next
/// row, when the two follow the plan, and whether that can still change:
/// what the rows of an opened mix card draw under them.
pub fn ways_under(session: &Session, rows: std::ops::Range<usize>) -> Vec<Option<(u64, MixWay, bool)>> {
    rows.map(|row| {
        let here = session.mixed(row)?;
        session.mixed(row + 1).filter(|next| next.group == here.group && next.cue == here.cue + 1)?;
        let mix = segment(session, here.group)?;
        let way = mix.ways.get(here.cue)?.clone();
        let open = open_from(session, here.group, &mix).is_some_and(|open| here.cue >= open);
        Some((here.group, way, open))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MixCue;

    #[test]
    fn a_way_reads_in_one_line() {
        let way = MixWay { to: 2, score: 0.714, ratio: 1.02, key_steps: Some(1), out_at: (252.4, 267.0), into_at: (36.0, 51.0), ..MixWay::default() };
        assert_eq!(way_words(&way), "4:12 → 0:36 · tempo -2.0% · key 1 step · 71%");
        let same = MixWay { ratio: 1.0, key_steps: Some(0), ..MixWay::default() };
        assert_eq!(way_words(&same), "0:00 → 0:00 · same tempo · same key · 0%");
        assert_eq!(tempo(0.0), "tempo ?");
    }

    fn mixing() -> Session {
        let cue = |track_id, enters: f64| MixCue {
            own: None,
            track_id,
            enters,
            leaves: enters + 130.0,
            transition: Some((enters + 100.0, enters + 130.0)),
            swap: Some(enters + 115.0),
        };
        let mut cues = vec![cue(11, 0.0), cue(12, 100.0), cue(13, 200.0)];
        cues[2].transition = None;
        cues[2].swap = None;
        let mix = MixSegment {
            key: "k".into(),
            seconds: 330.0,
            cues,
            ways: vec![MixWay { to: 12, ..MixWay::default() }, MixWay { to: 13, ..MixWay::default() }],
            ..MixSegment::default()
        };
        let track = |id| RemoteTrack { id, ..RemoteTrack::default() };
        Session {
            queue: vec![track(1), track(11), track(12), track(13), track(5)],
            groups: vec![
                crate::session::Group { id: 1, kind: GroupKind::Added, tracks: vec![1, 5], continued: false },
                crate::session::Group { id: 2, kind: GroupKind::Mix(mix), tracks: vec![11, 12, 13], continued: false },
            ],
            index: 1,
            ..Session::default()
        }
    }

    #[test]
    fn the_lines_under_a_mixs_rows_say_where_it_can_change() {
        let mut session = mixing();
        let ways = |session: &Session| -> Vec<Option<(i64, bool)>> {
            ways_under(session, 0..5).into_iter().map(|way| way.map(|(_, way, open)| (way.to, open))).collect()
        };
        assert_eq!(ways(&session), vec![None, Some((12, true)), Some((13, true)), None, None]);
        // 11 mixing out into 12: that way is heard already.
        session.position = 105.0;
        assert_eq!(ways(&session), vec![None, Some((12, false)), Some((13, true)), None, None]);
        assert_eq!(target(&session), Some(2));
        assert_eq!(droppable(&session, 3).map(|(group, _, cue)| (group, cue)), Some((2, 2)));
        assert_eq!(droppable(&session, 1), None, "playing");
        assert_eq!(droppable(&session, 4), None, "not in a mix");
    }

    #[test]
    fn a_track_is_picked_only_where_the_mix_can_still_change() {
        let mut session = mixing();
        let picks = |session: &Session| -> Vec<Option<(bool, bool)>> {
            picks_under(session, 0..5).into_iter().map(|pick| pick.map(|(_, replace, end)| (replace, end))).collect()
        };
        // 11 playing: not replaced; 12 and 13 still to come; after 13, the end.
        assert_eq!(picks(&session), vec![None, Some((false, false)), Some((true, false)), Some((true, true)), None]);
        // 11 mixing out into 12: the way into 12 is heard already.
        session.position = 105.0;
        assert_eq!(picks(&session), vec![None, Some((false, false)), Some((false, false)), Some((true, true)), None]);
        let mix = segment(&session, 2).unwrap();
        assert_eq!(gap_of(&session, 2, &mix, Spot::After(11)), None, "11 is mixing out");
        assert_eq!(gap_of(&session, 2, &mix, Spot::After(12)), Some(Gap::After(1)));
        assert_eq!(gap_of(&session, 2, &mix, Spot::Replace(13)), Some(Gap::Replace(2)));
        assert_eq!(gap_of(&session, 1, &mix, Spot::Replace(13)), None, "another mix's");

        // Not playing yet, its first track can be replaced, with nothing
        // before it to mix in from.
        session.index = 0;
        session.position = 0.0;
        let mix = segment(&session, 2).unwrap();
        assert_eq!(picks(&session)[1], Some((true, false)));
        let gap = gap_of(&session, 2, &mix, Spot::Replace(11)).unwrap();
        assert_eq!(gap.ends(&mix.plan()), (None, Some(12)));
    }

    #[test]
    fn a_spot_outside_a_mix_is_among_the_queues_rows() {
        let session = mixing();
        // 5 follows the mix's last track, 13, at the end of the queue.
        let replace = plain_opening(&session, Spot::Replace(5)).unwrap();
        assert_eq!((replace.gap, replace.from, replace.to), (None, Some(13), None));
        assert_eq!(replace.except, vec![1, 5, 11, 12, 13], "nothing the queue holds");
        assert_eq!(plain_place(&session, Spot::Replace(5)), Some((4, true)));
        assert_eq!(plain_place(&session, Spot::After(5)), Some((5, false)));
        // Played: nothing in its place, and nothing after it but what plays.
        assert_eq!(plain_opening(&session, Spot::Replace(1)), None);
        assert_eq!(plain_opening(&session, Spot::After(1)), None);
        assert_eq!(mix_of_spot(&session, Spot::After(12)), Some(2));
        assert_eq!(mix_of_spot(&session, Spot::After(5)), None);
    }

    #[test]
    fn a_dropped_track_lands_in_a_mix_after_one_of_its_tracks_else_plainly() {
        let session = mixing();
        assert_eq!(landing(&session, 1), None, "before the track playing");
        assert_eq!(landing(&session, 6), None, "past the end");
        assert_eq!(landing(&session, 5), Some(Landing::Plain));
        let Some(Landing::Mix { group, from, opened: Some(opened) }) = landing(&session, 3) else { panic!("in the mix") };
        assert_eq!((group, from, opened.gap, opened.from, opened.to), (2, 12, Some(Gap::After(1)), Some(12), Some(13)));
        // After the mix's last track, before 5: onto the mix's end.
        let Some(Landing::Mix { opened: Some(opened), .. }) = landing(&session, 4) else { panic!("at the mix's end") };
        assert_eq!((opened.from, opened.to), (Some(13), None));
        // Right after 11 while it mixes out: the mix can no longer change.
        let mut mixing_out = mixing();
        mixing_out.position = 105.0;
        assert_eq!(landing(&mixing_out, 2), Some(Landing::Mix { group: 2, from: 11, opened: None }));
    }

    #[test]
    fn a_mix_not_playing_yet_is_open_from_its_first_row() {
        let mut session = mixing();
        session.index = 0;
        let mix = segment(&session, 2).unwrap();
        assert_eq!(open_from(&session, 2, &mix), Some(0));
        assert_eq!(target(&session), Some(2), "the next mix to come");
        session.index = 4;
        assert_eq!(open_from(&session, 2, &mix), None, "played through");
        assert_eq!(target(&session), None);
    }
}
