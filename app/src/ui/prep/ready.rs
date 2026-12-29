//! Ready, the last step of a set: its checklist in full, each item with
//! its mark and words and a way to the step where it is fixed, see
//! `checks`; "Ready to play" over it once it is, by the same rule as
//! Ready's tick, see `steps::ready_done`. Under it, *Start this set*, as
//! Live offers it, see `sets::StartButton`, and the export for DJ
//! software.

use super::checks::{item_step, mark_class, use_failure};
use super::steps::{ready_done, to_check, Step, ToCheck, STEP, STEPS};
use super::{PrepHead, Prepping};
use crate::ui::dj_export::DjExport;
use crate::ui::offline_copy::{with_copy, CopyButton};
use crate::ui::sets::StartButton;
use dioxus::prelude::*;
use stelly_core::api::SetSummary;
use stelly_core::checklist::{cant_play, Check};
use stelly_core::sets::SetDoc;

/// A step's name, as the steps bar gives it.
fn step_name(step: Step) -> &'static str {
    STEPS.iter().find(|(each, _)| *each == step).map_or("", |(_, name)| name)
}

/// How much Check lists, "1 thing left to check" or "3 things left to check".
fn left_words(left: usize) -> String {
    match left {
        1 => "1 thing left to check".into(),
        n => format!("{n} things left to check"),
    }
}

/// How many of what Check lists, `left`, the checklist of set `summary`
/// does not already say: a risky transition by its Risky item, a track
/// that can't play by Can't play, one outside the slot by Fits, a failed
/// render by Rendered. Ready lists the rest on a line of its own.
fn unshown(left: &[ToCheck], summary: &SetSummary) -> usize {
    left.iter()
        .filter(|item| match item {
            ToCheck::Risky { .. } => summary.risky == 0,
            ToCheck::CantPlay(_) => cant_play(summary) == 0,
            ToCheck::Outside { .. } => summary.outside == 0,
            ToCheck::CantRender { .. } | ToCheck::RenderFailed { .. } => summary.render_failed.is_none(),
            ToCheck::Note { .. } | ToCheck::Silence { .. } => true,
        })
        .count()
}

/// Ready: the set's checklist in full, "Ready to play" once it is, then
/// *Start this set* and the export.
#[component]
pub(super) fn ReadyStep(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    let summary = prepping.summary_for(&doc);
    // Why it can't render, said in full as the render item's words.
    let failed = use_failure(summary.as_ref());
    let left = to_check(&doc, summary.as_ref());
    let ready = ready_done(summary.as_ref(), &left);
    // What Check lists that the checklist does not already say.
    let more = summary.as_ref().map_or(0, |summary| unshown(&left, summary));
    rsx! {
        div { class: "prep",
            PrepHead { doc: doc.clone() }
            section { class: "ready",
                if ready {
                    h3 { class: "ready-heading", "Ready to play" }
                }
                // Until the summary is in, the head says "checking…".
                if let Some(summary) = summary {
                    ul { class: "ready-list",
                        for item in with_copy(&summary) {
                            {
                                let step = item_step(&item, &summary);
                                let words = match (&failed, item.check) {
                                    (Some(failed), Check::Rendered) => failed.clone(),
                                    _ => item.words.clone(),
                                };
                                rsx! {
                                    li { class: "ready-item",
                                        span { class: "check-dot {mark_class(item.mark)}" }
                                        span { class: "ready-words", "{words}" }
                                        if let Some(step) = step {
                                            button { class: "chip", onclick: move |_| *STEP.write() = Some(step), "go to {step_name(step)}" }
                                        }
                                        if item.check == Check::Offline {
                                            CopyButton { id: doc.id, rendered: summary.render.is_some_and(|done| done >= 1.0) }
                                        }
                                    }
                                }
                            }
                        }
                        // What Check lists that the checklist above does
                        // not already say, see `unshown`.
                        if more > 0 {
                            li { class: "ready-item",
                                span { class: "check-dot todo" }
                                span { class: "ready-words", "{left_words(more)}" }
                                button { class: "chip", onclick: move |_| *STEP.write() = Some(Step::Check), "go to Check" }
                            }
                        }
                    }
                }
                if doc.tracks.is_empty() {
                    p { class: "muted", "No tracks yet: build the night in Build, then start it here." }
                } else {
                    div { class: "ready-start",
                        StartButton { id: doc.id, name: doc.name.clone(), primary: true }
                    }
                    crate::ui::rehearse::OnStep { doc: doc.clone() }
                }
                DjExport { id: doc.id }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::api::{SetSummary, Unavailable, Unplayable};

    /// What the checklist already says is not counted again under it.
    #[test]
    fn what_the_checklist_shows_is_not_counted_again() {
        let summary = SetSummary { tracks: 3, render: Some(1.0), ..SetSummary::default() };
        let outside = ToCheck::Outside { track: 9, minute: 200 };
        let failed = ToCheck::RenderFailed { why: "the disk is full".into() };
        let cant_render = ToCheck::CantRender { track: 2, why: "track 2 has no mix analysis".into() };
        let risky = ToCheck::Risky { from: 1, to: 2 };
        let gone = ToCheck::CantPlay(Unplayable { track: 2, why: Unavailable::Gone });
        let all = [outside.clone(), failed.clone(), cant_render.clone(), risky.clone(), gone.clone()];
        assert_eq!(unshown(&all, &summary), 5, "the checklist says none of them");
        let says = SetSummary {
            outside: 1,
            risky: 1,
            render_failed: Some("the disk is full".into()),
            unplayables: vec![Unplayable { track: 2, why: Unavailable::Gone }],
            ..summary
        };
        assert_eq!(unshown(&all, &says), 0);
        assert_eq!(unshown(&[outside], &SetSummary { risky: 1, ..SetSummary::default() }), 1);
    }
}
