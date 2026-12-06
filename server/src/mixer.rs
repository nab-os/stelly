//! The mixed queue: with `Session::mixed` on, the server keeps the next
//! stretch of the queue mixed, every two neighbours that mix mixed into each
//! other, in runs rendered as streams, and the rest cut without a gap, see
//! `stelly_core::mixing` for how the queue is laid out.
//!
//! One mixer per session, started when a device turns mixing on and ending
//! when one turns it off, as the endless keeper is. It lays the queue out
//! again whenever the queue, the track playing, the segments or the cut style
//! change, renders each run, or finds its render, and lays the runs over the
//! session. A run being heard is carried on rather than replaced: the
//! layout keeps it as it is up to the first track whose way out may still
//! change, the session refuses one that changes more, see `Playback::mix`,
//! and the new render takes the old one's stream as far as the two sound
//! alike, see `render::Splice`, so it is ready long before the listener gets
//! to where they part, and the player hands over from one to the other.
//!
//! Whether two tracks mix is the server's ranking of ways, at the run's
//! tempo: a run plays at its first track's, as every render does, so a track
//! too far from that in tempo is cut into rather than mixed, however near it
//! is to the track before it. Like a DJ, the best way out of the one into
//! the other, wherever it is in either; mostly whole, the best way from one
//! of the first track's last phrases into one of the next one's first.

use crate::playback::Playback;
use crate::AppState;
use std::future::Future;
use stelly_core::api::{MixPlan, MixRender, MixWay};
use stelly_core::mixing::{lay_out, Layout};
use stelly_core::session::{Cut, Group, MixRun, MixSegment, Session};
use stelly_mix::api::Way;
use stelly_mix::library::Track;
use stelly_mix::mix::Mix;
use stelly_mix::transitions::{self, fold, SoundScale};

/// Largest tempo change from a run's first track, as a fraction, as a set's
/// planner allows from its own first: past it the keylock is heard.
const STRETCH: f64 = 0.06;

/// How many phrases at the end of a track, and at the start of the next, a
/// mostly whole cut chooses among.
const WHOLE_PHRASES: usize = 2;

/// How long a layout the session refused waits before it is laid out again,
/// should nothing else have moved meanwhile: the listener got into a way out
/// while it was rendered.
const REFUSED_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// What the mixer needs from the rest of the server, which its tests stand
/// in for.
pub(crate) trait Hands: Sync {
    /// The queue laid out from the track playing, see `lay_out`.
    fn lay_out(&self, session: Session) -> impl Future<Output = Layout> + Send;
    /// A plan's render started, or found, told the listener is at second
    /// `at` of it when they already are.
    fn render(&self, plan: MixPlan, at: Option<f64>) -> impl Future<Output = Result<MixRender, String>> + Send;
}

/// The server's own hands.
struct Server {
    state: AppState,
}

impl Hands for Server {
    async fn lay_out(&self, session: Session) -> Layout {
        let service = self.state.hub.mix().clone();
        let Ok(mix) = service.mix().await else {
            // Nothing is analysed for mixing: everything is cut.
            return lay_out(&session, |_, _, _| None);
        };
        let laid = tokio::task::spawn_blocking(move || {
            let scale = service.scale(&mix);
            let cut = session.cut;
            lay_out(&session, |run, next, own| way_on(&mix, scale, cut, run, next, own))
        });
        laid.await.unwrap_or_default()
    }

    async fn render(&self, plan: MixPlan, at: Option<f64>) -> Result<MixRender, String> {
        let request = crate::endless::recast(&plan)?;
        crate::routes::render_plan(&self.state, request, at).await.map_err(|err| err.message().to_string())
    }
}

/// Keep `user_id`'s queue mixed for as long as it is, unless a mixer already
/// does.
pub fn keep(state: AppState, user_id: i64) {
    let playback = state.playback.of(user_id);
    if !playback.claim_mixer() {
        return;
    }
    tokio::spawn(async move {
        run(&playback, &Server { state }).await;
        playback.release_mixer();
    });
}

/// What a layout depends on, so it is laid out again only when one of them
/// moves: not at every report of the position.
#[derive(Clone, Debug, PartialEq)]
struct Laid {
    queue_version: u64,
    index: usize,
    cut: Cut,
    groups: Vec<Group>,
}

impl Laid {
    fn of(session: &Session) -> Self {
        Self { queue_version: session.queue_version, index: session.index, cut: session.cut, groups: session.groups.clone() }
    }
}

/// The mixer's loop: every time something the layout depends on moves, lay
/// the queue out again, until it is no longer mixed.
async fn run(playback: &Playback, hands: &impl Hands) {
    let mut changes = playback.subscribe();
    let mut laid: Option<Laid> = None;
    loop {
        let session = playback.snapshot();
        if !session.mixed {
            return;
        }
        let now = Laid::of(&session);
        if laid.as_ref() != Some(&now) {
            let layout = hands.lay_out(session.clone()).await;
            let (runs, cuts) = rendered(hands, &session, layout).await;
            if playback.mix(now.queue_version, now.index, runs, cuts) {
                laid = Some(now);
            } else if Laid::of(&playback.snapshot()) == now {
                tokio::time::sleep(REFUSED_WAIT).await;
            }
            continue;
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}

/// Each run of `layout` rendered, or found rendered: the runs to lay over the
/// session, and the tracks cut out of. A run whose render is refused is cut
/// all through instead.
async fn rendered(hands: &impl Hands, session: &Session, layout: Layout) -> (Vec<MixRun>, Vec<i64>) {
    let Layout { runs: plans, mut cuts, heard } = layout;
    // Where the listener is in the stream heard, which the run carrying it
    // on is told, so it renders up to there first.
    let at = session.streamed(session.index).map(|heard| heard.start + session.position.clamp(0.0, heard.length()));
    let mut runs = Vec::with_capacity(plans.len());
    for (k, plan) in plans.into_iter().enumerate() {
        let told = heard.filter(|&(run, _)| run == k).and(at);
        match hands.render(plan.clone(), told).await {
            Ok(render) => runs.push(MixSegment {
                from: String::new(),
                like: None,
                key: render.key,
                stream: render.stream,
                seconds: render.seconds,
                cues: render.tracks,
                ways: plan.ways,
            }),
            Err(why) => {
                eprintln!("mixer: a run from track {} could not be rendered, cut instead: {why}", plan.tracks[0]);
                cuts.extend(&plan.tracks[..plan.tracks.len() - 1]);
            }
        }
    }
    (runs, cuts)
}

/// `track` with only its last `WHOLE_PHRASES` phrases to mix out of: the
/// ranking chooses among the phrases of a track's second half, which its
/// length is said to start just before.
fn ending(track: &Track) -> Track {
    let mut ending = track.clone();
    if let Some(from) = track.segments.iter().rev().nth(WHOLE_PHRASES - 1) {
        ending.analysis.seconds = 2.0 * from.start;
    }
    ending
}

/// `track` with only its first `WHOLE_PHRASES` phrases to be mixed into: the
/// ranking chooses among those of its first half, which its length is said
/// to end just after.
fn opening(track: &Track) -> Track {
    let mut opening = track.clone();
    if let Some(to) = track.segments.get(WHOLE_PHRASES - 1) {
        opening.analysis.seconds = 2.0 * to.end;
    }
    opening
}

/// How a run so far goes on into track `next`, cut as `cut` says, or `own`,
/// the way a mix segment planned there: none when the two do not mix, the
/// run's tempo being out of `next`'s reach, no pair of phrases going, or the
/// run with it not rendering, or when either has no mix analysis.
pub(crate) fn way_on(mix: &Mix, scale: SoundScale, cut: Cut, run: &MixPlan, next: i64, own: Option<&MixWay>) -> Option<MixWay> {
    let tempo = mix.track(*run.tracks.first()?)?.bpm()?;
    let (last, into) = (mix.track(*run.tracks.last()?)?, mix.track(next)?);
    if (fold(into.bpm()? / tempo) - 1.0).abs() > STRETCH {
        return None;
    }
    let way = match own {
        Some(own) => own.clone(),
        None => {
            let options = transitions::Options { max_stretch: STRETCH, tempo: Some(tempo), sound: scale };
            match cut {
                Cut::Dj => crate::bridges::way(last, into, next, &options)?,
                Cut::Whole => {
                    // Read on tracks whose lengths say otherwise, which
                    // would hide one recording twice.
                    if transitions::same_recording(last, into) {
                        return None;
                    }
                    let opening = opening(into);
                    let found = transitions::from(&ending(last), std::slice::from_ref(&opening), &options);
                    crate::bridges::wire(Way::of(found.first()?, last, into, next))
                }
            }
        }
    };
    let mut ways: Vec<Way> = run.ways.iter().map(crate::bridges::unwire).collect();
    ways.push(crate::bridges::unwire(&way));
    let tracks = run.tracks.iter().copied().chain([next]).collect();
    crate::render::renders(mix, &crate::render::RenderRequest { tracks, ways }).ok()?;
    Some(way)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use stelly_core::api::MixCue;
    use stelly_core::catalogue::RemoteTrack;
    use stelly_core::session::{Command, GroupKind, Op};

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("t{id}"), duration: Some(100), streamable: true, ..Default::default() }
    }

    fn device() -> stelly_core::api::Device {
        stelly_core::api::Device {
            id: 1,
            name: "phone".into(),
            scope: stelly_core::api::Scope::Play,
            created_at: String::new(),
            last_seen: None,
            user_id: 1,
            user: String::new(),
        }
    }

    fn send(playback: &Playback, op: Op) {
        let queue_version = playback.snapshot().queue_version;
        playback.command(&device(), Command { op, queue_version }).unwrap();
    }

    /// A render of `plan`, each track 200 seconds in, mixing out over the
    /// last 30 of them, keyed by its tracks and ways' scores.
    fn rendered_as(plan: &MixPlan) -> MixRender {
        let n = plan.tracks.len();
        let tracks = plan
            .tracks
            .iter()
            .enumerate()
            .map(|(k, &track_id)| {
                let start = k as f64 * 200.0;
                let transition = (k + 1 < n).then_some((start + 170.0, start + 200.0));
                MixCue {
                    own: None,
                    track_id,
                    enters: (start - 30.0).max(0.0),
                    leaves: transition.map_or(n as f64 * 200.0, |(_, end)| end),
                    transition,
                    swap: transition.map(|(a, b)| (a + b) / 2.0),
                }
            })
            .collect();
        let key = format!("{:?} {:?}", plan.tracks, plan.ways.iter().map(|way| way.score).collect::<Vec<_>>());
        MixRender { stream: format!("/stream/{key}"), key, seconds: n as f64 * 200.0, rendered: 0.0, done: false, failed: None, tracks }
    }

    /// The server's hands as the tests have them: two tracks mix when the
    /// pair is listed, by a way scored as listed; renders laid out by
    /// `rendered_as`, refused for a run from `refused`.
    #[derive(Default)]
    struct Fake {
        pairs: Mutex<HashMap<(i64, i64), f64>>,
        refused: Option<i64>,
        renders: Mutex<Vec<(MixPlan, Option<f64>)>>,
    }

    impl Fake {
        fn mixing(pairs: &[(i64, i64)]) -> Self {
            Self { pairs: Mutex::new(pairs.iter().map(|&pair| (pair, 0.5)).collect()), ..Self::default() }
        }
    }

    impl Hands for Fake {
        async fn lay_out(&self, session: Session) -> Layout {
            let pairs = self.pairs.lock().unwrap().clone();
            lay_out(&session, |run, next, own| {
                let last = *run.tracks.last().unwrap();
                own.cloned().or_else(|| pairs.get(&(last, next)).map(|&score| MixWay { to: next, score, ..MixWay::default() }))
            })
        }

        async fn render(&self, plan: MixPlan, at: Option<f64>) -> Result<MixRender, String> {
            self.renders.lock().unwrap().push((plan.clone(), at));
            if self.refused == plan.tracks.first().copied() {
                return Err("no".into());
            }
            Ok(rendered_as(&plan))
        }
    }

    async fn mixed(playback: &Arc<Playback>, fake: &Arc<Fake>) -> tokio::task::JoinHandle<()> {
        send(playback, Op::Mixed { on: true });
        let mixer = {
            let (playback, fake) = (playback.clone(), fake.clone());
            tokio::spawn(async move { run(&playback, &*fake).await })
        };
        settle().await;
        mixer
    }

    async fn settle() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    fn runs(playback: &Playback) -> Vec<Vec<i64>> {
        playback.snapshot().mixing.iter().map(|run| run.tracks()).collect()
    }

    fn queued(ids: &[i64]) -> Arc<Playback> {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: ids.iter().copied().map(track).collect(), index: 0, group: None });
        playback
    }

    #[tokio::test]
    async fn neighbours_that_mix_are_rendered_and_laid_over_the_queue() {
        let playback = queued(&[1, 2, 3, 4, 5]);
        let fake = Arc::new(Fake::mixing(&[(1, 2), (2, 3), (3, 4)]));
        let mixer = mixed(&playback, &fake).await;
        // The first track plays plainly, and is cut out of.
        assert_eq!(runs(&playback), vec![vec![2, 3, 4]]);
        let session = playback.snapshot();
        assert_eq!(session.cuts, vec![1, 4]);
        assert_eq!(session.streamed(2).map(|streamed| (streamed.anchor(), streamed.cue)), Some((2, 1)));
        assert_eq!(fake.renders.lock().unwrap().len(), 1);

        // A position report lays nothing out again.
        send(&playback, Op::Report { index: 0, playing: true, position: 30.0 });
        settle().await;
        assert_eq!(fake.renders.lock().unwrap().len(), 1);

        // Off, the runs go and the mixer stops.
        send(&playback, Op::Mixed { on: false });
        tokio::time::timeout(Duration::from_secs(1), mixer).await.expect("it stops").unwrap();
        assert!(playback.snapshot().mixing.is_empty());
    }

    #[tokio::test]
    async fn the_queue_ahead_changed_is_laid_out_again() {
        let playback = queued(&[1, 2, 3, 4, 5]);
        let fake = Arc::new(Fake::mixing(&[(2, 3), (3, 4), (2, 4), (4, 5)]));
        let _mixer = mixed(&playback, &fake).await;
        assert_eq!(runs(&playback), vec![vec![2, 3, 4, 5]]);
        send(&playback, Op::Remove { at: 2 });
        settle().await;
        assert_eq!(runs(&playback), vec![vec![2, 4, 5]]);
        send(&playback, Op::Cut { cut: Cut::Whole });
        settle().await;
        assert_eq!(fake.renders.lock().unwrap().len(), 3, "a new style is laid out again");
    }

    #[tokio::test]
    async fn a_run_heard_is_carried_on_from_where_it_is() {
        let playback = queued(&[1, 2, 3, 4, 5, 6, 7]);
        let fake = Arc::new(Fake::mixing(&[(2, 3), (3, 4), (4, 5), (5, 6)]));
        let _mixer = mixed(&playback, &fake).await;
        assert_eq!(runs(&playback), vec![vec![2, 3, 4, 5, 6]]);

        // Into the run, at 3, early in its part: 3 into 4 may still change.
        send(&playback, Op::Jump { index: 2 });
        send(&playback, Op::Seek { position: 10.0 });
        settle().await;
        // 4 now mixes into 5 by another way: the run is carried on from 3.
        fake.pairs.lock().unwrap().insert((4, 5), 0.9);
        send(&playback, Op::Append { tracks: vec![track(8)], group: None });
        settle().await;
        let session = playback.snapshot();
        let run = &session.mixing[0];
        assert_eq!(run.ways.iter().map(|way| way.score).collect::<Vec<_>>(), vec![0.5, 0.5, 0.9, 0.5]);
        let (plan, at) = fake.renders.lock().unwrap().last().cloned().unwrap();
        assert_eq!(plan.tracks[0], 2, "the same first track, so the same stream carried on");
        // 3's part starts at the swap into it, 185 seconds in.
        assert!(at.is_some_and(|at| (at - 195.0).abs() < 1.0), "told where the listener is: {at:?}");
    }

    #[tokio::test]
    async fn a_run_that_will_not_render_is_cut_all_through() {
        let playback = queued(&[1, 2, 3, 4]);
        let fake = Arc::new(Fake { refused: Some(2), ..Fake::mixing(&[(2, 3), (3, 4)]) });
        let _mixer = mixed(&playback, &fake).await;
        let session = playback.snapshot();
        assert!(session.mixing.is_empty());
        assert_eq!(session.cuts, vec![1, 2, 3]);
    }

    #[tokio::test]
    async fn a_mix_segment_keeps_its_own_ways_and_is_joined_onto() {
        let playback = queued(&[1]);
        let mix = {
            let plan = MixPlan { tracks: vec![2, 3], ways: vec![MixWay { to: 3, score: 0.7, ..MixWay::default() }], ..MixPlan::default() };
            let render = rendered_as(&plan);
            MixSegment { key: render.key, stream: render.stream, seconds: render.seconds, cues: render.tracks, ways: plan.ways, ..MixSegment::default() }
        };
        send(&playback, Op::Append { tracks: vec![track(2), track(3)], group: Some(GroupKind::Mix(mix)) });
        send(&playback, Op::Append { tracks: vec![track(4)], group: None });
        let fake = Arc::new(Fake::mixing(&[(3, 4)]));
        let _mixer = mixed(&playback, &fake).await;
        let session = playback.snapshot();
        assert_eq!(runs(&playback), vec![vec![2, 3, 4]]);
        assert_eq!(session.mixing[0].ways.iter().map(|way| way.score).collect::<Vec<_>>(), vec![0.7, 0.5]);
        assert_eq!(session.streamed(1).map(|streamed| streamed.render.key.clone()), Some(session.mixing[0].key.clone()));
    }

    /// The library's ways, at the run's tempo and in the style asked for.
    #[test]
    fn a_way_on_is_the_librarys_at_the_runs_tempo() {
        let library = crate::bridges::tests::synthetic(400, 7);
        let mix = Mix::new(library);
        let scale = crate::bridges::Scales::default().of(&mix);
        let tempo = |id: i64| mix.track(id).unwrap().bpm().unwrap();
        // A pair that mixes either way, the first setting the run's tempo.
        let single = |id: i64| MixPlan { tracks: vec![id], ..MixPlan::default() };
        let (from, to) = (1..400)
            .flat_map(|a| mix.next(a, 6.0, 10).unwrap().into_iter().map(move |way| (a, way.to)))
            .find(|&(a, b)| (tempo(b) / tempo(a) - 1.0).abs() < 0.03 && way_on(&mix, scale, Cut::Whole, &single(a), b, None).is_some())
            .unwrap();
        let run = single(from);
        let options = transitions::Options { max_stretch: STRETCH, tempo: Some(tempo(from)), sound: scale };
        let dj = way_on(&mix, scale, Cut::Dj, &run, to, None).expect("they mix");
        assert_eq!(Some(dj.clone()), crate::bridges::way(mix.track(from).unwrap(), mix.track(to).unwrap(), to, &options));

        let whole = way_on(&mix, scale, Cut::Whole, &run, to, None).unwrap();
        let last = mix.track(from).unwrap();
        assert!(whole.out + WHOLE_PHRASES >= last.segments.len(), "out of one of its last phrases: {}", whole.out);
        assert!(whole.into < WHOLE_PHRASES, "into one of its first: {}", whole.into);
        assert!(whole.score <= dj.score + 1e-9, "the best way anywhere is at least as good");

        // A segment's own way is taken as it is, once it renders.
        assert_eq!(way_on(&mix, scale, Cut::Whole, &run, to, Some(&dj)), Some(dj.clone()));
        let elsewhere = MixWay { out: 999, ..dj };
        assert_eq!(way_on(&mix, scale, Cut::Dj, &run, to, Some(&elsewhere)), None, "a way that does not render");
        // Out of the run's tempo, or not analysed: no way.
        let far = (1..=400).find(|&id| (fold(tempo(id) / tempo(from)) - 1.0).abs() > STRETCH);
        if let Some(far) = far {
            assert_eq!(way_on(&mix, scale, Cut::Dj, &run, far, None), None);
        }
        assert_eq!(way_on(&mix, scale, Cut::Dj, &run, 99_999, None), None);
    }
}
