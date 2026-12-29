//! Hearing a set before its night, in the player: what puts it on from
//! wherever one asks, a track, a transition or a second of the night, and what
//! is done with it while it plays. Two tracks going into each other, and a
//! part of a track that would take a gone one's place, are heard the same way.

use super::generate::{as_remote, failure, mix_rows};
use super::place::{say, Since};
use super::player::{hear_only, rehearse, rehearse_to, toggle, Player};
use super::sets::pieces_of;
use super::icons;
use crate::api::{MixPlan, MixWay, Offer};
use crate::backend::backend;
use crate::session::{GroupKind, MixSegment, Op, Part, Rehearsal, Session, SetPiece};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;
use stelly_core::sets::{last_plays_for, render_runs, starts, SetDoc};

/// What an older server is said to lack, where a rehearsal is offered.
pub const OLD_SERVER: &str = "Update the server to rehearse here.";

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
    Part(i64),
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
        let pieces = pieces_of(&doc, render_runs(&doc)).await;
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

/// Hear the part of `offer` that would take a gone track's place.
pub fn part(player: Player, offer: &Offer) {
    let track = as_remote(&offer.track);
    let parts = vec![Part { track: track.id, from: offer.from, until: offer.until, why: offer.words() }];
    let name = track.title.clone();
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
        return rsx! {
            if named { span { class: "muted", "{OLD_SERVER}" } }
        };
    }
    let words = if playing { "Pause" } else { "Rehearse this transition" };
    rsx! {
        button {
            class: if named { "" } else { "icon-btn" },
            "aria-label": "{words}",
            title: "{words}",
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
