//! A set's checklist where Prep and the sets list show it: on every step's
//! head, a row of its items, each a button to the step where it is fixed;
//! in the sets list, a dot per item. See `stelly_core::checklist`.

use super::steps::{Step, STEP};
use dioxus::prelude::*;
use stelly_core::api::SetSummary;
use stelly_core::checklist::{checklist, Check, Item, Mark};

/// The class a check's mark is drawn with.
pub fn mark_class(mark: Mark) -> &'static str {
    match mark {
        Mark::Done => "done",
        Mark::Todo => "todo",
        Mark::Waiting => "waiting",
        Mark::Unavailable => "na",
    }
}

/// The step where `item` of set `summary`'s checklist is fixed: fitting
/// the slot in Brief while there is no slot or no track, else in Build;
/// what is risky or can't play in Check; nowhere for what the server does,
/// rendering, or what is not offered yet.
pub fn item_step(item: &Item, summary: &SetSummary) -> Option<Step> {
    match item.check {
        Check::Fits if summary.slot.is_none() || summary.tracks == 0 => Some(Step::Brief),
        Check::Fits => Some(Step::Build),
        Check::Risky | Check::CantPlay => Some(Step::Check),
        Check::Rendered | Check::Offline => None,
    }
}

/// Set `summary`'s checklist as dots, one per item, each titled with its
/// words.
#[component]
pub fn Dots(summary: SetSummary) -> Element {
    rsx! {
        span { class: "check-dots",
            for item in checklist(&summary) {
                span { class: "check-dot {mark_class(item.mark)}", title: "{item.words}" }
            }
        }
    }
}

/// The open set's checklist on a step's head: each item's mark and words,
/// a button to the step where it is fixed; "checking…" until its `summary`
/// is in.
#[component]
pub(super) fn ChecklistRow(summary: Option<SetSummary>) -> Element {
    let Some(summary) = summary else {
        return rsx! {
            span { class: "checklist-row muted", "checking…" }
        };
    };
    rsx! {
        span { class: "checklist-row",
            for item in checklist(&summary) {
                {
                    let step = item_step(&item, &summary);
                    rsx! {
                        button {
                            class: "checklist-item {mark_class(item.mark)}",
                            disabled: step.is_none(),
                            title: if step.is_some() { "go where it is fixed" } else { "" },
                            onclick: move |_| {
                                if step.is_some() {
                                    *STEP.write() = step;
                                }
                            },
                            span { class: "check-dot {mark_class(item.mark)}" }
                            "{item.words}"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::checklist::checklist;
    use stelly_core::sets::Slot;

    #[test]
    fn each_check_goes_where_it_is_fixed() {
        let summary = SetSummary { tracks: 3, slot: Some(Slot::default()), short_by: Some(10), risky: 1, render: Some(1.0), ..SetSummary::default() };
        let list = checklist(&summary);
        assert_eq!(list.iter().map(|item| item_step(item, &summary)).collect::<Vec<_>>(), vec![Some(Step::Build), Some(Step::Check), Some(Step::Check), None, None]);
        let unslotted = SetSummary { slot: None, ..summary.clone() };
        assert_eq!(item_step(&checklist(&unslotted)[0], &unslotted), Some(Step::Brief));
        assert_eq!(list.iter().map(|item| mark_class(item.mark)).collect::<Vec<_>>(), ["todo", "todo", "done", "done", "na"]);
    }
}
