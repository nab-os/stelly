//! Plan: when the night is, its energy, the styles and the feel Stelly's
//! picks keep to. All of it is saved as it is changed, and only a build
//! follows it: one button, with what it will do and what changed since the last.
//! A slot that would leave tracks the person set at a time outside it says which
//! before it is made, and is made anyway if asked.

use super::editor::at_words;
use super::layout::{clock, shape_of};
use super::timeline::Timeline;
use super::{draftable, shape_words, slot_edits, use_night, NightScroll, OfSet, Prepping, SHAPES};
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
            let name = titles.get(&track).map_or_else(|| format!("track {track}"), |meta| meta.title.clone());
            format!("{name} at {}", at_words(&given, minute))
        })
        .collect();
    match named.len() {
        0 => None,
        1 => Some(format!("1 of your tracks falls outside it: {}. It stays, and To do lists it.", named[0])),
        n => Some(format!("{n} of your tracks fall outside it: {}. They stay, and To do lists them.", named.join(", "))),
    }
}

/// The edit an energy preset sends: the set's curve, only saved.
pub fn preset_edit(shape: Shape) -> SetEdit {
    SetEdit::Curve { curve: Some(Curve::preset(shape)) }
}

/// What Plan says of the styles.
const STYLE_HINT: &str = "Styles that don't go together each get a part of the night.";

/// What Stelly goes by for a set's styles left to it, in words.
pub fn styles_words(kept: &SetStyles) -> String {
    let named = kept.styles.iter().map(|style| style.label()).collect::<Vec<_>>().join(", ");
    if named.is_empty() {
        return "Nothing to go by yet: any style goes.".into();
    }
    let from = match kept.from {
        StylesFrom::Vibe => "from the feel",
        StylesFrom::Tracks => "from your tracks",
        StylesFrom::Built => "from what the set plays now",
        StylesFrom::Library => "what your library has most of, until you add tracks",
        StylesFrom::Picked | StylesFrom::Unknown => return named,
    };
    format!("{named}, {from}")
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

/// The build button's name, and why it is off when it is.
pub fn build_words(doc: &SetDoc) -> (&'static str, Option<String>) {
    let name = if doc.tracks.is_empty() { "Build the night" } else { "Rebuild the night" };
    (name, (!draftable(doc)).then(|| "Give the night a time first".to_string()))
}

/// What a build will do, `mine` being how many tracks are the person's.
pub fn will_words(doc: &SetDoc, mine: usize) -> String {
    let (yours, s, es) = if mine == 1 { ("Your track".to_string(), "s", "es") } else { (format!("Your {mine} tracks"), "", "") };
    match (mine, doc.tracks.is_empty(), doc.crate_only) {
        (0, _, true) => "Only your tracks play, and there are none yet.".into(),
        (0, true, _) => "Stelly picks every track.".into(),
        (0, false, _) => "Stelly picks every track again, and you can undo it.".into(),
        (_, true, true) => format!("{yours} go{es} in, and nothing else."),
        (_, true, false) => format!("{yours} go{es} in. Stelly picks the others."),
        (_, false, true) => format!("{yours} stay{s}, and nothing else plays. You can undo it."),
        (_, false, false) => format!("{yours} stay{s}. Stelly picks the others again, and you can undo it."),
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
        [(curve_changed(doc), "energy"), (styles_changed(doc), "styles"), (vibe_changed(doc), "feel")].into_iter().filter(|(changed, _)| *changed).map(|(_, what)| what).collect();
    let (last, before) = changed.split_last()?;
    let what = if before.is_empty() { last.to_string() } else { format!("{} and {last}", before.join(", ")) };
    Some(format!("{what} changed since"))
}

/// When the night is, its energy over it, and what Stelly picks by.
#[component]
pub(super) fn Plan(doc: SetDoc, titles: HashMap<i64, TrackMeta>, mine: usize, off: bool) -> Element {
    let prepping = use_context::<Prepping>();
    let night = use_night(&doc);
    let shape = doc.curve.as_ref().and_then(shape_of);
    let mut giving = use_signal(|| false);
    // Times typed but not saved yet, which a build now would miss.
    let typing = use_signal(|| None);
    let (build, why_not) = build_words(&doc);
    rsx! {
        div { class: "plan",
            section { class: "plan-part",
                if let Some(slot) = doc.slot.clone() {
                    SlotChange { slot, titles: titles.clone(), typing }
                } else if giving() {
                    SlotForm {
                        chosen: move |(slot, shape): (Slot, Shape)| {
                            giving.set(false);
                            prepping.edits(slot_edits(slot, shape));
                        },
                        close: move |_| giving.set(false),
                    }
                } else {
                    p { class: "muted", "No times yet: the night is built between two." }
                    button { onclick: move |_| giving.set(true), "Give the night a time" }
                }
            }
            section { class: "plan-part",
                h4 { "Energy" }
                if doc.slot.is_some() {
                    div { class: "plan-chips",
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
                }
                NightScroll { width: night.width, fit: true,
                    Timeline {
                        laid: night.laid.clone(),
                        names: HashMap::new(),
                        now_x: None,
                        chosen: None,
                        picked: None,
                        curve: doc.curve.clone(),
                        shaping: true,
                        moving: false,
                        choosing: false,
                    }
                }
                if doc.curve.is_some() {
                    p { class: "muted plan-hint", "Drag the handles to draw your own." }
                }
            }
            section { class: "plan-part",
                h4 { "Feel" }
                div { class: "plan-chips",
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
                            class: "plan-words",
                            r#type: "text",
                            "aria-label": "Your own words for the feel",
                            placeholder: "Your own words, with commas between",
                            value: "{typed}",
                            onchange: move |event: Event<FormData>| {
                                let asked = event.value();
                                prepping.edit_with(move |doc| typed_edit(doc, &asked));
                            },
                        }
                    }
                }
                if let Some(vibe) = doc.vibe.clone() {
                    div { class: "plan-strength",
                        label { class: "muted", r#for: "plan-strength", "How much it counts" }
                        input {
                            key: "{vibe.strength}",
                            id: "plan-strength",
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
                div { class: "plan-chips",
                    button {
                        class: if doc.no_lyrics { "chip active" } else { "chip" },
                        aria_pressed: doc.no_lyrics,
                        onclick: move |_| prepping.edit_with(|doc| Some(SetEdit::NoLyrics { on: !doc.no_lyrics })),
                        "No lyrics"
                    }
                    button {
                        class: if doc.crate_only { "chip active" } else { "chip" },
                        aria_pressed: doc.crate_only,
                        onclick: move |_| prepping.edit_with(|doc| Some(SetEdit::CrateOnly { on: !doc.crate_only })),
                        "Only my tracks"
                    }
                }
                if doc.no_lyrics {
                    p { class: "muted plan-hint", "Stelly won't pick a track known to have lyrics. Yours stay, and so do albums you added." }
                }
            }
            if !doc.crate_only {
                StylePart { doc: doc.clone() }
            }
            section { class: "plan-part plan-build",
                p { "{will_words(&doc, mine)}" }
                button { class: "primary", disabled: off || typing.read().is_some() || why_not.is_some(), onclick: move |_| prepping.draft(), "{build}" }
                if let Some(why) = &why_not {
                    p { class: "muted plan-hint", "{why}" }
                } else if let Some(since) = since_words(&doc) {
                    p { class: "muted plan-hint", "{since}" }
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
        section { class: "plan-part",
            h4 { "Styles" }
            div { class: "plan-chips",
                button {
                    class: if auto { "chip active" } else { "chip" },
                    aria_pressed: auto,
                    onclick: move |_| prepping.edit_with(|doc| doc.styles.is_some().then_some(SetEdit::Styles { styles: None })),
                    "auto"
                }
                button {
                    class: if anything { "chip active" } else { "chip" },
                    aria_pressed: anything,
                    onclick: move |_| prepping.edit_with(|doc| (doc.styles != Some(Vec::new())).then_some(SetEdit::Styles { styles: Some(Vec::new()) })),
                    "anything"
                }
                span { class: "plan-split", aria_hidden: true }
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
            p { class: "muted plan-hint", "{STYLE_HINT}" }
        }
    }
}

/// How long a time is left alone before it is saved: a field tells of each
/// digit.
const TYPED: std::time::Duration = std::time::Duration::from_millis(900);

/// A day, a start and an end as their fields hold them, see `slot_fields`.
type Fields = (String, String, String);

/// What the fields hold once the set has `slot`: that, but for one typed in
/// since they were `settled`, as last shown or sent.
fn kept_typed(now: Fields, settled: &Fields, slot: &Slot) -> Fields {
    let slot = slot_fields(slot);
    let of = |now: String, settled: &String, slot| if now == *settled { slot } else { now };
    (of(now.0, &settled.0, slot.0), of(now.1, &settled.1, slot.1), of(now.2, &settled.2, slot.2))
}

/// The slot `typed` in the form of set `doc`: none when it is the one it has.
fn typed_slot(doc: &SetDoc, typed: &Fields) -> Result<Option<Slot>, &'static str> {
    let asked = slot_from_form(&typed.0, &typed.1, &typed.2)?;
    // The same slot, its offset read again on this device or not.
    let same = doc.slot.as_ref().is_some_and(|slot| slot_fields(slot) == slot_fields(&asked));
    Ok((!same).then_some(asked))
}

/// Saves what is still `typing` when its form goes: its tab, its panel or its
/// set left.
fn use_saved_once_left(mut typing: Signal<Option<(OfSet, Slot)>>, save: impl FnOnce(OfSet, Slot) + 'static) {
    let mut save = Some(save);
    use_drop(move || {
        if let Some(((of, slot), save)) = typing.take().zip(save.take()) {
            save(of, slot);
        }
    });
}

/// The times of a set that has them, saved once changed; first asked, when that
/// would leave tracks of the person's outside.
#[component]
fn SlotChange(slot: Slot, titles: HashMap<i64, TrackMeta>, typing: Signal<Option<(OfSet, Slot)>>) -> Element {
    let prepping = use_context::<Prepping>();
    let (day, from, to) = slot_fields(&slot);
    let date = use_signal(|| day);
    let mut start = use_signal(|| from);
    let mut end = use_signal(|| to);
    let mut failed = use_signal(|| None::<&'static str>);
    // The slot asked for, with what it would leave outside, until it is
    // changed anyway or not.
    let mut asking = use_signal(|| None::<(Slot, String)>);
    let mut settled = use_signal(|| slot_fields(&slot));
    let mut show = move |slot: &Slot, fields: Fields| {
        for (mut field, now) in [(date, fields.0), (start, fields.1), (end, fields.2)] {
            if *field.peek() != now {
                field.set(now);
            }
        }
        settled.set(slot_fields(slot));
    };
    use_saved_once_left(typing, move |of, slot| prepping.save_typed(of, SetEdit::Slot { slot: Some(slot) }));
    // Saved, undone, or changed on another device.
    use_effect(use_reactive!(|slot| {
        let now = (date.peek().clone(), start.peek().clone(), end.peek().clone());
        let fields = kept_typed(now, &settled.peek(), &slot);
        show(&slot, fields);
    }));
    let names = use_signal(|| titles.clone());
    use_effect(use_reactive!(|titles| {
        let mut names = names;
        names.set(titles);
    }));
    use_effect(move || {
        let typed = (date(), start(), end());
        // Changed while it is asked, it is a slot the ask did not warn of.
        asking.set(None);
        failed.set(None);
        let of = |doc: &SetDoc| Some((OfSet::of(doc), typed_slot(doc, &typed).ok()??));
        typing.set(prepping.doc.peek().as_ref().and_then(of));
        spawn(async move {
            tokio::time::sleep(TYPED).await;
            let now = (date.peek().clone(), start.peek().clone(), end.peek().clone());
            let Some(doc) = prepping.doc.peek().clone().filter(|_| now == typed) else { return };
            typing.set(None);
            match typed_slot(&doc, &typed) {
                Ok(None) => {}
                Ok(Some(asked)) => match slot_warning(&doc, &asked, &names.peek()) {
                    Some(warning) => asking.set(Some((asked, warning))),
                    None => {
                        settled.set(typed);
                        prepping.save_typed(OfSet::of(&doc), SetEdit::Slot { slot: Some(asked) });
                    }
                },
                Err(why) => failed.set(Some(why)),
            }
        });
    });
    rsx! {
        div { class: "plan-slot",
            DayField { date, name: "Night of" }
            label { class: "muted", "From" input { r#type: "time", value: "{start}", oninput: move |event| start.set(event.value()) } }
            label { class: "muted", "To" input { r#type: "time", value: "{end}", oninput: move |event| end.set(event.value()) } }
        }
        if let Some(message) = failed() {
            p { class: "error", "{message}" }
        }
        if let Some((asked, warning)) = asking() {
            div { class: "plan-warning",
                p { "{warning}" }
                button {
                    class: "primary",
                    onclick: move |_| {
                        asking.set(None);
                        prepping.edit(SetEdit::Slot { slot: Some(asked.clone()) });
                    },
                    "Change it anyway"
                }
                button { onclick: move |_| show(&slot, slot_fields(&slot)), "Never mind" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::undo::{edit_with_undo, PrepUndo};
    use super::*;
    use stelly_core::sets::{CrateEntry, SetTrack};

    /// A time typed just before its form goes, with all of Plan or alone, is
    /// saved then, once, for the set it was typed for.
    #[test]
    fn a_time_typed_is_saved_when_its_form_is_left() {
        use std::cell::RefCell;
        thread_local!(static SAVED: RefCell<Vec<(i64, u16)>> = const { RefCell::new(Vec::new()) });
        static SHOWN: GlobalSignal<(bool, bool)> = Signal::global(|| (true, true));
        #[component]
        fn Form(typing: Signal<Option<(OfSet, Slot)>>) -> Element {
            use_saved_once_left(typing, |of, slot| SAVED.with_borrow_mut(|saved| saved.push((of.id, slot.end))));
            rsx! {}
        }
        #[component]
        fn Around(form: bool, typed: Option<u16>) -> Element {
            let typing = use_signal(|| typed.map(|end| (OfSet::of(&super::super::tests::set()), Slot { end, ..Slot::default() })));
            rsx! { if form { Form { typing } } }
        }
        for (then, typed, saved) in [((true, false), Some(240), vec![(3, 240)]), ((false, false), Some(240), vec![(3, 240)]), ((false, false), None, vec![])] {
            SAVED.take();
            let mut dom = VirtualDom::new_with_props(|typed: Option<u16>| rsx! { if SHOWN().0 { Around { form: SHOWN().1, typed } } }, typed);
            dom.rebuild_in_place();
            assert!(SAVED.with_borrow(Vec::is_empty));
            dom.in_scope(ScopeId::ROOT, || *SHOWN.write() = then);
            dom.render_immediate(&mut dioxus::core::NoOpMutations);
            assert_eq!(SAVED.take(), saved);
            drop(dom);
            assert!(SAVED.take().is_empty(), "once");
        }
    }

    /// The first field's save comes back while the second is typed in.
    #[test]
    fn a_time_typed_while_another_is_saved_is_kept() {
        let fields = |from: &str, to: &str| (String::new(), from.to_string(), to.to_string());
        let slot = |start: u16, end: u16| Slot { date: None, start: start * 60, end: end * 60, utc_offset: 0 };
        // 22:00 was sent for the start, then 04:00 typed.
        assert_eq!(kept_typed(fields("22:00", "04:00"), &fields("22:00", "02:00"), &slot(22, 2)), fields("22:00", "04:00"));
        assert_eq!(kept_typed(fields("22:00", "02:00"), &fields("22:00", "02:00"), &slot(21, 3)), fields("21:00", "03:00"), "undone, nothing typed since");
        assert_eq!(kept_typed(fields("22:00", "04:00"), &fields("22:00", "02:00"), &slot(21, 3)), fields("21:00", "04:00"), "changed on another device meanwhile");
    }

    #[test]
    fn a_slot_typed_is_none_while_it_is_the_one_there() {
        let doc = super::super::tests::set();
        let there = slot_fields(doc.slot.as_ref().unwrap());
        assert_eq!(typed_slot(&doc, &there), Ok(None));
        let later = (there.0.clone(), there.1.clone(), "04:00".to_string());
        assert_eq!(typed_slot(&doc, &later).unwrap().map(|slot| slot.end), Some(240));
        assert!(typed_slot(&doc, &(there.0, there.1, String::new())).is_err());
    }

    #[test]
    fn shortening_the_slot_warns_about_tracks_set_at_a_time_outside() {
        let mut doc = super::super::tests::set(); // 23:00–02:00 on 2026-12-19
        doc.crate_tracks = vec![CrateEntry { track: 7, anchor: Some(150) }, CrateEntry { track: 8, anchor: Some(30) }];
        let shorter = Slot { end: 0, ..doc.slot.clone().unwrap() };
        let titles = HashMap::from([(7, TrackMeta { track_id: 7, title: "Late One".into(), ..TrackMeta::default() })]);
        assert_eq!(
            slot_warning(&doc, &shorter, &titles).as_deref(),
            Some("1 of your tracks falls outside it: Late One at 01:30. It stays, and To do lists it.")
        );
        doc.crate_tracks.push(CrateEntry { track: 9, anchor: Some(100) });
        assert_eq!(
            slot_warning(&doc, &shorter, &titles).as_deref(),
            Some("2 of your tracks fall outside it: track 9 at 00:40, Late One at 01:30. They stay, and To do lists them.")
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
        assert_eq!(styles_words(&kept(StylesFrom::Tracks)), "trance, hip-hop, from your tracks");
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
        // No build holds by construction: Plan's handlers call
        // `prepping.edit` / `prepping.edits`, never `draft`.
        assert_eq!(*store.asked.borrow(), ["edit at 5"], "no build");
        assert_eq!(undo.len(), 1);
    }

    #[test]
    fn rebuild_says_when_the_vibe_changed_since() {
        let mut doc = SetDoc { tracks: rows(&[1, 2]), ..super::super::tests::set() };
        doc.vibe = Some(Vibe { words: vec!["deep".into()], strength: 0.5 });
        assert_eq!(since_words(&doc), None, "never built");
        doc.built_curve = doc.curve.clone();
        assert_eq!(since_words(&doc).as_deref(), Some("feel changed since"));
        doc.built_vibe = doc.vibe.clone();
        assert_eq!(since_words(&doc), None);
        doc.vibe = Some(Vibe { strength: 1.0, ..doc.vibe.clone().unwrap() });
        assert!(vibe_changed(&doc));
        doc.built_curve = Some(Curve::preset(Shape::Steady));
        assert_eq!(since_words(&doc).as_deref(), Some("energy and feel changed since"));
        let styled = SetDoc { styles: Some(vec![stelly_core::styles::Style::Techno]), ..doc.clone() };
        assert_eq!(since_words(&styled).as_deref(), Some("energy, styles and feel changed since"));
        doc.vibe = doc.built_vibe.clone();
        assert_eq!(since_words(&doc).as_deref(), Some("energy changed since"));
        let crate_only = SetDoc { crate_only: true, built_curve: doc.curve.clone(), vibe: Some(Vibe::default()), ..doc.clone() };
        assert_eq!(since_words(&crate_only), None, "no vibe leans My tracks only");
        let before_vibes = SetDoc { built_curve: doc.curve.clone(), vibe: None, built_vibe: None, ..doc };
        assert_eq!(since_words(&before_vibes), None, "built before sets had vibes");
    }

    #[test]
    fn one_button_builds_and_says_what_it_will_do() {
        let mut doc = super::super::tests::set();
        assert_eq!(build_words(&doc), ("Build the night", None));
        assert_eq!(will_words(&doc, 8), "Your 8 tracks go in. Stelly picks the others.");
        doc.tracks = rows(&[1, 2]);
        assert_eq!(build_words(&doc), ("Rebuild the night", None));
        assert_eq!(will_words(&doc, 8), "Your 8 tracks stay. Stelly picks the others again, and you can undo it.");
        assert_eq!(will_words(&doc, 1), "Your track stays. Stelly picks the others again, and you can undo it.");
        assert_eq!(will_words(&doc, 0), "Stelly picks every track again, and you can undo it.");
        assert_eq!(will_words(&SetDoc { crate_only: true, ..doc.clone() }, 8), "Your 8 tracks stay, and nothing else plays. You can undo it.");
        assert_eq!(build_words(&SetDoc { slot: None, ..doc.clone() }), ("Rebuild the night", Some("Give the night a time first".into())));
        assert!(!curve_changed(&doc), "never built: nothing to compare");
        doc.built_curve = doc.curve.clone();
        assert!(!curve_changed(&doc));
        doc.built_curve = Some(Curve::preset(Shape::Steady));
        assert!(curve_changed(&doc));
    }

    fn rows(ids: &[i64]) -> Vec<SetTrack> {
        ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect()
    }
}
