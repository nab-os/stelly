//! A mix-analysed track's waveform, for the track page to draw its bars,
//! phrases, sections and drops over: the whole track in `COLUMNS` columns,
//! each its loudest sample and its RMS, a byte apiece.
//!
//! Worked out by the mix worker from the samples it decodes anyway, and kept
//! in `mix_peaks`, apart from `mix`: that table is gigabytes of JSON, and the
//! peaks of every track are a few hundred megabytes at most, read one at a
//! time. A track analysed before peaks were kept gets them the first time
//! they are asked for: its audio is fetched and decoded again here, in the
//! background, and the asking is told to come back.
//!
//! With them, where the music of a track starts and ends, which a set leaves
//! the silence outside of out at its cuts, see `stelly_core::sets::heard`:
//! kept to the hundredth of a second, as a column of the peaks is as wide as
//! the track is long.

use crate::db::Db;
use crate::pipeline::audio;
use crate::provider::Provider;
use anyhow::{bail, Result};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary, Double};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use stelly_core::logbuffer::LogBuffer;
use stelly_core::sets::{at_cuts, heard, Music, SetDoc};

/// Columns across a whole track: a few per beat on a long track, and as many
/// as the track page is wide on a desktop.
pub const COLUMNS: usize = 1000;
/// Whole tracks fetched and decoded at once for their peaks alone. Each holds
/// a decoded track, and someone looking at a page waits on each.
const AT_ONCE: usize = 2;
/// A full track at 320kbps is ~10MB; as long as the mix worker gives it.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// A track whose peaks could not be made is not tried again for this long,
/// so a page left open does not fetch it over and over.
const RETRY_AFTER: Duration = Duration::from_secs(30 * 60);

/// The waveform of `samples`, mono: for each of `COLUMNS` stretches of the
/// track, or one per sample for a track shorter than that, its loudest
/// sample then its RMS, both scaled so the track's loudest sample is 255.
/// Empty for no samples.
pub fn of(samples: &[f32]) -> Vec<u8> {
    let columns = COLUMNS.min(samples.len());
    let mut measured = Vec::with_capacity(columns);
    for c in 0..columns {
        let stretch = &samples[c * samples.len() / columns..(c + 1) * samples.len() / columns];
        let (mut peak, mut energy) = (0f32, 0f64);
        for &s in stretch {
            peak = peak.max(s.abs());
            energy += (s as f64) * (s as f64);
        }
        measured.push((peak, (energy / stretch.len() as f64).sqrt() as f32));
    }
    let top = measured.iter().map(|&(peak, _)| peak).fold(1e-6, f32::max);
    let byte = |v: f32| (v / top * 255.0).round().clamp(0.0, 255.0) as u8;
    measured.into_iter().flat_map(|(peak, rms)| [byte(peak), byte(rms)]).collect()
}

/// What is this far under how loud a track is, dB under its LUFS, is silence:
/// a render brings it to -9 LUFS, and so this to -50 dBFS, under the noise of
/// any room and past what is heard of a natural fade.
const SILENCE: f64 = 41.0;
/// About a phrase, seconds.
const PHRASE: usize = 15;
/// How finely the music's start and end are looked for, seconds.
const WINDOW: f64 = 0.01;

/// Where the music of `samples`, mono at `rate`, starts and ends, seconds.
/// None when they are all silent.
pub fn music_in(samples: &[f32], rate: u32) -> Option<(f64, f64)> {
    let gate = 10f64.powf((loudness(samples, rate)? - SILENCE) / 20.0) as f32;
    let window = ((rate as f64 * WINDOW) as usize).max(1);
    let sounds = |stretch: &[f32]| stretch.iter().any(|s| s.abs() >= gate);
    let first = samples.chunks(window).position(sounds)?;
    let last = samples.chunks(window).rposition(sounds)?;
    let at = |windows: usize| (windows * window).min(samples.len()) as f64 / rate as f64;
    Some((at(first), at(last + 1)))
}

/// How loud the main parts of `samples` are, played on two sides, LUFS: the
/// 80th percentile over stretches about a phrase long, as a render levels a
/// track by its phrases. None for silence.
fn loudness(samples: &[f32], rate: u32) -> Option<f64> {
    let of = |stretch: &[f32]| {
        let mut meter = ebur128::EbuR128::new(2, rate, ebur128::Mode::I).ok()?;
        meter.add_frames_planar_f32(&[stretch, stretch]).ok()?;
        meter.loudness_global().ok().filter(|l| l.is_finite())
    };
    let mut stretches: Vec<f64> = samples.chunks(PHRASE * rate as usize).filter_map(of).collect();
    stretches.sort_by(f64::total_cmp);
    stretches.get((stretches.len() * 4 / 5).min(stretches.len().saturating_sub(1))).copied()
}

/// Where the music of a track of `seconds` starts and ends by its `peaks`,
/// for one never measured, a column counted as music when its loudest sample
/// is over `floor`: at 0 a little of the silence may be taken for music,
/// never the other way round.
fn by_peaks(peaks: &[u8], seconds: f64, floor: u8) -> Option<(f64, f64)> {
    let columns = peaks.len() / 2;
    let sounds = |column: &[u8]| column[0] > floor;
    let first = peaks.chunks_exact(2).position(sounds)?;
    let last = peaks.chunks_exact(2).rposition(sounds)?;
    let at = |column: usize| seconds * column as f64 / columns as f64;
    Some((at(first), at(last + 1)))
}

#[derive(QueryableByName)]
struct Bounds {
    #[diesel(sql_type = Double)]
    starts: f64,
    #[diesel(sql_type = Double)]
    ends: f64,
}

fn measured(conn: &mut SqliteConnection, id: i64) -> Result<Option<(f64, f64)>> {
    let row = diesel::sql_query("SELECT starts, ends FROM mix_music WHERE track_id = ?")
        .bind::<BigInt, _>(id)
        .get_result::<Bounds>(conn)
        .optional()?;
    Ok(row.map(|row| (row.starts, row.ends)))
}

pub fn store_music(conn: &mut SqliteConnection, id: i64, (starts, ends): (f64, f64)) -> Result<()> {
    diesel::sql_query("INSERT OR REPLACE INTO mix_music (track_id, starts, ends) VALUES (?, ?, ?)")
        .bind::<BigInt, _>(id)
        .bind::<Double, _>(starts)
        .bind::<Double, _>(ends)
        .execute(conn)?;
    Ok(())
}

/// Where the music of track `id`, `seconds` long, starts and ends: as
/// measured, else by its peaks, if it has either.
pub fn music(conn: &mut SqliteConnection, id: i64, seconds: f64) -> Result<Option<(f64, f64)>> {
    if let Some(known) = measured(conn, id)? {
        return Ok(Some(known));
    }
    Ok(stored(conn, id)?.and_then(|peaks| by_peaks(&peaks, seconds, 0)))
}

/// Whether track `id`, at a cut, is still to be measured: unless it was, or
/// its peaks show it has no silence to leave out.
fn unmeasured(conn: &mut SqliteConnection, id: i64, seconds: Option<f64>) -> Result<bool> {
    if measured(conn, id)?.is_some() {
        return Ok(false);
    }
    let Some(seconds) = seconds else { return Ok(true) };
    // A level up, so that a column counted here is surely music.
    let known = stored(conn, id)?.and_then(|peaks| by_peaks(&peaks, seconds, 1));
    Ok(known.is_none_or(|(starts, ends)| heard(seconds, starts, ends) != (0.0, seconds)))
}

/// The length of the set's track in row `row`, when it is known.
fn seconds_of(doc: &SetDoc, row: usize) -> Option<f64> {
    if doc.lengths.len() == doc.tracks.len() { doc.lengths[row] } else { None }
}

/// The tracks `doc` cuts into or out of that are still to be measured.
pub fn to_measure(conn: &mut SqliteConnection, doc: &SetDoc) -> Result<Vec<i64>> {
    let mut wanted = Vec::new();
    for row in at_cuts(doc) {
        let id = doc.tracks[row].id;
        if unmeasured(conn, id, seconds_of(doc, row))? {
            wanted.push(id);
        }
    }
    Ok(wanted)
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// `SetDoc::music`, of the tracks `doc` cuts into or out of.
pub fn music_of(conn: &mut SqliteConnection, doc: &SetDoc) -> Result<Vec<Music>> {
    let mut found = Vec::new();
    for row in at_cuts(doc) {
        let track = doc.tracks[row].id;
        let Some(seconds) = seconds_of(doc, row) else { continue };
        let Some((starts, ends)) = music(conn, track, seconds)? else { continue };
        let analysed = diesel::sql_query("SELECT COUNT(*) AS n FROM mix WHERE track_id = ? AND bpm IS NOT NULL").bind::<BigInt, _>(track).get_result::<Count>(conn)?;
        found.push(Music { track, starts, ends, whole: analysed.n == 0 });
    }
    Ok(found)
}

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = Binary)]
    peaks: Vec<u8>,
}

/// `id`'s peaks, if they have been made.
pub fn stored(conn: &mut SqliteConnection, id: i64) -> Result<Option<Vec<u8>>> {
    let row = diesel::sql_query("SELECT peaks FROM mix_peaks WHERE track_id = ?")
        .bind::<BigInt, _>(id)
        .get_result::<Row>(conn)
        .optional()?;
    Ok(row.map(|row| row.peaks))
}

pub fn store(conn: &mut SqliteConnection, id: i64, peaks: &[u8]) -> Result<()> {
    diesel::sql_query(
        "INSERT INTO mix_peaks (track_id, peaks, made_at) VALUES (?, ?, ?)
         ON CONFLICT(track_id) DO UPDATE SET peaks = excluded.peaks, made_at = excluded.made_at",
    )
    .bind::<BigInt, _>(id)
    .bind::<Binary, _>(peaks)
    .bind::<diesel::sql_types::Text, _>(crate::db::utc_now())
    .execute(conn)?;
    Ok(())
}

/// What is answered for a track's peaks.
pub enum Peaks {
    Ready(Vec<u8>),
    /// Being made: ask again in a few seconds.
    Making,
    /// They could not be made lately, and why.
    Failed(String),
}

/// The peaks of tracks analysed before they were kept, made as they are
/// asked for, a few at a time, off the requests.
pub struct PeaksService {
    db: Arc<Db>,
    http: reqwest::Client,
    making: Mutex<HashSet<i64>>,
    failed: Mutex<HashMap<i64, (Instant, String)>>,
    permits: Arc<tokio::sync::Semaphore>,
    log: Arc<LogBuffer>,
}

impl PeaksService {
    pub fn new(db: Arc<Db>, log: Arc<LogBuffer>) -> Self {
        Self {
            db,
            http: reqwest::Client::builder().timeout(DOWNLOAD_TIMEOUT).build().unwrap_or_default(),
            making: Default::default(),
            failed: Default::default(),
            permits: Arc::new(tokio::sync::Semaphore::new(AT_ONCE)),
            log,
        }
    }

    /// `id`'s peaks if they are kept.
    pub async fn stored(&self, id: i64) -> Result<Option<Vec<u8>>> {
        self.db.read(move |conn| stored(conn, id)).await
    }

    /// Have `id`'s peaks made from its audio, through `provider`, unless they
    /// are being made already or failed lately; answers at once.
    pub fn make(self: &Arc<Self>, id: i64, provider: Provider) -> Peaks {
        if let Some((when, why)) = self.failed.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            if when.elapsed() < RETRY_AFTER {
                return Peaks::Failed(why.clone());
            }
        }
        if !self.making.lock().unwrap_or_else(|e| e.into_inner()).insert(id) {
            return Peaks::Making;
        }
        let service = self.clone();
        tokio::spawn(async move {
            let made = service.fetch_and_store(id, &provider).await;
            let mut failed = service.failed.lock().unwrap_or_else(|e| e.into_inner());
            match made {
                Ok(()) => {
                    failed.remove(&id);
                }
                Err(err) => {
                    service.log.push(format!("mix: peaks of track {id}: {err:#}"));
                    failed.insert(id, (Instant::now(), format!("{err:#}")));
                }
            }
            // Taken out only once the peaks are stored or the failure noted,
            // so whoever asks next finds one or the other.
            service.making.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        });
        Peaks::Making
    }

    /// Measure where the music of `ids` starts and ends, their audio
    /// fetched through `provider`, a few at a time; one that failed lately is
    /// left. How many came to something.
    pub async fn measure(&self, ids: &[i64], provider: &Provider) -> usize {
        let failed_lately = |id: &i64| {
            let failed = self.failed.lock().unwrap_or_else(|e| e.into_inner());
            failed.get(id).is_some_and(|(when, _)| when.elapsed() < RETRY_AFTER)
        };
        let wanted: Vec<i64> = ids.iter().copied().filter(|id| !failed_lately(id)).collect();
        let made = futures_util::future::join_all(wanted.iter().map(|&id| self.fetch_and_store(id, provider))).await;
        let mut done = 0;
        for (id, made) in wanted.into_iter().zip(made) {
            match made {
                Ok(()) => done += 1,
                Err(err) => {
                    self.log.push(format!("mix: silences of track {id}: {err:#}"));
                    self.failed.lock().unwrap_or_else(|e| e.into_inner()).insert(id, (Instant::now(), format!("{err:#}")));
                }
            }
        }
        done
    }

    async fn fetch_and_store(&self, id: i64, provider: &Provider) -> Result<()> {
        let _permit = self.permits.acquire().await?;
        let (bytes, mime) = crate::mix::download(provider, &self.http, id).await?;
        let (peaks, music) = tokio::task::spawn_blocking(move || -> Result<_> {
            let pcm = audio::decode_any(bytes, mime.as_deref())?;
            Ok((of(&pcm.samples), music_in(&pcm.samples, pcm.rate)))
        })
        .await??;
        if peaks.is_empty() {
            bail!("no audio in it");
        }
        self.db
            .write(move |conn| {
                store(conn, id, &peaks)?;
                music.map_or(Ok(()), |music| store_music(conn, id, music))
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_track_is_its_loudest_sample_and_rms_per_column_scaled_to_its_peak() {
        // Half quiet, half twice as loud, as a square wave of each.
        let samples: Vec<f32> = (0..COLUMNS * 100)
            .map(|i| {
                let level = if i < COLUMNS * 50 { 0.25 } else { 0.5 };
                if i % 2 == 0 { level } else { -level }
            })
            .collect();
        let peaks = of(&samples);
        assert_eq!(peaks.len(), COLUMNS * 2);
        // A square wave's RMS is its peak.
        assert_eq!(&peaks[..2], &[128, 128]);
        assert_eq!(&peaks[peaks.len() - 2..], &[255, 255]);
    }

    #[test]
    fn rms_sits_under_the_peak() {
        let samples: Vec<f32> = (0..COLUMNS * 64).map(|i| (i as f32 * 0.05).sin() * 0.8).collect();
        let peaks = of(&samples);
        for column in peaks.chunks(2) {
            assert!(column[1] < column[0], "{column:?}");
            // A sine's RMS is its peak over the square root of two.
            assert!((column[1] as f32 / column[0] as f32 - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.03, "{column:?}");
        }
    }

    #[test]
    fn a_short_or_silent_track_still_has_a_waveform() {
        assert_eq!(of(&[0.5, -1.0, 0.0]), vec![128, 128, 255, 255, 0, 0]);
        assert!(of(&[]).is_empty());
        assert!(of(&vec![0.0; COLUMNS * 3]).iter().all(|&b| b == 0));
    }

    /// Two seconds of nothing, eight of a tone, a fade of ten down to
    /// nothing, and five of nothing again.
    fn faded(rate: u32) -> Vec<f32> {
        (0..25 * rate)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let level = match t {
                    t if t < 2.0 => 0.0,
                    t if t < 10.0 => 0.5,
                    // 8 dB a second.
                    t if t < 20.0 => 0.5 * 10f32.powf(-(t - 10.0) * 8.0 / 20.0),
                    _ => 0.0,
                };
                level * (t * 440.0 * std::f32::consts::TAU).sin()
            })
            .collect()
    }

    #[test]
    fn the_music_ends_where_its_fade_is_no_longer_heard() {
        let (starts, ends) = music_in(&faded(8000), 8000).unwrap();
        assert!((starts - 2.0).abs() <= 0.02, "{starts}");
        // 41 dB under its loudness, about where its loudest is 45 dB down, at
        // 8 dB a second.
        assert!((15.0..16.0).contains(&ends), "{ends}");
        assert_eq!(music_in(&[0.0; 800], 8000), None);
        // By the peaks, coarser, and never short of it.
        let peaks = of(&faded(8000));
        let (from, to) = by_peaks(&peaks, 25.0, 0).unwrap();
        assert!(from <= starts && to >= ends && to < 17.5, "{from} to {to}");
    }

    #[test]
    fn only_a_track_with_silence_at_a_cut_is_measured() {
        let dir = std::env::temp_dir().join(format!("stelly-music-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = &mut crate::db::open_for_write(&dir.join("stelly.db")).unwrap();
        let row = |id| stelly_core::sets::SetTrack { id, ..Default::default() };
        let way = |to| stelly_core::api::MixWay { to, ..Default::default() };
        // 1 into 2 into 3, then cut into 4.
        let doc = SetDoc {
            tracks: vec![row(1), row(2), row(3), row(4)],
            plan: stelly_core::api::MixPlan { ways: vec![way(2), way(3)], ..Default::default() },
            lengths: vec![Some(25.0); 4],
            ..Default::default()
        };
        store(conn, 1, &of(&faded(8000)[..10 * 8000])).unwrap();
        store(conn, 3, &of(&vec![0.5; 25 * 8000])).unwrap();
        assert_eq!(to_measure(conn, &doc).unwrap(), vec![1, 4], "2 is mixed both ways, and 3 has no silence");
        store_music(conn, 1, (2.0, 10.0)).unwrap();
        store_music(conn, 4, (0.0, 20.0)).unwrap();
        assert!(to_measure(conn, &doc).unwrap().is_empty());
        let music = music_of(conn, &doc).unwrap();
        assert_eq!(music.iter().map(|m| (m.track, m.starts, m.ends)).collect::<Vec<_>>(), vec![(1, 2.0, 10.0), (3, 0.0, 25.0), (4, 0.0, 20.0)]);
        assert!(music[0].whole, "with no mix analysis it can't be rendered");
    }

    #[test]
    fn peaks_are_kept_and_made_again_over_the_old() {
        let dir = std::env::temp_dir().join(format!("stelly-peaks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = &mut crate::db::open_for_write(&dir.join("stelly.db")).unwrap();
        assert_eq!(stored(conn, 1).unwrap(), None);
        store(conn, 1, &[1, 2, 3, 4]).unwrap();
        store(conn, 2, &[9, 9]).unwrap();
        assert_eq!(stored(conn, 1).unwrap(), Some(vec![1, 2, 3, 4]));
        store(conn, 1, &[5, 6]).unwrap();
        assert_eq!(stored(conn, 1).unwrap(), Some(vec![5, 6]));
        assert_eq!(stored(conn, 2).unwrap(), Some(vec![9, 9]));
    }
}
