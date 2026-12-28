//! The steps a set is prepared in, across the top of the Set screen in
//! place of tabs: *Brief*, its slot and shape; *Build*, its tracks; *Check*,
//! what is left to look at; *Ready*, every check done. Each is ticked when
//! done by its own rule, see `step_done`, and any can be opened at any time;
//! *Live* sits beside them. Opening a set lands on the first step with
//! something to do, see `landing`. With no set open, only *Live* shows.

use super::{Prepping, OPEN_SET};
use crate::ui::dj::{Tab, TAB};
use dioxus::prelude::*;
use stelly_core::api::{SetSummary, Unavailable, Unplayable};
use stelly_core::checklist::{all_done, checklist};
use stelly_core::listen::track_named;
use stelly_core::sets::{open_notes, outside_the_slot, risky_transitions, silences, SetDoc};

/// A step of preparing a set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Brief,
    Build,
    Check,
    Ready,
}

/// The steps in order, with their names.
pub const STEPS: [(Step, &str); 4] = [(Step::Brief, "Brief"), (Step::Build, "Build"), (Step::Check, "Check"), (Step::Ready, "Ready")];

/// The step Prep shows; `None` until the open set is loaded, when it lands
/// where there is something to do.
pub static STEP: GlobalSignal<Option<Step>> = Signal::global(|| None);

/// Something left to look at in a set before it is ready.
#[derive(Clone, Debug, PartialEq)]
pub enum ToCheck {
    /// A risky transition not called fine as is.
    Risky { from: i64, to: i64 },
    /// A silence left at the cut between two tracks, seconds.
    Silence { from: i64, to: i64, seconds: f64 },
    /// A track of the set that can't be fetched to render.
    CantPlay(Unplayable),
    /// A track asked at a minute the slot no longer holds.
    Outside { track: i64, minute: u32 },
    /// A track of the set the render failed on otherwise, and what the
    /// server said of it.
    CantRender { track: i64, why: String },
    /// A render that failed naming no track, and what the server said.
    RenderFailed { why: String },
    /// A note dropped at a minute of the set, not done yet.
    Note { id: u32, minute: u32, text: Option<String> },
}

/// What is left to check in set `doc`, with its `summary` when there is
/// one: its risky transitions not fine as is, in row order; then the
/// silences left at its cuts, fine as is or not; then its tracks
/// that can't play for a known reason, in row order; then the track of the
/// set the render failed on otherwise, when the failure names one, or the
/// failure itself when it names no track; then the tracks asked at a time
/// outside its slot; then its open notes, by minute.
pub fn to_check(doc: &SetDoc, summary: Option<&SetSummary>) -> Vec<ToCheck> {
    let risky = risky_transitions(doc).into_iter().filter(|&(from, to)| !doc.is_fine(from, to)).map(|(from, to)| ToCheck::Risky { from, to });
    let unplayables = unplayables_in(doc, summary);
    let cant_render = summary
        .and_then(|s| Some((failed_track(s)?, s.render_failed.clone()?)))
        .filter(|(track, _)| doc.tracks.iter().any(|row| row.id == *track) && !unplayables.iter().any(|unplayable| unplayable.track == *track))
        .map(|(track, why)| ToCheck::CantRender { track, why });
    let render_failed = summary
        .filter(|s| failed_track(s).is_none())
        .and_then(|s| s.render_failed.clone())
        .map(|why| ToCheck::RenderFailed { why });
    let cant_play = unplayables.into_iter().map(ToCheck::CantPlay);
    let outside = outside_the_slot(doc).into_iter().map(|(track, minute)| ToCheck::Outside { track, minute });
    let notes = open_notes(doc).into_iter().map(|note| ToCheck::Note { id: note.id, minute: note.minute, text: note.text.clone() });
    let silences = silences(doc).into_iter().map(|(from, to, seconds)| ToCheck::Silence { from, to, seconds });
    risky.chain(silences).chain(cant_play).chain(cant_render).chain(render_failed).chain(outside).chain(notes).collect()
}

/// The track set `summary`'s render failure names, as the server words
/// it, "track 7 has no mix analysis"; none when it names none.
pub fn failed_track(summary: &SetSummary) -> Option<i64> {
    track_named(summary.render_failed.as_deref()?)
}

/// The tracks of set `doc` that can't be fetched to render for a known
/// reason, by its `summary` when there is one, in row order.
pub fn unplayables_in(doc: &SetDoc, summary: Option<&SetSummary>) -> Vec<Unplayable> {
    let unplayables: Vec<Unplayable> = match summary {
        Some(s) if !s.unplayables.is_empty() => s.unplayables.clone(),
        Some(s) => s.unplayable.into_iter().collect(),
        None => Vec::new(),
    };
    doc.tracks
        .iter()
        .filter_map(|row| unplayables.iter().find(|unplayable| unplayable.track == row.id && unplayable.why != Unavailable::Unknown))
        .copied()
        .collect()
}

/// Whether the set is ready, Ready ticked: every check of its `summary`
/// done and nothing `left` to check in the set itself. The one rule for
/// Ready's tick and its heading.
pub fn ready_done(summary: Option<&SetSummary>, left: &[ToCheck]) -> bool {
    left.is_empty() && summary.is_some_and(|s| all_done(&checklist(s)))
}

/// Whether `step` of set `doc` is done, with what is `left` to check.
pub fn step_done(step: Step, doc: &SetDoc, summary: Option<&SetSummary>, left: &[ToCheck]) -> bool {
    match step {
        Step::Brief => doc.slot.is_some(),
        Step::Build => !doc.tracks.is_empty(),
        // Not while the summary, which says what can't play, is unknown.
        Step::Check => !doc.tracks.is_empty() && left.is_empty() && summary.is_some(),
        Step::Ready => ready_done(summary, left),
    }
}

/// Where opening set `doc` lands: Brief while it has no tracks, else Check
/// while anything is `left`, else Ready.
pub fn landing(doc: &SetDoc, left: &[ToCheck]) -> Step {
    if doc.tracks.is_empty() {
        Step::Brief
    } else if !left.is_empty() {
        Step::Check
    } else {
        Step::Ready
    }
}

/// Where opening set `doc` lands now, with its `summary` when it is in,
/// once it has been `asked` for so many times, answered or not: Brief at
/// once for a set with no tracks; else, with the summary in, as `landing`
/// says; without it, not yet, unless asked again since, see
/// `SUMMARY_POLL`, then where `landing` says but never Ready, which needs
/// the summary to be said ready.
pub fn lands_on(doc: &SetDoc, summary: Option<&SetSummary>, asked: u32) -> Option<Step> {
    if doc.tracks.is_empty() {
        return Some(Step::Brief);
    }
    match summary {
        Some(summary) => Some(landing(doc, &to_check(doc, Some(summary)))),
        None if asked >= 2 => Some(match landing(doc, &to_check(doc, None)) {
            Step::Ready => Step::Check,
            step => step,
        }),
        None => None,
    }
}

/// A step in words, the `at`th from 0: "1 Brief ✓", "4 Ready".
pub fn step_label(at: usize, name: &str, done: bool) -> String {
    format!("{} {name}{}", at + 1, if done { " ✓" } else { "" })
}

/// The steps of the open set, each ticked when done, then Live; only Live
/// with no set open.
#[component]
pub fn StepsBar() -> Element {
    let prepping = use_context::<Prepping>();
    let tab = TAB();
    let step = STEP();
    let open = OPEN_SET();
    let doc = prepping.doc.read().clone().filter(|doc| Some(doc.id) == open);
    let summary = doc.as_ref().and_then(|doc| prepping.summary_for(doc));
    let left = doc.as_ref().map(|doc| to_check(doc, summary.as_ref())).unwrap_or_default();
    let live = tab == Tab::Live || open.is_none();
    // With no set open there is only Live, and a lone tab says nothing.
    if open.is_none() {
        return rsx! {};
    }
    rsx! {
        div { class: "set-tabs", role: "tablist",
            if open.is_some() {
                for (at, (each, name)) in STEPS.into_iter().enumerate() {
                    {
                        let done = doc.as_ref().is_some_and(|doc| step_done(each, doc, summary.as_ref(), &left));
                        let label = step_label(at, name, done);
                        let active = !live && step == Some(each);
                        rsx! {
                            button {
                                class: if active { "set-tab active" } else { "set-tab" },
                                role: "tab",
                                aria_selected: active,
                                aria_label: "{label}",
                                title: "{label}",
                                onclick: move |_| {
                                    *TAB.write() = Tab::Prep;
                                    *STEP.write() = Some(each);
                                },
                                span { class: "step-at", "{at + 1}" }
                                span { class: "step-name", "{name}" }
                                if done {
                                    span { class: "step-done", title: "done", {crate::ui::icons::check()} }
                                }
                            }
                        }
                    }
                }
                span { class: "set-tabs-gap" }
            }
            button {
                class: if live { "set-tab set-live active" } else { "set-tab set-live" },
                role: "tab",
                aria_selected: live,
                onclick: move |_| *TAB.write() = Tab::Live,
                "Live"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::api::{MixPlan, MixWay, Unavailable};
    use stelly_core::sets::{CrateEntry, SetTrack, Slot};

    fn night(scores: &[f64]) -> SetDoc {
        let ids: Vec<i64> = (1..=scores.len() as i64 + 1).collect();
        SetDoc {
            tracks: ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
            plan: MixPlan { tracks: ids.clone(), ways: ids[1..].iter().zip(scores).map(|(&to, &score)| MixWay { to, score, ..MixWay::default() }).collect(), ..MixPlan::default() },
            ..super::super::tests::set()
        }
    }

    #[test]
    fn a_set_lands_where_there_is_something_to_do() {
        let empty = super::super::tests::set();
        assert_eq!(landing(&empty, &to_check(&empty, None)), Step::Brief);
        let mut doc = night(&[0.8, 0.2]);
        let left = to_check(&doc, None);
        assert_eq!(left, vec![ToCheck::Risky { from: 2, to: 3 }]);
        assert_eq!(landing(&doc, &left), Step::Check);
        doc.fine = vec![(2, 3)];
        assert_eq!(landing(&doc, &to_check(&doc, None)), Step::Ready);
    }

    /// Opening a set waits for its summary before landing, but for one
    /// with no tracks, which lands on Brief; with none after a second ask,
    /// it lands, but never on Ready.
    #[test]
    fn a_set_lands_once_its_summary_is_in() {
        let empty = super::super::tests::set();
        assert_eq!(lands_on(&empty, None, 0), Some(Step::Brief), "nothing to wait for");
        let doc = night(&[0.8]);
        assert_eq!(lands_on(&doc, None, 0), None, "not asked yet");
        assert_eq!(lands_on(&doc, None, 1), None, "the first ask went unanswered");
        let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
        assert_eq!(lands_on(&doc, Some(&ready), 1), Some(Step::Ready));
        assert_eq!(lands_on(&doc, Some(&SetSummary { risky: 1, ..ready.clone() }), 1), Some(Step::Ready), "what is left comes from the set");
        assert_eq!(lands_on(&doc, None, 2), Some(Step::Check), "after the poll, but not on Ready");
        let risky = night(&[0.2]);
        assert_eq!(lands_on(&risky, None, 2), Some(Step::Check));
    }

    #[test]
    fn what_is_left_to_check_comes_from_the_set_and_its_summary() {
        let mut doc = night(&[0.8, 0.2]);
        doc.crate_tracks = vec![CrateEntry { track: 9, anchor: Some(200) }];
        doc.slot = Some(Slot { end: 0, ..doc.slot.clone().unwrap() }); // 23:00–00:00
        let summary = SetSummary {
            unplayables: vec![
                Unplayable { track: 1, why: Unavailable::Gone },
                Unplayable { track: 44, why: Unavailable::Gone },
                Unplayable { track: 2, why: Unavailable::Unknown },
            ],
            ..SetSummary::default()
        };
        assert_eq!(
            to_check(&doc, Some(&summary)),
            vec![
                ToCheck::Risky { from: 2, to: 3 },
                ToCheck::CantPlay(Unplayable { track: 1, why: Unavailable::Gone }),
                ToCheck::Outside { track: 9, minute: 200 },
            ]
        );
    }

    #[test]
    fn a_step_is_done_by_its_own_rule() {
        let empty = super::super::tests::set();
        let none = to_check(&empty, None);
        assert!(step_done(Step::Brief, &empty, None, &none));
        assert!(!step_done(Step::Build, &empty, None, &none));
        assert!(!step_done(Step::Check, &empty, None, &none), "nothing to check in an empty set is not checked");
        assert!(!step_done(Step::Ready, &empty, None, &none));
        assert!(!step_done(Step::Brief, &SetDoc { slot: None, ..night(&[0.8]) }, None, &[]));
        let doc = night(&[0.8]);
        let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
        assert!(step_done(Step::Check, &doc, Some(&ready), &[]));
        assert!(step_done(Step::Ready, &doc, Some(&ready), &[]));
        assert!(!step_done(Step::Ready, &doc, Some(&SetSummary { render: None, ..ready.clone() }), &[]), "not rendered ahead is not ready");
        assert!(!step_done(Step::Ready, &doc, None, &[]));
        assert!(!step_done(Step::Check, &doc, None, &[]), "not checked while the summary is unknown");
        assert_eq!((step_label(0, "Brief", true), step_label(3, "Ready", false)), ("1 Brief ✓".to_string(), "4 Ready".to_string()));
    }

    /// A render that failed on a track of the set, not for want of it, is
    /// left to check, the track named, so Check is not ticked, and one
    /// naming no track is too; one already said to be unplayable, or naming
    /// a track not of the set, is not.
    #[test]
    fn a_render_failed_on_a_track_is_left_to_check() {
        let doc = night(&[0.8]);
        let failed = |why: &str| SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(0.5), render_failed: Some(why.into()), ..SetSummary::default() };
        let analysis = failed("track 2 has no mix analysis");
        assert_eq!(failed_track(&analysis), Some(2));
        let left = to_check(&doc, Some(&analysis));
        assert_eq!(left, vec![ToCheck::CantRender { track: 2, why: "track 2 has no mix analysis".into() }]);
        assert!(!step_done(Step::Check, &doc, Some(&analysis), &left));
        assert_eq!(to_check(&doc, Some(&failed("track 44 has no mix analysis"))), vec![], "not of the set");
        assert_eq!(failed_track(&failed("the disk is full")), None);
        // Naming no track: left to check all the same, so Check is not ticked.
        let disk = failed("the disk is full");
        let left = to_check(&doc, Some(&disk));
        assert_eq!(left, vec![ToCheck::RenderFailed { why: "the disk is full".into() }]);
        assert!(!step_done(Step::Check, &doc, Some(&disk), &left));
        let gone = SetSummary { unplayables: vec![Unplayable { track: 2, why: Unavailable::Gone }], ..failed("track 2 is no longer available") };
        assert_eq!(to_check(&doc, Some(&gone)), vec![ToCheck::CantPlay(Unplayable { track: 2, why: Unavailable::Gone })], "said once");
    }

    /// Ready is ticked only when every check is done and nothing is left to
    /// check in the set itself, a track set at a time outside the slot
    /// included, which the summary does not know of.
    #[test]
    fn ready_is_done_only_with_nothing_left_to_check() {
        let doc = night(&[0.8]);
        let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
        assert!(ready_done(Some(&ready), &[]));
        let outside = [ToCheck::Outside { track: 9, minute: 200 }];
        assert!(!ready_done(Some(&ready), &outside));
        assert!(!step_done(Step::Ready, &doc, Some(&ready), &outside));
        assert!(!ready_done(None, &[]));
    }

    #[test]
    fn open_notes_are_left_to_check_after_the_rest() {
        use stelly_core::sets::Note;
        let mut doc = night(&[0.2]);
        doc.notes = vec![
            Note { id: 1, minute: 40, text: Some("muddy".into()), done: false },
            Note { id: 2, minute: 10, text: None, done: true },
            Note { id: 3, minute: 5, text: None, done: false },
        ];
        assert_eq!(to_check(&doc, None), vec![
            ToCheck::Risky { from: 1, to: 2 },
            ToCheck::Note { id: 3, minute: 5, text: None },
            ToCheck::Note { id: 1, minute: 40, text: Some("muddy".into()) },
        ]);
        let ready = SetSummary { tracks: 2, slot: doc.slot.clone(), render: Some(1.0), ..SetSummary::default() };
        let calm = SetDoc { fine: vec![(1, 2)], ..doc.clone() };
        let left = to_check(&calm, Some(&ready));
        assert!(!step_done(Step::Check, &calm, Some(&ready), &left), "an open note keeps Check open");
        assert!(!ready_done(Some(&ready), &left));
        assert_eq!(landing(&calm, &left), Step::Check);
        let noted = SetDoc { notes: vec![], ..calm };
        assert!(step_done(Step::Check, &noted, Some(&ready), &to_check(&noted, Some(&ready))));
    }
}
