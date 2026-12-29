//! The same surface, over HTTP to a server.
//!
//! Browsing, playback URLs, the block list, the pipeline and the space all
//! live on the server. The space is queried, not synced: a phone has nothing
//! to download before it can generate. Audio does not proxy.

use crate::api::{
    ApiError, BlockedArtist, Corpus, CrawlStatus, Device, ExportJob, ExportRequest, ExportTarget, GenerateRequest, MixBridge, MixBrief, MixFillRequest, MixFitsRequest, MixOnward, MixOnwardRequest, MixPlan, MixQueue, MixRender,
    MixSelect, MixSetRequest, MixSpot, MixState, MixWay, Mine, NewSet, PairingGrant, PipelineStatus, SaveMix, SavedMix, Scope, SetSummary, SpaceIndex,
    SpaceInfo, SpaceSearch, SpaceSort, Stage, Step, Target, TrackMeta, TracksRequest, User, Word,
};
use crate::session::{Command, Session, Update};
use stelly_core::sets::SetDoc;
use crate::catalogue::{Quality, RemoteAlbum, RemoteArtist, RemotePlaylist, RemoteTrack, SearchResults};
use crate::logbuffer::LogBuffer;
use anyhow::{Context, Result};
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::{Arc, Mutex};

/// The token was refused: not a passing failure, the pairing itself is gone.
#[derive(Debug)]
pub struct Unauthorised(String);

impl std::fmt::Display for Unauthorised {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unauthorised {}

/// The server has no such route: it is older than what was asked of it.
pub fn is_no_route(err: &anyhow::Error) -> bool {
    err.downcast_ref::<NoRoute>().is_some()
}

pub fn is_unauthorised(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Unauthorised>().is_some()
}

/// The server read who asks and what for, and will not have it: too much at
/// once, or not theirs to do. The same again gets the same answer.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

pub fn is_refused(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Refused>().is_some()
}

/// A 422: the request was understood and asked for something that cannot be
/// done, or axum could not read it. Reads as any other refusal, and is kept
/// apart, with the handler's code for it if it gave one, so that a caller
/// can tell which it is.
#[derive(Debug)]
struct Unprocessable {
    message: String,
    code: Option<String>,
}

impl std::fmt::Display for Unprocessable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Whether `err` is the fill route's own answer that there is no way there
/// from here, by its code: not any 422, axum's own refusal of a body it
/// cannot read included.
fn no_way(err: &anyhow::Error) -> bool {
    err.downcast_ref::<Unprocessable>().is_some_and(|refused| refused.code.as_deref() == Some(crate::api::NO_WAY))
}

impl std::error::Error for Unprocessable {}

/// What `mix_fill` came back with.
#[derive(Debug, PartialEq)]
pub enum Fill {
    Plan(MixPlan),
    /// The server found no run from one track to the other within the tempo
    /// stretch allowed.
    NoWay,
    /// Either end has no mix analysis.
    Unknown,
}

/// A handler's own 404: the route is there, what it was asked about is not.
/// It reads as any other refusal, and is kept apart so that a caller can
/// tell it from one.
#[derive(Debug)]
struct NotFound(String);

impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFound {}

#[cfg(test)]
pub fn not_found(words: String) -> anyhow::Error {
    NotFound(words).into()
}

/// Whether what the server was asked about is not there, or no longer.
pub fn is_not_found(err: &anyhow::Error) -> bool {
    err.downcast_ref::<NotFound>().is_some()
}

/// An empty 404: no route at all, a server older than this app. Kept apart
/// from `NotFound` (a handler's own 404, with a body) so that a caller can
/// tell an old server from a missing thing.
#[derive(Debug)]
pub(super) struct NoRoute(String);

impl std::fmt::Display for NoRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoRoute {}

/// What stands in front of the server answered that nothing is behind it: as
/// far away as one that does not answer.
#[derive(Debug)]
struct NoServer(String);

impl std::fmt::Display for NoServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoServer {}

/// How the server took a session command.
pub enum Sent {
    Applied,
    /// Refused for naming rows of a queue that has changed since, which is a
    /// reason to catch up rather than an error to show.
    Stale,
    /// The server is older than the op.
    Unknown,
}

/// Who is following the pipeline log, and the task doing it.
#[derive(Default)]
struct Following {
    views: usize,
    task: Option<tokio::task::AbortHandle>,
}

pub struct Remote {
    pub(super) http: reqwest::Client,
    /// No trailing slash.
    base: String,
    pub(super) token: String,
    log: Arc<LogBuffer>,
    /// The SSE task and how many views show the log. Open only while one
    /// does: every client holding a socket for its whole life adds up.
    following: Mutex<Following>,
}

impl Remote {
    pub fn new(base: impl Into<String>, token: impl Into<String>) -> Self {
        let base = base.into();
        Self {
            http: http_client(),
            base: base.trim_end_matches('/').to_string(),
            token: token.into(),
            log: Arc::new(LogBuffer::default()),
            following: Mutex::new(Following::default()),
        }
    }

    /// Names this pairing without saying anything about the token, for
    /// keeping what one pairing cached apart from another's. Only has to be
    /// stable for as long as the cache is, a toolchain changing it costs one
    /// cold start.
    pub fn cache_key(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (&self.base, &self.token).hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    /// The server's address, as paired.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The token this device was paired with, for keeping it across a move
    /// to another address.
    pub fn token(&self) -> &str {
        &self.token
    }

    pub(super) fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// Turn a non-2xx into the message the server would have logged.
    /// Deliberately not sanitised, a family's server on a private network.
    pub(super) async fn check(response: reqwest::Response) -> Result<reqwest::Response> {
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let said = serde_json::from_str::<ApiError>(&body);
        // The server's own words come in its own shape.
        let ours = said.is_ok();
        let (message, code) = said.map(|e| (e.message, e.code)).unwrap_or((body, None));
        // For a screen, without the number; what is not its own has only that.
        let told = if ours { message.clone() } else { format!("server returned {status}: {message}") };

        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(Unauthorised(format!(
                "the server rejected this device's token ({status}): {message}"
            ))
            .into());
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            return Err(Refused(format!("this device is not paired for that ({status}): {message}")).into());
        }
        if status == reqwest::StatusCode::PAYLOAD_TOO_LARGE {
            return Err(Refused("That is too much for the server at once: try a shorter list".into()).into());
        }
        if status == reqwest::StatusCode::BAD_REQUEST {
            return Err(Refused(told).into());
        }
        // A handler's own "not found" carries an `ApiError` body; an empty
        // 404 is axum finding no route at all, a server built before the
        // endpoint this client is asking for existed. Worth saying so, since
        // the client and the server are deployed separately and drift.
        if status == reqwest::StatusCode::NOT_FOUND && message.trim().is_empty() {
            return Err(NoRoute(
                "the server does not have this feature yet (404), it is older than this \
                 app; update it to use this"
                    .into(),
            )
            .into());
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(NotFound(told).into());
        }
        if status == reqwest::StatusCode::UNPROCESSABLE_ENTITY {
            // Not its own words: a request it can't read, from a newer app.
            let message = if ours { told } else { "The server does not know how to do that: it may be older than this app. Update it to use this.".into() };
            return Err(Unprocessable { message, code }.into());
        }
        let gone = [reqwest::StatusCode::BAD_GATEWAY, reqwest::StatusCode::SERVICE_UNAVAILABLE, reqwest::StatusCode::GATEWAY_TIMEOUT];
        if gone.contains(&status) && !ours {
            return Err(NoServer(told).into());
        }
        anyhow::bail!(told)
    }

    pub(super) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.get_within(path, REQUEST_TIMEOUT).await
    }

    async fn get_within<T: DeserializeOwned>(&self, path: &str, timeout: std::time::Duration) -> Result<T> {
        let body = self
            .exchange("GET", path, self.http.get(self.url(path)).timeout(timeout))
            .await?;
        Ok(serde_json::from_slice(body.as_ref())?)
    }

    pub(super) async fn post<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        self.post_within(path, body, REQUEST_TIMEOUT).await
    }

    async fn post_within<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
        timeout: std::time::Duration,
    ) -> Result<T> {
        let body = self
            .exchange("POST", path, self.http.post(self.url(path)).json(body).timeout(timeout))
            .await?;
        Ok(serde_json::from_slice(body.as_ref())?)
    }

    /// Send a request and read all of the answer, or say what the server
    /// refused it with. Everything but the session command and the two
    /// streams comes through here, which is where `timings` sees it.
    pub(super) async fn exchange(
        &self,
        method: &str,
        path: &str,
        request: reqwest::RequestBuilder,
    ) -> Result<impl AsRef<[u8]>> {
        self.exchange_unless(method, path, request, None)
            .await?
            .context("the server answered 304 to a request naming no copy")
    }

    /// `exchange`, sending `held` as `If-None-Match`: `None` when the server
    /// answers that the copy it names is still current, and sends no body.
    async fn exchange_unless(
        &self,
        method: &str,
        path: &str,
        mut request: reqwest::RequestBuilder,
        held: Option<String>,
    ) -> Result<Option<impl AsRef<[u8]> + use<>>> {
        if let Some(tag) = held {
            request = request.header(reqwest::header::IF_NONE_MATCH, tag);
        }
        let started = crate::timings::clock();
        let sent = request.bearer_auth(&self.token).send().await;
        let status = sent.as_ref().ok().map(|response| response.status().as_u16());
        let body = async {
            let response = sent.with_context(|| format!("{method} {}", self.url(path)))?;
            if response.status() == reqwest::StatusCode::NOT_MODIFIED {
                return Ok(None);
            }
            anyhow::Ok(Some(Self::check(response).await?.bytes().await?))
        }
        .await;
        let bytes = body.as_ref().ok().and_then(Option::as_ref).map_or(0, |body| body.len());
        crate::timings::http(method, path, status, started, bytes);
        body
    }

    // -------------------------------------------------------------- browsing

    /// `only` names the one provider to ask; none is all of them.
    pub async fn search(&self, query: &str, limit: usize, only: Option<&str>) -> Result<SearchResults> {
        let only = only.map(|name| format!("&providers={}", urlencode(name))).unwrap_or_default();
        self.get(&format!("/api/search?q={}&limit={limit}{only}", urlencode(query))).await
    }

    /// Each provider, most preferred first.
    pub async fn providers(&self) -> Result<Vec<crate::catalogue::Capabilities>> {
        self.get("/api/providers").await
    }

    /// All that this person likes, by id.
    pub async fn favourite_ids(&self) -> Result<crate::api::LikedIds> {
        self.get("/api/favourites/ids").await
    }

    pub async fn favourite_tracks(&self, cap: usize) -> Result<Vec<RemoteTrack>> {
        self.get(&format!("/api/favourites/tracks?cap={cap}")).await
    }

    pub async fn favourite_albums(&self, cap: usize) -> Result<Vec<RemoteAlbum>> {
        self.get(&format!("/api/favourites/albums?cap={cap}")).await
    }

    pub async fn favourite_artists(&self, cap: usize) -> Result<Vec<RemoteArtist>> {
        self.get(&format!("/api/favourites/artists?cap={cap}")).await
    }

    /// What the liked artists put out in the last `days`, newest first. One
    /// Qobuz request per liked artist the server has not asked about in the
    /// last few hours, at two a second, so the first time can take minutes.
    pub async fn recent_releases(&self, days: u32) -> Result<Vec<RemoteAlbum>> {
        self.get_within(&format!("/api/releases?days={days}"), RELEASES_TIMEOUT)
            .await
    }

    pub async fn playlists(&self, cap: usize) -> Result<Vec<RemotePlaylist>> {
        self.get(&format!("/api/playlists?cap={cap}")).await
    }

    pub async fn playlist_tracks(&self, playlist_id: i64, cap: usize) -> Result<Vec<RemoteTrack>> {
        self.get(&format!("/api/playlists/{playlist_id}?cap={cap}"))
            .await
    }

    pub async fn album_tracks(&self, album_id: &str) -> Result<Vec<RemoteTrack>> {
        self.get(&format!("/api/albums/{}", urlencode(album_id)))
            .await
    }

    /// Portrait and biography. A server older than this route answers 404,
    /// which the artist page treats as "nothing more to show".
    pub async fn artist(&self, artist_id: i64) -> Result<RemoteArtist> {
        self.get(&format!("/api/artists/{artist_id}")).await
    }

    pub async fn artist_albums(&self, artist_id: i64, cap: usize) -> Result<Vec<RemoteAlbum>> {
        // Every album that credits them, each marked with how; the artist
        // page sorts them into sections. A server from before the marks sends
        // none, which `RemoteAlbum::credit_on` covers.
        self.get(&format!("/api/artists/{artist_id}/albums?cap={cap}")).await
    }

    pub async fn similar_artists(&self, artist_id: i64, limit: usize) -> Result<Vec<RemoteArtist>> {
        self.get(&format!("/api/artists/{artist_id}/similar?limit={limit}"))
            .await
    }

    // -------------------------------------------------------------- playback

    pub async fn file_url(&self, track_id: i64, quality: Quality) -> Result<String> {
        Ok(self.file(track_id, quality).await?.0)
    }

    /// `file_url`, with from where to where in it the track is played
    /// between two cuts, when the server says it leaves silences out.
    pub async fn file(&self, track_id: i64, quality: Quality) -> Result<(String, Option<(f64, f64)>)> {
        #[derive(serde::Deserialize)]
        struct Url {
            url: String,
            #[serde(default)]
            heard: Option<(f64, f64)>,
        }
        let found: Url = self
            .get(&format!("/api/tracks/{track_id}/url?quality={}", quality.as_str()))
            .await?;
        Ok((found.url, found.heard))
    }

    // --------------------------------------------------------------- session

    /// The session of `whose`.
    pub async fn session(&self, whose: Whose) -> Result<Session> {
        self.get(&whose.path("/api/session")).await
    }

    /// The rooms this device may play in from where it is; none from a
    /// server older than rooms.
    pub async fn rooms(&self) -> Result<Vec<crate::api::RoomNow>> {
        match self.get("/api/rooms").await {
            Err(err) if err.downcast_ref::<NoRoute>().is_some() => Ok(Vec::new()),
            rooms => rooms,
        }
    }

    /// Make a room, or with `id` change it.
    pub async fn keep_room(&self, id: Option<i64>, edit: &crate::api::RoomEdit) -> Result<crate::api::Room> {
        self.post(&id.map_or("/api/rooms".to_string(), |id| format!("/api/rooms/{id}")), edit).await
    }

    pub async fn remove_room(&self, id: i64) -> Result<()> {
        let path = format!("/api/rooms/{id}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// Move one's own music to the room, over what is queued there only if
    /// `over`.
    pub async fn bring_to_room(&self, id: i64, over: bool) -> Result<()> {
        let _: serde_json::Value = self.post(&format!("/api/rooms/{id}/bring"), &serde_json::json!({ "over": over })).await?;
        Ok(())
    }

    /// Move the room's music to one's own queue, on this device.
    pub async fn take_from_room(&self, id: i64) -> Result<()> {
        let _: serde_json::Value = self.post(&format!("/api/rooms/{id}/take"), &serde_json::json!({})).await?;
        Ok(())
    }

    /// What Discover shows now; `playing`, for what is near it, and `offset`,
    /// the minutes this device's clock is ahead of UTC.
    pub async fn discover(&self, playing: Option<i64>, offset: i64) -> Result<crate::api::Discover> {
        let near = playing.map(|track| format!("&playing={track}")).unwrap_or_default();
        self.get(&format!("/api/discover?offset={offset}{near}")).await
    }

    /// What waits for an answer in this person's sets to come.
    pub async fn set_alerts(&self) -> Result<Vec<crate::api::SetAlert>> {
        self.get("/api/sets/alerts").await
    }

    /// What they answer of `track`, gone from `set`: see the server's
    /// `gone::Answer`.
    pub async fn answer_gone(&self, set: i64, track: i64, answer: &serde_json::Value) -> Result<()> {
        let _: serde_json::Value = self.post(&format!("/api/sets/{set}/gone/{track}"), answer).await?;
        Ok(())
    }

    /// Where they are told of their sets outside the app; empty, nowhere.
    pub async fn notices(&self) -> Result<String> {
        let found: serde_json::Value = self.get("/api/notices").await?;
        Ok(found["url"].as_str().unwrap_or_default().to_string())
    }

    pub async fn set_notices(&self, url: &str) -> Result<()> {
        let _: serde_json::Value = self.post("/api/notices", &serde_json::json!({ "url": url })).await?;
        Ok(())
    }

    /// Keep a station made from words.
    pub async fn make_station(&self, phrase: &str) -> Result<()> {
        let _: serde_json::Value = self.post("/api/stations", &serde_json::json!({ "phrase": phrase })).await?;
        Ok(())
    }

    pub async fn drop_station(&self, id: i64) -> Result<()> {
        let path = format!("/api/stations/{id}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// The styles to start from, for someone new.
    pub async fn pick_styles(&self, styles: &[stelly_core::styles::Style]) -> Result<()> {
        let _: serde_json::Value = self.post("/api/discover/styles", &serde_json::json!({ "styles": styles })).await?;
        Ok(())
    }

    /// What this person kept for a set to come.
    pub async fn kept(&self) -> Result<Vec<crate::api::Kept>> {
        self.get("/api/kept").await
    }

    pub async fn keep(&self, one: &crate::api::Kept) -> Result<()> {
        let _: serde_json::Value = self.post("/api/kept", one).await?;
        Ok(())
    }

    pub async fn drop_kept(&self, track: i64) -> Result<()> {
        let path = format!("/api/kept/{track}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// What one says of a track in Dig; `None` takes it back.
    pub async fn dig_answer(&self, track: i64, answer: Option<crate::api::DigAnswer>) -> Result<()> {
        let _: serde_json::Value = self.post("/api/dig/answer", &serde_json::json!({ "track": track, "answer": answer })).await?;
        Ok(())
    }

    /// The tracks that are not for this person.
    pub async fn dig_never(&self) -> Result<Vec<crate::api::TrackMeta>> {
        self.get("/api/dig/never").await
    }

    /// Ask for a track where someone else runs what plays.
    pub async fn request_track(&self, whose: Whose, track: &RemoteTrack) -> Result<crate::api::Requested> {
        self.post(&whose.path("/api/session/request"), &serde_json::json!({ "track": track })).await
    }

    /// Send one change to the session of `whose`.
    ///
    /// Commands go out one at a time, so one that hangs holds up every play
    /// and skip behind it: hence a short timeout, and the caller catching up
    /// once it runs out.
    pub async fn session_command(&self, whose: Whose, command: &Command) -> Result<Sent> {
        let started = crate::timings::clock();
        let send = || {
            self.http
                .post(self.url(&whose.path("/api/session")))
                .bearer_auth(&self.token)
                .json(command)
                .timeout(SESSION_TIMEOUT)
                .send()
        };
        let sent = retry_unsent(send).await;
        let status = sent.as_ref().ok().map(|response| response.status().as_u16());
        crate::timings::http("POST", "/api/session", status, started, 0);
        let response = sent.with_context(|| format!("POST {}", self.url("/api/session")))?;
        match response.status() {
            reqwest::StatusCode::CONFLICT => return Ok(Sent::Stale),
            // Axum's answer to a body it cannot read: an op newer than the
            // server.
            reqwest::StatusCode::UNPROCESSABLE_ENTITY => return Ok(Sent::Unknown),
            _ => {}
        }
        Self::check(response).await?;
        Ok(Sent::Applied)
    }

    /// Follow the shared session for as long as the receiver is kept.
    ///
    /// Reconnects on its own when the stream drops, saying so with `Lost`.
    /// Sends `Unsupported` and stops when the server is older than the
    /// session, and the app then plays on its own as it used to.
    pub fn follow_session(&self, whose: Whose) -> tokio::sync::mpsc::UnboundedReceiver<SessionFeed> {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let http = self.http.clone();
        // Splices of the queue rather than all of it on every change. A
        // server from before them ignores the parameter and sends it whole.
        let mut url = self.url("/api/session/events?splices=true");
        if let Some(asked) = whose.asked() {
            url.push_str(&format!("&{asked}"));
        }
        let token = self.token.clone();

        tokio::spawn(async move {
            // Reopened at once after a connection that worked: a stream
            // drops most often for a server restarting or a phone changing
            // networks, both over in a moment. Then less often while the
            // tries keep failing. Every connection opens with the whole
            // session, so nothing missed meanwhile is lost.
            let mut wait = std::time::Duration::ZERO;
            loop {
                let heard = tokio::select! {
                    _ = sender.closed() => return,
                    // Whatever this connection went out on may be gone
                    // without a word, and the silence would take a while to
                    // say so.
                    _ = NETWORK.notified() => true,
                    finished = read_session(&http, &url, &token, &sender) => match finished {
                        Followed::Unsupported => {
                            let _ = sender.send(SessionFeed::Unsupported);
                            return;
                        }
                        Followed::Refused(why) => {
                            let _ = sender.send(SessionFeed::Refused(why));
                            return;
                        }
                        Followed::Dropped { heard } => heard,
                    },
                };
                if sender.send(SessionFeed::Lost).is_err() {
                    return;
                }
                wait = if heard { std::time::Duration::ZERO } else { backoff(wait) };
                tokio::select! {
                    _ = sender.closed() => return,
                    _ = NETWORK.notified() => {}
                    _ = tokio::time::sleep(wait) => {}
                }
            }
        });

        receiver
    }

    pub async fn favorite_add(&self, kind: &str, id: &str) -> Result<()> {
        let _: serde_json::Value = self
            .post(&format!("/api/favourites/{kind}/{id}"), &serde_json::json!({}))
            .await?;
        Ok(())
    }

    pub async fn favorite_remove(&self, kind: &str, id: &str) -> Result<()> {
        let path = format!("/api/favourites/{kind}/{id}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    pub async fn export_playlist(&self, name: &str, track_ids: &[i64]) -> Result<i64> {
        #[derive(serde::Serialize)]
        struct Body<'a> {
            name: &'a str,
            track_ids: &'a [i64],
        }
        #[derive(serde::Deserialize)]
        struct Created {
            id: i64,
        }
        let created: Created = self
            .post("/api/playlists", &Body { name, track_ids })
            .await?;
        Ok(created.id)
    }

    // ---------------------------------------------------------------- hiding

    pub async fn blocked_artists(&self) -> Result<Vec<BlockedArtist>> {
        self.get("/api/blocked").await
    }

    pub async fn block_artist(&self, artist_id: i64, name: &str) -> Result<()> {
        #[derive(serde::Serialize)]
        struct Body<'a> {
            artist_id: i64,
            name: &'a str,
        }
        let _: serde_json::Value = self.post("/api/blocked", &Body { artist_id, name }).await?;
        Ok(())
    }

    pub async fn unblock_artist(&self, artist_id: i64) -> Result<()> {
        let path = format!("/api/blocked/{artist_id}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    pub async fn corpus(&self) -> Result<Corpus> {
        self.get("/api/corpus").await
    }

    // -------------------------------------------------------------- crawling

    pub async fn crawl_start(&self, max_distance: i64) -> Result<()> {
        #[derive(serde::Serialize)]
        struct Body {
            max_distance: i64,
        }
        let _: serde_json::Value = self
            .post("/api/crawl/start", &Body { max_distance })
            .await?;
        Ok(())
    }

    pub async fn crawl_stop(&self) -> Result<()> {
        let _: serde_json::Value = self.post("/api/crawl/stop", &()).await?;
        Ok(())
    }

    pub async fn crawl_status(&self) -> Result<CrawlStatus> {
        self.get("/api/crawl").await
    }

    // -------------------------------------------------------------- pipeline

    pub async fn pipeline_start(&self, stage: Stage) -> Result<()> {
        #[derive(serde::Serialize)]
        struct Body {
            stage: Stage,
        }
        let _: serde_json::Value = self.post("/api/pipeline/start", &Body { stage }).await?;
        Ok(())
    }

    pub async fn pipeline_start_full(&self) -> Result<()> {
        let _: serde_json::Value = self.post("/api/pipeline/start-full", &()).await?;
        Ok(())
    }

    /// Put one track, album or artist on the map, ahead of the backlog.
    pub async fn pipeline_add(&self, target: &Target) -> Result<()> {
        let _: serde_json::Value = self.post("/api/pipeline/add", target).await?;
        Ok(())
    }

    pub async fn pipeline_stop(&self) -> Result<()> {
        let _: serde_json::Value = self.post("/api/pipeline/stop", &()).await?;
        Ok(())
    }

    /// Asked every few seconds, and what says that the server is gone: not
    /// waited for as long as the rest.
    pub async fn pipeline_status(&self) -> Result<PipelineStatus> {
        self.get_within("/api/pipeline", SESSION_TIMEOUT).await
    }

    /// The locally mirrored log, filled while it is followed.
    pub fn pipeline_log(&self) -> Vec<String> {
        self.log.all()
    }

    /// How many lines have come in, for `pipeline_log_past`.
    pub fn pipeline_log_cursor(&self) -> u64 {
        self.log.cursor()
    }

    /// Returns once a line has come in past `since`.
    pub async fn pipeline_log_past(&self, since: u64) {
        self.log.past(since).await;
    }

    pub async fn pipeline_clear_log(&self) -> Result<()> {
        // Local only. The server's buffer is shared by every device, so one
        // phone clearing its view must not blank the desktop's.
        self.log.clear();
        Ok(())
    }

    /// Follow the server's log while a view shows it. SSE rather than a
    /// poll, so a silent `layout` costs one idle socket. Pair with
    /// `unfollow_pipeline_log`.
    pub fn follow_pipeline_log(&self) {
        let mut following = self.following.lock().unwrap_or_else(|e| e.into_inner());
        following.views += 1;
        if following.task.is_none() {
            following.task = Some(self.stream_log());
        }
    }

    /// The last view showing the log is gone: drop the socket.
    pub fn unfollow_pipeline_log(&self) {
        let mut following = self.following.lock().unwrap_or_else(|e| e.into_inner());
        following.views = following.views.saturating_sub(1);
        if following.views == 0 {
            if let Some(task) = following.task.take() {
                task.abort();
            }
        }
    }

    fn stream_log(&self) -> tokio::task::AbortHandle {
        let http = self.http.clone();
        let url = self.url("/api/pipeline/log");
        let token = self.token.clone();
        let log = self.log.clone();

        let task = tokio::spawn(async move {
            // One reconnecting reader for as long as the log is shown. A
            // dropped connection is ordinary, so it backs off rather than
            // freezing the view on the last line it saw.
            loop {
                let started = crate::timings::clock();
                let sent = http.get(&url).bearer_auth(&token).send().await;
                let status = sent.as_ref().ok().map(|response| response.status().as_u16());
                crate::timings::http("GET", "/api/pipeline/log", status, started, 0);
                match sent {
                    Ok(response) if response.status().is_success() => {
                        let mut stream = response.bytes_stream();
                        let mut buffer = String::new();
                        // Each connection opens with the server's retained
                        // tail, which replaces what is held rather than
                        // following it, or a reopened view shows it twice.
                        let mut replaced = false;

                        while let Some(Ok(chunk)) = stream.next().await {
                            buffer.push_str(&String::from_utf8_lossy(&chunk));

                            // SSE frames are separated by a blank line; each
                            // `data:` field is one log line.
                            while let Some(end) = buffer.find("\n\n") {
                                let frame = buffer[..end].to_string();
                                buffer.drain(..end + 2);
                                for line in frame.lines() {
                                    if let Some(rest) = line.strip_prefix("data:") {
                                        if !replaced {
                                            log.clear();
                                            replaced = true;
                                        }
                                        log.push(rest.trim_start().to_string());
                                    }
                                }
                            }
                        }
                    }
                    Ok(response) => {
                        // Tried again the next time the log is opened.
                        log.push(format!("log stream refused: {}", response.status()));
                        return;
                    }
                    Err(err) => {
                        log.push(format!("log stream lost: {err}"));
                    }
                }

                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        });
        task.abort_handle()
    }

    // ----------------------------------------------------------- the space

    pub async fn space_info(&self) -> Result<SpaceInfo> {
        self.get("/api/space").await
    }

    /// The space's index, or `None` when the one at `held`, a stamp, is
    /// still current. A server from before tags ignores the stamp and sends
    /// it again.
    pub async fn space_index(&self, held: &str) -> Result<Option<SpaceIndex>> {
        let path = "/api/space/index";
        let request = self.http.get(self.url(path)).timeout(REQUEST_TIMEOUT);
        let body = self.exchange_unless("GET", path, request, held_tag(held, "index")).await?;
        body.map(|body| serde_json::from_slice(body.as_ref()).map_err(Into::into)).transpose()
    }

    /// The space's rows for these ids, leaving out any it does not hold.
    pub async fn space_tracks(&self, ids: Vec<i64>) -> Result<Vec<TrackMeta>> {
        self.post("/api/space/tracks", &TracksRequest { ids }).await
    }

    pub async fn space_search(
        &self,
        query: &str,
        sort: SpaceSort,
        descending: bool,
        limit: usize,
    ) -> Result<SpaceSearch> {
        self.space_search_by(query, sort, descending, limit, false).await
    }

    /// `space_search`, by the artists' names too, which an older server leaves
    /// out.
    pub async fn space_search_all(&self, query: &str, limit: usize) -> Result<SpaceSearch> {
        self.space_search_by(query, SpaceSort::Rank, false, limit, true).await
    }

    async fn space_search_by(&self, query: &str, sort: SpaceSort, descending: bool, limit: usize, artists: bool) -> Result<SpaceSearch> {
        let sort = match sort {
            SpaceSort::Rank => "rank",
            SpaceSort::Title => "title",
            SpaceSort::Artist => "artist",
            SpaceSort::Album => "album",
        };
        self.get(&format!(
            "/api/space/search?q={}&sort={sort}&desc={descending}&limit={limit}&artists={artists}",
            urlencode(query)
        ))
        .await
    }

    /// An artist's tracks in the space. An older server answers 404.
    pub async fn space_artist(&self, artist: i64) -> Result<Vec<TrackMeta>> {
        self.get(&format!("/api/space/artist/{artist}")).await
    }

    /// This user's likes and listens among the space's tracks.
    pub async fn space_mine(&self) -> Result<Mine> {
        self.get("/api/space/mine").await
    }

    /// The map's points, `map::payload`'s binary; `None` when the ones at
    /// `held`, a stamp, are still current.
    pub async fn space_points(&self, held: &str) -> Result<Option<Vec<u8>>> {
        self.space_body("/api/space/points", held_tag(held, "points")).await
    }

    /// The map's meta: `map::meta_binary`'s from a server that has it, JSON
    /// from one before, which ignores the parameter. `binary` says which of
    /// the two the copy at `held` is; `None` when it is still current.
    pub async fn space_meta(&self, held: &str, binary: bool) -> Result<Option<Vec<u8>>> {
        let tag = held_tag(held, if binary { "meta-binary" } else { "meta" });
        self.space_body("/api/space/points/meta?format=binary", tag).await
    }

    async fn space_body(&self, path: &str, held: Option<String>) -> Result<Option<Vec<u8>>> {
        let request = self.http.get(self.url(path)).timeout(POINTS_TIMEOUT);
        let body = self.exchange_unless("GET", path, request, held).await?;
        Ok(body.map(|body| body.as_ref().to_vec()))
    }

    /// A track of the space in words, the ones it sounds like most next to
    /// the rest of the space, best first.
    /// This account's "tune the space" weights, empty for the defaults.
    pub async fn tuning(&self) -> Result<std::collections::HashMap<String, f32>> {
        self.get("/api/tuning").await
    }

    /// Keep them for this account, on every device. Empty is a reset.
    pub async fn set_tuning(&self, weights: &std::collections::HashMap<String, f32>) -> Result<()> {
        let path = "/api/tuning";
        let request = self.http.put(self.url(path)).json(weights).timeout(REQUEST_TIMEOUT);
        self.exchange("PUT", path, request).await?;
        Ok(())
    }

    pub async fn describe(&self, track_id: i64) -> Result<Vec<Word>> {
        self.get(&format!("/api/space/describe/{track_id}")).await
    }

    /// The language a track is sung in, from its lyrics.
    pub async fn lyrics(&self, track_id: i64) -> Result<crate::api::Lyrics> {
        self.get(&format!("/api/lyrics/{track_id}")).await
    }

    // ------------------------------------------------------------------ mix

    /// Where a track stands for mixing, and what its analysis found.
    pub async fn mix_state(&self, track_id: i64) -> Result<MixState> {
        self.get(&format!("/api/mix/state/{track_id}")).await
    }

    /// A mix-analysed track's waveform: per column its loudest sample then
    /// its RMS, a byte each. `None` while the server is making it, for a
    /// track analysed before waveforms were kept: ask again in a few seconds.
    pub async fn mix_peaks(&self, track_id: i64) -> Result<Option<Vec<u8>>> {
        let path = format!("/api/mix/peaks/{track_id}");
        let body = self.exchange("GET", &path, self.http.get(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        // A waveform always has a column, so nothing at all is the 202.
        Ok((!body.as_ref().is_empty()).then(|| body.as_ref().to_vec()))
    }

    /// The best `limit` ways from a mix-analysed track into another, best
    /// first, within the server's default reach of tempo. `None` when the
    /// track has no mix analysis.
    pub async fn mix_next(&self, track_id: i64, limit: usize) -> Result<Option<Vec<MixWay>>> {
        match self.get(&format!("/api/mix/next/{track_id}?limit={limit}")).await {
            Ok(ways) => Ok(Some(ways)),
            Err(err) if err.downcast_ref::<NotFound>().is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// The tracks that go between `from` and `to` in a mix, the best `limit`
    /// first, leaving out `except`; or, given `only`, how well each of those
    /// goes there, a track with no mix analysis left out. A side may be
    /// none, for the start or the end of a mix, but not both. With `tempo`,
    /// both ways are weighed at it, the tempo of the run they are in.
    pub async fn mix_between(
        &self,
        from: Option<i64>,
        to: Option<i64>,
        tempo: Option<f64>,
        limit: usize,
        except: &[i64],
        only: Option<&[i64]>,
    ) -> Result<Vec<MixBridge>> {
        let list = |ids: &[i64]| ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let mut path = format!("/api/mix/between?limit={limit}&except={}", list(except));
        if let Some(from) = from {
            path.push_str(&format!("&from={from}"));
        }
        if let Some(to) = to {
            path.push_str(&format!("&to={to}"));
        }
        if let Some(only) = only {
            path.push_str(&format!("&only={}", list(only)));
        }
        if let Some(tempo) = tempo {
            path.push_str(&format!("&tempo={tempo}"));
        }
        self.get(&path).await
    }

    /// Every way from `from` into `to`, best first, at most `count`: judged
    /// against `tempo` (the first track's own when none), leaving `from`
    /// after `after` seconds of it. With `soonest`, the best way out of each
    /// phrase of `from` instead, the one leaving soonest first. `None` when
    /// either has no mix analysis.
    pub async fn mix_ways(&self, from: i64, to: i64, tempo: Option<f64>, after: Option<f64>, soonest: bool, count: usize) -> Result<Option<Vec<MixWay>>> {
        let mut path = format!("/api/mix/ways?from={from}&to={to}&count={count}");
        if soonest {
            path.push_str("&soonest=true");
        }
        if let Some(tempo) = tempo {
            path.push_str(&format!("&tempo={tempo}"));
        }
        if let Some(after) = after {
            path.push_str(&format!("&after={after}"));
        }
        match self.get(&path).await {
            Ok(ways) => Ok(Some(ways)),
            Err(err) if err.downcast_ref::<NotFound>().is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// A run from `from` to `to` through `between` tracks the server
    /// chooses, sounding like `like` if anything, leaving out `avoid`, a
    /// tempo moving at most `stretch` percent. `Unknown` when either end has
    /// no mix analysis, `NoWay` when there is no way there from here (the
    /// fill route's 422 with that code). An ask the server finds badly made
    /// (400), or cannot read at all, is an error with its message.
    pub async fn mix_fill(&self, from: i64, to: i64, between: usize, like: Option<String>, avoid: Vec<i64>, stretch: f64) -> Result<Fill> {
        let request = MixFillRequest { from, to, between, like, avoid, stretch };
        match self.post("/api/mix/fill", &request).await {
            Ok(plan) => Ok(Fill::Plan(plan)),
            Err(err) if err.downcast_ref::<NotFound>().is_some() => Ok(Fill::Unknown),
            Err(err) if no_way(&err) => Ok(Fill::NoWay),
            Err(err) => Err(err),
        }
    }

    /// How `track_id` would go in at each of `spots`, in their order: its way
    /// in from the track before, its way out into the one after and the two
    /// as one score. `None` when it has no mix analysis.
    pub async fn mix_fits(&self, track_id: i64, spots: Vec<MixSpot>) -> Result<Option<Vec<MixBridge>>> {
        let request = MixFitsRequest { track_id, spots, stretch: None };
        match self.post("/api/mix/fits", &request).await {
            Ok(fits) => Ok(Some(fits)),
            Err(err) if err.downcast_ref::<NotFound>().is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// How many tracks each of `tracks` mixes into well, at `tempo` or its
    /// own; `None` for one with no mix analysis.
    pub async fn mix_onward(&self, tracks: Vec<i64>, tempo: Option<f64>) -> Result<Vec<MixOnward>> {
        self.post("/api/mix/onward", &MixOnwardRequest { tracks, tempo }).await
    }

    /// The mix queue: what waits and why, and the selection last asked for.
    pub async fn mix_queue(&self) -> Result<MixQueue> {
        self.get("/api/mix/queue").await
    }

    /// Queue a selection for its mix analysis, written as `server-analyse`
    /// takes it. Wants `admin`.
    pub async fn mix_select(&self, selection: &str) -> Result<()> {
        let _: serde_json::Value = self.post("/api/mix/select", &MixSelect { selection: selection.to_string() }).await?;
        Ok(())
    }

    /// Call the running selection off; what was queued for another reason
    /// stays. Wants `admin`.
    pub async fn mix_stop(&self) -> Result<()> {
        let _: serde_json::Value = self.post("/api/mix/analyse/stop", &()).await?;
        Ok(())
    }

    /// The tempo and key of each of `ids` that has been analysed for mixing.
    pub async fn mix_briefs(&self, ids: Vec<i64>) -> Result<Vec<MixBrief>> {
        self.post("/api/mix/briefs", &TracksRequest { ids }).await
    }

    /// Have the track analysed for mixing now, ahead of everything queued,
    /// and wait for it: a download and a few seconds of analysis, unless the
    /// workers are busy with long tracks.
    pub async fn mix_analyse(&self, track_id: i64) -> Result<()> {
        let path = format!("/api/mix/tracks/{track_id}/analyse");
        let _: serde_json::Value = self.post_within(&path, &(), std::time::Duration::from_secs(11 * 60)).await?;
        Ok(())
    }

    /// A set planned from a track, or a description. A beam search over
    /// every mix-analysed track, which takes seconds rather than the usual
    /// moment.
    pub async fn mix_set(&self, request: &MixSetRequest) -> Result<MixPlan> {
        self.post_within("/api/mix/set", request, std::time::Duration::from_secs(90)).await
    }

    /// Have the server render a planned mix as a stream, or find the render
    /// it already has of it.
    pub async fn mix_render(&self, plan: &MixPlan) -> Result<MixRender> {
        self.post("/api/mix/render", plan).await
    }

    /// `mix_render`, by a listener at second `at` of it, where it is rendered
    /// first. An older server begins at its top.
    pub async fn mix_render_at(&self, plan: &MixPlan, at: Option<f64>) -> Result<MixRender> {
        match at {
            Some(at) => self.post(&format!("/api/mix/render?at={:.1}", at.max(0.0)), plan).await,
            None => self.mix_render(plan).await,
        }
    }

    /// Where the tracks of `plan` lie along its stream, its render not being
    /// started for it. An older server starts it.
    pub async fn mix_render_look(&self, plan: &MixPlan) -> Result<MixRender> {
        self.post("/api/mix/render?look=true", plan).await
    }

    /// How far the render of `key` has got. `at`, the stream's second the
    /// listener is at, keeps the render going ahead of it. `None` when the
    /// server has no such render, having thrown it away: ask for it again.
    pub async fn mix_render_status(&self, key: &str, at: Option<f64>) -> Result<Option<MixRender>> {
        self.render_status(&match at {
            Some(at) => format!("/api/mix/render/{key}?at={:.1}", at.max(0.0)),
            None => format!("/api/mix/render/{key}"),
        })
        .await
    }

    /// `mix_render_status`, the render asked to go on to its end wherever
    /// the listener is, to be kept on this device. An older server renders
    /// on only as the listener does.
    pub async fn mix_render_whole(&self, key: &str) -> Result<Option<MixRender>> {
        self.render_status(&format!("/api/mix/render/{key}?whole=true")).await
    }

    async fn render_status(&self, path: &str) -> Result<Option<MixRender>> {
        match self.get(path).await {
            Ok(render) => Ok(Some(render)),
            Err(err) if err.downcast_ref::<NotFound>().is_some() => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// This account's saved mixes, the newest first, without their plans.
    pub async fn saved_mixes(&self) -> Result<Vec<SavedMix>> {
        self.get("/api/mixes").await
    }

    /// One saved mix with its plan.
    pub async fn saved_mix(&self, id: i64) -> Result<SavedMix> {
        self.get(&format!("/api/mixes/{id}")).await
    }

    /// Keep a mix's plan under a name.
    pub async fn save_mix(&self, mix: &SaveMix) -> Result<SavedMix> {
        self.post("/api/mixes", mix).await
    }

    pub async fn rename_mix(&self, id: i64, name: &str) -> Result<()> {
        let path = format!("/api/mixes/{id}");
        let request = self.http.put(self.url(&path)).json(&serde_json::json!({ "name": name })).timeout(REQUEST_TIMEOUT);
        self.exchange("PUT", &path, request).await?;
        Ok(())
    }

    pub async fn delete_mix(&self, id: i64) -> Result<()> {
        let path = format!("/api/mixes/{id}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// Every set of this account's, old saved mixes among them, the next one
    /// to be played first.
    pub async fn sets(&self) -> Result<Vec<SetSummary>> {
        self.get("/api/sets").await
    }

    /// One set, its whole document.
    pub async fn set(&self, id: i64) -> Result<SetDoc> {
        self.get(&format!("/api/sets/{id}")).await
    }

    /// A new set, drafted from nothing yet: its slot, and its curve from the
    /// shape.
    pub async fn new_set(&self, set: &NewSet) -> Result<SetDoc> {
        self.post("/api/sets", set).await
    }

    /// A copy of a set under a name of its own.
    pub async fn duplicate_set(&self, id: i64) -> Result<SetDoc> {
        self.post(&format!("/api/sets/{id}/duplicate"), &serde_json::json!({})).await
    }

    pub async fn delete_set(&self, id: i64) -> Result<()> {
        let path = format!("/api/sets/{id}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// The programs a saved mix can be exported for.
    pub async fn export_targets(&self) -> Result<Vec<ExportTarget>> {
        self.get("/api/mix/exports/targets").await
    }

    /// Have the server write a saved mix's folder for a DJ program.
    pub async fn export_mix(&self, id: i64, request: &ExportRequest) -> Result<ExportJob> {
        self.post(&format!("/api/mixes/{id}/export"), request).await
    }

    /// How an export is getting on.
    pub async fn export_job(&self, job: &str) -> Result<ExportJob> {
        self.get(&format!("/api/mix/exports/{job}")).await
    }

    /// Done with an export: the server throws its folder away.
    pub async fn forget_export(&self, job: &str) -> Result<()> {
        let path = format!("/api/mix/exports/{job}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }

    /// The audio at `url`, from byte `from` on, handed to `piece` as it
    /// comes with the size of the whole; that size. A render's stream or a
    /// provider's file: the address is all either wants. No overall timeout, it
    /// is hours of music, but none of it for `AUDIO_TIMEOUT` is an error.
    pub async fn download(&self, url: &str, from: u64, mut piece: impl FnMut(&[u8], u64) -> Result<()>) -> Result<u64> {
        let mut request = self.http.get(url);
        if from > 0 {
            request = request.header("Range", format!("bytes={from}-"));
        }
        // Not said where: the address carries its own secret.
        let late = "nothing more of the audio comes";
        let response = tokio::time::timeout(AUDIO_TIMEOUT, request.send()).await.context(late)?.map_err(|err| err.without_url()).context("fetching the audio")?;
        // Nothing past where it is: it was whole already.
        if response.status().as_u16() == 416 {
            return Ok(from);
        }
        anyhow::ensure!(response.status().is_success(), "the audio is not there: {}", response.status());
        anyhow::ensure!(from == 0 || response.status().as_u16() == 206, "the audio can't be gone on with");
        let total = from + response.content_length().context("the audio's size is not known")?;
        let mut body = response.bytes_stream();
        while let Some(bytes) = tokio::time::timeout(AUDIO_TIMEOUT, body.next()).await.context(late)? {
            piece(&bytes.map_err(|err| err.without_url()).context("fetching the audio")?, total)?;
        }
        Ok(total)
    }

    /// Whether there is audio at `url` now: its first bytes come.
    pub async fn audio_comes(&self, url: &str) -> Result<()> {
        let asked = self.http.get(url).header("Range", "bytes=0-1023").send().await;
        let response = asked.and_then(|response| response.error_for_status()).map_err(|err| err.without_url()).context("asking for the audio")?;
        let first = response.bytes_stream().next().await.context("no audio comes")?;
        first.map(|_| ()).map_err(|err| err.without_url()).context("asking for the audio")
    }

    /// File `n` of a written export, handed to `piece` as it comes: a track
    /// is tens of megabytes, never held whole. No overall timeout, which a
    /// slow connection would run out of on a big file.
    pub async fn export_file(&self, job: &str, n: usize, mut piece: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let path = format!("/api/mix/exports/{job}/files/{n}");
        let sent = self.http.get(self.url(&path)).bearer_auth(&self.token).send().await;
        let response = Self::check(sent.with_context(|| format!("GET {}", self.url(&path)))?).await?;
        let mut body = response.bytes_stream();
        while let Some(bytes) = body.next().await {
            piece(&bytes.context("reading the file")?)?;
        }
        Ok(())
    }

    pub async fn generate(&self, request: &GenerateRequest) -> Result<Vec<Step>> {
        // Shorter than the rest: a button says "working…" for as long as
        // this takes, and a walk the server can do at all is done in seconds.
        self.post_within("/api/space/generate", request, std::time::Duration::from_secs(30))
            .await
    }

    // ------------------------------------------------------------ devices

    pub async fn devices(&self) -> Result<Vec<Device>> {
        self.get("/api/devices").await
    }

    /// For `user`, by name, or for this device's own user.
    pub async fn pair_device(&self, name: &str, scope: Scope, user: Option<&str>) -> Result<PairingGrant> {
        #[derive(serde::Serialize)]
        struct Body<'a> {
            name: &'a str,
            scope: Scope,
            #[serde(skip_serializing_if = "Option::is_none")]
            user: Option<&'a str>,
        }
        self.post("/api/devices", &Body { name, scope, user }).await
    }

    /// This device, whose it is and what it may do.
    pub async fn capabilities(&self) -> Result<crate::catalogue::Capabilities> {
        self.get("/api/capabilities").await
    }

    pub async fn me(&self) -> Result<Device> {
        self.get("/api/me").await
    }

    pub async fn users(&self) -> Result<Vec<User>> {
        self.get("/api/users").await
    }

    pub async fn add_user(&self, name: &str) -> Result<User> {
        self.post("/api/users", &serde_json::json!({ "name": name })).await
    }

    pub async fn revoke_device(&self, device_id: i64) -> Result<()> {
        let path = format!("/api/devices/{device_id}");
        self.exchange("DELETE", &path, self.http.delete(self.url(&path)).timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    }
}

/// What the session stream says, as `follow_session` passes it on.
#[allow(clippy::large_enum_variant)] // One at a time, handed on at once.
pub enum SessionFeed {
    Update(Update),
    /// The stream dropped and is being reopened. The app keeps its copy.
    Lost,
    /// The server has no session to follow.
    Unsupported,
    /// The room is not this device's to follow, or no longer: why.
    Refused(String),
}

/// Whose session is followed and changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Whose {
    /// The person's, or the room's this device is a speaker of.
    #[default]
    Ours,
    Room(i64),
    /// This device's alone, beside the person's: only of a server that says
    /// `Update::nights`, as an older one would take it for theirs.
    Alone,
}

impl Whose {
    fn asked(self) -> Option<String> {
        match self {
            Whose::Ours => None,
            Whose::Room(id) => Some(format!("room={id}")),
            Whose::Alone => Some("alone=true".into()),
        }
    }

    fn path(self, path: &str) -> String {
        self.asked().map_or(path.to_string(), |asked| format!("{path}?{asked}"))
    }
}

/// The code the server refuses a room with.
const NO_ROOM: &str = "no-room";

enum Followed {
    /// The room was refused, for good: why.
    Refused(String),
    /// Whether the server was heard from first: a connection that worked
    /// and then dropped, rather than one that never opened.
    Dropped { heard: bool },
    Unsupported,
}

/// The server sends a keep-alive every 15s, so this long without a byte means
/// the connection died without saying so, as a phone's does when it changes
/// networks. One keep-alive missed and a margin, not two.
const SILENCE: std::time::Duration = std::time::Duration::from_secs(20);

/// The longest wait between tries at reopening the session stream. A try
/// costs a refused connection, and the server is back on average half this
/// long before it is noticed.
const RECONNECT_CAP: std::time::Duration = std::time::Duration::from_secs(2);

/// The wait before the next try at reopening the session stream, after one
/// that failed following `last`: half a second, then doubling up to the cap.
fn backoff(last: std::time::Duration) -> std::time::Duration {
    if last.is_zero() {
        std::time::Duration::from_millis(500)
    } else {
        (last * 2).min(RECONNECT_CAP)
    }
}

/// Rung when the device moves to another network.
static NETWORK: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// The device is on another network now: reopen the session stream at once
/// rather than wait for its silence. Android says so, see
/// `ui::now_playing::watch_network`; elsewhere a desktop's address rarely
/// moves under it.
pub fn network_changed() {
    NETWORK.notify_waiters();
}

/// Read one connection's worth of the session stream.
async fn read_session(
    http: &reqwest::Client,
    url: &str,
    token: &str,
    sender: &tokio::sync::mpsc::UnboundedSender<SessionFeed>,
) -> Followed {
    let started = crate::timings::clock();
    // It answers at once, and one that does not is not waited for once the
    // way there is open again.
    let Ok(sent) = tokio::time::timeout(SILENCE, http.get(url).bearer_auth(token).send()).await else {
        return Followed::Dropped { heard: false };
    };
    let status = sent.as_ref().ok().map(|response| response.status().as_u16());
    crate::timings::http("GET", "/api/session/events", status, started, 0);
    let response = match sent {
        Ok(response) => response,
        Err(err) => {
            eprintln!("session stream: {err}");
            return Followed::Dropped { heard: false };
        }
    };
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Followed::Unsupported;
    }
    if response.status() == reqwest::StatusCode::FORBIDDEN {
        let refusal = response.json::<ApiError>().await.ok();
        if let Some(refusal) = refusal.filter(|refusal| refusal.code.as_deref() == Some(NO_ROOM)) {
            return Followed::Refused(refusal.message);
        }
        return Followed::Dropped { heard: false };
    }
    if !response.status().is_success() {
        eprintln!("session stream refused: {}", response.status());
        return Followed::Dropped { heard: false };
    }

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut heard = false;
    while let Ok(Some(Ok(chunk))) = tokio::time::timeout(SILENCE, stream.next()).await {
        buffer.push_str(&String::from_utf8_lossy(&chunk));

        while let Some(end) = buffer.find("\n\n") {
            let frame: String = buffer.drain(..end + 2).collect();
            let data: String = frame
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim_start)
                .collect();
            if data.is_empty() {
                // A keep-alive, which is only a comment.
                continue;
            }
            match serde_json::from_str::<Update>(&data) {
                Ok(update) => {
                    heard = true;
                    if sender.send(SessionFeed::Update(update)).is_err() {
                        return Followed::Dropped { heard };
                    }
                }
                Err(err) => eprintln!("session update unreadable: {err}"),
            }
        }
    }
    Followed::Dropped { heard }
}

/// The tag a copy of one of the space's bodies at `stamp` was sent with;
/// none for no copy.
fn held_tag(stamp: &str, body: &str) -> Option<String> {
    (!stamp.is_empty()).then(|| crate::api::space_tag(stamp, body))
}

#[cfg(not(target_os = "android"))]
pub(crate) fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(IDLE_TIMEOUT)
        .tcp_keepalive(KEEPALIVE)
        .build()
        .expect("a client with only timeouts configured")
}

/// How long to wait for a server to answer at all. Short: on a phone with a
/// poor connection a request that will fail should say so while the cached
/// copy is still on screen, not after the OS gives up. Never an overall
/// timeout, the session and the log are streams that stay open.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

/// How long a plain request may take from start to end, for everything but
/// the streams. The connect timeout alone does not cover a pooled connection
/// that died with the server: reusing it skips connecting, and the request
/// then waits on the OS to give up, minutes, with a button stuck on
/// "working…" all along. Generous, since a long favourites list is paged
/// through Qobuz behind one request.
pub(super) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// A session command is small and the server applies it at once, so this
/// long means the connection is gone, not that the server is busy.
const SESSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long audio being downloaded may bring nothing before its connection is
/// taken for dead.
const AUDIO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The map's points run to megabytes, which on a phone's connection can take
/// a while to come down.
const POINTS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// A pooled connection unused for this long is closed rather than reused: a
/// phone that changed networks since has nothing at the other end of it.
const IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Probes on every open connection, so one that died without a word is
/// noticed by the OS and dropped from the pool. The session stream's own
/// keep-alive still decides when that one has gone quiet for too long.
const KEEPALIVE: std::time::Duration = std::time::Duration::from_secs(30);

/// Send, and send again once if the first never got as far as a connection.
/// Only then: a request that went out may have been applied, and an append
/// sent twice is a track queued twice.
async fn retry_unsent<F, Fut, T>(send: F) -> reqwest::Result<T>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = reqwest::Result<T>>,
{
    match send().await {
        Err(err) if err.is_connect() => send().await,
        sent => sent,
    }
}

/// Recent releases cost the server one Qobuz request per liked artist when
/// its cache is cold: five hundred artists at two a second is four minutes.
const RELEASES_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// The address could not even be made into a request: a stray character,
/// a port out of range.
pub fn is_bad_address(err: &anyhow::Error) -> bool {
    err.chain()
        .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
        .any(|err| err.is_builder())
}

/// The server could not be reached or did not answer in time, as opposed to
/// answering with an error of its own.
pub fn is_unreachable(err: &anyhow::Error) -> bool {
    if is_bad_address(err) {
        return false;
    }
    if err.downcast_ref::<NoServer>().is_some() {
        return true;
    }
    err.chain()
        .filter_map(|cause| cause.downcast_ref::<reqwest::Error>())
        .any(|err| err.is_connect() || err.is_timeout() || err.is_request())
}

/// The server looked at what was asked for and will not have it: not there,
/// or not to be done, whenever it is asked again.
pub fn is_unplayable(err: &anyhow::Error) -> bool {
    err.downcast_ref::<NotFound>().is_some() || err.downcast_ref::<Unprocessable>().is_some()
}

/// reqwest's default verifier is rustls-platform-verifier, which on Android
/// calls into Java and panics unless it was handed a JNI context at startup,
/// and the Kotlin half it calls is not in the APK anyway. The panic lands in
/// the task awaiting the first https request, so pairing sat on "connecting…"
/// forever, while plain http never touched it. Instead, verify with webpki
/// against the certificates Android itself trusts, read off disk: the system
/// store, the one Conscrypt updates through its APEX on 14+, and whatever
/// the user installed, which is how a private CA in front of nginx gets in.
///
/// Built once: that is reading and parsing every file in those folders, well
/// over a hundred, and the update check and the downloads would otherwise do
/// it again each time. The clones handed out share one pool.
#[cfg(target_os = "android")]
pub(crate) fn http_client() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(trusting_the_system).clone()
}

#[cfg(target_os = "android")]
fn trusting_the_system() -> reqwest::Client {
    const STORES: [&str; 3] = [
        "/apex/com.android.conscrypt/cacerts",
        "/system/etc/security/cacerts",
        "/data/misc/user/0/cacerts-added",
    ];

    let certs: Vec<reqwest::Certificate> = STORES
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .filter_map(|entry| std::fs::read(entry.ok()?.path()).ok())
        .filter_map(|pem| reqwest::Certificate::from_pem(&pem).ok())
        .collect();
    log::info!("trusting {} CA certificates from the system", certs.len());

    reqwest::Client::builder()
        .tls_certs_only(certs)
        .connect_timeout(CONNECT_TIMEOUT)
        .pool_idle_timeout(IDLE_TIMEOUT)
        .tcp_keepalive(KEEPALIVE)
        .build()
        .expect("a client with only root certificates and timeouts configured")
}

/// Percent-encode the handful of characters that actually turn up in a search
/// phrase or an album id. Not a general encoder, and does not need to be.
fn urlencode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// Count the attempts at one address.
    async fn attempts(url: &str, timeout: Duration) -> (usize, reqwest::Error) {
        let http = http_client();
        let tries = AtomicUsize::new(0);
        let err = retry_unsent(|| {
            tries.fetch_add(1, Ordering::SeqCst);
            http.post(url).timeout(timeout).send()
        })
        .await
        .expect_err("nothing there to answer");
        (tries.into_inner(), err)
    }

    #[test]
    fn only_the_fill_routes_own_no_way_reads_as_no_way() {
        let refused = |code: Option<&str>| anyhow::Error::from(Unprocessable { message: "server returned 422".into(), code: code.map(str::to_string) });
        assert!(no_way(&refused(Some(crate::api::NO_WAY))));
        assert!(!no_way(&refused(None)), "axum's own, a body it could not read");
        assert!(!no_way(&refused(Some("other"))));
        assert!(!no_way(&anyhow::anyhow!("server returned 500")));
        let said: ApiError = serde_json::from_str(r#"{"message":"no way there from here","code":"no-way"}"#).unwrap();
        assert_eq!(said.code.as_deref(), Some(crate::api::NO_WAY));
    }

    #[tokio::test]
    async fn a_refused_connection_is_tried_again() {
        // A port that was free a moment ago, and so refuses.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (tries, err) = attempts(&format!("http://127.0.0.1:{port}/"), SESSION_TIMEOUT).await;
        assert!(err.is_connect());
        assert_eq!(tries, 2);
    }

    #[tokio::test]
    async fn an_answer_that_refuses_the_request_is_told_from_a_server_in_trouble() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (answer, refused) in [("413 Payload Too Large", true), ("400 Bad Request", true), ("403 Forbidden", true), ("502 Bad Gateway", false)] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = socket.read(&mut [0u8; 1024]).await;
                let _ = socket.write_all(format!("HTTP/1.1 {answer}\r\ncontent-length: 2\r\n\r\nno").as_bytes()).await;
            });
            let sent = Remote::new(&base, "token").session_command(Whose::Ours, &Command { queue_version: 0, op: crate::session::Op::Play, stamp: None }).await;
            let Err(err) = sent else { panic!("{answer} was taken") };
            assert_eq!(is_refused(&err), refused, "{answer}: {err:#}");
        }
    }

    #[tokio::test]
    async fn a_proxy_with_no_server_behind_it_is_out_of_reach_and_a_server_saying_so_itself_is_not() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for (status, body, gone) in [(502, "<html>Bad Gateway</html>", true), (503, "", true), (504, "<html>", true), (503, r#"{"message":"the library is loading"}"#, false), (500, "", false)] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = socket.read(&mut [0u8; 1024]).await;
                let _ = socket.write_all(format!("HTTP/1.1 {status} x\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
            let err = Remote::new(&base, "token").rooms().await.expect_err("an error");
            assert_eq!(is_unreachable(&err), gone, "{status} {body}: {err:#}");
        }
    }

    #[tokio::test]
    async fn a_request_that_went_out_is_not_sent_twice() {
        // Connects, through the backlog, and never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tries, err) = attempts(&format!("http://127.0.0.1:{port}/"), Duration::from_millis(200)).await;
        assert!(err.is_timeout() && !err.is_connect());
        assert_eq!(tries, 1);
        drop(listener);
    }

    /// A server that answers each connect with the same two-line tail and
    /// holds the stream open, handing over each accepted socket.
    async fn log_server() -> (String, tokio::sync::mpsc::UnboundedReceiver<tokio::net::TcpStream>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 1024];
                let _ = socket.read(&mut request).await;
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\ndata: one\n\ndata: two\n\n",
                    )
                    .await;
                let _ = sender.send(socket);
            }
        });
        (base, receiver)
    }

    async fn settled(remote: &Remote, want: &[&str]) {
        let want: Vec<String> = want.iter().map(|line| line.to_string()).collect();
        tokio::time::timeout(Duration::from_secs(2), async {
            while remote.pipeline_log() != want {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the log should settle");
    }

    #[tokio::test]
    async fn the_log_is_followed_only_while_shown() {
        use tokio::io::AsyncReadExt;
        let (base, mut sockets) = log_server().await;
        let remote = Remote::new(base, "token");

        remote.follow_pipeline_log();
        remote.follow_pipeline_log();
        let mut socket = sockets.recv().await.unwrap();
        settled(&remote, &["one", "two"]).await;

        // One of two views gone: still followed.
        remote.unfollow_pipeline_log();
        let mut byte = [0u8; 1];
        let open = tokio::time::timeout(Duration::from_millis(100), socket.read(&mut byte)).await;
        assert!(open.is_err(), "the socket should stay open");

        // The last one gone: the socket closes.
        remote.unfollow_pipeline_log();
        let read = tokio::time::timeout(Duration::from_secs(2), socket.read(&mut byte)).await;
        assert!(matches!(read, Ok(Ok(0)) | Ok(Err(_))), "the socket should close");

        // Reopened, the replayed tail replaces the one held.
        remote.follow_pipeline_log();
        let _socket = sockets.recv().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        settled(&remote, &["one", "two"]).await;
        remote.unfollow_pipeline_log();
    }

    #[test]
    fn a_failing_session_stream_is_tried_less_and_less_often() {
        let mut wait = Duration::ZERO;
        let waits: Vec<u64> = (0..6)
            .map(|_| {
                wait = backoff(wait);
                wait.as_millis() as u64
            })
            .collect();
        assert_eq!(waits, [500, 1000, 2000, 2000, 2000, 2000]);
    }
}
