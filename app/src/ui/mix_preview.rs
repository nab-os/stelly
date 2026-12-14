//! A way out of a track heard on asking, from "Where to go next": the server
//! renders the two tracks as a mix of two, this one then the one the way goes
//! into, and the part around the transition is played, from a little before
//! it starts to a little after it ends.
//!
//! A render goes a track at a time, so the first track has to be rendered
//! whole before the transition can be heard, which can take a while; the row
//! says what the server is on meanwhile. Renders are kept by plan, so a way
//! heard again plays at once.
//!
//! The preview plays in an element of its own, `assets/preview.js`, not the
//! session's: it is this device's alone, and the session's element follows
//! the session. While it plays, the session is paused if its sound comes out
//! here, and played again after: heard over the session's music, a
//! transition could not be judged, and turned down under it, the session's
//! clock would run on through music nobody hears. Pausing goes through the
//! session as a media key's pause does, so every device sees it held. One
//! preview plays at a time. A rehearsal keeps the session held from one
//! transition to the next, and plays it again only once it is over.

use super::icons;
use crate::api::{MixPlan, MixRender, MixWay};
use crate::backend::backend;
use dioxus::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Seconds heard before the transition starts and after it ends: enough to
/// hear the track going out as it was, and the next one as it goes on.
const LEAD: f64 = 8.0;
const TAIL: f64 = 8.0;

/// How often the render is asked about while the preview waits for it.
const POLL: Duration = Duration::from_millis(1500);

/// The preview asked for last, shared by the rows of one list.
#[derive(Clone, Copy)]
pub struct Previewing(Signal<Option<Preview>>, Rehearsing);

/// The transitions a rehearsal has still to play after the one being heard,
/// `None` when no rehearsal is going.
type Rehearsing = Signal<Option<Vec<(i64, MixWay)>>>;

/// Which way is being heard, and how far it has got. `id` tells this ask
/// from an earlier one of the same way, whose task may still be finishing.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    to: i64,
    /// Where the way heard mixes out, which tells it from another way into
    /// the same track.
    out_at: (f64, f64),
    id: u64,
    hearing: Hearing,
}

#[derive(Clone, Debug, PartialEq)]
enum Hearing {
    /// The render asked for.
    Asking,
    /// The render is not yet past the transition: still on this track, or
    /// on the next one, which the transition is part of.
    Rendering { next: bool },
    /// Rendered; the element fetching the stream and starting.
    Starting,
    /// Playing, 0 to 1 through the stretch heard.
    Playing(f64),
    Failed(String),
}

/// The stretch of a two-track render heard, in the stream's seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    start: f64,
    end: f64,
}

/// Whether the render covers the window yet.
#[derive(Debug, PartialEq)]
enum Ready {
    Yes,
    Behind { next: bool },
    Failed(String),
}

/// What the preview's element said.
#[derive(Debug, PartialEq)]
enum Heard {
    Started,
    At(f64),
    /// It is over: played to the end, stopped, or failed with a message.
    Over { message: Option<String>, reason: String },
}

/// Share one preview among the rows below, and stop it when they go, with
/// the page.
pub fn use_previews() {
    let previewing = use_signal(|| None);
    let rehearsing = use_signal(|| None);
    use_context_provider(|| Previewing(previewing, rehearsing));
    use_drop(move || {
        let mut rehearsing = rehearsing;
        rehearsing.set(None);
        document::eval("window.stellyPreview && window.stellyPreview.stop('left');");
        document::eval(RELEASE);
    });
}

/// Whether the transition of `way` is the one being heard, for its gap to
/// show it.
pub fn is_heard(previewing: Previewing, way: &MixWay) -> bool {
    let heard = previewing.0.read().as_ref().is_some_and(|p| p.to == way.to && p.out_at == way.out_at);
    heard
}

/// The previews shared by the rows, taken in a component as it renders.
pub fn use_shared() -> Previewing {
    use_context::<Previewing>()
}

/// Whether a rehearsal is going.
#[allow(dead_code)] // kept for Prep, part 2
pub fn is_rehearsing(previewing: Previewing) -> bool {
    previewing.1.read().is_some()
}

/// The context to rehearse with, taken in a component as it renders.
#[allow(dead_code)] // kept for Prep, part 2
pub fn use_rehearse() -> impl Fn(Vec<(i64, MixWay)>) + Copy {
    let previewing = use_context::<Previewing>();
    move |steps| rehearse(previewing, steps)
}

/// Play the transitions `steps` one after the other, in place of whatever
/// was being heard; or, while a rehearsal is going, stop it.
#[allow(dead_code)] // kept for Prep, part 2
fn rehearse(previewing: Previewing, steps: Vec<(i64, MixWay)>) {
    let mut rehearsing = previewing.1;
    if rehearsing.peek().is_some() {
        return stop(previewing);
    }
    let mut steps = steps.into_iter();
    if let Some((from, way)) = steps.next() {
        start(previewing, from, way);
        rehearsing.set(Some(steps.collect()));
    }
}

/// The row's button: hear the way from `from`, or stop hearing it.
#[component]
pub fn Hear(from: i64, way: MixWay) -> Element {
    let previewing = use_context::<Previewing>();
    let (to, out_at) = (way.to, way.out_at);
    let busy = previewing
        .0
        .read()
        .as_ref()
        .is_some_and(|p| p.to == to && p.out_at == out_at && !matches!(p.hearing, Hearing::Failed(_)));

    rsx! {
        button {
            class: "icon-btn",
            title: if busy { "stop" } else { "hear the transition" },
            onclick: move |event: Event<MouseData>| {
                event.stop_propagation();
                if busy {
                    stop(previewing);
                } else {
                    start(previewing, from, way.clone());
                }
            },
            if busy { {icons::stop()} } else { {icons::play()} }
        }
    }
}

/// Under the row's transition, how its preview is getting on, or why it
/// failed; nothing while it is not being heard.
#[component]
pub fn HearLine(to: i64) -> Element {
    let previewing = use_context::<Previewing>();
    let hearing = previewing.0.read().as_ref().filter(|p| p.to == to).map(|p| p.hearing.clone());
    let Some(hearing) = hearing else {
        return rsx! {};
    };
    rsx! {
        span { class: "mix-hear",
            match hearing {
                Hearing::Failed(message) => rsx! {
                    span { class: "mix-hear-failed ellipsis", title: "{message}", "{message}" }
                },
                Hearing::Playing(progress) => rsx! {
                    span { class: "muted", "hearing the transition" }
                    div { class: "bar", div { style: "transform: scaleX({progress:.3})" } }
                },
                waiting => rsx! {
                    span { class: "muted", "{waiting_label(&waiting)}" }
                    div { class: "bar waiting", div {} }
                },
            }
        }
    }
}

fn waiting_label(hearing: &Hearing) -> &'static str {
    match hearing {
        Hearing::Rendering { next: false } => "rendering this track up to the transition…",
        Hearing::Rendering { next: true } => "rendering the transition…",
        Hearing::Starting => "starting…",
        _ => "asking for the render…",
    }
}

/// Stop the preview, whichever way it is of and however far it has got.
fn stop(previewing: Previewing) {
    end_rehearsal(previewing);
    stop_preview(previewing);
}

/// Lets the session go when a rehearsal's step kept it held for the next,
/// see `assets/preview.js`, playing it again unless it was taken up since.
const RELEASE: &str = "window.stellyHeld && window.stellyHeld.resume();";

/// The rehearsal going is over: no more steps, and the session held between
/// them let go.
fn end_rehearsal(previewing: Previewing) {
    let mut rehearsing = previewing.1;
    if rehearsing.peek().is_some() {
        rehearsing.set(None);
    }
    document::eval(RELEASE);
}

/// Stop the preview heard, leaving a rehearsal to go on.
fn stop_preview(previewing: Previewing) {
    let mut signal = previewing.0;
    let id = signal.peek().as_ref().map(|p| p.id);
    signal.set(None);
    if let Some(id) = id {
        document::eval(&format!(
            "window.stellyPreview && window.stellyPreview.id === {id} && window.stellyPreview.stop('stopped');"
        ));
    }
}

/// Hear `way` out of `from`, in place of whatever was being heard, which
/// ends a rehearsal.
fn start(previewing: Previewing, from: i64, way: MixWay) {
    end_rehearsal(previewing);
    start_preview(previewing, from, way);
}

/// Hear `way` out of `from`, the rehearsal going on or not.
fn start_preview(previewing: Previewing, from: i64, way: MixWay) {
    static IDS: AtomicU64 = AtomicU64::new(0);
    stop_preview(previewing);
    let id = IDS.fetch_add(1, Ordering::Relaxed) + 1;
    let mut signal = previewing.0;
    signal.set(Some(Preview { to: way.to, out_at: way.out_at, id, hearing: Hearing::Asking }));
    spawn(hear(previewing, id, from, way));
}

/// Whether preview `id` is still the one asked for.
fn current(previewing: Previewing, id: u64) -> bool {
    previewing.0.peek().as_ref().is_some_and(|p| p.id == id)
}

/// Say how preview `id` is getting on, or that it is over with `None`,
/// unless another has been asked for since.
fn show(previewing: Previewing, id: u64, hearing: Option<Hearing>) {
    if !current(previewing, id) {
        return;
    }
    let mut signal = previewing.0;
    let (to, out_at) = signal.peek().as_ref().map(|p| (p.to, p.out_at)).unwrap_or_default();
    signal.set(hearing.map(|hearing| Preview { to, out_at, id, hearing }));
}

/// Render the two tracks, wait for the render to get past the transition,
/// and play the stretch around it, saying how it goes.
async fn hear(previewing: Previewing, id: u64, from: i64, way: MixWay) {
    let fail = |message: String| {
        let moved = rehearsal_move(None, current(previewing, id), true);
        show(previewing, id, Some(Hearing::Failed(message)));
        carry_out(previewing, moved);
    };
    let plan = MixPlan { tracks: vec![from, way.to], ways: vec![way], ..Default::default() };
    let mut render = match backend().mix_render(&plan).await {
        Ok(render) => render,
        Err(err) => return fail(format!("could not be rendered: {err:#}")),
    };
    let window = match window(&render) {
        Ok(window) => window,
        Err(message) => return fail(message),
    };
    loop {
        if !current(previewing, id) {
            return;
        }
        match readiness(&render, window) {
            Ready::Yes => break,
            Ready::Failed(message) => return fail(format!("the render failed: {message}")),
            Ready::Behind { next } => show(previewing, id, Some(Hearing::Rendering { next })),
        }
        tokio::time::sleep(POLL).await;
        if !current(previewing, id) {
            return;
        }
        // Said to be listened to from the window's start, which keeps the
        // render going. Thrown away meanwhile, it is asked for again.
        let asked = match backend().mix_render_status(&render.key, Some(window.start)).await {
            Ok(Some(render)) => Ok(render),
            Ok(None) => backend().mix_render(&plan).await,
            Err(err) => Err(err),
        };
        render = match asked {
            Ok(render) => render,
            Err(err) => return fail(format!("the render was lost: {err:#}")),
        };
    }

    show(previewing, id, Some(Hearing::Starting));
    let url = format!("{}{}", backend().base(), render.stream);
    let more = previewing.1.peek().as_ref().is_some_and(|rest| !rest.is_empty());
    let mut eval = document::eval(&script(&url, window, id, more));
    let mut hearing = Hearing::Starting;
    while let Ok(message) = eval.recv::<serde_json::Value>().await {
        let Some(heard) = heard(&message) else {
            continue;
        };
        let over = matches!(heard, Heard::Over { .. });
        let moved = match &heard {
            Heard::Over { message, reason } => Some(rehearsal_move(Some(reason), current(previewing, id), message.is_some())),
            _ => None,
        };
        let next = after(&hearing, heard);
        show(previewing, id, next.clone());
        if let Some(moved) = moved {
            carry_out(previewing, moved);
            return;
        }
        match next {
            Some(next) if !over => hearing = next,
            _ => return,
        }
    }
    // The channel went without a word: the preview is gone.
    show(previewing, id, None);
}

/// What a rehearsal does when its preview is over.
#[derive(Debug, PartialEq)]
enum Move {
    /// Play the next transition.
    Advance,
    /// The rehearsal is over.
    End,
    /// The preview was not the one heard any more: nothing to do.
    Ignore,
}

/// What the end of a preview means for a rehearsal: on to the next when it
/// played out (`ended`) or failed, which is skipped; over when anything else
/// ended it, the session taken up again, another preview, a stop, leaving.
fn rehearsal_move(reason: Option<&str>, current: bool, failed: bool) -> Move {
    if !current {
        Move::Ignore
    } else if failed || reason == Some("ended") {
        Move::Advance
    } else {
        Move::End
    }
}

fn carry_out(previewing: Previewing, moved: Move) {
    match moved {
        Move::Advance => advance(previewing),
        Move::End => end_rehearsal(previewing),
        Move::Ignore => {}
    }
}

/// Play the next transition of the rehearsal going, if any is left; the
/// rehearsal is over after the last.
fn advance(previewing: Previewing) {
    let mut rehearsing = previewing.1;
    let Some(mut rest) = rehearsing.peek().clone() else {
        return;
    };
    if rest.is_empty() {
        end_rehearsal(previewing);
        return;
    }
    let (from, way) = rest.remove(0);
    rehearsing.set(Some(rest));
    start_preview(previewing, from, way);
}

/// The script that plays `window` of the stream at `url`, as preview `id`;
/// with `more`, a rehearsal's step with another after it, which keeps the
/// session held once it is over.
fn script(url: &str, window: Window, id: u64, more: bool) -> String {
    format!(
        "{}({}, {}, {}, {id}, {more});",
        include_str!("../../assets/preview.js").trim_end(),
        serde_json::to_string(url).unwrap_or_else(|_| "''".into()),
        window.start,
        window.end,
    )
}

/// The stretch heard of a render of two tracks: from `LEAD` before the first
/// track's transition starts to `TAIL` after it ends, within the stream.
fn window(render: &MixRender) -> Result<Window, String> {
    let (from, to) = render
        .tracks
        .first()
        .and_then(|cue| cue.transition)
        .filter(|(from, to)| from.is_finite() && to.is_finite() && to >= from)
        .ok_or_else(|| "the render has no transition to hear".to_string())?;
    let length = if render.seconds > 0.0 { render.seconds } else { f64::INFINITY };
    let start = (from - LEAD).clamp(0.0, length);
    let end = (to + TAIL).min(length);
    if end <= start {
        return Err("the render has no transition to hear".into());
    }
    Ok(Window { start, end })
}

/// Whether the render reaches the end of the window, so the preview plays
/// through without waiting. What a failed render got to still plays.
fn readiness(render: &MixRender, window: Window) -> Ready {
    if render.done || render.rendered >= window.end {
        return Ready::Yes;
    }
    if let Some(failed) = &render.failed {
        return Ready::Failed(failed.clone());
    }
    Ready::Behind { next: render.rendered >= window.start }
}

/// A message from the preview's element.
fn heard(message: &serde_json::Value) -> Option<Heard> {
    match message.get("type")?.as_str()? {
        "started" => Some(Heard::Started),
        "at" => Some(Heard::At(message.get("progress")?.as_f64()?.clamp(0.0, 1.0))),
        "over" => Some(Heard::Over {
            message: message.get("message").and_then(|m| m.as_str()).map(str::to_string),
            reason: message.get("reason").and_then(|m| m.as_str()).unwrap_or_default().to_string(),
        }),
        _ => None,
    }
}

/// Where a preview stands after its element says `heard`, from `hearing`:
/// `None` once it is over and nothing is left to show.
fn after(hearing: &Hearing, heard: Heard) -> Option<Hearing> {
    match heard {
        Heard::Started => Some(match hearing {
            Hearing::Playing(progress) => Hearing::Playing(*progress),
            _ => Hearing::Playing(0.0),
        }),
        Heard::At(progress) => Some(Hearing::Playing(progress)),
        Heard::Over { message: Some(message), .. } => Some(Hearing::Failed(message)),
        Heard::Over { message: None, .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MixCue;

    fn render(transition: Option<(f64, f64)>, seconds: f64, rendered: f64, done: bool) -> MixRender {
        MixRender {
            key: "k".into(),
            stream: "/s".into(),
            seconds,
            rendered,
            done,
            failed: None,
            tracks: vec![
                MixCue { own: None, track_id: 1, enters: 0.0, leaves: 260.0, transition, swap: None },
                MixCue { own: None, track_id: 2, enters: 230.0, leaves: seconds, transition: None, swap: None },
            ],
        }
    }

    #[test]
    fn the_window_runs_round_the_transition() {
        let got = window(&render(Some((230.0, 260.0)), 500.0, 0.0, false));
        assert_eq!(got, Ok(Window { start: 222.0, end: 268.0 }));
    }

    #[test]
    fn the_window_stays_within_the_stream() {
        // A transition from the very start, and one ending at the very end.
        assert_eq!(window(&render(Some((3.0, 20.0)), 500.0, 0.0, false)), Ok(Window { start: 0.0, end: 28.0 }));
        assert_eq!(window(&render(Some((470.0, 495.0)), 500.0, 0.0, false)), Ok(Window { start: 462.0, end: 500.0 }));
        // A length not known keeps the tail.
        assert_eq!(window(&render(Some((100.0, 120.0)), 0.0, 0.0, false)), Ok(Window { start: 92.0, end: 128.0 }));
    }

    #[test]
    fn a_render_with_no_transition_is_said_so() {
        assert!(window(&render(None, 500.0, 0.0, false)).is_err());
        assert!(window(&render(Some((f64::NAN, 10.0)), 500.0, 0.0, false)).is_err());
        assert!(window(&MixRender { tracks: vec![], ..render(None, 500.0, 0.0, false) }).is_err());
    }

    #[test]
    fn the_preview_waits_for_the_render_past_the_window() {
        let w = Window { start: 222.0, end: 268.0 };
        assert_eq!(readiness(&render(None, 500.0, 0.0, false), w), Ready::Behind { next: false });
        assert_eq!(readiness(&render(None, 500.0, 230.0, false), w), Ready::Behind { next: true });
        assert_eq!(readiness(&render(None, 500.0, 268.0, false), w), Ready::Yes);
        assert_eq!(readiness(&render(None, 500.0, 0.0, true), w), Ready::Yes);
        let failed = MixRender { failed: Some("gone".into()), ..render(None, 500.0, 100.0, false) };
        assert_eq!(readiness(&failed, w), Ready::Failed("gone".into()));
        // What a failed render got to plays all the same.
        let far = MixRender { failed: Some("gone".into()), ..render(None, 500.0, 300.0, false) };
        assert_eq!(readiness(&far, w), Ready::Yes);
    }

    #[test]
    fn the_elements_messages_are_read() {
        use serde_json::json;
        assert_eq!(heard(&json!({ "type": "started" })), Some(Heard::Started));
        assert_eq!(heard(&json!({ "type": "at", "progress": 0.25 })), Some(Heard::At(0.25)));
        assert_eq!(heard(&json!({ "type": "at", "progress": 1.4 })), Some(Heard::At(1.0)));
        assert_eq!(heard(&json!({ "type": "over", "message": null, "reason": "ended" })), Some(Heard::Over { message: None, reason: "ended".into() }));
        assert_eq!(heard(&json!({ "type": "over", "message": "no", "reason": "failed" })), Some(Heard::Over { message: Some("no".into()), reason: "failed".into() }));
        assert_eq!(heard(&json!({ "type": "at" })), None);
        assert_eq!(heard(&json!({ "type": "other" })), None);
    }

    #[test]
    fn a_preview_plays_then_is_over() {
        let started = after(&Hearing::Starting, Heard::Started);
        assert_eq!(started, Some(Hearing::Playing(0.0)));
        assert_eq!(after(&Hearing::Playing(0.0), Heard::At(0.5)), Some(Hearing::Playing(0.5)));
        // Started again after a stall, it keeps its place.
        assert_eq!(after(&Hearing::Playing(0.5), Heard::Started), Some(Hearing::Playing(0.5)));
        assert_eq!(after(&Hearing::Playing(0.9), Heard::Over { message: None, reason: "ended".into() }), None);
        assert_eq!(
            after(&Hearing::Starting, Heard::Over { message: Some("the stream could not be played".into()), reason: "failed".into() }),
            Some(Hearing::Failed("the stream could not be played".into()))
        );
    }

    #[test]
    fn a_rehearsal_moves_on_only_when_a_preview_played_out_or_failed() {
        assert_eq!(rehearsal_move(Some("ended"), true, false), Move::Advance);
        assert_eq!(rehearsal_move(Some("failed"), true, true), Move::Advance);
        assert_eq!(rehearsal_move(None, true, true), Move::Advance);
        for reason in ["taken", "replaced", "stopped", "left", ""] {
            assert_eq!(rehearsal_move(Some(reason), true, false), Move::End, "{reason}");
        }
        assert_eq!(rehearsal_move(Some("ended"), false, false), Move::Ignore, "an earlier preview's");
    }

    #[test]
    fn the_script_is_called_with_its_window() {
        let got = script("http://s/a\"b", Window { start: 222.0, end: 268.5 }, 7, false);
        assert!(got.ends_with("})(\"http://s/a\\\"b\", 222, 268.5, 7, false);"), "{}", &got[got.len() - 60..]);
        // A rehearsal's step with more to come keeps the session held.
        assert!(script("u", Window { start: 1.0, end: 2.0 }, 8, true).ends_with(", 1, 2, 8, true);"));
    }
}
