//! A set's page: its head, one line that says how it stands, the night, and
//! under it what is left to do, My tracks and Plan. The three are tabs, but
//! where there is room for two side by side: there *To do* and *My tracks*
//! are beside each other and *Plan* opens over the second.

use super::crate_panel::{my_tracks, MyTracks};
use super::layout::{Zoom, LOW_PLOT_H, PLOT_H};
use super::left::{ready_done, to_check, ToCheck};
use super::plan::{since_words, Plan};
use super::running::Running;
use super::timeline::{note_marks, Press, Timeline};
use super::todo::{use_off_feel, ToDo};
use super::place_sheet::{looked_now, shown_on_night, shut, x_of, Looked, PlaceSheet, LOOKED};
use super::undo::UNDO;
use super::{line_left, note_line_left, reveal, use_night, use_reveal, NightScroll, Prepping, ZoomPicker};
use crate::ui::icons;
use crate::ui::library::{scroll_to, Library, View};
use crate::ui::player::Player;
use crate::ui::rehearse::{self, At};
use crate::ui::sets::{slot_words, SetMenu, StartButton};
use dioxus::prelude::*;
use stelly_core::api::SetSummary;
use stelly_core::sets::SetDoc;

/// What shows under the night.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Todo,
    Mine,
    Plan,
}

/// The one open; none until the open set is in, see `lands_on`.
pub static TAB: GlobalSignal<Option<Tab>> = Signal::global(|| None);

/// Two columns of 360 px and what is between them.
const TWO_COLUMNS: f64 = 740.0;

/// Where opening set `doc` lands.
pub fn lands_on(doc: &SetDoc) -> Tab {
    if doc.tracks.is_empty() {
        Tab::Plan
    } else {
        Tab::Todo
    }
}

/// The one thing that matters most about set `doc`, with what is `left` to do
/// in it: "9 risky", "5 min short", "mixing 40%", "ready".
pub fn state_words(doc: &SetDoc, summary: Option<&SetSummary>, left: &[ToCheck]) -> String {
    if doc.tracks.is_empty() {
        return "no tracks yet".into();
    }
    let Some(summary) = summary else { return "checking…".into() };
    let count = |of: fn(&ToCheck) -> bool| left.iter().filter(|item| of(item)).count();
    if count(|item| matches!(item, ToCheck::CantRender { .. } | ToCheck::RenderFailed { .. })) > 0 {
        return "can't be mixed".into();
    }
    let cant_play = count(|item| matches!(item, ToCheck::CantPlay(_)));
    if cant_play > 0 {
        return format!("{cant_play} can't play");
    }
    if let Some(ToCheck::Length { short, minutes }) = left.iter().find(|item| matches!(item, ToCheck::Length { .. })) {
        return format!("{minutes} min {}", if *short { "short" } else { "over" });
    }
    let risky = count(|item| matches!(item, ToCheck::Risky { .. } | ToCheck::Silence { .. }));
    if risky > 0 {
        return format!("{risky} risky");
    }
    if !left.is_empty() {
        return format!("{} to do", left.len());
    }
    match summary.render {
        Some(done) if done < 1.0 => format!("mixing {:.0}%", (done.max(0.0) * 100.0).floor()),
        None => "not mixed yet".into(),
        _ if ready_done(Some(summary), left) => "ready".into(),
        _ => "no times yet".into(),
    }
}

fn tracks_words(doc: &SetDoc) -> Option<String> {
    match doc.tracks.len() {
        0 => None,
        1 => Some("1 track".into()),
        n => Some(format!("{n} tracks")),
    }
}

/// How close a phone, which has no room for the zooms, shows the night: about
/// twenty minutes around what is `looked` at, all of it once that is closed.
fn zoom_on(looked: Option<&Looked>) -> Zoom {
    if looked.is_some() { Zoom::Minutes(20) } else { Zoom::Night }
}

/// What a column shows, where there are two.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Todo,
    Mine,
    Plan,
    Place,
}

/// The two columns of a set, `empty` or not, with `tab` open, and a place when
/// `looked`: with no tracks there is nothing to do yet but plan.
fn sides(empty: bool, tab: Tab, looked: bool) -> [Side; 2] {
    let beside = match tab {
        _ if looked => Side::Place,
        Tab::Plan if !empty => Side::Plan,
        _ => Side::Mine,
    };
    [if empty { Side::Plan } else { Side::Todo }, beside]
}

/// Whether Plan is in view, and so the night's energy drawn by its handles.
fn planning(wide: bool, empty: bool, tab: Tab, looked: bool) -> bool {
    if wide { sides(empty, tab, looked).contains(&Side::Plan) } else { tab == Tab::Plan && !looked }
}

/// Whether the page goes back to its top: another tab, or a build begun.
fn to_the_top(was: (Tab, bool), now: (Tab, bool)) -> bool {
    was.0 != now.0 || (now.1 && !was.1)
}

#[component]
pub(super) fn SetPage(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    let player = use_context::<Player>();
    let mut width = use_signal(|| None::<f64>);
    let wide = width().is_some_and(|width| width >= TWO_COLUMNS);
    let narrow = width().is_some() && !wide;
    let night = use_night(&doc, if narrow { LOW_PLOT_H } else { PLOT_H });
    let zoom = night.zoom;
    let laid = &night.laid;
    let left = to_check(&doc, prepping.last_summary(&doc).as_ref());
    let mut was_at = use_signal(|| 0);
    let looked = LOOKED().and_then(|was| looked_now(&was, *was_at.peek(), &left, &doc));
    let at = left.iter().position(|item| matches!(&looked, Some(Looked::Place(place)) if place.same(item)));
    use_effect(use_reactive!(|looked, at| {
        if *LOOKED.peek() != looked {
            *LOOKED.write() = looked;
        }
        if let Some(at) = at {
            was_at.set(at);
        }
    }));
    let tab = TAB().unwrap_or_else(|| lands_on(&doc));
    let empty = doc.tracks.is_empty();
    let planning = planning(wide, empty, tab, looked.is_some());
    use_effect(use_reactive!(|narrow, looked, planning| {
        let mut zoom = zoom;
        if planning {
            zoom.set(Zoom::Night);
        }
        if !narrow {
            return;
        }
        zoom.set(zoom_on(looked.as_ref()));
        if looked.is_some() {
            reveal();
        }
    }));
    let (chosen, picked) = looked.as_ref().map_or((None, None), |looked| shown_on_night(looked, &doc, &night.starts));
    use_reveal(looked.as_ref().and_then(|looked| x_of(looked, &doc, laid, &night.starts)));
    let mut listed = use_signal(Vec::<ToCheck>::new);
    use_effect(use_reactive!(|left| {
        if line_left(&listed.peek(), &left) {
            note_line_left();
        }
        listed.set(left);
    }));
    let mut top = use_signal(|| 0.0);
    let building = prepping.building(doc.id).is_some();
    let cut_off = use_context::<crate::ui::Space>().offline.read().is_some();
    // Nothing is changed while it is built, nor with no server; what was worked
    // out on the set as it is waits for a fix or a move too.
    let still = building || cut_off;
    let busy = still || (prepping.fixing)().is_some_and(|under| under.id == doc.id) || (prepping.moving)();
    let (off, off_feel) = use_off_feel(&doc);
    let mut was = use_signal(|| (tab, building));
    use_effect(use_reactive!(|tab, building| {
        if to_the_top(*was.peek(), (tab, building)) {
            scroll_to(0.0);
        }
        was.set((tab, building));
    }));
    let mine = my_tracks(&doc, &night.starts).len();
    let rehearsed = player.rehearsal.read().as_ref().is_some_and(|rehearsal| rehearsal.set == Some(doc.id));
    let todo = rsx! {
        ToDo {
            doc: doc.clone(),
            left: left.clone(),
            starts: night.starts.clone(),
            titles: night.titles.clone(),
            off_feel,
            busy,
            cut_off,
            wide,
        }
    };
    let my_tracks = rsx! {
        fieldset { class: "prep-crate", disabled: still,
            MyTracks { doc: doc.clone(), starts: night.starts.clone(), titles: night.titles.clone(), off: still }
        }
    };
    let place = looked.map(|looked| {
        rsx! {
            PlaceSheet {
                doc: doc.clone(),
                left: left.clone(),
                looked,
                bars: laid.bars.clone(),
                starts: night.starts.clone(),
                titles: night.titles.clone(),
                briefs: night.briefs.clone(),
                off: busy,
                wide,
            }
        }
    });
    let plan = rsx! {
        fieldset { disabled: still,
            Plan { doc: doc.clone(), titles: night.titles.clone(), mine, off: still }
        }
    };
    rsx! {
        div {
            class: if narrow { "prep narrow" } else { "prep" },
            onresize: move |event| {
                if let Ok(size) = event.get_content_box_size() {
                    // Only when it goes over the line: a page draws a lot.
                    if size.width > 0.0 && width.peek().is_none_or(|was| (was >= TWO_COLUMNS) != (size.width >= TWO_COLUMNS)) {
                        width.set(Some(size.width));
                    }
                }
            },
            div {
                class: if building { "set-top building" } else { "set-top" },
                onresize: move |event| {
                    event.stop_propagation();
                    if let Ok(size) = event.get_border_box_size() {
                        top.set(size.height);
                    }
                },
                Head { doc: doc.clone(), summary: night.summary.clone(), left: left.clone(), wide, still }
                if let Some(said) = (prepping.said)() {
                    p { class: "section-status muted", role: "status", "{said}" }
                }
                NightScroll { width: night.width, fit: zoom() == Zoom::Night,
                    Timeline {
                        laid: laid.clone(),
                        names: night.names.clone(),
                        now_x: night.now_x,
                        chosen,
                        picked,
                        curve: doc.curve.clone(),
                        unplayable: night.unplayable.clone(),
                        off_vibe: off,
                        notes: note_marks(&doc.notes, laid),
                        rehearsed: Some(doc.id),
                        shaping: planning && !still,
                        moving: !still,
                        choosing: !planning,
                    }
                    if rehearsed && !planning {
                        Press {
                            laid: laid.clone(),
                            whole: true,
                            at: {
                                let doc = doc.clone();
                                move |second| rehearse::set(player, doc.clone(), At::Second(second), None)
                            },
                        }
                    }
                }
                Running { doc: doc.clone(), cut_off }
                if !wide {
                    div { class: "segmented set-tabs", role: "tablist",
                        for (each, name, count) in [(Tab::Todo, "To do", left.len()), (Tab::Mine, "My tracks", mine), (Tab::Plan, "Plan", 0)] {
                            button {
                                class: if tab == each { "active" } else { "" },
                                role: "tab",
                                "aria-selected": tab == each,
                                onclick: move |_| {
                                    shut();
                                    *TAB.write() = Some(each);
                                },
                                "{name}"
                                if count > 0 { span { class: "set-count", " {count}" } }
                                if each == Tab::Plan { PlanDot { doc: doc.clone() } }
                            }
                        }
                    }
                }
            }
            if (wide && !empty) || (rehearsed && !planning) {
                div { class: "set-under-night",
                    if wide { rehearse::OnStep { doc: doc.clone(), room: true } }
                    if rehearsed && !planning {
                        span { class: "muted", "Press anywhere on the night to hear it from there." }
                    }
                    if wide && !planning { ZoomPicker { zoom } }
                }
            }
            if wide {
                div { class: "set-cols",
                    for side in sides(empty, tab, place.is_some()) {
                        div { key: "{side:?}", class: if side == Side::Place { "place-beside" } else { "set-side" }, style: "--set-top: {top}px",
                            match side {
                                Side::Todo => rsx! { {todo.clone()} },
                                Side::Place => rsx! { {place.clone()} },
                                Side::Plan => rsx! {
                                    div { class: "set-part-head",
                                        h3 { "Plan" }
                                        if !empty {
                                            button { class: "icon-btn", "aria-label": "Close the plan", onclick: move |_| *TAB.write() = Some(Tab::Todo), {icons::close()} }
                                        }
                                    }
                                    {plan.clone()}
                                },
                                Side::Mine => rsx! {
                                    div { class: "set-part-head",
                                        h3 { "My tracks" if mine > 0 { span { class: "set-count", " {mine}" } } }
                                    }
                                    {my_tracks.clone()}
                                },
                            }
                        }
                    }
                }
            } else {
                match tab {
                    Tab::Todo => todo,
                    Tab::Mine => my_tracks,
                    Tab::Plan => plan,
                }
                {place}
            }
        }
    }
}

/// A dot on Plan, when it was changed since the night was built.
#[component]
fn PlanDot(doc: SetDoc) -> Element {
    rsx! {
        if let Some(since) = since_words(&doc) {
            span { class: "plan-dot", role: "img", "aria-label": "{since}", title: "{since}" }
        }
    }
}

/// Back, the name, ⋯, Undo and Start, and the line that says how it stands.
#[component]
fn Head(doc: SetDoc, summary: Option<SetSummary>, left: Vec<ToCheck>, wide: bool, still: bool) -> Element {
    let prepping = use_context::<Prepping>();
    let library = use_context::<Library>();
    let undoable = UNDO.read().get(&doc.id).is_some_and(|undo| !undo.is_empty());
    let ready = ready_done(summary.as_ref(), &left);
    let state = state_words(&doc, summary.as_ref(), &left);
    let slot = doc.slot.as_ref().map(|slot| slot_words(slot, None));
    let planning = TAB() == Some(Tab::Plan) && LOOKED().is_none();
    rsx! {
        header { class: if wide { "set-head wide" } else { "set-head" },
            button {
                class: "icon-btn",
                title: "back",
                onclick: move |_| if library.history.peek().is_empty() { library.go(View::Sets) } else { library.back() },
                {icons::back()}
            }
            h2 { class: "prep-name ellipsis", "{doc.name}" }
            SetMenu { key: "{doc.id}", id: doc.id, name: doc.name.clone(), empty: doc.tracks.is_empty(), rendered: summary.as_ref().is_some_and(|summary| summary.render.is_some_and(|done| done >= 1.0)) }
            p { class: "set-line ellipsis",
                if let Some(slot) = slot { span { class: "prep-slot", "{slot}" } " · " }
                if let Some(tracks) = tracks_words(&doc) { "{tracks} · " }
                span { class: if state == "ready" { "is-ready" } else { "" }, "{state}" }
            }
            if wide && !doc.tracks.is_empty() {
                button {
                    class: if planning { "on" } else { "" },
                    "aria-expanded": planning,
                    onclick: move |_| {
                        shut();
                        *TAB.write() = Some(if planning { Tab::Todo } else { Tab::Plan });
                    },
                    "Plan"
                    PlanDot { doc: doc.clone() }
                }
            }
            if wide || undoable {
                button { class: "set-undo", disabled: !undoable || still, onclick: move |_| prepping.undo(), "Undo" }
            }
            if doc.tracks.is_empty() {
                button { class: "live-btn", disabled: true, if wide { "Start this set" } else { "Start" } }
            } else {
                StartButton { id: doc.id, name: doc.name.clone(), primary: ready, short: !wide }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::layout;
    use super::super::tests::set;
    use super::*;
    use stelly_core::api::{MixPlan, MixWay, Unavailable, Unplayable};
    use stelly_core::sets::{fit, open_notes, outside_the_slot, risky_and_fine, without_a_place, CrateEntry, Music, Note, SetTrack, Slot};

    /// On a phone a place opened fills the width with the twenty minutes around
    /// it, and closed, the whole night fits again.
    #[test]
    fn a_place_opened_on_a_phone_is_seen_close() {
        let doc = night([0.9, 0.1]);
        let starts = super::super::starts(&doc);
        let wide = |looked: Option<&Looked>| layout(&doc, &starts, &|_| None, zoom_on(looked), 390.0, LOW_PLOT_H).width;
        let place = Looked::Place(ToCheck::Risky { from: 2, to: 3 });
        assert_eq!((wide(None), wide(Some(&place))), (390.0, 3.0 * 390.0));
    }

    /// A night of one hour that fits its slot, each track of twenty minutes
    /// mixed into the next as `scores` say.
    fn night(scores: [f64; 2]) -> SetDoc {
        let ways = [2, 3].into_iter().zip(scores).map(|(to, score)| MixWay { to, score, ratio: 1.0, out_at: (1200.0, 1200.0), ..MixWay::default() }).collect();
        SetDoc {
            tracks: (1..=3).map(|id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
            lengths: vec![Some(1200.0); 3],
            plan: MixPlan { tracks: vec![1, 2, 3], ways, ..MixPlan::default() },
            slot: Some(Slot { end: 0, ..set().slot.unwrap() }),
            ..set()
        }
    }

    /// Its summary as the server works it out, mixed as far as `render`.
    fn summary(doc: &SetDoc, render: Option<f32>) -> SetSummary {
        let [risky, accepted] = risky_and_fine(doc);
        SetSummary {
            id: doc.id,
            slot: doc.slot.clone(),
            tracks: doc.tracks.len(),
            seconds: 3600.0,
            risky: risky.len(),
            accepted: accepted.len(),
            render,
            short_by: fit(doc).short_by,
            over_by: fit(doc).over_by,
            outside: outside_the_slot(doc).len(),
            no_place: without_a_place(doc).len(),
            open_notes: open_notes(doc).len(),
            ..SetSummary::default()
        }
    }

    /// With no tracks a computer has Plan where To do goes, My tracks beside it.
    #[test]
    fn an_empty_set_is_planned_beside_my_tracks() {
        for tab in [Tab::Todo, Tab::Mine, Tab::Plan] {
            assert_eq!(sides(true, tab, false), [Side::Plan, Side::Mine]);
        }
        assert_eq!(sides(false, Tab::Todo, false), [Side::Todo, Side::Mine]);
        assert_eq!(sides(false, Tab::Plan, false), [Side::Todo, Side::Plan]);
        assert_eq!(sides(false, Tab::Plan, true), [Side::Todo, Side::Place]);
    }

    #[test]
    fn the_night_has_handles_only_while_plan_is_in_view() {
        for wide in [true, false] {
            assert!(planning(wide, false, Tab::Plan, false));
            assert!(!planning(wide, false, Tab::Plan, true), "a place is open over it");
            assert!(!planning(wide, false, Tab::Todo, false) && !planning(wide, false, Tab::Mine, false));
        }
        assert!(planning(true, true, Tab::Todo, false) && !planning(false, true, Tab::Todo, false));
    }

    #[test]
    fn the_page_goes_to_its_top_for_another_tab_or_a_build() {
        assert!(to_the_top((Tab::Plan, true), (Tab::Todo, false)));
        assert!(to_the_top((Tab::Plan, false), (Tab::Plan, true)));
        assert!(!to_the_top((Tab::Plan, true), (Tab::Plan, false)) && !to_the_top((Tab::Mine, true), (Tab::Mine, true)));
    }

    #[test]
    fn a_set_opens_on_its_plan_until_it_has_tracks() {
        assert_eq!(lands_on(&set()), Tab::Plan);
        assert_eq!(lands_on(&night([0.8, 0.8])), Tab::Todo);
    }

    #[test]
    fn the_line_says_what_matters_most() {
        let said = |doc: &SetDoc, summary: Option<&SetSummary>| state_words(doc, summary, &to_check(doc, summary));
        let good = night([0.8, 0.8]);
        let whole = summary(&good, Some(1.0));
        assert_eq!(said(&set(), None), "no tracks yet");
        assert_eq!(said(&good, None), "checking…");
        assert_eq!(said(&good, Some(&whole)), "ready");
        assert_eq!(said(&good, Some(&SetSummary { render: Some(0.405), ..whole.clone() })), "mixing 40%");
        assert_eq!(said(&good, Some(&SetSummary { render: None, ..whole.clone() })), "not mixed yet");
        let risky = night([0.1, 0.1]);
        let mixing = summary(&risky, Some(0.4));
        assert_eq!(said(&risky, Some(&mixing)), "2 risky");
        let short = SetSummary { short_by: Some(5), ..mixing };
        assert_eq!(said(&risky, Some(&short)), "5 min short");
        assert_eq!(said(&risky, Some(&SetSummary { short_by: None, over_by: Some(9), ..short.clone() })), "9 min over");
        let gone = SetSummary { unplayables: vec![Unplayable { track: 2, why: Unavailable::Gone }], ..short };
        assert_eq!(said(&risky, Some(&gone)), "1 can't play");
        assert_eq!(said(&risky, Some(&SetSummary { render_failed: Some("the disk is full".into()), ..gone })), "can't be mixed");
        let noted = SetDoc { notes: vec![Note { id: 1, minute: 5, ..Note::default() }], ..good.clone() };
        assert_eq!(said(&noted, Some(&summary(&noted, Some(1.0)))), "1 to do");
        let timeless = SetDoc { slot: None, ..good };
        assert_eq!(said(&timeless, Some(&summary(&timeless, Some(1.0)))), "no times yet");
    }

    /// "Ready" is the same thing in the count of To do, on Start, on the line
    /// and in the list of sets.
    #[test]
    fn everything_that_says_ready_says_it_together() {
        let good = night([0.8, 0.8]);
        // Cut into 2, with a minute of silence there.
        let mut silent = SetDoc { music: vec![Music { track: 1, starts: 0.0, ends: 1140.0, whole: true }], ..good.clone() };
        silent.plan.ways.remove(0);
        let docs = [
            good.clone(),
            night([0.1, 0.8]),
            SetDoc { fine: vec![(1, 2)], ..night([0.1, 0.8]) },
            silent.clone(),
            SetDoc { fine: vec![(1, 2)], ..silent },
            SetDoc { notes: vec![Note { id: 1, minute: 5, ..Note::default() }], ..good.clone() },
            SetDoc { crate_tracks: vec![CrateEntry { track: 2, anchor: Some(900) }], ..good.clone() },
            SetDoc { crate_tracks: vec![CrateEntry { track: 9, anchor: None }], doesnt_fit: vec![9], ..good.clone() },
            SetDoc { slot: None, ..good.clone() },
            SetDoc { slot: set().slot, ..good.clone() },
            SetDoc { slot: Some(Slot { end: 23 * 60 + 15, ..set().slot.unwrap() }), ..good },
        ];
        let mut ready_ones = 0;
        for doc in docs {
            for render in [None, Some(0.0), Some(0.4), Some(1.0)] {
                for failed in [None, Some("the disk is full".to_string())] {
                    let summary = SetSummary { render_failed: failed, ..summary(&doc, render) };
                    let left = to_check(&doc, Some(&summary));
                    let ready = ready_done(Some(&summary), &left);
                    ready_ones += usize::from(ready);
                    assert!(!ready || left.is_empty());
                    assert_eq!(ready, state_words(&doc, Some(&summary), &left) == "ready", "{summary:?}");
                    assert_eq!(ready, crate::ui::sets::line_words(&summary, None) == "ready", "{summary:?}");
                }
            }
        }
        assert_eq!(ready_ones, 2, "the good one and the one called fine");
    }

    #[test]
    fn a_set_short_of_its_slot_is_not_ready() {
        let doc = SetDoc { slot: set().slot, ..night([0.8, 0.8]) };
        let summary = summary(&doc, Some(1.0));
        let left = to_check(&doc, Some(&summary));
        assert_eq!(left, [ToCheck::Length { short: true, minutes: 120 }]);
        assert!(!ready_done(Some(&summary), &left));
    }
}
