//! The way chooser of a gap of the DJ view's timeline: the best few ways
//! from the track before the gap into the one after, as `/api/mix/ways`
//! ranks them at the tempo the two would play at, the tempo of the stream
//! the gap's run plays from, which is its first track's, or the track's own
//! when it plays plainly. Each says where it mixes out of the one and into
//! the other, how long it takes, how the tempo and the key move, its score,
//! and can be heard, see `mix_preview`; the way the gap mixes by now is
//! marked. Under them, how the way chosen is blended: a bass swap, a
//! crossfade, or a cut.
//!
//! Choosing a way, or another blend for it, plays it from then on. In a mix
//! segment still following its plan it is an edit of the mix, rendered and
//! landed as every edit is, see `mix_edit::reway`; anywhere else it is a
//! pick the mixed queue's mixer honours, see `Session::picks`. A gap of the
//! mixed queue can also be cut, a gap the mixed queue cuts mixed by picking
//! a way, and a gap picked for given back to the mixer's own choice. A gap
//! whose way out is already being heard is shown, not changed. Once a way
//! is chosen, the chooser moves on to the next gap the timeline shows that
//! is still the server's to plan, and closes when there is none.
//!
//! It opens from a mixed gap's score, or a cut gap's *mix…*, and stays with the gap's first track while
//! rows move, one at a time, under the timeline as the picker does.

use super::dj::{link, next_unplanned, shown_end, Link, AIM, MIX_NOW_LEAD};
use super::generate::Generator;
use super::mix_edit::{already_mixing_out, reway, reway_in, way_label};
use super::mix_next::{key_move, level_class, level_words, tempo_change};
use super::mix_preview::{Hear, HearLine};
use super::onward::{onward_words, use_onward_at};
use super::player::{pick_way, unpick_way, Player};
use super::waveform::Along;
use super::{icons, side::title_for};
use crate::api::{Blend, MixWay};
use crate::backend::backend;
use crate::session::{Pick, Session};
use dioxus::core::spawn_forever;
use dioxus::prelude::*;

/// The gap whose ways are open, by the track before it.
pub static WAYS_OPEN: GlobalSignal<Option<i64>> = Signal::global(|| None);

/// Where the chooser is once the gap after `clicked` is selected: it follows
/// the selection while it is open, so the ways further ahead can be planned
/// gap by gap, and stays shut while it is shut.
pub fn follow(open: Option<i64>, clicked: i64) -> Option<i64> {
    open.map(|_| clicked)
}

/// How many ways are listed.
const SHOWN: usize = 5;

/// How a way chosen for a gap is put in: as an edit of the mix the gap is
/// in, its track `at` mixing out by it, or as a pick of the mixed queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choose {
    Reway { group: u64, at: usize },
    Pick,
}

/// A clock of seconds, "3:02".
fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Where a way mixes out and in, each in its own track's seconds, and how
/// long it takes: "out 3:02 · in 0:16 · 32 s".
pub fn way_line(way: &MixWay) -> String {
    let length = (way.out_at.1 - way.out_at.0).max(0.0).round();
    format!("out {} · in {} · {length:.0} s", clock(way.out_at.0), clock(way.into_at.0))
}

/// Whether `way` is the one the gap mixes by now: the same phrases out and
/// in, however it is ranked or blended.
pub fn is_current(way: &MixWay, current: Option<&MixWay>) -> bool {
    current.is_some_and(|current| (current.to, current.out, current.into) == (way.to, way.out, way.into))
}

/// The ways to list, each with whether it is the current one: the best
/// `SHOWN`, the current one as it plays in place of its ranked copy, and
/// first when it is not among them.
pub fn listed(ways: Vec<MixWay>, current: Option<&MixWay>) -> Vec<(MixWay, bool)> {
    let mut listed: Vec<(MixWay, bool)> = ways
        .into_iter()
        .take(SHOWN)
        .map(|way| match current.filter(|current| is_current(&way, Some(current))) {
            Some(current) => (current.clone(), true),
            None => (way, false),
        })
        .collect();
    if let Some(current) = current.filter(|_| !listed.iter().any(|(_, mark)| *mark)) {
        listed.truncate(SHOWN - 1);
        listed.insert(0, (current.clone(), true));
    }
    listed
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

/// What a gap offers: its ways to choose from, cutting there, and giving a
/// pick there back to the mixer's own choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offers {
    pub ways: bool,
    pub cut: bool,
    pub unpick: bool,
}

/// What the gap after the row at `row` offers. A mixed gap and one the
/// mixed queue cuts both have their ways; a mixed queue's mixed gap, not a
/// mix's own, can be cut; a gap the listener picked for can be given back.
/// A gap whose way out is being heard shows its ways and changes nothing.
/// The track playing on its own offers nothing: the mixed queue's mixer
/// lays out from the next track, so nothing chosen there would be heard.
pub fn offers(session: &Session, row: usize) -> Offers {
    if row == session.index && session.streamed(row).is_none() {
        return Offers::default();
    }
    let ways = matches!(link(session, row), Some(Link::Mixed(_) | Link::Cut));
    if !ways || heard(session, row) {
        return Offers { ways, ..Offers::default() };
    }
    let queue = matches!(how_to_choose(session, row), Choose::Pick);
    let mixed = matches!(link(session, row), Some(Link::Mixed(_)));
    Offers { ways, cut: queue && mixed && session.mixed, unpick: queue && picked(session, row).is_some() }
}

/// The two tracks either side of the gap after the row at `row`, when the
/// listener has picked how the one goes into the other.
fn picked(session: &Session, row: usize) -> Option<(i64, i64)> {
    let (from, to) = (session.queue.get(row)?.id, session.queue.get(row + 1)?.id);
    session.picks.iter().any(|pick| (pick.from, pick.to) == (from, to)).then_some((from, to))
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

/// The second of its own after which a way out of the row at `row` is
/// offered: none for a row still to come; for the one playing, `MIX_NOW_LEAD`
/// past where it has got to, as Mix now asks, so a way chosen can be
/// rendered before it is heard.
pub fn ways_after(session: &Session, row: usize) -> Option<f64> {
    played_to(session, row).map(|played| played + MIX_NOW_LEAD)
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

/// Once a way is chosen in the chooser for the gap after the row at `row`,
/// the chooser and the selection move on to the next gap the timeline shows
/// that is still the server's to plan, see `dj::next_unplanned`, so a set
/// is planned gap by gap; with none left the chooser closes, the selection
/// staying where it was.
fn move_on(player: Player, row: usize) {
    let session = player.peek_session();
    let next = next_unplanned(&session, row, shown_end(&session)).map(|row| session.queue[row].id);
    if next.is_some() {
        *AIM.write() = next;
    }
    *WAYS_OPEN.write() = next;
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

/// Give the gap after the row at `row` back to the mixer's own choice.
pub fn give_back(player: Player, row: usize) {
    let session = player.session();
    if let Ok((from, to)) = open_gap(&session, row, None, try_consume_context::<Generator>()) {
        unpick_way(player, from, to, way_label(&session, to));
    }
}

/// Say on the DJ view, by segment `group`'s card, why a choice was refused.
pub(super) fn tell(generator: Option<Generator>, group: u64, message: String) {
    let Some(mut generator) = generator else { return };
    generator.about.set(Some(group));
    generator.failed.set(true);
    generator.status.set(Some(message));
}

/// The DJ view's way chooser, for the gap open, when it is still one of the
/// timeline's; nothing otherwise.
#[component]
pub fn DjWays() -> Element {
    let player = use_context::<Player>();
    let open = *WAYS_OPEN.read();
    let session = player.session();
    let Some(from) = open else { return rsx! {} };
    let Some(row) = session.queue.iter().position(|track| track.id == from).filter(|row| *row >= session.index) else {
        return rsx! {};
    };
    let Some(to) = session.queue.get(row + 1).map(|track| track.id) else { return rsx! {} };
    if !offers(&session, row).ways {
        return rsx! {};
    }
    let current = match link(&session, row) {
        Some(Link::Mixed(way)) => way,
        _ => None,
    };
    rsx! {
        for (from, to) in std::iter::once((from, to)) {
            WayChooser { key: "{from}-{to}", row, from, to, current: current.clone() }
        }
    }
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
    let ways = backend().mix_ways(from, to, tempo, after, soonest, count).await.map_err(|err| format!("{err:#}"))?;
    let ways = ways.ok_or_else(|| format!("{} or {} is not analysed for mixing", title_for(from), title_for(to)))?;
    Ok((ways, keys))
}

/// The chooser for the gap after the row at `row`, from `from` into `to`,
/// which mixes by `current` now when it mixes. What it asks is fixed when it
/// opens; choosing checks the gap is still the same, see `choose_way`.
#[component]
pub fn WayChooser(row: usize, from: i64, to: i64, current: Option<MixWay>) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let session = player.session();
    let asked = use_hook(|| (tempo_track(&session, row), ways_after(&session, row)));
    let ways = use_resource(move || async move { ranked(from, to, asked.0, asked.1, false, SHOWN).await });
    // The way the blend switch is for, by its phrases out and in: the
    // current one until another is clicked.
    let mut selected = use_signal(|| current.as_ref().map(|way| (way.out, way.into)));
    let fixed = heard(&session, row);
    let offered = offers(&session, row);
    let busy = *generator.busy.read();
    let title = |id: i64| session.queue.iter().find(|track| track.id == id).map_or_else(|| title_for(id), |track| track.title.clone());
    let place = format!("from {} into {}", title(from), title(to));
    // How many ways lead on from `to`, said once in the head, at the tempo
    // the ways are ranked at.
    let onward = onward_words(use_onward_at(vec![to], asked.0).get(&to).copied().flatten());

    let close = move |event: Event<MouseData>| {
        event.stop_propagation();
        *WAYS_OPEN.write() = None;
    };
    let list = match &*ways.read() {
        Some(Ok((ways, keys))) => Ok((listed(ways.clone(), current.as_ref()), keys.clone())),
        Some(Err(err)) => Err(Some(err.clone())),
        None => Err(None),
    };
    let chosen = list.as_ref().ok().and_then(|(list, _)| {
        let selected = selected()?;
        list.iter().find(|(way, _)| (way.out, way.into) == selected).cloned()
    });

    rsx! {
        div {
            class: "mix-pick dj-ways clickable",
            onclick: move |event: Event<MouseData>| event.stop_propagation(),
            div { class: "mix-pick-head",
                div { class: "mix-pick-title",
                    span { class: "title ellipsis", "Ways to mix" }
                    span { class: "muted ellipsis", "{place}" }
                    if !onward.is_empty() {
                        span { class: "muted ellipsis", title: "how many tracks mix well out of the one it goes into", "{onward} from there" }
                    }
                }
                button { class: "icon-btn", title: "close", onclick: close, {icons::close()} }
            }
            if fixed {
                p { class: "muted mix-pick-note", "already mixing: the way out is being heard, so it can no longer change" }
            } else if current.is_none() {
                p { class: "muted mix-pick-note", "cut here now: choose a way to mix the two instead" }
            }
            match list {
                Err(None) => rsx! { p { class: "muted mix-pick-note", "weighing the ways…" } },
                Err(Some(err)) => rsx! { p { class: "muted mix-pick-note", "{err}" } },
                Ok((list, _)) if list.is_empty() => rsx! {
                    p { class: "muted mix-pick-note", "no phrases of the two mix within the tempo the run plays at" }
                },
                Ok((list, keys)) => rsx! {
                    ul { class: "mix-pick-list",
                        for (way, mark) in list {
                            WayRow {
                                key: "{way.out}-{way.into}",
                                row,
                                from,
                                way: way.clone(),
                                keys: keys.clone(),
                                current: mark,
                                selected: selected() == Some((way.out, way.into)),
                                fixed: fixed || busy,
                                onselect: move |phrases| selected.set(Some(phrases)),
                            }
                        }
                    }
                    HearLine { to }
                },
            }
            if let Some((way, mark)) = chosen {
                BlendSwitch { row, way, current: mark, fixed: fixed || busy }
            }
            if offered.cut || offered.unpick {
                div { class: "dj-ways-actions",
                    if offered.cut {
                        button {
                            class: "chip",
                            title: "cut from the one into the other here rather than mix them",
                            disabled: busy,
                            onclick: move |event: Event<MouseData>| {
                                event.stop_propagation();
                                let _ = cut_here(player, row, None);
                            },
                            "cut here"
                        }
                    }
                    if offered.unpick {
                        button {
                            class: "chip",
                            title: "forget what was picked here, and mix or cut as the server finds best",
                            disabled: busy,
                            onclick: move |event: Event<MouseData>| {
                                event.stop_propagation();
                                give_back(player, row);
                            },
                            "back to the server's choice"
                        }
                    }
                }
            }
        }
    }
}

/// One way of the chooser: where it mixes out and in and for how long, its
/// tempo change and key move, its score, the way to hear it, and to choose
/// it unless it is the current one. Clicked, the blend switch is for it.
#[component]
fn WayRow(row: usize, from: i64, way: MixWay, keys: Keys, current: bool, selected: bool, fixed: bool, onselect: EventHandler<(usize, usize)>) -> Element {
    let player = use_context::<Player>();
    let line = way_line(&way);
    let moves = [tempo_change(way.ratio), key_move(keys.from.as_deref(), keys.to.as_deref(), way.key_steps)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let class = match (current, selected) {
        (true, true) => "mix-pick-row dj-way current selected",
        (true, false) => "mix-pick-row dj-way current",
        (false, true) => "mix-pick-row dj-way selected",
        (false, false) => "mix-pick-row dj-way",
    };
    let phrases = (way.out, way.into);
    let way_level = stelly_core::mixing::level_of_score(way.score);
    rsx! {
        li { class: "{class}", onclick: move |_| onselect.call(phrases),
            div { class: "mix-pick-main",
                span { class: "mix-pick-detail ellipsis", "{line}" }
                if !moves.is_empty() {
                    span { class: "mix-pick-detail muted ellipsis", "{moves}" }
                }
            }
            span { class: "mix-next-score {level_class(way_level)}", title: "how well the two mix this way", "{level_words(way_level)}" }
            div { class: "row-actions",
                Hear { from, way: way.clone() }
                if current {
                    span { class: "card-label", "now" }
                } else if !fixed {
                    button {
                        class: "mix-pick-choose",
                        title: "mix the two this way from now on",
                        onclick: {
                            let way = way.clone();
                            move |event: Event<MouseData>| {
                                event.stop_propagation();
                                onselect.call(phrases);
                                if choose_way(player, row, way.clone(), None) {
                                    move_on(player, row);
                                }
                            }
                        },
                        "choose"
                    }
                }
            }
        }
    }
}

/// How the way chosen is blended. Clicked, the way is chosen blended so:
/// for the current way, only its blend changes. None lit while the render
/// blends it its own way.
#[component]
fn BlendSwitch(row: usize, way: MixWay, current: bool, fixed: bool) -> Element {
    let player = use_context::<Player>();
    let lit = way.blend.filter(|_| current);
    rsx! {
        div { class: "dj-ways-blend",
            span { class: "muted", if current { "blended as" } else { "blend it as" } }
            for (blend, word, hint) in [
                (Blend::BassSwap, "bass swap", "the basses handed over at once, under a fade"),
                (Blend::Crossfade, "crossfade", "one faded into the other, evenly"),
                (Blend::Cut, "cut", "the next comes in hard at the hand-over"),
            ] {
                button {
                    key: "{word}",
                    class: if lit == Some(blend) { "chip active" } else { "chip" },
                    title: "{hint}",
                    disabled: fixed || lit == Some(blend),
                    onclick: {
                        let way = way.clone();
                        move |event: Event<MouseData>| {
                            event.stop_propagation();
                            // Another blend for the way it mixes by stays on
                            // the gap; another way moves on.
                            if choose_way(player, row, MixWay { blend: Some(blend), ..way.clone() }, None) && !current {
                                move_on(player, row);
                            }
                        }
                    },
                    "{word}"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_chooser_follows_the_gap_selected_while_open() {
        assert_eq!(follow(Some(11), 13), Some(13), "moves to the gap selected further on");
        assert_eq!(follow(None, 13), None, "a shut chooser stays shut");
    }
    use super::*;
    use crate::api::MixCue;
    use crate::catalogue::RemoteTrack;
    use crate::session::{Group, GroupKind, MixSegment};

    #[test]
    fn way_line_reads_out_in_and_length() {
        let way = MixWay { out_at: (182.0, 214.0), into_at: (16.0, 48.0), ..MixWay::default() };
        assert_eq!(way_line(&way), "out 3:02 · in 0:16 · 32 s");
    }

    #[test]
    fn the_current_way_is_marked_by_its_phrases() {
        let current = MixWay { to: 2, score: 0.8, out: 5, into: 1, out_at: (182.0, 214.0), into_at: (16.0, 48.0), ..MixWay::default() };
        let same = MixWay { score: 0.6, ..current.clone() };
        let other = MixWay { out: 6, out_at: (214.0, 246.0), ..current.clone() };
        assert!(is_current(&same, Some(&current)), "the same phrases, though ranked otherwise");
        assert!(!is_current(&other, Some(&current)));
        assert!(!is_current(&same, None));
    }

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

    #[test]
    fn the_current_way_is_listed_as_it_plays_and_first_when_not_ranked() {
        let way = |out: usize, score: f64| MixWay { to: 2, out, into: 1, score, ..MixWay::default() };
        let current = MixWay { blend: Some(Blend::Cut), ..way(3, 0.5) };
        let ranked: Vec<MixWay> = (0..7).map(|out| way(out, 1.0 - out as f64 / 10.0)).collect();

        let list = listed(ranked.clone(), Some(&current));
        assert_eq!(list.len(), SHOWN);
        assert_eq!(list.iter().filter(|(_, mark)| *mark).count(), 1);
        assert_eq!(list[3], (current.clone(), true), "in its place, blended as it plays");

        let far = MixWay { out: 9, ..current.clone() };
        let list = listed(ranked.clone(), Some(&far));
        assert_eq!(list.len(), SHOWN);
        assert_eq!(list[0], (far, true), "not among the best: first");
        assert_eq!(list[1].0.out, 0);

        assert!(listed(ranked, None).iter().all(|(_, mark)| !mark));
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

    #[test]
    fn the_ways_out_of_the_track_playing_start_far_enough_ahead_to_render() {
        let mut session = playing();
        session.position = 50.0;
        assert_eq!(ways_after(&session, 1), Some(70.0 + MIX_NOW_LEAD), "as Mix now asks");
        assert_eq!(ways_after(&session, 2), None, "not playing: any of its ways");
    }

    #[test]
    fn a_cut_gap_offers_mixing_a_mixed_one_a_cut_and_a_pick_giving_back() {
        let mut session = playing();
        session.position = 50.0;
        let all = |cut, unpick| Offers { ways: true, cut, unpick };
        // Not mixed: the mix's own gaps are edits of it, the rest plays whole.
        assert_eq!(offers(&session, 1), all(false, false), "a mix's gap: its ways, as an edit");
        assert_eq!(offers(&session, 3), Offers::default(), "played whole");

        // Mixed, the server cutting out of 13 into 5.
        session.mixed = true;
        session.cuts = vec![13];
        assert_eq!(offers(&session, 3), all(false, false), "a cut: mixed by picking a way");
        assert_eq!(offers(&session, 0), Offers::default(), "the server has not said");

        // A run of the mixed queue from 13 into 5: a pick there, or a cut.
        let run = MixSegment {
            key: "run".into(),
            seconds: 330.0,
            cues: [13, 5].iter().zip([0.0, 100.0]).map(|(&track_id, enters)| MixCue { track_id, enters, leaves: enters + 130.0, transition: None, swap: None, own: None }).collect(),
            ways: vec![MixWay { to: 5, ..MixWay::default() }],
            ..MixSegment::default()
        };
        session.cuts.clear();
        session.mixing = vec![run];
        assert_eq!(offers(&session, 3), all(true, false));
        session.picks = vec![Pick { from: 13, to: 5, way: None }];
        session.mixing.clear();
        session.cuts = vec![13];
        assert_eq!(offers(&session, 3), all(false, true), "cut by the listener: given back");

        // The track playing plays on its own, the mixer laying out from the
        // next: its gap offers nothing, as nothing chosen there is heard.
        session.cuts = vec![1, 13];
        session.picks.push(Pick { from: 1, to: 11, way: None });
        session.index = 0;
        assert_eq!(offers(&session, 0), Offers::default());
        session.index = 1;

        // Already mixing out: shown, not changed.
        session.picks = vec![Pick { from: 11, to: 12, way: None }];
        session.position = 105.0;
        assert_eq!(offers(&session, 1), all(false, false));
    }
}
