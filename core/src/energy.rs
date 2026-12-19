//! How much energy each track has, and the shapes a wave of it takes.
//!
//! A track's energy is a blend: CLAP's "energetic, intense" against "calm,
//! gentle", how loud it is mastered, how much it grooves, and how fast it
//! goes, as its stelly-mix analysis has it. None of them is enough alone:
//! CLAP's axis is zero-shot and noisy, loudness hears a loud ballad as
//! intense, tempo a slow heavy track as calm. Each is put on one scale by
//! z-scoring it over the space, blended, and the blend ranked, so what a
//! wave aims at is a percentile, 0 the calmest track and 1 the most intense.
//!
//! Not the space's own columns for these, when there is better: build-space
//! scales each track's block to unit length after z-scoring it, so its
//! `mood.energy` is energy against that track's seven other moods, and its
//! `loudness_integrated` loudness against its own dynamics. A track strongly
//! danceable, bright and happy comes out calm.

use crate::api::Shape;
use crate::db::Catalog;
use crate::session::Steer;
use crate::space::Space;

/// The weights: CLAP's energy axis, loudness, groove, tempo.
const ENERGY: f32 = 0.40;
const LOUDNESS: f32 = 0.25;
const GROOVE: f32 = 0.15;

/// The weight of tempo. Taken from the stelly-mix analysis's beat grid,
/// where a track has one. Not the excerpt's tempo the space is built from:
/// against the grid it is right on 61% of tracks, half the tempo on 17%
/// and off by 3:2 on 15%, and outside dance music it is hardly a tempo at
/// all (its median for ambient is 118 BPM). Nor the space's tempo block,
/// which folds every tempo into one octave, so 174 BPM drum and bass sits
/// with 87 BPM downtempo.
const TEMPO: f32 = 0.20;

/// Where a wave starts and how high it goes, as percentiles: the very ends
/// are mostly oddities, silence and noise.
const LOW: f32 = 0.10;
const HIGH: f32 = 0.95;

/// What energy is worked out from, each row-aligned with the space, NaN
/// where a track's is not known.
pub struct Sources<'a> {
    /// BPM, from the stelly-mix grid.
    pub tempo: &'a [f32],
    /// Integrated loudness, LUFS.
    pub loudness: &'a [f32],
    /// CLAP's energy and danceability directions, one end's text embedding
    /// less the other's, as build-space makes them. Without them, the
    /// space's columns stand in.
    pub axes: Option<(&'a [f32], &'a [f32])>,
}

/// Every track's energy, as its percentile in the space.
pub fn energy(space: &Space, catalog: &Catalog, sources: &Sources) -> Vec<f32> {
    let n = space.manifest.n_tracks;
    let column = |block: &str, column: &str| -> Vec<f32> {
        let d = space.manifest.n_dims;
        let raw = space.raw();
        let at = space
            .manifest
            .blocks
            .iter()
            .find(|b| b.name == block)
            .and_then(|b| Some(b.start + b.columns.iter().position(|c| c == column)?));
        (0..n).map(|i| at.map_or(f32::NAN, |at| raw[i * d + at])).collect()
    };
    let clap = catalog.clap.as_deref().filter(|c| c.len() == n * catalog.clap_dims && catalog.clap_dims > 0);
    let axis = |direction: Option<&[f32]>, block: &str, name: &str| -> Vec<f32> {
        match (clap, direction) {
            (Some(clap), Some(direction)) if direction.len() == catalog.clap_dims => clap
                .chunks_exact(catalog.clap_dims)
                .map(|row| {
                    // An all-zero row is a track with no embedding.
                    if row.iter().all(|&v| v == 0.0) { f32::NAN } else { crate::space::dot(row, direction) }
                })
                .collect(),
            _ => column(block, name),
        }
    };
    let loudness = if sources.loudness.iter().any(|v| v.is_finite()) {
        sources.loudness.to_vec()
    } else {
        column("dynamics", "loudness_integrated")
    };
    let tempo = (0..n)
        .map(|i| match sources.tempo.get(i) {
            Some(&bpm) if bpm > 0.0 => bpm.clamp(50.0, 220.0).log2(),
            _ => f32::NAN,
        })
        .collect();
    blend(
        n,
        &[
            (ENERGY, axis(sources.axes.map(|a| a.0), "mood", "energy")),
            (LOUDNESS, loudness),
            (GROOVE, axis(sources.axes.map(|a| a.1), "mood", "danceability")),
            (TEMPO, tempo),
        ],
    )
}

/// Each feature z-scored, an unknown value (NaN) counting as the mean,
/// summed by weight, and ranked into [0, 1]. Ties share their middle rank.
pub fn blend(n: usize, features: &[(f32, Vec<f32>)]) -> Vec<f32> {
    let mut sum = vec![0.0f32; n];
    for (weight, values) in features {
        let known: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
        if known.len() < 2 {
            continue;
        }
        let mean = known.iter().sum::<f32>() / known.len() as f32;
        let std = (known.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / known.len() as f32).sqrt();
        if std <= 1e-9 {
            continue;
        }
        for (s, &v) in sum.iter_mut().zip(values) {
            if v.is_finite() {
                *s += weight * (v - mean) / std;
            }
        }
    }
    percentiles(&sum)
}

/// Each value's rank among `values`, scaled to [0, 1].
pub fn percentiles(values: &[f32]) -> Vec<f32> {
    let n = values.len();
    if n < 2 {
        return vec![0.5; n];
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
    let mut out = vec![0.0f32; n];
    let mut k = 0;
    while k < n {
        let mut end = k;
        while end + 1 < n && values[order[end + 1]] == values[order[k]] {
            end += 1;
        }
        let rank = (k + end) as f32 / 2.0 / (n - 1) as f32;
        for &i in &order[k..=end] {
            out[i] = rank;
        }
        k = end + 1;
    }
    out
}

/// Where `value` falls among `sorted`, in [0, 1].
pub fn rank_in(sorted: &[f32], value: f32) -> f32 {
    if sorted.is_empty() {
        return 0.5;
    }
    let below = sorted.partition_point(|&v| v < value);
    let up_to = sorted.partition_point(|&v| v <= value);
    (below + up_to) as f32 / 2.0 / sorted.len() as f32
}

/// The energy aimed at on each of `count` steps.
pub fn targets(shape: Shape, count: usize) -> Vec<f32> {
    (0..count)
        .map(|k| {
            let t = if count < 2 { 1.0 } else { k as f32 / (count - 1) as f32 };
            target(shape, t)
        })
        .collect()
}

/// The energy aimed at on each of the `count` steps after one at `start`,
/// from step 1: `start` moved 0.1 further per step down for calmer or up for
/// more, kept within 0.02 to 0.98, or `start` itself for hold.
pub fn steered_targets(start: f32, steer: Steer, count: usize) -> Vec<f32> {
    (1..=count)
        .map(|k| {
            let moved = match steer {
                Steer::Calmer => start - STEER_STEP * k as f32,
                Steer::Hold => start,
                Steer::More => start + STEER_STEP * k as f32,
            };
            moved.clamp(STEER_LOW, STEER_HIGH)
        })
        .collect()
}

/// How far a steered walk moves its aim on each track.
pub const STEER_STEP: f32 = 0.1;
const STEER_LOW: f32 = 0.02;
const STEER_HIGH: f32 = 0.98;

/// The energy aimed at `t` of the way along, 0 to 1.
///
/// The second climb goes higher than the first, and the cool-down between
/// them only part of the way back, so the list ends on its peak and its
/// middle is a breather rather than a fresh start.
pub fn target(shape: Shape, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |a: f32, b: f32, u: f32| a + (b - a) * u;
    match shape {
        Shape::Sine => {
            // Through these, eased like a cosine from one to the next.
            const POINTS: [(f32, f32); 4] = [(0.0, LOW), (1.0 / 3.0, 0.75), (2.0 / 3.0, 0.35), (1.0, HIGH)];
            let at = POINTS.windows(2).find(|w| t <= w[1].0).unwrap_or(&POINTS[2..]);
            let u = (t - at[0].0) / (at[1].0 - at[0].0);
            lerp(at[0].1, at[1].1, (1.0 - (std::f32::consts::PI * u).cos()) / 2.0)
        }
        Shape::Saw => {
            if t <= 0.5 {
                lerp(LOW, 0.75, t / 0.5)
            } else {
                lerp(0.30, HIGH, (t - 0.5) / 0.5)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steered_targets_climb_fall_or_hold_and_stay_in_range() {
        use crate::session::Steer;
        let near = |got: Vec<f32>, want: &[f32]| {
            assert_eq!(got.len(), want.len());
            assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5), "{got:?} against {want:?}");
        };
        near(steered_targets(0.5, Steer::More, 3), &[0.6, 0.7, 0.8]);
        near(steered_targets(0.5, Steer::Calmer, 3), &[0.4, 0.3, 0.2]);
        near(steered_targets(0.5, Steer::Hold, 3), &[0.5; 3]);
        near(steered_targets(0.9, Steer::More, 3), &[0.98; 3]);
        near(steered_targets(0.1, Steer::Calmer, 3), &[0.02; 3]);
        assert!(steered_targets(0.5, Steer::More, 0).is_empty());
    }

    #[test]
    fn percentiles_rank_and_share_ties() {
        assert_eq!(percentiles(&[3.0, 1.0, 2.0]), vec![1.0, 0.0, 0.5]);
        assert_eq!(percentiles(&[1.0, 1.0, 2.0]), vec![0.25, 0.25, 1.0]);
    }

    #[test]
    fn a_blend_counts_each_feature_by_its_weight() {
        // The first feature says 0 < 1 < 2, the second, lighter one the
        // opposite; an unknown value sits at the mean.
        let blended = blend(3, &[(0.8, vec![0.0, 1.0, 2.0]), (0.2, vec![2.0, f32::NAN, 0.0])]);
        assert_eq!(blended, vec![0.0, 0.5, 1.0]);
    }

    #[test]
    fn rank_in_places_a_value_among_others() {
        let sorted = [0.1, 0.2, 0.3, 0.4];
        assert_eq!(rank_in(&sorted, 0.0), 0.0);
        assert_eq!(rank_in(&sorted, 0.25), 0.5);
        assert_eq!(rank_in(&sorted, 1.0), 1.0);
    }

    /// Both start calm, end on their peak, cool down in between, and climb
    /// higher the second time.
    #[test]
    fn both_shapes_start_low_and_end_high() {
        for shape in [Shape::Sine, Shape::Saw] {
            let aim = targets(shape, 20);
            let (first, last) = (aim[0], aim[19]);
            assert!((first - LOW).abs() < 1e-6 && (last - HIGH).abs() < 1e-6, "{shape:?}: {aim:?}");
            assert!(aim.iter().all(|&e| e <= last), "{shape:?} peaks at the end: {aim:?}");
            let top = (0..10).max_by(|&a, &b| aim[a].total_cmp(&aim[b])).unwrap();
            let dip = (top..20).min_by(|&a, &b| aim[a].total_cmp(&aim[b])).unwrap();
            assert!(aim[top] > 0.6 && aim[dip] < 0.45 && dip < 19, "{shape:?} cools down: {aim:?}");
        }
    }

    #[test]
    fn the_sine_is_smooth_and_the_saw_drops() {
        let steps = |shape| {
            let aim = targets(shape, 20);
            aim.windows(2).map(|w| w[1] - w[0]).fold(0.0f32, |m, d| m.max(d.abs()))
        };
        assert!(steps(Shape::Sine) < 0.2);
        assert!(steps(Shape::Saw) > 0.35);
    }
}
