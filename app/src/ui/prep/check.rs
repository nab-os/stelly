//! Check, the third step of a set: what is left to look at before it is
//! ready. Beside the night, *To check* lists the risky transitions not
//! called fine as is, the tracks that can't play and the tracks asked at a
//! time outside the slot, see `steps::to_check`; clicking one goes to it:
//! the transition, chosen on the timeline, the track that can't play or
//! that the render failed on, chosen to swap it, Brief, to change the slot,
//! or Ready, to see why a render failed naming no track. Under the night, the
//! transition or track chosen, edited: a risky transition can be called
//! fine as is there, and one of Stelly's picks made the person's.

use super::editor::{at_words, ChosenEditor};
use super::layout::{focus_on, silence_words, Bar, Focus, Zoom};
use super::listen_bar::{listening_to, play_here, use_heard, with_skipped, ListenBar, ListenScrub, BUILDING};
use super::listen_player::Listening;
use super::steps::{to_check, Step, ToCheck, STEP};
use super::timeline::{note_marks, Timeline};
use super::{go_to, use_night, use_reveal, NightScroll, PrepHead, Prepping, RiskyStepper, ZoomPicker, BLOCK, CHOSEN};
use crate::api::TrackMeta;
use crate::backend::backend;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::api::SetVibe;
use stelly_core::sets::{Note, SetDoc, SetEdit, OFF_VIBE_BELOW};

/// How long before a note, in seconds, listening to it starts from.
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

/// The second of the set listening to a note at `minute` plays from:
/// `NOTE_LEAD` before it, never before the top.
pub fn note_from(minute: u32) -> f64 {
    (f64::from(minute) * 60.0 - NOTE_LEAD).max(0.0)
}

/// What is left to check, in words: "«A» → «B» · risky", "«A» → «B» · 3 s of
/// silence here", "«A» is no longer
/// available", "«A» at 01:30 is outside the slot", "note at 23:40 · muddy"; a track whose title is
/// not known yet is "track 9".
pub fn to_check_words(item: &ToCheck, doc: &SetDoc, titles: &HashMap<i64, TrackMeta>) -> String {
    let named = |id: i64| titles.get(&id).map(|meta| format!("«{}»", meta.title)).unwrap_or_else(|| format!("track {id}"));
    match item {
        ToCheck::Risky { from, to } => format!("{} → {} · risky", named(*from), named(*to)),
        ToCheck::Silence { from, to, seconds } => format!("{} → {} · {}", named(*from), named(*to), silence_words(*seconds)),
        ToCheck::CantPlay(unplayable) => format!("{} {}", named(unplayable.track), unplayable.why.words()),
        ToCheck::Outside { track, minute } => format!("{} at {} is outside the slot", named(*track), at_words(doc, *minute)),
        ToCheck::CantRender { track, why } => format!("can't render: {}", why.replacen(&format!("track {track}"), &named(*track), 1)),
        ToCheck::RenderFailed { why } => format!("can't render: {why}"),
        ToCheck::Note { minute, text, .. } => match text {
            Some(text) => format!("note at {} · {text}", at_words(doc, *minute)),
            None => format!("note at {}", at_words(doc, *minute)),
        },
    }
}

/// Stelly's picks that sound far from the vibe, in row order; the person's
/// tracks and tracks with no closeness are never marked.
pub fn off_vibe(doc: &SetDoc, closeness: &HashMap<i64, f32>) -> Vec<i64> {
    doc.tracks.iter().map(|row| row.id).filter(|id| !doc.is_mine(*id) && closeness.get(id).is_some_and(|c| *c < OFF_VIBE_BELOW)).collect()
}

/// How many of Stelly's picks are off-vibe, in words; nothing when none.
pub fn off_vibe_words(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 of Stelly's picks is off-vibe".into()),
        n => Some(format!("{n} of Stelly's picks are off-vibe")),
    }
}

/// Check: the risky transitions to step through, the night, what is chosen
/// on it under it, and what is left to check beside it.
#[component]
pub(super) fn CheckStep(doc: SetDoc) -> Element {
    let night = use_night(&doc, false);
    let prepping = use_context::<Prepping>();
    let mut show_done = use_signal(|| false);
    let zoom = night.zoom;
    let laid = &night.laid;
    let (id, revision, wanted) = (doc.id, doc.revision, doc.vibe.clone());
    let vibe = use_resource(use_reactive!(|id, revision, wanted| async move {
        let _ = revision;
        if wanted.is_none() {
            return SetVibe::default();
        }
        backend().set_vibe(id, None).await.unwrap_or_default()
    }));
    let vibe = vibe.read().clone().unwrap_or_default();
    let off = off_vibe(&doc, &vibe.closeness);
    let vibe_note = vibe.said.clone().or_else(|| off_vibe_words(off.len()));
    let left = to_check(&doc, night.summary.as_ref());
    let done_notes: Vec<Note> = doc.notes.iter().filter(|note| note.done).cloned().collect();
    let chosen = CHOSEN().and_then(|to| laid.bars.iter().find(|bar| bar.to == to).cloned());
    let picked = BLOCK().filter(|id| doc.tracks.iter().any(|row| row.id == *id));
    use_reveal(chosen.as_ref().map(|bar| bar.x));
    let listening = use_context::<Listening>();
    let (listened, skipped) = use_heard(doc.id)();
    let unplayable = with_skipped(&night.unplayable, &skipped);
    // Any edit would cancel a build running: notes wait for it, as the
    // bar's note button does.
    let building = (prepping.drafting)().is_some();
    let hint = if doc.tracks.is_empty() { "No tracks yet: build the night in Build." } else { "Click a transition to edit how it goes, or a track for its card." };
    rsx! {
        div { class: "prep",
            ListenBar { doc: doc.clone(), titles: night.titles.clone() }
            PrepHead {
                doc: doc.clone(),
                end: rsx! {
                    ZoomPicker { zoom, zoom_chosen: night.zoom_chosen }
                },
                RiskyStepper { bars: laid.bars.clone(), zoom, summary: night.summary.clone() }
            }
            div { class: "prep-body check",
                div { class: "prep-main",
                    NightScroll { width: night.width, fit: zoom() == Zoom::Night,
                        Timeline {
                            laid: laid.clone(),
                            names: night.names.clone(),
                            now_x: night.now_x,
                            chosen: chosen.as_ref().map(|bar| bar.to),
                            picked,
                            curve: doc.curve.clone(),
                            unplayable,
                            off_vibe: off.clone(),
                            notes: note_marks(&doc.notes, laid),
                            listening: Some(doc.id),
                            shaping: false,
                        }
                        if listened {
                            ListenScrub { width: laid.width, per_second: laid.per_second }
                        }
                    }
                    ChosenEditor {
                        doc: doc.clone(),
                        bars: laid.bars.clone(),
                        starts: night.starts.clone(),
                        titles: night.titles.clone(),
                        briefs: night.briefs.clone(),
                        hint,
                    }
                }
                aside { class: "to-check",
                    h4 { "To check" }
                    if left.is_empty() {
                        p { class: "muted", "Nothing left to check." }
                    } else {
                        ul {
                            for item in left {
                                li { class: "to-check-item {mark_of(&item)}",
                                    button {
                                        class: "to-check-go",
                                        title: match &item {
                                            ToCheck::Outside { .. } => "change the slot in Brief, or the time it is asked at in My tracks",
                                            ToCheck::RenderFailed { .. } => "see why in Ready",
                                            ToCheck::Note { .. } if listened => "go to the track playing then, and play from a little before it",
                                            ToCheck::Note { .. } => "go to the track playing then",
                                            _ => "go to it on the night",
                                        },
                                        onclick: {
                                            let (item, doc, bars, starts) = (item.clone(), doc.clone(), laid.bars.clone(), night.starts.clone());
                                            move |_| go_to_item(&item, &doc, zoom, &bars, &starts, listening)
                                        },
                                        "{to_check_words(&item, &doc, &night.titles)}"
                                    }
                                    if let ToCheck::Note { id, .. } = &item {
                                        {
                                            let id = *id;
                                            rsx! {
                                                button {
                                                    class: "to-check-note",
                                                    disabled: building,
                                                    title: if building { BUILDING } else { "mark this note done" },
                                                    onclick: move |_| prepping.edit(SetEdit::NoteDone { id, done: true }),
                                                    "done"
                                                }
                                                button {
                                                    class: "to-check-note",
                                                    disabled: building,
                                                    title: if building { BUILDING } else { "remove this note" },
                                                    onclick: move |_| prepping.edit(SetEdit::NoteRemove { id }),
                                                    "×"
                                                }
                                            }
                                        }
                                    }
                                    // Where a suggested fix will go.
                                    div { class: "to-check-fix" }
                                }
                            }
                        }
                    }
                    if !done_notes.is_empty() {
                        button {
                            class: "to-check-note to-check-done",
                            onclick: move |_| show_done.set(!show_done()),
                            {format!("{} {} done · {}", done_notes.len(), if done_notes.len() == 1 { "note" } else { "notes" }, if show_done() { "hide" } else { "show" })}
                        }
                        if show_done() {
                            ul {
                                for note in done_notes {
                                    li { key: "{note.id}", class: "to-check-item to-check-done-item",
                                        span { class: "to-check-go",
                                            {to_check_words(&ToCheck::Note { id: note.id, minute: note.minute, text: note.text.clone() }, &doc, &night.titles)}
                                        }
                                        button {
                                            class: "to-check-note",
                                            disabled: building,
                                            title: if building { BUILDING } else { "open this note again" },
                                            onclick: move |_| prepping.edit(SetEdit::NoteDone { id: note.id, done: false }),
                                            "reopen"
                                        }
                                        button {
                                            class: "to-check-note",
                                            disabled: building,
                                            title: if building { BUILDING } else { "remove this note" },
                                            onclick: move |_| prepping.edit(SetEdit::NoteRemove { id: note.id }),
                                            "×"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(note) = vibe_note {
                        p { class: "muted vibe-note", "{note}" }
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
/// being listened to, played from `NOTE_LEAD` before it.
fn go_to_item(item: &ToCheck, doc: &SetDoc, zoom: Signal<Zoom>, bars: &[Bar], starts: &[f64], listening: Listening) {
    let track = match item {
        ToCheck::Risky { to, .. } | ToCheck::Silence { to, .. } => return go_to(zoom, bars, *to),
        ToCheck::CantPlay(unplayable) => unplayable.track,
        ToCheck::CantRender { track, .. } => *track,
        ToCheck::Outside { .. } => {
            *STEP.write() = Some(Step::Brief);
            return;
        }
        ToCheck::RenderFailed { .. } => {
            *STEP.write() = Some(Step::Ready);
            return;
        }
        ToCheck::Note { minute, .. } => {
            let Some(row) = row_at(starts, f64::from(*minute) * 60.0).and_then(|at| doc.tracks.get(at)) else { return };
            *BLOCK.write() = Some(row.id);
            *CHOSEN.write() = None;
            if listening_to(listening.listen.peek().as_ref(), doc.id) {
                play_here(listening, doc, note_from(*minute));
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

/// The mark an item of To check wears, the same as on the night: a ring
/// for a risky transition, a crosshair for a track that can't play or
/// render, amber for a note, a plain one for the rest.
fn mark_of(item: &ToCheck) -> &'static str {
    match item {
        ToCheck::Risky { .. } | ToCheck::Silence { .. } => "mark-risky",
        ToCheck::CantPlay(_) | ToCheck::CantRender { .. } | ToCheck::RenderFailed { .. } => "mark-gone",
        ToCheck::Note { .. } => "mark-note",
        ToCheck::Outside { .. } => "mark-other",
    }
}

#[cfg(test)]
mod tests {

    /// Every item of To check wears the night's own mark for its kind.
    #[test]
    fn each_item_wears_the_mark_it_has_on_the_night() {
        assert_eq!(super::mark_of(&ToCheck::Risky { from: 1, to: 2 }), "mark-risky");
        assert_eq!(super::mark_of(&ToCheck::CantPlay(Unplayable { track: 3, why: Unavailable::Gone })), "mark-gone");
        assert_eq!(super::mark_of(&ToCheck::CantRender { track: 3, why: "no".into() }), "mark-gone");
        assert_eq!(super::mark_of(&ToCheck::Note { id: 1, minute: 4, text: None }), "mark-note");
        assert_eq!(super::mark_of(&ToCheck::Outside { track: 5, minute: 400 }), "mark-other");
    }

    use super::super::tests::set;
    use super::*;
    use stelly_core::api::{Unavailable, Unplayable};
    use stelly_core::sets::{CrateEntry, SetTrack, Vibe};

    #[test]
    fn only_stellys_picks_far_from_the_vibe_are_marked() {
        let mut doc = SetDoc { tracks: [1, 2, 3, 4, 5].map(|id| SetTrack { id, open: true, ..SetTrack::default() }).to_vec(), ..set() };
        doc.tracks[1].mine = true;
        doc.crate_tracks = vec![CrateEntry { track: 3, anchor: None }];
        let closeness = HashMap::from([(1, 0.1), (2, 0.0), (3, 0.05), (4, 0.25), (5, 0.9)]);
        assert_eq!(off_vibe(&doc, &closeness), vec![1]);
        assert!(off_vibe(&doc, &HashMap::new()).is_empty(), "no vector: no mark");
        assert_eq!(off_vibe_words(0), None);
        assert_eq!(off_vibe_words(1).as_deref(), Some("1 of Stelly's picks is off-vibe"));
        assert_eq!(off_vibe_words(3).as_deref(), Some("3 of Stelly's picks are off-vibe"));
        let vibed = SetDoc { vibe: Some(Vibe { words: vec!["dark".into()], strength: 1.0 }), ..doc.clone() };
        assert_eq!(to_check(&vibed, None), to_check(&doc, None), "never a thing to check");
    }

    #[test]
    fn each_thing_to_check_says_what_it_is() {
        let doc = super::tests::set();
        let titles = HashMap::from([
            (1, TrackMeta { track_id: 1, title: "Intro".into(), ..TrackMeta::default() }),
            (2, TrackMeta { track_id: 2, title: "Tune".into(), ..TrackMeta::default() }),
        ]);
        assert_eq!(to_check_words(&ToCheck::Risky { from: 1, to: 2 }, &doc, &titles), "«Intro» → «Tune» · risky");
        assert_eq!(to_check_words(&ToCheck::Silence { from: 1, to: 2, seconds: 3.2 }, &doc, &titles), "«Intro» → «Tune» · 3 s of silence here");
        assert_eq!(to_check_words(&ToCheck::CantPlay(Unplayable { track: 2, why: Unavailable::Gone }), &doc, &titles), "«Tune» is no longer available");
        assert_eq!(to_check_words(&ToCheck::Outside { track: 9, minute: 150 }, &doc, &titles), "track 9 at 01:30 is outside the slot");
        let cant_render = ToCheck::CantRender { track: 2, why: "track 2 has no mix analysis".into() };
        assert_eq!(to_check_words(&cant_render, &doc, &titles), "can't render: «Tune» has no mix analysis");
        assert_eq!(to_check_words(&ToCheck::RenderFailed { why: "the disk is full".into() }, &doc, &titles), "can't render: the disk is full");
    }

    #[test]
    fn a_note_says_when_it_is_and_what_it_says() {
        let doc = super::super::tests::set(); // slot from 23:00
        let titles = HashMap::new();
        assert_eq!(to_check_words(&ToCheck::Note { id: 1, minute: 40, text: Some("muddy".into()) }, &doc, &titles), "note at 23:40 · muddy");
        assert_eq!(to_check_words(&ToCheck::Note { id: 2, minute: 5, text: None }, &doc, &titles), "note at 23:05");
        assert_eq!(row_at(&[0.0, 200.0, 400.0], 250.0), Some(1));
        assert_eq!(row_at(&[0.0, 200.0], -1.0), Some(0));
        assert_eq!(row_at(&[], 10.0), None);
        assert_eq!(note_from(40), 2390.0, "listened to from a little before it");
        assert_eq!(note_from(0), 0.0, "never before the top");
    }
}
