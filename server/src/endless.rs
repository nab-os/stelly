//! The endless queue: with `Session::endless` on, the server tops the queue
//! up itself, in the last segment's mode, when it is about to run dry.
//!
//! Here rather than in an app because the session is the server's: it
//! plays on while every app is shut and a phone asleep, and only the server
//! is sure to be there when the last tracks start. One keeper per session,
//! started when a device turns it on, ending when one turns it off.

use crate::playback::Playback;
use crate::routes::generate_for;
use crate::AppState;
use std::future::Future;
use stelly_core::api::GenerateRequest;
use stelly_core::catalogue::RemoteTrack;
use stelly_core::session::GroupKind;

/// How many tracks each new segment holds, as many as the app asks for by
/// default.
const SEGMENT: usize = 20;

/// The artist penalty, the app's default: radio's, for every mode.
const PENALTY: f32 = 0.10;

/// Keep `user_id`'s queue going for as long as it is endless, unless a
/// keeper already does.
pub fn keep(state: AppState, user_id: i64) {
    let playback = state.playback.of(user_id);
    if !playback.claim_keeper() {
        return;
    }
    tokio::spawn(async move {
        run(&playback, |request| {
            let state = state.clone();
            async move {
                let request = GenerateRequest { weights: state.hub.tuning(user_id).await.unwrap_or_default(), ..request };
                match generate_for(&state, user_id, request).await {
                    Ok(steps) => steps.iter().map(|step| step.track.as_remote()).collect(),
                    Err(err) => {
                        eprintln!("endless: generating for user {user_id} failed: {}", err.message());
                        Vec::new()
                    }
                }
            }
        })
        .await;
        playback.release_keeper();
    });
}

/// The keeper's loop, `generate` making a segment's tracks: every time the
/// session changes, top it up if it wants more, until it is no longer
/// endless.
async fn run<F, Fut>(playback: &Playback, generate: F)
where
    F: Fn(GenerateRequest) -> Fut,
    Fut: Future<Output = Vec<RemoteTrack>>,
{
    let mut changes = playback.subscribe();
    // Where generating last gave nothing, so it is not asked again until the
    // queue or the track playing moves on: a space not built yet, a phrase
    // with nothing like it.
    let mut gave_nothing: Option<(u64, usize)> = None;
    loop {
        let session = playback.snapshot();
        if !session.endless {
            return;
        }
        let at = (session.queue_version, session.index);
        if let Some((_, recipe)) = session.wants_more().filter(|_| gave_nothing != Some(at)) {
            let tracks = generate(GenerateRequest {
                recipe: recipe.clone(),
                count: SEGMENT,
                penalty: PENALTY,
                weights: Default::default(),
                exclude: session.queue.iter().map(|track| track.id).collect(),
            })
            .await;
            if tracks.is_empty() || !playback.carry(tracks, GroupKind::Generated { recipe }) {
                gave_nothing = Some(at);
            }
            // Looked at again at once: the new segment, or turned off.
            continue;
        }
        if changes.changed().await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use stelly_core::api::Recipe;
    use stelly_core::session::{Command, Op};

    fn track(id: i64) -> RemoteTrack {
        RemoteTrack { id, title: format!("t{id}"), artist: "a".into(), ..Default::default() }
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

    /// A queue of `n` tracks, the last two a radio, playing the first.
    fn queued(n: i64) -> Arc<Playback> {
        let playback = Playback::new();
        send(&playback, Op::Load { tracks: (1..=n - 2).map(track).collect(), index: 0, group: None });
        send(&playback, Op::Append {
            tracks: vec![track(n - 1), track(n)],
            group: Some(GroupKind::Generated { recipe: Recipe::Radio { seed: 1 } }),
        });
        playback
    }

    #[tokio::test]
    async fn near_the_end_it_carries_the_last_segment_on() {
        let playback = queued(4);
        send(&playback, Op::Endless { on: true });
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let keeper = {
            let (playback, asked) = (playback.clone(), asked.clone());
            tokio::spawn(async move {
                run(&playback, |request: GenerateRequest| {
                    asked.lock().unwrap().push(request.clone());
                    let next = 100 + asked.lock().unwrap().len() as i64 * 10;
                    async move { (next..next + 5).map(track).collect() }
                })
                .await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let session = playback.snapshot();
        assert_eq!(session.queue.len(), 9, "one segment of five more");
        let asked = asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].recipe, Recipe::Radio { seed: 4 });
        assert_eq!(asked[0].exclude, vec![1, 2, 3, 4]);
        assert!(session.group_of(110).unwrap().continued);

        // Playing on into the new segment asks for the next one.
        send(&playback, Op::Jump { index: 5 });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(playback.snapshot().queue.len(), 14);

        send(&playback, Op::Endless { on: false });
        tokio::time::timeout(std::time::Duration::from_secs(1), keeper).await.expect("it stops").unwrap();
    }

    /// Generating that gives nothing is not asked again and again: only
    /// once the queue or the track playing has moved.
    #[tokio::test]
    async fn nothing_generated_is_not_asked_again_until_something_moves() {
        let playback = queued(4);
        send(&playback, Op::Endless { on: true });
        let asked = Arc::new(AtomicUsize::new(0));
        {
            let (playback, asked) = (playback.clone(), asked.clone());
            tokio::spawn(async move {
                run(&playback, |_| {
                    asked.fetch_add(1, Ordering::SeqCst);
                    async { Vec::new() }
                })
                .await
            });
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        send(&playback, Op::Pause);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(asked.load(Ordering::SeqCst), 1, "a pause moves nothing");
        send(&playback, Op::Jump { index: 1 });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn one_keeper_per_session() {
        let playback = Playback::new();
        assert!(playback.claim_keeper());
        assert!(!playback.claim_keeper());
        playback.release_keeper();
        assert!(playback.claim_keeper());
    }
}
