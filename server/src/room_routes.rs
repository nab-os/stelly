//! The rooms over HTTP: which session a request is about, the rooms a device
//! may play in, making and changing them, and moving the music between a room
//! and one's own queue. Who may is `rooms`' to say.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use stelly_core::api::{Device, MixSpot, Requested, Room, RoomEdit, RoomNow};
use stelly_core::catalogue::RemoteTrack;
use stelly_core::session::{request_rows, request_spot, Op, Session};

use crate::auth::{AdminAuth, KeptRoom, PlayAuth};
use crate::playback::{Playback, Refused};
use crate::rooms::Origin;
use crate::routes::{default_stretch, on_auth, Reply};
use crate::{AppState, Failure};

/// The code of a refusal to follow or control a room, for the app to go back
/// to one's own queue.
pub const NO_ROOM: &str = "no-room";
/// The code of a refusal to change what someone else's set plays.
pub const GUARDED: &str = "guarded";

#[derive(Deserialize)]
pub struct InRoom {
    /// The room asked for; none for the device's own place.
    pub room: Option<i64>,
    /// The device's own session, beside its person's.
    #[serde(default)]
    pub alone: bool,
}

/// The session a request of `device` is about: the room it asks for, if it
/// may, else its own place, which is the room it is a speaker of or its
/// person's queue; or the one it has for itself, which a room's speaker has
/// not.
pub fn place_of(state: &AppState, device: &Device, asked: &InRoom, origin: Origin) -> Result<Arc<Playback>, Failure> {
    if !asked.alone {
        return place(state, device, asked.room, origin);
    }
    if state.auth.rooms()?.iter().any(|kept| kept.room.speakers.contains(&device.id)) {
        return Err(Failure::forbidden("this device plays a room's queue, and has none of its own").with_code(NO_ROOM));
    }
    Ok(state.playback.alone(device))
}

fn place(state: &AppState, device: &Device, asked: Option<i64>, origin: Origin) -> Result<Arc<Playback>, Failure> {
    let rooms = state.auth.rooms()?;
    let own = rooms.iter().find(|kept| kept.room.speakers.contains(&device.id));
    if let Some(own) = own {
        if let Some(address) = state.playback.presence.speaker_at(device.id, origin) {
            let (auth, id) = (state.auth.clone(), device.id);
            tokio::task::spawn_blocking(move || {
                if let Err(err) = auth.set_address(id, &address.to_string()) {
                    eprintln!("keeping where speaker {id} is failed: {err:#}");
                }
            });
        }
        if asked.is_some_and(|id| id != own.room.id) {
            return Err(Failure::forbidden(format!("this device is a speaker of {}", own.room.name)).with_code(NO_ROOM));
        }
        return Ok(state.playback.room(own));
    }
    let Some(id) = asked else {
        return Ok(state.playback.of(device.user_id));
    };
    let kept = rooms.iter().find(|kept| kept.room.id == id).ok_or_else(|| Failure::forbidden("this room is gone").with_code(NO_ROOM))?;
    state.playback.presence.recall(&kept.addresses);
    if !state.playback.presence.may_enter(&kept.room, device, origin) {
        let why = if kept.room.home { "you are not at home any more" } else { "you are not one of its people" };
        return Err(Failure::forbidden(format!("{}: {why}", kept.room.name)).with_code(NO_ROOM));
    }
    Ok(state.playback.room(kept))
}

pub fn refusal(refused: Refused) -> Failure {
    match refused {
        Refused::Stale => Failure::conflict("the session changed before this reached it"),
        Refused::Busy => Failure::conflict("something is already queued there"),
        Refused::Guarded(set) => Failure::forbidden(format!("“{set}” is playing: you can request tracks")).with_code(GUARDED),
    }
}

/// The keepers a session wants running, each started unless it is already.
pub fn keep_going(state: &AppState, playback: &Arc<Playback>) {
    let wants = playback.wants();
    if wants.endless {
        crate::endless::keep(state.clone(), playback.clone());
    }
    if wants.mixed {
        crate::mixer::keep(state.clone(), playback.clone());
    }
    if wants.auto {
        crate::auto::keep(state.clone(), playback.clone());
    }
    if wants.steer {
        crate::steer::keep(state.clone(), playback.clone());
    }
}

/// Keep what played of a set that is over as a set of its own.
pub async fn keep_played(state: &AppState, playback: &Playback) {
    let Some((name, plan)) = playback.take_played() else { return };
    let tracks = plan.tracks.clone();
    let planner = crate::routes::planning(state, false).await;
    match state.hub.keep_played(playback.acts_for(), name, plan, planner).await {
        Ok(kept) => playback.kept(kept.id, kept.name, &tracks),
        Err(err) => eprintln!("keeping what played of a set failed: {err:#}"),
    }
}

/// Keep who started the set a room plays, for a server started again in the
/// middle of it.
pub async fn keep_host(state: &AppState, playback: &Playback) {
    let Some((room, host)) = playback.host() else { return };
    if let Err(err) = on_auth(state, move |auth| auth.set_host(room, host)).await {
        eprintln!("keeping who started the set of room {room} failed: {}", err.message());
    }
}

fn now(state: &AppState, kept: &KeptRoom, device: &Device, origin: Origin) -> Option<RoomNow> {
    let here = kept.room.speakers.contains(&device.id);
    state.playback.presence.recall(&kept.addresses);
    if !state.playback.presence.may_enter(&kept.room, device, origin) {
        return None;
    }
    let playback = state.playback.room(kept);
    let session = playback.snapshot();
    let current = session.current().filter(|_| session.is_busy());
    Some(RoomNow {
        room: kept.room.clone(),
        yours: true,
        here,
        ready: playback.is_ready(),
        playing: session.playing,
        busy: session.is_busy(),
        guarded: playback.guarded(device),
        host: current.and(session.room.as_ref()).and_then(|room| room.name_of(room.host?)).map(str::to_string),
        title: current.map(|track| track.title.clone()),
        artist: current.map(|track| track.artist.clone()),
        with: playback.with(),
    })
}

/// The rooms the asking device may control from where it is.
pub async fn rooms(State(state): State<AppState>, PlayAuth(device): PlayAuth, origin: Origin) -> Reply<Vec<RoomNow>> {
    let kept = state.auth.rooms()?;
    Ok(Json(kept.iter().filter_map(|room| now(&state, room, &device, origin)).collect()))
}

pub async fn new_room(State(state): State<AppState>, _: AdminAuth, PlayAuth(device): PlayAuth, Json(mut edit): Json<RoomEdit>) -> Reply<Room> {
    // At first, whoever makes it.
    edit.people.get_or_insert_with(|| vec![device.user_id]);
    change(state, None, edit).await
}

pub async fn change_room(State(state): State<AppState>, _: AdminAuth, Path(id): Path<i64>, Json(edit): Json<RoomEdit>) -> Reply<Room> {
    change(state, Some(id), edit).await
}

async fn change(state: AppState, id: Option<i64>, edit: RoomEdit) -> Reply<Room> {
    let room = on_auth(&state, move |auth| auth.keep_room(id, &edit)).await.map_err(|err| Failure::unprocessable(err.message()))?;
    // Every room: a speaker may have left another for this one.
    for kept in state.auth.rooms()?.iter() {
        state.playback.room(kept);
    }
    state.playback.rooms_changed(None);
    Ok(Json(room))
}

pub async fn remove_room(State(state): State<AppState>, _: AdminAuth, Path(id): Path<i64>) -> Reply<serde_json::Value> {
    on_auth(&state, move |auth| auth.remove_room(id)).await.map_err(|err| Failure::not_found(err.message()))?;
    state.playback.rooms_changed(Some(id));
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// The room `id` and the asker's own queue, for music to go between them.
fn both(state: &AppState, device: &Device, id: i64, origin: Origin) -> Result<(Arc<Playback>, Arc<Playback>), Failure> {
    let room = place(state, device, Some(id), origin)?;
    let speaker = state.auth.rooms()?.iter().any(|kept| kept.room.speakers.contains(&device.id));
    if speaker {
        return Err(Failure::unprocessable("this device plays the room's queue, and has none of its own"));
    }
    Ok((room, state.playback.of(device.user_id)))
}

#[derive(Deserialize)]
pub struct Bring {
    /// The asker was told what plays there and wants theirs all the same.
    #[serde(default)]
    over: bool,
}

/// Move the asker's own music to the room, their queue kept and silent.
/// Refused over anything still to play there unless they say so.
pub async fn bring(State(state): State<AppState>, PlayAuth(device): PlayAuth, origin: Origin, Path(id): Path<i64>, Json(body): Json<Bring>) -> Reply<serde_json::Value> {
    let (room, own) = both(&state, &device, id, origin)?;
    let mut music = own.snapshot();
    if music.queue.is_empty() {
        return Err(Failure::unprocessable("your queue is empty"));
    }
    // Asked for in so many words, it plays, however it was left.
    music.playing |= body.over;
    if !room.is_ready() {
        return Err(Failure::unprocessable("the room's speaker is not connected"));
    }
    room.bring(&device, music, None, body.over).map_err(refusal)?;
    own.hush();
    keep_going(&state, &room);
    keep_host(&state, &room).await;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Move the room's music to the asker's own queue, on this device, and
/// leave the room with nothing.
pub async fn take(State(state): State<AppState>, PlayAuth(device): PlayAuth, origin: Origin, Path(id): Path<i64>) -> Reply<serde_json::Value> {
    let (room, own) = both(&state, &device, id, origin)?;
    let music = room.snapshot();
    if music.queue.is_empty() {
        return Err(Failure::unprocessable("nothing is queued there"));
    }
    // Emptied first, which a set someone else runs refuses.
    let clear = stelly_core::session::Command { queue_version: music.queue_version, op: Op::Clear, stamp: None };
    room.command(&device, clear).map_err(refusal)?;
    own.bring(&device, music, Some(device.id), true).map_err(refusal)?;
    keep_going(&state, &own);
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct RequestBody {
    track: RemoteTrack,
}

/// How often a request looks for its place again when the queue changes
/// meanwhile.
const TRIES: usize = 3;

/// Put a track in where it mixes best, for someone who may not edit the
/// queue themselves. A set not mixed yet is from then on, as when its host
/// puts one in. One that mixes with nothing there would be a cut in someone
/// else's night: it is set aside for them, as it is where nothing is mixed.
pub async fn request(
    State(state): State<AppState>,
    PlayAuth(device): PlayAuth,
    origin: Origin,
    Query(query): Query<InRoom>,
    Json(body): Json<RequestBody>,
) -> Reply<Requested> {
    let playback = place_of(&state, &device, &query, origin)?;
    let track = body.track;
    let label = format!("request {}", track.title);
    for _ in 0..TRIES {
        let session = playback.snapshot();
        // A queue holds each track once, played or not.
        if session.holds(track.id) {
            return Err(Failure::unprocessable(if session.to_come(track.id) { "it is already coming up" } else { "it has already played" }));
        }
        if session.crate_tracks.iter().any(|kept| kept.id == track.id) {
            return Err(Failure::unprocessable("it is already requested"));
        }
        let night = session.set.as_ref().is_some_and(|set| !set.ended);
        let spot = match session.mixed || night {
            true => Some(request_spot(&session, session.position, &weigh(&state, &session, track.id).await?)),
            false => None,
        };
        let Some((at, mixes)) = spot.filter(|(_, mixes)| *mixes) else {
            let aside = Op::Crate { track: track.clone() };
            if playback.request(&device, aside, label.clone(), session.queue_version).is_ok() {
                return Ok(Json(Requested::default()));
            }
            continue;
        };
        let track = crate::routes::with_lengths(&state, &playback, vec![track.clone()]).await.remove(0);
        let put = Op::Place { track, at, replace: false };
        // It leaves the queue version as it was.
        playback.turn_mixed();
        keep_going(&state, &playback);
        if playback.request(&device, put, label.clone(), session.queue_version).is_ok() {
            return Ok(Json(Requested { at: Some(at), mixes }));
        }
    }
    Err(Failure::conflict("the queue keeps changing, try again"))
}

/// How well `track` would mix in at each row a request may go in at; none
/// for a track with no mix analysis.
async fn weigh(state: &AppState, session: &Session, track: i64) -> Result<Vec<(usize, f64)>, Failure> {
    let rows = request_rows(session, session.position);
    let spots: Vec<MixSpot> = rows
        .iter()
        .map(|&row| MixSpot { from: session.queue.get(row - 1).map(|before| before.id), to: session.queue.get(row).map(|after| after.id) })
        .collect();
    if spots.is_empty() {
        return Ok(Vec::new());
    }
    let service = state.hub.mix().clone();
    let mix = service.mix().await?;
    let asked = spots.clone();
    let found = tokio::task::spawn_blocking(move || {
        let scale = service.scale(&mix);
        crate::bridges::fits(&mix, scale, track, &asked, default_stretch())
    })
    .await
    .map_err(anyhow::Error::from)?;
    Ok(found
        .unwrap_or_default()
        .iter()
        .zip(&spots)
        .zip(rows)
        .map(|((fit, spot), row)| (row, if fit.fits(spot.from.is_some(), spot.to.is_some()) { fit.score } else { 0.0 }))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;
    use stelly_core::api::Scope;
    use stelly_core::session::{Command, May, Update};
    use reqwest::StatusCode;

    struct Server {
        base: String,
        client: reqwest::Client,
        root: std::path::PathBuf,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Server {
        /// `token`'s request, as a proxy passes it on from `address`.
        async fn ask(&self, method: &str, path: &str, token: &str, address: &str, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
            let response = self
                .client
                .request(method.parse().unwrap(), format!("{}{path}", self.base))
                .bearer_auth(token)
                .header("x-forwarded-for", address)
                .json(&body)
                .send()
                .await
                .unwrap();
            let status = response.status();
            (status, response.json().await.unwrap_or_default())
        }

        async fn follow(&self, path: &str, token: &str, address: &str) -> reqwest::Response {
            self.client.get(format!("{}{path}", self.base)).bearer_auth(token).header("x-forwarded-for", address).send().await.unwrap()
        }
    }

    /// The next update of a stream; none when it has ended.
    async fn update(stream: &mut reqwest::Response) -> Option<Update> {
        let mut text = String::new();
        loop {
            text.push_str(&String::from_utf8_lossy(&stream.chunk().await.ok()??));
            if let Some(data) = text.lines().find_map(|line| line.strip_prefix("data: ")).filter(|_| text.contains("\n\n")) {
                return Some(serde_json::from_str(data).unwrap());
            }
        }
    }

    const HOME: &str = "82.1.1.1";
    const AWAY: &str = "86.2.2.2";

    #[tokio::test(flavor = "multi_thread")]
    async fn a_room_over_http() {
        let root = std::env::temp_dir().join(format!("stelly-rooms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = crate::pipeline::Paths { model_dir: root.join("no-models"), ..crate::pipeline::Paths::under(&root) };
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        let auth = crate::auth::AuthStore::new(&paths.db_path).unwrap();
        let sam = auth.user_for_pairing(None).unwrap();
        let lou = auth.add_user("lou").unwrap();
        let admin = auth.issue("sam's laptop", Scope::Admin, &sam).unwrap();
        let speaker = auth.issue("living room", Scope::Play, &sam).unwrap();
        let phone = auth.issue("lou's phone", Scope::Play, &lou).unwrap();
        let (listens, _heard) = tokio::sync::mpsc::unbounded_channel();
        let state = AppState {
            hub: Arc::new(crate::hub::Hub::new(paths)),
            auth: Arc::new(auth),
            playback: Arc::new(crate::playback::Sessions::recording(listens)),
            drafts: Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, crate::routes::router(state).into_make_service_with_connect_info::<SocketAddr>()).await });
        let server = Server { base, client: reqwest::Client::new(), root };
        let none = serde_json::Value::Null;
        let (a, s, p) = (&admin.token, &speaker.token, &phone.token);

        // No room, nothing to see; only an admin device makes one.
        assert_eq!(server.ask("GET", "/api/rooms", p, HOME, none.clone()).await, (StatusCode::OK, serde_json::json!([])));
        let make = serde_json::json!({ "name": "Living room", "speakers": [speaker.device.id] });
        assert_eq!(server.ask("POST", "/api/rooms", p, HOME, make.clone()).await.0, StatusCode::FORBIDDEN);
        let (status, made) = server.ask("POST", "/api/rooms", a, HOME, make).await;
        assert_eq!((status, &made["people"], &made["home"]), (StatusCode::OK, &serde_json::json!([sam.id]), &serde_json::json!(true)));
        let id = made["id"].as_i64().unwrap();
        let events = format!("/api/session/events?room={id}");

        // The speaker's own place is the room, without its app knowing.
        let mut sound = server.follow("/api/session/events", s, HOME).await;
        assert_eq!(update(&mut sound).await.unwrap().session.room.unwrap().name, "Living room");

        // Lou is refused from elsewhere, and let in at home.
        assert_eq!(server.follow(&events, p, AWAY).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(server.ask("GET", "/api/rooms", p, AWAY, none.clone()).await.1, serde_json::json!([]));
        let (_, seen) = server.ask("GET", "/api/rooms", p, HOME, none.clone()).await;
        assert_eq!((&seen[0]["name"], &seen[0]["ready"], &seen[0]["busy"]), (&"Living room".into(), &true.into(), &false.into()));
        let mut lous = server.follow(&events, p, HOME).await;
        assert_eq!(update(&mut lous).await.unwrap().may, May::All);

        // Lou's own music goes to the room, and asks before it replaces any.
        let tracks = |ids: &[i64]| ids.iter().map(|&id| RemoteTrack { id, ..Default::default() }).collect::<Vec<_>>();
        let load = serde_json::to_value(Command { queue_version: 0, op: Op::Load { tracks: tracks(&[1, 2]), index: 0, group: None, what: None, on: false }, stamp: None }).unwrap();
        assert_eq!(server.ask("POST", "/api/session", p, HOME, load).await.0, StatusCode::OK);
        let bring = format!("/api/rooms/{id}/bring");
        assert_eq!(server.ask("POST", &bring, p, HOME, serde_json::json!({})).await.0, StatusCode::OK);
        assert_eq!(server.ask("POST", &bring, p, HOME, serde_json::json!({})).await.0, StatusCode::CONFLICT);
        let (_, room) = server.ask("GET", &format!("/api/session?room={id}"), p, HOME, none.clone()).await;
        assert_eq!((room["queue"].as_array().unwrap().len(), &room["output"]), (2, &speaker.device.id.into()));
        let (_, own) = server.ask("GET", "/api/session", p, HOME, none.clone()).await;
        assert_eq!((own["queue"].as_array().unwrap().len(), &own["playing"]), (2, &false.into()));

        // A request on a queue that is not mixed is set aside.
        let (status, asked) = server.ask("POST", &format!("/api/session/request?room={id}"), p, HOME, serde_json::json!({ "track": tracks(&[7])[0] })).await;
        assert_eq!((status, &asked["at"]), (StatusCode::OK, &none));
        for again in [7, 1] {
            let (status, why) = server.ask("POST", &format!("/api/session/request?room={id}"), p, HOME, serde_json::json!({ "track": tracks(&[again])[0] })).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{why}");
        }

        // In a set, one that mixes with nothing waits for whoever runs it,
        // and the night is left as it was.
        let tracks = tracks(&[1, 2, 3, 4]).into_iter().map(|track| RemoteTrack { duration: Some(3000), ..track }).collect::<Vec<_>>();
        let pieces = vec![stelly_core::session::SetPiece { tracks: tracks[..3].to_vec(), kind: None }];
        let playing = stelly_core::session::Playing { name: "Friday".into(), ..Default::default() };
        let start = serde_json::to_value(Command { queue_version: 0, op: Op::StartSet { playing, pieces, at: 0, locked: vec![] }, stamp: None }).unwrap();
        assert_eq!(server.ask("POST", "/api/session", s, HOME, start).await.0, StatusCode::OK);
        let (status, asked) = server.ask("POST", &format!("/api/session/request?room={id}"), p, HOME, serde_json::json!({ "track": tracks[3] })).await;
        assert_eq!((status, &asked["at"]), (StatusCode::OK, &none), "{asked}");
        let (_, room) = server.ask("GET", &format!("/api/session?room={id}"), p, HOME, none.clone()).await;
        let waiting = room["crate"].as_array().unwrap().iter().any(|track| track["id"] == 4);
        assert_eq!((room["queue"].as_array().unwrap().len(), &room["mixed"], waiting), (3, &false.into(), true));
        let end = serde_json::to_value(Command { queue_version: 0, op: Op::EndSet, stamp: None }).unwrap();
        assert_eq!(server.ask("POST", "/api/session", s, HOME, end).await.0, StatusCode::OK);

        // Taken along, the room is left with nothing.
        assert_eq!(server.ask("POST", &format!("/api/rooms/{id}/take"), p, HOME, none.clone()).await.0, StatusCode::OK);
        let (_, room) = server.ask("GET", &format!("/api/session?room={id}"), p, HOME, none.clone()).await;
        assert!(room["queue"].as_array().unwrap().is_empty());

        // Closed to those at home, Lou's stream ends and is refused after.
        assert_eq!(server.ask("POST", &format!("/api/rooms/{id}"), a, HOME, serde_json::json!({ "home": false })).await.0, StatusCode::OK);
        let ended = async { while update(&mut lous).await.is_some() {} };
        tokio::time::timeout(std::time::Duration::from_secs(5), ended).await.expect("the stream ends");
        let (status, why) = server.ask("GET", &format!("/api/session?room={id}"), p, HOME, none.clone()).await;
        assert_eq!((status, &why["code"]), (StatusCode::FORBIDDEN, &NO_ROOM.into()), "{why}");

        // Removed, the speaker is its person's again.
        assert_eq!(server.ask("DELETE", &format!("/api/rooms/{id}"), a, HOME, none.clone()).await.0, StatusCode::OK);
        let mut sound = server.follow("/api/session/events", s, HOME).await;
        assert_eq!(update(&mut sound).await.unwrap().session.room, None);
    }
}
