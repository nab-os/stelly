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
use super::layout::{focus_on, Bar, Focus, Zoom};
use super::steps::{to_check, Step, ToCheck, STEP};
use super::timeline::Timeline;
use super::{go_to, use_night, use_reveal, NightScroll, PrepHead, RiskyStepper, ZoomPicker, BLOCK, CHOSEN};
use crate::api::TrackMeta;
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
        ToCheck::CantRender { track, why } => format!("can't render: {}", why.replacen(&format!("track {track}"), &named(*track), 1)),
        ToCheck::RenderFailed { why } => format!("can't render: {why}"),
    }
}

/// Check: the risky transitions to step through, the night, what is chosen
/// on it under it, and what is left to check beside it.
#[component]
pub(super) fn CheckStep(doc: SetDoc) -> Element {
    let night = use_night(&doc, false);
    let zoom = night.zoom;
    let laid = &night.laid;
    let left = to_check(&doc, night.summary.as_ref());
    let chosen = CHOSEN().and_then(|to| laid.bars.iter().find(|bar| bar.to == to).cloned());
    let picked = BLOCK().filter(|id| doc.tracks.iter().any(|row| row.id == *id));
    use_reveal(chosen.as_ref().map(|bar| bar.x));
    let hint = if doc.tracks.is_empty() { "No tracks yet: build the night in Build." } else { "Click a transition to edit how it goes, or a track for its card." };
    rsx! {
        div { class: "prep",
            PrepHead {
                doc: doc.clone(),
                end: rsx! {
                    ZoomPicker { zoom, zoom_chosen: night.zoom_chosen }
                },
                RiskyStepper { bars: laid.bars.clone(), zoom, summary: night.summary.clone() }
            }
            div { class: "prep-body",
                div { class: "prep-main",
                    NightScroll { width: night.width, fit: zoom() == Zoom::Night,
                        Timeline {
                            laid: laid.clone(),
                            names: night.names.clone(),
                            now_x: night.now_x,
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
                                            ToCheck::RenderFailed { .. } => "see why in Ready",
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
/// chosen; a track that can't play or can't render, chosen to swap it, see `focus_on`; a
/// track outside the slot, to Brief; a render that failed naming no track,
/// to Ready, which says why.
fn go_to_item(item: &ToCheck, doc: &SetDoc, zoom: Signal<Zoom>, bars: &[Bar]) {
    let track = match item {
        ToCheck::Risky { to, .. } => return go_to(zoom, bars, *to),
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
        let cant_render = ToCheck::CantRender { track: 2, why: "track 2 has no mix analysis".into() };
        assert_eq!(to_check_words(&cant_render, &doc, &titles), "can't render: «Tune» has no mix analysis");
        assert_eq!(to_check_words(&ToCheck::RenderFailed { why: "the disk is full".into() }, &doc, &titles), "can't render: the disk is full");
    }
}
