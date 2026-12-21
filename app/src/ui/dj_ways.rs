//! Choosing how one track of the queue goes into the next: what the way
//! chooser is asked for a gap (`how_to_choose`), whether a gap's way out is
//! already being heard, the tempo the ways are asked at, which is the run's
//! first track's, or the track's own when it plays plainly, and choosing a
//! way or a cut. In a mix segment still following its plan a way chosen is
//! an edit of the mix, rendered and landed as every edit is, see
//! `mix_edit::reway`; anywhere else it is a pick the mixed queue's mixer
//! honours, see `Session::picks`. A gap whose way out is already being
//! heard is shown, not changed.

use super::generate::Generator;
use super::mix_edit::{already_mixing_out, reway, reway_in, way_label};
use super::player::{pick_way, Player};
use super::waveform::Along;
use super::side::title_for;
use crate::api::MixWay;
use crate::backend::backend;
use crate::session::{Pick, Session};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;

/// How a way chosen for a gap is put in: as an edit of the mix the gap is
/// in, its track `at` mixing out by it, or as a pick of the mixed queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choose {
    Reway { group: u64, at: usize },
    Pick,
}

/// How a way chosen for the gap after the row at `row` goes in: by an edit
/// of the mix when the row and the next are two of a mix's tracks one after
/// the other, still following its plan; else as a pick.
pub fn how_to_choose(session: &Session, row: usize) -> Choose {
    match (session.mixed(row), session.mixed(row + 1)) {
        (Some(here), Some(next)) if here.group == next.group && next.cue == here.cue + 1 => Choose::Reway { group: here.group, at: here.cue },
        _ => Choose::Pick,
    }
}

/// Whether the way out of the row at `row` is already being heard: a row
/// played, or the one playing once the stream it plays from is mixing it out.
pub fn heard(session: &Session, row: usize) -> bool {
    if row != session.index {
        return row < session.index;
    }
    session.streamed(row).is_some_and(|streamed| {
        let at = streamed.start + session.position.clamp(0.0, streamed.length());
        streamed.render.open_from(at) > streamed.cue
    })
}

/// The track whose tempo the ways out of the row at `row` are ranked at:
/// the first of the stream it plays from, none when that is itself or it
/// plays plainly, at its own tempo.
pub fn tempo_track(session: &Session, row: usize) -> Option<i64> {
    let from = session.queue.get(row)?.id;
    session.streamed(row).map(|streamed| streamed.anchor()).filter(|anchor| *anchor != from)
}

/// The second of its own the row at `row` has got to when it is the one
/// playing, before which no way out of it is of use any more.
pub fn played_to(session: &Session, row: usize) -> Option<f64> {
    if row != session.index {
        return None;
    }
    match session.streamed(row) {
        Some(streamed) => {
            let own = streamed.render.cues.get(streamed.cue)?.own;
            Along { start: streamed.start, own }.own_at(session.position)
        }
        None => Some(session.position),
    }
}

/// The two tracks either side of the gap after the row at `row`, when the
/// gap is still between them and its way out is not being heard; else why
/// not, said on the DJ view too.
fn open_gap(session: &Session, row: usize, to: Option<i64>, generator: Option<Generator>) -> Result<(i64, i64), String> {
    let Some(here) = session.queue.get(row) else {
        return Err("the queue changed around there meanwhile: choose again".into());
    };
    let near = session.group_of(here.id).map_or(0, |group| group.id);
    let next = session.queue.get(row + 1).map(|track| track.id).filter(|next| to.is_none_or(|to| to == *next));
    let refused = match next {
        None => "the queue changed around there meanwhile: choose again".to_string(),
        Some(_) if heard(session, row) => already_mixing_out(&here.title),
        Some(next) => return Ok((here.id, next)),
    };
    tell(generator, near, refused.clone());
    Err(refused)
}

/// Play the gap after the row at `row` by `way` from now on, see the
/// module's comment, undone as `label`, else as the way into the next.
/// Refused, saying why, when the queue has changed around the gap or its
/// way out is already being heard; whether it was not.
pub fn choose_way(player: Player, row: usize, way: MixWay, label: Option<String>) -> bool {
    let session = player.session();
    let generator = try_consume_context::<Generator>();
    let Ok((from, to)) = open_gap(&session, row, Some(way.to), generator) else { return false };
    let label = label.unwrap_or_else(|| way_label(&session, to));
    match (how_to_choose(&session, row), generator) {
        (Choose::Reway { group, at }, Some(generator)) => reway_in(player, generator, group, at, way, label),
        (Choose::Reway { group, at }, None) => {
            spawn_forever(async move {
                let _ = reway(player, group, at, way, label).await;
            });
        }
        (Choose::Pick, _) => pick_way(player, Pick { from, to, way: Some(way) }, label),
    }
    true
}

/// Cut the mixed queue at the gap after the row at `row`, as the listener's
/// pick, see `Session::picks`, undone as `label`, else as the way into the
/// next. Refused, saying why, when the queue has changed around the gap or
/// its way out is already being heard.
pub fn cut_here(player: Player, row: usize, label: Option<String>) -> Result<(), String> {
    let session = player.session();
    let (from, to) = open_gap(&session, row, None, try_consume_context::<Generator>())?;
    let label = label.unwrap_or_else(|| way_label(&session, to));
    pick_way(player, Pick { from, to, way: None }, label);
    Ok(())
}

/// Say on the DJ view, by segment `group`'s card, why a choice was refused.
pub(super) fn tell(generator: Option<Generator>, group: u64, message: String) {
    let Some(mut generator) = generator else { return };
    generator.about.set(Some(group));
    generator.failed.set(true);
    generator.status.set(Some(message));
}

/// The keys of the gap's two tracks, for the key moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Keys {
    from: Option<String>,
    to: Option<String>,
}

/// The best ways from `from` into `to` at the tempo of `tempo_of`, or
/// `from`'s own, out of `from` after its second `after`, at most `count` of
/// them, with the two keys. With `soonest`, the best out of each phrase
/// instead, the one leaving soonest first.
pub(super) async fn ranked(from: i64, to: i64, tempo_of: Option<i64>, after: Option<f64>, soonest: bool, count: usize) -> Result<(Vec<MixWay>, Keys), String> {
    let ids: Vec<i64> = [from, to].into_iter().chain(tempo_of).collect();
    let briefs = backend().mix_briefs(ids).await.unwrap_or_default();
    let brief = |id: i64| briefs.iter().find(|brief| brief.track_id == id);
    let tempo = tempo_of.and_then(|id| brief(id)?.bpm);
    let keys = Keys { from: brief(from).and_then(|brief| brief.camelot.clone()), to: brief(to).and_then(|brief| brief.camelot.clone()) };
    let ways = backend().mix_ways(from, to, tempo, after, soonest, count).await.map_err(|err| crate::ui::generate::failure(&err))?;
    let ways = ways.ok_or_else(|| format!("{} or {} is not analysed for mixing", title_for(from), title_for(to)))?;
    Ok((ways, keys))
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::api::MixCue;
    use crate::catalogue::RemoteTrack;
    use crate::session::{Group, GroupKind, MixSegment};

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, duration: Some(300), ..RemoteTrack::default() }
    }

    /// A queue of 1, then a mix of 11, 12 and 13, then 5.
    fn session() -> Session {
        let cue = |track_id, enters: f64| MixCue { track_id, enters, leaves: enters + 130.0, transition: None, swap: None, own: None };
        let mix = MixSegment {
            key: "k".into(),
            seconds: 330.0,
            cues: vec![cue(11, 0.0), cue(12, 100.0), cue(13, 200.0)],
            ways: vec![MixWay { to: 12, ..MixWay::default() }, MixWay { to: 13, ..MixWay::default() }],
            ..MixSegment::default()
        };
        Session {
            queue: [1, 11, 12, 13, 5].into_iter().map(track).collect(),
            groups: vec![
                Group { id: 1, kind: GroupKind::Added, tracks: vec![1, 5], continued: false },
                Group { id: 2, kind: GroupKind::Mix(mix), tracks: vec![11, 12, 13], continued: false },
            ],
            mixed: true,
            ..Session::default()
        }
    }

    #[test]
    fn choose_way_in_a_mix_rewires_the_plan_else_picks() {
        let mut session = session();
        assert_eq!(how_to_choose(&session, 1), Choose::Reway { group: 2, at: 0 });
        assert_eq!(how_to_choose(&session, 2), Choose::Reway { group: 2, at: 1 });
        assert_eq!(how_to_choose(&session, 0), Choose::Pick, "into the mix from a plain row");
        assert_eq!(how_to_choose(&session, 3), Choose::Pick, "out of the mix's last");
        // A mix's row moved off its plan plays plainly: a pick.
        session.queue.swap(2, 3);
        assert_eq!(how_to_choose(&session, 1), Choose::Pick);
    }

    /// The session with the mix's first track mixing out from 100 to 130
    /// of the stream, its own seconds 20 behind the stream's.
    fn playing() -> Session {
        let mut session = session();
        if let GroupKind::Mix(mix) = &mut session.groups[1].kind {
            mix.cues[0].transition = Some((100.0, 130.0));
            mix.cues[0].swap = Some(115.0);
            mix.cues[0].own = Some((-20.0, 1.0));
            mix.cues[1].transition = Some((200.0, 230.0));
            mix.cues[1].swap = Some(215.0);
        }
        session.mixed = false;
        session.index = 1;
        session
    }

    #[test]
    fn a_way_out_being_heard_is_not_changed() {
        let mut session = playing();
        session.position = 50.0;
        assert!(!heard(&session, 1), "not mixing out yet");
        assert!(!heard(&session, 2));
        assert!(heard(&session, 0), "played");
        session.position = 105.0;
        assert!(heard(&session, 1), "mixing out into 12");
        assert!(!heard(&session, 2));

        // A track played plainly is never heard mixing out.
        session.index = 0;
        session.position = 290.0;
        assert!(!heard(&session, 0));
    }

    #[test]
    fn the_ways_are_asked_at_the_runs_tempo_after_what_has_played() {
        let mut session = playing();
        session.position = 50.0;
        assert_eq!(tempo_track(&session, 1), None, "the stream's first: its own tempo");
        assert_eq!(tempo_track(&session, 2), Some(11), "the stream's first track's");
        assert_eq!(tempo_track(&session, 0), None, "played plainly");
        assert_eq!(played_to(&session, 1), Some(70.0), "in its own seconds");
        assert_eq!(played_to(&session, 2), None, "not playing");
        session.index = 0;
        assert_eq!(played_to(&session, 0), Some(50.0));
    }
}
