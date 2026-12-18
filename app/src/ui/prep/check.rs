//! Check, the third step of a set: what is left to look at before it is
//! ready. Beside the night, *To check* lists the risky transitions not
//! called fine as is, the tracks that can't play and the tracks asked at a
//! time outside the slot, see `steps::to_check`; clicking one goes to it:
//! the transition, chosen on the timeline, the track that can't play,
//! chosen to swap it, or Brief, to change the slot. Under the night, the
//! transition or track chosen, edited: a risky transition can be called
//! fine as is there, and one of Stelly's picks made the person's.

use super::editor::{self, at_words, BlockCard, Editor};
use super::layout::{focus_on, Bar, Focus, Zoom};
use super::steps::{to_check, Step, ToCheck, STEP};
use super::timeline::Timeline;
use super::{editor_hint, go_to, header_words, use_night, use_reveal, NightScroll, PrepHead, RiskyStepper, ZoomPicker, BLOCK, CHOSEN, SWAPPED};
use crate::api::{MixBrief, TrackMeta};
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::sets::SetDoc;

/// What is left to check, in words: "«A» → «B» · risky", "«A» is no longer
/// available", "«A» at 01:30 is outside the slot"; a track whose title is
/// not known yet is "track 9".
pub fn to_check_words(item: &ToCheck, doc: &SetDoc, titles: &HashMap<i64, TrackMeta>) -> String {
    let named = |id: i64| titles.get(&id).map(|meta| format!("«{}»", meta.title)).unwrap_or_else(|| format!("track {id}"));
    match item {
        ToCheck::Risky { from, to } => format!("{} → {} · risky", named(*from), named(*to)),
        ToCheck::CantPlay(unplayable) => format!("{} {}", named(unplayable.track), unplayable.why.words()),
        ToCheck::Outside { track, minute } => format!("{} at {} is outside the slot", named(*track), at_words(doc, *minute)),
    }
}

/// Check: the risky transitions to step through, the night, what is chosen
/// on it under it, and what is left to check beside it.
#[component]
pub(super) fn CheckStep(doc: SetDoc) -> Element {
    let night = use_night(&doc, false);
    let zoom = night.zoom;
    let laid = &night.laid;
    let summary = header_words(&doc, &night.starts, night.summary.as_ref().and_then(|set| set.render));
    let left = to_check(&doc, night.summary.as_ref());
    let chosen = CHOSEN().and_then(|to| laid.bars.iter().find(|bar| bar.to == to).cloned());
    let picked = BLOCK().filter(|id| doc.tracks.iter().any(|row| row.id == *id));
    use_reveal(chosen.as_ref().map(|bar| bar.x));
    let hint = if doc.tracks.is_empty() { "No tracks yet: build the night in Build." } else { editor_hint(&doc) };
    rsx! {
        div { class: "prep",
            PrepHead {
                doc: doc.clone(),
                end: rsx! {
                    ZoomPicker { zoom, zoom_chosen: night.zoom_chosen }
                },
                span { class: "prep-summary muted", "{summary}" }
                RiskyStepper { bars: laid.bars.clone(), zoom }
            }
            div { class: "prep-body",
                div { class: "prep-main",
                    NightScroll { width: night.width, fit: zoom() == Zoom::Night,
                        Timeline {
                            laid: laid.clone(),
                            names: night.names.clone(),
                            now_x: None,
                            chosen: chosen.as_ref().map(|bar| bar.to),
                            picked,
                            curve: doc.curve.clone(),
                            unplayable: night.unplayable.clone(),
                            shaping: false,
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
                                li { class: "to-check-item",
                                    button {
                                        class: "to-check-go",
                                        title: match &item {
                                            ToCheck::Outside { .. } => "change the slot in Brief, or the time it is asked at in My tracks",
                                            _ => "go to it on the night",
                                        },
                                        onclick: {
                                            let (item, doc, bars) = (item.clone(), doc.clone(), laid.bars.clone());
                                            move |_| go_to_item(&item, &doc, zoom, &bars)
                                        },
                                        "{to_check_words(&item, &doc, &night.titles)}"
                                    }
                                    // Where a suggested fix will go.
                                    div { class: "to-check-fix" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Goes to what is left to check, `item` of `doc`: a risky transition,
/// chosen; a track that can't play, chosen to swap it, see `focus_on`; a
/// track outside the slot, to Brief.
fn go_to_item(item: &ToCheck, doc: &SetDoc, zoom: Signal<Zoom>, bars: &[Bar]) {
    let track = match item {
        ToCheck::Risky { to, .. } => return go_to(zoom, bars, *to),
        ToCheck::CantPlay(unplayable) => unplayable.track,
        ToCheck::Outside { .. } => {
            *STEP.write() = Some(Step::Brief);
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

/// Under the night, what is chosen on it: the card of the track clicked,
/// while it is still in the set, or the editor of the transition chosen,
/// with what a swap just came to; else `hint`, how to choose one.
#[component]
pub(super) fn ChosenEditor(doc: SetDoc, bars: Vec<Bar>, starts: Vec<f64>, titles: HashMap<i64, TrackMeta>, briefs: Vec<MixBrief>, hint: String) -> Element {
    let title = |id: i64| titles.get(&id).map(|meta| meta.title.clone()).unwrap_or_else(|| "…".into());
    let chosen = CHOSEN().and_then(|to| bars.iter().find(|bar| bar.to == to).cloned());
    let picked = BLOCK().filter(|id| doc.tracks.iter().any(|row| row.id == *id));
    let card = picked.and_then(|id| {
        let row = doc.tracks.iter().position(|row| row.id == id)?;
        let at = at_words(&doc, (starts.get(row).copied().unwrap_or(0.0) / 60.0).round() as u32);
        let brief = briefs.iter().find(|brief| brief.track_id == id).cloned();
        Some((id, doc.is_mine(id), at, titles.get(&id).cloned(), brief))
    });
    // What a swap just came to, while the track it put in is chosen.
    let swapped = SWAPPED().filter(|track| CHOSEN() == Some(*track)).map(|track| editor::swap_note(&title(track), &bars, track));
    rsx! {
        div { class: "prep-editor",
            if let Some((track, mine, at, meta, brief)) = card {
                BlockCard { key: "{track}", track, mine, at, meta, brief }
            } else if let Some(bar) = chosen {
                Editor {
                    swapped,
                    key: "{bar.from}-{bar.to}",
                    from_title: title(bar.from),
                    to_title: title(bar.to),
                    next_title: doc.tracks.iter().position(|row| row.id == bar.to).and_then(|at| doc.tracks.get(at + 1)).map(|row| title(row.id)),
                    bar,
                    doc: doc.clone(),
                }
            } else {
                p { class: "muted", "{hint}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::set;
    use super::*;
    use stelly_core::api::{Unavailable, Unplayable};

    #[test]
    fn each_thing_to_check_says_what_it_is() {
        let doc = super::tests::set();
        let titles = HashMap::from([
            (1, TrackMeta { track_id: 1, title: "Intro".into(), ..TrackMeta::default() }),
            (2, TrackMeta { track_id: 2, title: "Tune".into(), ..TrackMeta::default() }),
        ]);
        assert_eq!(to_check_words(&ToCheck::Risky { from: 1, to: 2 }, &doc, &titles), "«Intro» → «Tune» · risky");
        assert_eq!(to_check_words(&ToCheck::CantPlay(Unplayable { track: 2, why: Unavailable::Gone }), &doc, &titles), "«Tune» is no longer available");
        assert_eq!(to_check_words(&ToCheck::Outside { track: 9, minute: 150 }, &doc, &titles), "track 9 at 01:30 is outside the slot");
    }
}
