//! The DJ view's shape strip, under the timeline: for each of its tracks the
//! tempo it plays at, its own in the title, its Camelot key, and its energy,
//! where it sits among the space's tracks from 0 to 1, as a bar.
//!
//! Above it, how far the run the track playing is in has pulled it off its
//! own tempo, when that is half a percent or more, with *back to native*,
//! see `mix_edit::back_to_native`.

use super::dj::session_of;
use super::dj_ways::{session_now, tell, tempo_track};
use super::generate::Generator;
use super::mix_edit::{back_to_native, native_gap};
use super::player::Player;
use crate::api::MixBrief;
use crate::backend::backend;
use dioxus::prelude::*;
use std::sync::Mutex;

/// How far off its own tempo, in percent either way, the track playing is
/// said to be, and offered back to it.
const DRIFT_SHOWN: f64 = 0.5;

/// How many tracks' briefs are kept.
const KEPT: usize = 200;

/// The last few hundred briefs asked for, newest last. A track whose tempo
/// or energy is not known is not kept, so that it is asked again once it
/// has been analysed, or the space built.
static BRIEFS: Mutex<Vec<MixBrief>> = Mutex::new(Vec::new());

/// The briefs of `ids`, those not kept asked for at once.
async fn briefs_of(ids: Vec<i64>) -> Vec<MixBrief> {
    let mut found: Vec<MixBrief> = {
        let kept = BRIEFS.lock().unwrap_or_else(|e| e.into_inner());
        kept.iter().filter(|brief| ids.contains(&brief.track_id)).cloned().collect()
    };
    let missing: Vec<i64> = ids.into_iter().filter(|id| !found.iter().any(|brief| brief.track_id == *id)).collect();
    if missing.is_empty() {
        return found;
    }
    let asked = backend().mix_briefs(missing).await.unwrap_or_default();
    keep(&mut BRIEFS.lock().unwrap_or_else(|e| e.into_inner()), &asked);
    found.extend(asked);
    found
}

/// Keep the briefs of `asked` whose tempo and energy are known in `kept`,
/// in place of any older ones of the same tracks, the last `KEPT` of them.
fn keep(kept: &mut Vec<MixBrief>, asked: &[MixBrief]) {
    for brief in asked.iter().filter(|brief| brief.bpm.is_some() && brief.energy.is_some()) {
        kept.retain(|known| known.track_id != brief.track_id);
        kept.push(brief.clone());
    }
    let over = kept.len().saturating_sub(KEPT);
    kept.drain(..over);
}

/// One track's cell of the strip: its own tempo, the tempo it plays at, its
/// key and its energy, each `None` when the server does not know it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub bpm: Option<f64>,
    pub plays_at: Option<f64>,
    pub camelot: Option<String>,
    pub energy: Option<f32>,
}

/// `tempo` moved by octaves to within a tritone of `own`, as stelly-mix's
/// planner folds a tempo ratio: a 174 track in a run at 87 plays at 174, not
/// at 87. Halved or doubled rather than divided, so that a half time comes
/// out exact. A tempo that is none, of or to zero, is left as it is.
fn folded(tempo: f64, own: f64) -> f64 {
    if !(tempo.is_finite() && own.is_finite() && tempo > 0.0 && own > 0.0) {
        return tempo;
    }
    let mut tempo = tempo;
    while tempo / own > std::f64::consts::SQRT_2 {
        tempo /= 2.0;
    }
    while tempo / own < std::f64::consts::FRAC_1_SQRT_2 {
        tempo *= 2.0;
    }
    tempo
}

/// The cells of the strip for the tracks `rows`, by their briefs, the track
/// at `i` playing at `tempo_of_run(i)`, its run's tempo, folded to the
/// nearest octave of its own, or at its own when that is `None`.
pub fn shape_of(rows: &[i64], briefs: &[MixBrief], tempo_of_run: impl Fn(usize) -> Option<f64>) -> Vec<Shape> {
    rows.iter()
        .enumerate()
        .map(|(i, id)| {
            let Some(brief) = briefs.iter().find(|brief| brief.track_id == *id) else {
                return Shape::default();
            };
            let plays_at = brief.bpm.map(|own| tempo_of_run(i).map_or(own, |run| folded(run, own)));
            Shape { bpm: brief.bpm, plays_at, camelot: brief.camelot.clone(), energy: brief.energy }
        })
        .collect()
}

/// How far `plays_at` is from `own_bpm`, in percent of it, signed: faster
/// is above zero.
pub fn drift(own_bpm: f64, plays_at: f64) -> f64 {
    (plays_at / own_bpm - 1.0) * 100.0
}

/// A tempo, as the strip shows it.
fn bpm(tempo: f64) -> String {
    format!("{tempo:.0}")
}

/// What is said of the track playing at `drift` percent off its own tempo,
/// when it is far enough off to say.
pub fn drift_line(drift: f64) -> Option<String> {
    (drift.abs() >= DRIFT_SHOWN).then(|| format!("playing at {drift:+.1} % of its own tempo"))
}

/// The strip under the timeline, for its rows `from..to`, the first the
/// track playing, and above it the playing track's drift with *back to
/// native*.
#[component]
pub fn ShapeStrip(from: usize, to: usize) -> Element {
    let player = use_context::<Player>();
    let session = session_of(player);
    let to = to.min(session.queue.len()).max(from);
    let rows: Vec<i64> = session.queue.get(from..to).unwrap_or_default().iter().map(|track| track.id).collect();
    let anchors: Vec<Option<i64>> = (from..to).map(|row| tempo_track(&session, row)).collect();
    let mut asked: Vec<i64> = rows.iter().copied().chain(anchors.iter().flatten().copied()).collect();
    asked.sort_unstable();
    asked.dedup();
    let briefs = use_resource(use_reactive!(|asked| async move { briefs_of(asked).await }));
    let briefs = briefs.read().clone().unwrap_or_default();
    let tempo = |id: i64| briefs.iter().find(|brief| brief.track_id == id).and_then(|brief| brief.bpm);
    let shapes = shape_of(&rows, &briefs, |i| anchors[i].and_then(tempo));
    let playing = shapes.first().and_then(|shape| Some(drift(shape.bpm?, shape.plays_at?))).and_then(drift_line);

    rsx! {
        div { class: "dj-shape",
            if let Some(line) = playing {
                Drift { line }
            }
            ol { class: "dj-shape-strip",
                for (id, shape) in rows.iter().zip(shapes) {
                    ShapeCell { key: "{id}", shape }
                }
            }
        }
    }
}

/// One track's cell: the tempo it plays at, its own in the title, its key,
/// and its energy as a bar.
#[component]
fn ShapeCell(shape: Shape) -> Element {
    let tempo = shape.plays_at.map_or_else(|| "–".to_string(), bpm);
    let title = match (shape.bpm, shape.plays_at) {
        (Some(own), Some(at)) if bpm(own) != bpm(at) => format!("plays at {} BPM, its own {}", bpm(at), bpm(own)),
        (Some(own), _) => format!("plays at its own {} BPM", bpm(own)),
        _ => "its tempo is not known: analyse it for mixing".to_string(),
    };
    let key = shape.camelot.clone().unwrap_or_else(|| "–".into());
    let energy = shape.energy.map(|energy| energy.clamp(0.0, 1.0));
    let energy_title = energy.map_or_else(|| "its energy is not known".to_string(), |energy| format!("energy {energy:.2}, from 0 to 1 among the library's tracks"));
    let width = energy.map_or(0.0, |energy| energy * 100.0);
    rsx! {
        li { class: "dj-shape-cell",
            span { class: "dj-shape-bpm", title: "{title}", "{tempo}" }
            span { class: "dj-shape-key", title: "its key, in Camelot", "{key}" }
            span { class: "dj-shape-energy", title: "{energy_title}",
                span { class: "dj-shape-energy-fill", style: "width: {width}%" }
            }
        }
    }
}

/// How far the track playing is off its own tempo, and *back to native*:
/// greyed out, saying why, when the run cannot be ended soon enough to
/// matter; else its title says which track it cuts into.
#[component]
fn Drift(line: String) -> Element {
    let player = use_context::<Player>();
    let generator = use_context::<Generator>();
    let mut pressing = use_signal(|| false);
    let session = session_of(player);
    let index = session.index;
    let gap = native_gap(&session, index);
    let busy = *generator.busy.read() || pressing();
    let title = match &gap {
        Err(why) => why.clone(),
        Ok(_) if busy => "an edit is under way".into(),
        Ok(gap) => {
            let at = &session.queue[*gap];
            let next = &session.queue[*gap + 1];
            format!("end the run after {} and cut into {}, which plays on at its own tempo", at.title, next.title)
        }
    };
    let near = session.queue.get(index).and_then(|track| session.group_of(track.id)).map_or(0, |group| group.id);
    rsx! {
        div { class: "dj-drift",
            span { class: "muted", "{line}" }
            button {
                class: "chip",
                title: "{title}",
                disabled: gap.is_err() || busy,
                onclick: move |_| {
                    pressing.set(true);
                    spawn(async move {
                        let row = session_now(player).index;
                        if let Err(message) = back_to_native(player, row).await {
                            tell(Some(generator), near, message);
                        }
                        pressing.set(false);
                    });
                },
                "back to native"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brief_is_kept_only_once_its_tempo_and_energy_are_known() {
        let mut kept = vec![brief(1, 120.0, "8A", 0.5)];
        let unmeasured = MixBrief { energy: None, ..brief(2, 124.0, "9A", 0.0) };
        let unanalysed = MixBrief { bpm: None, ..brief(3, 0.0, "1A", 0.4) };
        keep(&mut kept, &[unmeasured, unanalysed, brief(1, 121.0, "8A", 0.6), brief(4, 128.0, "10A", 0.7)]);
        assert_eq!(kept, vec![brief(1, 121.0, "8A", 0.6), brief(4, 128.0, "10A", 0.7)], "2 and 3 asked again");
        let many: Vec<MixBrief> = (10..10 + KEPT as i64 + 5).map(|id| brief(id, 120.0, "8A", 0.5)).collect();
        keep(&mut kept, &many);
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept.last().map(|brief| brief.track_id), many.last().map(|brief| brief.track_id));
    }

    fn brief(track_id: i64, bpm: f64, camelot: &str, energy: f32) -> MixBrief {
        MixBrief { track_id, bpm: Some(bpm), camelot: Some(camelot.into()), energy: Some(energy) }
    }

    #[test]
    fn drift_is_signed_percent() {
        assert!((drift(120.0, 123.72) - 3.1).abs() < 1e-9);
        assert!((drift(125.0, 120.0) + 4.0).abs() < 1e-9);
        assert_eq!(drift(120.0, 120.0), 0.0);
    }

    #[test]
    fn fold_brings_a_ratio_within_a_tritone() {
        assert_eq!(folded(2.0, 1.0), 1.0);
        assert_eq!(folded(0.5, 1.0), 1.0);
        assert!((folded(2.06, 1.0) - 1.03).abs() < 1e-9);
        assert_eq!(folded(1.2, 1.0), 1.2);
        assert_eq!(folded(87.0, 174.0), 174.0);
        assert_eq!(folded(120.0, 0.0), 120.0, "no tempo of its own");
    }

    #[test]
    fn a_track_in_a_run_plays_at_the_runs_tempo() {
        let rows = [1, 2, 3, 4];
        let briefs = [brief(1, 120.0, "8A", 0.4), brief(2, 123.0, "9A", 0.6), brief(3, 62.0, "9B", 0.7), brief(4, 128.0, "10A", 0.9)];
        // 1, 2 and 3 are a run at 1's 120; 4 plays at its own.
        let shapes = shape_of(&rows, &briefs, |i| (i < 3).then_some(120.0));
        let plays: Vec<Option<f64>> = shapes.iter().map(|shape| shape.plays_at).collect();
        assert_eq!(plays, vec![Some(120.0), Some(120.0), Some(60.0), Some(128.0)], "3 at half time, by octaves");
        assert_eq!(shapes[1].bpm, Some(123.0));
        assert_eq!(shapes[1].camelot.as_deref(), Some("9A"));
        assert_eq!(shapes[1].energy, Some(0.6));
    }

    #[test]
    fn drift_is_said_from_half_a_percent() {
        assert_eq!(drift_line(3.1).as_deref(), Some("playing at +3.1 % of its own tempo"));
        assert_eq!(drift_line(-0.5).as_deref(), Some("playing at -0.5 % of its own tempo"));
        assert_eq!(drift_line(0.4), None);
    }

    #[test]
    fn unknown_briefs_leave_cells_empty() {
        let briefs = [MixBrief { track_id: 2, bpm: None, camelot: None, energy: None }];
        let shapes = shape_of(&[1, 2], &briefs, |_| Some(120.0));
        assert_eq!(shapes, vec![Shape::default(), Shape::default()]);
    }
}
