//! Editing a mix segment from the queue: keeping it to a track and planning
//! the rest anew, mixing a track in, dropping one, and the line between two
//! of its rows that says how one mixes into the next.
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
//! the two do not mix.

use super::generate::{mix_failure, mix_rows, Generator, Mode, Pending, MIX_MINUTES_PER_TRACK};
use super::player::{queue_section, remove_at, Player};
use super::side::title_for;
use crate::api::{MixPlan, MixSetRequest, MixWay};
use crate::backend::backend;
use crate::catalogue::RemoteTrack;
use crate::session::{GroupKind, MixSegment, Session};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashSet;
use std::future::Future;
use stelly_core::mix_edit::{dropped, first_change, inserted, joined, unrepeated, way_to};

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

/// The first of the mix's tracks an edit may still change the way out of:
/// the one the stream is on, unless it is already mixing out, when the mix
/// is playing; else the first of its tracks still to come.
fn open_from(session: &Session, group: u64, mix: &MixSegment) -> Option<usize> {
    match session.stream_at(group) {
        Some(at) => Some(mix.open_from(at)),
        None => session.queue[(session.index + 1).min(session.queue.len())..]
            .iter()
            .filter_map(|track| mix.span_of(track.id).map(|(cue, _)| cue))
            .min(),
    }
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
    let session = snapshot(player);
    let Some(group) = target(&session) else { return };
    let Some(mix) = segment(&session, group) else { return };
    let mut generator = generator;
    let say = |message: String| {
        let mut generator = generator;
        generator.about.set(Some(group));
        generator.failed.set(true);
        generator.status.set(Some(message));
    };
    if mix.tracks().contains(&track.id) {
        say(format!("{} is in the mix already", track.title));
        return;
    }
    if played(&session).contains(&track.id) {
        say(format!("{} has played already", track.title));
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
        let mut generator = generator;
        generator.about.set(Some(group));
        generator.failed.set(true);
        generator.status.set(Some(format!("the mix is already mixing into {}", name(&session, dropping))));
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
/// does, and, while that can still change, a way to plan the rest anew from
/// the row. A click on it is not a click on the row.
#[component]
pub fn WayLine(group: u64, track_id: i64, way: MixWay, open: bool) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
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
            if open {
                button {
                    class: "link",
                    title: "keep the mix as it is to this track and plan the rest anew from it",
                    disabled: *generator.busy.read(),
                    onclick: move |event: Event<MouseData>| {
                        event.stop_propagation();
                        keep_to(player, generator, group, track_id);
                    },
                    "replan from here"
                }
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
