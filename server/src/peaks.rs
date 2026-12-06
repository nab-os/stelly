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

use crate::db::Db;
use crate::pipeline::audio;
use crate::provider::Provider;
use anyhow::{bail, Result};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Binary};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use stelly_core::logbuffer::LogBuffer;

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

    async fn fetch_and_store(&self, id: i64, provider: &Provider) -> Result<()> {
        let _permit = self.permits.acquire().await?;
        let (bytes, mime) = crate::mix::download(provider, &self.http, id).await?;
        let peaks = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let pcm = audio::decode_any(bytes, mime.as_deref())?;
            Ok(of(&pcm.samples))
        })
        .await??;
        if peaks.is_empty() {
            bail!("no audio in it");
        }
        self.db.write(move |conn| store(conn, id, &peaks)).await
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
