//! Prep's timeline of the night, drawn in SVG from a `Layout`: the tracks
//! as blocks against the clock, as tall as their energy and coloured by
//! their key, the person's solid and Stelly's lighter; between each two a
//! thin bar coloured by how well they mix, the reason on hover, a click or
//! a tap choosing it for the editor below; a dashed line where a long set
//! splits into runs; the energy curve over it all with handles to drag,
//! and releasing one drafts the set again to follow it; and, while the set
//! plays, a line at the clock time.

use super::layout::{curve_marks, Layout, AXIS_H, BAR_W, HEIGHT, PLOT_H};
use super::{Prepping, CHOSEN};
use crate::ui::mix_next::{level_class, level_words};
use dioxus::prelude::*;
use std::collections::HashMap;
use std::rc::Rc;
use stelly_core::sets::Curve;

/// How tall a transition's bar is.
const BAR_H: f32 = 12.0;
/// How wide a bar answers a click or a tap, wider than it is drawn.
const BAR_HIT: f32 = 18.0;
/// The narrowest block a title is written in.
const TITLED_FROM: f32 = 40.0;
/// About how wide a character of a block's title is.
const CHAR_W: f32 = 6.0;

/// A title cut to fit `width` pixels, or nothing when it does not fit.
fn fitted(title: &str, width: f32) -> String {
    if width < TITLED_FROM {
        return String::new();
    }
    let room = ((width - 6.0) / CHAR_W) as usize;
    if title.chars().count() <= room {
        title.to_string()
    } else {
        let cut: String = title.chars().take(room.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

#[component]
pub(super) fn Timeline(laid: Layout, names: HashMap<i64, String>, now_x: Option<f32>, chosen: Option<i64>, curve: Option<Curve>) -> Element {
    let prepping = use_context::<Prepping>();
    let mut svg = use_signal(|| None::<Rc<MountedData>>);
    // The handle being dragged and the curve as it is dragged to, with
    // where the drawing's corner is on screen.
    let mut dragging = use_signal(|| None::<(usize, Curve)>);
    let mut origin = use_signal(|| None::<(f64, f64)>);

    let (handles, path) = match (dragging(), laid.slot_seconds) {
        (Some((_, curve)), Some(slot)) => curve_marks(&curve, slot, laid.per_second),
        _ => (laid.handles.clone(), laid.curve.clone()),
    };
    let width = laid.width.max(1.0);
    let held = laid.clone();
    // Letting go of a handle that was not moved changes nothing.
    let mut moved = use_signal(|| false);
    let mut release = move || {
        let Some((_, dragged)) = dragging.take() else { return };
        origin.set(None);
        if moved() {
            prepping.reshape(dragged);
        }
    };

    rsx! {
        svg {
            class: if dragging().is_some() { "prep-night dragging" } else { "prep-night" },
            width: "{width}",
            height: "{HEIGHT}",
            view_box: "0 0 {width} {HEIGHT}",
            onmounted: move |cx| svg.set(Some(cx.data())),
            onpointermove: move |event| {
                let (Some((i, mut curve)), Some((left, top))) = (dragging(), origin()) else { return };
                let at = event.client_coordinates();
                if let Some((along, energy)) = held.curve_point((at.x - left) as f32, (at.y - top) as f32) {
                    curve.set_point(i, along, energy);
                    dragging.set(Some((i, curve)));
                    moved.set(true);
                }
            },
            onpointerup: move |_| release(),
            onpointerleave: move |_| release(),
            // The clock.
            line { class: "prep-axis", x1: "0", x2: "{width}", y1: "{PLOT_H}", y2: "{PLOT_H}" }
            for tick in laid.ticks.iter() {
                line { class: "prep-tick", x1: "{tick.x}", x2: "{tick.x}", y1: "{PLOT_H}", y2: "{PLOT_H + 4.0}" }
                text { class: "prep-clock", x: "{tick.x + 2.0}", y: "{HEIGHT - 4.0}", "{tick.label}" }
            }
            // The tracks.
            for block in laid.blocks.iter() {
                g { key: "{block.track}",
                    rect {
                        class: if block.known { "prep-block" } else { "prep-block unknown" },
                        x: "{block.x}",
                        y: "{PLOT_H - block.h}",
                        width: "{block.w}",
                        height: "{block.h}",
                        rx: "2",
                        fill: "{block.key_colour}",
                        fill_opacity: "{block.opacity()}",
                        title {
                            {format!("{}{}{}", names.get(&block.track).map(String::as_str).unwrap_or("…"), if block.mine { "" } else { " · Stelly's" }, if block.open { " · open" } else { " · locked" })}
                        }
                    }
                    if let Some(name) = names.get(&block.track) {
                        text { class: "prep-block-title", x: "{block.x + 3.0}", y: "{PLOT_H - block.h + 11.0}", "{fitted(name, block.w)}" }
                    }
                    if let Some(asked) = block.asked_x {
                        path { class: "prep-asked", d: "M{asked - 4.0},0 L{asked + 4.0},0 L{asked},7 Z",
                            title { "asked to play here" }
                        }
                    }
                }
            }
            // Where the set splits into runs.
            for bar in laid.bars.iter().filter(|bar| bar.seam) {
                line { class: "prep-seam", x1: "{bar.x + BAR_W / 2.0}", x2: "{bar.x + BAR_W / 2.0}", y1: "0", y2: "{PLOT_H}",
                    title { "a new run starts here" }
                }
            }
            // The transitions.
            for bar in laid.bars.iter() {
                g {
                    key: "{bar.from}-{bar.to}",
                    class: if chosen == Some(bar.to) { "prep-bar chosen" } else { "prep-bar" },
                    onclick: {
                        let to = bar.to;
                        move |_| *CHOSEN.write() = Some(to)
                    },
                    title {
                        {match &bar.why {
                            Some(why) => format!("{}: {why}", level_words(bar.level)),
                            None => level_words(bar.level).to_string(),
                        }}
                    }
                    rect { class: "prep-bar-hit", x: "{bar.x + BAR_W / 2.0 - BAR_HIT / 2.0}", y: "{PLOT_H - BAR_H - 4.0}", width: "{BAR_HIT}", height: "{BAR_H + 8.0}" }
                    rect { class: "prep-bar-line {level_class(bar.level)}", x: "{bar.x}", y: "{PLOT_H - BAR_H}", width: "{BAR_W}", height: "{BAR_H}", rx: "1.5" }
                }
            }
            // The curve and its handles.
            if !path.is_empty() {
                path { class: "prep-curve", d: "{path}" }
                for (handle, start) in handles.into_iter().map(|handle| (handle, curve.clone())) {
                    circle {
                        key: "{handle.i}",
                        class: "prep-handle",
                        cx: "{handle.x}",
                        cy: "{handle.y}",
                        r: "5",
                        onpointerdown: move |event| {
                            event.stop_propagation();
                            // A draft under way is left to finish first.
                            if prepping.drafting.peek().is_some() {
                                return;
                            }
                            let Some(curve) = start.clone() else { return };
                            dragging.set(Some((handle.i, curve)));
                            moved.set(false);
                            let Some(element) = svg() else { return };
                            spawn(async move {
                                if let Ok(rect) = element.get_client_rect().await {
                                    origin.set(Some((rect.origin.x, rect.origin.y)));
                                }
                            });
                        },
                        title { "drag to reshape the night; letting go drafts it again" }
                    }
                }
            }
            if let Some(x) = now_x {
                line { class: "prep-now", x1: "{x}", x2: "{x}", y1: "0", y2: "{PLOT_H + AXIS_H / 2.0}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_cut_to_its_block() {
        assert_eq!(fitted("Spirit Estuary", 20.0), "");
        assert_eq!(fitted("Spirit Estuary", 200.0), "Spirit Estuary");
        assert_eq!(fitted("Spirit Estuary", 48.0), "Spirit…");
    }
}
