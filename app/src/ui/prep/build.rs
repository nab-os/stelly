//! What is going on with a set's night, see `BuildBar`, and what a build kept,
//! picked and took out.

use super::Prepping;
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

/// Cancels the build that runs.
#[component]
fn CancelBuild() -> Element {
    let prepping = use_context::<Prepping>();
    // Asked for from far down another step, it would be out of sight on a phone.
    use_effect(|| {
        document::eval("document.querySelector('.build-bar')?.scrollIntoView({ block: 'nearest' });");
    });
    rsx! {
        button { onclick: move |_| prepping.stop_draft(), "Cancel" }
    }
}

/// How far a build is, and what the last one changed.
#[component]
pub(super) fn BuildBar(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    let drafting = prepping.building(doc.id);
    // What the last build changed, while the set is as it left it.
    let built = (prepping.built)().filter(|built| built.id == doc.id && built.revision == doc.revision);
    // What the server is still getting ready, its mix library on a start:
    // a build asked for meanwhile waits for it, and says so.
    let starting = use_context::<crate::ui::pipeline::Pipeline>().status.read().starting.is_some();
    rsx! {
        if let Some(done) = drafting {
            div { class: "build-bar", role: "status",
                span { if done <= 0.0 && starting { "The server is starting: the build runs after" } else { "Building, {done * 100.0:.0}%" } }
                CancelBuild {}
            }
        }
        if let Some(built) = built {
            div { class: "build-changed",
                span { "{changed_words(&built.changed)}" }
                button { disabled: drafting.is_some(), onclick: move |_| prepping.undo(), "Undo" }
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
