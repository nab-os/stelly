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
//!
//! A pinned track stays where it is, see `Session::pins`: it is neither
//! dropped nor replaced, and a replan from before it plans a run that
//! arrives at it, see `keep_to`, it and what follows kept as they were. Fill
//! between does the same from a pinned track, or the one playing, to the
//! next pin, see `fill_between`.

use super::dj::{link, mix_now_from, soonest, Link, MixNowFrom, MIX_NOW_LEAD};
use super::dj_ways::{choose_way, cut_here, heard, how_to_choose, ranked, tempo_track, Choose};
use super::generate::{mix_failure, mix_rows, Generator, Mode, Pending, MIX_MINUTES_PER_TRACK};
use super::player::{edit_section, fill_rows, give_back_kept, pick_with_fill, place_at, put_next_undoable, queue_after, queue_section, remove_at, Player};
use super::side::title_for;
use crate::api::{MixBridge, MixPlan, MixSetRequest, MixWay, SET_STRETCH};
use crate::backend::backend;
use crate::backend::remote::Fill;
use crate::catalogue::RemoteTrack;
use crate::session::{Carry, GroupKind, MixSegment, Onward, Op, Pick, Session, Undo};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashSet;
use std::future::Future;
use stelly_core::mix_edit::{bridged, dropped, extended, first_change, inserted, joined, rewayed, split, started_after, unrepeated, way_to, Gap};

/// How many of a track's best ways out are asked for when looking for the
/// way into one track: enough to reach most of those within its tempo.
const WAYS: usize = 400;

/// A replan asks for a few tracks more than it needs, since what it repeats
/// of the queue is cut off.
const SPARE: usize = 3;

/// Whether the row at `row` holds a pinned track, see `Session::pins`.
pub fn pinned(session: &Session, row: usize) -> bool {
    session.queue.get(row).is_some_and(|track| session.pins.contains(&track.id))
}

/// The first row after `after_row` that holds a pinned track.
pub fn next_pin(session: &Session, after_row: usize) -> Option<usize> {
    (after_row + 1..session.queue.len()).find(|row| pinned(session, *row))
}

/// Why the row at `row` may not be dropped, when it may not: it is pinned.
pub fn drop_refused(session: &Session, row: usize) -> Option<String> {
    pinned(session, row).then(|| format!("{} is pinned: unpin it to drop it", name(session, session.queue[row].id)))
}

/// `sorted`, the rows still to come `upcoming` in a new order, with every
/// pinned row of `upcoming` back where it was and the others filling the
/// rest of the places in their sorted order.
pub fn pins_kept(upcoming: &[RemoteTrack], sorted: Vec<RemoteTrack>, pins: &[i64]) -> Vec<RemoteTrack> {
    let mut loose = sorted.into_iter().filter(|track| !pins.contains(&track.id));
    upcoming
        .iter()
        .filter_map(|track| if pins.contains(&track.id) { Some(track.clone()) } else { loose.next() })
        .collect()
}

/// What a replan of a mix asks the server for when a pinned track follows
/// the one it is kept to in the queue, and is a track of the mix after it:
/// a run from that track, `from`, to the pin, `to`, through as many tracks
/// as now lie between the two, none of them a track the queue holds up to
/// `from` or after the pin. `pin` is the pin's place in the mix, or in the
/// run when that is a mix of its own, see `FillInto::Rows`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToPin {
    pub from: i64,
    pub to: i64,
    pub between: usize,
    pub avoid: Vec<i64>,
    pub pin: usize,
}

/// What a replan of `mix` kept to its track at `keep` asks for, when a pin
/// of the mix follows that track, see `ToPin`.
fn to_pin(session: &Session, mix: &MixSegment, keep: usize) -> Option<ToPin> {
    let from = mix.cues.get(keep)?.track_id;
    let row = session.queue.iter().position(|track| track.id == from)?;
    run_between(session, mix, keep, row, next_pin(session, row)?)
}

/// A run of `mix` from its track at `keep`, at row `row`, to the track at
/// row `at`, when that is a track of the mix after it, see `ToPin`.
fn run_between(session: &Session, mix: &MixSegment, keep: usize, row: usize, at: usize) -> Option<ToPin> {
    let from = mix.cues.get(keep)?.track_id;
    let to = session.queue.get(at)?.id;
    let (pin, _) = mix.span_of(to).filter(|(pin, _)| *pin > keep)?;
    Some(ToPin { from, to, between: at.saturating_sub(row + 1), avoid: outside(session, row, at), pin })
}

/// The tracks the queue holds before the row at `row` or after the row at
/// `at`, each once: what a run between the two may not hold.
fn outside(session: &Session, row: usize, at: usize) -> Vec<i64> {
    let mut avoid: Vec<i64> = session.queue[..row].iter().chain(&session.queue[at + 1..]).map(|track| track.id).collect();
    avoid.sort_unstable();
    avoid.dedup();
    avoid
}

/// `kept`, then `run`, from kept's last track to `plan`'s track at `pin`,
/// then the rest of `plan` from the pin on as it was. `None` when `run` does
/// not run from the one to the other.
fn filled_to(kept: MixPlan, run: MixPlan, plan: &MixPlan, pin: usize) -> Option<MixPlan> {
    if pin >= plan.tracks.len() || run.tracks.last() != plan.tracks.get(pin) {
        return None;
    }
    let tail = MixPlan { tracks: plan.tracks[pin..].to_vec(), ways: plan.ways.get(pin..)?.to_vec(), ..MixPlan::default() };
    joined(joined(kept, run)?, tail)
}

/// The run `ask` wants, sounding like `like`, as the server plans it, or why
/// there is none.
async fn run_to(ask: ToPin, like: Option<String>) -> Result<MixPlan, String> {
    let (from, to) = (title_for(ask.from), title_for(ask.to));
    let answer = backend().mix_fill(ask.from, ask.to, ask.between, like, ask.avoid, SET_STRETCH).await.map_err(|err| mix_failure(ask.from, &err))?;
    run_of(answer, &from, &to)
}

/// The run the server came back with from `from` to `to`, or why there is
/// none: none within the stretch allowed, or either has no mix analysis.
fn run_of(answer: Fill, from: &str, to: &str) -> Result<MixPlan, String> {
    match answer {
        Fill::Plan(run) => Ok(run),
        Fill::NoWay => Err("no way there from here".into()),
        Fill::Unknown => Err(format!("{from} or {to} has no mix analysis yet")),
    }
}

/// What filling between two rows asks the server for, see `fill_ask`: the
/// run from the first to the pin, which sounds like `like`, the two named
/// `names`, and how it `lands`. Undone as `label`.
#[derive(Clone, Debug, PartialEq)]
pub struct FillAsk {
    pub lands: FillInto,
    pub like: Option<String>,
    pub run: ToPin,
    pub names: (String, String),
    pub label: String,
}

/// How a fill lands in the queue.
#[derive(Clone, Debug, PartialEq)]
pub enum FillInto {
    /// Both rows are tracks of mix `group`, `mix` as it is now: an edit of
    /// it, kept up to its track at `keep`, see `land`.
    Mix { group: u64, mix: MixSegment, keep: usize },
    /// The rows lie in different segments, or in none: a mix of its own in
    /// place of the rows strictly between rows `from` and `to`, see
    /// `Op::Fill`. `rows` are the tracks the queue holds from the one to the
    /// other, which must be there still when it lands.
    Rows { from: usize, to: usize, rows: Vec<i64> },
}

/// What filling from the row at `from_row` to the pinned row at `to_row`
/// asks for: a run arriving at the pin through as many tracks as now lie
/// between the two, at least one, none of them a track the queue holds
/// before the first or after the pin. When the two are tracks of one mix it
/// sounds like the mix, and from the track playing when that is already
/// mixing out, the run starts from the track it mixes into. Otherwise it is
/// a mix of its own, whatever segments lie between, sounding like the mix
/// the first is in, if any. Refused, saying why, when the second row is not
/// the next pin after the first, or the run would start from a track
/// already mixing out.
pub fn fill_ask(session: &Session, from_row: usize, to_row: usize) -> Result<FillAsk, String> {
    let (Some(first), Some(last)) = (session.queue.get(from_row), session.queue.get(to_row)) else {
        return Err("the queue changed meanwhile: try again".into());
    };
    let (from_title, to_title) = (name(session, first.id), name(session, last.id));
    if from_row < session.index || next_pin(session, from_row) != Some(to_row) {
        return Err(format!("{to_title} is not the next pin after {from_title}"));
    }
    let here = session.mixed(from_row).and_then(|here| Some((here.group, segment(session, here.group)?)));
    let like = here.as_ref().and_then(|(_, mix)| mix.like.clone());
    let within = here.filter(|(_, mix)| mix.span_of(first.id).is_some() && mix.span_of(last.id).is_some());
    let Some((group, mix)) = within else {
        if from_row == session.index && heard(session, from_row) {
            return Err(already_mixing_out(&from_title));
        }
        let between = (to_row - from_row - 1).max(1);
        let run = ToPin { from: first.id, to: last.id, between, avoid: outside(session, from_row, to_row), pin: between + 1 };
        let rows = session.queue[from_row..=to_row].iter().map(|track| track.id).collect();
        let label = format!("fill to {to_title} — the old rows come back ungrouped");
        return Ok(FillAsk { lands: FillInto::Rows { from: from_row, to: to_row, rows }, like, run, names: (from_title, to_title), label });
    };
    let (cue, _) = mix.span_of(first.id).expect("a track of the mix");
    let keep = open_from(session, group, &mix).map_or(cue, |open| cue.max(open));
    let kept = mix.cues.get(keep).map(|cue| cue.track_id);
    let row = kept.and_then(|id| session.queue.iter().position(|track| track.id == id)).filter(|row| *row < to_row);
    let Some(row) = row else {
        return Err(already_mixing_out(&from_title));
    };
    let Some(mut run) = run_between(session, &mix, keep, row, to_row) else {
        return Err(already_mixing_out(&from_title));
    };
    run.between = run.between.max(1);
    let names = (name(session, run.from), to_title.clone());
    Ok(FillAsk { lands: FillInto::Mix { group, mix, keep }, like, run, names, label: format!("fill to {to_title}") })
}

/// What the run the server `answer`ed for `ask` lands as, or why not: within
/// a mix, the mix with the run in place of its tracks between the two, the
/// pin and what follows it kept as they were; across segments, the run
/// itself, from the first to the pin, through as many tracks as were asked
/// for, the pin at its place in the run.
pub fn fill_plan(ask: &FillAsk, answer: Fill) -> Result<MixPlan, String> {
    let (from, to) = &ask.names;
    let run = run_of(answer, from, to)?;
    let astray = || format!("the new plan does not arrive at {to}");
    match &ask.lands {
        FillInto::Mix { mix, keep, .. } => filled_to(mix.plan().first(keep + 1), run, &mix.plan(), ask.run.pin).ok_or_else(astray),
        FillInto::Rows { .. } => {
            let arrives = run.tracks.len() == ask.run.pin + 1 && run.tracks.first() == Some(&ask.run.from) && run.tracks.last() == Some(&ask.run.to);
            arrives.then_some(run).ok_or_else(astray)
        }
    }
}

/// The tracks of `plan` between its first and its last, and the ways
/// between them: what a fill across segments puts in, the two either side
/// staying as they are.
fn inside(plan: MixPlan) -> MixPlan {
    let end = plan.tracks.len().saturating_sub(1);
    let tracks = plan.tracks.get(1..end).unwrap_or_default().to_vec();
    let ways = plan.ways.get(1..end.saturating_sub(1)).unwrap_or_default().to_vec();
    MixPlan { tracks, ways, ..MixPlan::default() }
}

/// The ways a fill across segments planned into its first track, out of
/// the row before it, and out of its last, into the pin, picked so that a
/// mixed queue mixes those two joins as planned, see `Session::picks`.
fn fill_picks(plan: &MixPlan) -> Vec<Pick> {
    let pick = |at: usize| Some(Pick { from: *plan.tracks.get(at)?, to: *plan.tracks.get(at + 1)?, way: Some(plan.ways.get(at)?.clone()) });
    let last = plan.ways.len().saturating_sub(1);
    let mut picks: Vec<Pick> = [0, last].into_iter().filter_map(pick).collect();
    picks.dedup();
    picks
}

/// Whether a fill across segments asked as `ask`, the run between planned
/// as `planned`, may still land in `session`: the rows it replaces and the
/// pin it arrives at as they were, the track playing not mixing out into
/// them, and none of `planned` queued outside them since. What the queue
/// gained otherwise, a track the endless queue topped up with after the
/// pin, leaves it to land.
pub fn fill_still(session: &Session, ask: &FillAsk, planned: &[i64]) -> Result<(), String> {
    let FillInto::Rows { from, to, .. } = ask.lands else { return Ok(()) };
    let now = fill_ask(session, from, to)?;
    let same = now.lands == ask.lands && (now.run.from, now.run.to, now.run.between, now.run.pin) == (ask.run.from, ask.run.to, ask.run.between, ask.run.pin);
    let outside = outside(session, from, to);
    let clear = !planned.iter().any(|track| outside.contains(track));
    (same && clear).then_some(()).ok_or_else(|| "the queue changed meanwhile: try again".into())
}

/// The next pin after the row at `row`, when filling from it there may be
/// asked for, see `fill_ask`: from a pinned row, or the track playing.
pub fn fill_offer(session: &Session, row: usize) -> Option<usize> {
    if row < session.index || !(row == session.index || pinned(session, row)) {
        return None;
    }
    next_pin(session, row).filter(|to| fill_ask(session, row, *to).is_ok())
}

/// `fill_offer` for this device's session.
pub fn fillable(player: Player, row: usize) -> Option<usize> {
    fill_offer(&player.peek_session(), row)
}

/// Plan the tracks between the row at `from_row`, pinned or the track
/// playing, and the next pin, at `to_row`, anew so that the queue arrives at
/// the pin, see `fill_ask`. Within one mix it is rendered and landed as
/// every edit of a mix is, see `land`, undone as "fill to" the pin. Across
/// segments the tracks between are rendered as a mix of their own and put in
/// place of the rows between, see `player::fill_rows`, undone with the old
/// rows back ungrouped. Refused with "no way there from here" when the
/// server finds no run there within the stretch allowed, and when the queue
/// changed meanwhile, the queue left as it was.
pub async fn fill_between(player: Player, from_row: usize, to_row: usize) -> Result<(), String> {
    let ask = fill_ask(&player.peek_session(), from_row, to_row)?;
    let run = &ask.run;
    let answer = backend()
        .mix_fill(run.from, run.to, run.between, ask.like.clone(), run.avoid.clone(), SET_STRETCH)
        .await
        .map_err(|err| mix_failure(run.from, &err))?;
    let plan = fill_plan(&ask, answer)?;
    match &ask.lands {
        FillInto::Mix { group, mix, .. } => land(player, *group, mix, plan, Some(ask.label.clone())).await,
        FillInto::Rows { from, to, .. } => {
            let picks = fill_picks(&plan);
            let (tracks, mix) = rendered(player, inside(plan), None, ask.like.clone()).await?;
            fill_still(&player.peek_session(), &ask, &tracks.iter().map(|track| track.id).collect::<Vec<_>>())?;
            fill_rows(player, *from, *to, tracks, GroupKind::Mix(mix), ask.label.clone());
            if player.peek_session().mixed {
                pick_with_fill(player, picks);
            }
            Ok(())
        }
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
    target(&player.session()).is_some()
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
    let session = player.peek_session();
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
            edit(player, generator, onward.navigation.unwrap_or(group), doing, plan, None, None);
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
    generator.pending.set(Some(Pending { mode: Mode::Mix, what, doing, image, failed: false }));
    player.queue_open.set(true);
    spawn_forever(async move {
        let done = async {
            let rest = set_from(from, like.clone(), count).await?;
            let plan = started_after(rest, &taken, count).ok_or_else(|| format!("nothing new mixes well enough from {after}"))?;
            let mut pending = generator.pending;
            if let Some(pending) = pending.write().as_mut() {
                pending.doing = "rendering it…".into();
            }
            let (tracks, mix) = rendered(player, plan, None, like).await?;
            queue_after(player, group, tracks, GroupKind::Mix(mix));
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
/// `otherwise` is done when it fails, a drop's plain removal. With a
/// `label` the edit can be undone, see `player::edit_section`.
fn edit(
    player: Player,
    generator: Generator,
    group: u64,
    doing: String,
    plan: impl Future<Output = Result<MixPlan, String>> + 'static,
    otherwise: Option<Box<dyn FnOnce(Player)>>,
    label: Option<String>,
) {
    let mut generator = generator;
    let mut player = player;
    let Some(old) = segment(&player.peek_session(), group) else { return };
    generator.status.set(None);
    generator.failed.set(false);
    generator.about.set(Some(group));
    generator.busy.set(true);
    let what = match &old.like {
        Some(like) => format!("Mix · {} → “{like}”", old.from),
        None => format!("Mix · {}", old.from),
    };
    let image = old.cues.first().and_then(|cue| super::side::cover_for(cue.track_id));
    generator.pending.set(Some(Pending { mode: Mode::Mix, what, doing, image, failed: false }));
    player.queue_open.set(true);
    spawn_forever(async move {
        let done = async {
            let plan = plan.await?;
            let mut pending = generator.pending;
            if let Some(pending) = pending.write().as_mut() {
                pending.doing = "rendering it…".into();
            }
            land(player, group, &old, plan, label).await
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
/// what is being heard. With a `label` it can be undone.
async fn land(player: Player, group: u64, old: &MixSegment, plan: MixPlan, label: Option<String>) -> Result<(), String> {
    let Some(changed) = first_change(&old.plan(), &plan) else {
        return Err("the mix came out as it was".into());
    };
    let (rows, mix) = rendered(player, plan, Some(old.from.clone()), old.like.clone()).await?;

    let session = player.peek_session();
    if segment(&session, group).is_none_or(|now| now.key != old.key) {
        return Err("the mix was changed meanwhile: try again".into());
    }
    if open_from(&session, group, old).is_some_and(|open| open > changed) {
        return Err(format!("the mix has already moved on past {}", name(&session, old.cues[changed].track_id)));
    }
    let played = played(&session);
    let tracks: Vec<RemoteTrack> = rows.into_iter().filter(|track| !played.contains(&track.id)).collect();
    let kind = GroupKind::Mix(mix);
    match label {
        Some(label) => edit_section(player, tracks, kind, group, label),
        None => queue_section(player, tracks, kind, Some(group)),
    }
    Ok(())
}

/// `plan` rendered by the server as a mix segment called `from`, its first
/// track's title when `None`, sounding like `like`, with its rows.
async fn rendered(player: Player, plan: MixPlan, from: Option<String>, like: Option<String>) -> Result<(Vec<RemoteTrack>, MixSegment), String> {
    let first = plan.tracks.first().copied().unwrap_or_default();
    let render = backend().mix_render(&plan).await.map_err(|err| mix_failure(first, &err))?;
    let known = player.queue.peek().clone();
    let rows = mix_rows(&plan.tracks, &known).await;
    let from = from.unwrap_or_else(|| rows.first().map(|track| track.title.clone()).unwrap_or_default());
    let mix = MixSegment { from, like, key: render.key, stream: render.stream, seconds: render.seconds, cues: render.tracks, ways: plan.ways };
    Ok((rows, mix))
}

/// Keep mix `group` as it is up to `track_id` and plan the rest anew from
/// it, as many tracks as followed it. Kept to the track the stream is on,
/// or the one after when that is already mixing out into it. When a track
/// of the mix after it is pinned, the first such is arrived at instead, by a
/// run through as many tracks as now lie between the two, the pin and what
/// follows it kept as they were; refused when the server finds no run there
/// within the stretch allowed.
pub fn keep_to(player: Player, generator: Generator, group: u64, track_id: i64) {
    let session = player.peek_session();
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
    let label = format!("replan from {}", name(&session, from));
    if let Some(ask) = to_pin(&session, &mix, keep) {
        let (from_title, pin_title) = (name(&session, from), name(&session, ask.to));
        if ask.between == 0 {
            say(generator, group, format!("nothing between {from_title} and {pin_title}, pinned, to plan anew"));
            return;
        }
        let doing = format!("planning from {from_title} up to {pin_title}…");
        let plan = async move {
            let pin = ask.pin;
            let run = run_to(ask, mix.like.clone()).await?;
            filled_to(mix.plan().first(keep + 1), run, &mix.plan(), pin).ok_or_else(|| format!("the new plan does not arrive at {pin_title}"))
        };
        edit(player, generator, group, doing, plan, None, Some(label));
        return;
    }
    let mut taken = played(&session);
    taken.extend(mix.tracks()[..=keep].iter().copied());
    let doing = format!("planning on from {}…", name(&session, from));
    let plan = async move {
        let rest = planned_on(&mix, from, after, &taken).await?;
        joined(mix.plan().first(keep + 1), rest).ok_or_else(|| "the new plan does not start where the mix was kept to".to_string())
    };
    edit(player, generator, group, doing, plan, None, Some(label));
}

/// Mix `track` into the mix playing, or the next one to come, right after
/// the track it is on, see the module's comment.
pub fn add_to_mix(player: Player, generator: Generator, track: RemoteTrack) {
    let Some(group) = target(&player.peek_session()) else { return };
    mix_in(player, generator, group, track);
}

/// Mix `track` into mix `group` right after the track it is on: what
/// `add_to_mix` does to the mix it finds, and the queue's strip of what to
/// mix next to the mix playing.
pub fn mix_in(player: Player, generator: Generator, group: u64, track: RemoteTrack) {
    let session = player.peek_session();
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
    // When the rest is planned anew from it, a pin of the mix after the
    // track it goes in after is arrived at, the tracks between as many.
    let to_pin = to_pin(&session, &mix, anchor).map(|ask| {
        let mut avoid = ask.avoid.clone();
        avoid.push(from);
        ToPin { from: track.id, avoid, ..ask }
    });
    generator.status.set(None);
    let doing = format!("mixing {title} in after {from_title}…");
    let label = format!("mix in {title}");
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
            // It goes nowhere the mix went: the rest goes on from it, up to
            // a pin when there is one.
            None => {
                let with = inserted(kept, anchor, into, None).ok_or_else(|| format!("{title} could not be put in"))?;
                if let Some(ask) = to_pin {
                    let pin = ask.pin;
                    let run = run_to(ask, mix.like.clone()).await?;
                    return filled_to(with, run, &mix.plan(), pin).ok_or_else(|| "the new plan does not arrive at the pinned track".to_string());
                }
                taken.insert(id);
                let rest = planned_on(&mix, id, mix.cues.len() - anchor - 1, &taken).await?;
                joined(with, rest).ok_or_else(|| "the new plan does not start from the added track".to_string())
            }
        }
    };
    edit(player, generator, group, doing, plan, None, Some(label));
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
/// when it is a track of one still to come, else as any row is. Refused,
/// saying so, when it is pinned.
pub fn remove_row(player: Player, generator: Generator, row: usize) {
    let session = player.peek_session();
    if let Some(refused) = drop_refused(&session, row) {
        let segment = session.queue.get(row).and_then(|track| session.group_of(track.id)).map_or(0, |group| group.id);
        say(generator, segment, refused);
        return;
    }
    let Some((group, mix, cue)) = droppable(&session, row) else {
        if let Some(track) = session.queue.get(row) {
            remove_at(player, row, format!("drop {}", track.title));
        }
        return;
    };
    let dropping = mix.cues[cue].track_id;
    let label = format!("drop {}", name(&session, dropping));
    let plain = label.clone();
    // Taken out plainly when the edit fails, by track, since the rows may
    // have moved by then.
    let otherwise: Box<dyn FnOnce(Player)> = Box::new(move |player: Player| {
        let at = player.queue.peek().iter().position(|track| track.id == dropping);
        if let Some(at) = at.filter(|at| *at > *player.index.peek()) {
            remove_at(player, at, plain);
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
    // When the two either side do not mix, a pin of the mix after it is
    // arrived at from the one before, the tracks between one fewer.
    let to_pin = cue.checked_sub(1).and_then(|before| to_pin(&session, &mix, before)).map(|ask| {
        let mut avoid = ask.avoid.clone();
        avoid.push(dropping);
        ToPin { between: ask.between.saturating_sub(1), avoid, ..ask }
    });
    let plan = async move {
        let (Some(before), Some(after)) = (cue.checked_sub(1).map(|k| mix.cues[k].track_id), mix.cues.get(cue + 1)) else {
            // The first or the last: cut off, with nothing to mix across.
            return dropped(mix.plan(), cue, None).ok_or_else(|| "it could not be dropped".to_string());
        };
        let across = ways_out(before).await?.and_then(|ways| way_to(&ways, after.track_id));
        match across {
            Some(across) => dropped(mix.plan(), cue, Some(across)).ok_or_else(|| "it could not be dropped".to_string()),
            // The two either side do not mix: on anew from the one before,
            // up to a pin when there is one.
            None => {
                if let Some(ask) = to_pin {
                    let pin = ask.pin;
                    let run = run_to(ask, mix.like.clone()).await?;
                    return filled_to(mix.plan().first(cue), run, &mix.plan(), pin).ok_or_else(|| "the new plan does not arrive at the pinned track".to_string());
                }
                let rest = planned_on(&mix, before, mix.cues.len() - cue - 1, &taken).await?;
                joined(mix.plan().first(cue), rest).ok_or_else(|| "the new plan does not start where the mix was kept to".to_string())
            }
        }
    };
    edit(player, generator, group, doing, plan, Some(otherwise), Some(label));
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
/// and not pinned, for a replacement; a track not played, following the plan, not mixing
/// out yet, for one put in after it.
fn gap_of(session: &Session, group: u64, mix: &MixSegment, spot: Spot) -> Option<Gap> {
    let row = session.queue.iter().position(|track| track.id == spot.track())?;
    if matches!(spot, Spot::Replace(_)) && pinned(session, row) {
        return None;
    }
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
    let session = player.peek_session();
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

/// A spot among the queue's plain rows: in place of a row still to come
/// and not pinned, between the row before it and the one after; or after the track playing
/// or one to come, between it and the next row. The tracks either side are
/// what is weighed, whatever their segments, and a pick may be no track the
/// queue holds, since a queue never holds one twice.
pub fn plain_opening(session: &Session, spot: Spot) -> Option<Opening> {
    let row = session.queue.iter().position(|track| track.id == spot.track())?;
    if matches!(spot, Spot::Replace(_)) && pinned(session, row) {
        return None;
    }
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
    let session = player.peek_session();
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
        let label = match spot {
            Spot::Replace(old) => format!("replace {}", name(&session, old)),
            Spot::After(_) => format!("put in {}", track.title),
        };
        place_at(player, track, at, replace, label);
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
    let session = player.peek_session();
    let (group, replace, _) = picks_under(&session, row..row + 1).pop().flatten()?;
    replace.then(|| (group, session.queue[row].id))
}

/// The mix and the track of the row at `row`, when a track can be picked to
/// go in after it, between it and the next: for its menu.
pub fn insertable(player: Player, row: usize) -> Option<(u64, i64)> {
    let session = player.peek_session();
    let here = session.mixed(row)?;
    let mix = segment(&session, here.group)?;
    let id = session.queue.get(row)?.id;
    gap_of(&session, here.group, &mix, Spot::After(id)).map(|_| (here.group, id))
}

/// Put `bridge`'s track in mix `group` at `spot`, by its ways, the picker
/// having been opened with `opened`: unless the mix has changed around the
/// spot since, or moved on into it.
pub fn fill(player: Player, generator: Generator, group: u64, spot: Spot, opened: &Opening, bridge: MixBridge) {
    let session = player.peek_session();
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
    let label = match spot {
        Spot::Replace(old) => format!("replace {}", name(&session, old)),
        Spot::After(_) => format!("put in {title}"),
    };
    edit_plan(player, generator, group, doing, plan, label);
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
/// fails. A blend changed is the same way with another `blend`. It can be
/// undone as `label`.
pub async fn reway(player: Player, group: u64, at: usize, way: MixWay, label: String) -> Result<(), String> {
    let session = player.peek_session();
    let (old, plan) = reway_plan(&session, group, at, way)?;
    land(player, group, &old, plan, Some(label)).await
}

/// What a way chosen into track `to` is undone as.
pub fn way_label(session: &Session, to: i64) -> String {
    format!("way into {}", name(session, to))
}

/// `reway` as the other edits of a mix are run, the pending card saying
/// what it is doing meanwhile and the mix's card any failure, see `edit`.
pub fn reway_in(player: Player, generator: Generator, group: u64, at: usize, way: MixWay, label: String) {
    let session = player.peek_session();
    match reway_plan(&session, group, at, way) {
        Ok((old, plan)) => {
            let doing = format!("mixing {} by the way chosen…", name(&session, old.cues[at].track_id));
            edit_plan(player, generator, group, doing, plan, label);
        }
        Err(message) => say(generator, group, message),
    }
}

/// How many ways into the next Mix now asks for, each out of another phrase,
/// the soonest first: more than it needs, as the playing track goes on past
/// the first while the button waits.
const MIX_NOW_WAYS: usize = 20;

/// The ways Mix now chooses among from `from` in `session`: the best out of
/// each phrase of the one playing into the next track, soonest first, at
/// the tempo of the run it is in, out of it `MIX_NOW_LEAD` ahead of where it
/// has got to or more.
pub async fn mix_now_ways(session: &Session, from: &MixNowFrom) -> Result<Vec<MixWay>, String> {
    let tempo = tempo_track(session, from.row);
    let (ways, _) = ranked(from.from, from.to, tempo, Some(from.position + MIX_NOW_LEAD), true, MIX_NOW_WAYS).await?;
    Ok(ways)
}

/// Bring the track after the one playing in at the soonest way out of it
/// that can still be rendered in time, see `dj::soonest`: of the ways into
/// it at the tempo of the run it plays in, out of it `MIX_NOW_LEAD` ahead
/// or more. The way goes in as a way chosen does, see `dj_ways::choose_way`,
/// and is undone as "mix now". Refused, saying why, when nothing follows the
/// track playing, it is already mixing out, nothing goes out soon enough or
/// sooner than it does by now, or the queue is not mixed.
pub async fn mix_now(player: Player) -> Result<(), String> {
    let at = |session: &Session| mix_now_from(session).map_err(|not| not.to_string())?.ok_or_else(|| "the queue is not mixed: turn it mixed to mix the next track in".to_string());
    let session = player.session();
    let asked = at(&session)?;
    let ways = mix_now_ways(&session, &asked).await?;
    // The track playing has gone on while the ways were weighed: the
    // soonest from where it has got to.
    let now = at(&player.session())?;
    if (now.row, now.from, now.to) != (asked.row, asked.from, asked.to) {
        return Err("the queue changed meanwhile: try again".into());
    }
    let way = soonest(&ways, now.position, MIX_NOW_LEAD, now.current.as_ref()).map_err(|not| not.to_string())?;
    choose_way(player, now.row, way, Some("mix now".into()));
    Ok(())
}

/// What back to native is undone as.
const NATIVE: &str = "back to native";

/// Where back to native ends the run the row at `row` plays in: the gap
/// after it, or after the next when its way out is already being heard.
/// Refused when nothing follows, or when that gap is not mixed, the run
/// ending there already.
pub fn native_gap(session: &Session, row: usize) -> Result<usize, String> {
    let gap = if heard(session, row) { row + 1 } else { row };
    match link(session, gap) {
        Some(Link::Mixed(_)) => Ok(gap),
        Some(_) => Err(format!("the run ends after {} already", name(session, session.queue[gap].id))),
        None => Err(format!("nothing follows {}", session.queue.get(gap).map_or_else(String::new, |track| name(session, track.id)))),
    }
}

/// Bring the run the row at `row` plays in back to its tracks' own tempos:
/// end it at the gap `native_gap` finds, cutting into the next track, which
/// starts a run of its own at its own tempo, as a render plays at its first
/// track's. In a mixed queue that is a cut picked there, see
/// `dj_ways::cut_here`. In a mix segment the mix is split there: the tracks
/// up to the gap stay the mix, rendered and landed as every edit is, see
/// `land`, and the rest are rendered as a mix of their own queued right
/// after it. Undone as "back to native", the head's edit only: undone, the
/// mix takes its tracks back from the one queued after it.
pub async fn back_to_native(player: Player, row: usize) -> Result<(), String> {
    let session = player.session();
    let gap = native_gap(&session, row)?;
    match how_to_choose(&session, gap) {
        Choose::Pick => cut_here(player, gap, Some(NATIVE.into())),
        Choose::Reway { group, at } => split_off(player, group, at).await,
    }
}

/// Mix `group` cut in two after its track at `at`, the rest queued after it
/// as a mix of its own, see `back_to_native`, with the pins and picks its
/// tracks had, see `kept_through_split`. Refused when the way out of that
/// track is already being heard.
async fn split_off(player: Player, group: u64, at: usize) -> Result<(), String> {
    let session = player.peek_session();
    let old = segment(&session, group).ok_or_else(|| "the mix is no longer queued".to_string())?;
    let Some(cue) = old.cues.get(at) else {
        return Err("the mix was changed meanwhile: try again".into());
    };
    if open_from(&session, group, &old).is_none_or(|open| open > at) {
        return Err(already_mixing_out(&name(&session, cue.track_id)));
    }
    let (head, tail) = split(old.plan(), at).ok_or_else(|| "the mix was changed meanwhile: try again".to_string())?;
    let kept = kept_through_split(&session, &tail.tracks, cue.track_id);
    let (tracks, mix) = rendered(player, tail, None, old.like.clone()).await?;
    land(player, group, &old, head, Some(NATIVE.into())).await?;
    queue_after(player, group, tracks, GroupKind::Mix(mix));
    for op in kept {
        give_back_kept(player, op);
    }
    Ok(())
}

/// What the tracks `tail` of a mix split after `cut` had of the listener's,
/// as ops that give it back: their pins, and the ways picked into or out of
/// them, but the one across the cut, which back to native cuts. The head's
/// edit takes the tail out of the queue, and so forgets them, before it is
/// queued again.
fn kept_through_split(session: &Session, tail: &[i64], cut: i64) -> Vec<Op> {
    let pins = session.pins.iter().filter(|track| tail.contains(track)).map(|&track| Op::Pin { track, on: true });
    let across = (cut, tail.first().copied().unwrap_or_default());
    let picks = session
        .picks
        .iter()
        .filter(|pick| (tail.contains(&pick.from) || tail.contains(&pick.to)) && (pick.from, pick.to) != across)
        .map(|pick| Op::Pick { pick: pick.clone() });
    pins.chain(picks).collect()
}

/// Run an edit of mix `group` whose plan is already made, see `edit`, which
/// can be undone as `label`.
pub fn edit_plan(player: Player, generator: Generator, group: u64, doing: String, plan: MixPlan, label: String) {
    edit(player, generator, group, doing, async move { Ok(plan) }, None, Some(label));
}

/// Put `track` next, as a track's *Play next* and the DJ view's shelf do:
/// into the mix the track playing is a track of, right after it, see
/// `mix_in`, so that the mix stays one stream; anywhere else as a plain play
/// next, which joins the segment playing, see `Op::PlayNext`, and which a
/// mixed queue then mixes.
pub fn put_next(player: Player, generator: Generator, track: RemoteTrack) {
    let session = player.peek_session();
    match session.mixed(session.index) {
        Some(here) => mix_in(player, generator, here.group, track),
        None => {
            let label = put_next_label(&track.title);
            put_next_undoable(player, track, label);
        }
    }
}

/// What a plain put next is undone as: not mixed in, as a track put into
/// the mix playing is, but put next.
fn put_next_label(title: &str) -> String {
    format!("put next {title}")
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
    let session = player.peek_session();
    let Some(landing) = landing(&session, at) else { return };
    let near = session.group_of(session.queue[at - 1].id).map_or(0, |group| group.id);
    if session.queue.iter().any(|queued| queued.id == track.id) {
        say(generator, near, format!("{} is in the queue already", track.title));
        return;
    }
    match landing {
        Landing::Plain => {
            let label = format!("put in {}", track.title);
            place_at(player, track, at, false, label);
        }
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

/// How to undo `op`, labelled `label`, worked out from `session` as it is
/// just before `op` is applied, see `Undo`: `None` when `op` would change
/// nothing, or is not an edit that is undone, or what it changed cannot be
/// put back, the track playing or one played. Undone, the rows still to
/// come are all back where they were, a track a mix took in from further on
/// too, with the ways picked into and out of them and their pins, and a
/// track the edit took out of the crate back in it.
pub fn undo_of(session: &Session, op: &Op, label: String) -> Option<Undo> {
    let after = applied(session, std::slice::from_ref(op))?;
    if (&after.queue, &after.groups, &after.picks, &after.pins) == (&session.queue, &session.groups, &session.picks, &session.pins) {
        return None;
    }
    let mut undo = match op {
        Op::Section { replace: Some(group), .. } => inverse_of_section(session, &after, *group, label),
        Op::Place { at, replace, .. } => inverse_of_place(session, &after, *at, *replace, label)?,
        Op::PlayNext { tracks, group: None } if tracks.len() == 1 && !session.queue.is_empty() => {
            let id = tracks[0].id;
            if session.queue.iter().any(|track| track.id == id) {
                return None;
            }
            let at = after.queue.iter().position(|track| track.id == id)?;
            Undo { label, ops: vec![Op::Remove { at }], expect: vec![(at, id)] }
        }
        Op::Remove { at } => inverse_of_remove(session, *at, label)?,
        Op::Fill { from, to, .. } => inverse_of_fill(session, &after, *from, *to, label)?,
        Op::Pick { pick } => inverse_of_pick(session, pick.from, pick.to, label),
        Op::Unpick { from, to } => inverse_of_pick(session, *from, *to, label),
        Op::Picks { picks } => inverse_of_picks(session, picks.iter().map(|pick| (pick.from, pick.to)), label),
        Op::Unpicks { pairs } => inverse_of_picks(session, pairs.iter().copied().filter(|&(from, to)| session.picks.iter().any(|pick| (pick.from, pick.to) == (from, to))), label),
        Op::Pin { track, on } => Undo { label, ops: vec![Op::Pin { track: *track, on: !on }], expect: Vec::new() },
        _ => return None,
    };
    let mut back = applied(&after, &undo.ops)?;
    for (at, track) in session.queue.iter().enumerate().skip(session.index + 1) {
        if !back.queue.iter().any(|held| held.id == track.id) {
            let (put, rows) = put_back(&back, session, &after, at)?;
            back = applied(&back, std::slice::from_ref(&put))?;
            undo.ops.push(put);
            expect_too(&mut undo.expect, rows);
        }
    }
    for pick in session.picks.iter().filter(|pick| !back.picks.contains(pick)) {
        undo.ops.push(Op::Pick { pick: pick.clone() });
    }
    for &track in session.pins.iter().filter(|track| !back.pins.contains(track)) {
        undo.ops.push(Op::Pin { track, on: true });
    }
    // A track the edit took out of the crate, by queueing it, goes back in
    // once its row is out again.
    for track in session.crate_tracks.iter().filter(|track| !after.crate_tracks.iter().any(|kept| kept.id == track.id)) {
        undo.ops.push(Op::Crate { track: track.clone() });
    }
    Some(undo)
}

/// `session` with `ops` applied one after the other, each against the queue
/// the one before left: `None` when one is stale.
fn applied(session: &Session, ops: &[Op]) -> Option<Session> {
    let mut session = session.clone();
    for op in ops {
        session.apply(op.clone(), session.queue_version, 0).ok()?;
    }
    Some(session)
}

/// How to undo an edit of mix `group`, `session` before it and `after` it:
/// the mix as it was, its rows still to come, put back in place of the
/// edit's, which must still be where the edit left them.
pub fn inverse_of_section(session: &Session, after: &Session, group: u64, label: String) -> Undo {
    let (tracks, kind) = match session.groups.iter().find(|candidate| candidate.id == group) {
        Some(old) => (to_come(session, |id| old.tracks.contains(&id)).into_iter().map(|(_, track)| track).collect(), old.kind.clone()),
        None => (Vec::new(), GroupKind::Added),
    };
    let left = after.groups.iter().find(|candidate| candidate.id == group).map(|new| new.tracks.clone()).unwrap_or_default();
    let expect = to_come(after, |id| left.contains(&id)).into_iter().map(|(row, track)| (row, track.id)).collect();
    Undo { label, ops: vec![Op::Section { tracks, kind, replace: Some(group) }], expect }
}

/// The rows of `session` still to come whose track is `of` a set, by row.
fn to_come(session: &Session, of: impl Fn(i64) -> bool) -> Vec<(usize, RemoteTrack)> {
    session.queue.iter().cloned().enumerate().skip(session.index + 1).filter(|(_, track)| of(track.id)).collect()
}

/// How to undo a track picked by hand put in at row `at`, `session` before
/// and `after`: the row it replaced put back, or it taken out again.
pub fn inverse_of_place(session: &Session, after: &Session, at: usize, replace: bool, label: String) -> Option<Undo> {
    let new = after.queue.get(at)?.id;
    let ops = if replace {
        vec![Op::Place { track: session.queue.get(at)?.clone(), at, replace: true }]
    } else {
        vec![Op::Remove { at }]
    };
    Some(Undo { label, ops, expect: vec![(at, new)] })
}

/// How to undo taking out the row at `at`, still to come, of `session`: put
/// back between the rows that were either side of it, in its segment, see
/// `put_back`.
pub fn inverse_of_remove(session: &Session, at: usize, label: String) -> Option<Undo> {
    if at <= session.index {
        return None;
    }
    let after = applied(session, &[Op::Remove { at }])?;
    let mut expect = vec![(at - 1, session.queue[at - 1].id)];
    expect.extend(session.queue.get(at + 1).map(|next| (at, next.id)));
    let (put, rows) = put_back(&after, session, &after, at)?;
    expect_too(&mut expect, rows);
    Some(Undo { label, ops: vec![put], expect })
}

/// How to undo a fill between rows `from` and `to` of `session`, `after`
/// it: the rows it replaced put back between the two as plain rows, joining
/// the segment of the first, their old grouping not restored. The two and
/// the fill's rows between must still be where the fill left them.
fn inverse_of_fill(session: &Session, after: &Session, from: usize, to: usize, label: String) -> Option<Undo> {
    let old = session.queue.get(from + 1..to)?.to_vec();
    let pin = session.queue.get(to)?.id;
    let to = from + 1 + after.queue.get(from + 1..)?.iter().position(|track| track.id == pin)?;
    let expect = after.queue[from..=to].iter().enumerate().map(|(row, track)| (from + row, track.id)).collect();
    Some(Undo { label, ops: vec![Op::Fill { from, to, tracks: old, kind: None }], expect })
}

/// Add `rows` to what an undo expects, each row once.
fn expect_too(expect: &mut Vec<(usize, i64)>, rows: Vec<(usize, i64)>) {
    for row in rows {
        if !expect.contains(&row) {
            expect.push(row);
        }
    }
    expect.sort_unstable();
}

/// How to put the track at row `at` of `before` back into `now`, which has
/// lost it, at that row and in the segment it was in. Put in plainly, it
/// joins the segment of the row before it; when that is not its own, it goes
/// back with the rest of its segment's rows still to come, when that puts
/// it there. Since that puts back every one of those rows, the segment's
/// rows still to come in `edited`, the session the edit left, are given too,
/// for the undo to expect as they are.
fn put_back(now: &Session, before: &Session, edited: &Session, at: usize) -> Option<(Op, Vec<(usize, i64)>)> {
    let track = before.queue.get(at)?;
    let own = before.group_of(track.id).map(|group| group.id);
    let restores = |op: &Op| {
        applied(now, std::slice::from_ref(op)).is_some_and(|back| {
            back.queue.get(at).is_some_and(|held| held.id == track.id) && back.group_of(track.id).map(|group| group.id) == own
        })
    };
    let place = Op::Place { track: track.clone(), at, replace: false };
    if restores(&place) {
        return Some((place, Vec::new()));
    }
    let Some(group) = before.group_of(track.id) else { return Some((place, Vec::new())) };
    let section = Op::Section {
        tracks: to_come(before, |id| group.tracks.contains(&id)).into_iter().map(|(_, track)| track).collect(),
        kind: group.kind.clone(),
        replace: Some(group.id),
    };
    if !restores(&section) {
        return Some((place, Vec::new()));
    }
    let left = edited.groups.iter().find(|candidate| candidate.id == group.id).map(|left| left.tracks.clone()).unwrap_or_default();
    let rows = to_come(edited, |id| left.contains(&id)).into_iter().map(|(row, track)| (row, track.id)).collect();
    Some((section, rows))
}

/// How to undo a change of the way picked from `from` into `to` of
/// `session`: the pick it had put back, or none.
pub fn inverse_of_pick(session: &Session, from: i64, to: i64, label: String) -> Undo {
    let op = match session.picks.iter().find(|pick| (pick.from, pick.to) == (from, to)) {
        Some(pick) => Op::Pick { pick: pick.clone() },
        None => Op::Unpick { from, to },
    };
    Undo { label, ops: vec![op], expect: Vec::new() }
}

/// How to undo picking or unpicking the ways between the pairs `pairs`:
/// the picks there were put back, and those there were none for given back
/// to the mixer's own choice. An unpicking names only the pairs it took a
/// pick from.
pub fn inverse_of_picks(session: &Session, pairs: impl Iterator<Item = (i64, i64)>, label: String) -> Undo {
    let (mut picks, mut unpicks) = (Vec::new(), Vec::new());
    for (from, to) in pairs {
        match session.picks.iter().find(|pick| (pick.from, pick.to) == (from, to)) {
            Some(pick) => picks.push(pick.clone()),
            None => unpicks.push((from, to)),
        }
    }
    let mut ops = Vec::new();
    if !picks.is_empty() {
        ops.push(Op::Picks { picks });
    }
    if !unpicks.is_empty() {
        ops.push(Op::Unpicks { pairs: unpicks });
    }
    Undo { label, ops, expect: Vec::new() }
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
    use crate::session::Pick;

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

    fn apply(session: &mut Session, op: Op) {
        let version = session.queue_version;
        session.apply(op, version, 0).unwrap();
    }

    /// Edit `session` by `op`, undoable as `undo_of` makes it, then undo it.
    fn edit_and_undo(session: &mut Session, op: Op, label: &str) -> Undo {
        let undo = undo_of(session, &op, label.into()).expect("undoable");
        let kept = session.undo.len();
        apply(session, Op::Edit { edit: Box::new(op), undo: undo.clone() });
        assert_eq!(session.undo.len(), kept + 1, "kept to undo");
        apply(session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some(format!("undone: {label}").as_str()));
        undo
    }

    /// Mix 2 of `mixing` planned anew as `tracks`, each into the next.
    fn replanned(tracks: &[i64], key: &str) -> MixSegment {
        let mut mix = segment(&mixing(), 2).unwrap();
        mix.key = key.into();
        mix.cues.retain(|cue| tracks.contains(&cue.track_id));
        mix.ways = tracks[1..].iter().map(|&to| MixWay { to, ..MixWay::default() }).collect();
        mix
    }

    fn rows(tracks: &[i64]) -> Vec<RemoteTrack> {
        tracks.iter().map(|&id| RemoteTrack { id, ..RemoteTrack::default() }).collect()
    }

    #[test]
    fn undoing_a_drop_puts_the_row_and_its_mix_back() {
        let mut session = mixing();
        let before = session.clone();
        let op = Op::Section { tracks: rows(&[11, 13]), kind: GroupKind::Mix(replanned(&[11, 13], "without 12")), replace: Some(2) };
        let undo = edit_and_undo(&mut session, op, "drop 12");
        // The rows the drop left, which must still be there to undo it.
        assert_eq!(undo.expect, vec![(2, 13)]);
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.groups, before.groups);

        // A row of no mix: put back where it was, between the same two.
        let mut session = mixing();
        let undo = undo_of(&session, &Op::Remove { at: 4 }, "drop 5".into()).unwrap();
        assert_eq!(undo.expect, vec![(3, 13)]);
        let mut session2 = mixing();
        session2.queue.push(RemoteTrack { id: 6, ..RemoteTrack::default() });
        let undo = undo_of(&session2, &Op::Remove { at: 4 }, "drop 5".into()).unwrap();
        assert_eq!(undo.expect, vec![(3, 13), (4, 6)]);
        edit_and_undo(&mut session, Op::Remove { at: 4 }, "drop 5");
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.groups, before.groups);
        // Nothing is undone of the track playing, or a row played.
        assert_eq!(undo_of(&session, &Op::Remove { at: 1 }, "drop 11".into()), None);
        assert_eq!(undo_of(&session, &Op::Remove { at: 0 }, "drop 1".into()), None);
    }

    /// `mixing` with 6 and 7 after it, a segment of their own.
    fn with_six_and_seven() -> Session {
        let mut session = mixing();
        session.queue.extend(rows(&[6, 7]));
        session.groups.push(crate::session::Group { id: 3, kind: GroupKind::Added, tracks: vec![6, 7], continued: false });
        session
    }

    #[test]
    fn undoing_the_drop_of_a_segments_first_row_puts_it_back_in_its_segment() {
        let mut session = with_six_and_seven();
        let before = session.clone();
        edit_and_undo(&mut session, Op::Remove { at: 5 }, "drop 6");
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.groups, before.groups);
        // Its segment's last row goes back after the row before it, in it.
        let mut session = with_six_and_seven();
        edit_and_undo(&mut session, Op::Remove { at: 6 }, "drop 7");
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
    }

    #[test]
    fn a_segment_put_back_whole_is_undone_only_as_it_was_left() {
        let mut session = with_six_and_seven();
        session.queue.extend(rows(&[8]));
        session.groups[2].tracks.push(8);
        let undo = undo_of(&session, &Op::Remove { at: 5 }, "drop 6".into()).unwrap();
        assert_eq!(undo.expect, vec![(4, 5), (5, 7), (6, 8)]);
        apply(&mut session, Op::Edit { edit: Box::new(Op::Remove { at: 5 }), undo });
        // Another device takes 8 out of the segment since.
        apply(&mut session, Op::Remove { at: 6 });
        let left = session.queue.clone();
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("can't undo drop 6: the queue has changed since"));
        assert_eq!(session.queue, left);
    }

    #[test]
    fn undoing_a_mix_in_puts_back_the_track_it_took_from_further_on() {
        let mut session = with_six_and_seven();
        session.mixed = true;
        apply(&mut session, Op::Pick { pick: Pick { from: 5, to: 6, way: None } });
        apply(&mut session, Op::Pin { track: 6, on: true });
        let before = session.clone();
        let mut mix = segment(&session, 2).unwrap();
        mix.key = "with 6".into();
        let mut six = mix.cues[1].clone();
        six.track_id = 6;
        mix.cues.insert(1, six);
        mix.ways = [6, 12, 13].map(|to| MixWay { to, ..MixWay::default() }).to_vec();
        let op = Op::Section { tracks: rows(&[11, 6, 12, 13]), kind: GroupKind::Mix(mix), replace: Some(2) };
        let undo = edit_and_undo(&mut session, op, "mix in 6");
        assert_eq!(undo.expect, vec![(2, 6), (3, 12), (4, 13), (6, 7)], "and the rows of the segment 6 goes back into");
        assert_eq!((&session.queue, &session.groups), (&before.queue, &before.groups));
        assert_eq!((&session.picks, &session.pins), (&before.picks, &before.pins));
    }

    #[test]
    fn undoing_back_to_native_at_the_track_playing_puts_the_rest_back_in_order() {
        // 11 playing, then 12 and 13 of its mix, 5, and a generated 7 and 8.
        let mut session = mixing();
        session.queue.extend(rows(&[7, 8]));
        let radio = GroupKind::Generated { recipe: crate::api::Recipe::Radio { seed: 1 } };
        session.groups.push(crate::session::Group { id: 3, kind: radio, tracks: vec![7, 8], continued: false });
        // 13 pinned, and the ways out of it and into the tail picked.
        apply(&mut session, Op::Pin { track: 13, on: true });
        apply(&mut session, Op::Pick { pick: Pick { from: 13, to: 5, way: None } });
        apply(&mut session, Op::Pick { pick: Pick { from: 11, to: 12, way: None } });
        let before = session.queue.clone();
        // Split after 11: it stays the mix, 12 and 13 a mix of their own
        // right after it.
        let head = Op::Section { tracks: rows(&[11]), kind: GroupKind::Mix(replanned(&[11], "head")), replace: Some(2) };
        let undo = undo_of(&session, &head, NATIVE.into()).expect("undoable");
        let kept = kept_through_split(&session, &[12, 13], 11);
        apply(&mut session, Op::Edit { edit: Box::new(head), undo });
        apply(&mut session, Op::After { group: 2, tracks: rows(&[12, 13]), kind: GroupKind::Mix(replanned(&[12, 13], "tail")) });
        for op in kept {
            apply(&mut session, op);
        }
        assert_eq!(session.queue, before);
        assert_eq!(session.pins, vec![13], "the tail keeps its pin");
        assert_eq!(session.picks, vec![Pick { from: 13, to: 5, way: None }], "and its picks, but the one across the cut");
        apply(&mut session, Op::Undo);
        assert_eq!(session.undone.as_deref(), Some("undone: back to native"));
        assert_eq!(session.queue, before, "12 and 13 back right after 11, not after the generated tracks");
        assert_eq!(session.group_of(13).map(|group| group.id), Some(2));
        assert_eq!(session.pins, vec![13]);
    }

    #[test]
    fn undoing_a_put_in_or_a_replace_takes_it_back_out() {
        let before = mixing();
        let mut session = before.clone();
        let nine = RemoteTrack { id: 9, ..RemoteTrack::default() };
        let undo = edit_and_undo(&mut session, Op::Place { track: nine.clone(), at: 5, replace: false }, "put in 9");
        assert_eq!(undo.expect, vec![(5, 9)]);
        assert_eq!(session.queue, before.queue);
        // A replaced track comes back with the ways picked into and out of it.
        session.mixed = true;
        apply(&mut session, Op::Pick { pick: Pick { from: 13, to: 5, way: None } });
        let picked = session.picks.clone();
        let undo = edit_and_undo(&mut session, Op::Place { track: nine, at: 4, replace: true }, "replace 5");
        assert_eq!(undo.expect, vec![(4, 9)]);
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.picks, picked);
        // A track put next goes back out.
        let mut session = before.clone();
        edit_and_undo(&mut session, Op::PlayNext { tracks: rows(&[9]), group: None }, &put_next_label("9"));
        assert_eq!(put_next_label("9"), "put next 9", "not mixed in outside a mix");
        assert_eq!(session.queue, before.queue);
        // Nothing that does not change the queue is kept to undo.
        assert_eq!(undo_of(&session, &Op::Place { track: rows(&[12]).remove(0), at: 5, replace: false }, "put in 12".into()), None);
    }

    #[test]
    fn undoing_putting_in_a_crate_track_puts_it_back_in_the_crate() {
        let before = Session { crate_tracks: rows(&[8, 9]), ..mixing() };
        let length = before.queue.len();
        // Put in at the end, as the crate's button or a drop does.
        let mut session = before.clone();
        let undo = edit_and_undo(&mut session, Op::Place { track: rows(&[9]).remove(0), at: length, replace: false }, "put in 9");
        assert_eq!(undo.ops.last(), Some(&Op::Crate { track: rows(&[9]).remove(0) }));
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.crate_tracks.iter().map(|track| track.id).collect::<Vec<_>>(), vec![8, 9]);
        // Put next, it comes back too.
        let mut session = before.clone();
        edit_and_undo(&mut session, Op::PlayNext { tracks: rows(&[8]), group: None }, "put next 8");
        assert_eq!(session.queue, before.queue);
        assert_eq!(session.crate_tracks.len(), 2);
        // A track not from the crate leaves it as it was.
        let undo = undo_of(&before, &Op::PlayNext { tracks: rows(&[7]), group: None }, "put next 7".into()).unwrap();
        assert!(!undo.ops.iter().any(|op| matches!(op, Op::Crate { .. })));
    }

    #[test]
    fn undoing_a_pick_restores_the_previous_pick_or_none() {
        let mut session = mixing();
        session.mixed = true;
        let way = |score| Some(MixWay { to: 5, score, ..MixWay::default() });
        let pick = |way| Op::Pick { pick: Pick { from: 13, to: 5, way } };
        let undo = edit_and_undo(&mut session, pick(way(0.5)), "way into 5");
        assert_eq!(undo.ops, vec![Op::Unpick { from: 13, to: 5 }]);
        assert!(session.picks.is_empty());

        apply(&mut session, pick(way(0.5)));
        edit_and_undo(&mut session, pick(way(0.9)), "way into 5");
        assert_eq!(session.picks, vec![Pick { from: 13, to: 5, way: way(0.5) }]);
        edit_and_undo(&mut session, Op::Unpick { from: 13, to: 5 }, "way into 5");
        assert_eq!(session.picks, vec![Pick { from: 13, to: 5, way: way(0.5) }]);
        // The same pick again changes nothing, and is not kept to undo.
        assert_eq!(undo_of(&session, &pick(way(0.5)), "way into 5".into()), None);
    }

    #[test]
    fn picks_and_unpicks_undo_to_the_picks_before() {
        let session = Session { queue: rows(&[5, 6, 7, 8]), mixed: true, picks: vec![Pick { from: 7, to: 8, way: None }], ..Session::default() };
        let new = Pick { from: 5, to: 6, way: None };
        let again = Pick { from: 7, to: 8, way: Some(MixWay { to: 8, ..MixWay::default() }) };
        let undo = undo_of(&session, &Op::Picks { picks: vec![new, again] }, "picks".into()).unwrap();
        assert_eq!(undo.ops, vec![Op::Picks { picks: vec![Pick { from: 7, to: 8, way: None }] }, Op::Unpicks { pairs: vec![(5, 6)] }]);
        let undo = undo_of(&session, &Op::Unpicks { pairs: vec![(7, 8), (5, 6)] }, "unpicks".into()).unwrap();
        assert_eq!(undo.ops, vec![Op::Picks { picks: vec![Pick { from: 7, to: 8, way: None }] }], "only the pair it took a pick from");
    }

    #[test]
    fn undoing_a_reway_restores_the_old_way() {
        let mut session = mixing();
        let before = session.clone();
        let mut new = segment(&session, 2).unwrap();
        new.key = "rewayed".into();
        new.ways[1].score = 0.9;
        new.ways[1].out_at = (60.0, 75.0);
        let op = Op::Section { tracks: rows(&[11, 12, 13]), kind: GroupKind::Mix(new.clone()), replace: Some(2) };
        let undo = edit_and_undo(&mut session, op.clone(), "way into 13");
        assert_eq!(undo.expect, vec![(2, 12), (3, 13)]);
        assert_eq!(session.groups, before.groups);
        // When the rows a drop left have changed since, it is not undone.
        let drop = Op::Section { tracks: rows(&[11, 13]), kind: GroupKind::Mix(replanned(&[11, 13], "again")), replace: Some(2) };
        let undo = undo_of(&session, &drop, "drop 12".into()).unwrap();
        apply(&mut session, Op::Edit { edit: Box::new(drop), undo });
        apply(&mut session, Op::Remove { at: 2 });
        apply(&mut session, Op::Undo);
        assert!(session.undone.as_deref().is_some_and(|said| said.starts_with("can't undo drop 12")));
    }

    #[test]
    fn a_pinned_row_cannot_be_dropped_or_replaced() {
        let mut session = mixing();
        session.pins = vec![12, 5];
        let picks = picks_under(&session, 0..5).into_iter().map(|pick| pick.map(|(_, replace, _)| replace)).collect::<Vec<_>>();
        assert_eq!(picks, vec![None, Some(false), Some(false), Some(true), None], "12 pinned, 13 not");
        let mix = segment(&session, 2).unwrap();
        assert_eq!(gap_of(&session, 2, &mix, Spot::Replace(12)), None);
        assert_eq!(gap_of(&session, 2, &mix, Spot::After(12)), Some(Gap::After(1)), "a track still goes in after it");
        assert_eq!(plain_opening(&session, Spot::Replace(5)), None);
        assert!(plain_opening(&session, Spot::After(5)).is_some());
        for track in &mut session.queue {
            track.title = track.id.to_string();
        }
        assert_eq!(drop_refused(&session, 2), Some("12 is pinned: unpin it to drop it".into()));
        assert_eq!(drop_refused(&session, 4), Some("5 is pinned: unpin it to drop it".into()));
        assert_eq!(drop_refused(&session, 3), None);
    }

    #[test]
    fn undoing_a_pin_unpins_it() {
        let mut session = mixing();
        let undo = edit_and_undo(&mut session, Op::Pin { track: 12, on: true }, "pin 12");
        assert_eq!(undo.ops, vec![Op::Pin { track: 12, on: false }]);
        assert!(session.pins.is_empty());
        apply(&mut session, Op::Pin { track: 12, on: true });
        edit_and_undo(&mut session, Op::Pin { track: 12, on: false }, "unpin 12");
        assert_eq!(session.pins, vec![12]);
    }

    /// `mixing` with its mix two tracks longer, 14 and 15, before 5.
    fn longer() -> Session {
        let mut session = mixing();
        let GroupKind::Mix(mix) = &mut session.groups[1].kind else { unreachable!() };
        for (track_id, enters) in [(14, 300.0), (15, 400.0)] {
            mix.cues.push(MixCue { own: None, track_id, enters, leaves: enters + 130.0, transition: None, swap: None });
        }
        mix.ways.extend([MixWay { to: 14, ..MixWay::default() }, MixWay { to: 15, ..MixWay::default() }]);
        session.groups[1].tracks.extend([14, 15]);
        session.queue.splice(4..4, rows(&[14, 15]));
        session
    }

    #[test]
    fn replan_before_a_pin_fills_up_to_it_and_keeps_it() {
        let mut session = longer();
        assert_eq!(next_pin(&session, 1), None);
        session.pins = vec![14];
        // 1, 11 playing, 12, 13, 14 pinned, 15, 5.
        assert_eq!(next_pin(&session, 1), Some(4));
        assert_eq!(next_pin(&session, 4), None);
        let mix = segment(&session, 2).unwrap();
        let ask = to_pin(&session, &mix, 0).expect("a pin after 11");
        assert_eq!(ask, ToPin { from: 11, to: 14, between: 2, avoid: vec![1, 5, 15], pin: 3 });
        // Kept to 13, the pin follows it with nothing between.
        assert_eq!(to_pin(&session, &mix, 2).map(|ask| ask.between), Some(0));
        // Kept to the pin itself, or past it: nothing to arrive at.
        assert_eq!(to_pin(&session, &mix, 3), None);

        let way = |to| MixWay { to, score: 0.5, ..MixWay::default() };
        let fill = MixPlan { tracks: vec![11, 21, 22, 14], ways: vec![way(21), way(22), way(14)], ..MixPlan::default() };
        let plan = filled_to(mix.plan().first(1), fill, &mix.plan(), 3).expect("joined");
        assert_eq!(plan.tracks, vec![11, 21, 22, 14, 15], "the pin and what follows it kept");
        assert_eq!(plan.ways.iter().map(|way| (way.to, way.score)).collect::<Vec<_>>(), vec![(21, 0.5), (22, 0.5), (14, 0.5), (15, 0.0)]);
        // A run that does not arrive at the pin is not joined.
        let astray = MixPlan { tracks: vec![11, 21, 15], ways: vec![way(21), way(15)], ..MixPlan::default() };
        assert_eq!(filled_to(mix.plan().first(1), astray, &mix.plan(), 3), None);
    }

    /// `longer` with its tracks named after their ids, and `pins` pinned.
    fn pinned_at(pins: &[i64]) -> Session {
        let mut session = longer();
        for track in &mut session.queue {
            track.title = track.id.to_string();
        }
        session.pins = pins.to_vec();
        session
    }

    #[test]
    fn fill_asks_for_as_many_as_lie_between_at_least_one() {
        // 1, 11 playing, 12, 13, 14, 15, 5.
        let session = pinned_at(&[14]);
        let ask = fill_ask(&session, 1, 4).expect("from the track playing to the pin");
        assert!(matches!(ask.lands, FillInto::Mix { group: 2, keep: 0, .. }));
        assert_eq!(ask.run, ToPin { from: 11, to: 14, between: 2, avoid: vec![1, 5, 15], pin: 3 });
        assert_eq!(ask.label, "fill to 14");
        // Two pins side by side: one track is asked for between them.
        let session = pinned_at(&[13, 14]);
        let ask = fill_ask(&session, 3, 4).expect("between two pins");
        assert!(matches!(ask.lands, FillInto::Mix { keep: 2, .. }));
        assert_eq!((ask.run.from, ask.run.between, ask.run.pin), (13, 1, 3));
        // To a row that is not pinned, or backwards: nothing to arrive at.
        assert!(fill_ask(&session, 1, 5).is_err());
        assert!(fill_ask(&session, 4, 3).is_err());
        // Past a pin, which the fill would replace.
        assert_eq!(fill_ask(&session, 1, 4).map(|ask| ask.run), Err("14 is not the next pin after 11".into()));
        // Offered from the track playing and from a pin, to the next pin.
        assert_eq!(fill_offer(&session, 1), Some(3));
        assert_eq!(fill_offer(&session, 3), Some(4));
        assert_eq!(fill_offer(&session, 2), None, "not pinned");
        assert_eq!(fill_offer(&session, 4), None, "no pin after it");
        // A pin outside the mix is arrived at by a mix of its own, see
        // `a_fill_across_segments_asks_for_a_fill_op`.
        let session = pinned_at(&[5]);
        assert!(matches!(fill_ask(&session, 1, 6).map(|ask| ask.lands), Ok(FillInto::Rows { from: 1, to: 6, .. })));
    }

    #[test]
    fn fill_carries_the_surrounding_mixs_like() {
        let mut session = pinned_at(&[15]);
        let GroupKind::Mix(mix) = &mut session.groups[1].kind else { unreachable!() };
        mix.like = Some("warm".into());
        let ask = fill_ask(&session, 1, 5).expect("fill");
        assert_eq!(ask.like.as_deref(), Some("warm"));
        assert_eq!(ask.run.between, 3);
        // 11 already mixing out into 12: the run starts from 12.
        session.position = 105.0;
        let ask = fill_ask(&session, 1, 5).expect("fill");
        assert!(matches!(ask.lands, FillInto::Mix { keep: 1, .. }));
        assert_eq!((ask.run.from, ask.run.between), (12, 2));
        assert_eq!(ask.like.as_deref(), Some("warm"));
    }

    #[test]
    fn a_refused_fill_leaves_the_queue() {
        let session = pinned_at(&[14]);
        let ask = fill_ask(&session, 1, 4).expect("fill");
        // The server finds no run there within the stretch: refused, and
        // nothing to land.
        assert_eq!(fill_plan(&ask, Fill::NoWay), Err("no way there from here".into()));
        assert_eq!(fill_plan(&ask, Fill::Unknown), Err("11 or 14 has no mix analysis yet".into()));
        let way = |to| MixWay { to, ..MixWay::default() };
        let astray = MixPlan { tracks: vec![11, 21, 15], ways: vec![way(21), way(15)], ..MixPlan::default() };
        assert_eq!(fill_plan(&ask, Fill::Plan(astray)), Err("the new plan does not arrive at 14".into()));
        // A run that arrives: the pin and what follows kept.
        let run = MixPlan { tracks: vec![11, 21, 22, 14], ways: vec![way(21), way(22), way(14)], ..MixPlan::default() };
        let plan = fill_plan(&ask, Fill::Plan(run)).expect("filled");
        assert_eq!(plan.tracks, vec![11, 21, 22, 14, 15]);
    }

    #[test]
    fn fill_is_offered_across_segments() {
        // 1, 11 playing, 12, 13 pinned, 14, 15, 5 pinned: 13 to 5 leaves the mix.
        let session = pinned_at(&[13, 5]);
        assert_eq!(fill_offer(&session, 1), Some(3), "within the mix");
        assert_eq!(fill_offer(&session, 3), Some(6), "out of the mix to a plain row");
        // In a mixed queue of plain rows, from the track playing to a pin.
        let mut plain = Session { queue: rows(&[1, 2, 3, 4]), pins: vec![3], ..Session::default() };
        plain.groups = vec![crate::session::Group { id: 1, kind: GroupKind::Added, tracks: vec![1, 2, 3, 4], continued: false }];
        assert_eq!(fill_offer(&plain, 0), Some(2));
        assert_eq!(fill_offer(&plain, 1), None, "not pinned");
        assert_eq!(fill_offer(&plain, 2), None, "no pin after it");
    }

    #[test]
    fn a_fill_across_segments_asks_for_a_fill_op() {
        // 1, 11 playing, 12, 13, 14, 15, 5 pinned.
        let mut session = pinned_at(&[5]);
        let GroupKind::Mix(mix) = &mut session.groups[1].kind else { unreachable!() };
        mix.like = Some("warm".into());
        let ask = fill_ask(&session, 1, 6).expect("from the track playing to a pin out of its mix");
        assert_eq!(ask.lands, FillInto::Rows { from: 1, to: 6, rows: vec![11, 12, 13, 14, 15, 5] });
        assert_eq!(ask.run, ToPin { from: 11, to: 5, between: 4, avoid: vec![1], pin: 5 });
        assert_eq!(ask.like.as_deref(), Some("warm"), "the mix around the first");
        assert_eq!(ask.label, "fill to 5 — the old rows come back ungrouped");
        // Within one mix, the mix is edited as before.
        let within = fill_ask(&pinned_at(&[14]), 1, 4).expect("within");
        assert!(matches!(within.lands, FillInto::Mix { group: 2, keep: 0, .. }));
        // The planned run is filled in between, the two kept out of it.
        let way = |to| MixWay { to, ..MixWay::default() };
        let run = MixPlan { tracks: vec![11, 21, 22, 23, 24, 5], ways: vec![way(21), way(22), way(23), way(24), way(5)], ..MixPlan::default() };
        let plan = fill_plan(&ask, Fill::Plan(run)).expect("filled");
        assert_eq!(plan.tracks, vec![11, 21, 22, 23, 24, 5]);
        let inner = inside(plan);
        assert_eq!((inner.tracks, inner.ways.iter().map(|way| way.to).collect::<Vec<_>>()), (vec![21, 22, 23, 24], vec![22, 23, 24]));
        let short = MixPlan { tracks: vec![11, 21, 22, 5], ways: vec![way(21), way(22), way(5)], ..MixPlan::default() };
        assert_eq!(fill_plan(&ask, Fill::Plan(short)), Err("the new plan does not arrive at 5".into()), "not through as many as asked");
        let astray = MixPlan { tracks: vec![11, 21, 15], ways: vec![way(21), way(15)], ..MixPlan::default() };
        assert_eq!(fill_plan(&ask, Fill::Plan(astray)), Err("the new plan does not arrive at 5".into()));
        let empty = MixPlan { tracks: vec![11, 5], ways: vec![way(5)], ..MixPlan::default() };
        assert_eq!(fill_plan(&ask, Fill::Plan(empty)), Err("the new plan does not arrive at 5".into()));
        // Still as asked: the fill goes. A row dropped between meanwhile, or
        // the track playing mixing out: refused.
        let planned = [21, 22, 23, 24];
        assert_eq!(fill_still(&session, &ask, &planned), Ok(()));
        let mut changed = session.clone();
        changed.queue.remove(3);
        changed.pins = vec![5];
        assert_eq!(fill_still(&changed, &ask, &planned), Err("the queue changed meanwhile: try again".into()));
        // A track the endless queue tops up with after the pin keeps it,
        // unless the run planned it too.
        let mut topped = session.clone();
        topped.queue.push(RemoteTrack { id: 31, ..RemoteTrack::default() });
        assert_eq!(fill_still(&topped, &ask, &planned), Ok(()));
        topped.queue.push(RemoteTrack { id: 22, ..RemoteTrack::default() });
        assert_eq!(fill_still(&topped, &ask, &planned), Err("the queue changed meanwhile: try again".into()));
        session.position = 105.0;
        assert_eq!(fill_ask(&session, 1, 6).map(|ask| ask.run), Err("11 is already mixing out".into()));
        assert_eq!(fill_still(&session, &ask, &planned), Err("11 is already mixing out".into()));
    }

    #[test]
    fn a_fill_across_segments_picks_its_planned_ways_in_and_out() {
        let way = |to, score| MixWay { to, score, ..MixWay::default() };
        let plan = MixPlan { tracks: vec![11, 21, 22, 5], ways: vec![way(21, 0.6), way(22, 0.7), way(5, 0.8)], ..MixPlan::default() };
        let picks = fill_picks(&plan);
        assert_eq!(
            picks,
            vec![Pick { from: 11, to: 21, way: Some(way(21, 0.6)) }, Pick { from: 22, to: 5, way: Some(way(5, 0.8)) }],
            "into the first new track and out of the last into the pin"
        );
        // One track between: both ways are its own, in and out.
        let one = MixPlan { tracks: vec![11, 21, 5], ways: vec![way(21, 0.6), way(5, 0.8)], ..MixPlan::default() };
        assert_eq!(fill_picks(&one).iter().map(|pick| (pick.from, pick.to)).collect::<Vec<_>>(), vec![(11, 21), (21, 5)]);
    }

    #[test]
    fn undoing_a_fill_across_segments_brings_the_rows_back_ungrouped() {
        // 1, 11 playing, 12, 13, 14, 15, 5 pinned.
        let mut session = pinned_at(&[5]);
        session.picks = vec![Pick { from: 12, to: 13, way: None }];
        let op = Op::Fill { from: 1, to: 6, tracks: rows(&[21, 22]), kind: Some(GroupKind::Mix(MixSegment::default())) };
        let label = "fill to 5 — the old rows come back ungrouped".to_string();
        let undo = undo_of(&session, &op, label.clone()).expect("undoable");
        assert_eq!(undo.label, label);
        let old = session.queue[2..6].to_vec();
        assert_eq!(undo.ops[0], Op::Fill { from: 1, to: 4, tracks: old, kind: None });
        assert_eq!(undo.expect, vec![(1, 11), (2, 21), (3, 22), (4, 5)], "the new rows, and the two either side");
        let after = applied(&session, std::slice::from_ref(&op)).expect("filled");
        assert_eq!(after.queue.iter().map(|track| track.id).collect::<Vec<_>>(), vec![1, 11, 21, 22, 5]);
        let back = applied(&after, &undo.ops).expect("undone");
        assert_eq!(back.queue.iter().map(|track| track.id).collect::<Vec<_>>(), vec![1, 11, 12, 13, 14, 15, 5]);
        assert_eq!(back.group_of(12).map(|group| group.id), back.group_of(11).map(|group| group.id), "in the segment before");
        assert_eq!((back.picks, back.pins), (session.picks.clone(), vec![5]));
    }

    #[test]
    fn the_sort_keeps_pinned_rows_in_place() {
        let upcoming = rows(&[2, 3, 4, 5, 6]);
        let sorted = rows(&[6, 5, 4, 3, 2]);
        let ids = |tracks: Vec<RemoteTrack>| tracks.into_iter().map(|track| track.id).collect::<Vec<_>>();
        assert_eq!(ids(pins_kept(&upcoming, sorted.clone(), &[3, 6])), vec![5, 3, 4, 2, 6]);
        assert_eq!(ids(pins_kept(&upcoming, sorted.clone(), &[])), vec![6, 5, 4, 3, 2]);
        assert_eq!(ids(pins_kept(&upcoming, sorted, &[9])), vec![6, 5, 4, 3, 2], "a pin the rows do not hold");
    }

    #[test]
    fn back_to_native_cuts_at_the_first_gap_not_yet_heard() {
        let mut session = mixing();
        for track in &mut session.queue {
            track.title = track.id.to_string();
        }
        session.position = 50.0;
        assert_eq!(native_gap(&session, 1), Ok(1), "after the track playing");
        // 11 mixing out into 12: 12 plays at the run's tempo still, and the
        // run ends after it.
        session.position = 105.0;
        assert_eq!(native_gap(&session, 1), Ok(2));
        // 13 is the mix's last: the run ends after it already.
        session.index = 3;
        session.position = 10.0;
        assert_eq!(native_gap(&session, 3), Err("the run ends after 13 already".into()));
        session.index = 4;
        assert_eq!(native_gap(&session, 4), Err("nothing follows 5".into()));
    }
}
