//! Planned mixes rendered as streams, which the player's one `<audio>`
//! element follows as it follows a track's.
//!
//! A plan from `/api/mix/set` is rendered with stelly-mix's `render_chain` a
//! track at a time, ahead of where it is listened to, rather than whole
//! before its first second plays: the first track's part of the stream is
//! encoded and served as soon as that track is rendered, and after that the
//! render keeps `AHEAD` in front of the furthest a listener has fetched or
//! said it has got to, so a mix left after one track costs little more than
//! that track.
//!
//! `render_chain` itself mixes a chain one track at a time, each stretched
//! over the whole of the time it is heard and added in. That is done here
//! across calls: each track is rendered as a chain of three, itself between
//! the tracks before and after it, which are ghosts, there for the
//! transitions' shapes and never heard. What is summed and final, up to
//! where the next track comes in, goes out. Each track is stretched in one
//! go, as in a render of the whole set: the keylock places a track a few
//! milliseconds differently from one start to another, which cut into
//! pieces would flam its kick where they meet. Two things a chain settles
//! for itself are held to the set's:
//!
//! - The tempo. A set plays at its first track's tempo, and a chain at its
//!   own first track's, here the ghost before. The ghost is given the set's
//!   tempo, and its phrases and beats moved to where they fall at it, so the
//!   track runs at the set's tempo and comes in when it does in the set. The
//!   first track's chain starts from an anchor instead, a copy of it with no
//!   audio and one empty phrase, which hands over to it at once.
//! - The level. A chain brings every track to its quietest one's loudness,
//!   a whole set's quietest, which is not known until every track has been
//!   decoded. Each track is brought to `LEVEL` as it is decoded, measured as
//!   `render_chain` measures it, so every track comes out alike, and one
//!   limiter runs over the sum, as `render_chain`'s does.
//!
//! The encoded stream is kept in `Paths::mix_dir`, named by the plan's key,
//! so a plan asked for again is served from there; the oldest are evicted
//! past a size. A render cut short, by a restart or by nobody listening,
//! is thrown away and starts again from the top when asked for again.
//!
//! A plan that starts as another rendered one does takes that one's stream
//! as far as the two sound alike, rather than rendering it again: an edited
//! mix, a mix or a mixed queue's run carried on, each of which keeps the
//! start of the one before. Two plans that share their first tracks and the
//! ways between them are laid out alike up to where the last of those starts
//! mixing out, see `Timeline`, so their sums are the same there, sample for
//! sample. The new render starts from a track near the end of that, alone:
//! what it adds up before the tracks ahead of it have faded out is wrong, so
//! it takes over a little after the last of them has, and the old stream's
//! bytes are copied up to there. The stream is spliced at an MP3 frame,
//! which is only safe because every frame is encoded without LAME's bit
//! reservoir, see `Encoder::new`; the new encoder starts a few frames early
//! on the same audio, which are dropped, so that it is in the old one's
//! state where it takes over. See `Splice`.

use crate::pipeline::audio;
use crate::provider::{Provider, Quality};
use anyhow::{anyhow, ensure, Context, Result};
use axum::body::{Body, Bytes};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use stelly_core::api::{MixCue, MixRender};
use stelly_mix::api::Way;
use stelly_mix::decode::Stereo;
use stelly_mix::library::Track;
use stelly_mix::mix::Mix;
use stelly_mix::render::{render_chain, Settings};
use stelly_mix::segments::Segment;
use stelly_mix::transitions::{fold, Transition};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::watch;

// The stream is MP3, constant bitrate, 192 kbps at 48 kHz, rather than Opus:
//
// - Both play in the desktop app's WebKitGTK, through GStreamer, and in
//   Android's WebView. MP3 plays in every other browser too.
// - A constant-bitrate MP3 at 48 kHz has every frame the same length, 576
//   bytes for 1152 samples, so a byte of the stream is a moment of it and
//   back. Its length is known from the plan before any of it is rendered,
//   and served as the file's length from the first request: the audio
//   element knows the mix's duration at once, and seeks by byte range into
//   the part not yet rendered, which the server holds open until the render
//   gets there. An Ogg stream's pages vary in length, so neither its length
//   nor where a moment of it lies is known until it is written, and a
//   browser seeks in one by bisecting over a file it needs whole.
// - LAME is built from its C source by `mp3lame-encoder`'s `cc` step, in the
//   builder the image already has: no new package in either stage of the
//   Dockerfile, and a few hundred KB of binary. Opus wants libopus, through
//   cmake or the system's, and an Ogg muxer besides. LAME is LGPL, linked
//   statically into a server whose source is open.
// - What Opus would win is size, about half for the same quality: 86 MB an
//   hour at 192 kbps against 40 to 60. A mix is fetched as it is listened
//   to, an hour of it over an hour, which a phone's connection carries
//   either way, and a seventh of what raw audio would be.

/// The stream's sample rate, at which every track is rendered.
pub const RATE: u32 = 48_000;
/// Samples in an MPEG-1 Layer III frame.
const FRAME_SAMPLES: u64 = 1152;
/// 144 × 192 kbps / 48 kHz, a whole number, so LAME never pads a frame and
/// every one is this long.
const FRAME_BYTES: u64 = 576;
/// Samples of silence ahead of the render in what a decoder plays: LAME's
/// 576 and the decoder's 529, which nothing trims without a LAME tag, and
/// that tag could only be written at the start once the end is known.
const DELAY: u64 = 576 + 529;
/// What every track is brought to as it is decoded, LUFS over its main
/// sections: a master's usual level, so most are turned down a little, and
/// the mix comes out `render_chain`'s 3 dB of headroom under it, near the
/// whole tracks played either side of it.
const LEVEL: f64 = -9.0;
/// The shortest mix there is anything to play of, seconds.
const MIN_SECONDS: f64 = 1.0;
/// How much of what is final is encoded before the readers hear of it: a
/// track's part comes out over a few seconds of encoding, which they need
/// not wait for whole.
const ENCODE_SECONDS: usize = 5;

// The limiter, as stelly-mix's render has it, over the sum.
/// Peak level, -1 dBFS.
const CEILING: f32 = 0.891;
const LOOKAHEAD: f64 = 0.005;
const RELEASE: f64 = 0.1;

/// How far ahead of the listener the render goes, seconds: two tracks or so.
const AHEAD: f64 = 10.0 * 60.0;
/// Once that far ahead, how near the listener gets before it goes on.
const RESUME: f64 = 7.0 * 60.0;
/// A render nobody has listened to or asked about for this long is thrown
/// away, the listener having moved on.
const IDLE: Duration = Duration::from_secs(30 * 60);
/// How long a request for audio not yet rendered waits for the render.
const READ_WAIT: Duration = Duration::from_secs(3 * 60);
/// Tracks being rendered at once, across every mix, unless
/// `STELLY_MIX_RENDERING` says otherwise: each holds a decoded track and its
/// stretched copy, about half a gigabyte for five minutes, and a core or
/// two. One, because the server it was written for had a gigabyte to spare,
/// and one at a time still renders far faster than it plays.
const RENDERING: usize = 1;
/// Renders kept going at once; past this, the one listened to longest ago
/// is thrown away. A mixed queue keeps one going per run ahead, and one more
/// while a run it has carried on takes over from the old one.
const LIVE: usize = 6;
/// Frames the encoder of a render that takes over from another's stream is
/// given before it does, and whose bytes are dropped: enough for its
/// psychoacoustic model and its transform's overlap to be in the state the
/// old encoder was in there, see `Splice`.
const WARM_FRAMES: u64 = 16;
/// How long after the tracks ahead of it have faded out a render taking over
/// from another is right, seconds: the limiter's gain, which the wrong sum
/// before then moved, recovers over its release, a tenth of a second, and
/// this leaves it a few times over.
const SETTLE: f64 = 1.0;
pub(crate) const MAX_TRACKS: usize = 200;
/// What the mixes kept on disk come to at most, unless
/// `STELLY_MIX_CACHE_GB` says: about 55 hours of mix.
const CACHE_GB: f64 = 5.0;
/// Bytes the renders kept may come to: `said` gigabytes, when
/// `STELLY_MIX_CACHE_GB` says so in numbers, else `CACHE_GB`.
fn cache_bytes(said: Option<&str>) -> u64 {
    let gb = said.and_then(|v| v.parse::<f64>().ok()).unwrap_or(CACHE_GB);
    (gb * 1e9) as u64
}
/// Bytes a stream response sends at a time.
const CHUNK: u64 = 64 * 1024;
/// Part of every key, raised when the same plan would render differently:
/// 2 encodes without the bit reservoir.
const RENDER_VERSION: u32 = 2;
/// A whole track is ~10 MB; a slow CDN gets this long.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(300);
const FETCH_TRIES: u32 = 3;
const TRAILER_LEN: u64 = 128;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn samples(seconds: f64) -> u64 {
    (seconds * RATE as f64).round().max(0.0) as u64
}

/// Seconds of stream in its first `bytes`.
fn seconds_of(bytes: u64) -> f64 {
    (bytes / FRAME_BYTES * FRAME_SAMPLES) as f64 / RATE as f64
}

/// Where the frame holding second `at` of a stream starts in it.
fn byte_at(at: f64) -> u64 {
    samples(at) / FRAME_SAMPLES * FRAME_BYTES
}

/// The audio's bytes for a render of `samples`: every frame that holds any
/// of it after LAME's delay, and one more for the decoder's.
fn audio_bytes(samples: u64) -> u64 {
    ((samples + 576).div_ceil(FRAME_SAMPLES) + 1) * FRAME_BYTES
}

/// An ID3v1 tag, ending the stream. Its 128 bytes are known from the start,
/// so a player that reads the end of a file first, for its tags, has them at
/// once rather than waiting on the whole render.
fn trailer() -> [u8; TRAILER_LEN as usize] {
    let mut tag = [0u8; TRAILER_LEN as usize];
    tag[..3].copy_from_slice(b"TAG");
    let title = b"Stelly mix";
    tag[3..3 + title.len()].copy_from_slice(title);
    // No genre.
    tag[127] = 255;
    tag
}

// -------------------------------------------------------------------- plans

/// A mix to render: its tracks, and the ways from each into the next. A
/// `SetPlan` from `/api/mix/set` is one as it is.
#[derive(Debug, Clone, Deserialize)]
pub struct RenderRequest {
    pub tracks: Vec<i64>,
    #[serde(default)]
    pub ways: Vec<Way>,
}

/// A request checked against the library, laid out in time.
pub struct Plan {
    ids: Vec<i64>,
    tracks: Vec<Track>,
    transitions: Vec<Transition>,
    timeline: Timeline,
    /// Where in the first track the mix starts and in the last it ends, in
    /// their own seconds, see `cut_at`.
    heard: (f64, f64),
    key: String,
    /// What each track's part of the render depends on, with the way into
    /// it: two plans whose first marks are the same are laid out alike that
    /// far, see `shared`.
    marks: Vec<String>,
}

impl Plan {
    /// What the render of this plan is called, the same for the same plan.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// `music` says where the music of its first and last tracks starts and
    /// ends, for those known: the silence outside is left out, what comes
    /// before and after the mix being cut into it.
    pub fn of(mix: &Mix, request: &RenderRequest, music: &HashMap<i64, (f64, f64)>) -> Result<Self> {
        let RenderRequest { tracks: ids, ways } = request;
        ensure!(!ids.is_empty(), "a mix wants a track at least");
        ensure!(ids.len() <= MAX_TRACKS, "a mix of {} tracks is over the {MAX_TRACKS} rendered", ids.len());
        ensure!(
            ways.len() + 1 == ids.len(),
            "a mix wants one way fewer than tracks, not {} for {}",
            ways.len(),
            ids.len()
        );
        let tracks = ids
            .iter()
            .map(|&id| mix.track(id).cloned().with_context(|| format!("track {id} has no mix analysis")))
            .collect::<Result<Vec<_>>>()?;
        Self::new(ids.clone(), tracks, ways, music)
    }

    fn new(ids: Vec<i64>, tracks: Vec<Track>, ways: &[Way], music: &HashMap<i64, (f64, f64)>) -> Result<Self> {
        let chain: Vec<&Track> = tracks.iter().collect();
        let heard = cut_at(&ids, &chain, ways, music);
        let (transitions, timeline) = laid_out(&ids, &chain, ways, heard)?;
        let key = key_of(&ids, ways, &tracks, heard);
        let marks = marks_of(&ids, ways, &tracks, heard.0);
        Ok(Self { ids, tracks, transitions, timeline, heard, key, marks })
    }
}

/// Whether `request` would render, without copying its tracks as a plan
/// does: what a mixed queue asks of every track it adds to a run.
pub fn renders(mix: &Mix, request: &RenderRequest) -> Result<()> {
    let RenderRequest { tracks: ids, ways } = request;
    ensure!(!ids.is_empty() && ids.len() <= MAX_TRACKS, "a mix of {} tracks is not rendered", ids.len());
    ensure!(ways.len() + 1 == ids.len(), "a mix wants one way fewer than tracks");
    let tracks = ids
        .iter()
        .map(|&id| mix.track(id).with_context(|| format!("track {id} has no mix analysis")))
        .collect::<Result<Vec<_>>>()?;
    laid_out(ids, &tracks, ways, whole(&tracks)).map(|_| ())
}

/// From the first track's start to the last one's end.
fn whole(tracks: &[&Track]) -> (f64, f64) {
    (0.0, tracks.last().map_or(0.0, |track| track.analysis.seconds))
}

/// Where in the first of `tracks` a mix starts, and where in the last it
/// ends: with their music, where that is known, see `sets::heard`, but never
/// into a way.
fn cut_at(ids: &[i64], tracks: &[&Track], ways: &[Way], music: &HashMap<i64, (f64, f64)>) -> (f64, f64) {
    let heard = |k: usize| {
        let seconds = tracks[k].analysis.seconds;
        music.get(&ids[k]).map_or((0.0, seconds), |&(starts, ends)| stelly_core::sets::heard(seconds, starts, ends))
    };
    let from = ways.first().map_or(f64::INFINITY, |way| way.out_at.0).min(heard(0).0);
    let to = ways.last().map_or(0.0, |way| way.into_at.1).max(heard(tracks.len() - 1).1);
    (from, to)
}

/// A plan's tracks and ways checked against each other and laid out in
/// time, from `heard.0` in the first to `heard.1` in the last, see
/// `Plan::new`.
fn laid_out(ids: &[i64], tracks: &[&Track], ways: &[Way], heard: (f64, f64)) -> Result<(Vec<Transition>, Timeline)> {
    ensure!(tracks[0].bpm().is_some(), "the first track has no tempo to set the mix's");
    // The plan names phrases by their place in each track's analysis: one
    // analysed again since may have others there.
    let at = |segment: Option<&Segment>, (start, end): (f64, f64)| {
        segment.is_some_and(|s| (s.start - start).abs() < 1e-3 && (s.end - end).abs() < 1e-3)
    };
    for (k, way) in ways.iter().enumerate() {
        ensure!(way.to == ids[k + 1], "way {k} goes into track {} rather than {}", way.to, ids[k + 1]);
        ensure!(
            at(tracks[k].segments.get(way.out), way.out_at) && at(tracks[k + 1].segments.get(way.into), way.into_at),
            "the way from track {} into {} was planned on another analysis of them: plan the mix again",
            ids[k],
            ids[k + 1]
        );
    }
    let transitions: Vec<Transition> = ways.iter().enumerate().map(|(k, way)| way.transition(k + 1)).collect();
    let timeline = Timeline::of(tracks, &transitions, heard.0, heard.1)?;
    ensure!(timeline.end() >= MIN_SECONDS, "the mix is too short to play");
    // What is before a track's entry goes out once it is rendered: one
    // that came in earlier than the track before it would be too late.
    for (k, pair) in timeline.enters.windows(2).enumerate() {
        ensure!(pair[1] >= pair[0], "track {} comes in before track {}: plan the mix again", ids[k + 1], ids[k]);
    }
    Ok((transitions, timeline))
}

/// How a way is blended, as its key and marks have it: nothing when the
/// renderer chooses, so a plan that never chose keeps the key it had.
fn blended(way: &Way) -> String {
    way.blend.map_or_else(String::new, |blend| format!(" {blend:?}"))
}

/// What a render depends on, hashed: the tracks, their tempos and lengths,
/// where each way goes out and in, and where it is cut into and out of the
/// tracks at its ends, `heard`, unless it plays them whole: such a plan keeps
/// the key it had.
fn key_of(ids: &[i64], ways: &[Way], tracks: &[Track], heard: (f64, f64)) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("v{RENDER_VERSION} {RATE} {LEVEL}"));
    for (id, track) in ids.iter().zip(tracks) {
        hasher.update(format!("|{id} {:?} {}", track.bpm(), track.analysis.seconds));
    }
    for way in ways {
        hasher.update(format!("|{} {} {:?} {:?}{}", way.out, way.into, way.out_at, way.into_at, blended(way)));
    }
    if heard != whole(&tracks.iter().collect::<Vec<_>>()) {
        hasher.update(format!("|heard {:.2} {:.2}", heard.0, heard.1));
    }
    hex(&hasher.finalize()[..16])
}

/// What the key hashes, track by track: each with the way into it, the
/// first with how every render is made, and where in it the mix starts when
/// that is not its own start. Not where it ends: up to there it sounds as
/// one that goes on.
fn marks_of(ids: &[i64], ways: &[Way], tracks: &[Track], from: f64) -> Vec<String> {
    ids.iter()
        .zip(tracks)
        .enumerate()
        .map(|(k, (id, track))| {
            let into = match k.checked_sub(1).and_then(|k| ways.get(k)) {
                Some(way) => format!("{} {} {:?} {:?}{}", way.out, way.into, way.out_at, way.into_at, blended(way)),
                None if from > 0.0 => format!("v{RENDER_VERSION} {RATE} {LEVEL} from {from:.2}"),
                None => format!("v{RENDER_VERSION} {RATE} {LEVEL}"),
            };
            format!("{id} {:?} {}|{into}", track.bpm(), track.analysis.seconds)
        })
        .collect()
}

/// How many of their first tracks two plans share, each reached by the same
/// way: the timelines of the two are the same up to where the last of them
/// starts mixing out.
fn shared(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(a, b)| a == b).count()
}

/// Where a stretch of a render starts that is not rendered from the top:
/// from `track` on it is rendered, alone, and its own frames start at MP3
/// frame `frame`, what comes before being another stretch's, or an old
/// render's when it takes over from one.
///
/// The tracks before `track` are not rendered with it, so its sum is short
/// of them, and wrong, until the last of them has faded out; the limiter
/// over it is right again `SETTLE` later. Its encoder is fed from there, at
/// a frame's start, so its frames fall where the ones before do, and the
/// first `WARM_FRAMES` of what it encodes are dropped. Each stretch's limiter
/// starts afresh at each track's part, as a render from the top's does, so
/// past that the two are the same; what differs is the encoder's state,
/// which the warming brings close, see the tests.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Splice {
    track: usize,
    frame: u64,
}

impl Splice {
    /// Where a stretch from `track` on can start, `track` above 0.
    fn entry(plan: &Plan, track: usize) -> Option<Self> {
        let faded = (0..track).map(|k| samples(plan.timeline.leaves[k])).max()?;
        let frame = (faded + samples(SETTLE)).div_ceil(FRAME_SAMPLES) + WARM_FRAMES;
        Some(Self { track, frame })
    }

    /// The best place to take over from a render that shares `shared` first
    /// tracks with `plan`, whose last shared track starts mixing out at
    /// `old_mixes_out`, the set's seconds, and which has `written` bytes of
    /// its stream: as late as can be, so that as little as can be is
    /// rendered again. Up to the frame after the splice the old render must
    /// sound as the new one does, which holds up to where the last track the
    /// two share starts mixing out in either, and its stream must be written
    /// that far. None when nothing can be taken.
    fn find(plan: &Plan, shared: usize, old_mixes_out: f64, written: u64) -> Option<Self> {
        let last = shared.checked_sub(1)?;
        let timeline = &plan.timeline;
        let mixes_out = timeline.windows.get(last).map_or(timeline.end(), |window| window.0);
        let agrees = samples(old_mixes_out.min(mixes_out));
        (1..=last).rev().find_map(|track| {
            let splice = Self::entry(plan, track)?;
            let fits = (splice.frame + 2) * FRAME_SAMPLES <= agrees && splice.bytes() <= written;
            fits.then_some(splice)
        })
    }

    /// The stretch that renders byte `byte` of `plan`'s stream soonest: from
    /// the last track whose stretch starts at or before it. None for the
    /// first track's, which is the render from the top.
    fn reaching(plan: &Plan, byte: u64) -> Option<Self> {
        let frame = byte / FRAME_BYTES;
        (1..plan.ids.len()).rev().find_map(|track| Self::entry(plan, track).filter(|entry| entry.frame <= frame))
    }

    /// The render's first sample fed to the encoder.
    fn fed_from(&self) -> u64 {
        (self.frame - WARM_FRAMES) * FRAME_SAMPLES
    }

    /// Where its own frames start, the bytes before being another's.
    fn bytes(&self) -> u64 {
        self.frame * FRAME_BYTES
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Where everything happens in a set, in its seconds: `render_chain`'s own
/// arithmetic, done ahead of rendering, so the cues and the stream's length
/// are known before any of it is.
#[derive(Debug, Clone)]
struct Timeline {
    /// One second of track k lasts `rates[k]` seconds in the set.
    rates: Vec<f64>,
    /// Track k's second `x` is the set's `offsets[k] + x * rates[k]`.
    offsets: Vec<f64>,
    /// Each transition's start, end and swap.
    windows: Vec<(f64, f64, f64)>,
    enters: Vec<f64>,
    leaves: Vec<f64>,
}

impl Timeline {
    fn of(tracks: &[&Track], transitions: &[Transition], first_from: f64, last_to: f64) -> Result<Self> {
        ensure!(
            !tracks.is_empty() && transitions.len() + 1 == tracks.len(),
            "a chain wants one transition fewer than tracks"
        );
        let master = tracks[0].bpm().context("the first track has no tempo")?;
        let rates: Vec<f64> = tracks.iter().map(|t| t.bpm().map_or(1.0, |bpm| fold(bpm / master))).collect();
        let mut offsets = vec![-first_from * rates[0]];
        let mut windows = Vec::new();
        for (k, transition) in transitions.iter().enumerate() {
            let out = tracks[k].segments.get(transition.out).context("a transition out of a phrase not there")?;
            let into = tracks[k + 1].segments.get(transition.into).context("a transition into a phrase not there")?;
            let at = |x: f64| offsets[k] + x * rates[k];
            let middle = (out.start + out.end) / 2.0;
            let swap = tracks[k]
                .analysis
                .downbeats
                .iter()
                .copied()
                .filter(|d| *d > out.start && *d < out.end)
                .min_by(|x, y| (x - middle).abs().total_cmp(&(y - middle).abs()))
                .unwrap_or(middle);
            let window = (at(out.start), at(out.end), at(swap));
            offsets.push(window.0 - into.start * rates[k + 1]);
            windows.push(window);
        }
        let n = tracks.len();
        let enters = (0..n).map(|k| if k == 0 { 0.0 } else { windows[k - 1].0 }).collect();
        let leaves = (0..n)
            .map(|k| if k + 1 < n { windows[k].1 } else { offsets[k] + last_to * rates[k] })
            .collect();
        Ok(Self { rates, offsets, windows, enters, leaves })
    }

    fn end(&self) -> f64 {
        self.leaves.last().copied().unwrap_or(0.0)
    }

    /// Track k's own second at the set's second `at`.
    fn own(&self, k: usize, at: f64) -> f64 {
        (at - self.offsets[k]) / self.rates[k]
    }

    /// The cues in the stream's seconds, which run `DELAY` behind the set's.
    fn cues(&self, ids: &[i64]) -> Vec<MixCue> {
        let delay = DELAY as f64 / RATE as f64;
        ids.iter()
            .enumerate()
            .map(|(k, &track_id)| MixCue {
                own: Some((self.offsets[k] + delay, self.rates[k])),
                track_id,
                enters: if k == 0 { 0.0 } else { self.enters[k] + delay },
                leaves: self.leaves[k] + delay,
                transition: self.windows.get(k).map(|w| (w.0 + delay, w.1 + delay)),
                swap: self.windows.get(k).map(|w| w.2 + delay),
            })
            .collect()
    }
}

/// A phrase with nothing in it, at `at`: the anchor's, and the one it hands
/// over into.
fn empty_phrase(at: f64) -> Segment {
    Segment { start: at, end: at, loudness: None, brightness: None, onset_rate: None, key: None, embedding: Vec::new() }
}

/// Track `k` of the plan as the chain before it is, never heard: at the
/// set's tempo, with its phrases and beats where they fall at it, so its
/// own seconds are the set's from where it starts.
fn ghost(plan: &Plan, k: usize) -> Track {
    let rate = plan.timeline.rates[k];
    let mut ghost = plan.tracks[k].clone();
    for segment in &mut ghost.segments {
        segment.start *= rate;
        segment.end *= rate;
        segment.embedding.clear();
    }
    for downbeat in &mut ghost.analysis.downbeats {
        *downbeat *= rate;
    }
    if let (Some(grid), Some(master)) = (ghost.analysis.grid.as_mut(), plan.tracks[0].bpm()) {
        grid.bpm = master;
    }
    ghost
}

/// Track `k`'s part of the set, from `origin`, the stream's sample where it
/// comes in, to the end of its transition out: rendered as a chain of
/// itself between ghosts, see the module's comment. `load` decodes it.
fn render_track(plan: &Plan, k: usize, origin: u64, load: impl FnOnce() -> Result<Stereo>) -> Result<Stereo> {
    let timeline = &plan.timeline;
    let n = plan.tracks.len();
    let from = origin as f64 / RATE as f64;

    let (head, first_from, playing, coming_in) = if k == 0 {
        let mut anchor = plan.tracks[0].clone();
        anchor.segments = vec![empty_phrase(0.0)];
        anchor.analysis.downbeats.clear();
        // Handed over into where the mix starts in it.
        let mut playing = plan.tracks[0].clone();
        playing.segments.push(empty_phrase(plan.heard.0));
        let handover = Transition {
            to: 1,
            out: 0,
            into: playing.segments.len() - 1,
            score: 0.0,
            sound: 0.0,
            ratio: 1.0,
            key_steps: None,
            energy: None,
            drop_lands: None,
            cuts_drop: false,
            blend: None,
        };
        (anchor, 0.0, std::borrow::Cow::Owned(playing), handover)
    } else {
        // The ghost's second 0 is the set's `offsets[k - 1]`.
        let first_from = from - timeline.offsets[k - 1];
        (ghost(plan, k - 1), first_from, std::borrow::Cow::Borrowed(&plan.tracks[k]), plan.transitions[k - 1].clone())
    };
    let mut chain: Vec<&Track> = vec![&head, &playing];
    let mut transitions = vec![coming_in];
    let last_to = if k + 1 < n {
        // The track after is a ghost already: it is given no audio.
        chain.push(&plan.tracks[k + 1]);
        transitions.push(plan.transitions[k].clone());
        timeline.own(k + 1, timeline.leaves[k])
    } else {
        plan.heard.1
    };

    let mut load = Some(load);
    let rendered = render_chain(&chain, &transitions, first_from, last_to, &Settings::default(), |i| {
        if i == 1 {
            load.take().context("a track is loaded once")?()
        } else {
            // The ghosts are heard nowhere; the first one's rate is the
            // render's.
            Ok(Stereo { left: Vec::new(), right: Vec::new(), rate: RATE })
        }
    })?;
    let mut audio = rendered.audio;
    ensure!(audio.rate == RATE, "track {} rendered at {} Hz", plan.ids[k], audio.rate);
    // Its length as the timeline says, rather than as the render rounded it,
    // so the parts add up to the stream's length to the sample.
    let len = samples(timeline.leaves[k]).saturating_sub(origin) as usize;
    audio.left.resize(len, 0.0);
    audio.right.resize(len, 0.0);
    Ok(audio)
}

/// A plan's tracks rendered in order and summed, what is final handed out as
/// each is added.
struct Renderer<'a> {
    plan: &'a Plan,
    next: usize,
    /// The sum from `base`, the stream's sample, on: what is not final yet.
    pending: (Vec<f32>, Vec<f32>),
    base: u64,
}

impl<'a> Renderer<'a> {
    fn new(plan: &'a Plan) -> Self {
        Self::from(plan, 0)
    }

    /// From track `track` on, as though the ones before it were silent.
    fn from(plan: &'a Plan, track: usize) -> Self {
        let base = if track == 0 { 0 } else { samples(plan.timeline.enters[track]) };
        Self { plan, next: track, pending: (Vec::new(), Vec::new()), base }
    }

    fn done(&self) -> bool {
        self.next >= self.plan.tracks.len()
    }

    /// The next track rendered and added, and the samples that are final
    /// with it, limited: up to where the track after it comes in, or the
    /// end. `fetch` decodes a track by its place in the set; none once all
    /// are out.
    fn render_next(&mut self, fetch: impl FnOnce(usize) -> Result<Stereo>) -> Result<Option<(Vec<f32>, Vec<f32>)>> {
        if self.done() {
            return Ok(None);
        }
        let (plan, k) = (self.plan, self.next);
        let origin = if k == 0 { 0 } else { samples(plan.timeline.enters[k]).max(self.base) };
        let audio = render_track(plan, k, origin, || {
            let mut audio = fetch(k)?;
            level(&mut audio, &plan.tracks[k]);
            Ok(audio)
        })?;
        let at = (origin - self.base) as usize;
        for (sum, part) in [(&mut self.pending.0, &audio.left), (&mut self.pending.1, &audio.right)] {
            if sum.len() < at + part.len() {
                sum.resize(at + part.len(), 0.0);
            }
            for (s, p) in sum[at..].iter_mut().zip(part) {
                *s += p;
            }
        }
        drop(audio);
        self.next += 1;

        let end = samples(plan.timeline.end());
        let upto = match plan.timeline.enters.get(self.next) {
            Some(&enters) => samples(enters).clamp(self.base, end),
            None => end,
        };
        let ready = (upto - self.base) as usize;
        for sum in [&mut self.pending.0, &mut self.pending.1] {
            if sum.len() < ready {
                sum.resize(ready, 0.0);
            }
        }
        let rest = (self.pending.0.split_off(ready), self.pending.1.split_off(ready));
        let (mut left, mut right) = std::mem::replace(&mut self.pending, rest);
        self.base = upto;
        limit(&mut left, &mut right);
        Ok(Some((left, right)))
    }
}

/// As stelly-mix's render has it: peaks brought down to `CEILING` and
/// nothing else touched, stereo-linked, the gain the lowest needed over the
/// next `LOOKAHEAD` averaged over the last, recovering over `RELEASE`. Run
/// over what is final as it comes out; where one part meets the next only one
/// track plays, which the limiter seldom touches.
fn limit(left: &mut [f32], right: &mut [f32]) {
    let ahead = ((LOOKAHEAD * RATE as f64) as usize).max(1);
    let recover = 1.0 - (-1.0 / (RELEASE * RATE as f64)).exp() as f32;
    let needed: Vec<f32> = left
        .iter()
        .zip(right.iter())
        .map(|(l, r)| (CEILING / l.abs().max(r.abs()).max(1e-9)).min(1.0))
        .collect();
    let n = needed.len();
    // Lowest over [i, i + ahead), by a monotonic queue.
    let mut held = vec![1f32; n];
    let mut queue: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    for i in (0..n).rev() {
        while queue.back().is_some_and(|&j| needed[j] >= needed[i]) {
            queue.pop_back();
        }
        queue.push_back(i);
        while queue.front().is_some_and(|&j| j >= i + ahead) {
            queue.pop_front();
        }
        held[i] = queue.front().map_or(1.0, |&j| needed[j]);
    }
    let (mut sum, mut gain) = (0f64, 1f32);
    for i in 0..n {
        sum += held[i] as f64;
        if i >= ahead {
            sum -= held[i - ahead] as f64;
        }
        let smoothed = (sum / (i + 1).min(ahead) as f64) as f32;
        gain = smoothed.min(gain + (1.0 - gain) * recover);
        left[i] *= gain;
        right[i] *= gain;
    }
}

/// `audio` brought to `LEVEL`, measured as `render_chain` measures a track.
fn level(audio: &mut Stereo, track: &Track) {
    let Some(measured) = body_loudness(audio, track).or_else(|| loudness(audio, 0, audio.len())) else { return };
    let gain = 10f64.powf((LEVEL - measured) / 20.0) as f32;
    for v in audio.left.iter_mut().chain(audio.right.iter_mut()) {
        *v *= gain;
    }
}

/// As stelly-mix's render has it: the 80th percentile of the phrases'
/// stereo loudness.
fn body_loudness(audio: &Stereo, track: &Track) -> Option<f64> {
    let rate = audio.rate as f64;
    let mut phrases: Vec<f64> = track
        .segments
        .iter()
        .filter_map(|segment| {
            let from = ((segment.start * rate) as usize).min(audio.len());
            let to = ((segment.end * rate) as usize).min(audio.len());
            loudness(audio, from, to)
        })
        .collect();
    phrases.sort_by(f64::total_cmp);
    phrases.get((phrases.len() * 4 / 5).min(phrases.len().saturating_sub(1))).copied()
}

/// Integrated stereo loudness of `audio[from..to]`, LUFS; none for silence.
fn loudness(audio: &Stereo, from: usize, to: usize) -> Option<f64> {
    let mut meter = ebur128::EbuR128::new(2, audio.rate, ebur128::Mode::I).ok()?;
    meter.add_frames_planar_f32(&[&audio.left[from..to], &audio.right[from..to]]).ok()?;
    meter.loudness_global().ok().filter(|l| l.is_finite())
}

// ----------------------------------------------------------------- encoding

/// LAME, at the stream's one bitrate.
struct Encoder {
    lame: mp3lame_encoder::Encoder,
    out: Vec<u8>,
}

fn lame(err: impl std::fmt::Debug) -> anyhow::Error {
    anyhow!("LAME: {err:?}")
}

impl Encoder {
    fn new() -> Result<Self> {
        Self::built(false)
    }

    /// With the bit reservoir or without, see `new`; only measured with it.
    fn built(reservoir: bool) -> Result<Self> {
        use mp3lame_encoder::{Bitrate, Builder, Mode, Quality};
        let mut builder = Builder::new().context("LAME could not make an encoder")?;
        builder.set_num_channels(2).map_err(lame)?;
        builder.set_sample_rate(RATE).map_err(lame)?;
        builder.set_output_sample_rate(std::num::NonZeroU32::new(RATE)).map_err(lame)?;
        builder.set_brate(Bitrate::Kbps192).map_err(lame)?;
        builder.set_mode(Mode::JointStereo).map_err(lame)?;
        builder.set_quality(Quality::NearBest).map_err(lame)?;
        // A VBR or LAME tag is an extra frame at the start, and its counts are
        // only known at the end.
        builder.set_to_write_vbr_tag(false).map_err(lame)?;
        // Every frame holds its own audio, rather than some of it in the
        // bytes the frames before it left over, so a stream can be spliced
        // at any frame: see the module's comment. What it costs is measured
        // by `how_much_a_carried_on_render_saves`: on a beat with hats of
        // noise, the transients the reservoir lends bits to, 1.5 dB of
        // signal to noise at the same bitrate, 21.8 against 23.3; nothing on
        // tones, and no time.
        // SAFETY: the builder's own pointer, before it is built.
        let set = unsafe { mp3lame_encoder::ffi::lame_set_disable_reservoir(builder.as_ptr(), (!reservoir).into()) };
        ensure!(set == 0, "LAME would not set its bit reservoir");
        Ok(Self { lame: builder.build().map_err(lame)?, out: Vec::new() })
    }

    fn encode(&mut self, left: &[f32], right: &[f32]) -> Result<&[u8]> {
        self.out.clear();
        self.out.reserve(mp3lame_encoder::max_required_buffer_size(left.len()));
        self.lame.encode_to_vec(mp3lame_encoder::DualPcm { left, right }, &mut self.out).map_err(lame)?;
        Ok(&self.out)
    }
}

/// A stream file made ready to be written anywhere: as long as it will be,
/// its tag at its end already, the rest written where each stretch of it is
/// rendered, see `Stretch`.
fn prepare(file: &std::fs::File, audio_bytes: u64) -> Result<()> {
    file.set_len(audio_bytes + TRAILER_LEN)?;
    write_at(file, audio_bytes, &trailer())
}

fn write_at(file: &std::fs::File, at: u64, bytes: &[u8]) -> Result<()> {
    use std::io::Seek;
    let mut file = file;
    file.seek(std::io::SeekFrom::Start(at))?;
    file.write_all(bytes)?;
    Ok(())
}

/// One encoder's frames of a stream, written in order from byte `at` up to
/// `stop`, never past it.
struct Output {
    encoder: Encoder,
    at: u64,
    stop: u64,
    /// Encoded bytes still to be dropped rather than written: a warming
    /// encoder's, see `Splice`.
    skip: u64,
}

impl Output {
    fn new(at: u64, stop: u64) -> Result<Self> {
        Ok(Self { encoder: Encoder::new()?, at, stop, skip: 0 })
    }

    fn done(&self) -> bool {
        self.at >= self.stop
    }

    /// The bytes written, from where to where.
    fn encode(&mut self, file: &std::fs::File, left: &[f32], right: &[f32]) -> Result<(u64, u64)> {
        let bytes = self.encoder.encode(left, right)?;
        let dropped = (self.skip as usize).min(bytes.len());
        self.skip -= dropped as u64;
        let bytes = &bytes[dropped..];
        let room = self.stop.saturating_sub(self.at) as usize;
        let bytes = &bytes[..bytes.len().min(room)];
        let from = self.at;
        write_at(file, from, bytes)?;
        self.at += bytes.len() as u64;
        Ok((from, self.at))
    }

    /// Silence until the declared length, which takes LAME's last frames out
    /// without a flush's partial one.
    fn finish(&mut self, file: &std::fs::File) -> Result<(u64, u64)> {
        let from = self.at;
        let silence = vec![0f32; FRAME_SAMPLES as usize];
        for _ in 0..64 {
            if self.done() {
                break;
            }
            self.encode(file, &silence, &silence)?;
        }
        ensure!(self.at == self.stop, "the stream came to {} bytes rather than {}", self.at, self.stop);
        Ok((from, self.at))
    }
}

// ------------------------------------------------------------------ sources

/// Where a render's tracks come from.
pub trait Source: Send + Sync {
    /// The whole of track `id`, decoded to stereo.
    fn stereo(&self, id: i64) -> Result<Stereo>;
}

/// The provider, as the mix analysis fetches whole tracks: lossy, which is
/// what the stream is anyway.
pub struct ProviderSource {
    env_dir: PathBuf,
    db_path: PathBuf,
}

impl Source for ProviderSource {
    fn stereo(&self, id: i64) -> Result<Stereo> {
        // A client and a runtime of its own for each track, a few minutes
        // apart: a provider's connections belong to the runtime they were
        // made on.
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let client = Provider::from_env(&self.env_dir, &self.db_path);
        let http = reqwest::Client::builder().timeout(DOWNLOAD_TIMEOUT).build()?;
        let (bytes, mime) = runtime.block_on(async {
            let file = client.file(id, Quality::Lossy).await?;
            anyhow::Ok((audio::fetch_whole(&http, &file.url).await?, file.mime_type))
        })?;
        audio::decode_any_stereo(bytes, mime.as_deref())
    }
}

/// What a render that failed fetching track `id` says, `err` the
/// provider's own words: read back by `unplayable`.
fn unfetched(err: anyhow::Error, id: i64) -> anyhow::Error {
    err.context(format!("{FETCHING}{id}"))
}

pub use stelly_core::api::{unplayable, FETCHING};

/// `source`'s track, tried again after a moment when the provider fails.
fn fetch(source: &dyn Source, id: i64) -> Result<Stereo> {
    let mut tries = 1;
    loop {
        match source.stereo(id) {
            Ok(audio) => return Ok(audio),
            Err(err) if tries >= FETCH_TRIES => return Err(unfetched(err, id)),
            Err(_) => {
                std::thread::sleep(Duration::from_secs(2 * tries as u64));
                tries += 1;
            }
        }
    }
}

// -------------------------------------------------------------------- jobs

/// What is kept beside a stream, and what a stream is served from.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Meta {
    /// In the stream's path, and its file's name, so each render has its own.
    secret: String,
    audio_bytes: u64,
    tracks: Vec<MixCue>,
    complete: bool,
    /// The plan's marks, which a render of another plan that starts the
    /// same way is matched against, see `Splice`. Absent from renders from
    /// before it, which nothing is taken from.
    #[serde(default)]
    plan: Vec<String>,
}

impl Meta {
    fn total(&self) -> u64 {
        self.audio_bytes + TRAILER_LEN
    }
}

/// How far a render has got, as its readers see it: which stretches of its
/// stream are written, which need not be one from the top, see `Stretch`.
#[derive(Debug, Clone, Default)]
struct Progress {
    /// What is written, byte ranges in order, none touching another.
    written: Vec<(u64, u64)>,
    done: bool,
    failed: Option<String>,
}

impl Progress {
    /// Bytes `from` to `to` written.
    fn add(&mut self, from: u64, to: u64) {
        if from >= to {
            return;
        }
        self.written.push((from, to));
        self.written.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::with_capacity(self.written.len());
        for &(from, to) in &self.written {
            match merged.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        self.written = merged;
    }

    /// Where what is written from `byte` on ends, when it is written.
    fn written_from(&self, byte: u64) -> Option<u64> {
        self.written.iter().find(|(from, to)| *from <= byte && byte < *to).map(|(_, to)| *to)
    }

    /// How much is written from the top without a gap.
    fn prefix(&self) -> u64 {
        self.written_from(0).unwrap_or(0)
    }
}

/// How long a reader waits on a part of the stream not rendered before the
/// render goes there rather than on in order: a player probing a stream's
/// end for its length, as some do, moves on at once, and should not send
/// the render there for nothing.
const WANT_SETTLE: Duration = Duration::from_millis(500);

/// Where its listeners are, which a render keeps ahead of.
struct Listening {
    /// The byte last asked for, or read up to.
    at: u64,
    /// A byte not rendered yet that a listener waits for, since when.
    wanted: Option<(u64, Instant)>,
    touched: Instant,
    abandoned: bool,
}

/// A render going on.
struct Live {
    key: String,
    meta: Meta,
    /// Rendered to the end, ahead of time, rather than kept `AHEAD` of a
    /// listener: a set's, for the keeper of set renders.
    whole: AtomicBool,
    /// Asked for by a listener, as `start` is: it goes before renders
    /// ahead for a track's turn, and counts against `LIVE`.
    listened: AtomicBool,
    progress: watch::Sender<Progress>,
    listening: Mutex<Listening>,
    heard: Condvar,
}

impl Live {
    fn new(key: String, meta: Meta, mode: Mode) -> Self {
        Self {
            key,
            meta,
            whole: AtomicBool::new(mode == Mode::Whole),
            listened: AtomicBool::new(mode == Mode::Listened),
            progress: watch::channel(Progress::default()).0,
            listening: Mutex::new(Listening { at: 0, wanted: None, touched: Instant::now(), abandoned: false }),
            heard: Condvar::new(),
        }
    }

    /// A listener has the stream up to `byte`, or wants it from there.
    fn serve(&self, byte: u64) {
        let mut listening = lock(&self.listening);
        listening.at = byte.min(self.meta.audio_bytes);
        listening.touched = Instant::now();
        self.heard.notify_all();
    }

    /// The app says it is at second `at` of the stream, or about to be: a
    /// place not rendered yet is rendered next. Which byte that is.
    fn is_at(&self, at: f64) -> u64 {
        let byte = byte_at(at).min(self.meta.audio_bytes);
        self.serve(byte);
        if self.progress.borrow().written_from(byte).is_none() {
            self.want(byte, true);
        }
        byte
    }

    /// A listener waits for `byte`, not rendered yet: a reader stuck there,
    /// or the app saying it is there, `at_once`.
    fn want(&self, byte: u64, at_once: bool) {
        let mut listening = lock(&self.listening);
        let since = if at_once { Instant::now().checked_sub(WANT_SETTLE).unwrap_or_else(Instant::now) } else { Instant::now() };
        match listening.wanted {
            Some((wanted, _)) if wanted == byte && !at_once => {}
            _ => listening.wanted = Some((byte, since)),
        }
        listening.touched = Instant::now();
        self.heard.notify_all();
    }

    fn touch(&self) {
        lock(&self.listening).touched = Instant::now();
    }

    /// Asked for again, as `mode` asks.
    fn asked(&self, mode: Mode) {
        match mode {
            Mode::Listened => self.listened.store(true, Ordering::Relaxed),
            Mode::Whole => {
                self.whole.store(true, Ordering::Relaxed);
                self.heard.notify_all();
            }
        }
        self.touch();
    }

    fn is_whole(&self) -> bool {
        self.whole.load(Ordering::Relaxed)
    }

    fn is_listened(&self) -> bool {
        self.listened.load(Ordering::Relaxed)
    }

    fn abandon(&self) {
        lock(&self.listening).abandoned = true;
        self.heard.notify_all();
        self.progress.send_modify(|p| p.failed = Some("the render was set aside; ask for it again".into()));
    }

    fn status(&self, at: Option<u64>) -> MixRender {
        status(&self.key, &self.meta, &self.progress.borrow(), at)
    }

    /// Where the listener is, a byte not rendered that one has waited for
    /// long enough, see `WANT_SETTLE`, and whether one is waiting for less
    /// long. None once the render is no longer wanted at all.
    fn listener(&self) -> Option<(u64, Option<u64>, bool)> {
        let listening = lock(&self.listening);
        if listening.abandoned || listening.touched.elapsed() > IDLE {
            return None;
        }
        let settled = |since: &Instant| since.elapsed() >= WANT_SETTLE;
        let wanted = listening.wanted.filter(|(_, since)| settled(since)).map(|(byte, _)| byte);
        let settling = listening.wanted.is_some_and(|(_, since)| !settled(&since));
        Some((listening.at, wanted, settling))
    }

    /// Wait for the listener to move, a minute at most, or until a reader
    /// that started waiting has waited long enough. False once the render is
    /// no longer wanted at all.
    fn rest(&self) -> bool {
        let listening = lock(&self.listening);
        if listening.abandoned {
            return false;
        }
        let wait = match listening.wanted {
            Some((_, since)) => WANT_SETTLE.saturating_sub(since.elapsed()).max(Duration::from_millis(10)),
            None => Duration::from_secs(60),
        };
        let listening = self.heard.wait_timeout(listening, wait).unwrap_or_else(|e| e.into_inner()).0;
        !listening.abandoned && listening.touched.elapsed() <= IDLE
    }
}

/// What a render's status says, `rendered` as seen from byte `at` when a
/// listener is there: how far the stream is written on from there, else
/// from the top.
fn status(key: &str, meta: &Meta, progress: &Progress, at: Option<u64>) -> MixRender {
    let rendered = match at.and_then(|at| progress.written_from(at)) {
        Some(to) => to,
        None if progress.done => meta.audio_bytes,
        None => progress.prefix(),
    };
    MixRender {
        key: key.to_string(),
        stream: format!("/api/mix/render/{key}/stream/{}", meta.secret),
        seconds: seconds_of(meta.audio_bytes),
        rendered: seconds_of(rendered),
        done: progress.done,
        failed: progress.failed.clone(),
        tracks: meta.tracks.clone(),
    }
}

/// So many renders at once, across every mix: a track's turn, which a
/// render a listener waits on takes before one rendered ahead.
struct Slots {
    /// Turns taken, and listened renders waiting for one.
    taken: Mutex<(usize, usize)>,
    freed: Condvar,
    /// How many at once.
    limit: usize,
}

struct Slot<'a>(&'a Slots);

impl Slots {
    /// A turn, `listened` for a render a listener asked for: one rendered
    /// ahead waits while any of those does.
    fn take(&self, listened: bool) -> Slot<'_> {
        let mut taken = lock(&self.taken);
        if listened {
            taken.1 += 1;
            while taken.0 >= self.limit {
                taken = self.freed.wait(taken).unwrap_or_else(|e| e.into_inner());
            }
            taken.1 -= 1;
        } else {
            while taken.0 >= self.limit || taken.1 > 0 {
                taken = self.freed.wait(taken).unwrap_or_else(|e| e.into_inner());
            }
        }
        taken.0 += 1;
        Slot(self)
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        lock(&self.0.taken).0 -= 1;
        self.0.freed.notify_all();
    }
}

/// A stretch of the stream rendered in order, a track at a time, and
/// encoded by an encoder of its own: the render from the top, or one from a
/// later track, see `Splice`, which a listener far ahead of the render, or
/// a render taking over from another's stream, starts. Each ends where the
/// next one starts.
struct Stretch<'a> {
    renderer: Renderer<'a>,
    output: Output,
    /// Where its own frames start.
    from: u64,
    /// The first sample its encoder is fed.
    fed_from: u64,
}

impl<'a> Stretch<'a> {
    fn top(plan: &'a Plan, stop: u64) -> Result<Self> {
        Ok(Self { renderer: Renderer::new(plan), output: Output::new(0, stop)?, from: 0, fed_from: 0 })
    }

    fn at(plan: &'a Plan, splice: Splice, stop: u64) -> Result<Self> {
        let mut output = Output::new(splice.bytes(), stop)?;
        output.skip = WARM_FRAMES * FRAME_BYTES;
        Ok(Self { renderer: Renderer::from(plan, splice.track), output, from: splice.bytes(), fed_from: splice.fed_from() })
    }

    /// Its next track rendered and what is final with it encoded, or, all
    /// rendered, the last frames.
    fn advance(&mut self, plan: &Plan, file: &std::fs::File, live: &Live, source: &dyn Source, slots: &Slots) -> Result<()> {
        if self.renderer.done() {
            let (from, to) = self.output.finish(file)?;
            live.progress.send_modify(|p| p.add(from, to));
            return Ok(());
        }
        let from = self.renderer.base;
        let slot = slots.take(live.is_listened());
        let part = self.renderer.render_next(|k| fetch(source, plan.ids[k]))?;
        drop(slot);
        let Some((left, right)) = part else { return Ok(()) };
        // What comes before the encoder's first sample is wrong, or another
        // stretch's already.
        let skip = (self.fed_from.saturating_sub(from) as usize).min(left.len());
        let (left, right) = (&left[skip..], &right[skip..]);
        for (left, right) in left.chunks(ENCODE_SECONDS * RATE as usize).zip(right.chunks(ENCODE_SECONDS * RATE as usize)) {
            if self.output.done() {
                break;
            }
            let (from, to) = self.output.encode(file, left, right)?;
            live.progress.send_modify(|p| p.add(from, to));
        }
        Ok(())
    }
}

/// What a render does next.
#[derive(Debug, PartialEq)]
enum Step {
    /// Render the next track of stretch k, for the listener.
    Go(usize),
    /// Render the next track of stretch k, a gap behind or ahead, while the
    /// listener is far enough ahead.
    Fill(usize),
    /// Start a stretch after stretch k, which ends where it starts.
    Jump(usize, Splice),
    /// Nothing wanted: wait for the listener.
    Rest,
}

/// What to render next, of `stretches`, each as where it starts, where it
/// has got to and its next track: where a listener waits beyond what is
/// rendered, the stretch that gets there, or a new one from the track there
/// when the one there has other tracks to render first; else ahead of the
/// listener, at `at`, up to `AHEAD`, and, `resting` there, on again once it
/// is within `RESUME`; else a gap a stretch left behind it, which there is
/// time for. A listener that has only just started waiting somewhere a new
/// stretch would start is waited for, `settling`, rather than the render
/// going on elsewhere for a whole track. A render `whole` goes on to the
/// end, however far ahead of the listener.
#[allow(clippy::too_many_arguments)]
fn step(plan: &Plan, stretches: &[(u64, u64, usize)], progress: &Progress, at: u64, wanted: Option<u64>, settling: bool, resting: bool, whole: bool) -> Step {
    // The stretch at a byte: the last starting at or before it.
    let reaching = |byte: u64| stretches.iter().rposition(|&(from, _, _)| from <= byte).unwrap_or(0);
    // A new stretch for what is wanted at `byte`, when the one there would
    // render other tracks first.
    let jump = |byte: u64| {
        let k = reaching(byte);
        let (_, written, next) = stretches[k];
        Splice::reaching(plan, byte).filter(|jump| jump.bytes() > written && jump.track > next).map(|jump| (k, jump))
    };
    if let Some(wanted) = wanted.filter(|&byte| progress.written_from(byte).is_none()) {
        return match jump(wanted) {
            Some((k, jump)) => Step::Jump(k, jump),
            None => Step::Go(reaching(wanted)),
        };
    }
    if settling && progress.written_from(at).is_none() && jump(at).is_some() {
        return Step::Rest;
    }
    let k = reaching(at);
    let lead = seconds_of(stretches[k].1) - seconds_of(at);
    if whole || lead < if resting { RESUME } else { AHEAD } {
        return Step::Go(k);
    }
    match (0..stretches.len()).find(|&other| other != k) {
        Some(gap) => Step::Fill(gap),
        None => Step::Rest,
    }
}

/// Render `plan` into `file` as its listeners need it, see `step`, from
/// where `splice` takes over when the start of the file is an old render's
/// stream. True when it is all there, false when it stopped for want of a
/// listener.
fn render_all(plan: &Plan, live: &Live, file: &std::fs::File, source: &dyn Source, slots: &Slots, splice: Option<Splice>) -> Result<bool> {
    let end = live.meta.audio_bytes;
    let mut stretches = vec![match splice {
        Some(splice) => Stretch::at(plan, splice, end)?,
        None => Stretch::top(plan, end)?,
    }];
    let mut resting = false;
    loop {
        stretches.retain(|stretch| !stretch.output.done());
        if stretches.is_empty() {
            break;
        }
        let Some((at, wanted, settling)) = live.listener() else { return Ok(false) };
        let progress = live.progress.borrow().clone();
        let laid: Vec<(u64, u64, usize)> = stretches.iter().map(|s| (s.from, s.output.at, s.renderer.next)).collect();
        let step = step(plan, &laid, &progress, at, wanted, settling, resting, live.is_whole());
        match step {
            Step::Go(k) | Step::Fill(k) => {
                resting = matches!(step, Step::Fill(_));
                stretches[k].advance(plan, file, live, source, slots)?;
            }
            Step::Jump(k, splice) => {
                let stop = stretches[k].output.stop;
                stretches[k].output.stop = splice.bytes();
                stretches.insert(k + 1, Stretch::at(plan, splice, stop)?);
                resting = false;
                stretches[k + 1].advance(plan, file, live, source, slots)?;
            }
            Step::Rest => {
                resting = true;
                if !live.rest() {
                    return Ok(false);
                }
            }
        }
    }
    file.sync_data()?;
    let written = live.progress.borrow().prefix();
    ensure!(written == end, "the stream came to {written} bytes without a gap rather than {end}");
    Ok(true)
}

/// The start of an old render's stream, up to where `splice` takes over,
/// copied into `file`.
fn take_over(file: &std::fs::File, live: &Live, old: &Path, splice: Splice) -> Result<()> {
    use std::io::{Read, Seek};
    let bytes = splice.bytes();
    let mut from = std::fs::File::open(old).with_context(|| format!("opening {}", old.display()))?;
    let mut to = file;
    to.seek(std::io::SeekFrom::Start(0))?;
    let copied = std::io::copy(&mut (&mut from).take(bytes), &mut to)?;
    ensure!(copied == bytes, "the old stream had {copied} bytes of the {bytes} taken from it");
    live.progress.send_modify(|p| p.add(0, bytes));
    Ok(())
}

// ------------------------------------------------------------------ service

/// The mixes rendered and being rendered, for as long as the server runs.
pub struct RenderService {
    dir: PathBuf,
    max_bytes: u64,
    source: Arc<dyn Source>,
    live: Arc<Mutex<HashMap<String, Arc<Live>>>>,
    slots: Arc<Slots>,
    ranks: Mutex<(HashSet<String>, HashSet<String>)>,
}

/// A stream found for a request, and what is there of it.
pub struct Opened {
    path: PathBuf,
    meta: Meta,
    live: Option<Arc<Live>>,
}

impl RenderService {
    pub fn from_paths(paths: &crate::pipeline::Paths) -> Self {
        let source = ProviderSource { env_dir: paths.env_dir.clone(), db_path: paths.db_path.clone() };
        let said = std::env::var("STELLY_MIX_CACHE_GB").ok();
        Self::new(paths.mix_dir.clone(), cache_bytes(said.as_deref()), Arc::new(source))
    }

    /// The renders of sets nobody will play soon, which go first when the
    /// cache is over its size, and those of sets still to be played, which
    /// go last; the keeper of set renders says which.
    pub fn set_ranks(&self, stale: HashSet<String>, upcoming: HashSet<String>) {
        *lock(&self.ranks) = (stale, upcoming);
    }

    /// Renders cut short by the last run, which cannot be carried on, are
    /// cleared away.
    pub fn new(dir: PathBuf, max_bytes: u64, source: Arc<dyn Source>) -> Self {
        sweep(&dir);
        Self {
            dir,
            max_bytes,
            source,
            live: Default::default(),
            ranks: Default::default(),
            slots: Arc::new(Slots {
                taken: Mutex::new((0, 0)),
                freed: Condvar::new(),
                limit: std::env::var("STELLY_MIX_RENDERING")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|&n| n > 0)
                    .unwrap_or(RENDERING),
            }),
        }
    }

    fn meta_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// A finished render of `key` on disk, marked as used.
    fn finished(&self, key: &str) -> Option<(PathBuf, Meta)> {
        let meta = read_meta(&self.meta_path(key)).filter(|m| m.complete)?;
        let path = audio_path(&self.dir, key, &meta.secret);
        let file = std::fs::File::options().append(true).open(&path).ok()?;
        if file.metadata().ok()?.len() != meta.total() {
            return None;
        }
        let _ = file.set_modified(SystemTime::now());
        Some((path, meta))
    }

    /// The render whose stream a new render of `plan` takes over from the
    /// furthest along, see `Splice`, among those going on, `live`, and
    /// those on disk: its stream's path, and where.
    fn taken_over(&self, plan: &Plan, live: &HashMap<String, Arc<Live>>) -> Option<(PathBuf, Splice)> {
        let delay = DELAY as f64 / RATE as f64;
        let splice = |meta: &Meta, written: u64| {
            let shared = shared(&plan.marks, &meta.plan);
            let last = meta.tracks.get(shared.checked_sub(1)?)?;
            let mixes_out = last.transition.map_or(last.leaves, |(start, _)| start) - delay;
            Splice::find(plan, shared, mixes_out, written)
        };
        let going = live.values().filter(|job| job.progress.borrow().failed.is_none()).filter_map(|job| {
            let found = splice(&job.meta, job.progress.borrow().prefix())?;
            Some((audio_path(&self.dir, &job.key, &job.meta.secret), found))
        });
        let kept = std::fs::read_dir(&self.dir).into_iter().flatten().flatten().filter_map(|entry| {
            let path = entry.path();
            let key = path.file_stem()?.to_str()?.to_string();
            if path.extension().is_none_or(|e| e != "json") || live.contains_key(&key) {
                return None;
            }
            let meta = read_meta(&path).filter(|meta| meta.complete && shared(&plan.marks, &meta.plan) >= 2)?;
            let found = splice(&meta, meta.audio_bytes)?;
            Some((audio_path(&self.dir, &key, &meta.secret), found))
        });
        going.chain(kept).max_by_key(|(_, splice)| splice.frame)
    }

    /// The render of `plan` for a listener: the one going on, the one on
    /// disk, or a new one, which takes what it can from another's stream,
    /// see `Splice`, and keeps `AHEAD` of the listener. Blocking: it reads
    /// and writes the directory.
    #[cfg(test)]
    pub fn start(&self, plan: Plan) -> Result<MixRender> {
        self.start_at(plan, None)
    }

    /// `start`, by a listener at second `at` of the stream, which is rendered
    /// first, before its top.
    pub fn start_at(&self, plan: Plan, at: Option<f64>) -> Result<MixRender> {
        let key = plan.key.clone();
        let started = self.begin(plan, Mode::Listened, at)?;
        Ok(at.and_then(|_| self.status(&key, at)).unwrap_or(started))
    }

    /// Where each track of `plan` lies along its stream, and how far its
    /// render has got, none being started: with no stream to play while there
    /// is none.
    pub fn look(&self, plan: &Plan) -> MixRender {
        self.status(&plan.key, None).unwrap_or_else(|| MixRender {
            key: plan.key.clone(),
            stream: String::new(),
            seconds: seconds_of(audio_bytes(samples(plan.timeline.end()))),
            rendered: 0.0,
            done: false,
            failed: None,
            tracks: plan.timeline.cues(&plan.ids),
        })
    }

    /// The render of `plan` ahead of time, as `start`, but rendered to the
    /// end with nobody listening, a track at a time when no listener waits
    /// for one, and not counted against `LIVE`: a set's, for the keeper of
    /// set renders.
    pub fn start_whole(&self, plan: Plan) -> Result<MixRender> {
        self.begin(plan, Mode::Whole, None)
    }

    fn begin(&self, plan: Plan, mode: Mode, at: Option<f64>) -> Result<MixRender> {
        let key = plan.key.clone();
        let mut live = lock(&self.live);
        if let Some(job) = live.get(&key) {
            if job.progress.borrow().failed.is_none() {
                job.asked(mode);
                return Ok(job.status(None));
            }
            // Failed: rendered again, from the top, the next time it is
            // asked for. Whoever still reads the old one keeps the file they
            // opened. Asked for ahead, the failure is said first, so the
            // keeper of set renders holds off and goes on to another set
            // rather than starting it over and over, never told.
            let failed = job.status(None);
            remove(&self.dir, &key, &job.meta.secret);
            live.remove(&key);
            if mode == Mode::Whole {
                return Ok(failed);
            }
        }
        if let Some((_, meta)) = self.finished(&key) {
            return Ok(status(&key, &meta, &Progress { written: vec![(0, meta.audio_bytes)], done: true, failed: None }, None));
        }

        std::fs::create_dir_all(&self.dir).with_context(|| format!("creating {}", self.dir.display()))?;
        let mut raw = [0u8; 16];
        rand::Rng::fill(&mut rand::rng(), &mut raw);
        let end = samples(plan.timeline.end());
        let meta = Meta {
            secret: hex(&raw),
            audio_bytes: audio_bytes(end),
            tracks: plan.timeline.cues(&plan.ids),
            complete: false,
            plan: plan.marks.clone(),
        };
        let taken = self.taken_over(&plan, &live);
        let path = audio_path(&self.dir, &key, &meta.secret);
        let file = std::fs::File::create(&path).with_context(|| format!("creating {}", path.display()))?;
        prepare(&file, meta.audio_bytes)?;
        write_meta(&self.meta_path(&key), &meta)?;
        let job = Arc::new(Live::new(key.clone(), meta, mode));
        // Wanted before it begins, or its first track would be rendered first.
        if let Some(at) = at {
            job.is_at(at);
        }
        live.insert(key.clone(), job.clone());
        make_room(&mut live, &key);
        drop(live);

        let (dir, source, slots, all) = (self.dir.clone(), self.source.clone(), self.slots.clone(), self.live.clone());
        let started = job.status(None);
        let thread = job.clone();
        let spawned = std::thread::Builder::new().name(format!("stelly-render-{}", &key[..8])).spawn(move || {
            let job = thread;
            let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // The old render gone meanwhile, this one is rendered whole.
                let splice = taken.and_then(|(old, splice)| take_over(&file, &job, &old, splice).ok().map(|()| splice));
                render_all(&plan, &job, &file, source.as_ref(), &slots, splice)
            }));
            drop(file);
            let mut meta = job.meta.clone();
            match rendered {
                Ok(Ok(true)) => {
                    meta.complete = true;
                    let kept = write_meta(&dir.join(format!("{}.json", job.key)), &meta);
                    job.progress.send_modify(|p| match &kept {
                        Ok(()) => p.done = true,
                        Err(err) => p.failed = Some(format!("{err:#}")),
                    });
                    forget(&all, &job);
                }
                Ok(Ok(false)) => {
                    job.abandon();
                    forget(&all, &job);
                    remove(&dir, &job.key, &meta.secret);
                }
                Ok(Err(err)) => job.progress.send_modify(|p| p.failed = Some(format!("{err:#}"))),
                Err(_) => job.progress.send_modify(|p| p.failed = Some("the render panicked".into())),
            }
        });
        if let Err(err) = spawned {
            forget(&self.live, &job);
            remove(&self.dir, &key, &job.meta.secret);
            return Err(err).context("starting the render");
        }
        let (stale, upcoming) = lock(&self.ranks).clone();
        self.evict(|key| match (stale.contains(key), upcoming.contains(key)) {
            (true, _) => 0,
            (_, true) => 2,
            _ => 1,
        });
        Ok(started)
    }

    /// Have the render of `key` go on to its end if it is going, rather than
    /// stop `AHEAD` of its listener.
    pub fn go_to_the_end(&self, key: &str) {
        if let Some(job) = lock(&self.live).get(key) {
            job.asked(Mode::Whole);
        }
    }

    /// Where the render of `key` stands, if there is one. `at`, the stream's
    /// second the listener is at, keeps the render ahead of it.
    pub fn status(&self, key: &str, at: Option<f64>) -> Option<MixRender> {
        if let Some(job) = lock(&self.live).get(key).cloned() {
            let byte = at.map(|at| job.is_at(at));
            if byte.is_none() {
                job.touch();
            }
            return Some(job.status(byte));
        }
        let (_, meta) = self.finished(key)?;
        Some(status(key, &meta, &Progress { written: vec![(0, meta.audio_bytes)], done: true, failed: None }, None))
    }

    /// The stream of `key`, if `secret` is its own.
    pub fn open(&self, key: &str, secret: &str) -> Option<Opened> {
        if let Some(job) = lock(&self.live).get(key).cloned() {
            if same(&job.meta.secret, secret) {
                let path = audio_path(&self.dir, key, secret);
                return Some(Opened { path, meta: job.meta.clone(), live: Some(job) });
            }
        }
        let (path, meta) = self.finished(key)?;
        same(&meta.secret, secret).then_some(Opened { path, meta, live: None })
    }

    /// The oldest finished renders deleted until all of them, with those
    /// going on, fit in `max_bytes`: those `priority` ranks lowest first,
    /// the oldest of each rank first.
    fn evict(&self, priority: impl Fn(&str) -> u8) {
        let live: Vec<String> = lock(&self.live).keys().cloned().collect();
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return };
        let mut total = 0;
        let mut finished = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(info) = entry.metadata() else { continue };
            if path.extension().is_some_and(|e| e == "mp3") {
                total += info.len();
            }
            let Some(key) = path.file_stem().and_then(|s| s.to_str()).filter(|_| path.extension().is_some_and(|e| e == "json")) else {
                continue;
            };
            if live.iter().any(|k| k == key) {
                continue;
            }
            let Some(meta) = read_meta(&path).filter(|m| m.complete) else { continue };
            let audio = audio_path(&self.dir, key, &meta.secret);
            let Ok(info) = std::fs::metadata(&audio) else { continue };
            finished.push((priority(key), info.modified().unwrap_or(SystemTime::UNIX_EPOCH), info.len(), key.to_string(), meta.secret));
        }
        finished.sort_by_key(|f| (f.0, f.1));
        for (_, _, size, key, secret) in finished {
            if total <= self.max_bytes {
                break;
            }
            remove(&self.dir, &key, &secret);
            total = total.saturating_sub(size);
        }
    }
}

/// Past `LIVE` renders a listener asked for going on, the one listened to
/// longest ago, other than `keep`, is set aside; and past one rendered
/// ahead and nobody listens to, the one asked about longest ago, as the
/// keeper renders one at a time.
fn make_room(live: &mut HashMap<String, Arc<Live>>, keep: &str) {
    for listened in [true, false] {
        let most = if listened { LIVE } else { 1 };
        while live.values().filter(|job| job.is_listened() == listened).count() > most {
            let oldest = live
                .values()
                .filter(|job| job.key != keep && job.is_listened() == listened)
                .min_by_key(|job| lock(&job.listening).touched)
                .map(|job| job.key.clone());
            let Some(key) = oldest else { break };
            if let Some(job) = live.remove(&key) {
                job.abandon();
            }
        }
    }
}

/// How a render is asked for, see `RenderService::start` and `start_whole`.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Listened,
    Whole,
}

/// `job` out of the renders going on, unless another of the same plan has
/// taken its place.
fn forget(live: &Mutex<HashMap<String, Arc<Live>>>, job: &Arc<Live>) {
    let mut live = lock(live);
    if live.get(&job.key).is_some_and(|j| Arc::ptr_eq(j, job)) {
        live.remove(&job.key);
    }
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn audio_path(dir: &Path, key: &str, secret: &str) -> PathBuf {
    dir.join(format!("{key}-{secret}.mp3"))
}

fn read_meta(path: &Path) -> Option<Meta> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Written beside and renamed into place, so a reader never sees half.
fn write_meta(path: &Path, meta: &Meta) -> Result<()> {
    let part = path.with_extension("json.part");
    std::fs::write(&part, serde_json::to_vec(meta)?).with_context(|| format!("writing {}", part.display()))?;
    std::fs::rename(&part, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

/// A render's stream, and its meta if it is still this render's.
fn remove(dir: &Path, key: &str, secret: &str) {
    let _ = std::fs::remove_file(audio_path(dir, key, secret));
    let meta = dir.join(format!("{key}.json"));
    if read_meta(&meta).is_some_and(|m| m.secret == secret) {
        let _ = std::fs::remove_file(meta);
    }
}

/// Everything in `dir` that is not a finished render.
fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    let mut kept = Vec::new();
    for path in &paths {
        let Some(key) = path.file_stem().and_then(|s| s.to_str()).filter(|_| path.extension().is_some_and(|e| e == "json")) else {
            continue;
        };
        let audio = read_meta(path).filter(|m| m.complete).map(|m| (audio_path(dir, key, &m.secret), m.total()));
        match audio {
            Some((audio, total)) if std::fs::metadata(&audio).is_ok_and(|i| i.len() == total) => kept.push(audio),
            _ => {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    for path in paths {
        let is_meta = path.extension().is_some_and(|e| e == "json");
        if !is_meta && !kept.contains(&path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

// --------------------------------------------------------------------- http

/// What a `Range` header asks of `total` bytes.
#[derive(Debug, PartialEq)]
enum Wanted {
    Whole,
    /// From, to, both included.
    Part(u64, u64),
    Unsatisfiable,
}

/// One range, `bytes=a-b`, `bytes=a-` or `bytes=-n`. Several, or one that
/// does not parse, is answered with the whole, as a server may.
fn wanted(range: Option<&str>, total: u64) -> Wanted {
    let Some(spec) = range.and_then(|r| r.trim().strip_prefix("bytes=")) else { return Wanted::Whole };
    if spec.contains(',') {
        return Wanted::Whole;
    }
    let Some((start, end)) = spec.trim().split_once('-') else { return Wanted::Whole };
    let (start, end) = (start.trim(), end.trim());
    let number = |s: &str| s.parse::<u64>().ok();
    match (start.is_empty(), end.is_empty()) {
        // The last n bytes.
        (true, false) => match number(end) {
            Some(0) => Wanted::Unsatisfiable,
            Some(n) if total > 0 => Wanted::Part(total.saturating_sub(n), total - 1),
            Some(_) => Wanted::Unsatisfiable,
            None => Wanted::Whole,
        },
        (false, _) => {
            let Some(from) = number(start) else { return Wanted::Whole };
            let to = if end.is_empty() { Some(u64::MAX) } else { number(end) };
            match to {
                None => Wanted::Whole,
                Some(to) if to < from => Wanted::Whole,
                Some(_) if from >= total => Wanted::Unsatisfiable,
                Some(to) => Wanted::Part(from, to.min(total - 1)),
            }
        }
        (true, true) => Wanted::Whole,
    }
}

/// The stream, or the part of it a `Range` asks for. What is not rendered
/// yet is sent as the render gets to it; the tag at the end is there from
/// the start.
///
/// With `at`, the stream is as if it began at that second of it, at the frame
/// holding it. WebKitGTK gets to a place by reading all there is before it,
/// which in a render begun elsewhere may never come.
pub async fn respond(opened: Opened, range: Option<&str>, at: Option<f64>) -> Response {
    let before = at.map_or(0, byte_at).min(opened.meta.audio_bytes);
    let total = opened.meta.total() - before;
    let (status, first, end) = match wanted(range, total) {
        Wanted::Whole => (StatusCode::OK, 0, total),
        Wanted::Part(first, last) => (StatusCode::PARTIAL_CONTENT, first, last + 1),
        Wanted::Unsatisfiable => {
            return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{total}"))]).into_response();
        }
    };
    let (from, to) = (before + first, before + end);
    let file = if from < opened.meta.audio_bytes {
        let mut file = match tokio::fs::File::open(&opened.path).await {
            Ok(file) => file,
            Err(_) => return (StatusCode::NOT_FOUND, "the render is gone; ask for it again").into_response(),
        };
        if file.seek(std::io::SeekFrom::Start(from)).await.is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, "could not read the render").into_response();
        }
        // Wanting it from here: the render goes on to here if it was resting.
        if let Some(live) = &opened.live {
            live.serve(from);
        }
        Some(file)
    } else {
        None
    };
    let progress = opened.live.as_ref().map(|live| live.progress.subscribe());
    let reading = Reading { file, pos: from, end: to, meta: opened.meta, live: opened.live, progress };
    let body = futures_util::stream::unfold(reading, |mut reading| async move {
        match reading.next().await {
            Ok(Some(bytes)) => Some((Ok(bytes), reading)),
            Ok(None) => None,
            Err(err) => {
                reading.pos = reading.end;
                Some((Err(err), reading))
            }
        }
    });
    let mut response = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "audio/mpeg")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, to - from);
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(header::CONTENT_RANGE, format!("bytes {first}-{}/{total}", end - 1));
    }
    response.body(Body::from_stream(body)).unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// One response's way through a stream.
struct Reading {
    /// None when only the tag is asked for.
    file: Option<tokio::fs::File>,
    pos: u64,
    end: u64,
    meta: Meta,
    live: Option<Arc<Live>>,
    progress: Option<watch::Receiver<Progress>>,
}

impl Reading {
    async fn next(&mut self) -> std::io::Result<Option<Bytes>> {
        if self.pos >= self.end {
            return Ok(None);
        }
        let audio_bytes = self.meta.audio_bytes;
        if self.pos >= audio_bytes {
            let tag = trailer();
            let part = Bytes::copy_from_slice(&tag[(self.pos - audio_bytes) as usize..(self.end - audio_bytes) as usize]);
            self.pos = self.end;
            return Ok(Some(part));
        }
        let available = self.available().await?;
        let len = (available.min(self.end) - self.pos).min(CHUNK) as usize;
        let mut buffer = vec![0u8; len];
        let file = self.file.as_mut().ok_or_else(|| std::io::Error::other("no file to read"))?;
        file.read_exact(&mut buffer).await?;
        self.pos += len as u64;
        if let Some(live) = &self.live {
            live.serve(self.pos);
        }
        Ok(Some(buffer.into()))
    }

    /// How much of the audio is on disk, once it is past `pos`.
    async fn available(&mut self) -> std::io::Result<u64> {
        let audio_bytes = self.meta.audio_bytes;
        let Some(progress) = &mut self.progress else { return Ok(audio_bytes) };
        loop {
            let now = progress.borrow_and_update().clone();
            if let Some(to) = now.written_from(self.pos) {
                return Ok(to);
            }
            if now.done {
                return Ok(audio_bytes);
            }
            if let Some(failed) = now.failed {
                return Err(std::io::Error::other(failed));
            }
            // Waiting here: the render comes here next if this goes on.
            if let Some(live) = &self.live {
                live.want(self.pos, false);
            }
            match tokio::time::timeout(READ_WAIT, progress.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => return Err(std::io::Error::other("the render stopped")),
                Err(_) => return Err(std::io::Error::other("waited too long for the render")),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use stelly_core::api::{Unavailable, Unplayable};
    use super::*;

    const SOURCE_RATE: u32 = 44_100;

    /// A render that failed fetching a track names it, and why in short,
    /// from what the provider said, as the render job words its failure.
    #[test]
    fn a_track_that_cant_be_fetched_is_named_with_why() {
        let said = |id: i64, provider: &str| format!("{:#}", unfetched(anyhow!("{provider}"), id));
        let delisted = said(2369922, "HTTP 404: track 2369922 is not streamable, likely delisted: no url in the answer: {\"a\": 1} (provider 404)");
        assert!(delisted.starts_with("fetching track 2369922: HTTP 404"), "{delisted}");
        assert_eq!(unplayable(&delisted), Some(Unplayable { track: 2369922, why: Unavailable::Gone }));
        let nowhere = said(460256688, "no music provider that is answering has track 460256688");
        assert_eq!(unplayable(&nowhere), Some(Unplayable { track: 460256688, why: Unavailable::NoProvider }));
        let timeout = said(5, "error sending request: operation timed out");
        assert_eq!(unplayable(&timeout), Some(Unplayable { track: 5, why: Unavailable::Unknown }));
        assert_eq!(unplayable("track 7 has no mix analysis"), None, "not a fetch");
        assert_eq!(unplayable("the render panicked"), None);
    }

    /// The app speaks to the set planner and the render in its own types,
    /// which have to read as stelly-mix's on the way in and out.
    #[test]
    fn the_apps_plan_and_request_read_as_stelly_mixs() {
        let request = stelly_core::api::MixSetRequest::from(7, Some("dub".into()), 40.0);
        let read: stelly_mix::api::SetRequest = serde_json::from_value(serde_json::to_value(&request).unwrap()).unwrap();
        assert_eq!((read.first, read.like.as_deref(), read.minutes), (Some(7), Some("dub"), 40.0));
        let defaults = stelly_mix::api::SetRequest::default();
        assert_eq!((read.stretch, read.beam, read.min_transition), (defaults.stretch, defaults.beam, defaults.min_transition));

        let way = Way {
            to: 2,
            score: 0.8,
            sound: 0.7,
            ratio: 1.01,
            key_steps: Some(1),
            energy: None,
            out: 3,
            out_at: (60.0, 75.0),
            into: 1,
            into_at: (8.0, 23.0),
            drop_lands: None,
            cuts_drop: false,
            blend: None,
        };
        let planned = stelly_mix::api::SetPlan { tracks: vec![1, 2], ways: vec![way.clone()], seconds: 300.0, mean_score: 0.8 };
        let plan: stelly_core::api::MixPlan = serde_json::from_value(serde_json::to_value(&planned).unwrap()).unwrap();
        let asked: RenderRequest = serde_json::from_value(serde_json::to_value(&plan).unwrap()).unwrap();
        assert_eq!(asked.tracks, vec![1, 2]);
        assert_eq!(asked.ways, vec![way]);
    }

    /// A track of `seconds` at `bpm`, its phrases eight bars long from 0.
    pub(crate) fn track(bpm: f64, seconds: f64) -> Track {
        let mut track: Track = serde_json::from_value(serde_json::json!({
            "path": "synthetic", "size": 0, "modified": 0, "version": 1, "segments": [],
            "analysis": {
                "seconds": seconds,
                "grid": {"bpm": bpm, "first_beat": 0.0, "rms_ms": 0.0, "on_grid": 1.0, "steady": true},
                "key": null, "loudness": null, "beats": [], "downbeats": [],
                "downbeat_confidence": 1.0, "phrases": [], "sections": []
            }
        }))
        .unwrap();
        let beat = 60.0 / bpm;
        let beats: Vec<f64> = (0..).map(|i| i as f64 * beat).take_while(|&t| t < seconds).collect();
        track.analysis.downbeats = beats.iter().step_by(4).copied().collect();
        track.analysis.phrases = beats.iter().step_by(32).copied().collect();
        track.analysis.beats = beats;
        let phrase = 32.0 * beat;
        track.segments = track
            .analysis
            .phrases
            .iter()
            .filter(|&&start| start + phrase <= seconds)
            .map(|&start| Segment { end: start + phrase, ..empty_phrase(start) })
            .collect();
        track
    }

    /// A kick on every beat over a tone, at `gain`: something to hear the
    /// tempo, the level and the bass swap by.
    fn audio(bpm: f64, seconds: f64, tone: f64, gain: f32) -> Stereo {
        let n = (seconds * SOURCE_RATE as f64) as usize;
        let beat = 60.0 / bpm;
        let samples: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / SOURCE_RATE as f64;
                let since = t % beat;
                let kick = (2.0 * std::f64::consts::PI * 55.0 * since).sin() * (-since * 30.0).exp();
                let pad = 0.3 * (2.0 * std::f64::consts::PI * tone * t).sin();
                gain * (0.6 * kick + pad) as f32
            })
            .collect();
        Stereo { left: samples.clone(), right: samples, rate: SOURCE_RATE }
    }

    pub(crate) fn way(tracks: &[Track], ids: &[i64], k: usize, out: usize, into: usize) -> Way {
        let transition = Transition {
            to: k + 1,
            out,
            into,
            score: 0.5,
            sound: 0.5,
            ratio: 1.0,
            key_steps: None,
            energy: None,
            drop_lands: None,
            cuts_drop: false,
            blend: None,
        };
        Way::of(&transition, &tracks[k], &tracks[k + 1], ids[k + 1])
    }

    /// Three tracks a little apart in tempo and level, each mixed out of its
    /// third phrase into the next one's first.
    fn three() -> (Vec<i64>, Vec<Track>, Vec<Way>, HashMap<i64, Stereo>) {
        let ids = vec![11, 12, 13];
        let bpms = [128.0, 130.0, 126.0];
        let tracks: Vec<Track> = bpms.iter().map(|&bpm| track(bpm, 80.0)).collect();
        let ways = vec![way(&tracks, &ids, 0, 2, 0), way(&tracks, &ids, 1, 2, 0)];
        let audio = ids
            .iter()
            .zip(bpms)
            .zip([(220.0, 0.9), (330.0, 0.4), (277.0, 0.7)])
            .map(|((&id, bpm), (tone, gain))| (id, audio(bpm, 80.0, tone, gain)))
            .collect();
        (ids, tracks, ways, audio)
    }

    struct Synthetic(HashMap<i64, Stereo>);

    impl Source for Synthetic {
        fn stereo(&self, id: i64) -> Result<Stereo> {
            self.0.get(&id).cloned().context("no such track")
        }
    }

    #[test]
    fn ranges_read_as_the_rfc_has_them() {
        assert_eq!(wanted(None, 1000), Wanted::Whole);
        assert_eq!(wanted(Some("bytes=0-"), 1000), Wanted::Part(0, 999));
        assert_eq!(wanted(Some("bytes=100-199"), 1000), Wanted::Part(100, 199));
        assert_eq!(wanted(Some("bytes=900-5000"), 1000), Wanted::Part(900, 999));
        assert_eq!(wanted(Some("bytes=-128"), 1000), Wanted::Part(872, 999));
        assert_eq!(wanted(Some("bytes=-5000"), 1000), Wanted::Part(0, 999));
        assert_eq!(wanted(Some("bytes=1000-"), 1000), Wanted::Unsatisfiable);
        assert_eq!(wanted(Some("bytes=-0"), 1000), Wanted::Unsatisfiable);
        for whole in ["bytes=0-1,5-6", "bytes=a-", "items=0-1", "bytes=5-2", "bytes=-"] {
            assert_eq!(wanted(Some(whole), 1000), Wanted::Whole, "{whole}");
        }
    }

    #[test]
    fn a_reblended_plan_has_another_key_and_marks() {
        let (ids, tracks, ways, _) = three();
        let plain = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        // The second way, into the third track, blended another way.
        let mut cut = ways.clone();
        cut[1].blend = Some(stelly_mix::transitions::Blend::Cut);
        let other = Plan::new(ids.clone(), tracks.clone(), &cut, &HashMap::new()).unwrap();
        assert_ne!(other.key, plain.key);
        assert_eq!(other.marks[..2], plain.marks[..2]);
        assert_ne!(other.marks[2], plain.marks[2]);
        // The first way's blend changes the marks from the second track on.
        let mut swap = ways.clone();
        swap[0].blend = Some(stelly_mix::transitions::Blend::BassSwap);
        let first = Plan::new(ids, tracks, &swap, &HashMap::new()).unwrap();
        assert_ne!(first.key, plain.key);
        assert_ne!(first.key, other.key);
        assert_eq!(first.marks[0], plain.marks[0]);
        assert_ne!(first.marks[1], plain.marks[1]);
    }

    #[test]
    fn an_unblended_plan_keeps_its_old_key() {
        let (ids, tracks, ways, _) = three();
        let plan = Plan::new(ids, tracks, &ways, &HashMap::new()).unwrap();
        assert_eq!(plan.key, "8df0cc5ec825d3060aad4699dc61fa29");
    }

    #[test]
    fn the_timeline_is_the_renders() {
        let (ids, tracks, ways, _) = three();
        let plan = Plan::new(ids.clone(), tracks, &ways, &HashMap::new()).unwrap();
        let t = &plan.timeline;
        // The second track enters on the first's third phrase, played at the
        // first's tempo.
        let phrase = 32.0 * 60.0 / 128.0;
        assert!((t.enters[1] - 2.0 * phrase).abs() < 1e-9);
        assert!((t.leaves[0] - 3.0 * phrase).abs() < 1e-9);
        assert!((t.rates[1] - 130.0 / 128.0).abs() < 1e-12);

        let cues = t.cues(&ids);
        let delay = DELAY as f64 / RATE as f64;
        assert_eq!(cues[0].enters, 0.0);
        assert!((cues[1].enters - (t.enters[1] + delay)).abs() < 1e-9);
        assert!((cues[0].leaves - (t.leaves[0] + delay)).abs() < 1e-9);
        assert!(cues[2].transition.is_none() && cues[2].swap.is_none());
        let (start, end) = cues[0].transition.unwrap();
        assert!(cues[0].swap.is_some_and(|s| s > start && s < end), "the swap inside its transition");
    }

    #[test]
    fn a_plan_on_another_analysis_is_refused() {
        let (ids, tracks, mut ways, _) = three();
        ways[1].out_at.0 += 0.5;
        let refused = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).err().unwrap();
        assert!(format!("{refused:#}").contains("plan the mix again"), "{refused:#}");
        let (_, _, mut ways, _) = three();
        ways[0].to = 99;
        assert!(Plan::new(ids, tracks, &ways, &HashMap::new()).is_err());
    }

    #[test]
    fn the_same_plan_has_the_same_key_and_another_another() {
        let (ids, tracks, ways, _) = three();
        let key = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap().key;
        assert_eq!(key, Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap().key);
        let shorter = Plan::new(ids[..2].to_vec(), tracks[..2].to_vec(), &ways[..1], &HashMap::new()).unwrap().key;
        assert_ne!(key, shorter);
    }

    /// A mix cut into and out of leaves out the silence its first track
    /// starts with and its last one ends on, and everything said of it before
    /// it is rendered is of the shorter stream.
    #[test]
    fn a_mix_starts_and_ends_with_its_music() {
        let (ids, tracks, ways, mut audio) = three();
        let hush = |audio: &mut Stereo, from: f64, to: f64| {
            let (from, to) = ((from * SOURCE_RATE as f64) as usize, ((to * SOURCE_RATE as f64) as usize).min(audio.len()));
            audio.left[from..to].fill(0.0);
            audio.right[from..to].fill(0.0);
        };
        hush(audio.get_mut(&11).unwrap(), 0.0, 4.0);
        hush(audio.get_mut(&13).unwrap(), 70.0, 80.0);
        let music = HashMap::from([(11, (4.0, 80.0)), (12, (0.0, 80.0)), (13, (0.0, 70.0))]);
        let whole = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        let plan = Plan::new(ids.clone(), tracks.clone(), &ways, &music).unwrap();
        assert_ne!(plan.key, whole.key, "never the old render with its silences");
        assert_eq!(plan.marks[1..], whole.marks[1..]);
        let (from, to) = plan.heard;
        assert!((3.9..4.0).contains(&from) && (70.1..70.5).contains(&to), "{from} to {to}");
        let shorter = whole.timeline.end() - plan.timeline.end();
        let rate = plan.timeline.rates[2];
        assert!((shorter - (from + (80.0 - to) * rate)).abs() < 1e-9, "{shorter}");
        // A track's own second is where it was, along a stream that starts later.
        let (cues, before) = (plan.timeline.cues(&ids), whole.timeline.cues(&ids));
        for (cue, before) in cues.iter().zip(&before) {
            assert!((before.own.unwrap().0 - cue.own.unwrap().0 - from).abs() < 1e-9);
        }

        let mut renderer = Renderer::new(&plan);
        let mut left = Vec::new();
        while let Some((l, _)) = renderer.render_next(|k| Ok(audio[&ids[k]].clone())).unwrap() {
            left.extend(l);
        }
        assert_eq!(left.len() as u64, samples(plan.timeline.end()));
        assert!(rms(&left[RATE as usize / 5..RATE as usize]) > 0.05, "the music at once");
        let end = left.len() - (0.6 * RATE as f64) as usize;
        assert!(rms(&left[end..end + RATE as usize / 5]) > 0.05, "to its end");
        assert!(rms(&left[left.len() - RATE as usize / 10..]) < 0.01, "then a breath");

        // The end of a mix carried on is not marked: up to there the two
        // sound alike.
        let short = Plan::new(ids[..2].to_vec(), tracks[..2].to_vec(), &ways[..1], &HashMap::from([(11, (4.0, 80.0)), (12, (0.0, 60.0))])).unwrap();
        assert_eq!(shared(&short.marks, &plan.marks), 2);
        // Silences too short to matter leave a mix as it was.
        let near = HashMap::from([(11, (0.1, 80.0)), (13, (0.0, 79.7))]);
        assert_eq!(Plan::new(ids, tracks, &ways, &near).unwrap().key, whole.key);
    }

    /// One track between two cuts is a mix of one.
    #[test]
    fn a_track_alone_is_rendered_from_its_music_to_its_end() {
        let (_, tracks, _, audio) = three();
        let plan = Plan::new(vec![12], vec![tracks[1].clone()], &[], &HashMap::from([(12, (3.0, 50.0))])).unwrap();
        assert!((plan.timeline.end() - (50.3 - 2.95)).abs() < 1e-9, "{}", plan.timeline.end());
        let mut renderer = Renderer::new(&plan);
        let (left, _) = renderer.render_next(|_| Ok(audio[&12].clone())).unwrap().unwrap();
        assert_eq!(left.len() as u64, samples(plan.timeline.end()));
        assert!(rms(&left[..RATE as usize]) > 0.05);
    }

    /// Track by track, summed, against `render_chain` over the whole set at
    /// once: the same tempo, the same level, the same transitions, to the
    /// sample.
    #[test]
    fn tracks_rendered_one_at_a_time_are_the_whole_set_rendered_at_once() {
        let (ids, tracks, ways, audio) = three();
        let plan = Plan::new(ids.clone(), tracks, &ways, &HashMap::new()).unwrap();
        let leveled = |k: usize| {
            let mut a = audio[&ids[k]].clone();
            level(&mut a, &plan.tracks[k]);
            a
        };

        let mut renderer = Renderer::new(&plan);
        let (mut left, mut right, mut parts) = (Vec::new(), Vec::new(), Vec::new());
        while let Some((l, r)) = renderer.render_next(|k| Ok(audio[&ids[k]].clone())).unwrap() {
            parts.push(left.len() + l.len());
            left.extend(l);
            right.extend(r);
        }
        assert_eq!(left.len() as u64, samples(plan.timeline.end()));
        assert_eq!(right.len(), left.len());
        // Each part ends where the next track comes in.
        assert_eq!(parts[0] as u64, samples(plan.timeline.enters[1]));
        assert_eq!(parts[1] as u64, samples(plan.timeline.enters[2]));

        // The whole set, from the same levelled tracks, at 48 kHz like the
        // stream: its first track sets the rate, so it is resampled first.
        let first = leveled(0);
        let first = Stereo {
            left: crate::pipeline::audio::resample(&first.left, SOURCE_RATE, RATE),
            right: crate::pipeline::audio::resample(&first.right, SOURCE_RATE, RATE),
            rate: RATE,
        };
        let mut first = Some(first);
        let chain: Vec<&Track> = plan.tracks.iter().collect();
        let whole = render_chain(&chain, &plan.transitions, 0.0, plan.tracks[2].analysis.seconds, &Settings::default(), |k| {
            Ok(if k == 0 { first.take().unwrap() } else { leveled(k) })
        })
        .unwrap();
        for (k, cue) in whole.cues.iter().enumerate() {
            assert!((cue.enters - plan.timeline.enters[k]).abs() < 1e-9, "track {k} enters");
            let window = plan.timeline.windows.get(k).map(|w| (w.0, w.1));
            assert_eq!(cue.transition.is_some(), window.is_some());
            if let (Some(a), Some(b)) = (cue.transition, window) {
                assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "track {k}'s transition");
            }
        }

        let second = RATE as usize;
        let n = left.len().min(whole.audio.left.len());
        assert!(n + 2 >= left.len() && n + 2 >= whole.audio.left.len(), "{} against {}", left.len(), whole.audio.left.len());
        let rms = |v: &[f32]| (v.iter().map(|x| (x * x) as f64).sum::<f64>() / v.len().max(1) as f64).sqrt();
        for start in (0..n - second).step_by(second / 2) {
            for (ours, theirs) in [(&left, &whole.audio.left), (&right, &whole.audio.right)] {
                let (ours, theirs) = (&ours[start..start + second], &theirs[start..start + second]);
                let difference: Vec<f32> = ours.iter().zip(theirs).map(|(a, b)| a - b).collect();
                let off = rms(&difference) / rms(theirs).max(1e-6);
                assert!(off < 0.01, "{:.1}s in, the stream strays {off:.4} from the whole render", start as f64 / second as f64);
            }
        }
    }

    #[test]
    fn every_frame_is_as_long_as_the_bitrate_says_and_the_stream_as_declared() {
        let dir = std::env::temp_dir().join(format!("stelly-render-frames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.mp3");
        let n = RATE as u64 * 3 + 777;
        let tone: Vec<f32> = (0..n).map(|i| (0.3 * (i as f64 * 0.05).sin()) as f32).collect();
        let file = std::fs::File::create(&path).unwrap();
        prepare(&file, audio_bytes(n)).unwrap();
        let mut output = Output::new(0, audio_bytes(n)).unwrap();
        for chunk in tone.chunks(10_000) {
            output.encode(&file, chunk, chunk).unwrap();
        }
        output.finish(&file).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len() as u64, audio_bytes(n) + TRAILER_LEN);
        assert_eq!(&bytes[bytes.len() - 128..][..3], b"TAG");
        // Frame headers, every FRAME_BYTES: MPEG-1 Layer III, 192 kbps,
        // 48 kHz, no padding.
        for frame in bytes[..bytes.len() - 128].chunks(FRAME_BYTES as usize) {
            assert_eq!(frame[0], 0xff);
            assert_eq!(frame[1] & 0xfe, 0xfa);
            assert_eq!(frame[2] >> 4, 0b1011, "192 kbps");
            assert_eq!((frame[2] >> 2) & 0b11, 0b01, "48 kHz");
            assert_eq!((frame[2] >> 1) & 1, 0, "no padding");
        }
        // And it decodes to the tone, all of it, and the delay.
        let decoded = stelly_audio::decode::decode_file_stereo(&path).unwrap();
        assert_eq!(decoded.rate, RATE);
        assert!(decoded.len() as u64 >= n + 576, "{} samples decoded of {n}", decoded.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn service(name: &str, audio: HashMap<i64, Stereo>) -> (PathBuf, RenderService) {
        let dir = std::env::temp_dir().join(format!("stelly-render-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let service = RenderService::new(dir.clone(), u64::MAX, Arc::new(Synthetic(audio)));
        (dir, service)
    }

    #[test]
    fn the_mixes_used_longest_ago_go_first_past_the_cap() {
        let dir = std::env::temp_dir().join(format!("stelly-render-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now();
        // Four finished renders of 1000 bytes, the first used longest ago.
        for (i, key) in ["a", "b", "c", "d"].iter().enumerate() {
            let meta = Meta { secret: format!("s{key}"), audio_bytes: 1000 - TRAILER_LEN, tracks: Vec::new(), complete: true, plan: Vec::new() };
            write_meta(&dir.join(format!("{key}.json")), &meta).unwrap();
            let audio = audio_path(&dir, key, &meta.secret);
            std::fs::write(&audio, vec![0u8; 1000]).unwrap();
            let file = std::fs::File::options().append(true).open(&audio).unwrap();
            file.set_modified(now - Duration::from_secs(100 - i as u64 * 10)).unwrap();
        }
        // One cut short by the last run, and a stray.
        let half = Meta { secret: "sx".into(), audio_bytes: 5000, tracks: Vec::new(), complete: false, plan: Vec::new() };
        write_meta(&dir.join("x.json"), &half).unwrap();
        std::fs::write(audio_path(&dir, "x", "sx"), vec![0u8; 10]).unwrap();
        std::fs::write(dir.join("y-sy.mp3"), vec![0u8; 10]).unwrap();

        let service = RenderService::new(dir.clone(), 2500, Arc::new(Synthetic(HashMap::new())));
        assert!(!dir.join("x.json").exists() && !audio_path(&dir, "x", "sx").exists(), "the half render is cleared");
        assert!(!dir.join("y-sy.mp3").exists());
        // Asked for, "a" is the newest now.
        assert!(service.status("a", None).is_some_and(|s| s.done));
        service.evict(|_| 0);
        let left: Vec<bool> = ["a", "b", "c", "d"].iter().map(|key| service.status(key, None).is_some()).collect();
        assert_eq!(left, [true, false, false, true], "the two used longest ago went");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cache_defaults_to_five_gb() {
        assert_eq!(cache_bytes(None), 5_000_000_000);
        assert_eq!(cache_bytes(Some("nonsense")), 5_000_000_000);
        assert_eq!(cache_bytes(Some("2")), 2_000_000_000);
    }

    #[test]
    fn an_upcoming_sets_render_outlives_an_older_ad_hoc_one() {
        let dir = std::env::temp_dir().join(format!("stelly-evict-upcoming-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now();
        for (i, key) in ["a", "b"].iter().enumerate() {
            let meta = Meta { secret: format!("s{key}"), audio_bytes: 1000 - TRAILER_LEN, tracks: Vec::new(), complete: true, plan: Vec::new() };
            write_meta(&dir.join(format!("{key}.json")), &meta).unwrap();
            let audio = audio_path(&dir, key, &meta.secret);
            std::fs::write(&audio, vec![0u8; 1000]).unwrap();
            let file = std::fs::File::options().append(true).open(&audio).unwrap();
            file.set_modified(now - Duration::from_secs(100 - i as u64 * 10)).unwrap();
        }
        let service = RenderService::new(dir.clone(), 1500, Arc::new(Synthetic(HashMap::new())));
        service.evict(|key| if key == "a" { 2 } else { 1 });
        assert!(service.meta_path("a").exists() && !service.meta_path("b").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_sets_are_evicted_first() {
        let dir = std::env::temp_dir().join(format!("stelly-evict-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now();
        // "a" the oldest, "d" the newest; "c" and "d" belong to old sets.
        for (i, key) in ["a", "b", "c", "d"].iter().enumerate() {
            let meta = Meta { secret: format!("s{key}"), audio_bytes: 1000 - TRAILER_LEN, tracks: Vec::new(), complete: true, plan: Vec::new() };
            write_meta(&dir.join(format!("{key}.json")), &meta).unwrap();
            let audio = audio_path(&dir, key, &meta.secret);
            std::fs::write(&audio, vec![0u8; 1000]).unwrap();
            let file = std::fs::File::options().append(true).open(&audio).unwrap();
            file.set_modified(now - Duration::from_secs(100 - i as u64 * 10)).unwrap();
        }
        let service = RenderService::new(dir.clone(), 2500, Arc::new(Synthetic(HashMap::new())));
        let stale = ["c", "d"];
        service.evict(|key| u8::from(!stale.contains(&key)));
        let left: Vec<bool> = ["a", "b", "c", "d"].iter().map(|key| service.meta_path(key).exists()).collect();
        assert_eq!(left, [true, true, false, false], "the old sets' went, the oldest of them first, before any other");
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn body_of(response: Response) -> Vec<u8> {
        axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap().to_vec()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_render_begins_where_its_listener_is_and_looking_starts_none() {
        let (ids, tracks, ways, audio) = three();
        let (dir, service) = service("begins", audio);
        let plan = || Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        let looked = service.look(&plan());
        assert_eq!((looked.stream.as_str(), looked.rendered, looked.tracks.len()), ("", 0.0, 3));
        assert!(service.status(&looked.key, None).is_none(), "nothing is rendered for it");
        // In the last track: nothing before the ones around it.
        let at = looked.seconds - 5.0;
        service.start_at(plan(), Some(at)).unwrap();
        let mut first = None;
        for _ in 0..600 {
            let written = lock(&service.live).get(&looked.key).map(|job| job.progress.borrow().written.clone()).unwrap_or_default();
            if let Some(&(from, _)) = written.iter().find(|(from, to)| to > from) {
                first = Some(from);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(first.is_some_and(|from| from > 0), "{first:?}");
        assert_eq!(service.look(&plan()).seconds, looked.seconds);
        assert!(!service.look(&plan()).stream.is_empty(), "the one going on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_render_is_served_as_it_goes_and_kept_once_done() {
        let (ids, tracks, ways, audio) = three();
        let (dir, service) = service("served", audio);
        let plan = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        let key = plan.key.clone();
        let started = service.start(plan).unwrap();
        assert_eq!(started.tracks.len(), 3);
        assert!(!started.done);
        let secret = started.stream.rsplit('/').next().unwrap().to_string();
        assert!(service.open(&key, "not-it").is_none(), "the secret is the way in");

        // The tag at the end is there before the audio is.
        let opened = service.open(&key, &secret).unwrap();
        let response = respond(opened, Some("bytes=-128"), None).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(&body_of(response).await[..3], b"TAG");

        // The whole stream, read as it is rendered.
        let opened = service.open(&key, &secret).unwrap();
        let total = opened.meta.total();
        let response = respond(opened, None, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_LENGTH], total.to_string().as_str());
        let whole = tokio::time::timeout(Duration::from_secs(120), body_of(response)).await.expect("rendered in time");
        assert_eq!(whole.len() as u64, total);

        // From a second of it on: the same bytes, as a stream of their own.
        let later = |range| respond(service.open(&key, &secret).unwrap(), range, Some(20.01));
        let from = byte_at(20.01) as usize;
        let response = later(None).await;
        assert_eq!((response.status(), response.headers()[header::CONTENT_LENGTH].to_str().unwrap()), (StatusCode::OK, (whole.len() - from).to_string().as_str()));
        assert!(body_of(response).await == whole[from..]);
        let response = later(Some("bytes=100-199")).await;
        assert_eq!(response.headers()[header::CONTENT_RANGE], format!("bytes 100-199/{}", whole.len() - from).as_str());
        assert!(body_of(response).await == whole[from + 100..from + 200]);

        // Done, and kept: asked again, it is the same render.
        let mut status = service.status(&key, None).unwrap();
        for _ in 0..100 {
            if status.done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            status = service.status(&key, None).unwrap();
        }
        assert!(status.done && status.failed.is_none(), "{status:?}");
        assert_eq!(status.rendered, status.seconds);
        let again = service.start(Plan::new(ids, tracks, &ways, &HashMap::new()).unwrap()).unwrap();
        assert_eq!(again.stream, started.stream);
        assert!(again.done);

        // A part, from the finished file.
        let response = respond(service.open(&key, &secret).unwrap(), Some("bytes=1000-1999"), None).await;
        assert_eq!(response.headers()[header::CONTENT_RANGE], format!("bytes 1000-1999/{total}").as_str());
        assert_eq!(body_of(response).await, whole[1000..2000]);

        // A restart keeps what is finished, and nothing else.
        std::fs::write(dir.join("stray.mp3"), b"half").unwrap();
        let (_, restarted) = (dir.clone(), RenderService::new(dir.clone(), u64::MAX, Arc::new(Synthetic(HashMap::new()))));
        assert!(restarted.status(&key, None).is_some_and(|s| s.done));
        assert!(!dir.join("stray.mp3").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_render_keeps_ahead_of_its_listener_and_no_further() {
        // Long enough that `AHEAD` is reached well before the end.
        let ids: Vec<i64> = (1..=8).collect();
        let tracks: Vec<Track> = ids.iter().map(|_| track(128.0, 240.0)).collect();
        let ways: Vec<Way> = (0..7).map(|k| way(&tracks, &ids, k, 12, 0)).collect();
        let audio = ids.iter().map(|&id| (id, audio(128.0, 240.0, 200.0 + id as f64 * 20.0, 0.5))).collect();
        let (dir, service) = service("ahead", audio);
        let plan = Plan::new(ids, tracks, &ways, &HashMap::new()).unwrap();
        let key = plan.key.clone();
        let started = service.start(plan).unwrap();
        assert!(started.seconds > AHEAD + 300.0);

        let (mut status, mut stills) = (service.status(&key, None).unwrap(), 0);
        for _ in 0..600 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let now = service.status(&key, None).unwrap();
            stills = if now.rendered == status.rendered { stills + 1 } else { 0 };
            status = now;
            if stills >= 5 && status.rendered >= AHEAD {
                break;
            }
        }
        assert!(status.rendered >= AHEAD && status.rendered < AHEAD + 240.0, "rendered {}s", status.rendered);
        assert!(!status.done);

        // The listener says it has got on: the render follows.
        let at = status.rendered - RESUME + 60.0;
        let before = status.rendered;
        service.status(&key, Some(at)).unwrap();
        for _ in 0..600 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            status = service.status(&key, None).unwrap();
            if status.rendered >= at + AHEAD - 1.0 {
                break;
            }
        }
        assert!(status.rendered > before + 60.0, "went on to {}s from {before}s", status.rendered);

        // A seek past what is rendered waits for the render, which goes on
        // to it, and gets the bytes the finished file will have there.
        let past = status.rendered + 200.0;
        let byte = samples(past) / FRAME_SAMPLES * FRAME_BYTES;
        let secret = started.stream.rsplit('/').next().unwrap().to_string();
        let range = format!("bytes={byte}-{}", byte + 9999);
        let response = respond(service.open(&key, &secret).unwrap(), Some(&range), None).await;
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        let sought = tokio::time::timeout(Duration::from_secs(120), body_of(response)).await.expect("rendered in time");
        assert_eq!(sought.len(), 10_000);
        assert_eq!(sought[0], 0xff, "a frame starts there");
        assert!(service.status(&key, Some(past)).unwrap().rendered >= past, "rendered there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `count` tracks of `seconds` around 128 bpm, ids from 21, each mixed
    /// out of its phrase `out` into the next one's first; with their audio.
    fn set_of(count: usize, seconds: f64, out: usize) -> (Vec<i64>, Vec<Track>, Vec<Way>, HashMap<i64, Stereo>) {
        let ids: Vec<i64> = (21..21 + count as i64).collect();
        let bpms: Vec<f64> = (0..count).map(|k| 126.0 + (k % 3) as f64 * 2.0).collect();
        let tracks: Vec<Track> = bpms.iter().map(|&bpm| track(bpm, seconds)).collect();
        let ways = (0..count - 1).map(|k| way(&tracks, &ids, k, out, 0)).collect();
        let audio = ids
            .iter()
            .zip(&bpms)
            .enumerate()
            .map(|(k, (&id, &bpm))| (id, audio(bpm, seconds, 200.0 + 37.0 * k as f64, 0.4 + 0.1 * (k % 4) as f32)))
            .collect();
        (ids, tracks, ways, audio)
    }

    /// The finished stream of `plan` from `service`, and the render's
    /// status, once it is all there.
    fn rendered(service: &RenderService, plan: Plan) -> (Vec<u8>, MixRender) {
        let key = plan.key.clone();
        service.start(plan).unwrap();
        // Told the listener is just behind what is rendered from the top, so
        // it renders on in order, all of it.
        let mut at = 0.0;
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            let status = service.status(&key, Some(at)).unwrap();
            at = (status.rendered - 1.0).max(0.0);
            assert!(status.failed.is_none(), "{status:?}");
            if status.done {
                let secret = status.stream.rsplit('/').next().unwrap();
                return (std::fs::read(audio_path(&service.dir, &key, secret)).unwrap(), status);
            }
            assert!(Instant::now() < deadline, "rendered in time");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn rms(v: &[f32]) -> f64 {
        (v.iter().map(|x| (x * x) as f64).sum::<f64>() / v.len().max(1) as f64).sqrt()
    }

    #[test]
    fn a_render_takes_over_late_in_what_it_shares_with_the_old_one() {
        let (ids, tracks, ways, _) = set_of(5, 80.0, 2);
        let plan = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        // Sharing the first three: from the second on, its tail faded out,
        // a second to settle and the encoder's warming, before the third
        // starts mixing out.
        let found = Splice::find(&plan, 3, plan.timeline.windows[2].0, u64::MAX).unwrap();
        assert_eq!(found.track, 2);
        let settled = samples(plan.timeline.leaves[1] + SETTLE);
        assert!(found.fed_from() >= settled && found.fed_from() < settled + FRAME_SAMPLES);
        assert!((found.frame + 2) * FRAME_SAMPLES <= samples(plan.timeline.windows[2].0));
        // The old one mixing out of it earlier, or not written that far, has
        // it taken over earlier, or not at all.
        let earlier = Splice::find(&plan, 3, plan.timeline.leaves[1] + 0.5, u64::MAX).unwrap();
        assert_eq!(earlier.track, 1);
        assert_eq!(Splice::find(&plan, 3, plan.timeline.windows[2].0, found.bytes() - 1).map(|s| s.track), Some(1));
        assert_eq!(Splice::find(&plan, 3, plan.timeline.windows[2].0, 0), None);
        assert_eq!(Splice::find(&plan, 1, f64::INFINITY, u64::MAX), None, "the first track alone is nothing to take");
    }

    /// A mix carried on: the old one's stream up to near its last track's
    /// way out, the same to the byte, then the new one's, which sounds as a
    /// render of it from the top does, splice and all.
    #[test]
    fn a_render_carried_on_takes_the_old_stream_and_sounds_as_a_whole_one() {
        let (ids, tracks, ways, audio) = set_of(5, 80.0, 2);
        let old = Plan::new(ids[..4].to_vec(), tracks[..4].to_vec(), &ways[..3], &HashMap::new()).unwrap();
        let (dir, renders) = service("taken", audio.clone());
        let (old_bytes, _) = rendered(&renders, old);
        let carried = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        let splice = Splice::find(&carried, 4, f64::INFINITY, u64::MAX).unwrap();
        let (bytes, status) = rendered(&renders, Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap());

        let (scratch_dir, scratch) = service("scratch", audio);
        let (whole, whole_status) = rendered(&scratch, carried);
        assert_eq!(bytes.len(), whole.len(), "as long as a render from the top");
        assert_eq!(status.tracks, whole_status.tracks, "with the same cues");
        let at = splice.bytes() as usize;
        assert_eq!(bytes[..at], old_bytes[..at], "the old stream up to the splice");
        assert_eq!(bytes[..at], whole[..at], "which a render from the top has too");
        assert_ne!(bytes[at..], old_bytes[at..old_bytes.len().min(bytes.len())]);

        // Decoded, a second at a time, against the render from the top.
        let decode = |bytes: &[u8], name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            stelly_audio::decode::decode_file_stereo(&path).unwrap()
        };
        let (ours, theirs) = (decode(&bytes, "ours.mp3"), decode(&whole, "theirs.mp3"));
        assert_eq!(ours.len(), theirs.len());
        let second = RATE as usize;
        let spliced = at / FRAME_BYTES as usize * FRAME_SAMPLES as usize;
        let mut worst = (0.0, 0);
        for start in (0..ours.len() - second).step_by(second / 4) {
            for (a, b) in [(&ours.left, &theirs.left), (&ours.right, &theirs.right)] {
                let (a, b) = (&a[start..start + second], &b[start..start + second]);
                let difference: Vec<f32> = a.iter().zip(b).map(|(x, y)| x - y).collect();
                let off = rms(&difference) / rms(b).max(1e-6);
                if off > worst.0 {
                    worst = (off, start);
                }
            }
        }
        println!("a carried-on render strays {:.4} at most from a render from the top", worst.0);
        assert!(
            worst.0 < 0.05,
            "{:.1}s in, {:.1}s from the splice, the stream strays {:.4} from a render from the top",
            worst.1 as f64 / second as f64,
            (worst.1 as f64 - spliced as f64) / second as f64,
            worst.0
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&scratch_dir);
    }

    /// Stretches as `step` sees them, where each starts, has got to, and its
    /// next track.
    #[test]
    fn the_render_goes_where_it_is_waited_for() {
        let (ids, tracks, ways, _) = set_of(6, 80.0, 2);
        let plan = Plan::new(ids, tracks, &ways, &HashMap::new()).unwrap();
        let mut progress = Progress::default();
        progress.add(0, 100 * FRAME_BYTES);
        let top = [(0, 100 * FRAME_BYTES, 1)];
        let last = Splice::entry(&plan, 5).unwrap();
        let beyond = last.bytes() + 50 * FRAME_BYTES;

        // Waited for far ahead: a stretch from the track there.
        assert_eq!(step(&plan, &top, &progress, beyond, Some(beyond), false, false, false), Step::Jump(0, last));
        // Just started waiting there: waited for, rather than a track
        // rendered elsewhere first.
        assert_eq!(step(&plan, &top, &progress, beyond, None, true, false, false), Step::Rest);
        // Waited for where the render from the top goes next: on with it.
        let near = Splice::entry(&plan, 1).unwrap().bytes();
        assert_eq!(step(&plan, &top, &progress, near, Some(near), false, false, false), Step::Go(0));
        // Nothing waited for: ahead of the listener, then, far enough ahead,
        // a gap left behind, then rest.
        assert_eq!(step(&plan, &top, &progress, 0, None, false, false, false), Step::Go(0));
        let mut far = progress.clone();
        let ahead = (AHEAD + 1.0) as u64 * RATE as u64 / FRAME_SAMPLES * FRAME_BYTES;
        far.add(last.bytes(), last.bytes() + ahead);
        let two = [(0, 100 * FRAME_BYTES, 1), (last.bytes(), last.bytes() + ahead, 6)];
        assert_eq!(step(&plan, &two, &far, last.bytes(), None, false, false, false), Step::Fill(0));
        assert_eq!(step(&plan, &two[1..], &far, last.bytes(), None, false, false, false), Step::Rest);
        // Rendered whole, it goes on rather than resting.
        assert_eq!(step(&plan, &two[1..], &far, last.bytes(), None, false, false, true), Step::Go(0));
    }

    /// A source that says which tracks it was asked for, in order.
    struct Counted {
        audio: HashMap<i64, Stereo>,
        asked: Mutex<Vec<i64>>,
    }

    impl Source for Counted {
        fn stereo(&self, id: i64) -> Result<Stereo> {
            self.asked.lock().unwrap().push(id);
            self.audio.get(&id).cloned().context("no such track")
        }
    }

    /// A listener skipping to the last track waits for that track's render,
    /// not for every one before it; the gap is filled afterwards, and the
    /// whole stream is the render from the top's up to where the stretch
    /// for the last track starts, and sounds as it does after.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_far_skip_waits_for_one_track_and_the_gap_is_filled_after() {
        let (ids, tracks, ways, audio) = set_of(6, 80.0, 2);
        let dir = std::env::temp_dir().join(format!("stelly-render-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let counted = Arc::new(Counted { audio: audio.clone(), asked: Mutex::new(Vec::new()) });
        let renders = RenderService::new(dir.clone(), u64::MAX, counted.clone());
        let plan = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        let last = Splice::entry(&plan, 5).unwrap();
        let key = plan.key.clone();
        let started = renders.start(plan).unwrap();
        let secret = started.stream.rsplit('/').next().unwrap().to_string();

        // Into the last track's own part, as a skip there seeks.
        let byte = last.bytes() + 100 * FRAME_BYTES;
        let range = format!("bytes={byte}-{}", byte + 9999);
        let response = respond(renders.open(&key, &secret).unwrap(), Some(&range), None).await;
        let sought = tokio::time::timeout(Duration::from_secs(120), body_of(response)).await.expect("rendered in time");
        assert_eq!(sought.len(), 10_000);
        assert_eq!(sought[0], 0xff, "a frame starts there");
        let asked = counted.asked.lock().unwrap().clone();
        assert!(asked.contains(&ids[5]), "{asked:?}");
        assert!(asked.len() <= 2, "the first track, being rendered when asked, and the last: {asked:?}");

        // The rest follows, and it is all there in the end.
        let deadline = Instant::now() + Duration::from_secs(300);
        let status = loop {
            let status = renders.status(&key, None).unwrap();
            if status.done {
                break status;
            }
            assert!(status.failed.is_none(), "{status:?}");
            assert!(Instant::now() < deadline, "filled in time");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let bytes = std::fs::read(audio_path(&dir, &key, &secret)).unwrap();

        let (scratch_dir, scratch) = service("skip-scratch", audio);
        let (whole, whole_status) = rendered(&scratch, Plan::new(ids, tracks, &ways, &HashMap::new()).unwrap());
        assert_eq!(bytes.len(), whole.len());
        assert_eq!(status.tracks, whole_status.tracks);
        let at = last.bytes() as usize;
        assert_eq!(bytes[..at], whole[..at], "the render from the top's up to the last track's stretch");
        assert_eq!(&bytes[bytes.len() - 128..][..3], b"TAG");
        let decode = |bytes: &[u8], name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            stelly_audio::decode::decode_file_stereo(&path).unwrap()
        };
        let (ours, theirs) = (decode(&bytes, "ours.mp3"), decode(&whole, "theirs.mp3"));
        let second = RATE as usize;
        let mut worst = 0.0f64;
        for start in (0..ours.len().min(theirs.len()) - second).step_by(second / 4) {
            let (a, b) = (&ours.left[start..start + second], &theirs.left[start..start + second]);
            let difference: Vec<f32> = a.iter().zip(b).map(|(x, y)| x - y).collect();
            worst = worst.max(rms(&difference) / rms(b).max(1e-6));
        }
        println!("a skip's stretch strays {worst:.4} at most from a render from the top");
        assert!(worst < 0.05, "the stream strays {worst:.4} from a render from the top");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&scratch_dir);
    }

    /// A plan longer than `AHEAD`: four tracks of 200 s, each mixed out
    /// of its last whole phrase; with its audio.
    fn long_set() -> (Vec<i64>, Vec<Track>, Vec<Way>, HashMap<i64, Stereo>) {
        set_of(4, 200.0, 12)
    }

    /// A render ahead, nobody listening, goes on to the end rather than
    /// resting `AHEAD` in, and is kept.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_render_ahead_goes_to_the_end_with_nobody_listening() {
        let (ids, tracks, ways, audio) = long_set();
        let (dir, service) = service("whole", audio);
        let plan = Plan::new(ids, tracks, &ways, &HashMap::new()).unwrap();
        let key = plan.key.clone();
        let started = service.start_whole(plan).unwrap();
        assert!(started.seconds > AHEAD + 60.0, "{}s", started.seconds);
        let deadline = Instant::now() + Duration::from_secs(600);
        let status = loop {
            // Asked about as the keeper asks, never saying where it is.
            let status = service.status(&key, None).unwrap();
            assert!(status.failed.is_none(), "{status:?}");
            if status.done {
                break status;
            }
            assert!(Instant::now() < deadline, "rendered whole in time: {}s of {}s", status.rendered, status.seconds);
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        assert_eq!(status.rendered, status.seconds);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The keeper's renderer, the real one, planning from `1`'s tracks.
    struct Real<'a>(&'a RenderService, &'a HashMap<i64, Track>);

    impl Real<'_> {
        fn plan(&self, request: &RenderRequest) -> Result<Plan, String> {
            let tracks = request.tracks.iter().map(|id| self.1.get(id).cloned().ok_or("no such track".to_string())).collect::<Result<Vec<_>, _>>()?;
            Plan::new(request.tracks.clone(), tracks, &request.ways, &HashMap::new()).map_err(|err| format!("{err:#}"))
        }
    }

    impl crate::set_renders::Renders for Real<'_> {
        async fn key(&self, request: &RenderRequest) -> Result<String, String> {
            Ok(self.plan(request)?.key)
        }
        async fn ask(&self, request: &RenderRequest) -> Result<crate::set_renders::Asked, String> {
            let render = self.0.start_whole(self.plan(request)?).map_err(|err| format!("{err:#}"))?;
            Ok(crate::set_renders::Asked { done: render.done, failed: render.failed, rendered: render.rendered, seconds: render.seconds })
        }
        fn ready(&self, key: &str) -> bool {
            self.0.status(key, None).is_some_and(|render| render.done)
        }
        fn ranks(&self, stale: HashSet<String>, upcoming: HashSet<String>) {
            self.0.set_ranks(stale, upcoming);
        }
    }

    /// Set `id` of `ids` mixed by `ways`, played on `date`.
    fn set_doc(id: i64, ids: &[i64], ways: &[Way], date: &str) -> stelly_core::sets::SetDoc {
        use stelly_core::sets::{SetDoc, SetTrack, Slot};
        SetDoc {
            id,
            tracks: ids.iter().map(|&id| SetTrack { id, mine: true, open: false, asked_at: None }).collect(),
            plan: serde_json::from_value(serde_json::json!({ "tracks": ids, "ways": ways })).unwrap(),
            slot: Some(Slot { date: Some(date.into()), start: 22 * 60, end: 2 * 60, utc_offset: 0 }),
            opened_at: 5,
            ..Default::default()
        }
    }

    /// Two sets, a long one and a short one after it, ids from 21 and from
    /// 121: their tracks, ways and audio.
    #[allow(clippy::type_complexity)]
    fn two_sets() -> ((Vec<i64>, Vec<Way>), (Vec<i64>, Vec<Way>), HashMap<i64, Track>, HashMap<i64, Stereo>) {
        let (long_ids, long_tracks, long_ways, mut audio) = long_set();
        let (short_ids, short_tracks, short_ways, short_audio) = {
            let (ids, tracks, _, audio) = set_of(2, 80.0, 2);
            let ids: Vec<i64> = ids.iter().map(|id| id + 100).collect();
            let ways: Vec<Way> = (0..1).map(|k| way(&tracks, &ids, k, 2, 0)).collect();
            let audio: HashMap<i64, Stereo> = audio.into_iter().map(|(id, a)| (id + 100, a)).collect();
            (ids, tracks, ways, audio)
        };
        audio.extend(short_audio);
        let library = long_ids.iter().zip(&long_tracks).chain(short_ids.iter().zip(&short_tracks)).map(|(&id, t)| (id, t.clone())).collect();
        ((long_ids, long_ways), (short_ids, short_ways), library, audio)
    }

    /// The keeper of set renders over the real renderer: a set longer than
    /// `AHEAD` is rendered whole, and the next set after it.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_keeper_renders_a_long_set_whole_and_goes_on_to_the_next() {
        use crate::set_renders::Keeper;

        let ((long_ids, long_ways), (short_ids, short_ways), library, audio) = two_sets();
        let (dir, service) = service("keeper", audio);
        let sets = vec![set_doc(1, &long_ids, &long_ways, "2027-01-16"), set_doc(2, &short_ids, &short_ways, "2027-01-17")];
        let now = 1_800_000_000;
        let renders = Real(&service, &library);
        let mut keeper = Keeper::default();
        let deadline = Instant::now() + Duration::from_secs(600);
        while keeper.progress(2) != Some(1.0) {
            keeper.tick(&renders, &sets, now).await;
            assert!(Instant::now() < deadline, "the long set {:?}, the next {:?}", keeper.progress(1), keeper.progress(2));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(keeper.progress(1), Some(1.0), "the long set is rendered whole");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A render ahead that failed says so to whoever asks for it next,
    /// rather than starting over from the top as if nothing had happened;
    /// asked again after that, it is rendered again.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_failed_render_ahead_says_so_before_it_is_rendered_again() {
        let (ids, tracks, ways, mut audio) = set_of(3, 60.0, 2);
        // A track the provider no longer has, as one delisted.
        audio.remove(&ids[2]);
        let (dir, service) = service("failed-ahead", audio);
        let plan = || Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        let key = plan().key.clone();
        let first = service.start_whole(plan()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(120);
        while service.status(&key, None).unwrap().failed.is_none() {
            assert!(Instant::now() < deadline, "failed in time");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let said = service.start_whole(plan()).unwrap();
        assert!(said.failed.as_deref().is_some_and(|why| why.contains(&ids[2].to_string())), "{said:?}");
        assert_eq!(said.stream, first.stream, "the failed render's own status");
        let again = service.start_whole(plan()).unwrap();
        assert!(again.failed.is_none(), "{again:?}");
        assert_ne!(again.stream, first.stream, "rendered again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The keeper over the real renderer, a track of the first set gone
    /// from the provider: the set's render fails, the keeper says why and
    /// goes on to the next set, rather than rendering the first again and
    /// again from the top.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_keeper_goes_on_past_a_set_whose_render_fails() {
        use crate::set_renders::Keeper;

        let ((long_ids, long_ways), (short_ids, short_ways), library, mut audio) = two_sets();
        audio.remove(&long_ids[2]);
        let (dir, service) = service("keeper-failed", audio);
        let sets = vec![set_doc(1, &long_ids, &long_ways, "2027-01-16"), set_doc(2, &short_ids, &short_ways, "2027-01-17")];
        let now = 1_800_000_000;
        let renders = Real(&service, &library);
        let mut keeper = Keeper::default();
        let deadline = Instant::now() + Duration::from_secs(180);
        while keeper.progress(2) != Some(1.0) {
            keeper.tick(&renders, &sets, now).await;
            assert!(Instant::now() < deadline, "the failing set {:?} ({:?}), the next {:?}", keeper.progress(1), keeper.failure(1), keeper.progress(2));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(keeper.failure(1).is_some_and(|why| why.contains(&long_ids[2].to_string())), "{:?}", keeper.failure(1));
        assert!(keeper.progress(1).is_some_and(|done| done < 1.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What taking over saves, and what encoding without the bit reservoir
    /// costs: `cargo test -p stelly-server --release render:: -- --ignored
    /// --nocapture`. Tracks of four minutes, as on the server.
    #[test]
    #[ignore]
    fn how_much_a_carried_on_render_saves() {
        let (ids, tracks, ways, audio) = set_of(9, 240.0, 12);
        let (dir, renders) = service("saves", audio.clone());
        let started = Instant::now();
        rendered(&renders, Plan::new(ids[..8].to_vec(), tracks[..8].to_vec(), &ways[..7], &HashMap::new()).unwrap());
        println!("8 tracks from the top: {:?}", started.elapsed());
        let started = Instant::now();
        rendered(&renders, Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap());
        println!("carried on by one: {:?}", started.elapsed());
        let (scratch_dir, scratch) = service("saves-scratch", audio.clone());
        let started = Instant::now();
        rendered(&scratch, Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap());
        println!("9 tracks from the top: {:?}", started.elapsed());

        // A skip to the last track's own part, as soon as the render starts.
        let (skip_dir, skipped) = service("saves-skip", audio.clone());
        let plan = Plan::new(ids.clone(), tracks.clone(), &ways, &HashMap::new()).unwrap();
        let last = Splice::entry(&plan, 8).unwrap();
        let key = plan.key.clone();
        let started = Instant::now();
        let stream = skipped.start(plan).unwrap().stream;
        let opened = skipped.open(&key, stream.rsplit('/').next().unwrap()).unwrap();
        let range = format!("bytes={}-{}", last.bytes() + 100 * FRAME_BYTES, last.bytes() + 100 * FRAME_BYTES + 9999);
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let sought = runtime.block_on(async { body_of(respond(opened, Some(&range), None).await).await });
        assert_eq!(sought.len(), 10_000);
        println!("a skip to the last of 9 tracks heard after: {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&skip_dir);

        // Signal to noise of a minute of the first track, with hats of
        // noise on its off-beats, the transients the reservoir is for, with
        // the reservoir and without, at the same bitrate, and how long each
        // encodes.
        let source = &audio[&ids[0]];
        let mut noise = 12345u32;
        let beat = 60.0 / tracks[0].bpm().unwrap();
        let mut busy = |channel: &[f32]| -> Vec<f32> {
            let hats: Vec<f32> = channel[..SOURCE_RATE as usize * 60]
                .iter()
                .enumerate()
                .map(|(i, x)| {
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let since = (i as f64 / SOURCE_RATE as f64 + beat / 2.0) % beat;
                    x + 0.3 * (noise as f32 / u32::MAX as f32 - 0.5) * (-since * 40.0).exp() as f32
                })
                .collect();
            crate::pipeline::audio::resample(&hats, SOURCE_RATE, RATE)
        };
        let left = busy(&source.left);
        let right = busy(&source.right);
        for reservoir in [true, false] {
            let mut encoder = Encoder::built(reservoir).unwrap();
            let started = Instant::now();
            let mut bytes = Vec::new();
            for (l, r) in left.chunks(RATE as usize).zip(right.chunks(RATE as usize)) {
                bytes.extend_from_slice(encoder.encode(l, r).unwrap());
            }
            let took = started.elapsed();
            let path = dir.join(format!("reservoir-{reservoir}.mp3"));
            std::fs::write(&path, &bytes).unwrap();
            let decoded = stelly_audio::decode::decode_file_stereo(&path).unwrap();
            let delay = DELAY as usize;
            let n = (decoded.len() - delay).min(left.len()) - RATE as usize;
            let noise: Vec<f32> = (0..n).map(|i| decoded.left[i + delay] - left[i]).collect();
            let snr = 20.0 * (rms(&left[..n]) / rms(&noise)).log10();
            println!("reservoir {reservoir}: {snr:.2} dB signal to noise, encoded in {took:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&scratch_dir);
    }
}
