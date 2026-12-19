//! A mix-analysed track's waveform on its page, as stelly-mix draws it: every
//! bar, every eight-bar phrase, the sections and the drops over the whole
//! track's peaks, which the server keeps. While the track is the one
//! playing, a line follows it and a click seeks there.
//!
//! The DJ view draws the track playing with it too, with the transition out
//! of it laid over, see `Coming`, and, when the track plays from a stream,
//! its line placed by the stream's seconds, see `Along`.

use super::player::Player;
use crate::api::MixSummary;
use crate::backend::backend;
use dioxus::prelude::*;
use std::rc::Rc;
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
) -> Element {
    let player = use_context::<Player>();
    let mut peaks = use_signal(|| None::<Result<Rc<Vec<u8>>, String>>);
    // The server makes the peaks of a track analysed before it kept them on
    // the first ask, and says so with nothing: asked again until they come.
    use_future(move || async move {
        loop {
            match backend().mix_peaks(track_id).await {
                Ok(Some(found)) => return peaks.set(Some(Ok(Rc::new(found)))),
                Ok(None) => tokio::time::sleep(POLL).await,
                Err(err) => return peaks.set(Some(Err(format!("{err:#}")))),
            }
        }
    });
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
        div { class: "mix-wave-legend muted",
            span { i { class: "bar" } "bars" }
            span { i { class: "phrase" } "8-bar phrases" }
            span { i { class: "section" } "sections" }
            span { i { class: "drop" } "drops" }
            if window.is_some() {
                span { i { class: "mix-out" } "mixing out" }
            }
            if swap.is_some() {
                span { i { class: "swap" } "bass swap" }
            }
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
    use super::*;

    #[test]
    fn each_column_is_a_stroke_about_the_middle() {
        let drawn = strokes(&[255, 0, 0, 255]);
        assert_eq!(drawn.columns, 2);
        assert_eq!(drawn.peaks, "M0.5 2.0V98.0M1.5 49.6V50.4");
        assert_eq!(drawn.rms, "M0.5 49.6V50.4M1.5 2.0V98.0");
    }
}
