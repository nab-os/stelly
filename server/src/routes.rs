//! The API.
//!
//! Thin on purpose: every handler is a scope check and a call into `Hub`.
//! There must never be a second implementation here.
//!
//! Bounded gestures are `play`, unbounded jobs are `pipeline`.

use crate::auth::{AdminAuth, PlayAuth};
use crate::discover_routes;
use crate::room_routes::{self, InRoom};
use crate::rooms::Origin;
use crate::provider::{self, Timings};
use crate::space::Prepared;
use crate::{AppState, Failure};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use stelly_core::api::{
    BlockedArtist, Corpus, CrawlStatus, Device, GenerateRequest, Mine, OrderRequest, PairingGrant,
    PipelineStatus, Recipe, Scope, SpaceInfo, SpaceSearch, SpaceSort, Stage, Step,
    ExportJob, ExportRequest, ExportTarget, Lyrics, NewSet, SaveMix, SavedMix, SetEditRequest, SetRenders, SetSummary, SetVibe, Target, TrackMeta, TracksRequest, User, Word,
    VIBE_UNAVAILABLE,
};
use stelly_core::session::{Command, Session};
use stelly_core::styles::SetStyles;
use stelly_core::sets::{SetDoc, SetEdit};
use stelly_core::catalogue::{Capabilities, Quality, RemoteAlbum, RemoteArtist, RemotePlaylist, RemoteTrack};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::time::{Duration, Instant};
use tokio_stream::wrappers::ReceiverStream;
use tower_http::compression::CompressionLayer;

/// The most tracks one generate request gets: the app's slider stops at 60
/// and its longest list at 500. Radio and path cost a pass over the whole
/// space per track, and every client waits on the engine while one runs.
const GENERATE_CAP: usize = 500;

/// A search, or a page's album, artist or discography, past this is logged
/// with where its time went.
const SLOW_BROWSE: Duration = Duration::from_secs(2);

/// The largest a session command may be. A queue goes whole, in a list played
/// or a session taken back after an outage, at up to a KB and a half a track
/// with its credits: axum's own 2 MB is a few thousand.
const SESSION_BODY: usize = 16 * 1024 * 1024;

pub(crate) type Reply<T> = Result<Json<T>, Failure>;

pub fn router(state: AppState) -> Router {
    Router::new()
        // --------------------------------------------------------- browsing
        .route("/api/search", get(search))
        .route("/api/capabilities", get(capabilities))
        .route("/api/providers", get(providers))
        .route("/api/favourites/ids", get(favourite_ids))
        .route("/api/favourites/tracks", get(favourite_tracks))
        .route("/api/favourites/albums", get(favourite_albums))
        .route("/api/favourites/artists", get(favourite_artists))
        .route("/api/releases", get(recent_releases))
        .route("/api/playlists", get(playlists).post(export_playlist))
        .route("/api/playlists/{id}", get(playlist_tracks))
        .route("/api/albums/{id}", get(album_tracks))
        .route("/api/artists/{id}", get(artist))
        .route("/api/artists/{id}/albums", get(artist_albums))
        .route("/api/artists/{id}/similar", get(similar_artists))
        // --------------------------------------------------------- playback
        .route("/api/tracks/{id}/url", get(file_url))
        .route("/api/session", get(session).post(session_command).layer(DefaultBodyLimit::max(SESSION_BODY)))
        .route("/api/session/events", get(session_events))
        .route("/api/session/request", post(room_routes::request))
        // -------------------------------------------------------- discover
        .route("/api/discover", get(discover_routes::discover))
        .route("/api/discover/styles", post(discover_routes::pick_styles))
        .route("/api/stations", post(discover_routes::make_station))
        .route("/api/stations/{id}", delete(discover_routes::drop_station))
        .route("/api/dig", post(discover_routes::dig))
        .route("/api/dig/answer", post(discover_routes::answer))
        .route("/api/dig/never", get(discover_routes::never))
        .route("/api/kept", get(discover_routes::kept).post(discover_routes::keep))
        .route("/api/kept/{track}", delete(discover_routes::drop_kept))
        .route("/api/rooms", get(room_routes::rooms).post(room_routes::new_room))
        .route("/api/rooms/{id}", post(room_routes::change_room).delete(room_routes::remove_room))
        .route("/api/rooms/{id}/bring", post(room_routes::bring))
        .route("/api/rooms/{id}/take", post(room_routes::take))
        // ---------------------------------------------------- text steering
        .route("/api/embed", post(embed))
        .route("/api/embed/available", get(embed_available))
        // ----------------------------------------------------------- hiding
        .route("/api/blocked", get(blocked).post(block))
        .route("/api/blocked/{id}", delete(unblock))
        // ------------------------------------------------------- favourites
        .route(
            "/api/favourites/{kind}/{id}",
            post(favorite_add).delete(favorite_remove),
        )
        // ----------------------------------------------------------- counts
        .route("/api/corpus", get(corpus))
        // --------------------------------------------------------- crawling
        .route("/api/crawl", get(crawl_status))
        .route("/api/crawl/start", post(crawl_start))
        .route("/api/crawl/stop", post(crawl_stop))
        // --------------------------------------------------------- pipeline
        .route("/api/pipeline", get(pipeline_status))
        .route("/api/pipeline/start", post(pipeline_start))
        .route("/api/pipeline/start-full", post(pipeline_start_full))
        .route("/api/pipeline/add", post(pipeline_add))
        .route("/api/pipeline/stop", post(pipeline_stop))
        .route("/api/pipeline/log", get(pipeline_log))
        // ------------------------------------------------------------ space
        .route("/api/space", get(space_info))
        .route("/api/space/tracks", post(space_tracks))
        .route("/api/space/artist/{id}", get(space_artist))
        .route("/api/space/search", get(space_search))
        .route("/api/space/mine", get(space_mine))
        .route("/api/space/generate", post(space_generate))
        .route("/api/space/order", post(space_order))
        .route("/api/space/describe/{id}", get(space_describe))
        .route("/api/lyrics/{id}", get(track_lyrics))
        .route("/api/tuning", get(tuning).put(set_tuning))
        .route("/api/mix/status", get(mix_status))
        .route("/api/mix/library", get(mix_library))
        .route("/api/mix/tracks", post(mix_tracks))
        .route("/api/mix/tracks/{id}", get(mix_track))
        .route("/api/mix/tracks/{id}/analyse", post(mix_track_analyse))
        .route("/api/mix/state/{id}", get(mix_state))
        .route("/api/mix/peaks/{id}", get(mix_peaks))
        .route("/api/mix/briefs", post(mix_briefs))
        .route("/api/mix/queue", get(mix_queue))
        .route("/api/mix/liked", get(mix_liked))
        .route("/api/mix/select", post(mix_select))
        .route("/api/mix/next/{id}", get(mix_next))
        .route("/api/mix/between", get(mix_between))
        .route("/api/mix/ways", get(mix_ways))
        .route("/api/mix/fill", post(mix_fill))
        .route("/api/mix/fits", post(mix_fits))
        .route("/api/mix/onward", post(mix_onward))
        .route("/api/mix/set", post(mix_set))
        .route("/api/mix/find", get(mix_find))
        .route("/api/mix/render", post(mix_render))
        .route("/api/mix/render/{key}", get(mix_render_status))
        .route("/api/mix/analyse", get(mix_job).post(mix_analyse))
        .route("/api/mix/analyse/stop", post(mix_stop))
        .route("/api/mixes", get(saved_mixes).post(save_mix))
        .route("/api/mixes/{id}", get(saved_mix).put(rename_mix).delete(delete_mix))
        .route("/api/mixes/{id}/export", post(export_mix))
        .route("/api/sets", get(sets).post(new_set))
        .route("/api/sets/{id}", get(get_set).delete(delete_set))
        .route("/api/sets/alerts", get(set_alerts))
        .route("/api/sets/{id}/gone/{track}", post(answer_gone))
        .route("/api/notices", get(notices).post(set_notices))
        .route("/api/sets/{id}/summary", get(get_set_summary))
        .route("/api/sets/{id}/edit", post(edit_set))
        .route("/api/sets/{id}/vibe", get(get_set_vibe))
        .route("/api/sets/{id}/styles", get(get_set_styles))
        .route("/api/sets/{id}/fixes", post(set_fixes))
        .route("/api/sets/{id}/renders", get(get_set_renders))
        .route("/api/sets/{id}/draft", get(draft_status).post(start_draft).delete(stop_draft))
        .route("/api/sets/{id}/duplicate", post(duplicate_set))
        .route("/api/sets/{id}/opened", post(set_opened))
        .route("/api/mix/exports/targets", get(export_targets))
        .route("/api/mix/exports/{job}", get(export_status).delete(export_forget))
        // ---------------------------------------------------------- devices
        .route("/api/devices", get(devices).post(pair_device))
        .route("/api/devices/{id}", delete(revoke_device))
        .route("/api/me", get(me))
        .route("/api/users", get(users).post(add_user))
        // ----------------------------------------------------------- health
        .route("/api/health", get(health))
        .with_state(state.clone())
        // zstd, for whoever asks, on every route: favourites, search,
        // generate and the session are tens to hundreds of KB of JSON. The
        // default predicate leaves the event streams alone, so they are not
        // buffered, and skips bodies too small to gain anything.
        .layer(CompressionLayer::new())
        // Added after the layer, so outside it: their bodies come compressed
        // already, once per change of the space.
        .merge(
            Router::new()
                .route("/api/space/index", get(space_index))
                .route("/api/space/points", get(space_points))
                .route("/api/space/points/meta", get(space_points_meta))
                .route("/api/space/vectors", get(space_vectors))
                .route("/api/mix/phrases", get(mix_phrases))
                // Audio, and served by byte range, which compression would
                // undo.
                .route("/api/mix/render/{key}/stream/{secret}", get(mix_render_stream))
                // Whole tracks, mostly FLAC, which compression gains nothing on.
                .route("/api/mix/exports/{job}/files/{n}", get(export_file))
                .with_state(state),
        )
}

// ------------------------------------------------------------------ queries

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    #[serde(default = "default_search_limit")]
    limit: usize,
    /// Comma-separated provider names to ask; all of them when absent.
    #[serde(default)]
    providers: Option<String>,
}

fn default_search_limit() -> usize {
    50
}

#[derive(Deserialize)]
struct CapQuery {
    #[serde(default = "default_cap")]
    cap: usize,
}

fn default_cap() -> usize {
    500
}

#[derive(Deserialize)]
struct LimitQuery {
    #[serde(default = "default_similar")]
    limit: usize,
}

fn default_similar() -> usize {
    20
}

#[derive(Deserialize)]
struct DaysQuery {
    #[serde(default = "default_days")]
    days: u32,
}

fn default_days() -> u32 {
    90
}

#[derive(Deserialize)]
struct QualityQuery {
    #[serde(default)]
    quality: Quality,
}

// ----------------------------------------------------------------- browsing

/// Answered with a `Server-Timing` saying where the time went: each
/// provider's wait for its answer, then its items' ids. One slow enough to
/// notice says so in the log as well. Each device searches as a search box
/// of its own: a provider that queues searches drops the device's last one
/// once its next comes, and never another device's.
async fn search(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Query(query): Query<SearchQuery>,
) -> Result<Response, Failure> {
    let timings = Timings::default();
    let (only, session) = (names(query.providers.as_deref()), provider::search_session(device.id));
    timed("a search", &timings, state.hub.search(&query.q, query.limit, &only, &session, &timings)).await
}

/// `answer`, with a `Server-Timing` saying where `timings` says its time
/// went, and the whole of it as `total`. One slow enough to notice says so
/// in the log as well, as `what`: never an id or a name.
async fn timed<T: serde::Serialize>(
    what: &str,
    timings: &Timings,
    answer: impl std::future::Future<Output = anyhow::Result<T>>,
) -> Result<Response, Failure> {
    let started = Instant::now();
    let answer = answer.await;
    let took = timings.header(started.elapsed());
    if started.elapsed() >= SLOW_BROWSE {
        eprintln!("{what} took {:.1}s: {took}", started.elapsed().as_secs_f64());
    }
    Ok(([(header::HeaderName::from_static("server-timing"), took)], Json(answer?)).into_response())
}

async fn favourite_ids(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<stelly_core::api::LikedIds> {
    Ok(Json(state.hub.favourite_ids(device.user_id).await?))
}

/// The asking device's user's likes, nobody else's.
async fn favourite_tracks(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Query(query): Query<CapQuery>,
) -> Reply<Vec<RemoteTrack>> {
    Ok(Json(state.hub.favourite_tracks(device.user_id, query.cap).await?))
}

async fn favourite_albums(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Query(query): Query<CapQuery>,
) -> Reply<Vec<RemoteAlbum>> {
    Ok(Json(state.hub.favourite_albums(device.user_id, query.cap).await?))
}

async fn favourite_artists(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Query(query): Query<CapQuery>,
) -> Reply<Vec<RemoteArtist>> {
    Ok(Json(state.hub.favourite_artists(device.user_id, query.cap).await?))
}

/// What the asking user's liked artists have released lately.
async fn recent_releases(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Query(query): Query<DaysQuery>,
) -> Reply<Vec<RemoteAlbum>> {
    Ok(Json(state.hub.recent_releases(device.user_id, query.days.clamp(1, 365)).await?))
}

async fn playlists(
    State(state): State<AppState>,
    _: PlayAuth,
    Query(query): Query<CapQuery>,
) -> Reply<Vec<RemotePlaylist>> {
    Ok(Json(state.hub.playlists(query.cap).await?))
}

async fn playlist_tracks(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(id): Path<i64>,
    Query(query): Query<CapQuery>,
) -> Reply<Vec<RemoteTrack>> {
    Ok(Json(state.hub.playlist_tracks(id, query.cap).await?))
}

// An album's, an artist's, their discography and those like them: each
// answered with a `Server-Timing` as a search is, each provider's wait and
// its items' ids, or `cache` alone when what was held answered.

async fn album_tracks(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(id): Path<String>,
) -> Result<Response, Failure> {
    let timings = Timings::default();
    timed("an album", &timings, state.hub.album_tracks(&id, &timings)).await
}

async fn artist(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(id): Path<i64>,
) -> Result<Response, Failure> {
    let timings = Timings::default();
    timed("an artist", &timings, state.hub.artist(id, &timings)).await
}

/// Up to `cap`, newest first. A shorter ask is not always the start of a
/// longer one: see `Provider::releases`.
async fn artist_albums(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(id): Path<i64>,
    Query(query): Query<CapQuery>,
) -> Result<Response, Failure> {
    let timings = Timings::default();
    timed("a discography", &timings, state.hub.artist_albums(id, query.cap, &timings)).await
}

async fn similar_artists(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(id): Path<i64>,
    Query(query): Query<LimitQuery>,
) -> Result<Response, Failure> {
    let timings = Timings::default();
    timed("an artist's similar artists", &timings, state.hub.similar_artists(id, query.limit, &timings)).await
}

// ----------------------------------------------------------------- playback

#[derive(serde::Serialize)]
struct StreamUrl {
    url: String,
    /// From where to where in it a track is played between two cuts, when
    /// that leaves out the silences around its music, see `sets::heard`.
    #[serde(skip_serializing_if = "Option::is_none")]
    heard: Option<(f64, f64)>,
}

/// Where the provider says a track's audio is. The client streams it from
/// there; audio never proxies through here. A provider whose URLs only this
/// machine can reach is the case that would have to start proxying.
///
/// A track nobody plays is not found, told apart from a provider that does
/// not answer for now: a player goes on past the one, and waits for the
/// other.
async fn file_url(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(id): Path<i64>,
    Query(query): Query<QualityQuery>,
) -> Reply<StreamUrl> {
    match state.hub.file_url(id, query.quality).await {
        Ok(url) => {
            // Not known, it plays whole: no reason to refuse it.
            Ok(Json(StreamUrl { url, heard: state.hub.heard(id).await.unwrap_or(None) }))
        },
        Err(err) if state.hub.plays(id).await == crate::provider::Plays::No => Err(Failure::not_found(format!("no provider plays track {id}: {err:#}"))),
        Err(err) => Err(err.into()),
    }
}

fn names(list: Option<&str>) -> Vec<String> {
    list.unwrap_or_default().split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).collect()
}

/// Each provider, most preferred first, so the app can search one of them.
async fn providers(State(state): State<AppState>, _: PlayAuth) -> Reply<Vec<Capabilities>> {
    Ok(Json(state.hub.providers().await?))
}

/// What the music provider is and can do, so the app offers only that.
async fn capabilities(State(state): State<AppState>, _: PlayAuth) -> Reply<Capabilities> {
    Ok(Json(state.hub.capabilities().await?))
}

// ------------------------------------------------------------------ session

/// The session of the device's own place, or of the room it asks for, see
/// `room_routes::place`.
async fn session(State(state): State<AppState>, PlayAuth(device): PlayAuth, origin: Origin, Query(query): Query<InRoom>) -> Reply<Session> {
    Ok(Json(room_routes::place_of(&state, &device, &query, origin)?.snapshot()))
}

/// What a device's command does: an edit sent with its undo is the edit,
/// and is checked as one.
fn sent(op: &stelly_core::session::Op) -> &stelly_core::session::Op {
    match op {
        stelly_core::session::Op::Edit { edit, .. } => edit,
        op => op,
    }
}

async fn session_command(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    origin: Origin,
    Query(query): Query<InRoom>,
    Json(mut command): Json<Command>,
) -> Reply<serde_json::Value> {
    use stelly_core::session::Op;
    let op = sent(&command.op);
    // Reports come every few seconds and turn nothing on.
    let turns_on = !matches!(op, Op::Report { .. });
    let starts_set = matches!(op, Op::StartSet { .. });
    // The server's own, which no device sends.
    if matches!(op, Op::Steered { .. }) {
        return Err(Failure::unprocessable("how far steering has got is the server's to say"));
    }
    if matches!(op, Op::Mixing { .. }) {
        return Err(Failure::unprocessable("the runs of a mixed queue are the server's to lay"));
    }
    let playback = room_routes::place_of(&state, &device, &query, origin)?;
    let op = match &mut command.op {
        Op::Edit { edit, .. } => edit,
        op => op,
    };
    if let Op::Place { track, .. } = op {
        *track = with_lengths(&state, &playback, vec![track.clone()]).await.remove(0);
    }
    playback.command(&device, command).map_err(room_routes::refusal)?;
    if turns_on {
        room_routes::keep_going(&state, &playback);
    }
    if starts_set {
        room_routes::keep_host(&state, &playback).await;
    }
    // Not waited for: what the device asked is done.
    tokio::spawn(async move { room_routes::keep_played(&state, &playback).await });
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// An event stream, marked so that a reverse proxy passes each event on as it
/// is written. nginx otherwise holds a response back until its buffer fills,
/// and a session update, which the app waits on before it can play, sat there
/// until whatever came next pushed it through.
fn unbuffered<S>(events: Sse<S>) -> impl IntoResponse
where
    Sse<S>: IntoResponse,
{
    ([("x-accel-buffering", "no")], events)
}

/// Push the session to one device on every change.
///
/// Opening this is also what makes a device show up in the output picker, so
/// it is held open for as long as the app runs. The queue is left out of an
/// update when it has not changed since the last one on this stream, which is
/// most of them: a position report every few seconds should not resend
/// hundreds of tracks to every device. When it has, an app that asks for
/// splices gets only what changed.
async fn session_events(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    origin: Origin,
    Query(query): Query<EventsQuery>,
) -> Result<impl IntoResponse, Failure> {
    let place = InRoom { room: query.room, alone: query.alone };
    let playback = room_routes::place_of(&state, &device, &place, origin)?;
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(16);
    let (mut published, listening) = playback.connect(&device);
    let mut rooms = state.playback.watch_rooms();

    tokio::spawn(async move {
        let _listening = listening;
        let mut sent_queue: Option<u64> = None;
        let mut sent_may = None;
        let mut check = tokio::time::interval(ROOM_CHECK);
        let mut look = tokio::time::interval(LOOK);
        loop {
            tokio::select! {
                changed = published.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                // Without this a closed stream would only be noticed on the
                // next change, and the device would stay listed until then.
                _ = sender.closed() => return,
                _ = look.tick() => {
                    playback.look();
                    continue;
                }
                // Still its place, and what it may do there. The stream is
                // ended when it is not: the device asks again, and is told.
                moved = async {
                    tokio::select! {
                        changed = rooms.changed() => changed.is_ok(),
                        _ = check.tick() => false,
                    }
                } => {
                    let now = room_routes::place_of(&state, &device, &place, origin);
                    if !now.is_ok_and(|now| std::sync::Arc::ptr_eq(&now, &playback)) {
                        return;
                    }
                    if !moved && sent_may == Some(playback.may(&device)) {
                        continue;
                    }
                }
            }

            let session = published.borrow_and_update().clone();
            let may = playback.may(&device);
            let update = session.update(device.id, may, sent_queue, query.splices);
            sent_may = Some(may);
            sent_queue = Some(session.queue_version());
            if sender.send(Ok(Event::default().data(update))).await.is_err() {
                return;
            }
        }
    });

    Ok(unbuffered(Sse::new(ReceiverStream::new(receiver)).keep_alive(KeepAlive::default())))
}

/// How often a stream looks again at whether its device may still follow.
const ROOM_CHECK: Duration = Duration::from_secs(60);

/// How often the output is looked at, see `Playback::look`.
const LOOK: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct EventsQuery {
    /// The room to follow; none for the device's own place.
    room: Option<i64>,
    /// The device's own session, see `InRoom::alone`.
    #[serde(default)]
    alone: bool,
    /// Whether the app applies `Update::splice`. Apps from before it do not
    /// ask, and get the whole queue on every change as they always did.
    #[serde(default)]
    splices: bool,
}

#[derive(Deserialize)]
struct ExportBody {
    name: String,
    track_ids: Vec<i64>,
}

#[derive(serde::Serialize)]
struct Created {
    id: i64,
}

async fn export_playlist(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Json(body): Json<ExportBody>,
) -> Reply<Created> {
    Ok(Json(Created {
        id: state
            .hub
            .export_playlist(&device.user, &body.name, &body.track_ids)
            .await?,
    }))
}

// ------------------------------------------------------------ text steering

#[derive(Deserialize)]
struct EmbedBody {
    phrase: String,
}

#[derive(serde::Serialize)]
struct Embedding {
    embedding: Vec<f32>,
}

#[derive(serde::Serialize)]
struct Steering {
    available: bool,
}

/// The one space operation that crosses the wire. The tower is 479MB and its
/// answer is 512 floats, which is exactly the shape that belongs on a server.
async fn embed(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(body): Json<EmbedBody>,
) -> Reply<Embedding> {
    Ok(Json(Embedding {
        embedding: state.hub.embed(&body.phrase).await?.to_vec(),
    }))
}

async fn embed_available(State(state): State<AppState>, _: PlayAuth) -> Reply<Steering> {
    Ok(Json(Steering {
        available: state.hub.can_steer(),
    }))
}

// ------------------------------------------------------------------- hiding

async fn blocked(State(state): State<AppState>, _: PlayAuth) -> Reply<Vec<BlockedArtist>> {
    Ok(Json(state.hub.blocked_artists().await?))
}

#[derive(Deserialize)]
struct BlockBody {
    artist_id: i64,
    name: String,
}

/// Hiding is `pipeline`: it only filters and is reversible, but it is the
/// whole family's space it filters, so it is for whoever looks after the
/// server. `block --purge`, which deletes, is not exposed over HTTP at all.
async fn block(
    State(state): State<AppState>,
    _: AdminAuth,
    Json(body): Json<BlockBody>,
) -> Reply<serde_json::Value> {
    state.hub.block_artist(body.artist_id, &body.name).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn unblock(
    State(state): State<AppState>,
    _: AdminAuth,
    Path(id): Path<i64>,
) -> Reply<serde_json::Value> {
    state.hub.unblock_artist(id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Liking is `play`: it is the asking user's own list, kept here, and never
/// reaches the Qobuz account.
async fn favorite_add(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path((kind, id)): Path<(String, String)>,
) -> Reply<serde_json::Value> {
    state.hub.favorite_add(&kind, &id, device.user_id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// The asking user's weights on the space's blocks; nobody else's.
async fn tuning(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<HashMap<String, f32>> {
    Ok(Json(state.hub.tuning(device.user_id).await?))
}

/// Keep them, the whole set as the client has it. None is back to defaults.
async fn set_tuning(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Json(weights): Json<HashMap<String, f32>>,
) -> Reply<serde_json::Value> {
    state.hub.set_tuning(device.user_id, weights).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn favorite_remove(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path((kind, id)): Path<(String, String)>,
) -> Reply<serde_json::Value> {
    state.hub.favorite_remove(&kind, &id, device.user_id).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ------------------------------------------------------------------- counts

async fn corpus(State(state): State<AppState>, _: PlayAuth) -> Reply<Corpus> {
    Ok(Json(state.hub.corpus().await?))
}

// ----------------------------------------------------------------- crawling

async fn crawl_status(State(state): State<AppState>, _: PlayAuth) -> Reply<CrawlStatus> {
    Ok(Json(state.hub.crawl_status().await?))
}

#[derive(Deserialize)]
struct CrawlBody {
    #[serde(default = "default_distance")]
    max_distance: i64,
}

fn default_distance() -> i64 {
    stelly_core::api::DEFAULT_MAX_DISTANCE
}

/// Unbounded, so `pipeline`: this runs until the frontier empties.
async fn crawl_start(
    State(state): State<AppState>,
    _: AdminAuth,
    Json(body): Json<CrawlBody>,
) -> Reply<serde_json::Value> {
    state.hub.crawl_start(body.max_distance).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn crawl_stop(State(state): State<AppState>, _: AdminAuth) -> Reply<serde_json::Value> {
    state.hub.crawl_stop().await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ----------------------------------------------------------------- pipeline

async fn pipeline_status(State(state): State<AppState>, _: PlayAuth) -> Reply<PipelineStatus> {
    Ok(Json(state.hub.pipeline_status().await?))
}

#[derive(Deserialize)]
struct StageBody {
    stage: Stage,
}

async fn pipeline_start(
    State(state): State<AppState>,
    _: AdminAuth,
    Json(body): Json<StageBody>,
) -> Reply<serde_json::Value> {
    state.hub.pipeline_start(body.stage).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn pipeline_start_full(
    State(state): State<AppState>,
    _: AdminAuth,
) -> Reply<serde_json::Value> {
    state.hub.pipeline_start_full().await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// `play`, though it runs stages: it is bounded, one track, album or
/// discography, and it is what the detail pages offer on every device.
async fn pipeline_add(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(target): Json<Target>,
) -> Reply<serde_json::Value> {
    state.hub.pipeline_add(target).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn pipeline_stop(State(state): State<AppState>, _: AdminAuth) -> Reply<serde_json::Value> {
    state.hub.pipeline_stop().await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Stream the running stage's output.
///
/// SSE rather than a poll: `layout` can be silent for minutes. Keep-alives go
/// out regardless so a proxy does not time out during that silence, and a
/// connecting client gets the retained buffer first.
async fn pipeline_log(State(state): State<AppState>, _: PlayAuth) -> impl IntoResponse {
    let (sender, receiver) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(256);
    let hub = state.hub.clone();

    tokio::spawn(async move {
        let mut cursor = 0u64;
        loop {
            let Ok(slice) = hub.pipeline_log_since(cursor).await else {
                return;
            };
            for line in slice.lines {
                if sender.send(Ok(Event::default().data(line))).await.is_err() {
                    // The client went away; nothing else to do.
                    return;
                }
            }
            cursor = slice.cursor;
            // Asleep until a line comes in, or the client goes.
            tokio::select! {
                _ = hub.pipeline_log_past(cursor) => {}
                _ = sender.closed() => return,
            }
        }
    });

    unbuffered(Sse::new(ReceiverStream::new(receiver)).keep_alive(KeepAlive::default()))
}

// -------------------------------------------------------------------- space

fn not_built() -> Failure {
    Failure::unavailable("no space has been built yet, run build-space and layout")
}

/// `rows` for `playback`'s queue, when it is mixed: each with its length as
/// measured to mix it, where it has none. A track from the space comes
/// without one, and when a night ends could not be said. Not waited for while
/// the measures are being read: a request goes in without.
pub(crate) async fn with_lengths(state: &AppState, playback: &crate::playback::Playback, mut rows: Vec<RemoteTrack>) -> Vec<RemoteTrack> {
    if !playback.snapshot().mixed || state.hub.mix().not_ready().is_some() || rows.iter().all(|row| row.duration.is_some()) {
        return rows;
    }
    let Ok(mix) = state.hub.mix().mix().await else { return rows };
    for row in rows.iter_mut().filter(|row| row.duration.is_none()) {
        row.duration = mix.track(row.id).map(|track| track.analysis.seconds.round() as i64);
    }
    rows
}

/// Run something against the loaded space off the async threads: a radio
/// walk scans the corpus once per step.
pub(crate) async fn on_space<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce(&crate::space::SpaceService) -> Option<T> + Send + 'static,
) -> Result<T, Failure> {
    let space = state.hub.space().clone();
    tokio::task::spawn_blocking(move || work(&space))
        .await
        .map_err(|err| Failure::from(anyhow::anyhow!("the worker thread panicked: {err}")))?
        .ok_or_else(not_built)
}

async fn space_info(State(state): State<AppState>, _: PlayAuth) -> Reply<SpaceInfo> {
    let tower = state.hub.can_steer();
    Ok(Json(on_space(&state, move |space| Some(space.info(tower))).await?))
}

async fn space_index(State(state): State<AppState>, _: PlayAuth, headers: HeaderMap) -> Result<Response, Failure> {
    let derived = state.hub.space().derived().ok_or_else(not_built)?;
    Ok(prepared(&headers, &derived.index_body))
}

async fn space_points(State(state): State<AppState>, _: PlayAuth, headers: HeaderMap) -> Result<Response, Failure> {
    let derived = state.hub.space().derived().ok_or_else(not_built)?;
    Ok(prepared(&headers, &derived.points))
}

/// Every track with its row of the space, for stelly-explorer. Seconds to
/// build the first time after a change, from then on what is held.
async fn space_vectors(State(state): State<AppState>, _: PlayAuth, headers: HeaderMap) -> Result<Response, Failure> {
    let body = on_space(&state, |space| space.vectors()).await?;
    Ok(prepared(&headers, &body))
}

/// Each mix-analysed track's phrases as points of the space, for
/// stelly-explorer to draw a track as the path its phrases take.
async fn mix_phrases(State(state): State<AppState>, _: PlayAuth, headers: HeaderMap) -> Result<Response, Failure> {
    let mix = state.hub.mix().mix().await?;
    let body = on_space(&state, move |space| space.phrases(&mix)).await?;
    Ok(prepared(&headers, &body))
}

#[derive(Deserialize)]
struct MetaQuery {
    /// `binary` for `map::meta_binary`. A server from before it ignores the
    /// parameter and sends JSON, which the app tells apart by its first byte.
    #[serde(default)]
    format: Option<String>,
}

async fn space_points_meta(
    State(state): State<AppState>,
    _: PlayAuth,
    Query(query): Query<MetaQuery>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    let derived = state.hub.space().derived().ok_or_else(not_built)?;
    let body = match query.format.as_deref() {
        Some("binary") => &derived.meta_binary,
        _ => &derived.meta,
    };
    Ok(prepared(&headers, body))
}

/// One of the space's cached bodies as this client can take it: 304 when it
/// holds this one already, the compressed copy when it accepts zstd, the raw
/// one otherwise. Shared, never copied.
fn prepared(headers: &HeaderMap, body: &Prepared) -> Response {
    let tag = (header::ETAG, body.tag.clone());
    if holds(headers, &body.tag) {
        return (StatusCode::NOT_MODIFIED, [tag]).into_response();
    }
    let vary = (header::VARY, "accept-encoding".to_string());
    let content_type = (header::CONTENT_TYPE, body.content_type.to_string());
    if accepts_zstd(headers) {
        let encoding = (header::CONTENT_ENCODING, "zstd".to_string());
        ([tag, vary, content_type, encoding], body.zstd.clone()).into_response()
    } else {
        ([tag, vary, content_type], body.raw.clone()).into_response()
    }
}

/// Whether `If-None-Match` names this tag. Weak tags count: the bodies are
/// the same bytes either way.
fn holds(headers: &HeaderMap, tag: &str) -> bool {
    header_items(headers, header::IF_NONE_MATCH)
        .any(|item| item == "*" || item.trim_start_matches("W/") == tag)
}

/// Whether `Accept-Encoding` takes zstd, and not at q=0.
fn accepts_zstd(headers: &HeaderMap) -> bool {
    header_items(headers, header::ACCEPT_ENCODING).any(|item| {
        let mut parts = item.split(';').map(str::trim);
        let named = parts.next().is_some_and(|coding| coding.eq_ignore_ascii_case("zstd"));
        let refused = parts.any(|param| {
            param
                .strip_prefix("q=")
                .and_then(|q| q.trim().parse::<f32>().ok())
                .is_some_and(|q| q == 0.0)
        });
        named && !refused
    })
}

/// The comma-separated items of every instance of a header.
fn header_items(headers: &HeaderMap, name: header::HeaderName) -> impl Iterator<Item = &str> {
    headers
        .get_all(name)
        .into_iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
}

async fn space_tracks(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(body): Json<TracksRequest>,
) -> Reply<Vec<TrackMeta>> {
    Ok(Json(on_space(&state, move |space| space.tracks(&body.ids)).await?))
}

/// An artist's tracks in the space, for their page.
async fn space_artist(State(state): State<AppState>, _: PlayAuth, Path(id): Path<i64>) -> Reply<Vec<TrackMeta>> {
    Ok(Json(on_space(&state, move |space| space.artist_tracks(id)).await?))
}

/// How many words a description runs to.
const DESCRIBED_BY: usize = 12;

/// A track in words: the vocabulary scored against its audio.
async fn space_describe(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(id): Path<i64>,
) -> Reply<Vec<Word>> {
    let vocabulary = state.hub.vocabulary().await?;
    Ok(Json(
        on_space(&state, move |space| space.describe(id, &vocabulary, DESCRIBED_BY)).await?,
    ))
}

/// The language a track is sung in, as its lyrics tell it.
async fn track_lyrics(State(state): State<AppState>, _: PlayAuth, Path(id): Path<i64>) -> Reply<Lyrics> {
    Ok(Json(state.hub.lyrics(id).await?))
}

#[derive(Deserialize)]
struct SpaceSearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    sort: SpaceSort,
    #[serde(default)]
    desc: bool,
    #[serde(default = "default_space_limit")]
    limit: usize,
    /// By their artists' names too, not only their titles.
    #[serde(default)]
    artists: bool,
}

fn default_space_limit() -> usize {
    720
}

async fn space_search(
    State(state): State<AppState>,
    _: PlayAuth,
    Query(query): Query<SpaceSearchQuery>,
) -> Reply<SpaceSearch> {
    Ok(Json(
        on_space(&state, move |space| space.search(&query.q, query.sort, query.desc, query.limit, query.artists)).await?,
    ))
}

/// The asker's likes and listens among the space's tracks, for the map to
/// pick out.
async fn space_mine(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Mine> {
    let history = state.hub.history(device.user_id).await?;
    Ok(Json(on_space(&state, move |space| space.mine(&history)).await?))
}

async fn space_generate(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Json(body): Json<GenerateRequest>,
) -> Reply<Vec<Step>> {
    Ok(Json(generate_for(&state, device.user_id, body).await?))
}

/// Generate for one listener: what the route does, and what an endless
/// queue asks for on its own, see `endless`.
pub(crate) async fn generate_for(state: &AppState, user_id: i64, mut body: GenerateRequest) -> Result<Vec<Step>, Failure> {
    // Clamped rather than refused, so a client asking for more still gets a
    // list.
    body.count = body.count.min(GENERATE_CAP);
    let best = body.best;
    let step = |one: stelly_core::api::Suggestion| Step { part: best.then(|| one.part()), track: one.track, similarity: None };
    if let Recipe::Source { source, .. } = body.recipe {
        let found = discover_routes::list(state, user_id, source, body.count, body.exclude).await?;
        return Ok(found.into_iter().map(step).collect());
    }
    // Embedded here rather than by the client, which saves a phone one round
    // trip and 512 floats each way.
    let mut embedded = crate::space::Embedded::default();
    if let Recipe::Drift { phrase, .. } | Recipe::Mood { phrase } | Recipe::Station { phrase: Some(phrase), .. } = &body.recipe {
        embedded.phrase = Some(state.hub.embed(phrase).await?);
    }
    if matches!(body.recipe, Recipe::Wave { .. } | Recipe::Steer { .. } | Recipe::Station { .. }) {
        embedded.axes = energy_axes(state).await.map(std::sync::Arc::new);
    }
    let history = if wants_history(&body.recipe) { state.hub.history(user_id).await? } else { Default::default() };
    let refused = state.hub.refused(user_id).await?;
    let steps = on_space(state, move |space| space.generate(&body, &embedded, &history, &refused)).await?;
    if !best {
        return Ok(steps);
    }
    let ids = steps.iter().map(|step| step.track.track_id).collect();
    Ok(discover_routes::told(state, user_id, ids).await?.into_iter().map(step).collect())
}

/// Whether a recipe is for someone's ears: radio steers away from what they
/// have heard, an excursion, or a wave without a seed, leaves from what they
/// know, a favourites radio keeps to what they like, and an artist radio
/// steers away from what they have heard of that artist's.
fn wants_history(recipe: &Recipe) -> bool {
    matches!(
        recipe,
        Recipe::Radio { .. }
            | Recipe::Excursion { .. }
            | Recipe::Wave { .. }
            | Recipe::Steer { .. }
            | Recipe::Favourites { .. }
            | Recipe::Artist { .. }
            | Recipe::Station { .. }
    )
}

/// CLAP's energy and danceability directions, one after the other, as a
/// wave's energy reads them: one end of each axis less the other, as
/// build-space makes them. None without the text tower, and energy then
/// makes do with the space's columns.
async fn energy_axes(state: &AppState) -> Option<Vec<f32>> {
    let mut axes = Vec::new();
    for name in crate::pipeline::labels::ENERGY_AXES {
        let (one, other) = crate::pipeline::labels::mood(name)?;
        let (one, other) = (state.hub.embed(one).await.ok()?, state.hub.embed(other).await.ok()?);
        axes.extend(one.iter().zip(other.iter()).map(|(a, b)| a - b));
    }
    Some(axes)
}

async fn space_order(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(body): Json<OrderRequest>,
) -> Reply<Vec<i64>> {
    Ok(Json(on_space(&state, move |space| space.order(&body)).await?))
}

// ------------------------------------------------------------------ devices

/// The asking device, with whose it is and what it may do, so a client can
/// say so and leave out what it would be refused.
async fn me(PlayAuth(device): PlayAuth) -> Json<Device> {
    Json(device)
}

/// `admin` sees the whole family's devices, anyone else their own.
fn owned_by(device: &Device) -> Option<i64> {
    match device.scope {
        Scope::Admin => None,
        Scope::Play => Some(device.user_id),
    }
}

/// Run something against the devices and users off the async threads: it
/// reads and writes the database, and a write can wait on a stage's lock.
pub(crate) async fn on_auth<T: Send + 'static>(
    state: &AppState,
    work: impl FnOnce(&crate::auth::AuthStore) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, Failure> {
    let auth = state.auth.clone();
    Ok(tokio::task::spawn_blocking(move || work(&auth))
        .await
        .map_err(|err| anyhow::anyhow!("the worker thread panicked: {err}"))??)
}

async fn devices(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Vec<Device>> {
    Ok(Json(on_auth(&state, move |auth| auth.list(owned_by(&device))).await?))
}

#[derive(Deserialize)]
struct PairBody {
    name: String,
    scope: Scope,
    /// Whose device it is, by name. The pairing device's own user when
    /// absent.
    #[serde(default)]
    user: Option<String>,
}

/// `play` may pair its own user's next device, for `play` only: setting up a
/// new phone should not need whoever has the admin device to hand either.
async fn pair_device(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Json(body): Json<PairBody>,
) -> Reply<PairingGrant> {
    if device.scope == Scope::Play {
        if body.scope != Scope::Play {
            return Err(Failure::forbidden("only an admin device can pair an admin one"));
        }
        if body.user.as_deref().is_some_and(|user| user != device.user) {
            return Err(Failure::forbidden("only an admin device can pair someone else's"));
        }
    }
    let grant = on_auth(&state, move |auth| {
        let user = auth.user_for_pairing(Some(body.user.as_deref().unwrap_or(&device.user)))?;
        auth.issue(&body.name, body.scope, &user)
    })
    .await?;
    Ok(Json(grant))
}

/// `play` may revoke its own user's devices, a lost phone should not need
/// whoever has the admin device to hand.
async fn revoke_device(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
) -> Reply<serde_json::Value> {
    on_auth(&state, move |auth| auth.revoke(id, owned_by(&device))).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn users(State(state): State<AppState>, _: AdminAuth) -> Reply<Vec<User>> {
    Ok(Json(on_auth(&state, |auth| auth.users()).await?))
}

#[derive(Deserialize)]
struct UserBody {
    name: String,
}

/// Someone new in the family, for `pipeline`: the same trust as pairing them
/// a device, which is the next thing to do.
async fn add_user(
    State(state): State<AppState>,
    _: AdminAuth,
    Json(body): Json<UserBody>,
) -> Reply<User> {
    Ok(Json(on_auth(&state, move |auth| auth.add_user(&body.name)).await?))
}

// ------------------------------------------------------------------- health

/// The one unauthenticated route. Says that something is listening, which
/// is what a health check is for, and whether the mix library is in, before
/// which nothing builds or mixes: a deploy waits on `ready`, a restart does
/// not, as music plays without it.
async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "ok": true, "service": "stelly-server", "ready": state.hub.mix().not_ready().is_none() }))
}

// ---------------------------------------------------------------------- mix
//
// Whole tracks analysed for mixing: what stelly-mix's clients ask, in the
// shapes `stelly_mix::api` gives them. Reading is `play`; starting an
// analysis, hours of downloading and CPU, is `admin`.

async fn mix_status(State(state): State<AppState>, _: PlayAuth) -> Reply<stelly_mix::api::Status> {
    let mix = state.hub.mix().mix().await?;
    Ok(Json(stelly_mix::api::Status { tracks: mix.len(), version: crate::mix::VERSION }))
}

async fn mix_library(State(state): State<AppState>, _: PlayAuth) -> Reply<Vec<stelly_mix::api::TrackSummary>> {
    let mix = state.hub.mix().mix().await?;
    Ok(Json(tokio::task::spawn_blocking(move || mix.summaries()).await.map_err(anyhow::Error::from)?))
}

/// Several entries at once, the ones the library holds of those asked: what a
/// client mirroring the library fetches, a few hundred a request.
async fn mix_tracks(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(body): Json<stelly_mix::api::EntriesRequest>,
) -> Reply<Vec<stelly_mix::api::Entry>> {
    let mix = state.hub.mix().mix().await?;
    let entries = body
        .ids
        .iter()
        .filter_map(|&id| Some(stelly_mix::api::Entry { id, track: mix.track(id)?.clone() }))
        .collect();
    Ok(Json(entries))
}

async fn mix_track(State(state): State<AppState>, _: PlayAuth, Path(id): Path<i64>) -> Reply<stelly_mix::library::Track> {
    let mix = state.hub.mix().mix().await?;
    let track = mix.track(id).cloned().ok_or_else(|| Failure::not_found(format!("track {id} has no mix analysis")))?;
    Ok(Json(track))
}

/// A mix-analysed track's waveform, as raw bytes: per column of the whole
/// track its loudest sample then its RMS, 0 to 255 of the track's loudest,
/// so as many columns as half its length. 202 with no body while it is
/// being made for a track analysed before waveforms were kept: ask again.
async fn mix_peaks(State(state): State<AppState>, _: PlayAuth, Path(id): Path<i64>) -> Result<Response, Failure> {
    use crate::peaks::Peaks;
    match state.hub.mix_peaks(id).await? {
        None => Err(Failure::not_found(format!("track {id} has no mix analysis"))),
        Some(Peaks::Ready(peaks)) => Ok(([(header::CONTENT_TYPE, "application/octet-stream")], peaks).into_response()),
        Some(Peaks::Making) => Ok((StatusCode::ACCEPTED, [(header::RETRY_AFTER, "3")]).into_response()),
        Some(Peaks::Failed(why)) => Err(Failure::unavailable(format!("the waveform of track {id} could not be made: {why}"))),
    }
}

/// Where a track stands for mixing, and what its analysis found once it has
/// one: the app's, which has no use for the beats themselves.
async fn mix_state(State(state): State<AppState>, _: PlayAuth, Path(id): Path<i64>) -> Reply<stelly_core::api::MixState> {
    Ok(Json(state.hub.mix().state(id).await?))
}

#[derive(Deserialize)]
struct SinceQuery {
    /// Unix seconds; everything when absent.
    #[serde(default)]
    since: i64,
}

/// The family's liked tracks, and their liked albums' tracks, newest first:
/// what stelly-mix opens on.
async fn mix_liked(State(state): State<AppState>, _: PlayAuth, Query(query): Query<SinceQuery>) -> Reply<Vec<crate::mix::LikedTrack>> {
    Ok(Json(state.hub.mix().liked(query.since).await?))
}

/// The mix queue, for the pipeline controls.
async fn mix_queue(State(state): State<AppState>, _: PlayAuth) -> Reply<stelly_core::api::MixQueue> {
    Ok(Json(state.hub.mix().queue().await?))
}

/// A selection to analyse for mixing, written as text, as the app's box and
/// `server-analyse` take it, rather than as stelly-mix's type.
async fn mix_select(
    State(state): State<AppState>,
    _: AdminAuth,
    Json(body): Json<stelly_core::api::MixSelect>,
) -> Reply<stelly_mix::api::JobStatus> {
    let selection: stelly_mix::api::Selection = body.selection.trim().parse().map_err(Failure::unprocessable)?;
    state.hub.mix().start(selection).map_err(|err| Failure::conflict(format!("{err:#}")))?;
    Ok(Json(state.hub.mix().status()))
}

/// The tempo and key of each of a list of tracks that has them.
async fn mix_briefs(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(body): Json<stelly_core::api::TracksRequest>,
) -> Reply<Vec<stelly_core::api::MixBrief>> {
    // As a wave reads it; without a built space there is none to say. The
    // axes are embedded only the first time, while the energy is worked out.
    let ids = body.ids.clone();
    let handle = tokio::runtime::Handle::current();
    let axes_state = state.clone();
    let energies = on_space(&state, move |space| {
        space.energies(&ids, || handle.block_on(energy_axes(&axes_state)))
    })
    .await
    .unwrap_or_default();
    Ok(Json(state.hub.mix().briefs(&body.ids, &energies).await?))
}

/// A track's mix analysis, made now if it has none: ahead of everything
/// queued, and waited on. `play`, like reading: it is one track.
async fn mix_track_analyse(State(state): State<AppState>, _: PlayAuth, Path(id): Path<i64>) -> Reply<stelly_mix::library::Track> {
    use crate::mix::Asked;
    match state.hub.mix().analyse_now(id).await? {
        Asked::Analysed(track) => Ok(Json(track)),
        Asked::Failed(why) => Err(Failure::unprocessable(why)),
        Asked::Unknown => Err(Failure::not_found(format!("track {id} is not in the catalogue"))),
        Asked::Waiting => Err(Failure::unavailable(format!("track {id} is still queued for its mix analysis"))),
    }
}

#[derive(Deserialize)]
struct NextQuery {
    #[serde(default = "default_stretch")]
    stretch: f64,
    #[serde(default = "default_ways")]
    limit: usize,
}

pub(crate) fn default_stretch() -> f64 {
    6.0
}

fn default_ways() -> usize {
    30
}

async fn mix_next(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
    Query(query): Query<NextQuery>,
) -> Reply<Vec<stelly_mix::api::Way>> {
    let mix = state.hub.mix().mix().await?;
    if mix.track(id).is_none() {
        return Err(Failure::not_found(format!("track {id} has no mix analysis")));
    }
    let refused = state.hub.refused(device.user_id).await?;
    let mut ways = tokio::task::spawn_blocking(move || {
        let mut ways = mix.next(id, query.stretch, query.limit + refused.len())?;
        ways.retain(|way| !refused.contains(&way.to));
        anyhow::Ok(ways)
    })
    .await
    .map_err(anyhow::Error::from)??;
    ways.truncate(query.limit);
    Ok(Json(ways))
}

#[derive(Deserialize)]
struct BetweenQuery {
    from: Option<i64>,
    to: Option<i64>,
    #[serde(default = "default_stretch")]
    stretch: f64,
    /// The tempo both ways are weighed at, a run's held at its first
    /// track's; each at its own playing track's without.
    tempo: Option<f64>,
    #[serde(default = "default_ways")]
    limit: usize,
    /// Tracks not to suggest, by id, separated by commas: the mix's own and
    /// what the queue has played.
    #[serde(default)]
    except: String,
    /// Tracks to weigh there rather than a ranking, by id, separated by
    /// commas: what a search found.
    only: Option<String>,
}

/// Ids separated by commas, anything else left out.
fn ids(list: &str) -> Vec<i64> {
    list.split(',').filter_map(|id| id.trim().parse().ok()).collect()
}

/// The tracks that go between `from` and `to` in a mix, best first, or how
/// well those in `only` do; see `bridges`. Either side may be left out, for
/// the start or the end of a mix.
async fn mix_between(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Query(query): Query<BetweenQuery>,
) -> Reply<Vec<stelly_core::api::MixBridge>> {
    let service = state.hub.mix().clone();
    let mix = service.mix().await?;
    // Not in a ranking; in what they searched for themselves, as found.
    let refused = if query.only.is_none() { state.hub.refused(device.user_id).await? } else { HashSet::new() };
    let ask = crate::bridges::Ask {
        from: query.from,
        to: query.to,
        stretch: query.stretch,
        tempo: query.tempo.filter(|tempo| tempo.is_finite() && *tempo > 0.0),
        limit: query.limit.min(200),
        except: ids(&query.except).into_iter().chain(refused).collect(),
        only: query.only.as_deref().map(ids),
    };
    let found = tokio::task::spawn_blocking(move || {
        let scale = service.scale(&mix);
        crate::bridges::between(&mix, scale, &ask)
    })
    .await
    .map_err(anyhow::Error::from)?;
    match found {
        Ok(found) => Ok(Json(found)),
        Err(refused) => Err(refusal(refused)),
    }
}

/// What a refused ask says.
fn refusal(refused: crate::bridges::Refused) -> Failure {
    use crate::bridges::Refused;
    match refused {
        Refused::Nowhere => Failure::unprocessable("ask for a track before or after, or both"),
        Refused::Unknown(id) => Failure::not_found(format!("track {id} has no mix analysis")),
        Refused::NoWay => Failure::unprocessable("no way there from here").with_code(stelly_core::api::NO_WAY),
    }
}

/// The most ways `/api/mix/ways` answers with, and how many it does unless
/// asked for more or fewer.
const WAYS_MOST: usize = 20;
const WAYS_SHOWN: usize = 5;

#[derive(Deserialize)]
struct WaysQuery {
    from: i64,
    to: i64,
    tempo: Option<f64>,
    after: Option<f64>,
    /// The best way out of each phrase, soonest first, rather than the best
    /// ways by score; see `bridges::ways`.
    #[serde(default)]
    soonest: bool,
    count: Option<usize>,
}

/// Every way from one track into another, best first, one per phrase pair
/// that mixes: what the DJ view offers for a transition; see `bridges::ways`.
async fn mix_ways(
    State(state): State<AppState>,
    _: PlayAuth,
    Query(query): Query<WaysQuery>,
) -> Reply<Vec<stelly_core::api::MixWay>> {
    let service = state.hub.mix().clone();
    let mix = service.mix().await?;
    let count = query.count.unwrap_or(WAYS_SHOWN).min(WAYS_MOST);
    let found = tokio::task::spawn_blocking(move || {
        let scale = service.scale(&mix);
        crate::bridges::ways(&mix, scale, query.from, query.to, query.tempo, query.after, query.soonest, count)
    })
    .await
    .map_err(anyhow::Error::from)?;
    found.map(Json).map_err(refusal)
}

/// A run of tracks from one to another, planned: the tracks between are the
/// planner's to choose; see `bridges::fill`.
async fn mix_fill(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Json(mut request): Json<stelly_core::api::MixFillRequest>,
) -> Reply<stelly_core::api::MixPlan> {
    crate::bridges::check_fill(&request).map_err(Failure::bad_request)?;
    // Its two ends are the asker's, refused or not.
    let ends = [request.from, request.to];
    request.avoid.extend(state.hub.refused(device.user_id).await?.into_iter().filter(|id| !ends.contains(id)));
    let service = state.hub.mix().clone();
    let mix = service.mix().await?;
    let embedded = match request.like.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(description) => {
            let query = state.hub.embed(description).await?;
            Some((query, state.hub.embed(stelly_mix::text::BASELINE).await?))
        }
        None => None,
    };
    let found = tokio::task::spawn_blocking(move || {
        // Scored against every phrase, as `/api/mix/set` scores it.
        let like = embedded.map(|(query, baseline)| mix.likeness(&query, &baseline));
        crate::bridges::fill(&mix, &request, like)
    })
    .await
    .map_err(anyhow::Error::from)?;
    found.map(Json).map_err(refusal)
}

/// The most spots `/api/mix/fits` weighs at once: more than a queue shows.
const FITS_SPOTS: usize = 200;

/// How one track would go in at each of a list of spots, in their order:
/// what the queue shows while a track is dragged over it, asked once per
/// drag; see `bridges::fits`.
async fn mix_fits(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(request): Json<stelly_core::api::MixFitsRequest>,
) -> Reply<Vec<stelly_core::api::MixBridge>> {
    if request.spots.len() > FITS_SPOTS {
        return Err(Failure::unprocessable(format!("at most {FITS_SPOTS} spots at once")));
    }
    let service = state.hub.mix().clone();
    let mix = service.mix().await?;
    let stretch = request.stretch.unwrap_or_else(default_stretch);
    let found = tokio::task::spawn_blocking(move || {
        let scale = service.scale(&mix);
        crate::bridges::fits(&mix, scale, request.track_id, &request.spots, stretch)
    })
    .await
    .map_err(anyhow::Error::from)?;
    match found {
        Some(found) => Ok(Json(found)),
        None => Err(Failure::not_found(format!("track {} has no mix analysis", request.track_id))),
    }
}

/// How many good ways lead out of each of a few tracks, what the timeline
/// shows over the gaps ahead; see `bridges::onward`.
async fn mix_onward(
    State(state): State<AppState>,
    _: PlayAuth,
    Json(request): Json<stelly_core::api::MixOnwardRequest>,
) -> Reply<Vec<stelly_core::api::MixOnward>> {
    crate::bridges::check_onward(&request).map_err(Failure::bad_request)?;
    let service = state.hub.mix().clone();
    let mix = service.mix().await?;
    let found = tokio::task::spawn_blocking(move || {
        let scale = service.scale(&mix);
        crate::bridges::onward(&mix, scale, &request.tracks, request.tempo)
    })
    .await
    .map_err(anyhow::Error::from)?;
    Ok(Json(found))
}

/// A set, its description, if any, embedded by the server's own text tower.
async fn mix_set(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Json(request): Json<stelly_mix::api::SetRequest>,
) -> Reply<stelly_mix::api::SetPlan> {
    Ok(Json(plan_set(&state, device.user_id, request).await?))
}

/// Plan a set for one listener, of nothing that is not for them: what
/// `/api/mix/set` does, and an endless queue carrying a mix on, see `endless`.
pub(crate) async fn plan_set(state: &AppState, user_id: i64, request: stelly_mix::api::SetRequest) -> Result<stelly_mix::api::SetPlan, Failure> {
    let mix = state.hub.mix().mix().await?;
    let embedded = match request.like.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(description) => {
            let query = state.hub.embed(description).await?;
            Some((query, state.hub.embed(stelly_mix::text::BASELINE).await?))
        }
        None => None,
    };
    let refused = state.hub.refused(user_id).await?;
    let plan = tokio::task::spawn_blocking(move || {
        // Scored against every phrase, so on this side too.
        let like = embedded.map(|(query, baseline)| mix.likeness(&query, &baseline));
        mix.set(&request, crate::bridges::leaving_out(&mix, &refused, like))
    })
        .await
        .map_err(anyhow::Error::from)??;
    Ok(plan)
}

#[derive(Deserialize)]
struct FindQuery {
    q: String,
    #[serde(default = "default_ways")]
    limit: usize,
}

async fn mix_find(
    State(state): State<AppState>,
    _: PlayAuth,
    Query(query): Query<FindQuery>,
) -> Reply<Vec<stelly_mix::api::Match>> {
    let mix = state.hub.mix().mix().await?;
    let description = state.hub.embed(&query.q).await?;
    let baseline = state.hub.embed(stelly_mix::text::BASELINE).await?;
    // A pass over every phrase of every track mix-analysed.
    let found = tokio::task::spawn_blocking(move || mix.find(&description, &baseline, query.limit))
        .await
        .map_err(anyhow::Error::from)?;
    Ok(Json(found))
}

/// A planned mix rendered as a stream: started, or found already going or
/// done. A `SetPlan` from `/api/mix/set` is a request as it is.
async fn mix_render(
    State(state): State<AppState>,
    _: PlayAuth,
    Query(query): Query<RenderQuery>,
    Json(request): Json<crate::render::RenderRequest>,
) -> Reply<stelly_core::api::MixRender> {
    if !query.look {
        return Ok(Json(render_plan(&state, request, query.at).await?));
    }
    let mix = state.hub.mix().mix().await?;
    let music = state.hub.music_at_ends(&mix, &request.tracks).await?;
    let render = state.hub.render().clone();
    let looked = tokio::task::spawn_blocking(move || Ok::<_, anyhow::Error>(render.look(&crate::render::Plan::of(&mix, &request, &music)?)));
    let looked = looked.await.map_err(anyhow::Error::from)?.map_err(|err| Failure::unprocessable(format!("{err:#}")))?;
    Ok(Json(looked))
}

/// Start a planned mix's render, or find it: what `/api/mix/render` does,
/// and an endless queue carrying a mix on, which says with `at` where in it
/// the listener already is, so it renders on up to there and past.
pub(crate) async fn render_plan(
    state: &AppState,
    request: crate::render::RenderRequest,
    at: Option<f64>,
) -> Result<stelly_core::api::MixRender, Failure> {
    let mix = state.hub.mix().mix().await?;
    let music = state.hub.music_at_ends(&mix, &request.tracks).await?;
    let render = state.hub.render().clone();
    let started = tokio::task::spawn_blocking(move || {
        let plan = crate::render::Plan::of(&mix, &request, &music).map_err(|err| Failure::unprocessable(format!("{err:#}")))?;
        render.start_at(plan, at).map_err(Failure::from)
    })
    .await
    .map_err(anyhow::Error::from)??;
    Ok(started)
}

/// Start a set's render ahead of time, rendered to the end with nobody
/// listening, see `RenderService::start_whole`, or find it going or done.
pub(crate) async fn render_ahead(
    state: &AppState,
    request: crate::render::RenderRequest,
) -> Result<stelly_core::api::MixRender, Failure> {
    let mix = state.hub.mix().mix().await?;
    let music = state.hub.music_at_ends(&mix, &request.tracks).await?;
    let render = state.hub.render().clone();
    tokio::task::spawn_blocking(move || {
        let plan = crate::render::Plan::of(&mix, &request, &music).map_err(|err| Failure::unprocessable(format!("{err:#}")))?;
        render.start_whole(plan).map_err(Failure::from)
    })
    .await
    .map_err(anyhow::Error::from)?
}

#[derive(Deserialize)]
struct RenderQuery {
    /// The stream's second the listener is at, which the render keeps ahead
    /// of.
    at: Option<f64>,
    /// Render it to the end, for a listener that keeps what follows on its
    /// own device.
    #[serde(default)]
    whole: bool,
    /// Only say where its tracks lie along the stream, starting none: a set
    /// is rehearsed one of its pieces at a time.
    #[serde(default)]
    look: bool,
}

// ------------------------------------------------------------ saved mixes

/// The asking user's saved mixes, the newest first, without their plans.
async fn saved_mixes(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Vec<SavedMix>> {
    Ok(Json(state.hub.saved_mixes(device.user_id).await?))
}

/// One of them with its plan, which `/api/mix/render` takes as it is.
async fn saved_mix(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SavedMix> {
    let found = state.hub.saved_mix(device.user_id, id).await?;
    found.map(Json).ok_or_else(|| Failure::not_found(format!("you have no saved mix {id}")))
}

/// Keep a planned mix under a name. Its plan is only checked to hold
/// together: whether it still renders is for the render to say.
async fn save_mix(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(mix): Json<SaveMix>) -> Reply<SavedMix> {
    crate::mixes::check(&mix).map_err(Failure::unprocessable)?;
    Ok(Json(state.hub.save_mix(device.user_id, mix).await?))
}

#[derive(Deserialize)]
struct RenameBody {
    name: String,
}

async fn rename_mix(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
    Json(body): Json<RenameBody>,
) -> Reply<serde_json::Value> {
    if body.name.trim().is_empty() {
        return Err(Failure::unprocessable("a saved mix wants a name"));
    }
    if !state.hub.rename_mix(device.user_id, id, body.name).await? {
        return Err(Failure::not_found(format!("you have no saved mix {id}")));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn delete_mix(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<serde_json::Value> {
    if !state.hub.delete_mix(device.user_id, id).await? {
        return Err(Failure::not_found(format!("you have no saved mix {id}")));
    }
    // It may be a set, with a draft running.
    on_set_edited(&state, device.user_id, id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

// -------------------------------------------------------------------- sets

/// The asking user's sets and saved mixes, the soonest first.
async fn sets(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Vec<SetSummary>> {
    Ok(Json(state.hub.sets(device.user_id).await?))
}

/// One set, a saved mix as one without a slot.
async fn get_set(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SetDoc> {
    let found = state.hub.set(device.user_id, id).await?;
    found.map(Json).ok_or_else(|| no_set(id))
}

/// One set's summary, as the set list has it: what its checklist is read
/// from.
async fn get_set_summary(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SetSummary> {
    let found = state.hub.set_summary(device.user_id, id).await?;
    found.map(Json).ok_or_else(|| no_set(id))
}

fn no_set(id: i64) -> Failure {
    Failure::not_found(format!("you have no set {id}"))
}

/// Start a set: a name, and optionally its slot and the shape of its curve.
async fn new_set(State(state): State<AppState>, PlayAuth(device): PlayAuth, Json(new): Json<NewSet>) -> Reply<SetDoc> {
    if new.name.trim().is_empty() {
        return Err(Failure::unprocessable("a set wants a name"));
    }
    let mut check = SetDoc::default();
    check.apply(SetEdit::Slot { slot: new.slot.clone() }).map_err(Failure::unprocessable)?;
    Ok(Json(state.hub.new_set(device.user_id, new).await?))
}

/// Forget a set, and with it whatever is being drafted for it.
async fn delete_set(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<serde_json::Value> {
    if !state.hub.delete_mix(device.user_id, id).await? {
        return Err(no_set(id));
    }
    on_set_edited(&state, device.user_id, id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Called after a set has been edited or deleted: a draft running for it is
/// working from a document that no longer holds, so it is cancelled.
pub fn on_set_edited(state: &AppState, user_id: i64, set_id: i64) {
    state.drafts.cancel(user_id, set_id);
}

#[derive(Deserialize)]
struct DraftRequest {
    revision: u64,
}

/// Have the server draft a set as it is at `revision`, as a job: 202 with its
/// number, and `GET` says how far it is. A draft already running for the set
/// stops. 409 with the set as it is when `revision` is older; 422 for a set
/// with nothing to draft towards.
async fn start_draft(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
    Json(request): Json<DraftRequest>,
) -> Result<Response, Failure> {
    let doc = state.hub.set(device.user_id, id).await?.ok_or_else(|| no_set(id))?;
    if doc.revision != request.revision {
        return Ok((StatusCode::CONFLICT, Json(doc)).into_response());
    }
    if doc.slot.is_none() || doc.curve.is_none() {
        return Err(Failure::unprocessable("give the set a slot to draft"));
    }
    // Answered at once: what the draft works from, the mix library above all,
    // is read in the job itself. Read here, a first draft after a restart
    // waited minutes for it, past what any client waits for an answer.
    let (user, revision, hub) = (device.user_id, request.revision, state.hub.clone());
    let handle = tokio::runtime::Handle::current();
    let (job_state, save_state) = (state.clone(), state.clone());
    let job_id = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let this_job = job_id.clone();
    let job = state.drafts.start(
        user,
        id,
        None,
        move |cancel, progress| {
            let (mix, space, energies, closeness, sourced, styles, artists) = handle
                .block_on(draft_inputs(&job_state, user, &doc))
                .map_err(|err| crate::draft::Drafted::Failed(format!("{err:#}")))?;
            let say = |words: String| job_state.drafts.say(user, id, this_job.load(std::sync::atomic::Ordering::Relaxed), words);
            let unheard = crate::draft::vibe_said(&doc, closeness.as_ref()).map(String::from);
            if let Some(words) = unheard.clone() {
                say(words);
            }
            let energy = |track: i64| energies.get(&track).copied();
            let (kept_to, by_track) = &styles;
            let styled = crate::draft::Styled { styles: &kept_to.styles, tracks: by_track };
            let asked = crate::draft::Asked { sources: &sourced, artists: Some(&artists), welcome: artists_asked(&doc), ..Default::default() };
            let drafted = crate::draft::draft(&mix, &energy, &space, &doc, closeness.as_ref(), Some(&styled), &asked, &job_state.drafts.kept.for_mix(&mix), cancel, progress)?;
            let words = [unheard, crate::draft::missed_words(&asked.missed.borrow()), crate::draft::over_words(&drafted)];
            let words = words.into_iter().flatten().collect::<Vec<_>>().join(". ");
            if !words.is_empty() {
                say(words);
            }
            Ok(drafted)
        },
        move |drafted| async move {
            let planner = planning(&save_state, false).await;
            hub.save_set(user, drafted, revision, planner).await
        },
    );
    job_id.store(job, std::sync::atomic::Ordering::Relaxed);
    Ok((StatusCode::ACCEPTED, Json(serde_json::json!({ "job": job }))).into_response())
}

/// The artists `doc` asks for a few tracks of, by their ids.
fn artists_asked(doc: &SetDoc) -> HashSet<i64> {
    doc.sources.iter().filter(|source| source.kind == stelly_core::sets::SourceKind::Artist).filter_map(|source| source.id.parse().ok()).collect()
}

/// What a draft works from: the mix library, the space's tracks it may pick
/// from, their energies, their closeness to the vibe when it counts and the
/// server can hear it, the tracks of the set's artists and albums, and the
/// styles it keeps to with those of every track, and whose each is.
type DraftInputs = (
    std::sync::Arc<stelly_mix::mix::Mix>,
    Vec<i64>,
    HashMap<i64, f32>,
    Option<HashMap<i64, f32>>,
    Vec<(u8, Vec<i64>)>,
    (SetStyles, std::sync::Arc<HashMap<i64, stelly_core::styles::Mask>>),
    HashMap<i64, i64>,
);

async fn draft_inputs(state: &AppState, user: i64, doc: &SetDoc) -> anyhow::Result<DraftInputs> {
    let mix = state.hub.mix().clone().mix().await?;
    // The energy of what the draft may pick from, as a wave reads it: the
    // space's tracks, the account's blocked artists already out, and the
    // set's own.
    let mut asked: Vec<i64> = doc.tracks.iter().map(|row| row.id).chain(doc.crate_tracks.iter().map(|entry| entry.track)).collect();
    // The vibe as one direction, if the server can hear it: without the
    // text tower the draft goes on as if there were none, and says so.
    // Not heard at all when it doesn't count, from My tracks only say.
    let direction = match doc.vibe.as_ref().filter(|_| doc.vibe_counts()) {
        Some(vibe) => state.hub.vibe_direction(&vibe.words).await,
        None => None,
    };
    // Tracks known to be sung, when the set skips them: never Stelly's pick,
    // though one the DJ put in stays.
    let sung = if doc.no_lyrics { state.hub.sung().await? } else { HashSet::new() };
    // What is not for them is never its pick either, not even off an album
    // they asked for a few tracks of.
    let refused = state.hub.refused(user).await?;
    let handle = tokio::runtime::Handle::current();
    let axes_state = state.clone();
    let doc = doc.clone();
    let (space, energies, closeness, sourced, styles, artists) = on_space(state, move |space| {
        let space_ids: Vec<i64> = space.derived()?.index.ids.iter().copied().filter(|id| !sung.contains(id) && !refused.contains(id)).collect();
        // An album asked for is taken as it is, sung or not; an artist's
        // tracks keep to the set's filter, as there are many to choose from.
        let mut sourced = space.source_tracks(&doc.sources)?;
        let by_track = space.styles()?;
        let energies_of = || space.energies(&space_ids, || handle.block_on(energy_axes(&axes_state))).unwrap_or_default();
        let styles = crate::styles::choose(&doc, &by_track, &sourced, &energies_of);
        for ((_, ids), source) in sourced.iter_mut().zip(&doc.sources) {
            ids.retain(|id| !refused.contains(id));
            if source.kind != stelly_core::sets::SourceKind::Album {
                ids.retain(|id| !sung.contains(id));
            }
        }
        asked.extend(space_ids.iter().copied());
        asked.extend(sourced.iter().flat_map(|(_, ids)| ids.iter().copied()));
        let energies = space.energies(&asked, || handle.block_on(energy_axes(&axes_state)))?;
        let closeness = direction.and_then(|direction| space.closeness(&asked, &direction));
        Some((space_ids, energies, closeness, sourced, (styles, by_track), space.artists()?))
    })
    .await
    .map_err(|err| anyhow::anyhow!("{}", err.message()))?;
    Ok((mix, space, energies, closeness, sourced, styles, artists))
}

/// What would fix one place of a set, see `fixes`: 409 with the set as it is
/// when the asker's is older. Said to be reading while the library is, rather
/// than held until it is there.
async fn set_fixes(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
    Json(request): Json<stelly_core::api::FixRequest>,
) -> Result<Response, Failure> {
    use stelly_core::api::{Fix, FixTrack, Fixes, Unfixed};
    use crate::fixes::Found;
    let user = device.user_id;
    let doc = state.hub.set(user, id).await?.ok_or_else(|| no_set(id))?;
    if doc.revision != request.revision {
        return Ok((StatusCode::CONFLICT, Json(doc)).into_response());
    }
    let service = state.hub.mix().clone();
    if service.not_ready().is_some() {
        // Asked once, so a read starts if none has.
        drop(tokio::time::timeout(std::time::Duration::ZERO, service.mix()).await.ok());
        return Ok(Json(Fixes { unfixed: Some(Unfixed::Reading), ..Fixes::default() }).into_response());
    }
    let (mix, space, energies, _, sourced, (kept_to, by_track), artists) = draft_inputs(&state, user, &doc).await?;
    let of = mix.clone();
    let found = tokio::task::spawn_blocking(move || {
        let wanted = stelly_core::styles::mask(&kept_to.styles);
        // The rest of theirs stays out, as in a build.
        let asked: HashSet<i64> = sourced.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
        let sources = sourced.into_iter().zip(&doc.sources).map(|((_, ids), source)| (source.name.clone(), ids.into_iter().collect())).collect();
        // From the person's tracks alone, Stelly has none to put in.
        let pool: Vec<i64> = space.into_iter().filter(|id| !doc.crate_only && !asked.contains(id) && (wanted == 0 || by_track.get(id).is_some_and(|styles| styles & wanted != 0))).collect();
        let energy = |track: i64| energies.get(&track).copied();
        let library = crate::fixes::Library { mix: &of, scale: service.scale(&of), energy: &energy, pool: &pool, artists: &artists, welcome: artists_asked(&doc), sources };
        crate::fixes::search(&doc, request.at, &library)
    })
    .await
    .map_err(anyhow::Error::from)?;
    let ids: Vec<i64> = found.fixes.iter().chain(&found.costly).flat_map(|fix| fix.put.iter().copied()).collect();
    let known = on_space(&state, move |space| space.tracks(&ids)).await?;
    let put = |id: i64| Some(FixTrack { track: known.iter().find(|track| track.track_id == id)?.clone(), seconds: mix.track(id).map(|track| track.analysis.seconds) });
    let told = |fix: Found| {
        let tracks = fix.put.iter().map(|&id| put(id)).collect::<Option<Vec<_>>>()?;
        Some(Fix { kind: fix.kind, out: fix.out, put: tracks, joins: fix.joins, longer: fix.longer, edits: fix.edits, asked: fix.asked })
    };
    let all = |fixes: Vec<Found>| fixes.into_iter().filter_map(told).collect();
    Ok(Json(Fixes { fixes: all(found.fixes), costly: all(found.costly), unfixed: found.unfixed }).into_response())
}

/// The most tracks one ask of a set's vibe may name.
const VIBE_ASKED_MOST: usize = 200;

#[derive(Deserialize)]
struct VibeQuery {
    /// Track ids, comma-separated; the set's rows when none.
    tracks: Option<String>,
}

/// The tracks a set's vibe is asked of: those named, or else the set's rows.
fn vibe_tracks(asked: Option<&str>, doc: &SetDoc) -> Result<Vec<i64>, &'static str> {
    let Some(asked) = asked.map(str::trim).filter(|asked| !asked.is_empty()) else {
        return Ok(doc.tracks.iter().map(|row| row.id).collect());
    };
    let ids = asked
        .split(',')
        .map(|id| id.trim().parse::<i64>())
        .collect::<Result<Vec<i64>, _>>()
        .map_err(|_| "tracks are ids, comma-separated")?;
    if ids.len() > VIBE_ASKED_MOST {
        return Err("at most 200 tracks at once");
    }
    Ok(ids)
}

/// How close the set's tracks, or those asked of, sound to its vibe, worked
/// out now. Nothing when the set has no vibe that counts (`vibe_counts`);
/// "vibe not available on this server" when the server can't hear it, its
/// text tower or the space's CLAP vectors missing. A track asked of with no
/// CLAP vector is left out.
async fn get_set_vibe(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
    Query(query): Query<VibeQuery>,
) -> Reply<SetVibe> {
    let doc = state.hub.set(device.user_id, id).await?.ok_or_else(|| no_set(id))?;
    let ids = vibe_tracks(query.tracks.as_deref(), &doc).map_err(Failure::bad_request)?;
    let Some(vibe) = doc.vibe.as_ref().filter(|_| doc.vibe_counts()) else {
        return Ok(Json(SetVibe::default()));
    };
    let unavailable = || Json(SetVibe { said: Some(VIBE_UNAVAILABLE.into()), ..SetVibe::default() });
    let Some(direction) = state.hub.vibe_direction(&vibe.words).await else {
        return Ok(unavailable());
    };
    Ok(match on_space(&state, move |space| space.closeness(&ids, &direction)).await {
        Ok(closeness) => Json(SetVibe { closeness, said: None }),
        Err(_) => unavailable(),
    })
}

/// The styles a build of the set would keep to now, and what says so.
async fn get_set_styles(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SetStyles> {
    let doc = state.hub.set(device.user_id, id).await?.ok_or_else(|| no_set(id))?;
    Ok(Json(styles_of_set(&state, doc).await?))
}

/// What a set keeps to, see `styles::choose`.
async fn styles_of_set(state: &AppState, doc: SetDoc) -> Result<SetStyles, Failure> {
    let handle = tokio::runtime::Handle::current();
    let axes_state = state.clone();
    on_space(state, move |space| {
        let sourced = space.source_tracks(&doc.sources)?;
        let by_track = space.styles()?;
        let energies = || {
            let ids: Vec<i64> = by_track.keys().copied().collect();
            space.energies(&ids, || handle.block_on(energy_axes(&axes_state))).unwrap_or_default()
        };
        Some(crate::styles::choose(&doc, &by_track, &sourced, &energies))
    })
    .await
}

/// Set `id` of `user`'s, as far as what would go in it depends on it.
pub(crate) async fn wanted_by_set(state: &AppState, user: i64, id: i64) -> Result<crate::fitting::Wanted, Failure> {
    let doc = state.hub.set(user, id).await?.ok_or_else(|| no_set(id))?;
    let sung = if doc.no_lyrics { state.hub.sung().await? } else { HashSet::new() };
    let tracks = doc.tracks.iter().map(|row| row.id).chain(doc.crate_tracks.iter().map(|entry| entry.track)).collect();
    Ok(crate::fitting::Wanted { tracks, styles: styles_of_set(state, doc).await?.styles, sung })
}

/// A set's runs, where each plays in the set, and the render of each as the
/// keeper and the renderer know it. It renders nothing and builds no plan,
/// but asking after a render keeps it from being evicted.
async fn get_set_renders(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SetRenders> {
    let doc = state.hub.set(device.user_id, id).await?.ok_or_else(|| no_set(id))?;
    let render = state.hub.render().clone();
    let revision = doc.revision;
    let runs = tokio::task::spawn_blocking(move || {
        let seen = crate::set_renders::seen_runs(&doc);
        crate::set_renders::runs_of(&doc, &seen, |key| render.status(key, None))
    })
    .await
    .map_err(anyhow::Error::from)?;
    Ok(Json(SetRenders { revision, runs }))
}

/// How the set's draft is getting on; 404 if none was started since the
/// server did.
async fn draft_status(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<crate::drafts::Status> {
    state.drafts.status(device.user_id, id).map(Json).ok_or_else(|| Failure::not_found(format!("set {id} has no draft")))
}

/// Stop the set's draft, if one runs.
async fn stop_draft(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<serde_json::Value> {
    state.drafts.cancel(device.user_id, id);
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// What the server plans into a set it keeps, see `draft::Planning`; none
/// while the library can't be read.
pub(crate) async fn planning(state: &AppState, fills: bool) -> Box<dyn crate::mixes::Planner + Send> {
    let service = state.hub.mix().clone();
    // While the library is read, minutes after a start, an edit is kept at
    // once rather than held until then: what it leaves to plan, it leaves
    // open, as with no library.
    if service.not_ready().is_some() {
        // Asked once, so a read starts if none has: the library comes in
        // for the edits after.
        drop(tokio::time::timeout(std::time::Duration::ZERO, service.mix()).await.ok());
        return Box::new(crate::mixes::NoPlanning);
    }
    let Ok(mix) = service.mix().await else { return Box::new(crate::mixes::NoPlanning) };
    let scale = {
        let mix = mix.clone();
        tokio::task::spawn_blocking(move || service.scale(&mix)).await
    };
    match scale {
        Ok(scale) => Box::new(crate::draft::Planning { mix, scale, fills }),
        Err(_) => Box::new(crate::mixes::NoPlanning),
    }
}

/// Make one edit to a set against the revision the asker last saw: 200 with
/// the set as it now is, or 409 with the set as it is when the asker's is
/// older, for the app to reload; nothing is merged.
async fn edit_set(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
    Json(request): Json<SetEditRequest>,
) -> Result<Response, Failure> {
    // A track put in or taken out leaves its neighbours without ways, which
    // the edit plans again itself, and the plan old apps read has its cuts
    // made ways, when the library is there to plan from.
    let fills = matches!(request.edit, SetEdit::Place { .. } | SetEdit::Remove { .. });
    let planner = planning(&state, fills).await;
    let saved = state
        .hub
        .edit_set(device.user_id, id, request.revision, request.edit, planner)
        .await
        .map_err(|err| match err.downcast_ref::<crate::mixes::SetError>() {
            Some(crate::mixes::SetError::NoSuchSet) => no_set(id),
            Some(crate::mixes::SetError::Refused(why)) => Failure::unprocessable(*why),
            None => Failure::from(err),
        })?;
    Ok(match saved {
        crate::mixes::Saved::Done(doc) => {
            on_set_edited(&state, device.user_id, id);
            Json(doc).into_response()
        }
        crate::mixes::Saved::Stale(doc) => (StatusCode::CONFLICT, Json(doc)).into_response(),
    })
}

/// What waits for an answer in the asker's sets to come, see `gone`.
async fn set_alerts(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Vec<stelly_core::api::SetAlert>> {
    Ok(Json(crate::gone::alerts(&state, device.user_id).await?))
}

async fn answer_gone(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path((set, track)): Path<(i64, i64)>,
    Json(answer): Json<crate::gone::Answer>,
) -> Reply<serde_json::Value> {
    crate::gone::answer(&state, device.user_id, set, track, answer).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize, serde::Serialize)]
struct Notices {
    /// An ntfy topic's address; none, nothing is sent.
    url: Option<String>,
}

/// Where the asker is told of their sets, outside the app.
async fn notices(State(state): State<AppState>, PlayAuth(device): PlayAuth) -> Reply<Notices> {
    let user = device.user_id;
    Ok(Json(Notices { url: state.hub.gone(move |conn| crate::gone::notice_url(conn, user)).await? }))
}

/// Only from an admin device: the server itself then writes to the address.
async fn set_notices(State(state): State<AppState>, _: AdminAuth, PlayAuth(device): PlayAuth, Json(notices): Json<Notices>) -> Reply<serde_json::Value> {
    let url = notices.url.map(|url| url.trim().to_string()).filter(|url| !url.is_empty());
    if url.as_deref().is_some_and(|url| !url.starts_with("http://") && !url.starts_with("https://")) {
        return Err(Failure::unprocessable("an address starts with https://"));
    }
    let user = device.user_id;
    state.hub.gone(move |conn| crate::gone::set_notice_url(conn, user, url.as_deref())).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Copy a set under a new name.
async fn duplicate_set(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<SetDoc> {
    let copy = state.hub.duplicate_set(device.user_id, id).await?;
    copy.map(Json).ok_or_else(|| no_set(id))
}

/// Note that the set was opened, so renders of sets nobody opens go first.
async fn set_opened(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(id): Path<i64>) -> Reply<serde_json::Value> {
    if !state.hub.set_opened(device.user_id, id).await? {
        return Err(no_set(id));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

// ------------------------------------------------------------- DJ exports

/// The programs a saved mix can be exported for, and what each needs next.
async fn export_targets(_: PlayAuth) -> Reply<Vec<ExportTarget>> {
    Ok(Json(crate::export::targets()))
}

/// Export one of the asking user's saved mixes for DJ software, as a job:
/// its tracks fetched, the folder written, then fetched a file at a time
/// from `/api/mix/exports/{job}/files/{n}`. The same export asked for again
/// is the one already going or written.
async fn export_mix(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path(id): Path<i64>,
    Json(request): Json<ExportRequest>,
) -> Reply<ExportJob> {
    let target: stelly_mix::export::Target = request.target.parse().map_err(Failure::unprocessable)?;
    let saved = state
        .hub
        .saved_mix(device.user_id, id)
        .await?
        .ok_or_else(|| Failure::not_found(format!("you have no saved mix {id}")))?;
    let plan = saved.plan.unwrap_or_default();
    let mix = state.hub.mix().mix().await?;
    let fetch = std::sync::Arc::new(state.hub.export_fetch(request.quality)?);
    // Checked as the render checks it, so a plan the tracks' analyses have
    // moved on from is refused in the same words, before anything is fetched.
    let asked = tokio::task::spawn_blocking(move || {
        let render: crate::render::RenderRequest =
            serde_json::from_value(serde_json::to_value(&plan).map_err(anyhow::Error::from)?).map_err(anyhow::Error::from)?;
        // Refused for its ways alone: the export's own render is whole.
        crate::render::Plan::of(&mix, &render, &HashMap::new()).map_err(|err| Failure::unprocessable(format!("{err:#}")))?;
        let tracks = render.tracks.iter().filter_map(|&track| mix.track(track).cloned()).collect();
        Ok::<_, Failure>(crate::export::Asked {
            user_id: device.user_id,
            mix: id,
            name: saved.name,
            target,
            quality: request.quality,
            ids: render.tracks,
            tracks,
            ways: render.ways,
        })
    })
    .await
    .map_err(anyhow::Error::from)??;
    let started = state.hub.exports().start(asked, fetch).map_err(|err| Failure::unprocessable(format!("{err:#}")))?;
    Ok(Json(started))
}

/// How an export is getting on, and its files once it is written.
async fn export_status(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(job): Path<String>) -> Reply<ExportJob> {
    state
        .hub
        .exports()
        .status(device.user_id, &job)
        .map(Json)
        .ok_or_else(|| Failure::not_found(format!("no export {job}; ask for it again")))
}

/// Done with an export, fetched or not wanted: its folder goes.
async fn export_forget(State(state): State<AppState>, PlayAuth(device): PlayAuth, Path(job): Path<String>) -> Reply<serde_json::Value> {
    if !state.hub.exports().forget(device.user_id, &job) {
        return Err(Failure::not_found(format!("no export {job}")));
    }
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// One file of a written export, read from the disk as it is sent.
async fn export_file(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    Path((job, n)): Path<(String, usize)>,
) -> Result<Response, Failure> {
    use tokio::io::AsyncReadExt;
    let path = state
        .hub
        .exports()
        .file(device.user_id, &job, n)
        .ok_or_else(|| Failure::not_found(format!("export {job} has no file {n}")))?;
    let file = tokio::fs::File::open(&path).await.map_err(|_| Failure::not_found(format!("export {job}'s file {n} is gone")))?;
    let length = file.metadata().await.map_err(anyhow::Error::from)?.len();
    let body = futures_util::stream::unfold(file, |mut file| async move {
        let mut piece = vec![0; 256 * 1024];
        match file.read(&mut piece).await {
            Ok(0) => None,
            Ok(read) => {
                piece.truncate(read);
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(piece)), file))
            }
            Err(err) => Some((Err(err), file)),
        }
    });
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, length)
        .body(axum::body::Body::from_stream(body))
        .map_err(anyhow::Error::from)?)
}

/// How far a render has got, and its cues.
async fn mix_render_status(
    State(state): State<AppState>,
    _: PlayAuth,
    Path(key): Path<String>,
    Query(query): Query<RenderQuery>,
) -> Reply<stelly_core::api::MixRender> {
    let render = state.hub.render().clone();
    let found = tokio::task::spawn_blocking(move || {
        if query.whole {
            render.go_to_the_end(&key);
        }
        render.status(&key, query.at).ok_or(key)
    })
        .await
        .map_err(anyhow::Error::from)?;
    found.map(Json).map_err(|key| Failure::not_found(format!("no render {key}; ask for the mix again")))
}

/// The stream itself, by byte range. No bearer token: an `<audio>` element
/// sends none, so the path carries the render's own secret, which only a
/// device that asked for the render was given, as a provider's signed URL
/// carries its signature.
async fn mix_render_stream(State(state): State<AppState>, Path((key, secret)): Path<(String, String)>, Query(query): Query<RenderQuery>, headers: HeaderMap) -> Response {
    let render = state.hub.render().clone();
    let opened = tokio::task::spawn_blocking(move || render.open(&key, &secret)).await.ok().flatten();
    let Some(opened) = opened else {
        return Failure::not_found("no such stream; ask for the mix again").into_response();
    };
    crate::render::respond(opened, headers.get(header::RANGE).and_then(|v| v.to_str().ok()), query.at).await
}

async fn mix_job(State(state): State<AppState>, _: AdminAuth) -> Reply<stelly_mix::api::JobStatus> {
    Ok(Json(state.hub.mix().status()))
}

async fn mix_analyse(
    State(state): State<AppState>,
    _: AdminAuth,
    Json(selection): Json<stelly_mix::api::Selection>,
) -> Reply<stelly_mix::api::JobStatus> {
    state.hub.mix().start(selection)?;
    Ok(Json(state.hub.mix().status()))
}

async fn mix_stop(State(state): State<AppState>, _: AdminAuth) -> Reply<stelly_mix::api::JobStatus> {
    state.hub.mix().stop();
    Ok(Json(state.hub.mix().status()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sets_vibe_is_asked_of_its_rows_or_of_the_tracks_named() {
        use stelly_core::sets::SetTrack;
        let doc = SetDoc { tracks: [3, 4].map(|id| SetTrack { id, ..SetTrack::default() }).to_vec(), ..SetDoc::default() };
        assert_eq!(vibe_tracks(None, &doc), Ok(vec![3, 4]));
        assert_eq!(vibe_tracks(Some(""), &doc), Ok(vec![3, 4]));
        assert_eq!(vibe_tracks(Some("7, 8,9"), &doc), Ok(vec![7, 8, 9]));
        assert_eq!(vibe_tracks(Some("7,x"), &doc), Err("tracks are ids, comma-separated"));
        let many = (0..=200).map(|id| id.to_string()).collect::<Vec<_>>().join(",");
        assert_eq!(vibe_tracks(Some(&many), &doc), Err("at most 200 tracks at once"));
    }

    /// Over HTTP: a list played longer than axum takes by itself.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_long_queue_is_taken_whole() {
        use std::sync::Arc;
        use stelly_core::session::Op;
        let root = std::env::temp_dir().join(format!("stelly-routes-queue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::pipeline::Paths { model_dir: root.join("no-models"), ..crate::pipeline::Paths::under(&root) };
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let auth = crate::auth::AuthStore::new(&paths.db_path).unwrap();
        let user = auth.user_for_pairing(None).unwrap();
        let grant = auth.issue("phone", Scope::Play, &user).unwrap();
        let (listens, _heard) = tokio::sync::mpsc::unbounded_channel();
        let state = AppState {
            hub: Arc::new(crate::hub::Hub::new(paths)),
            auth: Arc::new(auth),
            playback: Arc::new(crate::playback::Sessions::recording(listens)),
            drafts: Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/session", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router(state)).await });

        let tracks: Vec<RemoteTrack> = (1..=5000).map(|id| RemoteTrack { id, performers: Some("x".repeat(500)), ..Default::default() }).collect();
        let command = Command { queue_version: 0, op: Op::Load { tracks, index: 0, group: None, what: None, on: false }, stamp: None };
        assert!(serde_json::to_vec(&command).unwrap().len() > 2 * 1024 * 1024);
        let client = reqwest::Client::new();
        let sent = client.post(&url).bearer_auth(&grant.token).json(&command).send().await.unwrap();
        assert_eq!(sent.status(), reqwest::StatusCode::OK);
        let held: Session = client.get(&url).bearer_auth(&grant.token).send().await.unwrap().json().await.unwrap();
        assert_eq!(held.queue.len(), 5000);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Over HTTP, on a server with a set but no text tower: a set with no
    /// vibe that counts is told nothing, one with a vibe is told the server
    /// can't hear it, and too many tracks at once are refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sets_vibe_over_http() {
        use std::sync::Arc;
        use stelly_core::sets::{SetEdit, Vibe};
        let root = std::env::temp_dir().join(format!("stelly-routes-vibe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::pipeline::Paths { model_dir: root.join("no-models"), ..crate::pipeline::Paths::under(&root) };
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let auth = crate::auth::AuthStore::new(&paths.db_path).unwrap();
        let user = auth.user_for_pairing(None).unwrap();
        let grant = auth.issue("phone", stelly_core::api::Scope::Play, &user).unwrap();
        let hub = Arc::new(crate::hub::Hub::new(paths));
        assert!(!hub.can_steer(), "no text tower in a scratch model directory");
        let shape = stelly_core::sets::Shape::Steady;
        let doc = hub.new_set(user.id, stelly_core::api::NewSet { name: "Friday".into(), slot: None, shape }).await.unwrap();
        let (listens, _heard) = tokio::sync::mpsc::unbounded_channel();
        let state = AppState { hub: hub.clone(), auth: Arc::new(auth), playback: Arc::new(crate::playback::Sessions::recording(listens)), drafts: Arc::default() };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(state)).await });

        let client = reqwest::Client::new();
        let ask = |query: &str| {
            let request = client.get(format!("http://{address}/api/sets/{}/vibe{query}", doc.id)).bearer_auth(&grant.token);
            async move { request.send().await.unwrap() }
        };
        let vibe = |response: reqwest::Response| async move {
            assert_eq!(response.status(), reqwest::StatusCode::OK);
            response.json::<SetVibe>().await.unwrap()
        };
        assert_eq!(vibe(ask("").await).await, SetVibe::default(), "no vibe: nothing to say");

        let edit = SetEdit::Vibe { vibe: Some(Vibe { words: vec!["deep".into()], strength: 0.5 }) };
        let saved = hub.edit_set(user.id, doc.id, doc.revision, edit, Box::new(crate::mixes::NoPlanning)).await.unwrap();
        let crate::mixes::Saved::Done(vibed) = saved else { panic!("not saved") };
        let said = vibe(ask("?tracks=1,2").await).await;
        assert_eq!((said.closeness.len(), said.said.as_deref()), (0, Some(VIBE_UNAVAILABLE)), "no text tower");

        let only_mine = SetEdit::CrateOnly { on: true };
        hub.edit_set(user.id, doc.id, vibed.revision, only_mine, Box::new(crate::mixes::NoPlanning)).await.unwrap();
        assert_eq!(vibe(ask("").await).await, SetVibe::default(), "a vibe on My tracks only does not count");

        let many = (0..=200).map(|id| id.to_string()).collect::<Vec<_>>().join(",");
        assert_eq!(ask(&format!("?tracks={many}")).await.status(), reqwest::StatusCode::BAD_REQUEST);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `/api/sets/{id}/renders`: 404 for no set and for another user's, a
    /// set the keeper has not seen says its runs with no key, and one with
    /// no tracks has no runs.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sets_renders_over_http() {
        use std::sync::Arc;
        use stelly_core::sets::{SetEdit, SetTrack};
        let root = std::env::temp_dir().join(format!("stelly-routes-renders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::pipeline::Paths { model_dir: root.join("no-models"), ..crate::pipeline::Paths::under(&root) };
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let auth = crate::auth::AuthStore::new(&paths.db_path).unwrap();
        let user = auth.user_for_pairing(None).unwrap();
        let other = auth.add_user("guest").unwrap();
        let grant = auth.issue("phone", stelly_core::api::Scope::Play, &user).unwrap();
        let hub = Arc::new(crate::hub::Hub::new(paths));
        let shape = stelly_core::sets::Shape::Steady;
        let empty = hub.new_set(user.id, stelly_core::api::NewSet { name: "Empty".into(), slot: None, shape }).await.unwrap();
        let mut full = hub.new_set(user.id, stelly_core::api::NewSet { name: "Friday".into(), slot: None, shape }).await.unwrap();
        let theirs = hub.new_set(other.id, stelly_core::api::NewSet { name: "Theirs".into(), slot: None, shape }).await.unwrap();
        let mut with_tracks = full.clone();
        with_tracks.tracks = [20, 21].iter().map(|&id| SetTrack { id, mine: true, open: false, asked_at: None }).collect();
        with_tracks.lengths = vec![Some(240.0); 2];
        let edit = SetEdit::Replace { doc: Box::new(with_tracks), whole: true };
        let saved = hub.edit_set(user.id, full.id, full.revision, edit, Box::new(crate::mixes::NoPlanning)).await.unwrap();
        let crate::mixes::Saved::Done(done) = saved else { panic!("not saved") };
        full = done;
        let (listens, _heard) = tokio::sync::mpsc::unbounded_channel();
        let state = AppState { hub: hub.clone(), auth: Arc::new(auth), playback: Arc::new(crate::playback::Sessions::recording(listens)), drafts: Arc::default() };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, router(state)).await });

        let client = reqwest::Client::new();
        let ask = |id: i64| {
            let request = client.get(format!("http://{address}/api/sets/{id}/renders")).bearer_auth(&grant.token);
            async move { request.send().await.unwrap() }
        };
        assert_eq!(ask(999_999).await.status(), reqwest::StatusCode::NOT_FOUND, "no such set");
        assert_eq!(ask(theirs.id).await.status(), reqwest::StatusCode::NOT_FOUND, "another user's set");

        let response = ask(full.id).await;
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["revision"], full.revision);
        let runs = body["runs"].as_array().unwrap();
        assert!(!runs.is_empty(), "a set with tracks has runs");
        assert_eq!(runs.iter().map(|run| run["tracks"].clone()).collect::<Vec<_>>(), vec![serde_json::json!([20]), serde_json::json!([21])], "no way between them: a run each");
        assert_eq!(runs[0]["from"], 0.0);
        assert!(runs.iter().all(|run| run.get("key").is_none() && run.get("render").is_none()), "the keeper has not seen it");

        let nothing = ask(empty.id).await.json::<SetRenders>().await.unwrap();
        assert_eq!((nothing.revision, nothing.runs.len()), (empty.revision, 0));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn with(name: header::HeaderName, value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(name, value.parse().unwrap());
        headers
    }

    #[tokio::test]
    async fn no_way_there_is_told_apart_from_other_refusals() {
        use crate::bridges::Refused;
        let body = |failure: Failure| async move {
            let response = failure.into_response();
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            serde_json::from_slice::<stelly_core::api::ApiError>(&bytes).unwrap()
        };
        let no_way = body(refusal(Refused::NoWay)).await;
        assert_eq!((no_way.message.as_str(), no_way.code.as_deref()), ("no way there from here", Some(stelly_core::api::NO_WAY)));
        assert_eq!(body(refusal(Refused::Nowhere)).await.code, None);
    }

    #[test]
    fn zstd_only_when_accepted() {
        assert!(accepts_zstd(&with(header::ACCEPT_ENCODING, "gzip, zstd")));
        assert!(accepts_zstd(&with(header::ACCEPT_ENCODING, "ZSTD;q=0.5")));
        assert!(!accepts_zstd(&with(header::ACCEPT_ENCODING, "zstd;q=0, gzip")));
        assert!(!accepts_zstd(&with(header::ACCEPT_ENCODING, "gzip, br")));
        assert!(!accepts_zstd(&HeaderMap::new()));
    }

    /// A favourites radio is built from the asker's likes, so the route has
    /// to read them, as it does for the other modes that are about them.
    #[test]
    fn a_favourites_radio_reads_whose_likes_they_are() {
        assert!(wants_history(&Recipe::Favourites { seed: None, skip: 0 }));
        assert!(wants_history(&Recipe::Favourites { seed: Some(1), skip: 2 }));
        assert!(wants_history(&Recipe::Radio { seed: 1 }));
        assert!(wants_history(&Recipe::Artist { artist: 1, name: String::new(), seed: None, skip: 0 }));
        assert!(!wants_history(&Recipe::Neighbours { seed: 1 }));
    }

    #[test]
    fn an_edit_with_its_undo_is_checked_as_the_edit() {
        use stelly_core::session::{Op, Undo};
        let mixing = Op::Mixing { runs: vec![], cuts: vec![], why: vec![], unfit: vec![] };
        let undo = Undo { label: "mixed".into(), ops: vec![], expect: vec![], marks: Default::default() };
        let edit = Op::Edit { edit: Box::new(mixing.clone()), undo };
        assert_eq!(sent(&edit), &mixing);
        assert_eq!(sent(&Op::Play), &Op::Play);
    }

    #[test]
    fn held_by_tag() {
        let tag = stelly_core::api::space_tag("2026-10-20/00ff", "points");
        assert!(holds(&with(header::IF_NONE_MATCH, &tag), &tag));
        assert!(holds(&with(header::IF_NONE_MATCH, &format!("\"other\", W/{tag}")), &tag));
        assert!(holds(&with(header::IF_NONE_MATCH, "*"), &tag));
        let meta = stelly_core::api::space_tag("2026-10-20/00ff", "meta");
        assert!(!holds(&with(header::IF_NONE_MATCH, &meta), &tag));
        assert!(!holds(&HeaderMap::new(), &tag));
    }
}
