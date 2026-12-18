//! Ready, the last step of a set: its checklist in full, each item with
//! its mark and words and a way to the step where it is fixed, see
//! `checks`; "Ready to play" over it once it is, by the same rule as
//! Ready's tick, see `steps::ready_done`. Under it, *Start this set*, as
//! Live offers it, see `sets::StartButton`, and the export for DJ
//! software.

use super::checks::{item_step, mark_class, use_failure};
use super::steps::{ready_done, to_check, Step, STEP, STEPS};
use super::{PrepHead, Prepping};
use crate::ui::dj_export::DjExport;
use crate::ui::sets::StartButton;
use dioxus::prelude::*;
use stelly_core::checklist::{checklist, Check};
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
                        for item in checklist(&summary) {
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
                                    }
                                }
                            }
                        }
                        // What Check lists, a track outside the slot among
                        // it, which the summary does not know of.
                        if !left.is_empty() {
                            li { class: "ready-item",
                                span { class: "check-dot todo" }
                                span { class: "ready-words", "{left_words(left.len())}" }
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
                }
                DjExport { id: doc.id }
            }
        }
    }
}
