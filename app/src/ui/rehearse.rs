//! Hearing a set before its night, in the player: what puts it on from
//! wherever one asks, a track, a transition or a second of the night, and what
//! is done with it while it plays. Two tracks going into each other, and a
//! part of a track that would take a gone one's place, are heard the same way.

use super::night::trouble_words;
use super::generate::{as_remote, failure, mix_rows};
use super::place::{say, Since};
use super::player::{hear_only, rehearse, rehearse_to, toggle, Player};
use super::prep::layout::NARROW;
use super::prep::{check_transition, edit_apart, note_marks, use_night, NightScroll, Press, Timeline, BUILDING, RELOAD};
use super::sets::pieces_of;
use super::{icons, Library, View};
use crate::api::{Fix, MixPlan, MixWay, Offer};
use crate::backend::backend;
use crate::session::{GroupKind, May, MixSegment, Op, Part, Rehearsal, Session, SetPiece, Trouble};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::sets::{last_plays_for, render_runs, starts, SetDoc, SetEdit};

/// What an older server is said to lack, over a set's steps.
const OLD_SERVER: &str = "Update the server to rehearse here.";

/// Where a set is rehearsed from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    /// A second of the night.
    Second(f64),
    /// Just before the transition into this track.
    Into(i64),
}

/// What is on its way to being heard.
#[derive(Clone, Debug, PartialEq)]
pub enum Asked {
    Set(i64),
    Pair(i64, MixWay),
    /// These tracks in a row, as a fix of a set would have them.
    Fix(i64, Vec<i64>),
}

static ASKED: GlobalSignal<Option<Asked>> = Signal::global(|| None);

/// Whether `it` is on its way.
pub fn on_its_way(it: &Asked) -> bool {
    ASKED.read().as_ref() == Some(it)
}

/// Whether `session` rehearses set `doc` as it is now, and not as it was
/// before an edit.
pub fn is_as_now(session: &Session, doc: &SetDoc) -> bool {
    let Some(rehearsal) = session.rehearsal.as_ref().filter(|rehearsal| rehearsal.set == Some(doc.id)) else { return false };
    let mixes = || session.groups.iter().filter_map(|group| if let GroupKind::Mix(mix) = &group.kind { Some(mix) } else { None });
    rehearsal.starts.iter().map(|(id, _)| *id).eq(doc.tracks.iter().map(|row| row.id))
        && render_runs(doc).iter().filter(|run| run.tracks.len() > 1).all(|run| mixes().any(|mix| mix.ways == run.ways && mix.tracks() == run.tracks))
}

/// The second of the night of `doc`, as it is now, that second `position` of
/// the track playing is: changed since it was put on, that track may start at
/// another, and what is before it be another length. None once it is taken out.
fn second_now(session: &Session, position: f64, doc: &SetDoc) -> Option<f64> {
    if is_as_now(session, doc) {
        return session.night_second(position);
    }
    let row = doc.row_of(session.current()?.id)?;
    let night = night_of(doc, false);
    let next = night.starts.get(row + 1).map_or(night.ends, |(_, start)| *start);
    Some((night.starts[row].1 + position.max(0.0)).min(next))
}

/// The set rehearsed as it is now, as a step or the player last read it: a
/// note and what is fixed go by it.
static NOW: GlobalSignal<Option<SetDoc>> = Signal::global(|| None);

fn read_now(doc: &SetDoc) {
    let newer = NOW.peek().as_ref().is_none_or(|now| now.id != doc.id || now.revision <= doc.revision);
    if newer && NOW.peek().as_ref() != Some(doc) {
        *NOW.write() = Some(doc.clone());
    }
}

/// What the rehearsal of set `doc` says of its night.
fn night_of(doc: &SetDoc, only: bool) -> Rehearsal {
    let starts = starts(doc);
    let ends = starts.last().map_or(0.0, |last| last + last_plays_for(doc));
    Rehearsal { set: Some(doc.id), from: doc.slot.as_ref().map(|slot| slot.start), starts: doc.tracks.iter().map(|row| row.id).zip(starts).collect(), ends, only }
}

/// Rehearse set `doc` from `at`, only its transitions or not, as it was when
/// `only` does not say. One rehearsed already is only sent there, unless it was
/// changed since.
pub fn set(player: Player, doc: SetDoc, at: At, only: Option<bool>) {
    let session = player.peek_session();
    let was = session.rehearsal.as_ref().filter(|rehearsal| rehearsal.set == Some(doc.id)).map(|rehearsal| rehearsal.only);
    let only = only.or(was).unwrap_or(false);
    if is_as_now(&session, &doc) {
        if was != Some(only) {
            hear_only(player, only);
        }
        return rehearse_to(player, at);
    }
    ask(player, Asked::Set(doc.id), async move {
        let pieces = pieces_of(&doc, render_runs(&doc), true).await.map_err(|err| failure(&err))?;
        let (second, into) = match at {
            At::Second(second) => (second, None),
            At::Into(track) => (0.0, Some(track)),
        };
        Ok(Op::Rehearse { rehearsal: night_of(&doc, only), name: doc.name.clone(), pieces, parts: vec![], second, into })
    });
}

/// Hear `way` out of `from`, by itself.
fn pair(player: Player, from: i64, way: MixWay) {
    ask(player, Asked::Pair(from, way.clone()), async move {
        let plan = MixPlan { tracks: vec![from, way.to], ways: vec![way.clone()], ..Default::default() };
        let render = backend().mix_render(&plan).await;
        let render = render.map_err(|err| failure(&err))?;
        let tracks = mix_rows(&plan.tracks, &[]).await;
        let name = tracks.iter().map(|track| track.title.as_str()).collect::<Vec<_>>().join(" into ");
        let mix = MixSegment { key: render.key, stream: render.stream, seconds: render.seconds, cues: render.tracks, ways: plan.ways, ..MixSegment::default() };
        let pieces = vec![SetPiece { tracks, kind: Some(GroupKind::Mix(mix)) }];
        Ok(Op::Rehearse { rehearsal: Rehearsal { only: true, ..Rehearsal::default() }, name, pieces, parts: vec![], second: 0.0, into: Some(way.to) })
    });
}

/// The part of `doc` that `fix` makes, from the track before what it changes to
/// the one after, as a set of its own; none when it can't be made there.
fn fixed_part(doc: &SetDoc, fix: &Fix) -> Option<SetDoc> {
    let mut after = doc.clone();
    for edit in &fix.edits {
        after.apply(edit.clone()).ok()?;
    }
    if after.lengths.len() == after.tracks.len() {
        for put in &fix.put {
            let row = after.row_of(put.track.track_id)?;
            after.lengths[row] = put.seconds;
        }
    }
    let (first, last) = (after.row_of(fix.joins.first()?.from)?, after.row_of(fix.joins.last()?.to)?);
    let ways = (first + 1..=last).filter_map(|row| after.plan.ways.iter().find(|way| way.to == after.tracks[row].id)).cloned().collect();
    let tracks = after.tracks[first..=last].to_vec();
    let lengths = after.lengths.get(first..=last).map(<[_]>::to_vec).unwrap_or_default();
    Some(SetDoc { plan: MixPlan { tracks: tracks.iter().map(|row| row.id).collect(), ways, ..MixPlan::default() }, tracks, lengths, music: after.music, ..SetDoc::default() })
}

/// Rehearse the transitions `fix` makes in `doc`, one after the other, before
/// it is kept; pause them while they play.
#[component]
pub fn HearFix(fix: Fix, doc: SetDoc) -> Element {
    let player = use_context::<Player>();
    let Some(part) = fixed_part(&doc, &fix) else { return rsx! {} };
    let session = player.session();
    let alone = session.rehearsal.as_ref().is_some_and(|rehearsal| rehearsal.set.is_none());
    let here = alone && session.queue.iter().map(|track| track.id).eq(part.tracks.iter().map(|row| row.id));
    let playing = here && *player.playing.read();
    let it = Asked::Fix(fix.joins.first().map_or(0, |join| join.from), part.plan.tracks.clone());
    let coming = on_its_way(&it);
    rsx! {
        button {
            class: "hear-named",
            "aria-busy": "{coming}",
            disabled: coming,
            onclick: move |_| {
                if here {
                    return toggle(player);
                }
                let (part, into) = (part.clone(), fix.joins.first().map(|join| join.to));
                ask(player, it.clone(), async move {
                    let pieces = pieces_of(&part, render_runs(&part), true).await.map_err(|err| failure(&err))?;
                    let titles: Vec<String> = pieces.iter().flat_map(|piece| piece.tracks.iter().map(|track| track.title.clone())).collect();
                    let name = titles.join(" into ");
                    let rehearsal = Rehearsal { set: None, ..night_of(&part, true) };
                    Ok(Op::Rehearse { rehearsal, name, pieces, parts: vec![], second: 0.0, into })
                });
            },
            if playing { {icons::pause()} } else { {icons::play()} }
            if coming { "Getting it ready…" } else if playing { "Pause" } else { "Hear it" }
        }
    }
}

/// Hear the part of `offer` that is to tell whether it takes a gone track's
/// place in the set called `set`.
fn part(player: Player, offer: &Offer, set: &str) {
    let track = as_remote(&offer.track);
    let parts = vec![Part { track: track.id, from: offer.from, until: offer.until, why: offer.words() }];
    let name = format!("{}, for {set}", track.title);
    rehearse(player, Op::Rehearse { rehearsal: Rehearsal::default(), name, pieces: vec![SetPiece { tracks: vec![track], kind: None }], parts, second: 0.0, into: None });
}

/// Put on what `finding` comes to, unless something else was asked for since.
fn ask(player: Player, it: Asked, finding: impl std::future::Future<Output = Result<Op, String>> + 'static) {
    *ASKED.write() = Some(it);
    let since = Since::now(player);
    spawn_forever(async move {
        let found = finding.await;
        // The last asked for, or it is another that is on its way.
        if since.wanted() {
            *ASKED.write() = None;
        }
        match found {
            Ok(op) if since.holds(player) => rehearse(player, op),
            Err(why) if since.wanted() => say(player, format!("That could not be rehearsed: {why}")),
            _ => {}
        }
    });
}

/// Rehearse 30 seconds of `offer`, for the set called `set`; pause them while
/// they play.
#[component]
pub fn HearOffer(offer: Offer, set: String) -> Element {
    let player = use_context::<Player>();
    let session = player.session();
    let alone = session.rehearsal.as_ref().is_some_and(|rehearsal| rehearsal.set.is_none());
    let here = alone && session.queue.len() == 1 && session.part_at(0).is_some_and(|part| part.track == offer.track.track_id);
    let playing = here && *player.playing.read();
    if !*player.rehearses.read() {
        return rsx! {};
    }
    let words = if playing { "Pause".to_string() } else { format!("Rehearse 30 seconds of {}", offer.track.title) };
    rsx! {
        button {
            class: "icon-btn",
            "aria-label": "{words}",
            title: "{words}",
            onclick: move |_| if here { toggle(player) } else { part(player, &offer, &set) },
            if playing { {icons::pause()} } else { {icons::play()} }
        }
    }
}

/// Whether what is rehearsed is `way` out of `from` by itself.
fn is_pair(session: &Session, from: i64, way: &MixWay) -> bool {
    let alone = session.rehearsal.as_ref().is_some_and(|rehearsal| rehearsal.set.is_none());
    alone && session.groups.iter().any(|group| matches!(&group.kind, GroupKind::Mix(mix) if mix.ways == [way.clone()] && mix.tracks() == [from, way.to]))
}

/// Rehearse one transition by itself, `way` out of `from`; pause it while it
/// plays. An icon in a row, or `named` where it stands alone.
#[component]
pub fn Hear(from: i64, way: MixWay, #[props(default)] named: bool) -> Element {
    let player = use_context::<Player>();
    let here = is_pair(&player.session(), from, &way);
    let playing = here && *player.playing.read();
    let coming = on_its_way(&Asked::Pair(from, way.clone()));
    if !*player.rehearses.read() {
        return rsx! {};
    }
    let words = if playing { "Pause" } else { "Rehearse this transition" };
    rsx! {
        button {
            // Named, as wide either way, so that nothing beside it moves.
            class: if named { "hear-named" } else { "icon-btn" },
            "aria-label": "{words}",
            title: if named { "" } else { words },
            "aria-busy": "{coming}",
            disabled: coming,
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                if here {
                    toggle(player);
                } else {
                    pair(player, from, way.clone());
                }
            },
            if playing { {icons::pause()} } else { {icons::play()} }
            if named { if coming { "Getting it ready…" } else { "{words}" } }
        }
    }
}

/// Whether the server is from before rehearsals, once it is known.
fn old_server(player: Player) -> bool {
    player.me.read().is_some() && !*player.rehearses.read()
}

/// The hour of the night it is where the rehearsal plays, `before` and `after`
/// it; nothing on a track that is not of it. Its own component, as it is drawn
/// again with every move of the position.
#[component]
fn Hour(before: String, #[props(default)] after: String) -> Element {
    let player = use_context::<Player>();
    let second = player.session().night_second(player.position.read().0);
    let hour = player.rehearsal.read().as_ref().zip(second).map(|(rehearsal, second)| rehearsal.hour(second));
    rsx! {
        if let Some(hour) = hour { span { class: "rehearse-hour", "{before}{hour}{after}" } }
    }
}

/// Over the steps of set `doc` that show its night: what puts it on, and while
/// it is rehearsed where it is and what is done with it.
#[component]
pub fn OnStep(doc: SetDoc) -> Element {
    let player = use_context::<Player>();
    use_effect(use_reactive!(|doc| read_now(&doc)));
    if doc.tracks.is_empty() {
        return rsx! {};
    }
    if old_server(player) {
        return rsx! { p { class: "muted rehearse-bar", "{OLD_SERVER}" } };
    }
    let session = player.session();
    let coming = on_its_way(&Asked::Set(doc.id));
    if session.rehearsal.as_ref().is_none_or(|rehearsal| rehearsal.set != Some(doc.id)) {
        return rsx! {
            div { class: "rehearse-bar",
                button {
                    disabled: coming,
                    onclick: {
                        let doc = doc.clone();
                        move |_| set(player, doc.clone(), At::Second(0.0), Some(false))
                    },
                    {icons::play()}
                    if coming { "Getting it ready…" } else { "Rehearse" }
                }
                button {
                    disabled: coming,
                    onclick: {
                        let doc = doc.clone();
                        move |_| set(player, doc.clone(), At::Second(0.0), Some(true))
                    },
                    "Rehearse the transitions only"
                }
            }
        };
    }
    rsx! {
        div { class: "rehearse-bar",
            Hour { before: "Rehearsing, " }
            Does { set: doc.id }
            Waits {}
            if !is_as_now(&session, &doc) {
                Changed { doc }
            }
        }
    }
}

/// Whether `trouble` is that a rehearsal's mix is not rendered where it is.
/// Said in the place of the hour, so that nothing moves as it comes and goes.
pub fn waits(trouble: &Trouble) -> bool {
    matches!(trouble, Trouble::Rendering | Trouble::Unmixed { .. })
}

/// Why it does not play as the night would, if it does not.
#[component]
fn Waits() -> Element {
    let player = use_context::<Player>();
    let words = player.trouble.read().as_ref().filter(|trouble| waits(trouble)).and_then(|trouble| trouble_words(trouble, true));
    rsx! {
        if let Some((_, words, more)) = words { p { class: "rehearse-waits", role: "status", "{words}. {more}" } }
    }
}

/// The set was changed since it was put on: what is heard is not it any more.
#[component]
fn Changed(doc: SetDoc) -> Element {
    let player = use_context::<Player>();
    let coming = on_its_way(&Asked::Set(doc.id));
    rsx! {
        div { class: "rehearse-changed",
            span { "You hear it as it was before your last change." }
            button {
                disabled: coming,
                onclick: move |_| {
                    let second = second_now(&player.peek_session(), player.position.peek().0, &doc).unwrap_or(0.0);
                    set(player, doc.clone(), At::Second(second), None);
                },
                if coming { "Getting it ready…" } else { "Rehearse it as it is now" }
            }
        }
    }
}

/// Why no note is kept while the set is being built.
const NOTE_STOPS_BUILD: &str = "A build is running: it would be stopped by a note";

/// What is done with set `set` while it is rehearsed: all of it or only its
/// transitions, a note where it is, and the transition there to fix.
#[component]
pub fn Does(set: i64) -> Element {
    let player = use_context::<Player>();
    let library = use_context::<Library>();
    let mut text = use_signal(String::new);
    // The second of the night a note is being written for.
    let mut noting = use_signal(|| None::<f64>);
    let mut keeping = use_signal(|| false);
    let Some(rehearsal) = player.rehearsal.read().clone().filter(|rehearsal| rehearsal.set == Some(set)) else { return rsx! {} };
    if *player.may.read() == May::Request {
        return rsx! {};
    }
    let building = BUILDING.read().is_some();
    // By the set as it is now, which the note goes in.
    let now = NOW.read().clone().filter(|doc| doc.id == set);
    // None until it is read.
    let holds = now.as_ref().map(|doc| player.session().current().is_some_and(|track| doc.row_of(track.id).is_some()));
    let held = holds == Some(true);
    let lacks = match holds {
        Some(true) => "",
        Some(false) => "This track is no longer in the set",
        None => "The set has not been read yet",
    };
    let hour = |second: f64| now.as_ref().map_or_else(|| rehearsal.hour(second), |doc| night_of(doc, false).hour(second));
    let mut keep = move || {
        let Some(second) = noting().filter(|_| !keeping() && BUILDING.peek().is_none()) else { return };
        keeping.set(true);
        let (said, minute) = (text.peek().trim().to_string(), (second / 60.0) as u32);
        // Not tied to what is on screen: the player may be shut meanwhile.
        spawn_forever(async move {
            let kept = edit_apart(set, SetEdit::NoteAdd { minute, text: Some(said).filter(|said| !said.is_empty()) }).await;
            let _ = keeping.try_write().map(|mut keeping| *keeping = false);
            match kept {
                Ok(()) => {
                    let _ = noting.try_write().map(|mut noting| *noting = None);
                    say(player, "Noted, in the set's Check");
                }
                Err(why) => say(player, format!("The note could not be kept: {why}")),
            }
        });
    };
    rsx! {
        div { class: "rehearse-does",
            div { class: "segmented",
                for (only, name) in [(false, "Whole night"), (true, "Transitions only")] {
                    button {
                        class: if rehearsal.only == only { "active" } else { "" },
                        "aria-pressed": "{rehearsal.only == only}",
                        onclick: move |_| hear_only(player, only),
                        "{name}"
                    }
                }
            }
            if let Some(second) = noting() {
                input {
                    class: "rehearse-note",
                    r#type: "text",
                    placeholder: "What is there at {hour(second)}?",
                    "aria-label": "What is there at {hour(second)}?",
                    maxlength: "200",
                    autofocus: true,
                    onmounted: move |field| async move {
                        let _ = field.set_focus(true).await;
                    },
                    // Not bound to it: drawn again meanwhile, a value written
                    // back while typing loses keys.
                    oninput: move |event| text.set(event.value()),
                    onkeydown: move |event: KeyboardEvent| match event.key() {
                        Key::Enter => keep(),
                        Key::Escape => noting.set(None),
                        _ => {}
                    },
                }
                button {
                    class: "primary",
                    disabled: keeping() || building,
                    title: if building { NOTE_STOPS_BUILD } else { "" },
                    onclick: move |_| keep(),
                    "Keep the note"
                }
                button { disabled: keeping(), onclick: move |_| noting.set(None), "Never mind" }
            } else {
                button {
                    "data-key": "n",
                    disabled: building || !held,
                    title: if building { NOTE_STOPS_BUILD } else { lacks },
                    onclick: move |_| {
                        text.set(String::new());
                        let now = NOW.peek().clone().filter(|doc| doc.id == set);
                        noting.set(now.and_then(|doc| second_now(&player.peek_session(), player.position.peek().0, &doc)));
                    },
                    "Note this moment"
                    super::playing::KeyName { name: "N" }
                }
                button {
                    disabled: !held,
                    title: lacks,
                    onclick: move |_| {
                        let session = player.peek_session();
                        let into = session.transition_near(session.position).and_then(|row| session.queue.get(row));
                        if let Some(track) = into {
                            check_transition(set, track.id);
                            library.go(View::Dj);
                        }
                    },
                    "Fix this transition"
                }
            }
        }
    }
}

/// In the player: the night of set `set`, to press anywhere on.
#[component]
pub fn Rehearsed(set: i64) -> Element {
    let doc = use_resource(use_reactive!(|set| {
        let _ = RELOAD();
        async move { backend().set(set).await.map_err(|err| failure(&err)) }
    }));
    rsx! {
        match doc.read().clone() {
            Some(Ok(doc)) => rsx! { WholeNight { doc } },
            Some(Err(why)) => rsx! { p { class: "muted", "Its night can't be drawn: {why}" } },
            None => rsx! { div { class: "playing-night" } },
        }
    }
}

#[component]
fn WholeNight(doc: SetDoc) -> Element {
    let player = use_context::<Player>();
    use_effect(use_reactive!(|doc| read_now(&doc)));
    let night = use_night(&doc, true);
    let guest = *player.may.read() == May::Request;
    let only = player.rehearsal.read().as_ref().is_some_and(|rehearsal| rehearsal.only);
    rsx! {
        div { class: "playing-night",
            NightScroll { width: night.width, fit: true,
                Timeline {
                    laid: night.laid.clone(),
                    // Too narrow for them, they would hide it and each other.
                    names: if (night.width)() < NARROW { HashMap::new() } else { night.names.clone() },
                    now_x: None,
                    chosen: None,
                    picked: None,
                    curve: doc.curve.clone(),
                    notes: note_marks(&doc.notes, &night.laid),
                    rehearsed: Some(doc.id),
                    moving: false,
                    choosing: false,
                }
                if !guest {
                    Press {
                        laid: night.laid.clone(),
                        whole: true,
                        at: {
                            let doc = doc.clone();
                            move |second| set(player, doc.clone(), At::Second(second), None)
                        },
                    }
                }
            }
        }
        if !is_as_now(&player.session(), &doc) {
            Changed { doc }
        }
        if player.trouble.read().as_ref().is_some_and(waits) {
            Waits {}
        } else {
            p { class: "muted rehearse-words",
                Hour { before: "It is ", after: " in your night. " }
                if only { "Next goes to the next transition." } else { "Next goes to the next track." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::RemoteTrack;
    use stelly_core::sets::{SetTrack, Slot};

    fn set_of(ids: &[i64], out: f64) -> SetDoc {
        let ways = ids[1..].iter().map(|&to| MixWay { to, out_at: (out, out + 20.0), ..MixWay::default() }).collect();
        SetDoc {
            id: 5,
            slot: Some(Slot { start: 23 * 60, end: 60, ..Slot::default() }),
            tracks: ids.iter().map(|&id| SetTrack { id, ..SetTrack::default() }).collect(),
            lengths: vec![Some(300.0); ids.len()],
            plan: MixPlan { tracks: ids.to_vec(), ways, ..MixPlan::default() },
            ..SetDoc::default()
        }
    }

    fn rehearsing(doc: &SetDoc) -> Session {
        let mut session = Session::default();
        let pieces = render_runs(doc)
            .into_iter()
            .map(|run| {
                let cues = run.tracks.iter().map(|&track_id| crate::api::MixCue { track_id, enters: 0.0, leaves: 0.0, transition: None, swap: None, own: None }).collect();
                SetPiece { tracks: run.tracks.iter().map(|&id| RemoteTrack { id, title: format!("t{id}"), ..Default::default() }).collect(), kind: Some(GroupKind::Mix(MixSegment { cues, ways: run.ways, ..MixSegment::default() })) }
            })
            .collect();
        session.apply(Op::Rehearse { rehearsal: night_of(doc, false), name: "Saturday".into(), pieces, parts: vec![], second: 0.0, into: None }, 0, 1).unwrap();
        session
    }

    #[test]
    fn a_set_changed_since_is_not_what_is_heard() {
        let doc = set_of(&[1, 2, 3], 200.0);
        let session = rehearsing(&doc);
        assert!(is_as_now(&session, &doc));
        assert!(is_as_now(&session, &SetDoc { name: "Friday".into(), revision: 9, notes: vec![Default::default()], ..doc.clone() }), "nothing one hears");
        assert!(!is_as_now(&session, &set_of(&[1, 2, 3], 180.0)), "another way");
        assert!(!is_as_now(&session, &set_of(&[1, 3, 2], 200.0)));
        assert!(!is_as_now(&session, &SetDoc { id: 6, ..doc.clone() }));
        assert!(!is_as_now(&Session::default(), &doc));
    }

    /// One track fewer before it, or another way into it, the track playing is
    /// at another hour of the set as it is now.
    #[test]
    fn where_it_is_in_a_set_changed_since_goes_by_the_track_playing() {
        let doc = set_of(&[1, 2, 3, 4], 200.0);
        let mut session = rehearsing(&doc);
        session.index = 2;
        assert_eq!(second_now(&session, 0.0, &doc), session.night_second(0.0));
        // 3 played from 410 and now does from 210.
        let shorter = set_of(&[1, 3, 4], 200.0);
        assert_eq!(second_now(&session, 50.0, &shorter), Some(260.0));
        assert_eq!(second_now(&session, 9999.0, &shorter), Some(410.0), "no further than it plays");
        assert_eq!(second_now(&session, 50.0, &set_of(&[1, 2, 4], 200.0)), None, "taken out");
        session.index = 3;
        assert_eq!(second_now(&session, 40.0, &shorter), Some(450.0), "the last");
    }

    #[test]
    fn the_night_is_told_by_its_slot() {
        let night = night_of(&set_of(&[1, 2], 200.0), true);
        assert_eq!((night.set, night.from, night.only), (Some(5), Some(23 * 60), true));
        assert_eq!(night.starts, [(1, 0.0), (2, 210.0)]);
        assert_eq!(night.ends, 510.0);
    }

    #[test]
    fn a_pair_is_known_by_its_way() {
        let way = |out: f64| MixWay { to: 2, out_at: (out, out + 20.0), ..MixWay::default() };
        let mut session = rehearsing(&set_of(&[1, 2], 200.0));
        assert!(!is_pair(&session, 1, &way(200.0)), "a set of two is a set");
        session.rehearsal.as_mut().unwrap().set = None;
        assert!(is_pair(&session, 1, &way(200.0)) && !is_pair(&session, 1, &way(100.0)) && !is_pair(&session, 3, &way(200.0)));
    }
}
