//! To do: what is left in a set before it is ready, a line each in the order of
//! the night, with the fix that is one press away; under them what was left as
//! it is, and once nothing is left, what a ready set has.

use super::editor::{at_words, ChosenEditor};
use super::fixing::{fix_words, longer_words, place_of, places, use_suggestions, FixButton, FixCame, Suggest, Suggested};
use super::layout::{focus_on, silence_words, Bar, Focus, Zoom};
use super::left::ToCheck;
use super::{go_to, Prepping, Tab, BLOCK, CHOSEN, TAB};
use crate::api::{MixBrief, TrackMeta};
use crate::backend::backend;
use crate::ui::dj_export::DjExport;
use crate::ui::icons;
use crate::ui::offline_copy::CopyButton;
use crate::ui::player::Player;
use crate::ui::rehearse::{self, At};
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::api::{Fix, SetSummary, SetVibe};
use stelly_core::checklist::cant_play;
use stelly_core::sets::{risky_transitions, SetDoc, SetEdit, OFF_VIBE_BELOW};

/// How long before a note, in seconds, rehearsing from it starts.
pub const NOTE_LEAD: f64 = 10.0;

/// The row of a night starting at `starts` that plays at `second`: the
/// last to start by then, the first before the night starts; none for a
/// night with no rows.
pub fn row_at(starts: &[f64], second: f64) -> Option<usize> {
    if starts.is_empty() {
        return None;
    }
    Some(starts.iter().rposition(|start| *start <= second).unwrap_or(0))
}

/// The second of the night rehearsing from a note at `minute` starts at:
/// `NOTE_LEAD` before it, never before the top.
pub fn note_from(minute: u32) -> f64 {
    (f64::from(minute) * 60.0 - NOTE_LEAD).max(0.0)
}

/// What the button of a line does.
#[derive(Clone, Debug, PartialEq)]
pub enum Does {
    /// Keeps its fix.
    Keep(Fix),
    Open,
    /// The note is done.
    Done(u32),
    Plan,
    Nothing,
}

/// A line of To do.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub item: ToCheck,
    /// When in the night.
    pub at: Option<String>,
    pub what: String,
    pub under: String,
    pub does: Does,
}

const LOOKING: &str = "Looking for a fix…";

/// The title of a track, "track 9" while it is not known.
pub fn title_of(id: i64, titles: &HashMap<i64, TrackMeta>) -> String {
    titles.get(&id).map_or_else(|| format!("track {id}"), |meta| meta.title.clone())
}

fn capital(words: &str) -> String {
    let mut chars = words.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The line of `item` of `doc`, whose rows start at `starts`, with what is known
/// of its fix.
pub fn line_of(item: &ToCheck, doc: &SetDoc, starts: &[f64], titles: &HashMap<i64, TrackMeta>, suggest: Option<&Suggest>) -> Line {
    let named = |id: i64| title_of(id, titles);
    // `why` when there is no fix to say.
    let fixed = |why: Option<String>| match suggest {
        None | Some(Suggest::Looking) => (LOOKING.to_string(), Does::Open),
        Some(Suggest::Keep(fix)) => (std::iter::once(fix_words(fix, named)).chain(longer_words(fix)).collect::<Vec<_>>().join(", "), Does::Keep(fix.clone())),
        Some(Suggest::Open(words)) => (why.unwrap_or_else(|| words.clone()), Does::Open),
    };
    let unless_known = |words: String| match suggest {
        Some(Suggest::Open(known)) if known.is_empty() => Some(words),
        _ => None,
    };
    let (what, (under, does)) = match item {
        ToCheck::Risky { from, to } => (format!("{} → {}", named(*from), named(*to)), fixed(unless_known("They do not mix well".into()))),
        ToCheck::Silence { from, to, seconds } => (format!("{} → {}", named(*from), named(*to)), fixed(unless_known(capital(&silence_words(*seconds))))),
        ToCheck::CantPlay(unplayable) => (named(unplayable.track), fixed(Some(capital(unplayable.why.words())))),
        ToCheck::CantRender { track, why } => (named(*track), fixed(Some(capital(&why.replacen(&format!("track {track}"), "it", 1))))),
        ToCheck::Outside { track, minute } => (format!("{}, one of yours", named(*track)), (format!("Asked for at {}, outside the night", at_words(doc, *minute)), Does::Open)),
        ToCheck::NoPlace { track } => (format!("{}, one of yours", named(*track)), ("No place yet: nothing around it mixes".into(), Does::Open)),
        ToCheck::Note { id, text, .. } => (text.clone().unwrap_or_else(|| "A note".into()), ("Your note".into(), Does::Done(*id))),
        ToCheck::Length { short, minutes } => (format!("{minutes} min {}", if *short { "short" } else { "over" }), ("Change its times, or build it again".into(), Does::Plan)),
        ToCheck::RenderFailed { why } => ("It can't be mixed".into(), (why.clone(), Does::Nothing)),
    };
    let at = item.second(doc, starts).map(|second| at_words(doc, (second / 60.0).round() as u32));
    Line { item: item.clone(), at, what, under, does }
}

/// How many of `lines` one press fixes.
pub fn keeps(lines: &[Line]) -> usize {
    lines.iter().filter(|line| matches!(line.does, Does::Keep(_))).count()
}

/// The risky mixes of `doc` left as they are, each by its two tracks.
pub fn left_as_they_are(doc: &SetDoc) -> Vec<(i64, i64)> {
    risky_transitions(doc).into_iter().filter(|(from, to)| doc.is_fine(*from, *to)).collect()
}

/// What a set with nothing left to do comes to, each line with whether it is
/// so yet.
pub fn nothing_left(s: &SetSummary) -> [(bool, String); 3] {
    let fits = match &s.slot {
        Some(slot) => (true, format!("Fits the night, {} of {}", crate::ui::working::hours((s.seconds / 60.0).round() as u32), crate::ui::working::hours(slot.length()))),
        None => (false, "No times yet: Plan gives it some".into()),
    };
    let mixed = s.render.is_some_and(|done| done >= 1.0);
    let plays = if mixed && cant_play(s) == 0 { (true, "Every track plays".into()) } else { (false, "Every track plays, known once it is mixed".into()) };
    let stored = match s.render {
        _ if mixed => (true, "Mixed and stored on the server".into()),
        Some(done) => (false, format!("Mixing, {:.0}%", (done.max(0.0) * 100.0).floor())),
        None => (false, "Not mixed yet".into()),
    };
    [fits, plays, stored]
}

/// Stelly's picks of `doc` that are off the feel asked for, and what to say of
/// it: how many, or that the server can't tell.
pub(super) fn use_off_feel(doc: &SetDoc) -> (Vec<i64>, Option<String>) {
    let (id, revision, wanted) = (doc.id, doc.revision, doc.vibe.clone());
    let vibe = use_resource(use_reactive!(|id, revision, wanted| async move {
        let _ = revision;
        if wanted.is_none() {
            return SetVibe::default();
        }
        backend().set_vibe(id, None).await.unwrap_or_default()
    }));
    let vibe = vibe.read().clone().unwrap_or_default();
    let off = off_vibe(doc, &vibe.closeness);
    let said = vibe.said.clone().or_else(|| off_vibe_words(off.len()));
    (off, said)
}

/// Stelly's picks that sound far from the vibe, in row order; the person's
/// tracks and tracks with no closeness are never marked.
pub fn off_vibe(doc: &SetDoc, closeness: &HashMap<i64, f32>) -> Vec<i64> {
    doc.tracks.iter().map(|row| row.id).filter(|id| !doc.is_mine(*id) && closeness.get(id).is_some_and(|c| *c < OFF_VIBE_BELOW)).collect()
}

/// How many of Stelly's picks are off the feel, in words; nothing when none.
pub fn off_vibe_words(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 of Stelly's picks is off the feel".into()),
        n => Some(format!("{n} of Stelly's picks are off the feel")),
    }
}

#[component]
pub(super) fn ToDo(
    doc: SetDoc,
    left: Vec<ToCheck>,
    bars: Vec<Bar>,
    starts: Vec<f64>,
    titles: HashMap<i64, TrackMeta>,
    briefs: Vec<MixBrief>,
    zoom: Signal<Zoom>,
    off_feel: Option<String>,
    /// Beside My tracks, under a heading of its own.
    wide: bool,
) -> Element {
    let prepping = use_context::<Prepping>();
    let player = use_context::<Player>();
    let summary = prepping.summary_for(&doc);
    let busy = prepping.building(doc.id).is_some() || (prepping.fixing)().is_some_and(|under| under.id == doc.id) || (prepping.moving)();
    let known = use_suggestions(&doc, places(&doc, summary.as_ref()), busy);
    let lines: Vec<Line> = left.iter().map(|item| line_of(item, &doc, &starts, &titles, place_of(item, &doc).and_then(|at| known.get(&at)))).collect();
    let keeps = keeps(&lines);
    let rehearsed = player.rehearsal.read().as_ref().is_some_and(|rehearsal| rehearsal.set == Some(doc.id));
    let rendered = summary.as_ref().is_some_and(|summary| summary.render.is_some_and(|done| done >= 1.0));
    rsx! {
        if wide {
            div { class: "set-part-head",
                h3 { "To do" if !lines.is_empty() { span { class: "set-count", " {lines.len()}" } } }
                FixButton { id: doc.id, keeps, off: busy }
            }
        } else {
            div { class: "todo-does",
                if !rehearsed { FixButton { id: doc.id, keeps, off: busy } }
                rehearse::OnStep { doc: doc.clone(), room: false }
            }
        }
        FixCame { doc: doc.clone(), off: busy }
        if doc.tracks.is_empty() {
            p { class: "muted", "Build the night first." }
        } else if lines.is_empty() {
            div { class: "todo-none",
                h3 { "Nothing left to do" }
                if let Some(summary) = summary {
                    ul {
                        for (done, words) in nothing_left(&summary) {
                            li { class: if done { "done" } else { "" },
                                span { class: "todo-tick", if done { {icons::check()} } }
                                "{words}"
                            }
                        }
                    }
                }
                div { class: "actions",
                    CopyButton { id: doc.id, rendered }
                }
                DjExport { id: doc.id }
            }
        } else {
            ul { class: "todo",
                for line in lines {
                    TodoLine {
                        key: "{line.item:?}",
                        off: busy,
                        open: {
                            let (item, doc, bars, starts) = (line.item.clone(), doc.clone(), bars.clone(), starts.clone());
                            move |_| go_to_item(&item, &doc, zoom, &bars, &starts, player)
                        },
                        line,
                        doc: doc.clone(),
                    }
                }
            }
        }
        LeftAlone { doc: doc.clone(), titles: titles.clone(), off: busy }
        if let Some(said) = off_feel {
            p { class: "muted", "{said}" }
        }
        if let Some(place) = left.iter().filter(|item| matches!(item, ToCheck::Risky { to, .. } | ToCheck::Silence { to, .. } if CHOSEN() == Some(*to))).find_map(|item| place_of(item, &doc)) {
            Suggested { key: "{place:?}", place, doc: doc.clone(), titles: titles.clone(), building: busy }
        }
        ChosenEditor { doc, bars, starts, titles, briefs }
    }
}

#[component]
fn TodoLine(line: Line, doc: SetDoc, off: bool, open: EventHandler<()>) -> Element {
    let prepping = use_context::<Prepping>();
    let Line { at, what, under, does, .. } = line;
    let still = does == Does::Nothing;
    rsx! {
        li { class: "todo-line",
            button { class: "todo-what", disabled: still, onclick: move |_| open.call(()),
                span { class: "todo-at", if let Some(at) = at { "{at}" } }
                span { class: "todo-text",
                    span { class: "title", "{what}" }
                    span { class: "muted todo-under", "{under}" }
                }
            }
            match does {
                Does::Keep(fix) => rsx! {
                    button { class: "todo-do", disabled: off, onclick: move |_| prepping.edits_on(&doc, fix.edits.clone(), |_| {}), "Keep" }
                },
                Does::Open => rsx! { button { class: "todo-do plain", onclick: move |_| open.call(()), "Open" } },
                Does::Done(id) => rsx! { button { class: "todo-do", disabled: off, onclick: move |_| prepping.edit(SetEdit::NoteDone { id, done: true }), "Done" } },
                Does::Plan => rsx! { button { class: "todo-do plain", onclick: move |_| *TAB.write() = Some(Tab::Plan), "Plan" } },
                Does::Nothing => rsx! {},
            }
        }
    }
}

/// What was looked at and left: the risky mixes left as they are and the notes
/// done, each kind behind its count.
#[component]
fn LeftAlone(doc: SetDoc, titles: HashMap<i64, TrackMeta>, off: bool) -> Element {
    let prepping = use_context::<Prepping>();
    let mut fine_open = use_signal(|| false);
    let mut notes_open = use_signal(|| false);
    let fine = left_as_they_are(&doc);
    let notes: Vec<_> = doc.notes.iter().filter(|note| note.done).cloned().collect();
    rsx! {
        if !fine.is_empty() {
            button { class: "todo-more", "aria-expanded": fine_open(), onclick: move |_| fine_open.toggle(), "{fine.len()} left as they are" }
            if fine_open() {
                ul { class: "todo",
                    for (from, to) in fine {
                        li { key: "{from}-{to}", class: "todo-line",
                            span { class: "todo-text", "{title_of(from, &titles)} → {title_of(to, &titles)}" }
                            button { class: "todo-do plain", disabled: off, onclick: move |_| prepping.edit(SetEdit::Fine { from, to, fine: false }), "Put back" }
                        }
                    }
                }
            }
        }
        if !notes.is_empty() {
            button { class: "todo-more", "aria-expanded": notes_open(), onclick: move |_| notes_open.toggle(),
                {if notes.len() == 1 { "1 note done".to_string() } else { format!("{} notes done", notes.len()) }}
            }
            if notes_open() {
                ul { class: "todo",
                    for note in notes {
                        li { key: "{note.id}", class: "todo-line",
                            span { class: "todo-at", "{at_words(&doc, note.minute)}" }
                            span { class: "todo-text", {note.text.clone().unwrap_or_else(|| "A note".into())} }
                            button { class: "todo-do plain", disabled: off, onclick: move |_| prepping.edit(SetEdit::NoteDone { id: note.id, done: false }), "Put back" }
                            button { class: "icon-btn", title: "Remove this note", "aria-label": "Remove this note", disabled: off, onclick: move |_| prepping.edit(SetEdit::NoteRemove { id: note.id }), {icons::close()} }
                        }
                    }
                }
            }
        }
    }
}

/// Goes to what is left to check, `item` of `doc`: a risky transition,
/// chosen; a track that can't play or can't render, chosen to swap it, see `focus_on`; a
/// track outside the slot, to Brief; a render that failed naming no track,
/// to Ready, which says why; a note, to the track playing at its minute,
/// by the night's row `starts`, its card shown, and, while the set is
/// rehearsed, heard from `NOTE_LEAD` before it.
fn go_to_item(item: &ToCheck, doc: &SetDoc, zoom: Signal<Zoom>, bars: &[Bar], starts: &[f64], player: Player) {
    let track = match item {
        ToCheck::Risky { to, .. } | ToCheck::Silence { to, .. } => return go_to(zoom, bars, *to),
        ToCheck::CantPlay(unplayable) => unplayable.track,
        ToCheck::CantRender { track, .. } => *track,
        ToCheck::Outside { .. } => {
            *TAB.write() = Some(Tab::Plan);
            return;
        }
        ToCheck::RenderFailed { .. } => return,
        ToCheck::Length { .. } => {
            *TAB.write() = Some(Tab::Plan);
            return;
        }
        ToCheck::NoPlace { .. } => {
            *TAB.write() = Some(Tab::Mine);
            return;
        }
        ToCheck::Note { minute, .. } => {
            let Some(row) = row_at(starts, f64::from(*minute) * 60.0).and_then(|at| doc.tracks.get(at)) else { return };
            *BLOCK.write() = Some(row.id);
            *CHOSEN.write() = None;
            if player.rehearsal.peek().as_ref().is_some_and(|rehearsal| rehearsal.set == Some(doc.id)) {
                rehearse::set(player, doc.clone(), At::Second(note_from(*minute)), None);
            }
            return;
        }
    };
    match focus_on(doc, track) {
        Focus::Transition(to) => go_to(zoom, bars, to),
        Focus::Card(track) => {
            *BLOCK.write() = Some(track);
            *CHOSEN.write() = None;
        }
        Focus::Nothing => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::set;
    use super::*;
    use stelly_core::api::{FixJoin, FixKind, FixTrack, MixPlan, MixWay, Unavailable, Unplayable};
    use stelly_core::sets::{CrateEntry, SetTrack, Slot};

    /// Three tracks of twenty minutes from 23:00.
    fn night() -> SetDoc {
        let way = |to| MixWay { to, score: 0.1, ratio: 1.0, out_at: (1200.0, 1200.0), ..MixWay::default() };
        SetDoc {
            tracks: (1..=3).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
            lengths: vec![Some(1200.0); 3],
            plan: MixPlan { tracks: vec![1, 2, 3], ways: vec![way(2), way(3)], ..MixPlan::default() },
            ..set()
        }
    }

    fn titles() -> HashMap<i64, TrackMeta> {
        [(1, "Ethel"), (2, "We Done"), (3, "Lone")].map(|(id, title)| (id, TrackMeta { track_id: id, title: title.into(), ..TrackMeta::default() })).into()
    }

    fn fix() -> Fix {
        Fix {
            asked: vec![],
            kind: FixKind::Swap,
            out: vec![1],
            put: vec![FixTrack { track: TrackMeta { title: "Almyra".into(), ..TrackMeta::default() }, seconds: None }],
            joins: vec![FixJoin { from: 9, to: 2, score: Some(0.8) }],
            longer: -240.0,
            edits: vec![],
        }
    }

    /// The spec's table, a row each: the time, what it is, what is under it and
    /// its button.
    #[test]
    fn each_line_says_what_it_is_and_what_one_press_does() {
        let doc = night();
        let starts = stelly_core::sets::starts(&doc);
        let line = |item: ToCheck, suggest: Option<Suggest>| {
            let line = line_of(&item, &doc, &starts, &titles(), suggest.as_ref());
            (line.at, line.what, line.under, line.does)
        };
        let is = |at: Option<&str>, what: &str, under: &str, does: Does| (at.map(String::from), what.to_string(), under.to_string(), does);
        let open = |why: &str| Some(Suggest::Open(why.into()));
        let risky = ToCheck::Risky { from: 1, to: 2 };
        let silence = ToCheck::Silence { from: 1, to: 2, seconds: 3.0 };
        let swap = "Swap Ethel for Almyra: smooth, 4 min shorter";
        assert_eq!(line(risky.clone(), None), is(Some("23:20"), "Ethel → We Done", "Looking for a fix…", Does::Open));
        assert_eq!(line(risky.clone(), Some(Suggest::Looking)).2, "Looking for a fix…");
        for item in [risky.clone(), silence.clone()] {
            assert_eq!(line(item, Some(Suggest::Keep(fix()))), is(Some("23:20"), "Ethel → We Done", swap, Does::Keep(fix())));
        }
        let tempo = "160 to 146 BPM: no track bridges it";
        assert_eq!(line(risky.clone(), open(tempo)), is(Some("23:20"), "Ethel → We Done", tempo, Does::Open));
        // A server that knows no fixes.
        assert_eq!(line(risky, open("")).2, "They do not mix well");
        assert_eq!(line(silence, open("")).2, "3 s of silence here");
        let gone = ToCheck::CantPlay(Unplayable { track: 3, why: Unavailable::Gone });
        assert_eq!(line(gone.clone(), Some(Suggest::Keep(fix()))), is(Some("23:40"), "Lone", swap, Does::Keep(fix())));
        assert_eq!(line(gone, open("Nothing found")), is(Some("23:40"), "Lone", "Is no longer available", Does::Open));
        let failed = ToCheck::CantRender { track: 3, why: "track 3 has no mix analysis".into() };
        assert_eq!(line(failed, open("Nothing found")), is(Some("23:40"), "Lone", "It has no mix analysis", Does::Open));
        assert_eq!(line(ToCheck::Outside { track: 3, minute: 240 }, None), is(Some("03:00"), "Lone, one of yours", "Asked for at 03:00, outside the night", Does::Open));
        assert_eq!(line(ToCheck::NoPlace { track: 9 }, None), is(None, "track 9, one of yours", "No place yet: nothing around it mixes", Does::Open));
        assert_eq!(line(ToCheck::Note { id: 4, minute: 10, text: Some("muddy".into()) }, None), is(Some("23:10"), "muddy", "Your note", Does::Done(4)));
        assert_eq!(line(ToCheck::Length { short: true, minutes: 12 }, None), is(None, "12 min short", "Change its times, or build it again", Does::Plan));
        assert_eq!(line(ToCheck::Length { short: false, minutes: 9 }, None).1, "9 min over");
        assert_eq!(line(ToCheck::RenderFailed { why: "the disk is full".into() }, None), is(None, "It can't be mixed", "the disk is full", Does::Nothing));
    }

    #[test]
    fn fix_counts_the_lines_with_a_keep() {
        let doc = night();
        let of = |suggest: Suggest| line_of(&ToCheck::Risky { from: 1, to: 2 }, &doc, &[], &titles(), Some(&suggest));
        assert_eq!(keeps(&[of(Suggest::Keep(fix())), of(Suggest::Looking), of(Suggest::Open("no".into())), of(Suggest::Keep(fix()))]), 2);
    }

    #[test]
    fn what_was_left_as_it_is_leaves_the_list_and_is_counted() {
        let doc = SetDoc { fine: vec![(1, 2)], ..night() };
        assert_eq!(left_as_they_are(&doc), [(1, 2)]);
        assert!(!super::super::left::to_check(&doc, None).contains(&ToCheck::Risky { from: 1, to: 2 }));
    }

    #[test]
    fn nothing_left_ticks_only_what_is_so() {
        let slot = Slot { start: 22 * 60, end: 2 * 60, ..Slot::default() };
        let summary = SetSummary { tracks: 3, slot: Some(slot), seconds: 4.0 * 3600.0, render: Some(1.0), ..SetSummary::default() };
        let said = |s: &SetSummary| nothing_left(s).map(|(done, words)| format!("{}{words}", if done { "✓ " } else { "" }));
        assert_eq!(said(&summary), ["✓ Fits the night, 4 h of 4 h", "✓ Every track plays", "✓ Mixed and stored on the server"]);
        assert_eq!(said(&SetSummary { render: Some(0.4), ..summary.clone() }), ["✓ Fits the night, 4 h of 4 h", "Every track plays, known once it is mixed", "Mixing, 40%"]);
        assert_eq!(said(&SetSummary { slot: None, render: None, ..summary }), ["No times yet: Plan gives it some", "Every track plays, known once it is mixed", "Not mixed yet"]);
    }

    #[test]
    fn only_stellys_picks_far_from_the_vibe_are_marked() {
        let mut doc = SetDoc { tracks: [1, 2, 3, 4, 5].map(|id| SetTrack { id, open: true, ..SetTrack::default() }).to_vec(), ..set() };
        doc.tracks[1].mine = true;
        doc.crate_tracks = vec![CrateEntry { track: 3, anchor: None }];
        let closeness = HashMap::from([(1, 0.1), (2, 0.0), (3, 0.05), (4, 0.25), (5, 0.9)]);
        assert_eq!(off_vibe(&doc, &closeness), vec![1]);
        assert!(off_vibe(&doc, &HashMap::new()).is_empty(), "no vector: no mark");
        assert_eq!(off_vibe_words(0), None);
        assert_eq!(off_vibe_words(1).as_deref(), Some("1 of Stelly's picks is off the feel"));
        assert_eq!(off_vibe_words(3).as_deref(), Some("3 of Stelly's picks are off the feel"));
    }

    #[test]
    fn a_note_is_heard_from_a_little_before_it() {
        assert_eq!(row_at(&[0.0, 200.0, 400.0], 250.0), Some(1));
        assert_eq!(row_at(&[0.0, 200.0], -1.0), Some(0));
        assert_eq!(row_at(&[], 10.0), None);
        assert_eq!(note_from(40), 2390.0, "listened to from a little before it");
        assert_eq!(note_from(0), 0.0, "never before the top");
    }
}
