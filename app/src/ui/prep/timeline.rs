//! Prep's timeline of the night, drawn in SVG from a `Layout`: the tracks
//! as blocks against the clock, as tall as their energy, the person's in the
//! accent and Stelly's plain; between each two a
//! thin bar coloured by how well they mix, the reason on hover, a click or
//! a tap choosing it for the editor below; a dashed line where a long set
//! splits into runs; the energy curve over it all with handles to drag,
//! (while shaping) and releasing one saves the curve without drafting;
//! while the set plays, a line at the clock time; and while it is rehearsed,
//! the playhead. The player draws a set it rehearses with it too, to press
//! anywhere on, see `Press`.
//!
//! A block dragged along the clock asks its track to play where it is let
//! go, which makes it an anchor; clicked, it shows its card below. While a
//! track is dragged from the crate or anywhere else, each gap between two
//! blocks glows by how well the track goes in there, see `mix_drag`, and
//! let go on one it goes in there. A step can keep its night from being
//! moved or clicked into (`moving`, `choosing`): Brief's only shapes. A
//! step with no editor of its own opens what a click chooses in Check
//! (`checking`): Build's.

use super::layout::{curve_marks, hit_spans, Bar, Block, Layout, ENERGY_H, AXIS_H, AXIS_Y, BAR_W, HEIGHT, LANE_H, LANE_Y, PLOT_H, SEEK_Y};
use stelly_core::mixing::Level;
use stelly_core::sets::SetDoc;
use super::{Prepping, Step, BLOCK, CHOSEN, STEP, SWAPPED};
use crate::api::{MixBridge, MixSpot};
use crate::backend::backend;
use crate::ui::mix_drag::{marker, Drag, Fits, Marker, DRAG};
use crate::ui::mix_next::{level_class, level_words};
use crate::session::Session;
use dioxus::prelude::*;
use std::collections::HashMap;
use stelly_core::sets::{Curve, Note, SetEdit};

/// How far a block is dragged, in pixels, before it moves rather than is
/// clicked.
const MOVE_SLOP: f32 = 4.0;

/// Where the drawing's corner is on screen, from a handle pressed at
/// `client` on screen that is drawn at `at` in the drawing. Worked out from
/// the press itself: the webview cannot always say where an SVG element is
/// (asking it fails with "FailedToQuery"), and a drag needs it at once.
pub fn drawing_origin(client: (f64, f64), at: (f32, f32)) -> (f64, f64) {
    (client.0 - f64::from(at.0), client.1 - f64::from(at.1))
}

/// A block let go somewhere new: it is drawn where it was dropped while the
/// set is drafted again around it, rather than jumping back for the half a
/// minute that takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landing {
    pub track: i64,
    /// Where the block was drawn when it was let go.
    pub from_x: f32,
    /// How far it was dragged.
    pub dx: f32,
}

/// How far to shift the block of `track`, drawn now at `x`, to show it
/// where it was dropped, however the edit itself moved it meanwhile; the
/// landing is forgotten once the redraft is over (see `Timeline`).
pub fn landing_shift(landing: Option<Landing>, track: i64, x: f32) -> Option<f32> {
    let landing = landing?;
    (landing.track == track).then_some(landing.from_x + landing.dx - x)
}

/// The edit a block of `track` dragged to `x` makes: an anchor where it was
/// let go, which the set is drafted again around.
pub fn moved(laid: &Layout, track: i64, x: f32) -> SetEdit {
    SetEdit::Move { track, to_minute: laid.minute_at(x) }
}

/// What letting go of a block does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LetGo {
    Nothing,
    Card,
    Move,
}

/// What letting go of a block dragged `dx` pixels does: shows its card,
/// for a click, where the step is `choosing`; moves the track to where it
/// was let go, where the step lets blocks be `moving`.
pub fn let_go_as(dx: f32, moving: bool, choosing: bool) -> LetGo {
    match (dx.abs() < MOVE_SLOP, moving, choosing) {
        (true, _, true) => LetGo::Card,
        (false, true, _) => LetGo::Move,
        _ => LetGo::Nothing,
    }
}

/// The set's gaps a dragged track could go in, before each row and after
/// the last, each named by the tracks either side.
pub fn drop_spots(tracks: &[i64]) -> Vec<MixSpot> {
    (0..=tracks.len()).map(|at| MixSpot { from: at.checked_sub(1).map(|before| tracks[before]), to: tracks.get(at).copied() }).collect()
}

/// The marker on the gap `spot` while `drag` is dragged over the set, its
/// tracks `tracks`, weighed there as `fits`: a set takes any track not in
/// it, cut where it does not mix.
pub fn drop_marker(drag: &Drag, tracks: &[i64], spot: MixSpot, fits: &Fits) -> Marker {
    if tracks.contains(&drag.track_id) {
        return Marker { class: "queued", label: "in the set".into(), hint: "in the set already: drag its block to move it".into() };
    }
    let weighed = Drag { queued: false, fits: fits.clone(), ..drag.clone() };
    marker(&weighed, spot, false)
}

/// A note's flag on the night.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteMark {
    pub id: u32,
    pub x: f32,
    /// Not done yet.
    pub open: bool,
    /// Its text on hover, or "a note".
    pub title: String,
}

/// The flags for `notes` on the night `laid`: each at its minute, kept
/// inside the drawing however far past the night it was dropped.
pub fn note_marks(notes: &[Note], laid: &Layout) -> Vec<NoteMark> {
    notes
        .iter()
        .map(|note| NoteMark {
            id: note.id,
            x: laid.x_at(f64::from(note.minute) * 60.0).clamp(0.0, laid.width),
            open: !note.done,
            title: note.text.clone().unwrap_or_else(|| "a note".into()),
        })
        .collect()
}

/// The gap between two transitions' pieces of their row.
const LANE_GAP: f32 = 2.0;

/// Where transition `(hit_x, hit_w)`, as `hit_spans` gives its span, is
/// drawn in the row under the blocks, as x and width: its span, a gap
/// short, never narrower than `BAR_W`.
fn lane_piece((hit_x, hit_w): (f32, f32)) -> (f32, f32) {
    let w = (hit_w - LANE_GAP).max(BAR_W);
    (hit_x + (hit_w - w) / 2.0, w)
}

/// Where a transition answers a click or a tap, as x, y, width and height:
/// its whole span, from under the blocks into the top of the clock's
/// strip, down to where a press rehearses from; the blocks keep
/// every click above it.
fn hit_rect((hit_x, hit_w): (f32, f32)) -> (f32, f32, f32, f32) {
    (hit_x, PLOT_H, hit_w, SEEK_Y - PLOT_H)
}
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

/// A track block's class: the person's in the accent, outlined when its
/// energy is not known, marked when the track can't be fetched to render,
/// faded when it is one of Stelly's far from the vibe.
fn block_class(known: bool, unplayable: bool, mine: bool, off_vibe: bool) -> String {
    let mut class = "prep-block".to_string();
    for (on, word) in [(mine, " mine"), (!known, " unknown"), (unplayable, " unplayable"), (off_vibe, " off-vibe")] {
        if on {
            class.push_str(word);
        }
    }
    class
}

/// The smallest and largest a track's star is drawn, by radius.
const STAR_MIN: f32 = 2.5;
const STAR_MAX: f32 = 9.0;
/// The widest a block can be and still go unnamed on the night: past it
/// there is room for its title beside its star.
const NAMED_FROM: f32 = 90.0;

/// A track drawn as a star: where it sits, as high as its energy and in the
/// middle of the time it plays, and how big, by its energy too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Star {
    pub x: f32,
    pub y: f32,
    pub r: f32,
}

/// The star of `block`.
pub fn star(block: &Block) -> Star {
    let energy = (block.h / ENERGY_H).clamp(0.0, 1.0);
    Star { x: block.x + block.w / 2.0, y: PLOT_H - block.h, r: STAR_MIN + (STAR_MAX - STAR_MIN) * energy }
}

/// The line drawn between the stars of a transition's two tracks, from and
/// to, when both are on the night.
pub fn link(blocks: &[Block], bar: &Bar) -> Option<(Star, Star)> {
    let of = |track: i64| blocks.iter().find(|block| block.track == track).map(star);
    Some((of(bar.from)?, of(bar.to)?))
}

/// About how wide a star's name is drawn, a character at a time.
const NAME_CHAR_W: f32 = 7.0;

/// Where a star's name starts, `x` but kept inside a drawing `width` wide.
fn label_x(x: f32, name: &str, width: f32) -> f32 {
    let w = name.chars().count() as f32 * NAME_CHAR_W;
    x.min(width - w - 4.0).max(2.0)
}

/// Where a star's name goes, as the y of its baseline: under the star or
/// over it, whichever box, `w` wide from `x`, the fewest of the `others`
/// stars fall in; under it on a tie, where the chart is emptier.
fn label_y(lit: Star, x: f32, w: f32, others: &[Star]) -> f32 {
    let under = lit.y + lit.r + 13.0;
    let over = lit.y - lit.r - 5.0;
    let in_box = |base: f32| {
        others
            .iter()
            .filter(|other| **other != lit)
            .filter(|other| other.x + other.r > x && other.x - other.r < x + w && other.y + other.r > base - 11.0 && other.y - other.r < base + 3.0)
            .count()
    };
    if over > 10.0 && in_box(over) < in_box(under) { over } else { under }
}

/// Whether a track's title is written beside its star: always for the
/// person's own, one that can't play or the one chosen; else only when its
/// block is wide enough, zoomed in.
fn named(mine: bool, unplayable: bool, picked: bool, w: f32) -> bool {
    mine || unplayable || picked || w >= NAMED_FROM
}

#[component]
pub(crate) fn Timeline(
    laid: Layout,
    names: HashMap<i64, String>,
    now_x: Option<f32>,
    chosen: Option<i64>,
    picked: Option<i64>,
    curve: Option<Curve>,
    /// The tracks that can't be fetched to render, marked.
    #[props(default)]
    unplayable: Vec<i64>,
    /// Stelly's picks far from the vibe, marked.
    #[props(default)]
    off_vibe: Vec<i64>,
    /// The set's notes, flagged at their minutes.
    #[props(default)]
    notes: Vec<NoteMark>,
    /// The set whose playhead is drawn while it is rehearsed, see
    /// `Playhead`, which alone redraws as it moves.
    #[props(default)]
    rehearsed: Option<i64>,
    /// Whether the curve's handles are drawn to drag.
    #[props(default)]
    shaping: bool,
    /// Whether blocks can be dragged to a new time, the night drafted
    /// again around them, and tracks dragged from elsewhere let go on it.
    #[props(default = true)]
    moving: bool,
    /// Whether a click chooses a transition or a block's card.
    #[props(default = true)]
    choosing: bool,
    /// Whether what a click chooses opens in Check, from a step with no
    /// editor of its own (Build).
    #[props(default)]
    checking: bool,
) -> Element {
    // None in the player, where the night is only drawn.
    let prepping = try_use_context::<Prepping>();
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
    // The block being dragged: its track, where the pointer went down on
    // screen, and how far it has gone.
    let can_move = moving;
    let mut moving = use_signal(|| None::<(i64, f64, f32)>);
    // A block let go somewhere new, drawn there until the redraft lands;
    // and whether that redraft has been seen under way, so the block goes
    // back to the set's own drawing once it is over, whatever it decided.
    let mut landing = use_signal(|| None::<Landing>);
    let mut landing_seen = use_signal(|| false);
    let drafting_now = prepping.is_some_and(|prepping| prepping.drafting.read().is_some());
    use_effect(use_reactive!(|drafting_now| {
        if drafting_now {
            if landing.peek().is_some() {
                landing_seen.set(true);
            }
        } else if *landing_seen.peek() {
            landing.set(None);
            landing_seen.set(false);
        }
    }));
    let drafts = laid.slot_seconds.is_some() && curve.is_some();
    let tracks: Vec<i64> = laid.blocks.iter().map(|block| block.track).collect();
    // A track dragged from elsewhere, weighed at every gap of the set once
    // a drag, as the queue weighs its own.
    let dragged = DRAG.read().clone().filter(|_| can_move);
    let weighing = dragged.as_ref().map(|drag| (drag.id, drag.track_id));
    let spots = drop_spots(&tracks);
    let asked = spots.clone();
    let fits = use_resource(use_reactive!(|weighing, asked| async move {
        let (_, track) = weighing?;
        Some(match backend().mix_fits(track, asked.clone()).await {
            Ok(Some(found)) => Fits::Known(asked.into_iter().zip(found).collect::<HashMap<MixSpot, MixBridge>>()),
            Ok(None) => Fits::Unanalysed,
            Err(_) => Fits::Failed,
        })
    }));
    let fits = fits.read().clone().flatten().unwrap_or(Fits::Asking);
    let markers: Vec<(usize, f32, Marker)> = match &dragged {
        Some(drag) => spots.iter().enumerate().map(|(at, spot)| (at, laid.gap_x(at), drop_marker(drag, &tracks, *spot, &fits))).collect(),
        None => Vec::new(),
    };
    let dropping = held.clone();
    let mut let_go = move || {
        let Some((track, _, dx)) = moving.take() else { return };
        match let_go_as(dx, can_move, choosing) {
            LetGo::Nothing => return,
            LetGo::Card => {
                *BLOCK.write() = Some(track);
                *CHOSEN.write() = None;
                if checking {
                    *STEP.write() = Some(Step::Check);
                }
                return;
            }
            LetGo::Move => {}
        }
        if let Some(block) = dropping.blocks.iter().find(|block| block.track == track) {
            if drafts {
                landing.set(Some(Landing { track, from_x: block.x, dx }));
                landing_seen.set(false);
            }
            if let Some(prepping) = prepping {
                prepping.edit_then_draft(moved(&dropping, track, block.x + dx));
            }
        }
    };
    // Letting go of a handle that was not moved changes nothing.
    let mut moved = use_signal(|| false);
    let mut release = move || {
        let Some((_, dragged)) = dragging.take() else { return };
        origin.set(None);
        if let Some(prepping) = prepping.filter(|_| moved()) {
            prepping.edit(SetEdit::Curve { curve: Some(dragged) });
        }
    };

    rsx! {
        svg {
            class: format!(
                "prep-night{}{}{}",
                if dragging().is_some() { " dragging" } else { "" },
                if can_move { "" } else { " fixed" },
                if choosing { "" } else { " unchosen" }
            ),
            width: "{width}",
            height: "{HEIGHT}",
            view_box: "0 0 {width} {HEIGHT}",
            onpointermove: move |event| {
                if let Some((track, from, _)) = moving() {
                    let dx = (event.client_coordinates().x - from) as f32;
                    moving.set(Some((track, from, dx)));
                    return;
                }
                let (Some((i, mut curve)), Some((left, top))) = (dragging(), origin()) else { return };
                let at = event.client_coordinates();
                if let Some((along, energy)) = held.curve_point((at.x - left) as f32, (at.y - top) as f32) {
                    curve.set_point(i, along, energy);
                    dragging.set(Some((i, curve)));
                    moved.set(true);
                }
            },
            onpointerup: move |_| {
                let_go();
                release();
            },
            onpointerleave: move |_| {
                moving.set(None);
                release();
            },
            // The hatching of a track that can't be fetched.
            defs {
                pattern { id: "prep-hatch", "patternUnits": "userSpaceOnUse", width: "6", height: "6", "patternTransform": "rotate(45)",
                    line { class: "prep-hatch-line", x1: "0", y1: "0", x2: "0", y2: "6" }
                }
            }
            // The clock.
            line { class: "prep-axis", x1: "0", x2: "{width}", y1: "{PLOT_H}", y2: "{PLOT_H}" }
            for tick in laid.ticks.iter() {
                line { class: "prep-tick", x1: "{tick.x}", x2: "{tick.x}", y1: "{AXIS_Y}", y2: "{AXIS_Y + 4.0}" }
                text { class: "prep-clock", x: "{tick.x + 2.0}", y: "{HEIGHT - 4.0}", "{tick.label}" }
            }
            // The night's grid: a meridian at every mark of the clock.
            for tick in laid.ticks.iter() {
                line { class: "prep-meridian", x1: "{tick.x}", x2: "{tick.x}", y1: "0", y2: "{PLOT_H}" }
            }
            // The constellation: a line between each transition's two
            // stars in its level, a ring on a risky one and on the one
            // chosen. Only drawn: the row under the night takes the clicks.
            for bar in laid.bars.iter() {
                if let Some((from, to)) = link(&laid.blocks, bar) {
                    g {
                        key: "link-{bar.from}-{bar.to}",
                        class: format!(
                            "prep-link {}{}{}",
                            level_class(bar.level),
                            if bar.fine { " fine" } else { "" },
                            if chosen == Some(bar.to) { " chosen" } else { "" }
                        ),
                        line { x1: "{from.x}", y1: "{from.y}", x2: "{to.x}", y2: "{to.y}" }
                        if bar.level == Level::Risky && !bar.fine {
                            circle { class: "prep-ring", cx: "{(from.x + to.x) / 2.0}", cy: "{(from.y + to.y) / 2.0}", r: "10" }
                        }
                        if chosen == Some(bar.to) {
                            circle { class: "prep-ring-chosen", cx: "{(from.x + to.x) / 2.0}", cy: "{(from.y + to.y) / 2.0}", r: "15" }
                        }
                    }
                }
            }
            // The tracks: each a star as high and as big as its energy, its
            // trail as long as it plays; the whole block answers the pointer.
            for block in laid.blocks.iter() {
                g {
                    key: "{block.track}",
                    class: match (picked == Some(block.track), landing_shift(landing(), block.track, block.x).is_some()) {
                        (_, true) => "prep-block-g landing",
                        (true, false) => "prep-block-g picked",
                        (false, false) => "prep-block-g",
                    },
                    transform: match (moving(), landing_shift(landing(), block.track, block.x)) {
                        (Some((track, _, dx)), _) if track == block.track && can_move => format!("translate({dx} 0)"),
                        (_, Some(dx)) => format!("translate({dx} 0)"),
                        _ => String::new(),
                    },
                    onpointerdown: {
                        let track = block.track;
                        move |event: Event<PointerData>| {
                            if !can_move && !choosing {
                                return;
                            }
                            event.stop_propagation();
                            moving.set(Some((track, event.client_coordinates().x, 0.0)));
                        }
                    },
                    {
                        let lit = star(block);
                        let gone = unplayable.contains(&block.track);
                        let class = block_class(block.known, gone, block.mine, off_vibe.contains(&block.track));
                        let top = (lit.y - lit.r - 6.0).max(0.0);
                        rsx! {
                            rect {
                                class: "prep-block-hit",
                                x: "{block.x}",
                                y: "{top}",
                                width: "{block.w}",
                                height: "{PLOT_H - top}",
                                title {
                                    {format!(
                                        "{}{}{}{}{}",
                                        names.get(&block.track).map(String::as_str).unwrap_or("…"),
                                        if gone { " · can't be fetched to render: swap it" } else { "" },
                                        if block.mine { " · yours" } else { " · Stelly's pick" },
                                        if off_vibe.contains(&block.track) { " · off-vibe" } else { "" },
                                        match (can_move, choosing) {
                                            (true, true) => " · drag to move it, click for its card",
                                            (true, false) => " · drag to move it",
                                            (false, true) => " · click for its card",
                                            (false, false) => "",
                                        }
                                    )}
                                }
                            }
                            line { class: "prep-trail {class}", x1: "{block.x + 1.0}", x2: "{(block.x + block.w - 1.0).max(block.x + 1.0)}", y1: "{lit.y}", y2: "{lit.y}" }
                            if block.mine {
                                circle { class: "prep-star-halo", cx: "{lit.x}", cy: "{lit.y}", r: "{lit.r + 4.0}" }
                            }
                            circle { class: "prep-star {class}", cx: "{lit.x}", cy: "{lit.y}", r: "{lit.r}" }
                            if gone {
                                line { class: "prep-cross", x1: "{lit.x - lit.r - 5.0}", x2: "{lit.x + lit.r + 5.0}", y1: "{lit.y}", y2: "{lit.y}" }
                                line { class: "prep-cross", x1: "{lit.x}", x2: "{lit.x}", y1: "{lit.y - lit.r - 5.0}", y2: "{lit.y + lit.r + 5.0}" }
                            }
                        }
                    }
                    if let Some(asked) = block.asked_x {
                        path { class: "prep-asked", d: "M{asked - 4.0},0 L{asked + 4.0},0 L{asked},7 Z",
                            title { "asked to play here" }
                        }
                    }
                }
            }
            // The names, over every star and line so none is hidden: under
            // a star, where the chart is emptier than over the curve.
            for block in laid.blocks.iter() {
                {
                    let lit = star(block);
                    let gone = unplayable.contains(&block.track);
                    let shift = landing_shift(landing(), block.track, block.x).unwrap_or(0.0);
                    let stars: Vec<Star> = laid.blocks.iter().map(star).collect();
                    rsx! {
                        if let Some(name) = names.get(&block.track).filter(|_| named(block.mine, gone, picked == Some(block.track), block.w)) {
                            text {
                                key: "name-{block.track}",
                                class: if gone { "prep-star-name gone" } else { "prep-star-name" },
                                x: "{label_x(lit.x - block.w / 2.0 + 2.0, &fitted(name, block.w.max(NAMED_FROM * 1.6)), width) + shift}",
                                y: "{label_y(lit, label_x(lit.x - block.w / 2.0 + 2.0, &fitted(name, block.w.max(NAMED_FROM * 1.6)), width), fitted(name, block.w.max(NAMED_FROM * 1.6)).chars().count() as f32 * NAME_CHAR_W, &stars)}",
                                "{fitted(name, block.w.max(NAMED_FROM * 1.6))}"
                            }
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
            for (bar, (hit_x, hit_w)) in laid.bars.iter().zip(hit_spans(&laid.bars)) {
                g {
                    key: "{bar.from}-{bar.to}",
                    class: match (chosen == Some(bar.to), bar.fine) {
                        (true, true) => "prep-bar chosen fine",
                        (true, false) => "prep-bar chosen",
                        (false, true) => "prep-bar fine",
                        (false, false) => "prep-bar",
                    },
                    onclick: {
                        let to = bar.to;
                        move |_| {
                            if !choosing {
                                return;
                            }
                            *CHOSEN.write() = Some(to);
                            *BLOCK.write() = None;
                            *SWAPPED.write() = None;
                            if checking {
                                *STEP.write() = Some(Step::Check);
                                super::reveal();
                            }
                        }
                    },
                    title {
                        {match &bar.why {
                            Some(why) => format!("{}: {why}", level_words(bar.level)),
                            None => level_words(bar.level).to_string(),
                        }}
                        {if bar.fine { " · fine as is" } else { "" }}
                    }
                    {
                        let (x, y, w, h) = hit_rect((hit_x, hit_w));
                        let (lane_x, lane_w) = lane_piece((hit_x, hit_w));
                        rsx! {
                            rect { class: "prep-bar-hit", x: "{x}", y: "{y}", width: "{w}", height: "{h}" }
                            rect { class: "prep-bar-line {level_class(bar.level)}", x: "{lane_x}", y: "{LANE_Y}", width: "{lane_w}", height: "{LANE_H}", rx: "2" }
                        }
                    }
                }
            }
            // The notes, flagged at the top.
            for note in notes {
                path {
                    key: "note-{note.id}",
                    class: if note.open { "prep-note open" } else { "prep-note done" },
                    d: "M{note.x},0 L{note.x + 7.0},4 L{note.x},8 Z",
                    title { "{note.title}" }
                }
            }
            // Where rehearsing the set is.
            if let Some(set) = rehearsed {
                Playhead { set, laid: laid.clone() }
            }
            // The curve and its handles.
            if !path.is_empty() {
                path { class: "prep-curve", d: "{path}" }
            }
            if shaping && !path.is_empty() {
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
                            if prepping.is_some_and(|prepping| prepping.drafting.peek().is_some()) {
                                return;
                            }
                            let Some(curve) = start.clone() else { return };
                            dragging.set(Some((handle.i, curve)));
                            moved.set(false);
                            let at = event.client_coordinates();
                            origin.set(Some(drawing_origin((at.x, at.y), (handle.x, handle.y))));
                        },
                        title { "drag to reshape the night; letting go saves the curve" }
                    }
                }
            }
            // While a track is dragged: each gap, glowing by how it fits.
            for (at, x, mark) in markers {
                g { key: "gap-{at}", class: "drop-gap prep-gap {mark.class}", "data-at": "{at}",
                    title { "{mark.label}: {mark.hint}" }
                    rect { x: "{x - 7.0}", y: "{PLOT_H - 26.0}", width: "14", height: "26", rx: "3" }
                }
            }
            if let Some(x) = now_x {
                line { class: "prep-now", x1: "{x}", x2: "{x}", y1: "0", y2: "{AXIS_Y + AXIS_H / 2.0}" }
            }
        }
    }
}


/// Half as wide as the playhead's top, which tells it from the plate's edge.
const PLAYHEAD_W: f32 = 7.0;

/// Where the night is heard now, on set `set`'s `laid` out, while it is
/// rehearsed: on the track playing, as far along as it is. Its own component,
/// so that only it is drawn again as it moves.
#[component]
fn Playhead(set: i64, laid: Layout) -> Element {
    let player = use_context::<crate::ui::player::Player>();
    let x = heard_x(&player.session(), player.position.read().0, set, &laid);
    // Whole at the night's two ends too, where half of it would be cut off.
    let x = x.map(|x| x.clamp(PLAYHEAD_W, (laid.width - PLAYHEAD_W).max(PLAYHEAD_W)));
    rsx! {
        if let Some(x) = x {
            line { class: "prep-playhead", x1: "{x}", x2: "{x}", y1: "4", y2: "{HEIGHT}" }
            path { class: "prep-playhead-top", d: "M {x - PLAYHEAD_W} 3 h {PLAYHEAD_W * 2.0} l {-PLAYHEAD_W} 10 z" }
        }
    }
}

/// See `Playhead`. None for a track that is not on the night: taken out of it
/// since, or put next by hand.
fn heard_x(session: &Session, position: f64, set: i64, laid: &Layout) -> Option<f32> {
    session.rehearsal.as_ref().filter(|rehearsal| rehearsal.set == Some(set))?;
    let track = session.current()?.id;
    let block = laid.blocks.iter().find(|block| block.track == track)?;
    let along = session.length(session.index).filter(|length| *length > 0.0).map_or(0.0, |length| (position / length).clamp(0.0, 1.0) as f32);
    Some(block.x + block.w * along)
}

/// Over a night `laid` out: pressed, `at` is given the second of it there. All
/// of it when `whole`, else the strip of the clock, the rest being pressed for
/// something else.
#[component]
pub fn Press(laid: Layout, #[props(default)] whole: bool, at: EventHandler<f64>) -> Element {
    let top = if whole { 0.0 } else { SEEK_Y };
    let per_second = f64::from(laid.per_second.max(f32::MIN_POSITIVE));
    rsx! {
        div {
            class: if whole { "night-press" } else { "night-press strip" },
            title: "Rehearse from here",
            style: "top: {top}px; height: {HEIGHT - top}px; width: {laid.width}px",
            onclick: move |event: Event<MouseData>| at.call(event.element_coordinates().x.max(0.0) / per_second),
        }
    }
}

/// How tall Live's strip of the night is drawn.
const STRIP_H: f32 = 64.0;

/// The open set's night as a thin strip for Live: every track a star along
/// the clock, as high and as big as its energy, the transitions a line in
/// their level with a ring on a risky one, what has played dimmed, and the
/// playhead at the clock while the set plays. Only drawn, never clicked.
#[component]
pub(crate) fn NightStrip(doc: SetDoc) -> Element {
    let night = super::use_night(&doc, true);
    let laid = night.laid.clone();
    let width = laid.width.max(1.0);
    // While this set plays, the playhead follows what plays, along its
    // track's block, whatever the clock says; else the clock's, in its slot.
    let player = use_context::<crate::ui::player::Player>();
    let playing = player.set.read().as_ref().is_some_and(|set| set.id == doc.id && !set.ended);
    let position = player.position.read().0;
    let heard = playing
        .then(|| player.session().current().cloned())
        .flatten()
        .and_then(|track| {
            let block = laid.blocks.iter().find(|block| block.track == track.id)?;
            let along = track.duration.filter(|length| *length > 0).map_or(0.0, |length| (position / length as f64).clamp(0.0, 1.0) as f32);
            Some(block.x + block.w * along)
        });
    let y = |block: &Block| STRIP_H - 18.0 - (block.h / ENERGY_H).clamp(0.0, 1.0) * (STRIP_H - 28.0);
    let at = |block: &Block| (block.x + block.w / 2.0, y(block), 1.5 + 4.0 * (block.h / ENERGY_H).clamp(0.0, 1.0));
    let now = heard.or(night.now_x);
    let played = move |x: f32| now.is_some_and(|now| x < now);
    rsx! {
        super::NightScroll { width: night.width, fit: true,
            svg { class: "night-strip", width: "{width}", height: "{STRIP_H}", view_box: "0 0 {width} {STRIP_H}",
                for bar in laid.bars.iter() {
                    if let (Some(from), Some(to)) = (laid.blocks.iter().find(|block| block.track == bar.from), laid.blocks.iter().find(|block| block.track == bar.to)) {
                        {
                            let ((x1, y1, _), (x2, y2, _)) = (at(from), at(to));
                            rsx! {
                                g { key: "{bar.from}-{bar.to}", class: format!("prep-link {}{}", level_class(bar.level), if bar.fine { " fine" } else { "" }),
                                    line { x1: "{x1}", y1: "{y1}", x2: "{x2}", y2: "{y2}" }
                                    if bar.level == Level::Risky && !bar.fine {
                                        circle { class: "prep-ring", cx: "{(x1 + x2) / 2.0}", cy: "{(y1 + y2) / 2.0}", r: "6" }
                                    }
                                }
                            }
                        }
                    }
                }
                for block in laid.blocks.iter() {
                    {
                        let (x, cy, r) = at(block);
                        let gone = night.unplayable.contains(&block.track);
                        let class = format!("{}{}", block_class(block.known, gone, block.mine, false).replace("prep-block", "prep-star"), if played(x) { " played" } else { "" });
                        rsx! { circle { key: "{block.track}", class, cx: "{x}", cy: "{cy}", r: "{r}" } }
                    }
                }
                // The clock along its edge, as an atlas labels its neatline.
                for tick in laid.ticks.iter() {
                    line { class: "night-strip-tick", x1: "{tick.x}", x2: "{tick.x}", y1: "{STRIP_H - 17.0}", y2: "{STRIP_H - 14.0}" }
                    text { class: "night-strip-clock", x: "{(tick.x + 2.0).min(width - 30.0)}", y: "{STRIP_H - 3.0}", "{tick.label}" }
                }
                if let Some(x) = now {
                    line { class: "night-strip-now", x1: "{x}", x2: "{x}", y1: "2", y2: "{STRIP_H - 2.0}" }
                    text { class: "night-strip-at", x: "{(x + 4.0).min(width - 34.0)}", y: "11", {super::editor::at_words(&doc, laid.minute_at(x))} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// A transition is drawn in the row under the blocks, its span a gap
    /// short, and answers a click there and down the clock's strip, never
    /// over the blocks.
    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn a_transition_is_drawn_and_clicked_under_the_blocks() {
        assert_eq!(lane_piece((88.0, 24.0)), (89.0, 22.0));
        assert_eq!(lane_piece((99.0, 6.0)), (99.0, BAR_W), "never narrower than a bar");
        assert_eq!(hit_rect((88.0, 24.0)), (88.0, PLOT_H, 24.0, SEEK_Y - PLOT_H));
        assert!(SEEK_Y > LANE_Y + LANE_H + 4.0 && SEEK_Y < HEIGHT, "a near miss below a transition is still the transition");
        assert!(LANE_Y >= PLOT_H && LANE_Y + LANE_H <= AXIS_Y && AXIS_Y + AXIS_H == HEIGHT);
    }

    /// A track's star stands at the middle of its time, as high as its
    /// energy, and grows with it; a transition's line joins its two stars.
    #[test]
    fn a_track_is_a_star_and_a_transition_a_line_between_two() {
        let block = |track: i64, x: f32, h: f32| Block { track, x, w: 40.0, h, mine: false, open: true, known: true, asked_x: None };
        let low = star(&block(1, 0.0, 0.0));
        let high = star(&block(2, 40.0, ENERGY_H));
        assert_eq!((low.x, low.y, low.r), (20.0, PLOT_H, STAR_MIN));
        assert_eq!((high.x, high.y, high.r), (60.0, PLOT_H - ENERGY_H, STAR_MAX));
        assert!(high.y - high.r > 0.0, "the brightest star stays inside the plate");
        let blocks = [block(1, 0.0, 0.0), block(2, 40.0, ENERGY_H)];
        let bar = |from: i64, to: i64| Bar { from, to, x: 38.0, level: Level::Risky, why: None, seam: false, fine: false };
        assert_eq!(link(&blocks, &bar(1, 2)), Some((low, high)));
        assert_eq!(link(&blocks, &bar(1, 9)), None, "a track not on the night");
    }

    /// A name goes over its star when under it is crowded, else under.
    #[test]
    fn a_name_goes_where_fewer_stars_are() {
        let lit = Star { x: 100.0, y: 80.0, r: 5.0 };
        assert_eq!(label_y(lit, 98.0, 60.0, &[lit]), 98.0, "nothing near: under");
        let below = Star { x: 120.0, y: 96.0, r: 6.0 };
        assert_eq!(label_y(lit, 98.0, 60.0, &[lit, below]), 70.0, "a star under the name: over");
        let high = Star { x: 100.0, y: 12.0, r: 5.0 };
        assert_eq!(label_y(high, 98.0, 60.0, &[high, Star { x: 110.0, y: 30.0, r: 6.0 }]), 30.0, "no room over the top of the plate: under");
    }

    /// Titles go beside the stars that need one, and the rest only zoomed in.
    #[test]
    fn only_the_stars_that_matter_are_named_on_the_whole_night() {
        assert!(named(true, false, false, 10.0), "the person's own");
        assert!(named(false, true, false, 10.0), "one that can't play");
        assert!(named(false, false, true, 10.0), "the one chosen");
        assert!(!named(false, false, false, 10.0));
        assert!(named(false, false, false, NAMED_FROM));
    }

    /// A block is drawn as the person's or Stelly's, and a track that can't
    /// be fetched apart, whatever else it is.
    #[test]
    fn a_block_is_drawn_as_mine_or_stellys_and_unplayable_apart() {
        assert_eq!(block_class(true, false, false, false), "prep-block");
        assert_eq!(block_class(true, false, true, false), "prep-block mine");
        assert_eq!(block_class(false, true, true, false), "prep-block mine unknown unplayable");
        assert_eq!(block_class(true, true, false, false), "prep-block unplayable");
        assert_eq!(block_class(true, false, false, true), "prep-block off-vibe");
    }

    use super::super::layout::{layout, Zoom};
    use super::super::tests::{set, Fake};
    use super::super::undo::{edit_with_undo, PrepUndo};
    use super::*;
    use crate::api::MixWay;
    use stelly_core::sets::{starts, CrateEntry, SetDoc, SetTrack};

    #[test]
    fn a_handle_pressed_says_where_the_drawing_is_on_screen() {
        // A handle drawn at (300, 40) in the drawing, pressed at (328, 258)
        // on screen: the drawing's corner is at (28, 218), whatever the
        // drawing is scrolled to.
        assert_eq!(drawing_origin((328.0, 258.0), (300.0, 40.0)), (28.0, 218.0));
        // A move to (328, 288) is then 30 lower in the drawing.
        let (left, top) = drawing_origin((328.0, 258.0), (300.0, 40.0));
        assert_eq!(((328.0 - left) as f32, (288.0 - top) as f32), (300.0, 70.0));
    }

    #[test]
    fn a_block_let_go_stays_where_it_was_dropped_until_the_redraft_is_over() {
        // Dropped 120 px left of where it was drawn at 500: shown there,
        // even when the edit itself moves it a little (the ways around it
        // are planned again before the redraft starts)…
        let landing = Some(Landing { track: 7, from_x: 500.0, dx: -120.0 });
        assert_eq!(landing_shift(landing, 7, 500.0), Some(-120.0));
        assert_eq!(landing_shift(landing, 7, 488.0), Some(-108.0));
        // …another track is not moved, nor anything once the redraft is
        // over and the landing forgotten.
        assert_eq!(landing_shift(landing, 8, 500.0), None);
        assert_eq!(landing_shift(None, 7, 500.0), None);
    }

    #[tokio::test]
    async fn dragging_a_block_makes_an_anchor_at_the_new_time() {
        let ids = [1, 2, 3, 4];
        let doc = SetDoc {
            tracks: ids.iter().map(|&id| SetTrack { id, open: true, ..SetTrack::default() }).collect(),
            lengths: vec![Some(240.0); 4],
            ..set()
        };
        let laid = layout(&doc, &starts(&doc), &|_| Some(0.5), Zoom::Night, 1800.0);
        // Three hours across 1800 px: ten pixels a minute. Block 3 starts at
        // minute 8; dragged 300 px on, it is asked for minute 38.
        let block = &laid.blocks[2];
        assert!((block.x - 80.0).abs() < 0.01);
        let edit = moved(&laid, 3, block.x + 300.0);
        assert_eq!(edit, SetEdit::Move { track: 3, to_minute: 38 });
        // Dragged before the start, it is asked for the start.
        assert_eq!(moved(&laid, 3, -50.0), SetEdit::Move { track: 3, to_minute: 0 });

        let store = Fake::new(doc.clone());
        let (edited, said) = edit_with_undo(&store, &mut PrepUndo::default(), &doc, vec![edit]).await;
        assert_eq!(said, None);
        let row = &edited.tracks[2];
        assert_eq!((row.asked_at, row.mine), (Some(38), true));
        assert_eq!(edited.crate_tracks, vec![CrateEntry { track: 3, anchor: Some(38) }]);
        // The block shows where it was asked to play, beside where it starts.
        let again = layout(&edited, &starts(&edited), &|_| Some(0.5), Zoom::Night, 1800.0);
        assert_eq!(again.blocks[2].asked_x, Some(again.x_at(38.0 * 60.0)));
    }

    #[test]
    fn a_dragged_track_glows_on_the_sets_gaps() {
        let spots = drop_spots(&[1, 2]);
        assert_eq!(
            spots,
            vec![MixSpot { from: None, to: Some(1) }, MixSpot { from: Some(1), to: Some(2) }, MixSpot { from: Some(2), to: None }]
        );
        let drag = Drag { id: 1, track_id: 9, track: None, queued: true, fits: Fits::Asking, opened_queue: false };
        let way = |score| MixWay { score, ..MixWay::default() };
        let fits = Fits::Known([(spots[1], MixBridge { track_id: 9, into: Some(way(0.8)), out: Some(way(0.8)), score: 0.8 })].into());
        // The queue holding it does not matter: the set does not.
        assert_eq!(drop_marker(&drag, &[1, 2], spots[1], &fits).class, "good");
        assert_eq!(drop_marker(&drag, &[1, 2], spots[2], &fits).label, "cut");
        assert_eq!(drop_marker(&drag, &[1, 9], spots[1], &fits).label, "in the set");
    }

    /// Brief's night is only for shaping: there a block neither moves nor
    /// shows its card; Build's moves but has no card to show.
    #[test]
    fn a_block_let_go_moves_or_shows_its_card_only_where_the_step_allows() {
        assert_eq!(let_go_as(1.0, true, true), LetGo::Card);
        assert_eq!(let_go_as(30.0, true, true), LetGo::Move);
        assert_eq!(let_go_as(-30.0, true, false), LetGo::Move);
        assert_eq!(let_go_as(1.0, true, false), LetGo::Nothing);
        assert_eq!(let_go_as(1.0, false, false), LetGo::Nothing);
        assert_eq!(let_go_as(30.0, false, false), LetGo::Nothing);
        assert_eq!(let_go_as(30.0, false, true), LetGo::Nothing);
    }

    #[test]
    fn a_title_is_cut_to_its_block() {
        assert_eq!(fitted("Spirit Estuary", 20.0), "");
        assert_eq!(fitted("Spirit Estuary", 200.0), "Spirit Estuary");
        assert_eq!(fitted("Spirit Estuary", 48.0), "Spirit…");
    }

    #[test]
    fn a_note_past_the_night_is_marked_at_its_edge() {
        use stelly_core::sets::Note;
        let doc = SetDoc { tracks: [1, 2].map(|id| SetTrack { id, open: true, ..SetTrack::default() }).to_vec(), lengths: vec![Some(240.0); 2], ..set() };
        let laid = layout(&doc, &starts(&doc), &|_| Some(0.5), Zoom::Night, 1800.0);
        let notes = [
            Note { id: 1, minute: 30, text: Some("muddy".into()), done: false },
            Note { id: 2, minute: 9_000, text: None, done: true },
        ];
        let marks = note_marks(&notes, &laid);
        assert_eq!(marks[0], NoteMark { id: 1, x: laid.x_at(1800.0), open: true, title: "muddy".into() });
        assert_eq!((marks[1].x, marks[1].open, marks[1].title.as_str()), (laid.width, false, "a note"));
    }
}
