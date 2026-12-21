//! A mix-analysed track's waveform on its page, as stelly-mix draws it: every
//! bar, every eight-bar phrase, the sections and the drops over the whole
//! track's peaks, which the server keeps. While the track is the one
//! playing, a line follows it and a click seeks there.
//!
//! The DJ view draws the track playing with it too, with the transition out
//! of it laid over, see `Coming`, and, when the track plays from a stream,
//! its line placed by the stream's seconds, see `Along`. Prep's transition
//! editor draws the ways between two tracks as mix points on both, see
//! `WavePoint`.

use super::player::Player;
use crate::api::MixSummary;
use crate::backend::backend;
use dioxus::prelude::*;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often a waveform still being made is asked for again.
const POLL: Duration = Duration::from_secs(3);

/// The transition out of the track, in its own seconds, laid over its
/// waveform: the stretch where it mixes out, which is where the next one
/// comes in, and where the basses swap.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Coming {
    pub window: Option<(f64, f64)>,
    pub swap: Option<f64>,
    /// Where the track before mixed into this one, in this one's own
    /// seconds: where it was entered.
    pub came: Option<(f64, f64)>,
}

/// Where the track playing is in its own seconds while it plays from a
/// stream, a mix's or a mixed queue's run's: the session's position is into
/// its part of the stream, which starts at `start` along it, and its own
/// second `x` lies at `own.0 + x * own.1` there, see `MixCue::own`. `None`
/// for `own` when the server did not say, and the line is not drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Along {
    pub start: f64,
    pub own: Option<(f64, f64)>,
}

impl Along {
    /// The track's own second at `position` into its part of the stream.
    pub fn own_at(&self, position: f64) -> Option<f64> {
        let (offset, rate) = self.own?;
        (rate > 0.0).then(|| (self.start + position - offset) / rate)
    }

    /// The track's own second at second `at` of the stream.
    pub fn own_of(&self, at: f64) -> Option<f64> {
        self.own_at(at - self.start)
    }
}

/// The track mixed into, drawn under the one playing: its peaks, where its
/// phrase mixed into starts (`into_at`, its own seconds) and how much slower
/// it plays than its own tempo (`ratio`, above 1 it is slowed), where the
/// outgoing phrase it lines up with starts and ends (`out_at`, the outgoing
/// track's seconds) and how long it is (`seconds`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Incoming {
    pub track_id: i64,
    pub into_at: (f64, f64),
    pub ratio: f64,
    pub out_at: (f64, f64),
    pub seconds: f64,
}

/// Where in the outgoing track's seconds the incoming lane's drawn audio
/// starts and ends: the incoming track's own seconds scaled by `ratio`,
/// since it plays that much slower, and placed so that `into_at.0` lies under
/// `out_at.0`; clipped to the outgoing track, `0` to `length`. It goes on to
/// the end of the outgoing lane.
pub fn incoming_span(out_at: (f64, f64), into_at: (f64, f64), ratio: f64, length: f64) -> (f64, f64) {
    (incoming_start(out_at, into_at, ratio).clamp(0.0, length), length)
}

/// Where the incoming track's first second lies in the outgoing track's
/// seconds, before any clipping: negative when the phrase it comes in on is
/// early enough that its start falls before the outgoing track's.
pub fn incoming_start(out_at: (f64, f64), into_at: (f64, f64), ratio: f64) -> f64 {
    out_at.0 - into_at.0 * ratio
}

/// A way between the track and the one mixed into, drawn as a mark on
/// each: where it mixes out of this one, its own seconds, and where it
/// comes into the next, that one's. The marks of one way share a colour,
/// and the chosen way's are drawn bolder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WavePoint {
    pub out: f64,
    pub into: f64,
    pub chosen: bool,
}

/// How many colours mix points take, `mix-point c0` and on.
const POINT_COLOURS: usize = 4;

/// How wide a mix point answers a click, of the waveform's width.
const POINT_HIT: f64 = 0.012;

/// How many tracks' peaks are kept: the track playing, the next and the few
/// before, with room for the shelf's and the picker's.
const PEAKS_KEPT: usize = 32;

/// The peaks of the last tracks asked for, newest last, so the waveform of
/// the track coming next is drawn at once when it starts.
static PEAKS: Mutex<VecDeque<(i64, Arc<Vec<u8>>)>> = Mutex::new(VecDeque::new());

fn known_peaks(track_id: i64) -> Option<Arc<Vec<u8>>> {
    PEAKS.lock().ok()?.iter().find(|(id, _)| *id == track_id).map(|(_, peaks)| peaks.clone())
}

fn keep_peaks(track_id: i64, peaks: Arc<Vec<u8>>) {
    let Ok(mut kept) = PEAKS.lock() else { return };
    kept.retain(|(id, _)| *id != track_id);
    kept.push_back((track_id, peaks));
    while kept.len() > PEAKS_KEPT {
        kept.pop_front();
    }
}

/// A track's peaks, kept or asked for until the server has them: it makes
/// the peaks of a track analysed before it kept them on the first ask, and
/// says so with nothing.
async fn peaks_of(track_id: i64) -> Result<Arc<Vec<u8>>, String> {
    if let Some(known) = known_peaks(track_id) {
        return Ok(known);
    }
    loop {
        match backend().mix_peaks(track_id).await {
            Ok(Some(found)) => {
                let found = Arc::new(found);
                keep_peaks(track_id, found.clone());
                return Ok(found);
            }
            Ok(None) => tokio::time::sleep(POLL).await,
            Err(err) => return Err(crate::ui::generate::failure(&err)),
        }
    }
}

/// Have the waveform of `track_id` ready before it is shown: its analysis
/// and its peaks, kept for when it starts.
pub async fn prefetch(track_id: i64) {
    super::screens::prefetch_mix_state(track_id).await;
    let _ = peaks_of(track_id).await;
}

/// A track's peaks: at once when they are kept, else once they come.
fn use_peaks(track_id: i64) -> Signal<Option<Result<Rc<Vec<u8>>, String>>> {
    let mut peaks = use_signal(|| known_peaks(track_id).map(|known| Ok(Rc::new((*known).clone()))));
    use_future(move || async move {
        if peaks.peek().is_some() {
            return;
        }
        let found = peaks_of(track_id).await.map(|found| Rc::new((*found).clone()));
        peaks.set(Some(found));
    });
    peaks
}

#[component]
pub fn MixWave(
    track_id: i64,
    summary: MixSummary,
    /// The transition out of it, drawn over it.
    #[props(default)]
    coming: Option<Coming>,
    /// How its line follows a stream rather than the track itself; a click
    /// seeks only when the track plays itself.
    #[props(default)]
    along: Option<Along>,
    /// The track mixed into, drawn under it.
    #[props(default)]
    incoming: Option<Incoming>,
    /// Ways to mix into the incoming track, marked on both.
    #[props(default)]
    points: Vec<WavePoint>,
    /// A click on mix point `i` of `points`.
    #[props(default)]
    on_point: Option<EventHandler<usize>>,
) -> Element {
    let player = use_context::<Player>();
    let peaks = use_peaks(track_id);
    // The strokes, worked out once per waveform rather than on every move of
    // the playhead.
    let drawn = use_memo(move || match &*peaks.read() {
        Some(Ok(peaks)) => Some(strokes(peaks)),
        _ => None,
    });
    let mut mounted = use_signal(|| None::<Rc<MountedData>>);

    // Without its peaks yet, the marks still go across as many columns as
    // the server draws.
    let columns = drawn.read().as_ref().map_or(1000, |d| d.columns).max(1);
    let seconds = summary.seconds.max(0.001);
    let x = |t: f64| t / seconds * columns as f64;
    let marks = |times: &[f64]| times.iter().map(|&t| x(t)).collect::<Vec<f64>>();
    let (bars, phrases, sections, drops) =
        (marks(&summary.downbeats), marks(&summary.phrase_starts), marks(&summary.sections), marks(&summary.drops));

    let playing = player.queue.read().get(*player.index.read()).is_some_and(|t| t.id == track_id);
    let seekable = playing && along.is_none();
    let coming = coming.unwrap_or_default();
    let window = coming.window.map(|(from, to)| (x(from), (x(to) - x(from)).max(0.0)));
    let came = coming.came.map(|(from, to)| (x(from), (x(to) - x(from)).max(0.0)));
    let swap = coming.swap.map(x);
    let seek = move |evt: MouseEvent| {
        if !seekable {
            return;
        }
        let Some(element) = mounted() else { return };
        let at = evt.client_coordinates().x;
        spawn(async move {
            let Ok(rect) = element.get_client_rect().await else { return };
            if rect.width() > 0.0 {
                player.seek(((at - rect.origin.x) / rect.width()).clamp(0.0, 1.0) * seconds);
            }
        });
    };

    rsx! {
        div {
            class: if seekable { "mix-wave playing" } else { "mix-wave" },
            title: if seekable { "Click to play from here" } else { "" },
            onmounted: move |cx| mounted.set(Some(cx.data())),
            onclick: seek,
            svg {
                view_box: "0 0 {columns} 100",
                preserve_aspect_ratio: "none",
                if let Some((left, width)) = came {
                    rect { class: "mix-in", x: "{left}", y: "0", width: "{width}", height: "100" }
                }
                if let Some((left, width)) = window {
                    rect { class: "mix-out", x: "{left}", y: "0", width: "{width}", height: "100" }
                }
                for at in bars {
                    line { class: "bar", x1: "{at}", x2: "{at}", y1: "0", y2: "100" }
                }
                if let Some(drawn) = &*drawn.read() {
                    path { class: "peak", d: "{drawn.peaks}" }
                    path { class: "rms", d: "{drawn.rms}" }
                }
                for at in phrases {
                    line { class: "phrase", x1: "{at}", x2: "{at}", y1: "0", y2: "100" }
                }
                for at in sections {
                    line { class: "section", x1: "{at}", x2: "{at}", y1: "0", y2: "100" }
                }
                for at in drops {
                    line { class: "drop", x1: "{at}", x2: "{at}", y1: "0", y2: "100" }
                }
                if let Some(at) = swap {
                    line { class: "swap", x1: "{at}", x2: "{at}", y1: "0", y2: "100" }
                }
                for (i, point) in points.iter().enumerate() {
                    PointMark { key: "{i}", i, at: x(point.out), chosen: point.chosen, hit: columns as f64 * POINT_HIT, on_point }
                }
            }
            if let Some((left, _)) = came {
                span { class: "mix-wave-tag came", style: "left: {left / columns as f64 * 100.0:.3}%", "came in" }
            }
            if let Some((left, _)) = window {
                span { class: "mix-wave-tag", style: "left: {left / columns as f64 * 100.0:.3}%", "next in" }
            }
            if let Some(at) = swap {
                span { class: "mix-wave-tag swap", style: "left: {at / columns as f64 * 100.0:.3}%", "bass swap" }
            }
            match &*peaks.read() {
                None => rsx! { div { class: "mix-wave-note muted", "reading the whole track…" } },
                Some(Err(err)) => rsx! { div { class: "mix-wave-note muted", "{err}" } },
                Some(Ok(_)) => rsx! {},
            }
            if playing {
                Playhead { seconds, along }
            }
        }
        if let Some(incoming) = incoming {
            for incoming in std::iter::once(incoming) {
                IncomingLane { key: "{incoming.track_id}", incoming, seconds, window: coming.window, points: points.clone(), on_point }
            }
        }
        div { class: "mix-wave-legend muted",
            span { i { class: "bar" } "bars" }
            span { i { class: "phrase" } "8-bar phrases" }
            span { i { class: "section" } "sections" }
            span { i { class: "drop" } "drops" }
            if came.is_some() {
                span { i { class: "mix-in" } "mixed in" }
            }
            if window.is_some() {
                span { i { class: "mix-out" } "mixing out" }
            }
            if swap.is_some() {
                span { i { class: "swap" } "bass swap" }
            }
        }
    }
}

/// A mix point's mark at `at` along the drawing, `hit` wide to click.
#[component]
fn PointMark(i: usize, at: f64, chosen: bool, hit: f64, on_point: Option<EventHandler<usize>>) -> Element {
    let colour = i % POINT_COLOURS;
    rsx! {
        g {
            class: if chosen { "mix-point c{colour} chosen" } else { "mix-point c{colour}" },
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                if let Some(on_point) = on_point {
                    on_point.call(i);
                }
            },
            title { if chosen { "the mix point chosen" } else { "mix here instead" } }
            rect { class: "mix-point-hit", x: "{at - hit / 2.0}", y: "0", width: "{hit}", height: "100" }
            line { x1: "{at}", x2: "{at}", y1: "0", y2: "100" }
        }
    }
}

/// The incoming track's lane under the outgoing waveform, thinner, on the
/// outgoing track's time axis: `seconds` long, with the transition `window`
/// shaded across it as across the lane above, and the mix points' marks in
/// its own seconds.
#[component]
fn IncomingLane(
    incoming: Incoming,
    seconds: f64,
    window: Option<(f64, f64)>,
    #[props(default)] points: Vec<WavePoint>,
    #[props(default)] on_point: Option<EventHandler<usize>>,
) -> Element {
    let peaks = use_peaks(incoming.track_id);
    let drawn = use_memo(move || match &*peaks.read() {
        Some(Ok(peaks)) => Some(strokes(peaks)),
        _ => None,
    });
    let columns = 1000.0;
    let x = |t: f64| t / seconds * columns;
    let (shown_from, _) = incoming_span(incoming.out_at, incoming.into_at, incoming.ratio, seconds);
    // Its first second, which may lie before the outgoing track's start; the
    // svg clips what does.
    let start = x(incoming_start(incoming.out_at, incoming.into_at, incoming.ratio));
    let window = window.map(|(from, to)| (x(from), (x(to) - x(from)).max(0.0)));
    rsx! {
        div { class: "mix-wave mix-wave-in",
            svg { view_box: "0 0 {columns} 100", preserve_aspect_ratio: "none",
                if let Some((from, width)) = window {
                    rect { class: "mix-out", x: "{from}", y: "0", width: "{width}", height: "100" }
                }
                if let Some(drawn) = &*drawn.read() {
                    g { transform: "translate({start} 0) scale({x(incoming.seconds * incoming.ratio) / drawn.columns.max(1) as f64} 1)",
                        path { class: "peak", d: "{drawn.peaks}" }
                        path { class: "rms", d: "{drawn.rms}" }
                    }
                }
                // Each way's point in this track's own seconds, where it
                // lies as the lane is lined up.
                for (i, point) in points.iter().enumerate() {
                    PointMark { key: "{i}", i, at: start + x(point.into * incoming.ratio), chosen: point.chosen, hit: columns * POINT_HIT, on_point }
                }
            }
            span { class: "mix-wave-tag", style: "left: {x(shown_from) / columns * 100.0:.3}%", "coming in" }
        }
    }
}

/// Where the track playing is, its own component so that the position,
/// which moves twice a second, redraws this line and not the waveform. Not
/// drawn for a stream that does not say where the track's seconds lie.
#[component]
fn Playhead(seconds: f64, along: Option<Along>) -> Element {
    let player = use_context::<Player>();
    let position = player.position.read().0;
    let own = match along {
        Some(along) => along.own_at(position),
        None => Some(position),
    };
    let Some(own) = own else {
        return rsx! {};
    };
    let left = (own / seconds * 100.0).clamp(0.0, 100.0);
    rsx! {
        div { class: "mix-wave-head", style: "left: {left}%" }
    }
}

/// A waveform as SVG paths, a vertical stroke per column mirrored about the
/// middle: the loudest sample's, and inside it the RMS's.
#[derive(Clone, PartialEq)]
struct Strokes {
    columns: usize,
    peaks: String,
    rms: String,
}

fn strokes(bytes: &[u8]) -> Strokes {
    let columns = bytes.len() / 2;
    let (mut peaks, mut rms) = (String::with_capacity(columns * 18), String::with_capacity(columns * 18));
    for (i, column) in bytes.chunks_exact(2).enumerate() {
        stroke(&mut peaks, i, column[0]);
        stroke(&mut rms, i, column[1]);
    }
    Strokes { columns, peaks, rms }
}

/// Column `i` as tall as `level` of 255, never quite nothing, so silence
/// still reads as a line.
fn stroke(d: &mut String, i: usize, level: u8) {
    use std::fmt::Write;
    let half = (level as f64 / 255.0 * 48.0).max(0.4);
    let _ = write!(d, "M{i}.5 {:.1}V{:.1}", 50.0 - half, 50.0 + half);
}

#[cfg(test)]
mod tests {

    #[test]
    fn kept_peaks_are_found_and_the_oldest_go() {
        let base = 9_100_000;
        keep_peaks(base, Arc::new(vec![1, 2, 3]));
        assert_eq!(known_peaks(base).as_deref(), Some(&vec![1, 2, 3]));
        keep_peaks(base, Arc::new(vec![4]));
        assert_eq!(known_peaks(base).as_deref(), Some(&vec![4]), "asked again, the newer kept");
        for k in 1..=PEAKS_KEPT as i64 {
            keep_peaks(base + k, Arc::new(vec![]));
        }
        assert_eq!(known_peaks(base), None, "the oldest went past the limit");
        assert!(known_peaks(base + PEAKS_KEPT as i64).is_some());
    }
    use super::*;

    #[test]
    fn each_column_is_a_stroke_about_the_middle() {
        let drawn = strokes(&[255, 0, 0, 255]);
        assert_eq!(drawn.columns, 2);
        assert_eq!(drawn.peaks, "M0.5 2.0V98.0M1.5 49.6V50.4");
        assert_eq!(drawn.rms, "M0.5 49.6V50.4M1.5 2.0V98.0");
    }

    #[test]
    fn the_incoming_lane_starts_under_the_way_out() {
        assert_eq!(incoming_span((180.0, 212.0), (16.0, 48.0), 1.0, 300.0), (164.0, 300.0));
    }

    #[test]
    fn a_slowed_incoming_track_is_drawn_longer() {
        let (start, _) = incoming_span((180.0, 212.0), (16.0, 48.0), 1.05, 300.0);
        assert!((start - (180.0 - 16.0 * 1.05)).abs() < 1e-9);
    }

    #[test]
    fn the_lane_starts_unclipped_where_the_track_begins() {
        assert_eq!(incoming_start((10.0, 40.0), (30.0, 60.0), 1.0), -20.0);
    }

    #[test]
    fn the_lane_is_clipped_to_the_track() {
        assert_eq!(incoming_span((10.0, 40.0), (30.0, 60.0), 1.0, 300.0), (0.0, 300.0));
        assert_eq!(incoming_span((290.0, 300.0), (0.0, 8.0), 1.0, 295.0), (290.0, 295.0));
        assert_eq!(incoming_span((400.0, 410.0), (0.0, 8.0), 1.0, 300.0), (300.0, 300.0));
    }
}
