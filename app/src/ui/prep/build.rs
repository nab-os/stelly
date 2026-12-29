//! Build, the second step of a set: one button builds the night from the
//! person's tracks and the space, following the curve, or rebuilds it,
//! saying when the curve or vibe was changed since the last build. Once a build is
//! done, what it kept, picked and took out, with undo. The night is shown
//! under it with My tracks beside it, to drag onto it; a block dragged to
//! a new time is asked to play there, and the night is built again around
//! it. A click on a block or a transition opens it in Check.

use super::crate_panel::MyTracks;
use super::layout::Zoom;
use super::timeline::{note_marks, Press, Timeline};
use super::{draftable, use_night, NightScroll, PrepHead, Prepping, ZoomPicker};
use crate::ui::player::Player;
use crate::ui::rehearse::{self, At};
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

/// What changed in words, "2 kept · 3 new picks · 2 taken out", leaving out
/// what is none; "nothing changed" when all are.
pub fn changed_words(changed: &Changed) -> String {
    let parts: Vec<String> = [(changed.kept, "kept"), (changed.picked, "new picks"), (changed.dropped, "taken out")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, words)| format!("{count} {words}"))
        .collect();
    if parts.is_empty() {
        "nothing changed".into()
    } else {
        parts.join(" · ")
    }
}

/// The build button's name: the night built the first time, or again.
pub fn build_label(doc: &SetDoc) -> &'static str {
    if doc.tracks.is_empty() {
        "Build the night"
    } else {
        "Rebuild"
    }
}

/// Whether the curve was changed since the last build; never, for a set
/// not built yet.
pub fn curve_changed(doc: &SetDoc) -> bool {
    doc.built_curve.is_some() && doc.built_curve != doc.curve
}

/// Whether the vibe was changed since the last build; never, for a set
/// not built yet, nor for one built from My tracks only, which no vibe
/// leans.
pub fn vibe_changed(doc: &SetDoc) -> bool {
    !doc.crate_only && doc.built_curve.is_some() && doc.built_vibe != doc.vibe
}

/// Whether the styles asked for were changed since the last build, as
/// `vibe_changed`.
pub fn styles_changed(doc: &SetDoc) -> bool {
    !doc.crate_only && doc.built_curve.is_some() && doc.built_styles != doc.styles
}

/// What was changed since the last build, in words, if anything.
pub fn since_words(doc: &SetDoc) -> Option<String> {
    let changed: Vec<&str> =
        [(curve_changed(doc), "curve"), (styles_changed(doc), "style"), (vibe_changed(doc), "vibe")].into_iter().filter(|(changed, _)| *changed).map(|(_, what)| what).collect();
    let (last, before) = changed.split_last()?;
    let what = if before.is_empty() { last.to_string() } else { format!("{} and {last}", before.join(", ")) };
    Some(format!("{what} changed since the last build"))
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

/// Build: the build button, what the last build changed, and the night
/// with My tracks beside it.
#[component]
pub(super) fn BuildStep(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    let night = use_night(&doc, false);
    let zoom = night.zoom;
    let drafting = prepping.building(doc.id);
    let can_build = draftable(&doc);
    // What the last build changed, while the set is as it left it.
    let built = (prepping.built)().filter(|built| built.id == doc.id && built.revision == doc.revision);
    let player = use_context::<Player>();
    // What the server is still getting ready, its mix library on a start:
    // a build asked for meanwhile waits for it, and says so.
    let starting = use_context::<crate::ui::pipeline::Pipeline>().status.read().starting.clone();
    rsx! {
        div { class: "prep",
            PrepHead {
                doc: doc.clone(),
                end: rsx! {
                    ZoomPicker { zoom, zoom_chosen: night.zoom_chosen }
                },
            }
            rehearse::OnStep { doc: doc.clone() }
            div { class: "prep-body",
                div { class: "prep-main",
                    div { class: "build-bar",
                        button {
                            class: "chip primary build-button",
                            disabled: !can_build || drafting.is_some(),
                            onclick: move |_| prepping.draft(),
                            match drafting {
                                Some(done) if done <= 0.0 && starting.is_some() => "waiting for the server…".to_string(),
                                Some(done) => format!("building {}%", (done * 100.0).round() as u32),
                                None if !can_build => "give it a slot in Brief, then build".to_string(),
                                None => build_label(&doc).to_string(),
                            }
                        }
                        if drafting.is_some() {
                            CancelBuild {}
                        }
                        if !can_build {
                            span { class: "muted", "Give the set a slot in Brief to build it." }
                        } else if let Some(starting) = starting.as_ref() {
                            span { class: "build-waiting", role: "status",
                                span { class: "activity-dot" }
                                "The server is still starting ({starting}). A build pressed now waits for it, then runs."
                            }
                        } else if let Some(since) = since_words(&doc) {
                            span { class: "muted build-hint", "{since}" }
                        }
                    }
                    if let Some(built) = built {
                        div { class: "build-changed",
                            span { "{changed_words(&built.changed)}" }
                            button {
                                disabled: drafting.is_some(),
                                onclick: move |_| prepping.undo(),
                                "Undo"
                            }
                        }
                    }
                    NightScroll { width: night.width, fit: zoom() == Zoom::Night,
                        Timeline {
                            laid: night.laid.clone(),
                            names: night.names.clone(),
                            now_x: night.now_x,
                            chosen: None,
                            picked: None,
                            curve: doc.curve.clone(),
                            unplayable: night.unplayable.clone(),
                            notes: note_marks(&doc.notes, &night.laid),
                            rehearsed: Some(doc.id),
                            shaping: false,
                            checking: true,
                        }
                        if *player.rehearses.read() {
                            Press {
                                laid: night.laid.clone(),
                                at: {
                                    let doc = doc.clone();
                                    move |second| rehearse::set(player, doc.clone(), At::Second(second), None)
                                },
                            }
                        }
                    }
                }
                aside { class: "prep-crate",
                    MyTracks { doc: doc.clone(), starts: night.starts.clone(), titles: night.titles.clone() }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stelly_core::sets::{Curve, SetDoc, SetTrack, Shape, Vibe};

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
        assert_eq!(changed_words(&changed), "2 kept · 3 new picks · 2 taken out");
        assert_eq!(changed_words(&what_changed(&super::super::tests::set(), &after)), "5 new picks");
        assert_eq!(changed_words(&what_changed(&after, &after)), "5 kept");
        assert_eq!(changed_words(&Changed::default()), "nothing changed");
    }

    #[test]
    fn rebuild_says_when_the_vibe_changed_since() {
        let mut doc = SetDoc { tracks: rows(&[1, 2]), ..super::super::tests::set() };
        doc.vibe = Some(Vibe { words: vec!["deep".into()], strength: 0.5 });
        assert_eq!(since_words(&doc), None, "never built");
        doc.built_curve = doc.curve.clone();
        assert_eq!(since_words(&doc).as_deref(), Some("vibe changed since the last build"));
        doc.built_vibe = doc.vibe.clone();
        assert_eq!(since_words(&doc), None);
        doc.vibe = Some(Vibe { strength: 1.0, ..doc.vibe.clone().unwrap() });
        assert!(vibe_changed(&doc));
        doc.built_curve = Some(Curve::preset(Shape::Steady));
        assert_eq!(since_words(&doc).as_deref(), Some("curve and vibe changed since the last build"));
        let styled = SetDoc { styles: Some(vec![stelly_core::styles::Style::Techno]), ..doc.clone() };
        assert_eq!(since_words(&styled).as_deref(), Some("curve, style and vibe changed since the last build"));
        doc.vibe = doc.built_vibe.clone();
        assert_eq!(since_words(&doc).as_deref(), Some("curve changed since the last build"));
        let crate_only = SetDoc { crate_only: true, built_curve: doc.curve.clone(), vibe: Some(Vibe::default()), ..doc.clone() };
        assert_eq!(since_words(&crate_only), None, "no vibe leans My tracks only");
        let before_vibes = SetDoc { built_curve: doc.curve.clone(), vibe: None, built_vibe: None, ..doc };
        assert_eq!(since_words(&before_vibes), None, "built before sets had vibes");
    }

    #[test]
    fn rebuild_says_when_the_curve_changed_since() {
        let mut doc = super::super::tests::set();
        assert_eq!(build_label(&doc), "Build the night");
        doc.tracks = rows(&[1, 2]);
        assert_eq!(build_label(&doc), "Rebuild");
        assert!(!curve_changed(&doc), "never built: nothing to compare");
        doc.built_curve = doc.curve.clone();
        assert!(!curve_changed(&doc));
        doc.built_curve = Some(Curve::preset(Shape::Steady));
        assert!(curve_changed(&doc));
    }
}
