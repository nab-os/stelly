//! What the space looks like from above: how crowded it is around each
//! track, and the regions it falls into. Worked out once per build of the
//! space, over the manifest's weighting, and kept next to it in `atlas.bin`.
//!
//! Crowding is what keeps radio out of the busy middle. In a space of this
//! many dimensions a few tracks sit close to a great many others, so a walk
//! that always takes the nearest one keeps landing on them: on the 182k
//! track space, 45% of a radio's picks came from the most crowded tenth.
//! Taking a share of each track's crowding off its similarity (CSLS, from
//! cross-lingual word retrieval) spreads the picks out.
//!
//! The regions are what an excursion is aimed by: k-means over the space,
//! a few hundred tracks to a region, each one a place a listener has been to
//! or has not.
//!
//! Both are measured under the manifest's weights only. Another weighting
//! moves the distances, but crowding stays a fair guess at where the space
//! is dense, and redoing a minute's work per slider position is not worth it.

use crate::space::{dot, dots, WeightedSpace};
use anyhow::{Context, Result};
use std::io::Write;
use std::path::Path;

/// How many nearest tracks a track's crowding is the mean similarity to.
pub const CROWD_K: usize = 10;

/// About this many tracks to a region, and at most this many regions: a
/// region an excursion walks around in should hold more than one list's
/// worth, and the regions should be fine enough that a listener's
/// favourites do not already touch all of them.
const TRACKS_PER_REGION: usize = 400;
const MAX_REGIONS: usize = 512;
/// k-means stops here even when some rows are still changing region.
const KMEANS_ROUNDS: usize = 16;

const MAGIC: &[u8; 8] = b"ATLAS-1\n";

pub struct Atlas {
    /// The space's `built_at`, which says what this was worked out from.
    pub built_at: String,
    /// Per row, its mean similarity to its `CROWD_K` nearest rows, other
    /// releases of its own recording left out.
    pub crowding: Vec<f32>,
    /// Per row, its region.
    pub region: Vec<u16>,
    /// Each region's centre, a unit vector in the manifest's weighting,
    /// `n_regions` rows of `n_dims`.
    pub centroids: Vec<f32>,
    pub n_regions: usize,
    pub n_dims: usize,
}

impl Atlas {
    /// Work both out over `space`, which should be the manifest's
    /// weighting. `twins` gives the other releases of a row's recording,
    /// which sit on top of it and would make every reissued song look
    /// crowded. About a minute on 182k tracks, over `threads` threads.
    pub fn build<'a>(space: &WeightedSpace, built_at: &str, twins: impl Fn(usize) -> &'a [usize] + Sync, threads: usize) -> Self {
        let threads = threads.max(1);
        let crowding = crowding(space, &twins, threads);
        let (region, centroids, n_regions) = regions(space, threads);
        Atlas {
            built_at: built_at.to_string(),
            crowding,
            region,
            centroids,
            n_regions,
            n_dims: space.n_dims,
        }
    }

    pub fn centroid(&self, r: usize) -> &[f32] {
        &self.centroids[r * self.n_dims..(r + 1) * self.n_dims]
    }

    /// Read `path`, if it is there and was worked out from this build of a
    /// space of this shape. Anything else is `None`, and is built again.
    pub fn load(path: &Path, built_at: &str, n_tracks: usize, n_dims: usize) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let mut at = 0usize;
        let mut take = |n: usize| -> Option<&[u8]> {
            let part = bytes.get(at..at + n)?;
            at += n;
            Some(part)
        };
        let u64_at = |part: &[u8]| u64::from_le_bytes(part.try_into().unwrap_or([0; 8])) as usize;
        if take(8)? != MAGIC {
            return None;
        }
        let len = u64_at(take(8)?);
        let stamp = std::str::from_utf8(take(len)?).ok()?.to_string();
        let (n, d, k) = (u64_at(take(8)?), u64_at(take(8)?), u64_at(take(8)?));
        if stamp != built_at || n != n_tracks || d != n_dims || k == 0 {
            return None;
        }
        let floats = |part: &[u8]| -> Vec<f32> { part.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let crowding = floats(take(4 * n)?);
        let region: Vec<u16> = take(2 * n)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        let centroids = floats(take(4 * k * d)?);
        if region.iter().any(|&r| r as usize >= k) {
            return None;
        }
        Some(Atlas {
            built_at: stamp,
            crowding,
            region,
            centroids,
            n_regions: k,
            n_dims: d,
        })
    }

    /// Write to `path`, through a file beside it, so a reader never sees half
    /// of one.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut out = Vec::with_capacity(48 + self.built_at.len() + self.crowding.len() * 6 + self.centroids.len() * 4);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(self.built_at.len() as u64).to_le_bytes());
        out.extend_from_slice(self.built_at.as_bytes());
        for n in [self.crowding.len(), self.n_dims, self.n_regions] {
            out.extend_from_slice(&(n as u64).to_le_bytes());
        }
        out.extend(self.crowding.iter().flat_map(|v| v.to_le_bytes()));
        out.extend(self.region.iter().flat_map(|v| v.to_le_bytes()));
        out.extend(self.centroids.iter().flat_map(|v| v.to_le_bytes()));

        let partial = path.with_extension("bin.partial");
        let mut file = std::fs::File::create(&partial).with_context(|| format!("creating {}", partial.display()))?;
        file.write_all(&out)?;
        file.sync_all()?;
        std::fs::rename(&partial, path).with_context(|| format!("renaming {} into place", partial.display()))?;
        Ok(())
    }
}

/// Rows handed to each thread in turn, and how many of them are scanned
/// against one stretch of the space while it is in cache.
const QUERY_BLOCK: usize = 256;
/// Rows of the space scanned at a time: 2048 rows of 81 floats is 650 KB,
/// which stays in a core's cache while a block of queries goes over it.
const TARGET_BLOCK: usize = 2048;

fn crowding<'a>(space: &WeightedSpace, twins: &(impl Fn(usize) -> &'a [usize] + Sync), threads: usize) -> Vec<f32> {
    let n = space.n_tracks;
    let mut out = vec![0.0f32; n];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let parts: Vec<(usize, Vec<f32>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    let mut sims = vec![0.0f32; TARGET_BLOCK];
                    loop {
                        let start = next.fetch_add(QUERY_BLOCK, std::sync::atomic::Ordering::Relaxed);
                        if start >= n {
                            break;
                        }
                        let end = (start + QUERY_BLOCK).min(n);
                        let mut best = vec![[f32::NEG_INFINITY; CROWD_K]; end - start];
                        for from in (0..n).step_by(TARGET_BLOCK) {
                            let to = (from + TARGET_BLOCK).min(n);
                            for (q, best) in (start..end).zip(best.iter_mut()) {
                                let sims = &mut sims[..to - from];
                                dots(space.row(q), sims, |t| space.row(from + t));
                                for skip in std::iter::once(q).chain(twins(q).iter().copied()) {
                                    if (from..to).contains(&skip) {
                                        sims[skip - from] = f32::NEG_INFINITY;
                                    }
                                }
                                let mut low = best.iter().copied().fold(f32::INFINITY, f32::min);
                                for &s in sims.iter() {
                                    if s > low {
                                        low = keep_best(best, s);
                                    }
                                }
                            }
                        }
                        let means = best.iter().map(|best| {
                            let found: Vec<f32> = best.iter().copied().filter(|s| s.is_finite()).collect();
                            if found.is_empty() { 0.0 } else { found.iter().sum::<f32>() / found.len() as f32 }
                        });
                        done.push((start, means.collect::<Vec<f32>>()));
                    }
                    done
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    for (start, means) in parts {
        out[start..start + means.len()].copy_from_slice(&means);
    }
    out
}

/// Put `s` in place of the worst of the `CROWD_K` best, which the caller has
/// seen it beat, and say what the worst is now. Called rarely: the caller
/// keeps the worst to compare against, and most rows do not beat it.
fn keep_best(best: &mut [f32; CROWD_K], s: f32) -> f32 {
    let worst = (0..CROWD_K).min_by(|&a, &b| best[a].total_cmp(&best[b])).expect("CROWD_K is not zero");
    best[worst] = s;
    best.iter().copied().fold(f32::INFINITY, f32::min)
}

/// Spherical k-means: each row to the centre it is most similar to, each
/// centre the normalised mean of its rows. Seeded by k-means++ from a fixed
/// seed, so the same space always divides the same way.
fn regions(space: &WeightedSpace, threads: usize) -> (Vec<u16>, Vec<f32>, usize) {
    let n = space.n_tracks;
    let d = space.n_dims;
    let k = (n / TRACKS_PER_REGION).clamp(1, MAX_REGIONS).min(n.max(1));
    if n == 0 {
        return (Vec::new(), vec![0.0; d], 1);
    }

    // k-means++: each next centre drawn with odds by its distance from the
    // nearest centre so far.
    let mut rng = XorShift(0x9e37_79b9_7f4a_7c15);
    let mut centroids: Vec<f32> = Vec::with_capacity(k * d);
    centroids.extend_from_slice(space.row(rng.below(n)));
    let mut nearest = vec![f32::NEG_INFINITY; n];
    for c in 1..k {
        let last = centroids[(c - 1) * d..c * d].to_vec();
        par_rows(n, threads, &mut nearest, |i, slot| *slot = slot.max(dot(space.row(i), &last)));
        let weights: Vec<f64> = nearest.iter().map(|s| (1.0 - *s as f64).max(0.0)).collect();
        let total: f64 = weights.iter().sum();
        let pick = if total <= 0.0 {
            rng.below(n)
        } else {
            let mut target = rng.unit() * total;
            weights.iter().position(|w| {
                target -= w;
                target <= 0.0
            }).unwrap_or(n - 1)
        };
        centroids.extend_from_slice(space.row(pick));
    }

    let mut region = vec![u16::MAX; n];
    let mut best = vec![0.0f32; n];
    for _ in 0..KMEANS_ROUNDS {
        let mut assigned = vec![(0u16, 0.0f32); n];
        par_rows(n, threads, &mut assigned, |i, slot| {
            let row = space.row(i);
            let mut top = (0u16, f32::NEG_INFINITY);
            for c in 0..k {
                let s = dot(row, &centroids[c * d..(c + 1) * d]);
                if s > top.1 {
                    top = (c as u16, s);
                }
            }
            *slot = top;
        });
        let changed = assigned.iter().zip(&region).filter(|((r, _), old)| r != *old).count();
        for (i, (r, s)) in assigned.into_iter().enumerate() {
            region[i] = r;
            best[i] = s;
        }

        let mut sums = vec![0.0f64; k * d];
        let mut counts = vec![0usize; k];
        for (i, &r) in region.iter().enumerate() {
            let r = r as usize;
            counts[r] += 1;
            for (sum, v) in sums[r * d..(r + 1) * d].iter_mut().zip(space.row(i)) {
                *sum += *v as f64;
            }
        }
        // An empty region restarts at the row its own region fits worst.
        let mut loners: Vec<usize> = (0..n).collect();
        loners.sort_by(|&a, &b| best[a].total_cmp(&best[b]).then(a.cmp(&b)));
        let mut loners = loners.into_iter();
        for c in 0..k {
            let centre = &mut centroids[c * d..(c + 1) * d];
            if counts[c] == 0 {
                if let Some(i) = loners.next() {
                    centre.copy_from_slice(space.row(i));
                }
                continue;
            }
            let sum = &sums[c * d..(c + 1) * d];
            let norm = sum.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
            for (out, v) in centre.iter_mut().zip(sum) {
                *out = (v / norm) as f32;
            }
        }
        if changed == 0 {
            break;
        }
    }
    (region, centroids, k)
}

/// `f(i, &mut out[i])` for every row, the rows split over `threads`.
fn par_rows<T: Send>(n: usize, threads: usize, out: &mut [T], f: impl Fn(usize, &mut T) + Sync) {
    let chunk = n.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (part, slots) in out.chunks_mut(chunk).enumerate() {
            let f = &f;
            scope.spawn(move || {
                for (j, slot) in slots.iter_mut().enumerate() {
                    f(part * chunk + j, slot);
                }
            });
        }
    });
}

/// A small fixed-seed generator: the regions have to come out the same
/// every time the same space is divided.
struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Points on a unit circle: a tight bunch of five, and five spread wide.
    fn circle(degrees: &[f32]) -> WeightedSpace {
        let unit = degrees.iter().flat_map(|a| [a.to_radians().cos(), a.to_radians().sin()]).collect();
        WeightedSpace {
            unit,
            n_tracks: degrees.len(),
            n_dims: 2,
            scale: vec![1.0, 1.0],
        }
    }

    const BUNCHED_AND_SPREAD: [f32; 22] = [
        0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5, 5.0, //
        60.0, 80.0, 100.0, 120.0, 140.0, 160.0, 180.0, 200.0, 220.0, 240.0, 260.0,
    ];

    #[test]
    fn the_bunch_is_more_crowded_than_the_spread() {
        let space = circle(&BUNCHED_AND_SPREAD);
        let atlas = Atlas::build(&space, "t", |_| &[], 3);
        let bunch = atlas.crowding[..11].iter().cloned().fold(f32::INFINITY, f32::min);
        let spread = atlas.crowding[11..].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        assert!(bunch > spread, "bunch {bunch} spread {spread}");
    }

    /// A row's other release sits on top of it: counted, it would make the
    /// row look as crowded as can be.
    #[test]
    fn other_releases_do_not_count_as_crowd() {
        let space = circle(&[0.0, 0.0, 90.0, 180.0, 270.0, 45.0, 135.0, 225.0, 315.0, 20.0, 200.0, 300.0]);
        let twins: Vec<Vec<usize>> = (0..12).map(|i| match i {
            0 => vec![1],
            1 => vec![0],
            _ => vec![],
        }).collect();
        let with = Atlas::build(&space, "t", |_| &[], 1);
        let without = Atlas::build(&space, "t", |i| &twins[i], 1);
        assert!(without.crowding[0] < with.crowding[0]);
    }

    #[test]
    fn the_same_on_any_number_of_threads() {
        let degrees: Vec<f32> = (0..900).map(|i| (i as f32 * 37.0) % 360.0 + i as f32 * 0.001).collect();
        let space = circle(&degrees);
        let one = Atlas::build(&space, "t", |_| &[], 1);
        let four = Atlas::build(&space, "t", |_| &[], 4);
        assert_eq!(one.crowding, four.crowding);
        assert_eq!(one.region, four.region);
        assert_eq!(one.n_regions, 2);
    }

    #[test]
    fn saved_and_loaded_it_is_the_same() {
        let space = circle(&BUNCHED_AND_SPREAD);
        let atlas = Atlas::build(&space, "2026-11-15", |_| &[], 2);
        let dir = std::env::temp_dir().join(format!("stelly-atlas-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("atlas.bin");
        atlas.save(&path).unwrap();

        let back = Atlas::load(&path, "2026-11-15", 22, 2).expect("loads");
        assert_eq!(back.crowding, atlas.crowding);
        assert_eq!(back.region, atlas.region);
        assert_eq!(back.centroids, atlas.centroids);
        assert!(Atlas::load(&path, "another build", 22, 2).is_none());
        assert!(Atlas::load(&path, "2026-11-15", 23, 2).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
