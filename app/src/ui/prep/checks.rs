//! A set's checklist where Prep and the sets list show it: on every step's
//! head, a row of its items, each a button to the step where it is fixed;
//! in the sets list, a dot per item. See `stelly_core::checklist`.

use super::steps::{failed_track, Step, STEP};
use crate::backend::backend;
use crate::ui::sets::failure_line;
use dioxus::prelude::*;
use stelly_core::api::{SetSummary, Unavailable};
use crate::ui::offline_copy::with_copy;
use stelly_core::checklist::{Check, Item, Mark};

/// The class a check's mark is drawn with.
/// Which check an item is, for the mark it wears: a ring for risky, a
/// crosshair for what can't play or render, as on the night.
pub fn check_class(check: Check) -> &'static str {
    match check {
        Check::Fits => "check-fits",
        Check::Risky => "check-risky",
        Check::CantPlay => "check-cant-play",
        Check::Rendered => "check-rendered",
        Check::Offline => "check-offline",
    }
}

pub fn mark_class(mark: Mark) -> &'static str {
    match mark {
        Mark::Done => "done",
        Mark::Todo => "todo",
        Mark::Waiting => "waiting",
        Mark::Unavailable => "na",
    }
}

/// The step where `item` of set `summary`'s checklist is fixed: fitting
/// the slot in Brief while there is no slot or a track is set outside it,
/// else in Build, tracks and
/// all; what is risky or can't play in Check, and a render that failed on a
/// track, which Check lists; nowhere for what the server does, rendering
/// otherwise, or what is not offered yet.
pub fn item_step(item: &Item, summary: &SetSummary) -> Option<Step> {
    match item.check {
        Check::Fits if summary.slot.is_none() => Some(Step::Brief),
        // A track set outside the slot: the slot changed in Brief, as
        // Check's own item goes.
        Check::Fits if summary.tracks > 0 && summary.outside > 0 => Some(Step::Brief),
        Check::Fits => Some(Step::Build),
        Check::Risky | Check::CantPlay => Some(Step::Check),
        Check::Rendered if failed_track(summary).is_some() => Some(Step::Check),
        Check::Rendered | Check::Offline => None,
    }
}

/// The track set `summary`'s render failure names, to say it by its title:
/// the track that can't be fetched, else the one the failure names.
fn failure_track(summary: &SetSummary) -> Option<i64> {
    match summary.unplayable.filter(|unplayable| unplayable.why != Unavailable::Unknown) {
        Some(unplayable) => Some(unplayable.track),
        None => failed_track(summary),
    }
}

/// Why set `summary` can't be rendered, as `sets::failure_line` says it,
/// the track it names said by `named`, its title and artist, once known:
/// "can't render: «Tune» has no mix analysis".
pub fn failure_words(summary: &SetSummary, named: Option<&(String, String)>) -> Option<String> {
    let line = failure_line(summary, named)?;
    // A track that can't be fetched, `failure_line` names itself.
    let fetched = summary.unplayable.is_some_and(|unplayable| unplayable.why != Unavailable::Unknown);
    Some(match (failed_track(summary).filter(|_| !fetched), named) {
        (Some(track), Some((title, _))) => line.replacen(&format!("track {track}"), &format!("«{title}»"), 1),
        _ => line,
    })
}

/// Why set `summary` can't be rendered, its track named once its title is
/// in, see `failure_words`; none while it renders or is unknown.
pub fn use_failure(summary: Option<&SetSummary>) -> Option<String> {
    let track = summary.and_then(failure_track);
    let named = use_resource(use_reactive!(|track| async move {
        let track = track?;
        let meta = backend().space_tracks(vec![track]).await.ok()?.into_iter().find(|meta| meta.track_id == track)?;
        Some((meta.title, meta.artist))
    }));
    let named = named.read().clone().flatten();
    summary.and_then(|summary| failure_words(summary, named.as_ref()))
}

/// Set `summary`'s checklist as dots, one per item, each titled and
/// labelled with its words.
#[component]
pub fn Dots(summary: SetSummary) -> Element {
    rsx! {
        span { class: "check-dots",
            for item in with_copy(&summary) {
                span { class: "check-dot {mark_class(item.mark)} {check_class(item.check)}", role: "img", title: "{item.words}", aria_label: "{item.words}" }
            }
        }
    }
}

/// The open set's checklist on a step's head: each item's mark and words,
/// a button to the step where it is fixed; "checking…" until its `summary`
/// is in.
#[component]
pub(super) fn ChecklistRow(summary: Option<SetSummary>) -> Element {
    // Why it can't render, as the render item's title.
    let failed = use_failure(summary.as_ref());
    let Some(summary) = summary else {
        return rsx! {
            span { class: "checklist-row muted", "checking…" }
        };
    };
    rsx! {
        span { class: "checklist-row",
            for item in with_copy(&summary) {
                {
                    let step = item_step(&item, &summary);
                    let title = match (&failed, item.check) {
                        (Some(failed), Check::Rendered) => failed.clone(),
                        _ if step.is_some() => "go where it is fixed".to_string(),
                        _ => String::new(),
                    };
                    rsx! {
                        button {
                            class: "checklist-item {mark_class(item.mark)} {check_class(item.check)}",
                            disabled: step.is_none(),
                            title: "{title}",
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
        // No tracks yet: built in Build with a slot, given one in Brief without.
        let empty = SetSummary { tracks: 0, ..summary.clone() };
        assert_eq!(item_step(&checklist(&empty)[0], &empty), Some(Step::Build));
        let empty = SetSummary { slot: None, ..empty };
        assert_eq!(item_step(&checklist(&empty)[0], &empty), Some(Step::Brief));
        // A render that failed on a track goes to Check, which lists it;
        // one naming none goes nowhere.
        let failed = SetSummary { render_failed: Some("track 2 has no mix analysis".into()), ..summary.clone() };
        assert_eq!(item_step(&checklist(&failed)[3], &failed), Some(Step::Check));
        let failed = SetSummary { render_failed: Some("the disk is full".into()), ..summary.clone() };
        assert_eq!(item_step(&checklist(&failed)[3], &failed), None);
        assert_eq!(list.iter().map(|item| mark_class(item.mark)).collect::<Vec<_>>(), ["todo", "todo", "done", "done", "na"]);
        // A track set outside the slot is fixed in Brief, as Check's item is.
        let outside = SetSummary { outside: 1, ..summary.clone() };
        assert_eq!(item_step(&checklist(&outside)[0], &outside), Some(Step::Brief));
    }

    /// Why a set can't render names the track, by its title once known.
    #[test]
    fn a_failed_render_names_its_track() {
        use stelly_core::api::Unplayable;
        let failed = SetSummary { tracks: 3, render: Some(0.5), render_failed: Some("track 2 has no mix analysis".into()), ..SetSummary::default() };
        let named = ("Tune".to_string(), "Someone".to_string());
        assert_eq!(failure_track(&failed), Some(2));
        assert_eq!(failure_words(&failed, Some(&named)).as_deref(), Some("can't render: «Tune» has no mix analysis"));
        assert_eq!(failure_words(&failed, None).as_deref(), Some("can't render: track 2 has no mix analysis"));
        let gone = SetSummary {
            render_failed: Some("track 7 is no longer available".into()),
            unplayable: Some(Unplayable { track: 7, why: Unavailable::Gone }),
            ..failed.clone()
        };
        assert_eq!(failure_words(&gone, Some(&named)).as_deref(), Some("can't render: «Tune» by Someone is no longer available — swap it"));
        assert_eq!(failure_words(&SetSummary { render_failed: None, ..failed }, None), None);
    }
}
