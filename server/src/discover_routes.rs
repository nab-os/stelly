//! Discover over HTTP, for the person asking and nobody else: what each of
//! Dig's sources opens on, more of one, and what they say of what they hear.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use stelly_core::api::{DigAnswer, DigRequest, Discover, Source, SourceNow, Suggestion, TrackMeta};
use stelly_core::styles::Style;
use stelly_mix::mix::Mix;

use crate::auth::PlayAuth;
use crate::discover::{excerpt, Ask, Picked};
use crate::routes::{on_space, Reply};
use crate::{AppState, Failure};

/// The most Dig may ask for at once.
const AT_ONCE: usize = 20;
/// Where a track is heard from when nothing is known of its length.
const UNKNOWN_LENGTH: f64 = 180.0;

/// What `asks` want for one person, each with the part to hear.
async fn suggest(state: &AppState, user: i64, asks: Vec<(Source, usize, Vec<i64>)>) -> Result<Vec<Vec<Suggestion>>, Failure> {
    let now = crate::likes::now();
    let person = state.hub.person(user, now).await?;
    let picked = on_space(state, move |space| {
        let asks: Vec<Ask> = asks.iter().map(|(source, count, before)| Ask { source, count: *count, before, day: now / 86_400, now }).collect();
        space.suggest(&person, &asks)
    })
    .await?;
    // Read minutes into a start: until then a part is guessed at, rather
    // than Dig kept waiting.
    let service = state.hub.mix();
    let mix = if service.not_ready().is_none() { service.mix().await.ok() } else { None };
    let mut suggested = Vec::new();
    for picked in picked {
        let mut each = Vec::new();
        for one in picked {
            each.push(with_part(state, mix.as_ref(), one).await);
        }
        suggested.push(each);
    }
    Ok(suggested)
}

async fn with_part(state: &AppState, mix: Option<&Arc<Mix>>, picked: Picked) -> Suggestion {
    let id = picked.track.track_id;
    let summary = mix.and_then(|mix| mix.track(id)).map(crate::mix::summary);
    let seconds = summary.as_ref().map(|summary| summary.seconds);
    let (drops, bars) = summary.as_ref().map(|summary| (summary.drops.as_slice(), summary.downbeats.as_slice())).unwrap_or_default();
    let peaks = if drops.is_empty() && summary.is_some() {
        match state.hub.mix_peaks(id).await {
            Ok(Some(crate::peaks::Peaks::Ready(peaks))) => Some(peaks),
            _ => None,
        }
    } else {
        None
    };
    let (from, until, drop) = excerpt(drops, bars, peaks.as_deref(), seconds.unwrap_or(UNKNOWN_LENGTH));
    Suggestion {
        track: picked.track,
        why: picked.why,
        from,
        until,
        seconds,
        bpm: summary.as_ref().and_then(|summary| summary.bpm),
        camelot: summary.and_then(|summary| summary.camelot),
        drop,
        near: picked.near,
        around: picked.around,
    }
}

pub async fn discover(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Discover> {
    let user = device.user_id;
    if state.hub.space().derived().is_none() {
        let corpus = state.hub.corpus().await?;
        return Ok(Json(Discover { analysed: corpus.analysed, to_analyse: corpus.to_analyse, ..Discover::default() }));
    }
    let person = state.hub.person(user, crate::likes::now()).await?;
    let styles = state.hub.picked_styles(user).await?;
    if person.is_new() {
        let sources = if styles.is_empty() { Vec::new() } else { opened(&state, user, vec![Source::Styles { styles: styles.clone() }]).await? };
        return Ok(Json(Discover { ready: true, fresh: true, styles, sources, ..Discover::default() }));
    }
    let mut sources = vec![Source::New, Source::Out, Source::Forgotten];
    // What plays for them, in a room or not, is theirs to say from the app;
    // here, their own queue.
    let session = state.playback.of(user).snapshot();
    if let Some(track) = session.current().filter(|_| session.playing) {
        sources.push(Source::Near { track: track.id });
    }
    Ok(Json(Discover { ready: true, styles, sources: opened(&state, user, sources).await?, ..Discover::default() }))
}

/// Each source with what it opens on.
async fn opened(state: &AppState, user: i64, sources: Vec<Source>) -> Result<Vec<SourceNow>, Failure> {
    let asks = sources.iter().map(|source| (source.clone(), 1, Vec::new())).collect();
    let firsts = suggest(state, user, asks).await?;
    Ok(sources.into_iter().zip(firsts).map(|(source, first)| SourceNow { source, first: first.into_iter().next() }).collect())
}

/// More of one source.
pub async fn dig(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(asked): Json<DigRequest>) -> Reply<Vec<Suggestion>> {
    let ask = (asked.source, asked.count.min(AT_ONCE), asked.before);
    Ok(Json(suggest(&state, device.user_id, vec![ask]).await?.pop().unwrap_or_default()))
}

#[derive(Deserialize)]
pub struct Answer {
    track: i64,
    /// None takes back what was said.
    answer: Option<DigAnswer>,
}

pub async fn answer(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(said): Json<Answer>) -> Reply<serde_json::Value> {
    state.hub.dug(device.user_id, said.track, said.answer).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// What is not for the asker, the last refused first, for the settings.
pub async fn never(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Vec<TrackMeta>> {
    let refused = state.hub.refused_lately(device.user_id).await?;
    if refused.is_empty() {
        return Ok(Json(Vec::new()));
    }
    Ok(Json(on_space(&state, move |space| space.tracks(&refused)).await?))
}

#[derive(Deserialize)]
pub struct Styles {
    styles: Vec<Style>,
}

pub async fn pick_styles(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(picked): Json<Styles>) -> Reply<serde_json::Value> {
    state.hub.pick_styles(device.user_id, picked.styles).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::StatusCode;
    use stelly_core::api::Scope;

    /// With no space built: nothing is suggested, and says how far it is;
    /// what one says of a track is kept, taken back, and nobody else's.
    #[tokio::test(flavor = "multi_thread")]
    async fn discover_over_http_before_there_is_a_space() {
        let root = std::env::temp_dir().join(format!("stelly-discover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::pipeline::Paths { model_dir: root.join("no-models"), ..crate::pipeline::Paths::under(&root) };
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let auth = crate::auth::AuthStore::new(&paths.db_path).unwrap();
        let sam = auth.user_for_pairing(None).unwrap();
        let lou = auth.add_user("lou").unwrap();
        let tokens = [&sam, &lou].map(|user| auth.issue("phone", Scope::Play, user).unwrap().token);
        let (listens, _heard) = tokio::sync::mpsc::unbounded_channel();
        let hub = Arc::new(crate::hub::Hub::new(paths));
        let state = AppState { hub: hub.clone(), auth: Arc::new(auth), playback: Arc::new(crate::playback::Sessions::recording(listens)), drafts: Arc::default() };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, crate::routes::router(state)).await });
        let client = reqwest::Client::new();
        let post = |path: &str, token: &str, body: serde_json::Value| client.post(format!("{base}{path}")).bearer_auth(token).json(&body).send();

        let page: Discover = client.get(format!("{base}/api/discover")).bearer_auth(&tokens[0]).send().await.unwrap().json().await.unwrap();
        assert!(!page.ready && page.sources.is_empty());
        let dig = serde_json::json!({ "source": { "from": "new" }, "count": 5 });
        assert!(!post("/api/dig", &tokens[0], dig).await.unwrap().status().is_success());

        let never = |answer: serde_json::Value| serde_json::json!({ "track": 7, "answer": answer });
        assert_eq!(post("/api/dig/answer", &tokens[0], never("never".into())).await.unwrap().status(), StatusCode::OK);
        assert_eq!((hub.refused(sam.id).await.unwrap().len(), hub.refused(lou.id).await.unwrap().len()), (1, 0));
        post("/api/dig/answer", &tokens[0], never(serde_json::Value::Null)).await.unwrap();
        assert!(hub.refused(sam.id).await.unwrap().is_empty());
        assert_eq!(client.get(format!("{base}/api/dig/never")).bearer_auth(&tokens[1]).send().await.unwrap().json::<Vec<TrackMeta>>().await.unwrap(), []);

        assert_eq!(post("/api/discover/styles", &tokens[1], serde_json::json!({ "styles": ["techno"] })).await.unwrap().status(), StatusCode::OK);
        assert_eq!((hub.picked_styles(lou.id).await.unwrap(), hub.picked_styles(sam.id).await.unwrap()), (vec![Style::Techno], vec![]));
        assert_eq!(client.get(format!("{base}/api/discover")).send().await.unwrap().status(), StatusCode::UNAUTHORIZED);
        let _ = std::fs::remove_dir_all(&root);
    }
}
