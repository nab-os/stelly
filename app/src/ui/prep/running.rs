//! What is going on with a set, said in one bar over what is under its night:
//! a build, what the last one changed or why it failed, or no server.

use super::{Prepping, RELOAD};
use crate::ui::generate::UNREACHED;
use dioxus::prelude::*;
use std::collections::HashSet;
use stelly_core::sets::SetDoc;

/// What a build did to the set's rows: how many it kept, how many it
/// picked new, and how many it took out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub kept: usize,
    pub picked: usize,
    pub dropped: usize,
}

/// What changed from `before` a build to `after` it, by the tracks in each.
pub fn what_changed(before: &SetDoc, after: &SetDoc) -> Changed {
    let was: HashSet<i64> = before.tracks.iter().map(|row| row.id).collect();
    let is: HashSet<i64> = after.tracks.iter().map(|row| row.id).collect();
    let kept = after.tracks.iter().filter(|row| was.contains(&row.id)).count();
    Changed {
        kept,
        picked: after.tracks.len() - kept,
        dropped: before.tracks.iter().filter(|row| !is.contains(&row.id)).count(),
    }
}

/// What changed in words, "2 kept, 3 new, 2 taken out", leaving out
/// what is none; "nothing changed" when all are.
pub fn changed_words(changed: &Changed) -> String {
    let parts: Vec<String> = [(changed.kept, "kept"), (changed.picked, "new"), (changed.dropped, "taken out")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, words)| format!("{count} {words}"))
        .collect();
    if parts.is_empty() {
        "nothing changed".into()
    } else {
        parts.join(", ")
    }
}

/// The last build that ended with the night built: the set, its revision
/// once built, and what the build changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub id: i64,
    pub revision: u64,
    pub changed: Changed,
}

/// The last build that failed: the set, its revision then, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct Broke {
    pub id: i64,
    pub revision: u64,
    pub why: String,
}

/// The one thing going on with a set.
#[derive(Clone, Debug, PartialEq)]
pub enum Runs {
    Building(f32),
    /// Asked for while the server gets ready.
    WaitingForServer,
    Built(Changed),
    Failed(String),
    /// Whether a copy of the set is kept here.
    Offline { copy: bool },
}

/// What is said of a set being built as far as `building`, whose last build
/// `failed` or changed what `built` says, with no server when `offline`, which
/// holds whether there is a copy here.
pub fn runs(offline: Option<bool>, building: Option<f32>, starting: bool, failed: Option<String>, built: Option<Changed>) -> Option<Runs> {
    match (offline, building) {
        (Some(copy), _) => Some(Runs::Offline { copy }),
        (_, Some(done)) if done <= 0.0 && starting => Some(Runs::WaitingForServer),
        (_, Some(done)) => Some(Runs::Building(done)),
        _ => failed.map(Runs::Failed).or(built.map(Runs::Built)),
    }
}

/// The button beside what is said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Cancel,
    Undo,
    TryAgain,
    None,
}

pub fn runs_words(runs: &Runs) -> (String, Act) {
    match runs {
        Runs::Building(done) => (format!("Building, {:.0}%", (done * 100.0).floor()), Act::Cancel),
        Runs::WaitingForServer => ("The server is starting: the build runs after".into(), Act::Cancel),
        Runs::Built(changed) => (changed_words(changed), Act::Undo),
        Runs::Failed(why) => (why.clone(), Act::TryAgain),
        Runs::Offline { copy: true } => ("Couldn't reach the server. The copy kept here still plays.".into(), Act::None),
        Runs::Offline { copy: false } => (UNREACHED.into(), Act::TryAgain),
    }
}

/// Cancels the build that runs.
#[component]
fn CancelBuild() -> Element {
    let prepping = use_context::<Prepping>();
    // Asked for from far down Plan, it would be out of sight on a phone.
    use_effect(|| {
        document::eval("document.querySelector('.build-bar')?.scrollIntoView({ block: 'nearest' });");
    });
    rsx! {
        button { onclick: move |_| prepping.stop_draft(), "Cancel" }
    }
}

/// The bar that says it, see `runs`.
#[component]
pub(super) fn Running(doc: SetDoc, cut_off: bool) -> Element {
    let prepping = use_context::<Prepping>();
    let starting = use_context::<crate::ui::pipeline::Pipeline>().status.read().starting.is_some();
    let on = (doc.id, doc.revision);
    // Said while the set is as the build left it.
    let built = (prepping.built)().filter(|built| (built.id, built.revision) == on).map(|built| built.changed);
    let broke = (prepping.broke)().filter(|broke| (broke.id, broke.revision) == on).map(|broke| broke.why);
    let offline = cut_off.then(|| crate::offline::of(doc.id).is_some());
    let Some(runs) = runs(offline, prepping.building(doc.id), starting, broke, built) else { return rsx! {} };
    let (words, act) = runs_words(&runs);
    rsx! {
        div { class: "build-bar", role: "status",
            span { "{words}" }
            match act {
                Act::Cancel => rsx! { CancelBuild {} },
                Act::Undo => rsx! { button { onclick: move |_| prepping.undo(), "Undo" } },
                Act::TryAgain if cut_off => rsx! { button { onclick: move |_| *RELOAD.write() += 1, "Try again" } },
                Act::TryAgain => rsx! { button { onclick: move |_| prepping.draft(), "Try again" } },
                Act::None => rsx! {},
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::sets::{SetDoc, SetTrack};

    fn rows(ids: &[i64]) -> Vec<SetTrack> {
        ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect()
    }

    /// Rebuild may be pressed far down the page: how far the build is and its
    /// Cancel are brought into view.
    #[test]
    fn a_build_that_starts_is_brought_into_view() {
        use dioxus::document::{Document, Eval, NoOpDocument};
        use std::{cell::RefCell, rc::Rc};
        #[derive(Clone, Default)]
        struct Told(Rc<RefCell<Vec<String>>>);
        impl Document for Told {
            fn eval(&self, js: String) -> Eval {
                self.0.borrow_mut().push(js);
                NoOpDocument.eval(String::new())
            }
        }
        fn app() -> Element {
            use_context_provider(Prepping::of_app);
            rsx! { CancelBuild {} }
        }
        let told = Told::default();
        let mut dom = VirtualDom::new(app);
        dom.provide_root_context(Rc::new(told.clone()) as Rc<dyn Document>);
        dom.rebuild_in_place();
        dom.process_events();
        assert!(told.0.borrow().iter().any(|js| js.contains(".build-bar") && js.contains("scrollIntoView")));
    }

    /// What the spec's table of states says under the night.
    #[test]
    fn one_thing_is_said_of_what_goes_on() {
        let changed = Changed { kept: 101, picked: 14, dropped: 9 };
        let said = |offline, building, starting, failed: Option<&str>, built| runs(offline, building, starting, failed.map(String::from), built).map(|runs| runs_words(&runs));
        let is = |words: &str, act| Some((words.to_string(), act));
        assert_eq!(said(None, None, false, None, None), None);
        assert_eq!(said(None, Some(0.4), false, None, Some(changed)), is("Building, 40%", Act::Cancel));
        assert_eq!(said(None, Some(0.0), true, None, None), is("The server is starting: the build runs after", Act::Cancel));
        assert_eq!(said(None, None, true, None, Some(changed)), is("101 kept, 14 new, 9 taken out", Act::Undo));
        assert_eq!(said(None, None, false, Some("The build failed: the disk is full"), None), is("The build failed: the disk is full", Act::TryAgain));
        assert_eq!(said(Some(true), Some(0.4), false, None, None), is("Couldn't reach the server. The copy kept here still plays.", Act::None));
        assert_eq!(said(Some(false), None, false, None, None), is(UNREACHED, Act::TryAgain));
    }

    #[test]
    fn what_a_build_changed_is_counted() {
        let before = SetDoc { tracks: rows(&[1, 2, 3, 4]), ..super::super::tests::set() };
        let after = SetDoc { tracks: rows(&[1, 5, 3, 6, 7]), ..super::super::tests::set() };
        let changed = what_changed(&before, &after);
        assert_eq!(changed, Changed { kept: 2, picked: 3, dropped: 2 });
        assert_eq!(changed_words(&changed), "2 kept, 3 new, 2 taken out");
        assert_eq!(changed_words(&what_changed(&super::super::tests::set(), &after)), "5 new");
        assert_eq!(changed_words(&what_changed(&after, &after)), "5 kept");
        assert_eq!(changed_words(&Changed::default()), "nothing changed");
    }
}
