//! Discover over HTTP, for the person asking and nobody else: what each of
//! Dig's sources opens on, more of one, and what they say of what they hear.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use stelly_core::api::{DigAnswer, DigRequest, Discover, Kept, Source, SourceNow, Station, Suggestion, TrackMeta};
use stelly_core::styles::Style;
use stelly_mix::mix::Mix;

use crate::auth::PlayAuth;
use crate::discover::{excerpt, Ask, Person, Picked};
use crate::stations::{Asked, Made};
use crate::fitting::set_of;
use crate::routes::{on_space, wanted_by_set, Reply};
use crate::{AppState, Failure};

/// The most Dig may ask for at once.
const AT_ONCE: usize = 20;
/// Where a track is heard from when nothing is known of its length.
const UNKNOWN_LENGTH: f64 = 180.0;

/// What `asks` want for one person, each with the part to hear.
async fn suggest(state: &AppState, user: i64, asks: Vec<(Source, usize, Vec<i64>)>) -> Result<Vec<Vec<Suggestion>>, Failure> {
    let now = crate::likes::now();
    let person = state.hub.person(user, now).await?;
    if let [(source, count, before)] = asks.as_slice() {
        if let Some(set) = set_of(source) {
            let ask = (source.clone(), *count, before.clone());
            return Ok(vec![for_set(state, person, set, ask, now).await?]);
        }
    }
    let picked = on_space(state, move |space| {
        let asks: Vec<Ask> = asks.iter().map(|(source, count, before)| Ask { source, count: *count, before, day: now / 86_400, now }).collect();
        space.suggest(&person, &asks)
    })
    .await?;
    let mut suggested = Vec::new();
    for picked in picked {
        suggested.push(parts(state, picked).await);
    }
    Ok(suggested)
}

/// `count` of `source` for one person, past `before`, as a list to play. A
/// track asked about, not gone by yet, leads what is near it.
pub async fn list(state: &AppState, user: i64, source: Source, count: usize, before: Vec<i64>) -> Result<Vec<Suggestion>, Failure> {
    let lead = match &source {
        Source::Near { track } if !before.contains(track) => Some(*track),
        _ => None,
    };
    let mut found = match lead {
        Some(track) => {
            let led = on_space(state, move |space| Some(space.tracks(&[track]).unwrap_or_default())).await?;
            parts(state, led.into_iter().map(|track| Picked { track, why: stelly_core::api::Why::Other, near: Vec::new(), around: Vec::new() }).collect()).await
        }
        None => Vec::new(),
    };
    let more = suggest(state, user, vec![(source, count.min(AT_ONCE).saturating_sub(found.len()), before)]).await?.pop();
    found.extend(more.unwrap_or_default());
    Ok(found)
}

/// `ids`, chosen by a station or a radio, each with its part and why it is
/// one for `user`.
pub async fn told(state: &AppState, user: i64, ids: Vec<i64>) -> Result<Vec<Suggestion>, Failure> {
    let person = state.hub.person(user, crate::likes::now()).await?;
    let picked = on_space(state, move |space| space.told(&person, &ids)).await?;
    Ok(parts(state, picked).await)
}

/// Each with its part to hear.
async fn parts(state: &AppState, picked: Vec<Picked>) -> Vec<Suggestion> {
    // Read minutes into a start: until then a part is guessed at, rather
    // than Dig kept waiting.
    let service = state.hub.mix();
    let mix = if service.not_ready().is_none() { service.mix().await.ok() } else { None };
    let mut found = Vec::new();
    for one in picked {
        found.push(with_part(state, mix.as_ref(), one).await);
    }
    found
}

/// What goes in a set. Not before the mix library is read: nothing else can
/// say what mixes.
async fn for_set(state: &AppState, person: Person, set: i64, (source, count, before): (Source, usize, Vec<i64>), now: i64) -> Result<Vec<Suggestion>, Failure> {
    let wanted = wanted_by_set(state, person.id, set).await?;
    let service = state.hub.mix().clone();
    if let Some(why) = service.not_ready() {
        return Err(Failure::unavailable(format!("not yet: {why}")));
    }
    let mix = service.mix().await?;
    let of = mix.clone();
    let picked = on_space(state, move |space| {
        let scale = service.scale(&of);
        space.fitting(&person, &of, scale, &wanted, &Ask { source: &source, count, before: &before, day: now / 86_400, now })
    })
    .await?;
    let mut suggested = Vec::new();
    for one in picked {
        suggested.push(with_part(state, Some(&mix), one).await);
    }
    Ok(suggested)
}

/// The part of `track` to hear, from and until.
pub async fn part_of(state: &AppState, mix: &Arc<Mix>, track: i64) -> (f64, f64) {
    let meta = TrackMeta { track_id: track, ..TrackMeta::default() };
    let part = with_part(state, Some(mix), Picked { track: meta, why: stelly_core::api::Why::Sounds, near: Vec::new(), around: Vec::new() }).await;
    (part.from, part.until)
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

#[derive(Deserialize)]
pub struct Playing {
    /// The track the asker hears, in a room or not, for what is near it.
    playing: Option<i64>,
    /// Minutes their clock is ahead of UTC, for what is of a time of day.
    #[serde(default)]
    offset: i64,
}

/// The stations of one person, see `stations`.
async fn stations(state: &AppState, person: Person, picked: Vec<Style>, offset: i64) -> Result<Vec<Station>, Failure> {
    let (plays, words) = state.hub.plays_and_words(person.id).await?;
    let mut made = Vec::new();
    for (id, phrase) in words {
        made.push(Made { id, embedding: state.hub.embed(&phrase).await.ok(), phrase });
    }
    on_space(state, move |space| space.stations(&person, &Asked { plays: &plays, picked: &picked, made: &made, now: crate::likes::now(), offset })).await
}

pub async fn discover(State(state): State<AppState>, PlayAuth(device): PlayAuth, Query(query): Query<Playing>) -> Reply<Discover> {
    let user = device.user_id;
    if state.hub.space().derived().is_none() {
        let corpus = state.hub.corpus().await?;
        return Ok(Json(Discover { analysed: corpus.analysed, to_analyse: corpus.to_analyse, ..Discover::default() }));
    }
    let person = state.hub.person(user, crate::likes::now()).await?;
    let styles = state.hub.picked_styles(user).await?;
    if person.is_new() {
        let sources = if styles.is_empty() { Vec::new() } else { opened(&state, user, vec![Source::Styles { styles: styles.clone() }]).await? };
        let stations = stations(&state, person, styles.clone(), query.offset).await?;
        return Ok(Json(Discover { ready: true, fresh: true, styles, sources, stations, ..Discover::default() }));
    }
    let mut sources = vec![Source::New, Source::Out, Source::Forgotten];
    sources.extend(query.playing.map(|track| Source::Near { track }));
    let stations = stations(&state, person, styles.clone(), query.offset).await?;
    Ok(Json(Discover { ready: true, styles, sources: opened(&state, user, sources).await?, stations, ..Discover::default() }))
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

/// What the asker kept for a set to come, the last first.
pub async fn kept(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Vec<Kept>> {
    Ok(Json(state.hub.kept(device.user_id).await?))
}

pub async fn keep(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(new): Json<Kept>) -> Reply<serde_json::Value> {
    // Put back by an Undo, it says when it was kept.
    let now = crate::likes::now();
    let at = if new.at > 0 { new.at.min(now) } else { now };
    state.hub.keep(device.user_id, Kept { at, ..new }).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn drop_kept(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(track): Path<i64>) -> Reply<serde_json::Value> {
    state.hub.drop_kept(device.user_id, track).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Styles {
    styles: Vec<Style>,
}

pub async fn pick_styles(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(picked): Json<Styles>) -> Reply<serde_json::Value> {
    state.hub.pick_styles(device.user_id, picked.styles).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// The longest a station's words may be: the tower reads no further.
const WORDS: usize = 80;

#[derive(Deserialize)]
pub struct Words {
    phrase: String,
}

/// Keep a station made from words, for as long as they can be read.
pub async fn make_station(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(words): Json<Words>) -> Reply<serde_json::Value> {
    let phrase = words.phrase.split_whitespace().collect::<Vec<_>>().join(" ");
    if phrase.is_empty() || phrase.chars().count() > WORDS {
        return Err(Failure::unprocessable(format!("a station takes 1 to {WORDS} letters")));
    }
    state.hub.embed(&phrase).await?;
    let id = state.hub.add_station(device.user_id, phrase).await?;
    Ok(Json(serde_json::json!({ "id": id })))
}

pub async fn drop_station(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<serde_json::Value> {
    state.hub.remove_station(device.user_id, id).await?;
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
