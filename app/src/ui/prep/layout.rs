//! Where everything on Prep's timeline of the night goes, worked out apart
//! from drawing it so it can be tested: each track a block along the clock,
//! as wide as it plays and as tall as its energy, the person's in the accent; each
//! transition a piece of the row under the blocks, coloured by its level; the
//! curve's handles; and the clock under it all. A set with a slot counts
//! from its start time; one without, a former saved mix, from 0:00.

use stelly_core::mixing::{level, level_why, CutWhy, Level};
use stelly_core::sets::{last_plays_for, silences, Curve, SetDoc, Shape};

/// Where the blocks stand, the night's floor.
pub const PLOT_H: f32 = 200.0;
/// Room kept over the highest energy, so its star and title stay inside.
const TOP_PAD: f32 = 22.0;
/// How tall a block of the highest energy is.
pub const ENERGY_H: f32 = PLOT_H - TOP_PAD;
/// The transitions' row under the blocks: where it starts, and how tall.
pub const LANE_Y: f32 = PLOT_H + 4.0;
pub const LANE_H: f32 = 8.0;
/// The clock's strip under the transitions: where it starts, how tall.
pub const AXIS_Y: f32 = LANE_Y + LANE_H + 4.0;
pub const AXIS_H: f32 = 22.0;
/// Where a click on the clock's strip seeks while listening: under the
/// transitions' reach, so a click that just misses a transition does not
/// move the playhead.
pub const SEEK_Y: f32 = AXIS_Y + 8.0;
/// The whole drawing's height.
pub const HEIGHT: f32 = AXIS_Y + AXIS_H;
/// How wide a transition's bar is drawn, whatever the zoom.
pub const BAR_W: f32 = 6.0;
/// How far apart the clock's labels are at least.
const TICK_APART: f32 = 64.0;
/// The tick steps offered, in minutes.
const TICK_STEPS: [u32; 9] = [1, 2, 5, 10, 15, 30, 60, 120, 240];
/// How tall a block whose energy is not known yet is drawn.
const UNKNOWN_ENERGY: f32 = 0.15;
/// How many points the curve is drawn through.
const CURVE_SAMPLES: usize = 96;

/// How much of the night the timeline shows across its width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zoom {
    /// All of it, without scrolling sideways.
    Night,
    /// About this many minutes, scrolling sideways for the rest.
    Minutes(u32),
}

/// A track of the set, along the clock.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub track: i64,
    pub x: f32,
    pub w: f32,
    /// As tall as its energy, out of `ENERGY_H`.
    pub h: f32,
    /// The person's own, in the accent; Stelly's are plain.
    pub mine: bool,
    /// A new draft may swap it.
    pub open: bool,
    /// Whether its energy is known; if not it is drawn low and outlined.
    pub known: bool,
    /// Where it was asked to play, for an anchor.
    pub asked_x: Option<f32>,
}

/// A transition, between the block of `from` and the one of `to`.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub from: i64,
    pub to: i64,
    /// Its left edge; it is `BAR_W` wide, centred where `to` comes in.
    pub x: f32,
    pub level: Level,
    /// Why it is only ok or risky, when something says.
    pub why: Option<String>,
    /// A new run starts at `to`: the set is split here.
    pub seam: bool,
    /// The user called it fine as is: drawn faint, and stepped over.
    pub fine: bool,
}

/// Closer than this, in pixels, two transition bars run together and can't
/// be told apart to tap.
pub const BARS_APART: f32 = 8.0;
/// A timeline narrower than this is a phone's.
pub const NARROW: f32 = 640.0;

/// The zoom Prep opens on for a night whose bars, laid out whole at
/// `width`, are `bars`: on a narrow screen, an hour at a time when any two
/// would run together, else the whole night.
pub fn first_zoom(bars: &[Bar], width: f32) -> Zoom {
    let crowded = bars.windows(2).any(|pair| (pair[1].x - pair[0].x).abs() < BARS_APART);
    if crowded && width < NARROW {
        Zoom::Minutes(60)
    } else {
        Zoom::Night
    }
}

/// The track the next risky transition after the one into `from` goes
/// into, `forward` or back, round from the last to the first; from none,
/// the first, or back, the last; one called fine is stepped over. `None`
/// when none is risky.
pub fn step_risky(bars: &[Bar], from: Option<i64>, forward: bool) -> Option<i64> {
    let risky: Vec<(usize, i64)> = bars.iter().enumerate().filter(|(_, bar)| bar.level == Level::Risky && !bar.fine).map(|(i, bar)| (i, bar.to)).collect();
    let at = from.and_then(|to| bars.iter().position(|bar| bar.to == to));
    let found = match (at, forward) {
        (None, true) => risky.first(),
        (None, false) => risky.last(),
        (Some(at), true) => risky.iter().find(|(i, _)| *i > at).or(risky.first()),
        (Some(at), false) => risky.iter().rev().find(|(i, _)| *i < at).or(risky.last()),
    };
    found.map(|(_, to)| *to)
}

/// How far either side of its middle a transition answers a click at most.
pub const HIT_HALF: f32 = 12.0;

/// Where each of `bars` answers a click, its left edge and width: up to
/// `HIT_HALF` either side of its middle, but only halfway to a neighbour's,
/// so a click goes to the nearest; never narrower than it is drawn.
pub fn hit_spans(bars: &[Bar]) -> Vec<(f32, f32)> {
    let mid = |bar: &Bar| bar.x + BAR_W / 2.0;
    (0..bars.len())
        .map(|i| {
            let here = mid(&bars[i]);
            let left = i.checked_sub(1).map_or(HIT_HALF, |before| ((here - mid(&bars[before])) / 2.0).min(HIT_HALF));
            let right = bars.get(i + 1).map_or(HIT_HALF, |after| ((mid(after) - here) / 2.0).min(HIT_HALF));
            let (left, right) = (left.max(BAR_W / 2.0), right.max(BAR_W / 2.0));
            (here - left, left + right)
        })
        .collect()
}

/// One of the curve's handles, `i` in its points.
#[derive(Clone, Debug, PartialEq)]
pub struct Handle {
    pub i: usize,
    pub x: f32,
    pub y: f32,
}

/// A label on the clock.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub x: f32,
    pub label: String,
}

/// The timeline, laid out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// How wide the drawing is: the width given at the whole-night zoom.
    pub width: f32,
    /// Pixels a second of the night takes.
    pub per_second: f32,
    /// The slot's length in seconds, when the set has one.
    pub slot_seconds: Option<f64>,
    pub blocks: Vec<Block>,
    pub bars: Vec<Bar>,
    /// Empty without a slot or a curve, which are drafted to.
    pub handles: Vec<Handle>,
    /// The curve as an SVG path, empty when there is none to draw.
    pub curve: String,
    pub ticks: Vec<Tick>,
}

impl Layout {
    /// Where `seconds` into the set is drawn.
    pub fn x_at(&self, seconds: f64) -> f32 {
        (seconds * f64::from(self.per_second)) as f32
    }

    /// The minute into the set at `x` of the drawing, never before the
    /// start: where a block dragged there is asked to play.
    pub fn minute_at(&self, x: f32) -> u32 {
        (f64::from(x.max(0.0)) / f64::from(self.per_second.max(f32::MIN_POSITIVE)) / 60.0).round() as u32
    }

    /// Where the gap before row `at` is drawn: the start of the block
    /// there, or the end of the last after it.
    pub fn gap_x(&self, at: usize) -> f32 {
        match (self.blocks.get(at), self.blocks.last()) {
            (Some(block), _) => block.x,
            (None, Some(last)) => last.x + last.w,
            (None, None) => 0.0,
        }
    }

    /// The place in the slot (0..1) and the energy (0..1) a point of the
    /// drawing stands for, for dragging a handle; `None` without a slot.
    pub fn curve_point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let slot = self.slot_seconds?;
        let along = f64::from(x) / f64::from(self.per_second) / slot;
        Some(((along as f32).clamp(0.0, 1.0), ((PLOT_H - y) / ENERGY_H).clamp(0.0, 1.0)))
    }
}

/// What choosing a track on the timeline opens under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    /// The editor of the transition into the track, by the track.
    Transition(i64),
    /// The track's card.
    Card(i64),
    Nothing,
}

/// Choosing `track` of `doc` to swap it: the transition into it, whose
/// editor offers a swap, or the card of the first track, which has none
/// into it; nothing for a track not in the set.
pub fn focus_on(doc: &SetDoc, track: i64) -> Focus {
    match doc.tracks.iter().position(|row| row.id == track) {
        Some(0) => Focus::Card(track),
        Some(_) => Focus::Transition(track),
        None => Focus::Nothing,
    }
}

/// Lays the set out: `starts` from `sets::starts`, `energy` each
/// track's, when known, across `width` pixels at the whole-night zoom.
pub fn layout(
    doc: &SetDoc,
    starts: &[f64],
    energy: &dyn Fn(i64) -> Option<f32>,
    zoom: Zoom,
    width: f32,
) -> Layout {
    let count = doc.tracks.len().min(starts.len());
    let end_of = |i: usize| starts.get(i + 1).copied().unwrap_or_else(|| starts[i] + last_plays_for(doc));
    let played = if count == 0 { 0.0 } else { end_of(count - 1) };
    let slot_seconds = doc.slot.as_ref().map(|slot| f64::from(slot.length()) * 60.0);
    // The night is the slot, or the set's own length without one; a set
    // running past its slot widens it, so the whole of it still fits.
    let night = slot_seconds.unwrap_or(0.0).max(played).max(60.0);
    let width = width.max(1.0);
    let fit = f64::from(width) / night;
    let per_second = match zoom {
        Zoom::Night => fit,
        Zoom::Minutes(minutes) => (f64::from(width) / (f64::from(minutes.max(1)) * 60.0)).max(fit),
    };
    let x = |seconds: f64| (seconds * per_second) as f32;

    let blocks = (0..count)
        .map(|i| {
            let row = &doc.tracks[i];
            let known = energy(row.id);
            Block {
                track: row.id,
                x: x(starts[i]),
                w: (x(end_of(i)) - x(starts[i]) - 1.0).max(1.0),
                h: known.unwrap_or(UNKNOWN_ENERGY).clamp(0.0, 1.0) * ENERGY_H,
                mine: doc.is_mine(row.id),
                open: row.open,
                known: known.is_some(),
                asked_x: row.asked_at.map(|minute| x(f64::from(minute) * 60.0)),
            }
        })
        .collect();

    let silences = silences(doc);
    let bars = (1..count)
        .map(|i| {
            let (from, to) = (doc.tracks[i - 1].id, doc.tracks[i].id);
            let way = doc.plan.ways.iter().find(|way| way.to == to);
            // Without a way the two are cut into each other.
            let cut = way.is_none().then_some(CutWhy::Unknown);
            Bar {
                from,
                to,
                x: (x(starts[i]) - BAR_W / 2.0).max(0.0),
                level: level(way, cut),
                why: match silences.iter().find(|silence| (silence.0, silence.1) == (from, to)) {
                    Some((_, _, seconds)) => Some(format!("not mixed, {}", silence_words(*seconds))),
                    None => level_why(way, cut),
                },
                seam: doc.seams.contains(&i),
                fine: doc.is_fine(from, to),
            }
        })
        .collect();

    let (handles, curve) = match (slot_seconds, &doc.curve) {
        (Some(slot), Some(curve)) => curve_marks(curve, slot, per_second as f32),
        _ => (Vec::new(), String::new()),
    };

    Layout {
        width: x(night),
        per_second: per_second as f32,
        slot_seconds,
        blocks,
        bars,
        handles,
        curve,
        ticks: ticks(doc.slot.as_ref().map(|slot| u32::from(slot.start)), night, per_second),
    }
}

/// A silence left at a cut, in words: "3 s of silence here".
pub fn silence_words(seconds: f64) -> String {
    format!("{seconds:.0} s of silence here")
}

/// A curve's handles and its line as an SVG path, over a slot of
/// `slot` seconds at `per_second` pixels a second.
pub fn curve_marks(curve: &Curve, slot: f64, per_second: f32) -> (Vec<Handle>, String) {
    let x = |along: f32| (f64::from(along) * slot * f64::from(per_second)) as f32;
    let y = |energy: f32| PLOT_H - energy.clamp(0.0, 1.0) * ENERGY_H;
    let handles = curve.points.iter().enumerate().map(|(i, &(along, energy))| Handle { i, x: x(along), y: y(energy) }).collect();
    let path = (0..=CURVE_SAMPLES)
        .map(|step| {
            let along = step as f32 / CURVE_SAMPLES as f32;
            let command = if step == 0 { 'M' } else { 'L' };
            format!("{command}{:.1},{:.1}", x(along), y(curve.at(along)))
        })
        .collect::<Vec<_>>()
        .join(" ");
    (handles, path)
}

/// The clock under the night, a label at least `TICK_APART` from the next:
/// clock times from `start` (minutes after midnight), or the time into the
/// set from 0:00 without one. Ticks fall on round times of the clock.
fn ticks(start: Option<u32>, night: f64, per_second: f64) -> Vec<Tick> {
    let step = TICK_STEPS
        .into_iter()
        .find(|&step| f64::from(step) * 60.0 * per_second >= f64::from(TICK_APART))
        .unwrap_or(TICK_STEPS[TICK_STEPS.len() - 1]);
    let offset = start.unwrap_or(0);
    let first = (step - offset % step) % step;
    let minutes = (night / 60.0).floor() as u32;
    (first..=minutes)
        .step_by(step as usize)
        .map(|minute| Tick {
            x: (f64::from(minute) * 60.0 * per_second) as f32,
            label: match start {
                Some(start) => clock((start + minute) % (24 * 60)),
                None => format!("{}:{:02}", minute / 60, minute % 60),
            },
        })
        .collect()
}

/// A time of day, minutes after midnight, as "23:00".
pub fn clock(minute: u32) -> String {
    let minute = minute % (24 * 60);
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// The shape a curve is, when it is still one of the presets.
pub fn shape_of(curve: &Curve) -> Option<Shape> {
    Shape::ALL.into_iter().find(|&shape| Curve::preset(shape) == *curve)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a narrow screen, a night whose transition bars would crowd
    /// together opens an hour at a time; a wide one, or a short night,
    /// opens whole.
    #[test]
    fn a_crowded_narrow_night_opens_an_hour_at_a_time() {
        let bars = |xs: &[f32]| -> Vec<Bar> { xs.iter().map(|&x| Bar { from: 0, to: 1, x, level: Level::Ok, why: None, seam: false, fine: false }).collect() };
        let crowded = bars(&[10.0, 16.0, 30.0]);
        let spaced = bars(&[10.0, 30.0, 50.0]);
        assert_eq!(first_zoom(&crowded, 360.0), Zoom::Minutes(60));
        assert_eq!(first_zoom(&spaced, 360.0), Zoom::Night);
        assert_eq!(first_zoom(&crowded, 1000.0), Zoom::Night, "not on a wide screen");
        assert_eq!(first_zoom(&[], 360.0), Zoom::Night);
    }

    fn levelled(levels: &[Level]) -> Vec<Bar> {
        levels.iter().enumerate().map(|(i, &level)| Bar { from: i as i64, to: i as i64 + 1, x: i as f32 * 20.0, level, why: None, seam: false, fine: false }).collect()
    }

    /// ‹ and › go from risky transition to risky transition, by the track
    /// each goes into, round from the last to the first.
    #[test]
    fn stepping_goes_from_risky_to_risky() {
        use Level::{Ok, Risky, Smooth};
        // Into 1 smooth, 2 risky, 3 ok, 4 risky.
        let bars = levelled(&[Smooth, Risky, Ok, Risky]);
        assert_eq!(step_risky(&bars, None, true), Some(2), "nothing chosen: the first");
        assert_eq!(step_risky(&bars, None, false), Some(4), "nothing chosen, back: the last");
        assert_eq!(step_risky(&bars, Some(2), true), Some(4));
        assert_eq!(step_risky(&bars, Some(4), true), Some(2), "round to the first");
        assert_eq!(step_risky(&bars, Some(2), false), Some(4), "round to the last");
        assert_eq!(step_risky(&bars, Some(3), true), Some(4), "from one that is not risky");
        assert_eq!(step_risky(&bars, Some(3), false), Some(2));
        assert_eq!(step_risky(&levelled(&[Smooth, Ok]), None, true), None);
    }

    /// A transition answers a click to halfway to the next, wider than it
    /// is drawn but never over its neighbour's.
    #[test]
    fn a_transition_answers_clicks_halfway_to_its_neighbours() {
        let bar = |x: f32| Bar { from: 0, to: 1, x, level: Level::Ok, why: None, seam: false, fine: false };
        // Centres at 13, 19 and 103.
        let spans = hit_spans(&[bar(10.0), bar(16.0), bar(100.0)]);
        assert_eq!(spans[0], (13.0 - HIT_HALF, HIT_HALF + 3.0));
        assert_eq!(spans[1], (16.0, 3.0 + HIT_HALF));
        assert_eq!(spans[2], (103.0 - HIT_HALF, 2.0 * HIT_HALF));
        // Never narrower than it is drawn.
        let spans = hit_spans(&[bar(10.0), bar(10.0)]);
        assert!(spans.iter().all(|(_, w)| *w >= BAR_W));
    }
    use stelly_core::api::{MixPlan, MixWay};
    use stelly_core::sets::{risky_transitions, starts, CrateEntry, SetTrack, Slot};

    /// A set of `count` tracks of four minutes each, mixed into each other
    /// a minute before the end, the even ones the person's.
    fn set(count: usize, slot: Option<Slot>) -> SetDoc {
        let ids: Vec<i64> = (1..=count as i64).collect();
        let tracks = ids.iter().map(|&id| SetTrack { id, mine: id % 2 == 0, open: id % 2 == 1, asked_at: None }).collect();
        let ways = ids[1..].iter().map(|&to| way(to, 0.7)).collect();
        SetDoc {
            id: 1,
            name: "Saturday".into(),
            curve: slot.as_ref().map(|_| Curve::preset(Shape::WarmUpPeakClose)),
            slot,
            plan: MixPlan { tracks: ids.clone(), ways, ..MixPlan::default() },
            lengths: vec![Some(240.0); count],
            tracks,
            ..SetDoc::default()
        }
    }

    fn way(to: i64, score: f64) -> MixWay {
        MixWay { to, score, ratio: 1.0, out_at: (180.0, 210.0), into_at: (0.0, 30.0), ..MixWay::default() }
    }

    fn night() -> Option<Slot> {
        Some(Slot { date: Some("2026-12-19".into()), start: 23 * 60, end: 2 * 60, utc_offset: 60 })
    }

    fn laid(doc: &SetDoc, zoom: Zoom, width: f32) -> Layout {
        layout(doc, &starts(doc), &|id| Some(id as f32 / 100.0), zoom, width)
    }

    #[test]
    fn the_night_fits_the_width() {
        // Three hours, 41 tracks of three minutes each: all of it in 1600 px.
        let doc = set(41, night());
        let night = laid(&doc, Zoom::Night, 1600.0);
        assert_eq!(night.blocks.len(), 41);
        assert!(night.width <= 1600.0);
        assert!(night.blocks.iter().all(|block| block.x >= 0.0 && block.x + block.w <= 1600.0));
        // The slot is the night: three hours across the width.
        assert!((night.x_at(3.0 * 3600.0) - 1600.0).abs() < 0.5);
        assert_eq!(night.ticks.first().map(|tick| tick.label.as_str()), Some("23:00"));
        assert!(night.ticks.iter().any(|tick| tick.label == "00:00"), "the clock goes past midnight");
        assert!(night.ticks.windows(2).all(|pair| pair[1].x - pair[0].x >= TICK_APART));
        // Twenty minutes across the width: the night scrolls sideways.
        let close = laid(&doc, Zoom::Minutes(20), 1600.0);
        assert!((close.x_at(20.0 * 60.0) - 1600.0).abs() < 0.5);
        assert!(close.width > 1600.0 * 8.0);
        // Blocks follow each other without overlapping.
        assert!(night.blocks.windows(2).all(|pair| pair[0].x + pair[0].w <= pair[1].x + 0.01));
    }

    /// A track that can't be fetched is chosen on the timeline by the
    /// transition into it, whose editor offers to swap it; the first, with
    /// none into it, by its card.
    #[test]
    fn a_track_to_swap_is_chosen_by_the_way_into_it() {
        let doc = set(4, night());
        assert_eq!(focus_on(&doc, 3), Focus::Transition(3));
        assert_eq!(focus_on(&doc, 1), Focus::Card(1));
        assert_eq!(focus_on(&doc, 9), Focus::Nothing, "not in the set");
    }

    #[test]
    fn block_height_follows_energy_and_mine_is_solid() {
        let doc = set(4, night());
        let night = layout(&doc, &starts(&doc), &|id| (id != 3).then_some(id as f32 / 4.0), Zoom::Night, 1600.0);
        let [one, two, three, four] = &night.blocks[..] else { panic!("four blocks") };
        assert!((one.h - ENERGY_H / 4.0).abs() < 0.01);
        assert!((four.h - ENERGY_H).abs() < 0.01);
        assert!(two.h < four.h);
        assert!(!three.known && three.h < one.h, "an unknown energy is drawn low");
        assert!(two.mine && !one.mine);
        assert!(one.open && !two.open);
        // A wider block plays longer.
        assert!((one.w - night.x_at(180.0)).abs() < 1.5);
    }

    #[test]
    fn bars_take_their_level() {
        let mut doc = set(4, night());
        doc.plan.ways = vec![way(2, 0.8), MixWay { key_steps: Some(5), ..way(3, 0.2) }];
        let night = laid(&doc, Zoom::Night, 1600.0);
        let [two, three, four] = &night.bars[..] else { panic!("three bars") };
        assert_eq!((two.from, two.to, two.level, two.why.as_deref()), (1, 2, Level::Smooth, None));
        assert_eq!((three.level, three.why.as_deref()), (Level::Risky, Some("key clash")));
        // No way into it: a cut, risky, saying so.
        assert_eq!((four.level, four.why.as_deref()), (Level::Risky, Some("no way to mix")));
        // Each bar is centred where its track comes in.
        let block = &night.blocks[1];
        assert!((two.x + BAR_W / 2.0 - block.x).abs() < 0.01);
    }

    #[test]
    fn a_seam_is_drawn_where_a_long_set_splits() {
        let mut doc = set(70, night());
        doc.seams = vec![35];
        let night = laid(&doc, Zoom::Night, 1600.0);
        let seams: Vec<i64> = night.bars.iter().filter(|bar| bar.seam).map(|bar| bar.to).collect();
        assert_eq!(seams, vec![doc.tracks[35].id]);
        // Seventy tracks run past the slot: the night widens to hold them,
        // and still fits.
        assert!(night.blocks.iter().all(|block| block.x + block.w <= 1600.0 + 0.01));
    }

    #[test]
    fn a_set_without_a_slot_lays_out_from_zero() {
        let doc = set(5, None);
        let night = laid(&doc, Zoom::Night, 1000.0);
        assert_eq!(night.blocks[0].x, 0.0);
        assert_eq!(night.ticks.first().map(|tick| tick.label.as_str()), Some("0:00"));
        assert!(night.handles.is_empty() && night.curve.is_empty(), "no curve to draw or drag");
        assert_eq!(night.slot_seconds, None);
        assert_eq!(night.curve_point(10.0, 10.0), None);
        // The set's own length is the night.
        let end = night.blocks.last().map(|block| block.x + block.w).unwrap();
        assert!(end > 990.0 && end <= 1000.0);
    }

    #[test]
    fn handles_sit_on_the_curve_and_map_back() {
        let doc = set(41, night());
        let night = laid(&doc, Zoom::Night, 1600.0);
        let curve = doc.curve.clone().unwrap();
        assert_eq!(night.handles.len(), curve.points.len());
        for (handle, &(at, energy)) in night.handles.iter().zip(&curve.points) {
            let (back_at, back_energy) = night.curve_point(handle.x, handle.y).unwrap();
            assert!((back_at - at).abs() < 1e-3 && (back_energy - energy).abs() < 1e-3);
        }
        assert!(night.curve.starts_with('M'));
        assert_eq!(shape_of(&curve), Some(Shape::WarmUpPeakClose));
    }

    #[test]
    fn an_anchor_shows_where_it_was_asked_to_play() {
        let mut doc = set(6, night());
        doc.tracks[3].asked_at = Some(30);
        let night = laid(&doc, Zoom::Night, 1600.0);
        assert_eq!(night.blocks[3].asked_x, Some(night.x_at(30.0 * 60.0)));
        assert_eq!(night.blocks[2].asked_x, None);
    }

    #[test]
    fn fine_transitions_are_drawn_apart_and_stepped_over() {
        let mut doc = set(4, night());
        doc.plan.ways = vec![way(2, 0.2), way(3, 0.2), way(4, 0.8)];
        doc.fine = vec![(2, 3)];
        let laid = laid(&doc, Zoom::Night, 1600.0);
        assert_eq!(
            laid.bars.iter().map(|bar| (bar.to, bar.level, bar.fine)).collect::<Vec<_>>(),
            vec![(2, Level::Risky, false), (3, Level::Risky, true), (4, Level::Smooth, false)]
        );
        assert_eq!(step_risky(&laid.bars, Some(2), true), Some(2), "the fine one is passed over");
    }

    #[test]
    fn a_crate_track_the_build_placed_is_drawn_as_mine() {
        let mut doc = set(4, night());
        doc.crate_tracks = vec![CrateEntry { track: 1, anchor: None }];
        let laid = laid(&doc, Zoom::Night, 1600.0);
        assert_eq!(laid.blocks.iter().map(|b| b.mine).collect::<Vec<_>>(), [true, true, false, true]);
    }

    /// The bars the timeline calls risky and the transitions core lists as
    /// risky are the same ones, since both go through `mixing::level`.
    #[test]
    fn the_timeline_and_core_agree_which_transitions_are_risky() {
        let mut doc = set(6, night());
        // 2 smooth, 3 risky by score, 4 a key clash, 5 no way (a cut), 6 ok.
        doc.plan.ways = vec![way(2, 0.8), way(3, 0.2), MixWay { key_steps: Some(5), ..way(4, 0.7) }, way(6, 0.5)];
        let laid = laid(&doc, Zoom::Night, 1600.0);
        let drawn: Vec<(i64, i64)> = laid.bars.iter().filter(|bar| bar.level == Level::Risky).map(|bar| (bar.from, bar.to)).collect();
        assert!(!drawn.is_empty());
        assert_eq!(drawn, risky_transitions(&doc));
    }
}
