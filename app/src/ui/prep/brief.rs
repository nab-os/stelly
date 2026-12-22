//! Brief, the first step of a set: its slot, its energy and My tracks.
//!
//! The slot shows in fields to change; a change that would leave tracks
//! the person set at a time outside it says which before it is made, and
//! is made anyway if asked, the tracks staying where they are asked for
//! and Check listing them. A set with no slot, a former mix, is given one.
//! The energy is a preset or the curve drawn on the night; changing it only
//! saves it, and Build rebuilds the night to follow it. The vibe is chips
//! and the person's own words, and how much it counts; it only saves too.

use super::crate_panel::MyTracks;
use super::editor::at_words;
use super::layout::{clock, shape_of};
use super::timeline::Timeline;
use super::{shape_words, slot_edits, use_night, NightScroll, PrepHead, Prepping, SHAPES};
use crate::api::TrackMeta;
use crate::backend::backend;
use crate::ui::sets::{slot_from_form, DayField, SlotForm};
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::styles::{SetStyles, Style, StylesFrom};
use stelly_core::sets::{outside_the_slot, Curve, SetDoc, SetEdit, Shape, Slot, Vibe, VIBE_STRENGTH};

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

/// What Brief says of changing the styles.
const STYLE_HINT: &str = "Stelly's picks keep to these; your own tracks stay whatever they are. Styles that don't go together each get a part of the night. Rebuild in Build to follow a change.";

/// What Stelly goes by for a set's styles left to it, in words.
pub fn styles_words(kept: &SetStyles) -> String {
    let named = kept.styles.iter().map(|style| style.label()).collect::<Vec<_>>().join(", ");
    if named.is_empty() {
        return "Nothing to go by yet: any style goes.".into();
    }
    let from = match kept.from {
        StylesFrom::Vibe => "from your vibe",
        StylesFrom::Tracks => "from your tracks",
        StylesFrom::Built => "from what the set plays now",
        StylesFrom::Library => "what your library has most of, until you add tracks",
        StylesFrom::Picked | StylesFrom::Unknown => return named,
    };
    format!("{named} — {from}")
}

/// The edit a style's chip sends, made from set `doc` as it is when sent:
/// `style` added to those picked, or taken out. From styles left to Stelly,
/// that starts from the ones it `chose`, which the chips show; the last one
/// taken out leaves them to Stelly again.
pub fn style_edit(doc: &SetDoc, chose: &[Style], style: Style) -> SetEdit {
    let mut styles = doc.styles.clone().unwrap_or_else(|| chose.to_vec());
    match styles.iter().position(|each| *each == style) {
        Some(at) => {
            styles.remove(at);
        }
        None => styles.push(style),
    }
    SetEdit::Styles { styles: (!styles.is_empty()).then_some(styles) }
}

/// The words offered as chips for the vibe.
pub const VIBE_SUGGESTIONS: [&str; 7] = ["dark", "hypnotic", "warm", "groovy", "euphoric", "melancholic", "deep"];

/// How much the vibe counts, as the slider steps.
pub const STRENGTHS: [f32; 4] = [0.25, 0.5, 0.75, 1.0];

/// What Brief says of changing the vibe.
const VIBE_HINT: &str = "Changing the vibe only saves it: Rebuild in Build to follow it. It leans Stelly's picks; your own tracks stay.";

fn is_suggestion(word: &str) -> bool {
    VIBE_SUGGESTIONS.iter().any(|each| each.eq_ignore_ascii_case(word))
}

/// The edit that sets `words` as the vibe, at the strength of `vibe` or the
/// default; none left means no vibe.
fn vibe_of(vibe: Option<&Vibe>, words: Vec<String>) -> SetEdit {
    let strength = vibe.map_or(VIBE_STRENGTH, |vibe| vibe.strength);
    SetEdit::Vibe { vibe: (!words.is_empty()).then_some(Vibe { words, strength }) }
}

/// The edit a chip sends: `word` added to the vibe, or taken out when it
/// is there already, whatever its case.
pub fn vibe_toggled(vibe: Option<&Vibe>, word: &str) -> SetEdit {
    let mut words = vibe.map(|vibe| vibe.words.clone()).unwrap_or_default();
    match words.iter().position(|each| each.eq_ignore_ascii_case(word)) {
        Some(at) => {
            words.remove(at);
        }
        None => words.push(word.to_string()),
    }
    vibe_of(vibe, words)
}

/// The edit the words input sends: the chips' words kept, then each typed
/// phrase, comma-separated and trimmed.
pub fn vibe_typed(vibe: Option<&Vibe>, typed: &str) -> SetEdit {
    let mut words: Vec<String> = vibe.map(|vibe| vibe.words.iter().filter(|word| is_suggestion(word)).cloned().collect()).unwrap_or_default();
    words.extend(typed.split(',').map(str::trim).filter(|phrase| !phrase.is_empty()).map(str::to_string));
    vibe_of(vibe, words)
}

/// The edit the slider sends: the vibe at `strength`.
pub fn vibe_strength(vibe: &Vibe, strength: f32) -> SetEdit {
    SetEdit::Vibe { vibe: Some(Vibe { strength, ..vibe.clone() }) }
}

/// `edit` unless it leaves set `doc`'s vibe as it is.
fn unless_same(doc: &SetDoc, edit: SetEdit) -> Option<SetEdit> {
    match &edit {
        SetEdit::Vibe { vibe } if *vibe == doc.vibe => None,
        _ => Some(edit),
    }
}

/// What a chip sends, made from set `doc` as it is when sent: see
/// `vibe_toggled`.
pub fn chip_edit(doc: &SetDoc, word: &str) -> Option<SetEdit> {
    unless_same(doc, vibe_toggled(doc.vibe.as_ref(), word))
}

/// What the words input sends, made from set `doc` as it is when sent: see
/// `vibe_typed`; none when it leaves the vibe as it is.
pub fn typed_edit(doc: &SetDoc, typed: &str) -> Option<SetEdit> {
    let phrases: Vec<&str> = typed.split(',').map(str::trim).filter(|phrase| !phrase.is_empty()).collect();
    let saved: Vec<&str> = doc.vibe.iter().flat_map(|vibe| vibe.words.iter()).filter(|word| !is_suggestion(word)).map(String::as_str).collect();
    (phrases != saved).then(|| vibe_typed(doc.vibe.as_ref(), typed))
}

/// What the slider sends, made from set `doc` as it is when sent: its vibe
/// at the step nearest `asked`; none without a vibe or at its strength.
pub fn strength_edit(doc: &SetDoc, asked: f32) -> Option<SetEdit> {
    let nearest = STRENGTHS.into_iter().min_by(|a, b| (a - asked).abs().total_cmp(&(b - asked).abs())).unwrap_or(VIBE_STRENGTH);
    unless_same(doc, vibe_strength(doc.vibe.as_ref()?, nearest))
}

/// The words input's text: the vibe's words that are not chips.
pub fn typed_words(vibe: Option<&Vibe>) -> String {
    vibe.map(|vibe| vibe.words.iter().filter(|word| !is_suggestion(word)).cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

/// How a strength reads beside the slider.
pub fn strength_words(strength: f32) -> &'static str {
    match strength {
        s if s <= 0.0 => "off",
        s if s <= 0.25 => "a hint",
        s if s <= 0.5 => "some",
        s if s <= 0.75 => "clearly",
        _ => "strongly",
    }
}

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
                    if !doc.crate_only {
                        StylePart { doc: doc.clone() }
                    }
                    section { class: "brief-part brief-vibe",
                        h4 { class: "muted", "Vibe" }
                        div { class: "brief-shapes",
                            for word in VIBE_SUGGESTIONS {
                                {
                                    let on = doc.vibe.as_ref().is_some_and(|vibe| vibe.words.iter().any(|each| each.eq_ignore_ascii_case(word)));
                                    rsx! {
                                        button {
                                            class: if on { "chip active" } else { "chip" },
                                            aria_pressed: on,
                                            // Made from the set as it is when sent, so quick edits keep each other.
                                            onclick: move |_| prepping.edit_with(move |doc| chip_edit(doc, word)),
                                            "{word}"
                                        }
                                    }
                                }
                            }
                        }
                        {
                            let typed = typed_words(doc.vibe.as_ref());
                            rsx! {
                                input {
                                    // Remade only when the saved words change, not at each
                                    // revision, so a draft landing keeps what is being typed.
                                    key: "{typed}",
                                    class: "brief-vibe-words",
                                    r#type: "text",
                                    placeholder: "or your own words, comma-separated: 90s French house",
                                    value: "{typed}",
                                    onchange: move |event: Event<FormData>| {
                                        let asked = event.value();
                                        prepping.edit_with(move |doc| typed_edit(doc, &asked));
                                    },
                                }
                            }
                        }
                        if let Some(vibe) = doc.vibe.clone() {
                            div { class: "brief-vibe-strength",
                                label { class: "muted", r#for: "brief-vibe-strength", "how much it counts" }
                                input {
                                    key: "{vibe.strength}",
                                    id: "brief-vibe-strength",
                                    aria_valuetext: "{strength_words(vibe.strength)}",
                                    r#type: "range",
                                    min: "0.25",
                                    max: "1",
                                    step: "0.25",
                                    value: "{vibe.strength}",
                                    // On release only, so a drag is one undo step.
                                    onchange: move |event: Event<FormData>| {
                                        if let Ok(asked) = event.value().parse::<f32>() {
                                            prepping.edit_with(move |doc| strength_edit(doc, asked));
                                        }
                                    },
                                }
                                span { "{strength_words(vibe.strength)}" }
                            }
                        }
                        p { class: "muted brief-hint", "{VIBE_HINT}" }
                        label { class: "prep-crate-only brief-lyrics",
                            input {
                                r#type: "checkbox",
                                checked: doc.no_lyrics,
                                onchange: move |event: Event<FormData>| prepping.edit(SetEdit::NoLyrics { on: event.checked() }),
                            }
                            "Skip tracks with lyrics"
                        }
                        p { class: "muted brief-hint", "Stelly won't pick a track known to have lyrics. Yours stay, so do albums you added, and tracks it knows nothing of yet." }
                    }
                }
                aside { class: "prep-crate brief-mine",
                    MyTracks { doc: doc.clone(), starts: night.starts.clone(), titles: night.titles.clone() }
                }
            }
        }
    }
}

/// The styles a set keeps to: left to Stelly, which says what it goes by,
/// anything, or those picked.
#[component]
fn StylePart(doc: SetDoc) -> Element {
    let prepping = use_context::<Prepping>();
    let (id, revision) = (doc.id, doc.revision);
    let kept = use_resource(use_reactive!(|id, revision| async move {
        let _ = revision;
        backend().set_styles(id).await
    }));
    let auto = doc.styles.is_none();
    let anything = doc.styles.as_ref().is_some_and(Vec::is_empty);
    // What Stelly chose, while it is left to it: an older answer, while the
    // new one comes, is better than chips going out and on again.
    let (chose, said) = match kept.read().as_ref() {
        _ if !auto => (Vec::new(), None),
        Some(Ok(kept)) => (kept.styles.clone(), Some(styles_words(kept))),
        Some(Err(_)) => (Vec::new(), Some("The server can't say which yet.".to_string())),
        None => (Vec::new(), None),
    };
    let on = doc.styles.clone().unwrap_or_else(|| chose.clone());
    rsx! {
        section { class: "brief-part brief-style",
            h4 { class: "muted", "Style" }
            div { class: "brief-shapes",
                button {
                    class: if auto { "chip active" } else { "chip" },
                    aria_pressed: auto,
                    title: "let Stelly go by your vibe, your tracks, then what the set plays",
                    onclick: move |_| prepping.edit_with(|doc| doc.styles.is_some().then_some(SetEdit::Styles { styles: None })),
                    "auto"
                }
                button {
                    class: if anything { "chip active" } else { "chip" },
                    aria_pressed: anything,
                    title: "mix every style, wherever the transitions are best",
                    onclick: move |_| prepping.edit_with(|doc| (doc.styles != Some(Vec::new())).then_some(SetEdit::Styles { styles: Some(Vec::new()) })),
                    "anything"
                }
                span { class: "brief-split", aria_hidden: true }
                for style in Style::ALL {
                    {
                        let picked = on.contains(&style);
                        let chose = chose.clone();
                        let class = match (picked, auto) {
                            (true, true) => "chip lit",
                            (true, false) => "chip active",
                            _ => "chip",
                        };
                        rsx! {
                            button {
                                class,
                                aria_pressed: picked,
                                onclick: move |_| {
                                    let chose = chose.clone();
                                    prepping.edit_with(move |doc| Some(style_edit(doc, &chose, style)));
                                },
                                "{style.label()}"
                            }
                        }
                    }
                }
            }
            if let Some(said) = said {
                p { "{said}" }
            }
            p { class: "muted brief-hint", "{STYLE_HINT}" }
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

    #[test]
    fn a_style_chip_starts_from_what_stelly_chose() {
        let mut doc = super::super::tests::set();
        let picked = |styles: &[Style]| SetEdit::Styles { styles: Some(styles.to_vec()) };
        assert_eq!(style_edit(&doc, &[Style::Trance], Style::Techno), picked(&[Style::Trance, Style::Techno]));
        assert_eq!(style_edit(&doc, &[Style::Trance, Style::Dance], Style::Dance), picked(&[Style::Trance]));
        doc.styles = Some(vec![Style::Metal]);
        assert_eq!(style_edit(&doc, &[], Style::Metal), SetEdit::Styles { styles: None }, "none left: Stelly's again");
        doc.styles = Some(vec![]);
        assert_eq!(style_edit(&doc, &[], Style::Metal), picked(&[Style::Metal]));
        let kept = |from| SetStyles { styles: vec![Style::Trance, Style::HipHop], from };
        assert_eq!(styles_words(&kept(StylesFrom::Tracks)), "trance, hip-hop — from your tracks");
        assert_eq!(styles_words(&SetStyles::default()), "Nothing to go by yet: any style goes.");
    }

    #[test]
    fn a_vibe_is_picked_from_chips_and_typed_words() {
        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(vibe_toggled(None, "dark"), SetEdit::Vibe { vibe: Some(Vibe { words: words(&["dark"]), strength: 0.5 }) });
        let vibe = Vibe { words: words(&["dark", "90s French house"]), strength: 0.75 };
        assert_eq!(vibe_toggled(Some(&vibe), "deep"), SetEdit::Vibe { vibe: Some(Vibe { words: words(&["dark", "90s French house", "deep"]), strength: 0.75 }) });
        assert_eq!(vibe_toggled(Some(&vibe), "Dark"), SetEdit::Vibe { vibe: Some(Vibe { words: words(&["90s French house"]), strength: 0.75 }) });
        assert_eq!(typed_words(Some(&vibe)), "90s French house");
        assert_eq!(vibe_typed(Some(&vibe), " rainy Sunday, , warm disco "), SetEdit::Vibe { vibe: Some(Vibe { words: words(&["dark", "rainy Sunday", "warm disco"]), strength: 0.75 }) });
        assert_eq!(vibe_toggled(Some(&Vibe { words: words(&["dark"]), strength: 0.5 }), "dark"), SetEdit::Vibe { vibe: None });
        assert_eq!(vibe_typed(None, "   "), SetEdit::Vibe { vibe: None });
        assert_eq!(vibe_strength(&vibe, 1.0), SetEdit::Vibe { vibe: Some(Vibe { strength: 1.0, ..vibe.clone() }) });
        assert_eq!(STRENGTHS.map(strength_words), ["a hint", "some", "clearly", "strongly"]);
        assert_eq!(strength_words(0.0), "off");
    }

    #[test]
    fn quick_vibe_edits_each_made_from_the_set_as_saved_keep_each_other() {
        // Typed, then two chips, then the slider, quicker than they save:
        // each is made from the set the one before left, so none is lost.
        let mut doc = super::super::tests::set();
        type Make<'a> = &'a dyn Fn(&SetDoc) -> Option<SetEdit>;
        let makes: [Make; 4] =
            [&|doc| typed_edit(doc, "rainy Sunday"), &|doc| chip_edit(doc, "dark"), &|doc| chip_edit(doc, "deep"), &|doc| strength_edit(doc, 0.9)];
        for make in makes {
            let edit = make(&doc).expect("an edit");
            doc.apply(edit).expect("made");
        }
        let vibe = doc.vibe.clone().unwrap();
        assert_eq!((vibe.words, vibe.strength), (vec!["rainy Sunday".to_string(), "dark".to_string(), "deep".to_string()], 1.0));
        assert_eq!(typed_edit(&doc, "rainy Sunday"), None, "the same words send nothing");
        assert_eq!(strength_edit(&doc, 1.0), None, "the same strength sends nothing");
        assert_eq!(strength_edit(&super::super::tests::set(), 1.0), None, "no vibe, no strength");
    }

    #[tokio::test]
    async fn a_vibe_only_saves_and_is_one_undo_step() {
        let store = super::super::tests::Fake::new(super::super::tests::set());
        let mut undo = PrepUndo::default();
        let (doc, said) = edit_with_undo(&store, &mut undo, &super::super::tests::set(), vec![vibe_toggled(None, "deep")]).await;
        assert_eq!((doc.vibe.map(|vibe| vibe.words), said), (Some(vec!["deep".to_string()]), None));
        // No build holds by construction: Brief's vibe handlers call
        // `prepping.edit` / `prepping.edits`, never `edit_then_draft`.
        assert_eq!(*store.asked.borrow(), ["edit at 5"], "no build");
        assert_eq!(undo.len(), 1);
    }
}
