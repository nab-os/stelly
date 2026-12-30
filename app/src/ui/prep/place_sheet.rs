//! What is looked at in the night: a place left to do, any other mix, or a
//! track. A sheet over the lower half of a phone and, where there is room, a
//! panel in the place of My tracks, so that the night and what is left stay in
//! view. A place kept or left as it is goes on to the next.

use super::crate_panel::{my_tracks, AskedTime, MyTrack};
use super::editor::{at_words, curve_at_row, make_mine, run_first, swap_edits, swap_heading, Editor};
use super::fixing::{place_of, Suggested};
use super::layout::{silence_words, Bar, Layout};
use super::left::{to_check, ToCheck};
use super::todo::{capital, line_of, note_does, row_at, title_of};
use super::{go_to, pressed, reveal, Prepping, Tab, TAB};
use crate::api::{MixBrief, TrackMeta};
use crate::ui::mix_edit::Opening;
use crate::ui::mix_next::{level_class, level_words};
use crate::ui::mix_pick::{Picked, SetPick};
use crate::ui::player::Player;
use crate::ui::rehearse::{self, At, Hear};
use crate::ui::{icons, Cover};
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::api::FixAt;
use stelly_core::sets::{SetDoc, SetEdit};

/// What is looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum Looked {
    Place(ToCheck),
    /// The mix into a track, with nothing to do there.
    Between(i64),
    Track(i64),
}

pub static LOOKED: GlobalSignal<Option<Looked>> = Signal::global(|| None);

/// Closes what is looked at; false when nothing was.
pub fn shut() -> bool {
    let open = LOOKED.peek().is_some();
    if open {
        *LOOKED.write() = None;
    }
    open
}

/// The place to look at once `left` is left, after `was`, which was at
/// `was_at`: itself when it is still there, the one now at its place, or the
/// last.
pub fn next_place(left: &[ToCheck], was: &ToCheck, was_at: usize) -> Option<ToCheck> {
    left.iter().find(|item| item.same(was)).or_else(|| left.get(was_at)).or(left.last()).cloned()
}

/// What `was` is in `doc` as it is now, with `left` to do in it: a mix with
/// something to do is its place, and a place mended by hand stays the mix it is.
/// None for what is no longer there.
pub fn looked_now(was: &Looked, was_at: usize, left: &[ToCheck], doc: &SetDoc) -> Option<Looked> {
    let into = |to: i64| left.iter().find(|item| item.pair().is_some_and(|pair| pair.1 == to)).cloned();
    match was {
        Looked::Place(item) => {
            let mended = item.pair().filter(|pair| !left.iter().any(|item| item.pair() == Some(*pair)) && follows(doc, *pair));
            mended.map(|(_, to)| Looked::Between(to)).or_else(|| next_place(left, item, was_at).map(Looked::Place))
        }
        Looked::Between(to) => into(*to).map(Looked::Place).or_else(|| doc.row_of(*to).filter(|row| *row > 0).map(|_| was.clone())),
        Looked::Track(track) => doc.row_of(*track).map(|_| was.clone()),
    }
}

fn follows(doc: &SetDoc, (from, to): (i64, i64)) -> bool {
    doc.tracks.windows(2).any(|rows| (rows[0].id, rows[1].id) == (from, to))
}

/// Goes on from `was`, once it was kept or left as it is and the set is `now`.
pub(super) fn go_on(prepping: Prepping, now: &SetDoc, was: &ToCheck, was_at: usize) {
    if !matches!(&*LOOKED.peek(), Some(Looked::Place(item)) if item.same(was)) {
        return;
    }
    let left = to_check(now, prepping.last_summary(now).as_ref());
    *LOOKED.write() = next_place(&left, was, was_at).map(Looked::Place);
    reveal();
}

/// The transition looked at, by the track it goes into, and the track.
pub fn shown_on_night(looked: &Looked, doc: &SetDoc, starts: &[f64]) -> (Option<i64>, Option<i64>) {
    match looked {
        Looked::Between(to) => (Some(*to), None),
        Looked::Track(track) => (None, Some(*track)),
        Looked::Place(item) => match item {
            ToCheck::Note { minute, .. } => (None, row_at(starts, f64::from(*minute) * 60.0).and_then(|at| doc.tracks.get(at)).map(|row| row.id)),
            _ => match item.pair() {
                Some((_, to)) => (Some(to), None),
                None => (None, item.track()),
            },
        },
    }
}

/// Where on the night `laid` out is what is looked at.
pub(super) fn x_of(looked: &Looked, doc: &SetDoc, laid: &Layout, starts: &[f64]) -> Option<f32> {
    let (to, track) = shown_on_night(looked, doc, starts);
    let block = |id: i64| laid.blocks.iter().find(|block| block.track == id).map(|block| block.x + block.w / 2.0);
    to.and_then(|to| laid.bars.iter().find(|bar| bar.to == to)).map(|bar| bar.x).or_else(|| track.and_then(block)).or_else(|| match looked {
        Looked::Place(item) => item.second(doc, starts).map(|second| laid.x_at(second)),
        _ => None,
    })
}

/// What can be done about what is looked at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Can {
    pub fix: Option<FixAt>,
    /// The track others can take the place of.
    pub others: Option<i64>,
    /// The tracks of the mix that can be edited.
    pub by_hand: Option<(i64, i64)>,
    pub leave: Option<(i64, i64)>,
    /// Left as it is before.
    pub put_back: Option<(i64, i64)>,
    pub card: Option<i64>,
    pub done: Option<u32>,
    pub plan: bool,
}

pub fn can(looked: &Looked, doc: &SetDoc, starts: &[f64]) -> Can {
    let before = |to: i64| doc.row_of(to)?.checked_sub(1).and_then(|at| doc.tracks.get(at)).map(|row| (row.id, to));
    let (into, track) = shown_on_night(looked, doc, starts);
    match looked {
        Looked::Between(to) => Can { others: into, by_hand: before(*to), put_back: before(*to).filter(|(from, to)| doc.is_fine(*from, *to)), ..Can::default() },
        Looked::Track(_) => Can { others: track, card: track, ..Can::default() },
        Looked::Place(item) => {
            let fix = place_of(item, doc);
            match item {
                ToCheck::Risky { from, to } => Can { fix, others: into, by_hand: item.pair(), leave: Some((*from, *to)), ..Can::default() },
                ToCheck::Silence { .. } => Can { fix, others: into, by_hand: item.pair(), ..Can::default() },
                ToCheck::CantPlay(_) | ToCheck::CantRender { .. } => Can { fix, others: track, ..Can::default() },
                ToCheck::Outside { .. } | ToCheck::NoPlace { .. } => Can { card: track, ..Can::default() },
                ToCheck::Note { id, .. } => Can { fix, others: track, card: track, done: Some(*id), ..Can::default() },
                ToCheck::Length { .. } => Can { plan: true, ..Can::default() },
                ToCheck::RenderFailed { .. } => Can::default(),
            }
        }
    }
}

/// What is wrong with the mix `bar`, or how good it is.
pub fn mix_words(bar: &Bar, silence: Option<f64>, mixed: bool, fine: bool) -> String {
    if let Some(seconds) = silence {
        return format!("No way to mix them: {}.", silence_words(seconds));
    }
    let level = capital(level_words(bar.level));
    match (&bar.why, mixed) {
        _ if fine => format!("{level}, left as it is."),
        (Some(why), true) => format!("{level}: {why}."),
        (Some(why), false) if why != "no way to mix" => format!("They cut here: {why}."),
        (_, false) => "No way to mix them: they cut here.".into(),
        (None, true) => format!("{level}."),
    }
}

/// The edits that take `track` out of the set and of My tracks.
pub fn out_edits(doc: &SetDoc, track: i64) -> Vec<SetEdit> {
    let row = doc.row_of(track).map(|_| SetEdit::Remove { track });
    let mine = doc.crate_tracks.iter().any(|entry| entry.track == track).then_some(SetEdit::CrateRemove { track });
    row.into_iter().chain(mine).collect()
}

/// What stays the same while the same thing is looked at, whatever is known of
/// it meanwhile.
fn key_of(looked: &Looked) -> String {
    match looked {
        Looked::Between(to) => format!("into {to}"),
        Looked::Track(track) => format!("track {track}"),
        Looked::Place(item) => match (item.pair(), item) {
            (Some((_, to)), _) => format!("into {to}"),
            (_, ToCheck::Note { id, .. }) => format!("note {id}"),
            _ => format!("{item:?}"),
        },
    }
}

/// What is opened further in the sheet, of the thing it was opened on.
#[derive(Clone, Copy, PartialEq)]
enum More {
    Others,
    ByHand,
}

#[component]
pub(super) fn PlaceSheet(
    doc: SetDoc,
    left: Vec<ToCheck>,
    looked: Looked,
    bars: Vec<Bar>,
    starts: Vec<f64>,
    titles: HashMap<i64, TrackMeta>,
    briefs: Vec<MixBrief>,
    off: bool,
    /// A panel, not a sheet.
    wide: bool,
) -> Element {
    let prepping = use_context::<Prepping>();
    let mut opened = use_signal(|| None::<(String, More)>);
    let key = key_of(&looked);
    let more = opened().filter(|(on, _)| *on == key).map(|(_, more)| more);
    let mut open = {
        let key = key.clone();
        move |what: More| opened.set((more != Some(what)).then(|| (key.clone(), what)))
    };
    let mut open_too = open.clone();

    let can = can(&looked, &doc, &starts);
    let place = match &looked {
        Looked::Place(item) => left.iter().position(|each| each.same(item)).map(|at| (item.clone(), at)),
        _ => None,
    };
    let (into, _) = shown_on_night(&looked, &doc, &starts);
    let bar = into.and_then(|to| bars.iter().find(|bar| bar.to == to).cloned());
    let way = into.and_then(|to| doc.plan.ways.iter().find(|way| way.to == to).cloned());
    let named = |id: i64| title_of(id, &titles);
    let (heading, words) = match (&looked, &bar) {
        (_, Some(bar)) => {
            let silence = match &looked {
                Looked::Place(ToCheck::Silence { seconds, .. }) => Some(*seconds),
                _ => None,
            };
            (format!("{} → {}", named(bar.from), named(bar.to)), Some(mix_words(bar, silence, way.is_some(), doc.is_fine(bar.from, bar.to))))
        }
        (Looked::Place(item), None) => {
            let line = line_of(item, &doc, &starts, &titles, None);
            let words = match item {
                ToCheck::CantPlay(unplayable) => format!("It {}.", unplayable.why.words()),
                ToCheck::CantRender { track, why } => format!("{}.", capital(&why.replacen(&format!("track {track}"), "it", 1))),
                ToCheck::Note { minute, .. } => format!("Your note, at {}", at_words(&doc, *minute)),
                _ => line.under,
            };
            (line.what, Some(words))
        }
        (Looked::Between(track) | Looked::Track(track), None) => (named(*track), None),
    };
    let step = |by: isize| {
        let (_, at) = place.as_ref()?;
        let to = left.get(at.checked_add_signed(by)?)?.clone();
        Some(move |_| go_to(Looked::Place(to.clone())))
    };
    let (previous, next) = (step(-1), step(1));
    let go = |edit: SetEdit| {
        let place = place.clone();
        move |_| {
            let place = place.clone();
            pressed(|| {
                prepping.edits_then(vec![edit.clone()], move |now| {
                    if let Some((was, at)) = &place {
                        go_on(prepping, now, was, *at);
                    }
                })
            });
        }
    };

    rsx! {
        section {
            class: match (wide, more) {
                (true, _) => "place-sheet wide",
                (false, Some(More::ByHand)) => "place-sheet grown",
                (false, _) => "place-sheet",
            },
            "aria-label": "{heading}",
            header { class: "place-head",
                span { class: "muted", if let Some((_, at)) = &place { "{at + 1} of {left.len()} to do" } }
                if place.is_some() {
                    button { class: "icon-btn chev chev-left", "aria-label": "Previous", disabled: previous.is_none(), onclick: move |event| if let Some(go) = &previous { go(event) }, {icons::chevron()} }
                    button { class: "icon-btn chev chev-right", "aria-label": "Next", disabled: next.is_none(), onclick: move |event| if let Some(go) = &next { go(event) }, {icons::chevron()} }
                }
                button { class: "icon-btn", "aria-label": "Close", onclick: move |_| _ = shut(), {icons::close()} }
            }
            if can.card.is_none() || !matches!(looked, Looked::Track(_)) {
                h3 {
                    if let Some(bar) = &bar { span { class: "prep-dot {level_class(bar.level)}" } }
                    "{heading}"
                }
            }
            if let Some(words) = words { p { class: "place-words", "{words}" } }
            if let Some(fix) = can.fix {
                Suggested {
                    key: "{fix:?}",
                    place: fix,
                    doc: doc.clone(),
                    titles: titles.clone(),
                    off,
                    more: more == Some(More::Others),
                    was: place.clone(),
                }
            }
            if let Some(track) = can.card {
                TrackCard {
                    key: "{track}",
                    track,
                    // Nothing to look at once it has gone.
                    gone: place.clone(),
                    doc: doc.clone(),
                    starts: starts.clone(),
                    meta: titles.get(&track).cloned(),
                    brief: briefs.iter().find(|brief| brief.track_id == track).cloned(),
                    off,
                }
            }
            div { class: "place-does",
                if let Some(id) = can.done {
                    for (at, (name, edit)) in note_does(id).into_iter().enumerate() {
                        button { key: "{name}", class: if at == 0 { "primary" } else { "" }, disabled: off, onclick: go(edit), "{name}" }
                    }
                }
                if can.plan {
                    button { onclick: move |_| { shut(); *TAB.write() = Some(Tab::Plan); }, "Plan" }
                }
                if let (Some(bar), Some(way)) = (&bar, way) {
                    Hear { from: bar.from, way, named: true }
                }
                if let Some(to) = into {
                    FromHere { doc: doc.clone(), at: At::Into(to) }
                }
                if can.others.is_some() {
                    button { class: if more == Some(More::Others) { "on" } else { "" }, "aria-expanded": more == Some(More::Others), onclick: move |_| open(More::Others), "Other tracks" }
                }
                if can.by_hand.is_some() {
                    button { class: if more == Some(More::ByHand) { "on" } else { "" }, "aria-expanded": more == Some(More::ByHand), onclick: move |_| open_too(More::ByHand), "Edit by hand" }
                }
                if let Some((from, to)) = can.leave {
                    button { class: "place-leave", disabled: off, onclick: go(SetEdit::Fine { from, to, fine: true }), "Leave it as it is" }
                }
                if let Some((from, to)) = can.put_back {
                    button { class: "place-leave", disabled: off, onclick: move |_| prepping.edit(SetEdit::Fine { from, to, fine: false }), "Put it back in To do" }
                }
            }
            match (more, can.others, can.by_hand) {
                (Some(More::Others), Some(track), _) => rsx! {
                    Others { key: "{track}", track, doc: doc.clone(), titles: titles.clone(), was: place.clone(), off, close: move |_| opened.set(None) }
                },
                (Some(More::ByHand), _, Some((from, to))) => rsx! { fieldset { disabled: off, Editor { key: "{from}-{to}", from, to, doc: doc.clone() } } },
                _ => rsx! {},
            }
        }
    }
}

/// Rehearse the night of `doc` from `at` on.
#[component]
fn FromHere(doc: SetDoc, at: At) -> Element {
    let player = use_context::<Player>();
    if !*player.rehearses.read() {
        return rsx! {};
    }
    rsx! {
        button { onclick: move |_| rehearse::set(player, doc.clone(), at, Some(false)), "Rehearse from here" }
    }
}

/// The tracks that can go in the place of `track`.
#[component]
fn Others(track: i64, doc: SetDoc, titles: HashMap<i64, TrackMeta>, was: Option<(ToCheck, usize)>, off: bool, close: EventHandler<()>) -> Element {
    let prepping = use_context::<Prepping>();
    let Some(at) = doc.row_of(track) else { return rsx! {} };
    let from = at.checked_sub(1).map(|before| doc.tracks[before].id);
    let after = doc.tracks.get(at + 1).map(|row| row.id);
    let named = |id: i64| title_of(id, &titles);
    let place = match (from, after) {
        (Some(from), Some(after)) => format!("between {} and {}", named(from), named(after)),
        (Some(from), None) => format!("after {}, at the end of the set", named(from)),
        (None, Some(after)) => format!("before {}, at the start of the set", named(after)),
        (None, None) => "the only track".into(),
    };
    rsx! {
        SetPick {
            opened: Opening { gap: None, from, to: after, except: doc.tracks.iter().map(|row| row.id).collect() },
            heading: swap_heading(&doc, track, &named(track)),
            place,
            anchor: from.and_then(|_| run_first(&doc, at - 1)),
            curve: curve_at_row(&doc, at),
            vibe_of: doc.vibe.is_some().then_some(doc.id),
            chosen: move |picked: Picked| {
                if off {
                    return;
                }
                let (put, was) = (picked.id, was.clone());
                prepping.edits_on(&doc, swap_edits(from, track, at, after, picked), move |now| match &was {
                    Some((was, at)) => go_on(prepping, now, was, *at),
                    // Refused, what is looked at stays.
                    None if now.row_of(put).is_some() => {
                        let looked = LOOKED.peek().clone();
                        *LOOKED.write() = looked.map(|looked| if matches!(looked, Looked::Track(_)) { Looked::Track(put) } else { Looked::Between(put) });
                        reveal();
                    }
                    None => {}
                });
            },
            close,
        }
    }
}

/// A track's card: its cover, title and artist, its tempo, key and energy, when
/// it plays or is asked for, to make it the person's or take it out.
#[component]
fn TrackCard(track: i64, gone: Option<(ToCheck, usize)>, doc: SetDoc, starts: Vec<f64>, meta: Option<TrackMeta>, brief: Option<MixBrief>, off: bool) -> Element {
    let prepping = use_context::<Prepping>();
    let (title, artist, image) = match &meta {
        Some(meta) => (meta.title.clone(), meta.artist.clone(), meta.image.clone()),
        None => ("…".to_string(), String::new(), None),
    };
    let bpm = brief.as_ref().and_then(|brief| brief.bpm).map(|bpm| format!("{bpm:.0} BPM"));
    let key = brief.as_ref().and_then(|brief| brief.camelot.clone());
    let start = doc.row_of(track).and_then(|row| starts.get(row)).copied();
    let plays = start.map(|start| format!("plays {}", at_words(&doc, (start / 60.0).round() as u32)));
    let facts = [plays, bpm, key].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let energy = brief.as_ref().and_then(|brief| brief.energy);
    let mine: Option<MyTrack> = my_tracks(&doc, &starts).into_iter().find(|mine| mine.track == track);
    let make = make_mine(&doc, track);
    // One with no place to be is taken out of My tracks too.
    let out = match &gone {
        Some((ToCheck::Outside { .. } | ToCheck::NoPlace { .. }, _)) => out_edits(&doc, track),
        _ => vec![SetEdit::Remove { track }],
    };
    rsx! {
        div { class: "prep-card",
            Cover { url: image, class: "prep-card-cover" }
            div { class: "prep-card-text",
                span { class: "title ellipsis", "{title}" }
                span { class: "muted ellipsis", "{artist}" }
                if !facts.is_empty() { span { class: "muted", "{facts}" } }
                if let Some(energy) = energy {
                    span { class: "prep-energy",
                        span { class: "muted", "energy" }
                        span { class: "prep-energy-bar", span { style: "width: {energy.clamp(0.0, 1.0) * 100.0:.0}%" } }
                    }
                }
            }
            if let Some(mine) = mine {
                AskedTime { mine, doc: doc.clone(), starts: starts.clone(), off }
            }
        }
        div { class: "place-does",
            if let Some(start) = start {
                FromHere { doc: doc.clone(), at: At::Second(start) }
            }
            if !make.is_empty() {
                button { disabled: off, onclick: move |_| prepping.edits(make.clone()), "Make it mine" }
            }
            button {
                class: "danger",
                disabled: off,
                onclick: move |_| {
                    let gone = gone.clone();
                    pressed(|| prepping.edits_then(out.clone(), move |now| if let Some((was, at)) = &gone { go_on(prepping, now, was, *at) }));
                },
                "Take it out"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{in_app, set, Fake};
    use super::super::{OfSet, OPEN_SET};
    use super::*;
    use stelly_core::api::{MixPlan, MixWay, Unavailable, Unplayable};
    use stelly_core::mixing::Level;
    use stelly_core::sets::{starts, CrateEntry, SetTrack};

    /// Four tracks of twenty minutes, mixed as `scores` say.
    fn night(scores: [f64; 3]) -> SetDoc {
        let ways = [2, 3, 4].into_iter().zip(scores).map(|(to, score)| MixWay { to, score, ratio: 1.0, out_at: (1200.0, 1200.0), ..MixWay::default() }).collect();
        SetDoc {
            tracks: (1..=4).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
            lengths: vec![Some(1200.0); 4],
            plan: MixPlan { tracks: vec![1, 2, 3, 4], ways, ..MixPlan::default() },
            ..set()
        }
    }

    fn risky(from: i64, to: i64) -> ToCheck {
        ToCheck::Risky { from, to }
    }

    #[test]
    fn after_a_place_comes_the_one_now_in_its_place() {
        let (a, b, c) = (risky(1, 2), risky(2, 3), risky(3, 4));
        assert_eq!(next_place(&[b.clone(), c.clone()], &a, 0), Some(b.clone()), "the first");
        assert_eq!(next_place(&[a.clone(), c.clone()], &b, 1), Some(c.clone()), "one in the middle");
        assert_eq!(next_place(&[a.clone(), b.clone()], &c, 2), Some(b.clone()), "the last");
        assert_eq!(next_place(&[], &a, 0), None);
        assert_eq!(next_place(&[a.clone(), b.clone()], &b, 0), Some(b), "still there: the edit was refused");
    }

    /// Changed on another device while a place is open: never the old one.
    #[test]
    fn a_place_gone_from_the_set_goes_to_the_next_or_closes() {
        let was = Looked::Place(risky(1, 2));
        let now = |doc: &SetDoc| looked_now(&was, 0, &to_check(doc, None), doc);
        let mut doc = night([0.1, 0.1, 0.8]);
        assert_eq!(now(&doc), Some(was.clone()));
        doc.apply(SetEdit::Remove { track: 1 }).unwrap();
        assert_eq!(now(&doc), Some(Looked::Place(risky(2, 3))));
        let mut doc = night([0.1, 0.8, 0.8]);
        doc.apply(SetEdit::Remove { track: 1 }).unwrap();
        assert_eq!(now(&doc), None);
    }

    #[test]
    fn a_mix_is_a_place_only_while_there_is_something_to_do_there() {
        let doc = night([0.8, 0.1, 0.8]);
        let left = to_check(&doc, None);
        assert_eq!(looked_now(&Looked::Between(3), 0, &left, &doc), Some(Looked::Place(risky(2, 3))));
        assert_eq!(looked_now(&Looked::Between(2), 0, &left, &doc), Some(Looked::Between(2)));
        // Mended by hand it stays open, or what is being edited would go.
        assert_eq!(looked_now(&Looked::Place(risky(1, 2)), 0, &left, &doc), Some(Looked::Between(2)));
        assert_eq!(looked_now(&Looked::Between(9), 0, &left, &doc), None);
        assert_eq!(looked_now(&Looked::Track(9), 0, &left, &doc), None);
        assert_eq!(looked_now(&Looked::Track(4), 0, &left, &doc), Some(Looked::Track(4)));
    }

    #[test]
    fn only_a_risky_mix_can_be_left_as_it_is() {
        let doc = SetDoc { fine: vec![(3, 4)], crate_tracks: vec![CrateEntry { track: 9, anchor: None }], ..night([0.1, 0.8, 0.1]) };
        let starts = starts(&doc);
        let can = |looked: Looked| can(&looked, &doc, &starts);
        let left = can(Looked::Place(risky(1, 2)));
        assert_eq!((left.leave, left.others, left.by_hand), (Some((1, 2)), Some(2), Some((1, 2))));
        let silence = can(Looked::Place(ToCheck::Silence { from: 1, to: 2, seconds: 3.0 }));
        assert_eq!((silence.leave, silence.others, silence.by_hand), (None, Some(2), Some((1, 2))));
        let gone = can(Looked::Place(ToCheck::CantPlay(Unplayable { track: 1, why: Unavailable::Gone })));
        assert_eq!((gone.leave, gone.others, gone.by_hand, gone.fix), (None, Some(1), None, Some(FixAt::Track { track: 1 })), "the first track too");
        assert_eq!(can(Looked::Place(ToCheck::NoPlace { track: 9 })), Can { card: Some(9), ..Can::default() });
        assert_eq!(can(Looked::Place(ToCheck::Length { short: true, minutes: 4 })), Can { plan: true, ..Can::default() });
        // A mix that is fine has no fix; one left as it is can be put back.
        assert_eq!(can(Looked::Between(3)), Can { others: Some(3), by_hand: Some((2, 3)), ..Can::default() });
        assert_eq!(can(Looked::Between(4)).put_back, Some((3, 4)));
        assert_eq!(can(Looked::Track(3)), Can { others: Some(3), card: Some(3), ..Can::default() });
    }

    #[test]
    fn a_note_shows_the_track_playing_then() {
        let doc = night([0.8; 3]);
        let note = Looked::Place(ToCheck::Note { id: 1, minute: 45, text: None });
        assert_eq!(shown_on_night(&note, &doc, &starts(&doc)), (None, Some(3)));
    }

    #[test]
    fn a_mix_says_what_is_wrong_with_it() {
        let bar = |level, why: Option<&str>| Bar { from: 1, to: 2, x: 0.0, level, why: why.map(String::from), seam: false, fine: false };
        assert_eq!(mix_words(&bar(Level::Risky, Some("no way to mix")), None, false, false), "No way to mix them: they cut here.");
        assert_eq!(mix_words(&bar(Level::Risky, Some("not mixed, 3 s of silence here")), Some(3.0), false, false), "No way to mix them: 3 s of silence here.");
        assert_eq!(mix_words(&bar(Level::Risky, Some("tempo too far")), None, false, false), "They cut here: tempo too far.");
        assert_eq!(mix_words(&bar(Level::Risky, Some("key clash")), None, true, false), "Risky: key clash.");
        assert_eq!(mix_words(&bar(Level::Risky, Some("key clash")), None, true, true), "Risky, left as it is.");
        assert_eq!(mix_words(&bar(Level::Smooth, None), None, true, false), "Smooth.");
    }

    #[test]
    fn a_track_with_no_place_leaves_my_tracks_too() {
        let doc = SetDoc { crate_tracks: vec![CrateEntry { track: 2, anchor: Some(900) }, CrateEntry { track: 9, anchor: None }], ..night([0.8; 3]) };
        assert_eq!(out_edits(&doc, 9), [SetEdit::CrateRemove { track: 9 }]);
        assert_eq!(out_edits(&doc, 2), [SetEdit::Remove { track: 2 }, SetEdit::CrateRemove { track: 2 }]);
    }

    #[tokio::test]
    async fn back_closes_what_is_looked_at_then_leaves() {
        in_app(async {
            *LOOKED.write() = Some(Looked::Track(3));
            assert!(shut(), "closed, and nothing else");
            assert_eq!(*LOOKED.peek(), None);
            assert!(!shut(), "then the page is left");
        })
        .await;
    }

    #[tokio::test]
    async fn leaving_one_as_it_is_opens_the_next_and_the_last_closes() {
        in_app(async {
            let mut prepping = Prepping::of_app();
            let doc = night([0.1, 0.8, 0.1]);
            let store = Fake::new(doc.clone());
            *OPEN_SET.write() = Some(doc.id);
            prepping.doc.set(Some(doc.clone()));
            *LOOKED.write() = Some(Looked::Place(risky(1, 2)));
            let leave = |from, to| move |_: &SetDoc| Some(vec![SetEdit::Fine { from, to, fine: true }]);
            prepping.saved(&store, OfSet::of(&doc), leave(1, 2), move |now| go_on(prepping, now, &risky(1, 2), 0)).await;
            assert_eq!(*LOOKED.peek(), Some(Looked::Place(risky(3, 4))));
            prepping.saved(&store, OfSet::of(&doc), leave(3, 4), move |now| go_on(prepping, now, &risky(3, 4), 0)).await;
            assert_eq!(*LOOKED.peek(), None);
        })
        .await;
    }
}
