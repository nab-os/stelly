//! Brief, the first step of a set: its slot, its energy and My tracks.
//!
//! The slot shows in fields to change; a change that would leave tracks
//! the person set at a time outside it says which before it is made, and
//! is made anyway if asked, the tracks staying where they are asked for
//! and Check listing them. A set with no slot, a former mix, is given one.
//! The energy is a preset or the curve drawn on the night; changing it only
//! saves it, and Build rebuilds the night to follow it.

use super::crate_panel::MyTracks;
use super::editor::at_words;
use super::layout::{clock, shape_of};
use super::timeline::Timeline;
use super::{shape_words, slot_edits, use_night, NightScroll, PrepHead, Prepping, SHAPES};
use crate::api::TrackMeta;
use crate::ui::sets::{slot_from_form, DayField, SlotForm};
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::sets::{outside_the_slot, Curve, SetDoc, SetEdit, Shape, Slot};

/// A slot as its form's fields show it: its day or "", its start and its
/// end as "HH:MM".
pub fn slot_fields(slot: &Slot) -> (String, String, String) {
    (slot.date.clone().unwrap_or_default(), clock(u32::from(slot.start)), clock(u32::from(slot.end)))
}

/// What giving set `doc` the slot `slot` would say of the person's tracks
/// set at a time it no longer holds, by minute, each named by its `titles`;
/// `None` when it leaves none outside.
pub fn slot_warning(doc: &SetDoc, slot: &Slot, titles: &HashMap<i64, TrackMeta>) -> Option<String> {
    let given = SetDoc { slot: Some(slot.clone()), ..doc.clone() };
    let outside = outside_the_slot(&given);
    let named: Vec<String> = outside
        .iter()
        .map(|&(track, minute)| {
            let name = titles.get(&track).map_or_else(|| format!("track {track}"), |meta| format!("«{}»", meta.title));
            format!("{name} at {}", at_words(&given, minute))
        })
        .collect();
    match named.len() {
        0 => None,
        1 => Some(format!("1 of your tracks falls outside it: {} — it stays, and Check lists it", named[0])),
        n => Some(format!("{n} of your tracks fall outside it: {} — they stay, and Check lists them", named.join(", "))),
    }
}

/// The edit an energy preset sends: the set's curve, only saved.
pub fn preset_edit(shape: Shape) -> SetEdit {
    SetEdit::Curve { curve: Some(Curve::preset(shape)) }
}

/// What Brief says of changing the energy.
const ENERGY_HINT: &str = "Changing the energy only saves it: Rebuild in Build to follow it.";

/// Brief: the set's slot, its energy over the night, and My tracks.
#[component]
pub(super) fn BriefStep(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    // Brief keeps the whole night in view, to shape it.
    let night = use_night(&doc, true);
    let shape = doc.curve.as_ref().and_then(shape_of);
    let mut giving = use_signal(|| false);
    rsx! {
        div { class: "prep",
            PrepHead { doc: doc.clone() }
            div { class: "brief",
                div { class: "brief-main",
                    section { class: "brief-part",
                        h4 { class: "muted", "Slot" }
                        if let Some(slot) = doc.slot.clone() {
                            SlotChange { key: "{slot.date:?}-{slot.start}-{slot.end}", slot, doc: doc.clone(), titles: night.titles.clone() }
                        } else if giving() {
                            SlotForm {
                                chosen: move |(slot, shape): (Slot, Shape)| {
                                    giving.set(false);
                                    prepping.edits(slot_edits(slot, shape));
                                },
                                close: move |_| giving.set(false),
                            }
                        } else {
                            p { class: "muted", "No slot yet: give it one to build the set." }
                            button { class: "chip", onclick: move |_| giving.set(true), "Give it a slot" }
                        }
                    }
                    section { class: "brief-part",
                        h4 { class: "muted", "Energy" }
                        if doc.slot.is_some() {
                            div { class: "brief-shapes",
                                for each in SHAPES {
                                    button {
                                        class: if shape == Some(each) { "chip active" } else { "chip" },
                                        aria_pressed: shape == Some(each),
                                        onclick: move |_| {
                                            if shape != Some(each) {
                                                prepping.edit(preset_edit(each));
                                            }
                                        },
                                        "{shape_words(each)}"
                                    }
                                }
                            }
                            if shape.is_none() && doc.curve.is_some() {
                                p { class: "muted", "Drawn by hand: drag the handles on the night, or pick a preset." }
                            }
                        }
                        NightScroll { width: night.width, fit: true,
                            Timeline {
                                laid: night.laid.clone(),
                                names: night.names.clone(),
                                now_x: None,
                                chosen: None,
                                picked: None,
                                curve: doc.curve.clone(),
                                unplayable: night.unplayable.clone(),
                                shaping: true,
                                moving: false,
                                choosing: false,
                            }
                        }
                        p { class: "muted brief-hint", "{ENERGY_HINT}" }
                    }
                }
                aside { class: "prep-crate brief-mine",
                    MyTracks { doc: doc.clone(), starts: night.starts.clone(), titles: night.titles.clone() }
                }
            }
        }
    }
}

/// The slot of a set that has one, in fields to change: *Change slot*
/// says first which of the person's tracks it would leave outside, then
/// changes it anyway or not.
#[component]
fn SlotChange(slot: Slot, doc: SetDoc, titles: HashMap<i64, TrackMeta>) -> Element {
    let prepping = use_context::<Prepping>();
    let (day, from, to) = slot_fields(&slot);
    let mut date = use_signal(|| day);
    let mut start = use_signal(|| from);
    let mut end = use_signal(|| to);
    let mut failed = use_signal(|| None::<&'static str>);
    // The slot asked for, with what it would leave outside, until it is
    // changed anyway or not.
    let mut asking = use_signal(|| None::<(Slot, String)>);
    // A field changed while it is asked is a slot the ask did not warn of:
    // the ask is dropped, so *change anyway* never sends a slot the fields
    // don't show.
    use_effect(move || {
        let _ = (date(), start(), end());
        asking.set(None);
    });
    let current = slot.clone();
    let change = move |_| match slot_from_form(&date.peek(), &start.peek(), &end.peek()) {
        // The same slot, its offset read again on this device or not.
        Ok(asked) if (&asked.date, asked.start, asked.end) == (&current.date, current.start, current.end) => failed.set(None),
        Ok(asked) => {
            failed.set(None);
            match slot_warning(&doc, &asked, &titles) {
                Some(warning) => asking.set(Some((asked, warning))),
                None => prepping.edit(SetEdit::Slot { slot: Some(asked) }),
            }
        }
        Err(why) => failed.set(Some(why)),
    };
    let reset = slot_fields(&slot);
    rsx! {
        div { class: "new-set brief-slot",
            DayField { date }
            label { class: "muted", "start" input { r#type: "time", value: "{start}", oninput: move |event| start.set(event.value()) } }
            label { class: "muted", "end" input { r#type: "time", value: "{end}", oninput: move |event| end.set(event.value()) } }
            if asking.read().is_none() {
                button { class: "chip", onclick: change, "Change slot" }
            }
            if let Some(message) = failed() {
                span { class: "error", "{message}" }
            }
        }
        if let Some((asked, warning)) = asking() {
            div { class: "brief-warning",
                p { "{warning}" }
                button {
                    class: "chip active",
                    onclick: move |_| {
                        asking.set(None);
                        prepping.edit(SetEdit::Slot { slot: Some(asked.clone()) });
                    },
                    "change anyway"
                }
                button {
                    class: "chip",
                    onclick: move |_| {
                        let (day, from, to) = reset.clone();
                        date.set(day);
                        start.set(from);
                        end.set(to);
                        asking.set(None);
                    },
                    "never mind"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::undo::{edit_with_undo, PrepUndo};
    use super::*;
    use stelly_core::sets::CrateEntry;

    #[test]
    fn shortening_the_slot_warns_about_tracks_set_at_a_time_outside() {
        let mut doc = super::super::tests::set(); // 23:00–02:00 on 2026-12-19
        doc.crate_tracks = vec![CrateEntry { track: 7, anchor: Some(150) }, CrateEntry { track: 8, anchor: Some(30) }];
        let shorter = Slot { end: 0, ..doc.slot.clone().unwrap() };
        let titles = HashMap::from([(7, TrackMeta { track_id: 7, title: "Late One".into(), ..TrackMeta::default() })]);
        assert_eq!(
            slot_warning(&doc, &shorter, &titles).as_deref(),
            Some("1 of your tracks falls outside it: «Late One» at 01:30 — it stays, and Check lists it")
        );
        doc.crate_tracks.push(CrateEntry { track: 9, anchor: Some(100) });
        assert_eq!(
            slot_warning(&doc, &shorter, &titles).as_deref(),
            Some("2 of your tracks fall outside it: track 9 at 00:40, «Late One» at 01:30 — they stay, and Check lists them")
        );
        assert_eq!(slot_warning(&doc, doc.slot.as_ref().unwrap(), &titles), None);
        assert_eq!(slot_fields(&shorter), ("2026-12-19".to_string(), "23:00".to_string(), "00:00".to_string()));
    }

    #[tokio::test]
    async fn an_energy_preset_only_saves_the_curve() {
        assert_eq!(preset_edit(Shape::Closing), SetEdit::Curve { curve: Some(Curve::preset(Shape::Closing)) });
        let store = super::super::tests::Fake::new(super::super::tests::set());
        let (doc, said) = edit_with_undo(&store, &mut PrepUndo::default(), &super::super::tests::set(), vec![preset_edit(Shape::Closing)]).await;
        assert_eq!((doc.curve, said), (Some(Curve::preset(Shape::Closing)), None));
        assert_eq!(*store.asked.borrow(), ["edit at 5"], "no build");
    }
}
