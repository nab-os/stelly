//! What goes wrong during a night, played out: the player in a window that is
//! not there, a server of a few answers, what the element is told noted, and
//! what it says of itself made up.

use super::*;
use crate::api::MixCue;
use crate::offline::{Kept, What};
use crate::ui::place::Since;
use crate::ui::library::Shelf;
use crate::ui::{Blocklist, Library, LIST_CAP};
use dioxus::document::{Document, Eval, NoOpDocument};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::Arc;
use stelly_core::sets::{SetDoc, SetTrack};

/// What the server says to a path: a status and a body, or nothing at all,
/// the connection left open, as when what is sent is lost on the way.
type Answers = Box<dyn Fn(&str) -> Option<(u16, String)> + Send>;

/// What the element was told, in order.
#[derive(Clone, Default)]
struct Told(Rc<RefCell<Vec<String>>>);

impl Document for Told {
    fn eval(&self, js: String) -> Eval {
        self.0.borrow_mut().push(js);
        NoOpDocument.eval(String::new())
    }
}

struct Scene {
    dom: VirtualDom,
    player: Player,
    told: Told,
    answers: Arc<Mutex<Answers>>,
    asked: Arc<Mutex<Vec<String>>>,
    base: String,
    runtime: tokio::runtime::Runtime,
    /// The mirror is the process's one.
    _alone: MutexGuard<'static, ()>,
}

const ME: i64 = 7;
const SECOND: Duration = Duration::from_secs(1);

fn track(id: i64) -> RemoteTrack {
    RemoteTrack { id, title: format!("t{id}"), duration: Some(200), streamable: true, ..Default::default() }
}

/// The tracks mixed, each playing for 100 seconds of the stream `key`.
fn mix(key: &str, ids: &[i64]) -> MixSegment {
    let cue = |(k, &track_id): (usize, &i64)| MixCue {
        track_id,
        enters: k as f64 * 100.0,
        leaves: (k + 1) as f64 * 100.0,
        transition: None,
        swap: Some((k + 1) as f64 * 100.0),
        own: None,
    };
    MixSegment {
        key: key.into(),
        stream: format!("/stream/{key}"),
        seconds: ids.len() as f64 * 100.0,
        cues: ids.iter().enumerate().map(cue).collect(),
        ways: vec![Default::default(); ids.len() - 1],
        ..Default::default()
    }
}

fn piece(mix: &MixSegment) -> SetPiece {
    SetPiece { tracks: mix.tracks().into_iter().map(track).collect(), kind: Some(GroupKind::Mix(mix.clone())) }
}

fn json(status: u16, body: impl serde::Serialize) -> Option<(u16, String)> {
    Some((status, serde_json::to_string(&body).unwrap()))
}

fn id_in(path: &str) -> i64 {
    path.split('/').find_map(|part| part.parse().ok()).unwrap_or(0)
}

impl Scene {
    fn new() -> Self {
        static ALONE: Mutex<()> = Mutex::new(());
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        crate::set_data_dir(std::env::temp_dir().join(format!("stelly-scenes-{}", std::process::id())));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let answers: Arc<Mutex<Answers>> = Arc::new(Mutex::new(Box::new(|_| None)));
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let (says, notes) = (answers.clone(), asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut first = String::new();
                let _ = reader.read_line(&mut first);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                    line.clear();
                }
                let path = first.split_whitespace().nth(1).unwrap_or_default().to_string();
                notes.lock().unwrap().push(path.clone());
                match says.lock().unwrap()(&path) {
                    Some((status, body)) => {
                        let mut stream = reader.into_inner();
                        let _ = write!(stream, "HTTP/1.1 {status} x\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    }
                    None => std::mem::forget(reader),
                }
            }
        });
        crate::backend::init(crate::backend::Remote::new(&base, "token"));
        *mirror() = Mirror { me: ME, ..Mirror::default() };
        *signed() = Signed::default();
        let told = Told::default();
        let dom = VirtualDom::new(|| rsx! {});
        dom.provide_root_context(Rc::new(told.clone()) as Rc<dyn Document>);
        let player = dom.in_scope(ScopeId::ROOT, Player::new);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        Scene { dom, player, told, answers, asked, base, runtime, _alone: alone }
    }

    /// The server gives every track and render but those of `gone`, which it
    /// says are not there.
    fn serves(&self, gone: &'static [i64]) {
        let base = self.base.clone();
        self.answers(move |path| Self::given(&base, path, gone));
    }

    fn given(base: &str, path: &str, gone: &[i64]) -> Option<(u16, String)> {
        if path.starts_with("/api/tracks/") {
            let id = id_in(path);
            return match gone.contains(&id) {
                true => json(404, serde_json::json!({ "message": "no provider plays it" })),
                false => json(200, serde_json::json!({ "url": format!("{base}/audio/{id}") })),
            };
        }
        if path.starts_with("/api/mix/render/") {
            let key = path.rsplit('/').next().unwrap_or_default().split('?').next().unwrap_or_default();
            return json(200, Self::render(key, true));
        }
        json(200, serde_json::json!([]))
    }

    fn render(key: &str, done: bool) -> MixRender {
        MixRender {
            key: key.into(),
            stream: format!("/stream/{key}"),
            seconds: 300.0,
            rendered: if done { 300.0 } else { 0.0 },
            done,
            failed: None,
            tracks: Vec::new(),
        }
    }

    fn answers(&self, says: impl Fn(&str) -> Option<(u16, String)> + Send + 'static) {
        *self.answers.lock().unwrap() = Box::new(says);
    }

    /// The server gone: nothing it is sent is answered.
    fn no_answer(&self) {
        self.answers(|_| None);
    }

    fn with<T>(&self, does: impl FnOnce(Player) -> T) -> T {
        self.dom.in_scope(ScopeId::ROOT, || does(self.player))
    }

    /// The listener does `op`.
    fn does(&self, op: Op) {
        self.with(|player| commit(player, op));
    }

    /// Playing this queue here from the row `index`, second `position`.
    fn plays(&self, queue: Vec<RemoteTrack>, mixing: Vec<MixSegment>, index: usize, position: f64) {
        {
            let mut mirror = mirror();
            let mixed = !mixing.is_empty();
            mirror.clocked = Clocked::new(Session { queue, mixing, mixed, index, position, output: Some(ME), playing: true, ..Session::default() });
        }
        self.with(show);
    }

    fn element(&self, word: serde_json::Value) {
        self.with(|player| element_says(player, &word));
    }

    /// Let the player get on with it for a while.
    fn waits(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let dom = &mut self.dom;
            let _ = self.runtime.block_on(async { tokio::time::timeout(left, dom.wait_for_work()).await });
            dom.render_immediate(&mut dioxus::core::NoOpMutations);
        }
    }

    /// Wait for the element to be told to play a URL holding `what` that it
    /// was not told of when `told` was counted.
    fn given_after(&mut self, told: usize, what: &str, within: Duration) -> bool {
        let end = Instant::now() + within;
        loop {
            if self.urls().iter().skip(told).any(|url| url.contains(what)) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            self.waits(Duration::from_millis(30));
        }
    }

    /// Every URL the element was told to play.
    fn urls(&self) -> Vec<String> {
        self.told.0.borrow().iter().filter(|js| js.contains("stellyPlayUrl(")).cloned().collect()
    }

    fn ticket(&self) -> u64 {
        mirror().tickets
    }

    /// The element says it has started what it was last given, and sounds.
    fn sounds(&self, position: f64) {
        let ticket = self.ticket();
        self.element(serde_json::json!({ "type": "playing", "playing": true, "position": position, "ticket": ticket }));
        self.element(serde_json::json!({ "type": "loaded", "ticket": ticket }));
        self.moves(position);
    }

    fn moves(&self, position: f64) {
        let mark = mirror().mark;
        self.element(serde_json::json!({ "type": "time", "position": position, "duration": 200.0, "mark": mark, "moves": true }));
    }

    /// It says it stands still.
    fn stalls(&self) {
        self.stands_still(false);
    }

    fn stands_still(&self, comes: bool) {
        let ticket = self.ticket();
        self.element(serde_json::json!({ "type": "silent", "ticket": ticket, "src": format!("{}/audio/1", self.base), "comes": comes }));
    }

    fn row(&self) -> usize {
        mirror().session().index
    }

    fn trouble(&self) -> Option<Trouble> {
        mirror().session().trouble.clone()
    }

    fn position(&self) -> f64 {
        mirror().clocked.position()
    }

    /// Keep a copy of a set made of these mixes on this device.
    fn keeps(&self, set: i64, mixes: &[MixSegment]) -> Playing {
        let tracks = mixes.iter().flat_map(|mix| mix.tracks()).map(|id| SetTrack { id, ..SetTrack::default() }).collect();
        let doc = SetDoc { id: set, tracks, ..SetDoc::default() };
        let playing = Playing::of(&doc);
        let files = mixes.iter().map(|mix| (What::Mix(mix.key.clone()), 4)).collect();
        let kept = Kept { doc, playing: playing.clone(), pieces: mixes.iter().map(piece).collect(), files };
        let folder = crate::client_data_dir().join("offline").join(backend().cache_key());
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("index.json"), serde_json::to_vec(&HashMap::from([(set, kept)])).unwrap()).unwrap();
        for mix in mixes {
            std::fs::write(folder.join(format!("mix-{}", mix.key)), b"0123").unwrap();
        }
        playing
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(crate::client_data_dir());
    }
}

// 1.
#[test]
fn a_track_gone_in_the_middle_of_a_mix_is_gone_past_and_the_mix_heard_again() {
    let mut scene = Scene::new();
    let base = scene.base.clone();
    // The render is there, but the element can't be given it at the row's
    // place, nor the row's own track.
    scene.answers(move |path| if path.starts_with("/api/mix/render/a?at=1") { json(404, serde_json::json!({ "message": "gone" })) } else if path.starts_with("/api/mix/render?") || path == "/api/mix/render" { json(422, serde_json::json!({ "message": "t2 can't be fetched" })) } else { Scene::given(&base, path, &[2]) });
    scene.plays(vec![track(1), track(2), track(3)], vec![mix("a", &[1, 2, 3])], 1, 0.0);
    assert!(scene.given_after(0, "/stream/a", 4 * SECOND), "the mix, from the next track");
    assert_eq!(scene.row(), 2);
    assert_eq!(scene.trouble(), Some(Trouble::Skipped { titles: vec!["t2".into()] }));
}

#[test]
fn an_edited_run_goes_on_from_the_copy_with_the_same_first_track() {
    let mut scene = Scene::new();
    let set = scene.keeps(5, &[mix("kept", &[1, 2, 3])]);
    scene.answers(|_| json(502, "no"));
    scene.plays(vec![track(1), track(9), track(3)], vec![mix("edited", &[1, 9, 3])], 0, 20.0);
    mirror().clocked.session.set = Some(Playing { played: vec![1], ..set });
    assert!(scene.given_after(0, "mix-kept", 9 * SECOND), "told: {:?}", scene.urls());
    assert_eq!(mirror().session().current().map(|track| track.id), Some(2));
}

#[test]
fn a_server_slow_to_find_a_track_is_not_gone_and_keeps_its_queue() {
    let mut scene = Scene::new();
    let set = scene.keeps(5, &[mix("kept", &[1, 2, 3])]);
    // The provider takes its time over the URL, the server is there.
    scene.answers(|path| if path.starts_with("/api/tracks/") { None } else { json(200, serde_json::json!([])) });
    scene.plays(vec![track(9), track(2)], vec![], 0, 0.0);
    mirror().clocked.session.set = Some(Playing { played: vec![1], ..set });
    scene.waits(7 * SECOND);
    assert_eq!((scene.urls().len(), mirror().session().current().map(|track| track.id)), (0, Some(9)));
    assert_eq!(scene.trouble(), Some(Trouble::Silent));
}

// 3 and 9.
#[test]
fn a_pause_during_no_sound_does_not_end_the_watching() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(30.0);
    scene.no_answer();
    scene.stalls();
    assert_eq!(scene.trouble(), Some(Trouble::Silent));
    scene.does(Op::Pause);
    scene.waits(3 * SECOND);
    scene.stalls();
    assert_eq!(scene.trouble(), None, "nobody waits for it");
    scene.does(Op::Play);
    scene.stalls();
    assert_eq!(scene.trouble(), Some(Trouble::Silent), "said again");
    let told = scene.urls().len();
    scene.serves(&[]);
    for _ in 0..3 {
        scene.stalls();
        scene.waits(SECOND);
    }
    assert!(scene.urls().len() > told, "given what it plays again");
}

#[test]
fn a_connection_dead_without_a_word_leads_to_the_copy_in_seconds() {
    let mut scene = Scene::new();
    let set = scene.keeps(5, &[mix("kept", &[1, 2, 3])]);
    scene.serves(&[]);
    scene.plays(vec![track(1), track(9), track(3)], vec![mix("edited", &[1, 9, 3])], 0, 20.0);
    mirror().clocked.session.set = Some(Playing { played: vec![1], ..set });
    assert!(scene.given_after(0, "/stream/edited", 3 * SECOND));
    scene.sounds(30.0);
    scene.no_answer();
    let quiet = Instant::now();
    while !scene.given_after(1, "mix-kept", SECOND) {
        assert!(quiet.elapsed() < 11 * SECOND, "still silent, 3 s of which the element took to say so");
        scene.stalls();
    }
    assert_eq!(mirror().session().current().map(|track| track.id), Some(2));
}

#[test]
fn a_stream_dead_in_a_drop_that_is_over_is_taken_up_again_at_once_and_then_left_to_come() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(30.0);
    for _ in 0..6 {
        scene.stalls();
        scene.waits(SECOND);
    }
    assert_eq!(scene.urls().len(), 2, "once, not every few seconds: a poor line needs the time");
}

#[test]
fn a_poor_line_is_not_made_to_begin_again_while_something_comes() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(30.0);
    for _ in 0..24 {
        scene.stands_still(true);
        scene.waits(SECOND / 2);
    }
    assert_eq!((scene.urls().len(), scene.trouble()), (1, Some(Trouble::Silent)));
}

// 4.
#[test]
fn a_play_key_during_no_sound_leaves_the_retry_going() {
    let mut scene = Scene::new();
    scene.answers(|_| json(502, "no"));
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    scene.waits(SECOND);
    assert_eq!(scene.trouble(), Some(Trouble::Silent));
    // The key on an element that holds nothing.
    scene.element(serde_json::json!({ "type": "playing", "playing": true, "position": 0.0, "ticket": null }));
    scene.serves(&[]);
    assert!(scene.given_after(0, "/audio/1", 4 * SECOND));
}

// 5.
#[test]
fn a_track_that_ends_twice_ends_once() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2), track(3)], vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(199.0);
    scene.no_answer();
    let ticket = scene.ticket();
    for _ in 0..2 {
        scene.element(serde_json::json!({ "type": "ended", "ticket": ticket }));
    }
    assert_eq!(scene.row(), 1);
}

// 6.
#[test]
fn a_queue_changed_during_the_asking_is_read_again() {
    let mut scene = Scene::new();
    let base = scene.base.clone();
    // Slow to say of track 3 that it plays, so that the queue changes meanwhile.
    scene.answers(move |path| {
        if path.starts_with("/api/tracks/3/") {
            std::thread::sleep(Duration::from_millis(600));
        }
        Scene::given(&base, path, &[2])
    });
    scene.plays(vec![track(1), track(2), track(3), track(4)], vec![], 1, 0.0);
    scene.waits(Duration::from_millis(400));
    scene.does(Op::Remove { at: 0 });
    assert!(scene.given_after(0, "/audio/3", 5 * SECOND), "told: {:?}", scene.urls());
    assert_eq!(mirror().session().current().map(|track| track.id), Some(3));
    assert_eq!(scene.trouble(), Some(Trouble::Skipped { titles: vec!["t2".into()] }));
}

// 7 and 8.
#[test]
fn a_song_that_drops_three_times_is_not_one_that_cannot_play() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    for drop in 1..=4 {
        let at = drop as f64 * 40.0;
        scene.sounds(at - 10.0);
        scene.moves(at);
        let (told, ticket) = (scene.urls().len(), scene.ticket());
        scene.element(serde_json::json!({ "type": "failed", "ticket": ticket }));
        assert!(scene.given_after(told, "/audio/1", 3 * SECOND), "drop {drop}");
    }
    assert_eq!(scene.row(), 0);
}

#[test]
fn a_track_whose_audio_fails_is_gone_past_only_when_anothers_is_there() {
    let mut scene = Scene::new();
    let base = scene.base.clone();
    // Every URL is signed, none has audio behind it.
    scene.answers(move |path| if path.starts_with("/audio/") { json(503, "down") } else { Scene::given(&base, path, &[]) });
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    let fails = |scene: &mut Scene| {
        for _ in 0..3 {
            let told = scene.urls().len();
            let ticket = scene.ticket();
            scene.element(serde_json::json!({ "type": "failed", "ticket": ticket }));
            scene.given_after(told, "/audio/", 3 * SECOND);
        }
    };
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    fails(&mut scene);
    scene.waits(SECOND);
    assert_eq!(scene.row(), 0, "nothing plays: no reason to think it is the track");
    assert_eq!(scene.trouble(), Some(Trouble::Silent));
    scene.serves(&[]);
    fails(&mut scene);
    scene.waits(SECOND);
    assert_eq!(scene.row(), 1);
}

// 10.
#[test]
fn the_place_stands_still_and_no_sound_stays_said_whatever_the_server_pushes() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(40.0);
    scene.stalls();
    let at = scene.position();
    // A server that does not know of trouble, whose clock ran on.
    let session = Session { position: at + 60.0, trouble: None, version: 99, ..mirror().session().clone() };
    scene.with(|player| receive(player, Update { you: ME, same_queue: false, splice: None, may: May::All, digs: true, rehearses: true, nights: true, session }));
    scene.waits(Duration::from_millis(300));
    assert!((scene.position() - at).abs() < 0.01, "at {} rather than {at}", scene.position());
    assert_eq!(scene.trouble(), Some(Trouble::Silent));
    assert_eq!(*scene.player.trouble.peek(), Some(Trouble::Silent));
    // Sought meanwhile: there, and still silent.
    scene.does(Op::Seek { position: 90.0 });
    scene.waits(Duration::from_millis(300));
    assert_eq!((scene.position().round(), scene.trouble()), (90.0, Some(Trouble::Silent)));
}

// 12.
#[test]
fn a_render_made_again_is_placed_by_its_own_cues() {
    let mut scene = Scene::new();
    let base = scene.base.clone();
    // The second track starts at 90 in the render the server makes now.
    let mut again = Scene::render("new", true);
    again.tracks = mix("new", &[1, 2, 3]).cues;
    (again.tracks[0].swap, again.tracks[1].enters) = (Some(90.0), 90.0);
    scene.answers(move |path| match path {
        path if path.starts_with("/api/mix/render/old") => json(404, serde_json::json!({ "message": "gone" })),
        "/api/mix/render" => json(200, &again),
        path => Scene::given(&base, path, &[]),
    });
    scene.plays(vec![track(1), track(2), track(3)], vec![mix("old", &[1, 2, 3])], 1, 20.0);
    assert!(scene.given_after(0, "/stream/new", 3 * SECOND));
    let told = scene.urls()[0].clone();
    let start: f64 = told.split(", ").nth(1).unwrap().parse().unwrap();
    assert!((start - 110.0).abs() < 1.0, "{told}");
    scene.sounds(111.0);
    let asked = scene.asked.lock().unwrap().iter().filter(|path| *path == "/api/mix/render").count();
    assert_eq!((asked, mirror().session().render_for(1).map(|render| render.key.clone())), (1, Some("new".into())));
}

#[test]
fn a_pause_while_a_song_is_on_its_way_holds_when_it_starts() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 60.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.does(Op::Pause);
    // It was told to play before that, and only gets to it now.
    let ticket = scene.ticket();
    scene.element(serde_json::json!({ "type": "playing", "playing": true, "position": 60.0, "ticket": ticket }));
    scene.element(serde_json::json!({ "type": "loaded", "ticket": ticket }));
    assert!(!mirror().session().playing);
    assert!(scene.told.0.borrow().iter().any(|js| js.contains("stellyPause")));
    scene.element(serde_json::json!({ "type": "playing", "playing": false, "position": 60.0, "ticket": ticket }));
    scene.does(Op::Play);
    assert!(scene.told.0.borrow().last().is_some_and(|js| js.contains("stellyResume")) && mirror().session().playing);
}

#[test]
fn a_pause_while_the_next_is_looked_for_is_kept() {
    let mut scene = Scene::new();
    let base = scene.base.clone();
    scene.answers(move |path| {
        if path.starts_with("/api/tracks/2/") {
            std::thread::sleep(Duration::from_millis(600));
        }
        Scene::given(&base, path, &[1])
    });
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    scene.waits(Duration::from_millis(400));
    scene.does(Op::Pause);
    scene.waits(SECOND);
    assert_eq!((scene.row(), mirror().session().playing), (0, false));
    scene.does(Op::Play);
    assert!(scene.given_after(0, "/audio/2", 6 * SECOND));
}

#[test]
fn one_request_lost_does_not_give_up_the_queue_for_the_copy() {
    let mut scene = Scene::new();
    let set = scene.keeps(5, &[mix("kept", &[1, 2, 3])]);
    scene.serves(&[]);
    scene.plays(vec![track(1), track(9), track(3)], vec![mix("edited", &[1, 9, 3])], 0, 20.0);
    mirror().clocked.session.set = Some(Playing { played: vec![1], ..set });
    assert!(scene.given_after(0, "/stream/edited", 3 * SECOND));
    scene.sounds(30.0);
    let (base, once) = (scene.base.clone(), std::sync::atomic::AtomicBool::new(true));
    scene.answers(move |path| match once.swap(false, std::sync::atomic::Ordering::SeqCst) {
        true => json(502, "no"),
        false => Scene::given(&base, path, &[]),
    });
    for _ in 0..6 {
        scene.stalls();
        scene.waits(SECOND);
    }
    assert!(scene.urls().iter().all(|url| url.contains("/stream/edited")), "told: {:?}", scene.urls());
    assert_eq!(scene.urls().len(), 2, "taken up again");
}

#[test]
fn a_pause_of_the_element_during_no_sound_is_a_pause() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(30.0);
    scene.stands_still(true);
    assert_eq!(scene.trouble(), Some(Trouble::Silent));
    let ticket = scene.ticket();
    scene.element(serde_json::json!({ "type": "playing", "playing": false, "position": 30.0, "ticket": ticket }));
    assert!(!mirror().session().playing);
    assert_eq!(scene.trouble(), None);
    // The key again, with nothing in the element to pause.
    scene.does(Op::Play);
    scene.element(serde_json::json!({ "type": "transport", "action": "pause" }));
    assert!(!mirror().session().playing);
}

#[test]
fn a_render_that_is_damaged_is_left_alone_while_the_track_plays_itself() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let mut bad = mix("bad", &[1, 2]);
    bad.cues.iter_mut().for_each(|cue| cue.own = Some((cue.enters, 1.0)));
    scene.plays(vec![track(1), track(2)], vec![bad], 0, 20.0);
    assert!(scene.given_after(0, "/stream/bad", 3 * SECOND));
    for _ in 0..3 {
        let (told, ticket) = (scene.urls().len(), scene.ticket());
        scene.element(serde_json::json!({ "type": "failed", "ticket": ticket }));
        scene.given_after(told, "", 3 * SECOND);
    }
    assert!(scene.urls().last().unwrap().contains("/audio/1"));
    scene.sounds(30.0);
    scene.moves(40.0);
    // As `watch_render` does every few seconds, and as after a stall.
    scene.with(|player| stand_down(player, &Scene::render("bad", true)));
    assert!(!scene.told.0.borrow().iter().any(|js| js.contains("stellyHandOver(")), "handed over to what failed");
    let told = scene.urls().len();
    scene.with(reload_stream);
    assert!(scene.given_after(told, "/audio/1", 3 * SECOND), "told: {:?}", scene.urls().last());
    // The next row is another part of it.
    scene.sounds(40.0);
    let told = scene.urls().len();
    scene.does(Op::Jump { index: 1 });
    assert!(scene.given_after(told, "/stream/bad", 3 * SECOND));
}

#[test]
fn a_server_out_of_reach_is_said_only_to_who_asked_something_of_it() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let (outbox, commands) = tokio::sync::mpsc::unbounded_channel();
    *OUTBOX.lock().unwrap() = Some(outbox);
    scene.with(|player| spawn_forever(send_on(player, commands)));
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    mirror().shared = true;
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(40.0);
    scene.answers(|_| json(502, "no"));
    let said = |scene: &Scene| scene.with(|player| (player.status.peek().clone(), super::super::place::said()));
    // Where it is, which it tells by itself.
    scene.with(report_position);
    scene.waits(SECOND / 2);
    assert_eq!(said(&scene), (None, None));
    scene.does(Op::Endless { on: true });
    scene.waits(SECOND / 2);
    let (status, words) = said(&scene);
    assert_eq!((status, words.is_some_and(|words| words.contains("Couldn't reach the server"))), (None, true));
    // It answers again: no longer so.
    scene.answers(|_| json(200, serde_json::json!({})));
    scene.with(report_position);
    scene.waits(SECOND / 2);
    *OUTBOX.lock().unwrap() = None;
    assert_eq!(said(&scene), (None, None));
}

type Sent = tokio::sync::mpsc::UnboundedReceiver<Sending>;

impl Scene {
    /// Joined to a server that has all that was done so far, whose session
    /// it is given back, with what is sent on to it from here.
    fn joins(&self) -> (Session, Sent) {
        let (outbox, sent) = tokio::sync::mpsc::unbounded_channel();
        *OUTBOX.lock().unwrap() = Some(outbox);
        let mut mirror = mirror();
        mirror.shared = true;
        mirror.pending = 0;
        let session = Session { version: 50, position: mirror.clocked.position(), reached: self.reached(mirror.said), ..mirror.session().clone() };
        drop(mirror);
        self.pushes(&session);
        (session, sent)
    }

    fn reached(&self, number: u64) -> Vec<crate::session::Reached> {
        vec![crate::session::Reached { device: ME, run: *RUN, number }]
    }

    fn pushes(&self, session: &Session) {
        let update = Update { you: ME, same_queue: false, splice: None, may: May::All, digs: true, rehearses: true, nights: true, session: session.clone() };
        self.with(|player| receive(player, update));
    }

    /// How often the element was sent somewhere, or given something.
    fn moved(&self) -> usize {
        self.told.0.borrow().iter().filter(|js| js.contains("stellySeekTo(") || js.contains("stellyPlayUrl(")).count()
    }

    /// Playing track 1 of 1 to 4, the connection dies, and 2 plays on its own
    /// by the time it is back: what the server had, and what was sent.
    fn cut_off_over_a_change(&mut self) -> (Session, Sent) {
        self.serves(&[]);
        self.plays((1..=4).map(track).collect(), vec![], 0, 0.0);
        assert!(self.given_after(0, "/audio/1", 3 * SECOND));
        self.sounds(150.0);
        let (server, sent) = self.joins();
        let told = self.urls().len();
        self.moves(199.0);
        self.with(report_position);
        let ticket = self.ticket();
        self.element(serde_json::json!({ "type": "ended", "ticket": ticket }));
        assert!(self.given_after(told, "/audio/2", 3 * SECOND));
        self.sounds(80.0);
        self.with(report_position);
        mirror().outage = true;
        (server, sent)
    }
}

fn ops(sent: &mut Sent) -> Vec<Op> {
    std::iter::from_fn(|| sent.try_recv().ok()).map(|sending| sending.command.op).collect()
}

#[test]
fn what_a_server_back_from_a_freeze_says_of_before_moves_nothing() {
    let mut scene = Scene::new();
    let (server, mut sent) = scene.cut_off_over_a_change();
    let said = mirror().said;
    let moved = scene.moved();
    // As it was, its clock having run on, then with what was sent meanwhile
    // carried out late, one by one.
    let ran = Session { position: 200.0, ..server.clone() };
    let reported = Session { version: 51, position: 199.0, reached: scene.reached(said - 2), ..server.clone() };
    let ended = Session { version: 52, index: 1, cue: server.cue + 1, position: 0.0, reached: scene.reached(said - 1), ..server.clone() };
    let again = Session { version: 53, position: 30.0, reached: scene.reached(said), ..ended.clone() };
    for session in [ran, reported, ended, again.clone()] {
        scene.pushes(&session);
        scene.waits(Duration::from_millis(100));
        assert_eq!((scene.row(), scene.moved()), (1, moved), "by version {}", session.version);
        assert!(scene.position() >= 80.0, "at {}", scene.position());
    }
    // The server is told, and says so: nothing moves for that either.
    let ops = ops(&mut sent);
    assert!(matches!(ops.last(), Some(Op::Resume { track: 2, position, playing: true, .. }) if *position >= 80.0), "{ops:?}");
    mirror().pending = 0;
    let reached = scene.reached(said + 1);
    assert_eq!(mirror().said, said + 1);
    scene.pushes(&Session { version: 54, position: 79.0, cue: again.cue + 1, reached, ..again });
    assert_eq!((scene.row(), scene.moved()), (1, moved));
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn paused_here_while_cut_off_it_stays_so() {
    let mut scene = Scene::new();
    let (server, mut sent) = scene.cut_off_over_a_change();
    scene.does(Op::Pause);
    let ticket = scene.ticket();
    scene.element(serde_json::json!({ "type": "playing", "playing": false, "position": 81.0, "ticket": ticket }));
    let moved = scene.moved();
    scene.pushes(&server);
    assert_eq!((scene.row(), mirror().session().playing, scene.moved()), (1, false, moved));
    assert!(matches!(ops(&mut sent).last(), Some(Op::Resume { track: 2, playing: false, .. })));
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn what_plays_is_put_back_when_the_queue_lost_it_meanwhile() {
    let mut scene = Scene::new();
    let (mut server, mut sent) = scene.cut_off_over_a_change();
    let moved = scene.moved();
    // Auto swapped it for another, as nothing said it was playing.
    server.queue[1] = track(9);
    (server.queue_version, server.version) = (server.queue_version + 1, 51);
    scene.pushes(&server);
    let playing = mirror().session().current().map(|track| track.id);
    assert_eq!((playing, scene.moved()), (Some(2), moved));
    assert!(matches!(ops(&mut sent).last(), Some(Op::Resume { track: 2, row: Some(_), .. })));
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn what_another_device_asked_is_done_once_the_server_has_put_it_right() {
    let mut scene = Scene::new();
    let (server, _sent) = scene.cut_off_over_a_change();
    let told = scene.urls().len();
    // Next, pressed elsewhere while the server still had track 1.
    let next = Session { version: 51, index: 1, cue: server.cue + 1, position: 0.0, ..server.clone() };
    scene.pushes(&next);
    assert_eq!((scene.row(), scene.urls().len()), (1, told));
    mirror().pending = 0;
    let done = Session { version: 53, index: 2, cue: server.cue + 2, position: 0.0, reached: scene.reached(mirror().said), ..server };
    scene.pushes(&done);
    assert!(scene.given_after(told, "/audio/3", 3 * SECOND));
    // And the same song sought elsewhere is.
    scene.sounds(10.0);
    let moved = scene.moved();
    scene.pushes(&Session { version: 54, cue: done.cue + 1, position: 120.0, ..done });
    assert_eq!((scene.moved(), scene.position().round()), (moved + 1, 120.0));
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn a_place_told_late_is_the_place_it_is_sent_at() {
    let mut scene = Scene::new();
    let (_, mut sent) = scene.cut_off_over_a_change();
    let base = scene.base.clone();
    let posted: Arc<Mutex<usize>> = Arc::default();
    let count = posted.clone();
    scene.answers(move |path| {
        *count.lock().unwrap() += usize::from(path == "/api/session");
        Scene::given(&base, path, &[])
    });
    // Three wait: a place, an end, and the place since, then what puts it
    // all right.
    scene.with(|player| commit(player, Op::Resume { track: 2, index: 1, position: 80.0, playing: true, row: None, played: vec![], over: false }));
    let (outbox, commands) = tokio::sync::mpsc::unbounded_channel();
    while let Ok(sending) = sent.try_recv() {
        let _ = outbox.send(sending);
    }
    scene.with(|player| spawn_forever(send_on(player, commands)));
    scene.waits(SECOND);
    assert_eq!((*posted.lock().unwrap(), mirror().pending), (1, 0), "only the last is worth sending");
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn a_new_render_not_ready_in_time_is_tried_again_while_the_old_one_is_good() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let (old, mut new) = (mix("old", &[1, 2, 3]), mix("new", &[1, 2, 4]));
    new.ways[1].to = 4;
    let ids = |mix: &MixSegment| mix.tracks().into_iter().map(track).collect::<Vec<_>>();
    scene.plays(ids(&old), vec![old.clone()], 0, 10.0);
    assert!(scene.given_after(0, "/stream/old", 3 * SECOND));
    scene.sounds(12.0);
    mirror().clocked.session.mixing = vec![new];
    let told = scene.urls().len();
    let hands = |scene: &Scene| scene.told.0.borrow().iter().filter(|js| js.contains("stellyHandOver(")).count();
    for tries in 1..3 {
        scene.with(|player| hand_over(player, &Scene::render("new", true)));
        assert_eq!(hands(&scene), tries);
        scene.element(serde_json::json!({ "type": "handover-failed" }));
        assert_eq!(scene.urls().len(), told, "it plays on in the old one");
    }
    // Where they part, it is time.
    scene.moves(299.5);
    assert!(scene.given_after(told, "/stream/new", 3 * SECOND));
}

#[test]
fn a_file_held_here_is_left_for_the_line_only_when_it_must_be() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let (old, mut new) = (mix("kept", &[1, 2, 3]), mix("new", &[1, 2, 4]));
    new.ways[1].to = 4;
    scene.keeps(5, std::slice::from_ref(&old));
    scene.plays((1..=3).map(track).collect(), vec![old], 0, 10.0);
    assert!(scene.given_after(0, "mix-kept", 3 * SECOND));
    scene.sounds(12.0);
    mirror().clocked.session.mixing = vec![new];
    let hands = |scene: &Scene| {
        scene.with(|player| hand_over(player, &Scene::render("new", true)));
        scene.told.0.borrow().iter().any(|js| js.contains("stellyHandOver("))
    };
    assert!(!hands(&scene), "it is on its way here too, see `hold_ahead`");
    mirror().streamed = 260.0;
    assert!(hands(&scene), "too late to wait for it");
}

#[test]
fn a_server_started_again_is_followed_though_its_count_starts_over() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=4).map(track).collect(), vec![], 0, 0.0);
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(40.0);
    let (server, mut sent) = scene.joins();
    scene.pushes(&Session { version: 5000, ..server.clone() });
    // A report gets to the new one before the stream is open again.
    scene.with(report_position);
    mirror().outage = true;
    let empty = Session { version: 1, reached: scene.reached(mirror().said), ..Session::default() };
    scene.pushes(&empty);
    let restore = std::iter::from_fn(|| sent.try_recv().ok()).last().unwrap().command;
    assert!(matches!(restore.op, Op::Restore { .. }), "{:?}", restore.op);
    assert_eq!(restore.stamp.unwrap().seen, Some(0), "nothing of this one was taken");
    // It has it now, and another device pauses.
    mirror().pending = 0;
    let (said, mine) = {
        let mirror = mirror();
        (mirror.said, mirror.session().clone())
    };
    let has = Session { version: 2, reached: scene.reached(said), ..mine };
    scene.pushes(&has);
    scene.pushes(&Session { version: 3, playing: false, ..has.clone() });
    assert!(!mirror().session().playing);
    // Or takes the sound.
    scene.pushes(&Session { version: 4, output: Some(8), cue: has.cue + 1, ..has });
    assert!(!mirror().is_output());
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn what_sounds_here_is_told_to_a_server_another_device_gave_a_queue() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=4).map(track).collect(), vec![], 2, 0.0);
    assert!(scene.given_after(0, "/audio/3", 3 * SECOND));
    scene.sounds(40.0);
    let (server, mut sent) = scene.joins();
    scene.pushes(&Session { version: 5000, ..server });
    // Started again: a phone was first, with an older queue, paused, and a
    // report of this one's was heard before the stream was back.
    scene.with(report_position);
    mirror().outage = true;
    let mut reached = scene.reached(mirror().said);
    reached.push(crate::session::Reached { device: 8, run: 1, number: 1 });
    let given = Session { version: 3, queue_version: 2, queue: vec![track(1), track(2)], output: Some(8), playing: false, reached, ..Session::default() };
    let told = scene.moved();
    scene.pushes(&given);
    let said = ops(&mut sent).pop().unwrap();
    assert!(matches!(said, Op::Resume { track: 3, playing: true, over: true, .. }), "{said:?}");
    assert!(mirror().is_output() && mirror().session().playing);
    assert_eq!(scene.moved(), told, "it plays on");
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn what_is_slow_to_make_leaves_a_queue_changed_since() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=4).map(track).collect(), vec![], 0, 0.0);
    let since = scene.with(crate::ui::place::Since::now);
    scene.does(Op::Step { delta: 1 });
    assert!(scene.with(|player| since.holds(player)), "it only played on");
    scene.does(Op::PlayNext { tracks: vec![track(8)], group: None });
    assert!(!scene.with(|player| since.holds(player)), "it would be lost");
    let since = scene.with(crate::ui::place::Since::now);
    scene.does(Op::Step { delta: 2 });
    assert!(scene.with(|player| since.holds(player)), "it has played");
    scene.does(Op::Load { tracks: vec![track(9)], index: 0, group: None, what: None, on: false });
    assert!(!scene.with(|player| since.holds(player)));
    assert!(scene.with(|_| crate::ui::place::said()).is_some());
    // A room gone to, whatever its queue.
    let since = scene.with(crate::ui::place::Since::now);
    scene.with(|player| { let mut room = player.room; room.set(Some(InRoom { id: 3, ..InRoom::default() })) });
    assert!(!scene.with(|player| since.holds(player)));
}

#[test]
fn a_volume_heard_before_the_server_answers_leaves_the_last_queue_in_view() {
    let scene = Scene::new();
    scene.with(|player| {
        set_if_changed(player.queue, vec![track(1)]);
        heard_volume(player, 0.3);
        assert_eq!((player.queue.peek().len(), *player.volume.peek()), (1, Some(0.3)));
    });
}

/// The session's level is taken up before the first sound, with nothing known
/// of this device's yet.
#[test]
fn the_output_takes_the_sessions_level_before_it_has_one_of_its_own() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=2).map(track).collect(), vec![], 0, 0.0);
    scene.with(|player| {
        mirror().local = None;
        let mut session = mirror().session().clone();
        session.volume = Some(0.3);
        session.version += 1;
        let clocked = Clocked::new(session);
        mirror().clocked = clocked;
        follow_volume(player);
        assert_eq!((mirror().local, *player.volume.peek()), (Some(0.3), Some(0.3)));
    });
}

/// The server brings more of what plays while something is on its way: what
/// was put on is still that.
#[test]
fn more_of_what_plays_does_not_send_away_what_is_on_its_way() {
    let radio = |ids: std::ops::Range<i64>| Op::Load { tracks: ids.map(track).collect(), index: 0, group: None, what: Some(crate::session::What::new(crate::session::Kind::Radio, "Lone radio")), on: false };
    for start in [dig(&[7, 8]), radio(7..9)] {
        let scene = Scene::new();
        scene.serves(&[]);
        scene.plays(vec![track(1)], vec![], 0, 0.0);
        scene.does(start);
        let since = scene.with(Since::now);
        let (server, _sent) = scene.joins();
        let queue = server.queue.iter().cloned().chain((20..25).map(track)).collect();
        scene.pushes(&Session { version: 60, queue_version: server.queue_version + 1, queue, ..server });
        assert!(scene.with(|player| since.holds(player)));
        // Something else put on by another device is not that.
        let since = scene.with(Since::now);
        scene.does(radio(30..32));
        assert!(!scene.with(|player| since.holds(player)));
    }
}

fn dig(ids: &[i64]) -> Op {
    let part = |&track: &i64| Part { track, from: 60.0, until: 90.0, why: String::new() };
    Op::Dig { tracks: ids.iter().map(|&id| track(id)).collect(), parts: ids.iter().map(part).collect(), name: "New to you".into(), recipe: crate::api::Recipe::Other }
}

/// The element is given a part and nothing else, sets up the next one's, and
/// plays the track to its end once it is asked for whole.
#[test]
fn a_dig_gives_the_element_the_part_of_each() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=4).map(track).collect(), vec![], 1, 40.0);
    scene.does(dig(&[7, 8]));
    assert!(scene.given_after(0, "/audio/7", 2 * SECOND));
    let given = scene.urls().pop().unwrap();
    assert!(given.contains(", 60, true,") && given.contains("60, 90, true);"), "{given}");
    scene.sounds(60.0);
    scene.waits(SECOND / 2);
    let told = |scene: &Scene, what: &str| scene.told.0.borrow().iter().any(|js| js.contains(what));
    assert!(told(&scene, "stellyQueueNext(\"") && told(&scene, "/audio/8"), "the next one's part is set up");
    // Whole, it is the same file, from its start and with no end but its own.
    scene.does(Op::Whole);
    assert!(told(&scene, "stellyEndsAt(0)") && told(&scene, "stellySeekTo(0."));
    let told_of = mirror().past.iter().any(|(past, _)| past.track == 7);
    assert!(!told_of, "a part is no listen");
    // Back, where the album was.
    scene.does(Op::Back);
    assert!(scene.given_after(1, "/audio/2", 2 * SECOND));
    let row = scene.row();
    assert_eq!((row, mirror().session().playing), (1, true));
    assert!((scene.position() - 40.0).abs() < 2.0);
}

/// Taken up where its part was over, the clock having run on with no app
/// there, or near enough that it would be by the time its file has come.
#[test]
fn a_part_that_is_over_is_heard_again_rather_than_past_its_end() {
    for (at, from) in [(90.0, "60"), (89.5, "60"), (75.0, "75")] {
        let mut scene = Scene::new();
        scene.serves(&[]);
        let parts = vec![Part { track: 7, from: 60.0, until: 90.0, why: String::new() }];
        let session = Session { queue: vec![track(7), track(8)], parts, position: at, output: Some(ME), playing: false, ..Session::default() };
        mirror().clocked = Clocked::new(session);
        scene.with(show);
        assert!(scene.given_after(0, "/audio/7", 2 * SECOND));
        let given = scene.urls().pop().unwrap();
        assert!(given.contains(&format!(", {from}, false,")) && given.contains("60, 90, true);"), "{at}: {given}");
    }
}

#[test]
fn a_track_turned_down_stops_even_when_nothing_follows() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1)], vec![], 0, 0.0);
    scene.does(dig(&[7, 8]));
    scene.with(turn_down);
    let row = scene.row();
    assert_eq!((row, mirror().session().playing), (1, true));
    scene.with(turn_down);
    let row = scene.row();
    assert_eq!((row, mirror().session().playing), (1, false));
}

/// Where the last track was is no place in the one after it, which is not
/// heard yet.
#[test]
fn another_track_is_shown_from_where_it_starts() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1)], vec![], 0, 150.0);
    scene.sounds(150.0);
    scene.does(dig(&[7, 8]));
    let shown = |scene: &Scene| scene.with(|player| place(player).0);
    assert!(shown(&scene) < 1.0);
    // The old one sounds on for a moment.
    scene.moves(151.0);
    assert!(shown(&scene) < 1.0, "{}", shown(&scene));
}

/// The server's word of a dig says only what to come back to: this copy
/// still has it.
#[test]
fn what_a_dig_took_the_place_of_is_kept_here_through_a_push() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=4).map(track).collect(), vec![], 1, 40.0);
    scene.does(dig(&[7, 8]));
    let pushed = { let mirror = mirror(); Session { back: None, version: 90, ..mirror.session().clone() } };
    scene.pushes(&pushed);
    scene.does(Op::Back);
    let ids: Vec<i64> = mirror().session().queue.iter().map(|track| track.id).collect();
    assert_eq!(ids, [1, 2, 3, 4]);
}

#[test]
fn of_two_things_slow_to_come_the_last_asked_for_plays() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=4).map(track).collect(), vec![], 0, 0.0);
    let (first, last) = scene.with(|player| (Since::now(player), Since::now(player)));
    let said = scene.with(|_| crate::ui::place::said());
    assert!(!scene.with(|player| first.holds(player)));
    assert_eq!(scene.with(|_| crate::ui::place::said()), said, "it goes without a word");
    assert!(scene.with(|player| last.holds(player)));
}

/// A list so long that a tap on it asks for the rest, of which the server
/// says nothing.
#[test]
fn a_tap_on_a_long_list_plays_what_is_listed_when_the_rest_does_not_come() {
    let mut scene = Scene::new();
    scene.plays(vec![], vec![], 0, 0.0);
    scene.no_answer();
    let library = scene.with(|_| Library::new());
    let mut listed = Shelf::default();
    listed.tracks = (1..=LIST_CAP as i64).map(track).collect();
    scene.with(|player| {
        let mut shelf = library.shelf;
        shelf.set(Arc::new(listed));
        let blocklist = Blocklist { artists: Signal::new(vec![]), block: Callback::new(|_| {}), unblock: Callback::new(|_| {}), editable: Memo::new(|| false) };
        library.play_from(player, &blocklist, 4);
    });
    scene.waits(SECOND);
    assert!(mirror().session().queue.is_empty(), "the rest may still come");
    scene.waits(3 * SECOND);
    let queued = mirror().session().queue.len();
    assert_eq!((queued, scene.row()), (LIST_CAP, 4));
}

#[test]
fn a_push_from_before_an_answered_command_is_left_out() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays((1..=4).map(track).collect(), vec![], 0, 0.0);
    let (server, _sent) = scene.joins();
    scene.does(Op::Jump { index: 2 });
    let said = {
        let mut mirror = mirror();
        // Carried out, and said so, before its push is here.
        (mirror.pending, mirror.answered) = (0, mirror.said);
        mirror.said
    };
    scene.pushes(&Session { version: 51, reached: scene.reached(said - 1), ..server.clone() });
    assert_eq!(scene.row(), 2);
    scene.pushes(&Session { version: 52, index: 3, reached: scene.reached(said), ..server.clone() });
    assert_eq!(scene.row(), 3);
    // Another place counts for itself.
    enter(&mut mirror(), Whose::Ours, String::new());
    assert_eq!(mirror().answered, 0);
    *OUTBOX.lock().unwrap() = None;
}

#[test]
fn a_session_fetched_slowly_does_not_replace_one_pushed_since() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let old = Session { version: 7, queue: (1..=3).map(track).collect(), queue_version: 1, output: Some(8), ..Session::default() };
    scene.pushes(&old);
    let answer = serde_json::to_string(&old).unwrap();
    scene.answers(move |_| {
        std::thread::sleep(Duration::from_millis(400));
        Some((200, answer.clone()))
    });
    scene.with(|player| spawn_forever(catch_up(player)));
    scene.waits(Duration::from_millis(150));
    // This device has sent nothing: no number of its own to tell by.
    scene.pushes(&Session { version: 8, index: 2, cue: 1, ..old });
    scene.waits(SECOND);
    assert_eq!((scene.row(), mirror().session().version), (2, 8));
}

#[test]
fn what_played_with_the_connection_gone_is_told_once_it_is_back() {
    let mut scene = Scene::new();
    let (server, mut sent) = scene.cut_off_over_a_change();
    let told = scene.urls().len();
    scene.does(Op::Step { delta: 1 });
    assert!(scene.given_after(told, "/audio/3", 3 * SECOND));
    scene.pushes(&server);
    let Some(Op::Resume { played, .. }) = ops(&mut sent).pop() else { panic!("it says where it is") };
    assert_eq!(played.iter().map(|past| (past.track, past.ended)).collect::<Vec<_>>(), [(1, true), (2, false)]);
    assert!(played[0].number < played[1].number && played[0].ago >= played[1].ago);
    // Taken, it is not told another time.
    mirror().pending = 0;
    let said = mirror().said;
    scene.pushes(&Session { version: 60, index: 2, reached: scene.reached(said), ..server.clone() });
    mirror().outage = true;
    scene.pushes(&Session { version: 61, index: 2, reached: scene.reached(said), ..server });
    let Some(Op::Resume { played, .. }) = ops(&mut sent).pop() else { panic!("it says where it is") };
    assert!(played.is_empty(), "{played:?}");
    *OUTBOX.lock().unwrap() = None;
}

/// A set of tracks 1 to 3 in the mix `a`, 100 seconds of it each, then 4 by
/// itself.
fn rehearsing(only: bool, second: f64, into: Option<i64>) -> Op {
    let rehearsal = Rehearsal { set: Some(5), from: None, starts: (0..4).map(|at| (at + 1, at as f64 * 100.0)).collect(), ends: 500.0, only };
    let pieces = vec![piece(&mix("a", &[1, 2, 3])), SetPiece { tracks: vec![track(4)], kind: None }];
    Op::Rehearse { rehearsal, name: "Saturday".into(), pieces, parts: vec![], second, into }
}

/// The first thing heard is what was asked for, however long its render took
/// to be asked about.
#[test]
fn a_rehearsal_starts_where_it_was_asked_the_first_time_too() {
    for (op, at) in [(rehearsing(false, 165.0, None), "165"), (rehearsing(true, 0.0, None), "92"), (rehearsing(false, 0.0, Some(3)), "192")] {
        let mut scene = Scene::new();
        let base = scene.base.clone();
        scene.answers(move |path| {
            std::thread::sleep(SECOND);
            Scene::given(&base, path, &[])
        });
        scene.does(op);
        assert!(scene.given_after(0, "/stream/a", 5 * SECOND));
        let given = scene.urls().pop().unwrap();
        assert!(given.contains(&format!("/stream/a?at={at}.0")) && given.contains("\", 0, true, ") && given.ends_with("undefined, undefined, true);"), "{given}");
        // It says where it is before it sounds.
        let cue = mirror().session().cue;
        scene.moves(0.0);
        assert_eq!(mirror().session().cue, cue);
        assert!((mirror().session().position - at.parse::<f64>().unwrap() % 100.0).abs() < 0.01, "and the screen says so");
        // The stream it is given begins there.
        scene.sounds(2.0);
        assert!((mirror().streamed - at.parse::<f64>().unwrap() - 2.0).abs() < 0.01);
    }
}

/// At the end of each transition the stream is sent to the next, across the
/// cut too, and stops after the last.
#[test]
fn only_the_transitions_are_heard_one_after_the_other() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.does(rehearsing(true, 0.0, None));
    assert!(scene.given_after(0, "/stream/a", 2 * SECOND));
    scene.sounds(0.0);
    scene.moves(8.5);
    scene.moves(15.0);
    assert_eq!((scene.row(), scene.urls().len()), (1, 1), "into the next track, the stream going on");
    scene.moves(16.2);
    assert!(scene.given_after(1, "/stream/a?at=192", 2 * SECOND), "{:?}", scene.urls());
    assert!((scene.position() - 92.0).abs() < 0.5, "{}", scene.position());
    scene.sounds(0.0);
    scene.moves(8.1);
    assert_eq!(scene.row(), 2);
    scene.moves(16.1);
    assert!(scene.given_after(2, "/stream/a?at=292", 2 * SECOND));
    scene.sounds(0.0);
    // Next, pressed anywhere, goes to the next one: there is none after the
    // cut into the last track.
    let next = mirror().session().step_to(1, 92.0);
    assert_eq!(next, None);
    scene.does(Op::Ended { index: 2 });
    assert!(scene.given_after(3, "/audio/4", 2 * SECOND));
    scene.sounds(0.0);
    scene.moves(8.1);
    assert_eq!((scene.row(), mirror().session().playing), (3, false), "over");
}

/// Not rendered there yet, a transition is waited for and that is said, the
/// clock standing still; all of the night plays its tracks as they are.
#[test]
fn a_transition_not_rendered_is_waited_for_out_loud() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for only in [true, false] {
        let mut scene = Scene::new();
        let (base, done) = (scene.base.clone(), Arc::new(AtomicBool::new(false)));
        let is_done = done.clone();
        scene.answers(move |path| match path.starts_with("/api/mix/render/") {
            true => json(200, Scene::render("a", is_done.load(Ordering::SeqCst))),
            false => Scene::given(&base, path, &[]),
        });
        let mut op = rehearsing(only, 0.0, Some(2));
        if let Op::Rehearse { pieces, .. } = &mut op {
            if let Some(GroupKind::Mix(mix)) = &mut pieces[0].kind {
                mix.cues.iter_mut().enumerate().for_each(|(k, cue)| cue.own = Some((k as f64 * 100.0, 1.0)));
            }
        }
        scene.does(op);
        if only {
            scene.waits(3 * SECOND);
            assert_eq!((scene.urls().len(), scene.trouble()), (0, Some(Trouble::Rendering)));
            assert!((scene.position() - 92.0).abs() < 0.01);
            done.store(true, Ordering::SeqCst);
            assert!(scene.given_after(0, "/stream/a?at=92", 4 * SECOND));
            scene.sounds(0.0);
            assert_eq!(scene.trouble(), None);
        } else {
            assert!(scene.given_after(0, "/audio/1\", 92", 2 * SECOND), "{:?}", scene.urls());
            scene.sounds(92.0);
            assert_eq!(scene.trouble(), Some(Trouble::Unmixed { failed: false }));
            // Rendered, the stream takes over from a second of its own.
            done.store(true, Ordering::SeqCst);
            scene.with(|player| spawn_forever(watch_render(player)));
            scene.waits(4 * SECOND);
            let handed = scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyHandOver(")).cloned().expect("handed over");
            assert!(handed.ends_with(", true);"), "{handed}");
            let mark = mirror().standing_in.and_then(|stand_in| stand_in.mark);
            scene.element(serde_json::json!({ "type": "handed", "mark": mark, "begins": 96.0 }));
            scene.moves(1.0);
            let streamed = mirror().streamed;
            assert_eq!((streamed, scene.trouble()), (97.0, None));
        }
    }
}

/// Another place of the same stream, not rendered yet: waited for as at a
/// start, rather than the element left there without a word.
#[test]
fn a_place_not_rendered_yet_is_not_gone_to_in_silence() {
    let mut scene = Scene::new();
    let base = scene.base.clone();
    scene.answers(move |path| match path.starts_with("/api/mix/render/") {
        true => json(200, MixRender { rendered: 120.0, ..Scene::render("a", false) }),
        false => Scene::given(&base, path, &[]),
    });
    scene.does(rehearsing(true, 0.0, None));
    assert!(scene.given_after(0, "/stream/a", 2 * SECOND));
    scene.sounds(0.0);
    scene.does(Op::Step { delta: 1 });
    scene.waits(3 * SECOND);
    assert_eq!(scene.trouble(), Some(Trouble::Rendering));
    assert!(scene.told.0.borrow().iter().any(|js| js.contains("stellyHush")));
    // Back to what is there.
    scene.does(Op::Step { delta: -1 });
    assert!(scene.given_after(1, "/stream/a?at=92", 3 * SECOND));
}

#[test]
fn nothing_rehearsed_is_told_as_played() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.does(rehearsing(false, 0.0, None));
    assert!(scene.given_after(0, "/stream/a", 2 * SECOND));
    scene.sounds(20.0);
    scene.moves(60.0);
    scene.does(Op::Step { delta: 1 });
    assert!(mirror().past.is_empty() && mirror().song.is_none());
}

/// What is offered for a gone track is heard by its part and no further, and
/// what played comes back.
#[test]
fn an_offered_track_is_rehearsed_by_its_part() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1)], vec![], 0, 40.0);
    let parts = vec![Part { track: 7, from: 60.0, until: 90.0, why: String::new() }];
    let pieces = vec![SetPiece { tracks: vec![track(7)], kind: None }];
    scene.does(Op::Rehearse { rehearsal: Rehearsal::default(), name: "t7, for Saturday".into(), pieces, parts, second: 0.0, into: None });
    assert!(scene.given_after(0, "/audio/7", 2 * SECOND));
    let given = scene.urls().pop().unwrap();
    assert!(given.contains(", 60, true,") && given.contains("60, 90, true);"), "{given}");
    scene.sounds(60.0);
    let ticket = scene.ticket();
    scene.element(serde_json::json!({ "type": "ended", "ticket": ticket }));
    assert!(!mirror().session().playing);
    scene.does(Op::Play);
    assert_eq!(scene.position().round(), 60.0, "again from its start");
    scene.does(Op::Back);
    assert_eq!(scene.position().round(), 40.0);
}

/// A set of tracks 1 to 3 in the mix `a`, live, of whose render the server
/// says `from_there` when told where the listener is, and `from_top` when not.
fn live_with(scene: &mut Scene, from_there: MixRender, from_top: MixRender) {
    let base = scene.base.clone();
    scene.answers(move |path| match path.starts_with("/api/mix/render") {
        true => json(200, if path.contains("?at=") { &from_there } else { &from_top }),
        false => Scene::given(&base, path, &[]),
    });
    let mut a = mix("a", &[1, 2, 3]);
    a.cues.iter_mut().enumerate().for_each(|(k, cue)| cue.own = Some((k as f64 * 100.0, 1.0)));
    scene.does(Op::StartSet { playing: Playing::default(), pieces: vec![piece(&a)], at: 0, locked: vec![] });
}

fn rendered(seconds: f64) -> MixRender {
    MixRender { rendered: seconds, ..Scene::render("a", false) }
}

fn handed(scene: &Scene) -> usize {
    scene.told.0.borrow().iter().filter(|js| js.contains("stellyHandOver(")).count()
}

/// Rendered from the listener on and not before, the stream has a part missing
/// that the element would stop at: the track plays itself, and goes on until
/// all before it is there.
#[test]
fn a_track_is_not_left_for_a_stream_with_a_part_missing_before_it() {
    let mut scene = Scene::new();
    live_with(&mut scene, rendered(250.0), rendered(60.0));
    scene.does(Op::Jump { index: 1 });
    assert!(scene.given_after(0, "/audio/2", 3 * SECOND), "{:?}", scene.urls());
    scene.sounds(1.0);
    scene.with(|player| spawn_forever(watch_render(player)));
    scene.waits(4 * SECOND);
    assert_eq!((handed(&scene), scene.urls().len()), (0, 1));
    let base = scene.base.clone();
    scene.answers(move |path| if path.starts_with("/api/mix/render") { json(200, rendered(250.0)) } else { Scene::given(&base, path, &[]) });
    scene.waits(4 * SECOND);
    assert_eq!((handed(&scene), scene.urls().len()), (1, 1));
}

/// The same from within the stream, whose beginning is there: it is not sought
/// in, past the part that is missing.
#[test]
fn a_jump_past_a_part_missing_leaves_the_stream_for_the_track() {
    let mut scene = Scene::new();
    live_with(&mut scene, rendered(90.0), rendered(90.0));
    assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
    scene.sounds(1.0);
    scene.does(Op::Jump { index: 2 });
    assert!(scene.given_after(1, "/audio/3", 3 * SECOND), "{:?}", scene.urls());
    assert!(!scene.told.0.borrow().iter().any(|js| js.contains("stellySeekTo(200")));
}

/// The stream that was to take over did not come: what sounds goes on, and it
/// is tried again.
#[test]
fn a_hand_over_that_stalls_leaves_the_track_playing() {
    let mut scene = Scene::new();
    live_with(&mut scene, rendered(0.0), rendered(0.0));
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(1.0);
    for tries in 1..3 {
        scene.with(|player| stand_down(player, &rendered(90.0)));
        assert_eq!(handed(&scene), tries);
        scene.element(serde_json::json!({ "type": "handover-failed" }));
        assert_eq!((scene.urls().len(), mirror().loading), (1, None));
    }
}

/// Its render gone wrong, a stream ends well before the track's part of it
/// does: the track plays itself from there.
#[test]
fn a_stream_that_ends_short_gives_way_to_the_track() {
    let mut scene = Scene::new();
    live_with(&mut scene, rendered(90.0), rendered(90.0));
    assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
    scene.sounds(40.0);
    let base = scene.base.clone();
    let failed = || MixRender { failed: Some("the disk is full".into()), ..rendered(40.0) };
    scene.answers(move |path| if path.starts_with("/api/mix/render") { json(200, failed()) } else { Scene::given(&base, path, &[]) });
    let ticket = scene.ticket();
    scene.element(serde_json::json!({ "type": "ended", "ticket": ticket }));
    assert!(scene.given_after(1, "/audio/1\", 4", 3 * SECOND), "{:?}", scene.urls());
    assert_eq!(scene.row(), 0);
}

/// Rendered whole, a set is given and sent about as it was.
#[test]
fn a_set_rendered_whole_is_sent_about_in_its_own_stream() {
    let mut scene = Scene::new();
    live_with(&mut scene, Scene::render("a", true), Scene::render("a", true));
    assert!(scene.given_after(0, "/stream/a\"", 3 * SECOND));
    scene.sounds(1.0);
    scene.does(Op::Jump { index: 2 });
    let sought = scene.told.0.borrow().iter().filter(|js| js.contains("stellySeekTo(200")).count();
    assert_eq!((scene.urls().len(), sought), (1, 1));
}

/// A set of tracks 1 to 3 in the mix `a`, started for good.
fn started() -> Op {
    Op::StartSet { playing: Playing { id: 5, name: "Saturday".into(), ..Playing::default() }, pieces: vec![piece(&mix("a", &[1, 2, 3]))], at: 0, locked: vec![] }
}

/// Rehearsed first, the night is given its stream from its top, not the part
/// of it the rehearsal had, wherever that was.
#[test]
fn the_night_does_not_play_on_in_what_its_rehearsal_was_given() {
    for from in [165.0, 1.0] {
        let mut scene = Scene::new();
        scene.serves(&[]);
        scene.does(rehearsing(false, from, None));
        assert!(scene.given_after(0, "/stream/a?at=", 3 * SECOND));
        scene.sounds(0.0);
        scene.does(started());
        assert!(scene.given_after(1, "/stream/a\"", 3 * SECOND), "{from}: {:?}", scene.urls());
        scene.sounds(20.0);
        let (streamed, played) = { let mirror = mirror(); (mirror.streamed, mirror.session().set.as_ref().unwrap().played.clone()) };
        assert_eq!((streamed, played), (20.0, vec![1]), "{from}");
    }
}

/// With only the transitions heard, a track that can't play is gone past into
/// the next, and not back to the transition it can't play.
#[test]
fn a_track_that_cannot_play_does_not_hold_up_the_transitions() {
    let mut scene = Scene::new();
    scene.serves(&[1]);
    let tracks = [1, 2, 4].map(|id| SetPiece { tracks: vec![track(id)], kind: None }).to_vec();
    let rehearsal = Rehearsal { set: Some(5), starts: vec![(1, 0.0), (2, 200.0), (4, 400.0)], ends: 600.0, only: true, ..Rehearsal::default() };
    scene.does(Op::Rehearse { rehearsal, name: "Saturday".into(), pieces: tracks, parts: vec![], second: 0.0, into: None });
    assert!(scene.given_after(0, "/audio/2", 5 * SECOND), "{:?}", scene.urls());
    assert_eq!((scene.row(), scene.position().round()), (1, 0.0));
    assert!(mirror().said < 20, "{} commands", mirror().said);
}

/// A track whose file ends in silence is heard up to where its music does,
/// as long as another, and the cut comes then.
#[test]
fn a_transition_out_of_a_track_that_ends_in_silence_is_heard_to_its_music_end() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let pieces = [1, 2].map(|id| SetPiece { tracks: vec![track(id)], kind: None }).to_vec();
    let rehearsal = Rehearsal { set: Some(5), starts: vec![(1, 0.0), (2, 200.0)], ends: 400.0, only: true, ..Rehearsal::default() };
    signed().heard.insert(1, (0.0, 180.0));
    let base = scene.base.clone();
    signed().keep((1, *scene.player.quality.peek()), (format!("{base}/audio/1"), Some((0.0, 180.0))));
    scene.does(Op::Rehearse { rehearsal, name: "Saturday".into(), pieces, parts: vec![], second: 0.0, into: None });
    assert!(scene.given_after(0, "/audio/1\", 172", 3 * SECOND), "{:?}", scene.urls());
    scene.sounds(172.0);
    let cue = mirror().session().cue;
    for at in [172.5, 176.0, 179.5] {
        scene.moves(at);
    }
    let now = { let mirror = mirror(); (mirror.session().index, mirror.session().cue) };
    assert_eq!((now, scene.urls().len()), ((0, cue), 1), "sent nowhere before it is over");
}

/// How often the element was sent about in the stream it holds.
fn sent_about(scene: &Scene) -> usize {
    scene.told.0.borrow().iter().filter(|js| js.contains("stellySeekTo(")).count()
}

/// Of a render still under way, what is there from the top on is gone about in
/// as if all were: the element keeps the stream it has fetched.
#[test]
fn next_within_what_is_rendered_keeps_the_stream() {
    let mut scene = Scene::new();
    live_with(&mut scene, rendered(250.0), rendered(250.0));
    assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
    scene.sounds(1.0);
    scene.does(Op::Jump { index: 1 });
    scene.waits(SECOND);
    assert_eq!((scene.urls().len(), sent_about(&scene)), (1, 1));
}

/// The same once it was handed over to the render of a queue changed since,
/// and not before that where the old one is not there.
#[test]
fn next_just_after_a_hand_over_keeps_the_stream() {
    for taken in [true, false] {
        let mut scene = Scene::new();
        let base = scene.base.clone();
        scene.answers(move |path| if path.starts_with("/api/mix/render") { json(200, rendered(90.0)) } else { Scene::given(&base, path, &[]) });
        scene.plays((1..=3).map(track).collect(), vec![mix("a", &[1, 2, 3])], 0, 1.0);
        assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
        scene.sounds(1.0);
        mirror().clocked.session.mixing[0].key = "b".into();
        scene.with(|player| hand_over(player, &MixRender { key: "b".into(), stream: "/stream/b".into(), ..rendered(250.0) }));
        assert_eq!(handed(&scene), 1);
        if taken {
            scene.element(serde_json::json!({ "type": "handed", "begins": 0.0 }));
        }
        scene.does(Op::Jump { index: 1 });
        scene.waits(SECOND);
        assert_eq!((scene.urls().len(), sent_about(&scene)), if taken { (1, 1) } else { (2, 0) }, "{taken}");
    }
}

/// The element's word comes late over the start of the next track, in the
/// middle of the transition.
#[test]
fn a_word_late_over_the_next_track_keeps_the_stream() {
    let mut scene = Scene::new();
    live_with(&mut scene, rendered(250.0), rendered(250.0));
    assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
    scene.sounds(98.0);
    scene.does(Op::At { index: 1, position: 2.0 });
    scene.waits(SECOND);
    assert_eq!(scene.urls().len(), 1);
}

/// With the server gone, what was fetched already is what there is to play.
#[test]
fn next_with_the_connection_lost_keeps_the_stream() {
    let mut scene = Scene::new();
    live_with(&mut scene, rendered(250.0), rendered(250.0));
    assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
    scene.sounds(1.0);
    scene.no_answer();
    scene.does(Op::Jump { index: 1 });
    scene.waits(SECOND);
    assert_eq!((scene.urls().len(), sent_about(&scene)), (1, 1));
}

/// Three tracks an hour apart in the mix `key`, as the one a night starts.
fn hours(key: &str, ids: &[i64]) -> MixSegment {
    let mut mix = mix(key, ids);
    for (k, cue) in mix.cues.iter_mut().enumerate() {
        (cue.enters, cue.leaves) = (k as f64 * 3600.0, (k + 1) as f64 * 3600.0);
        cue.swap = cue.swap.map(|_| cue.leaves);
    }
    mix.seconds = ids.len() as f64 * 3600.0;
    mix
}

fn hours_live(scene: &Scene, done: bool) {
    mirror().rehearses = true;
    let base = scene.base.clone();
    scene.answers(move |path| match path.starts_with("/api/mix/render") {
        true => json(200, MixRender { seconds: 10800.0, rendered: 10800.0, done, ..Scene::render("a", done) }),
        false => Scene::given(&base, path, &[]),
    });
    scene.does(Op::StartSet { playing: Playing::default(), pieces: vec![piece(&hours("a", &[1, 2, 3]))], at: 0, locked: vec![] });
}

/// Far into a render that is there whole, the element is given the stream from
/// there: it would read all before it first. Near, and back to where that
/// begins, it is sought in; before it, it is given again.
#[test]
fn a_far_jump_in_a_render_there_whole_begins_there() {
    let mut scene = Scene::new();
    hours_live(&scene, true);
    assert!(scene.given_after(0, "/stream/a\"", 3 * SECOND));
    scene.sounds(1.0);
    scene.does(Op::Jump { index: 1 });
    assert!(scene.given_after(1, "/stream/a?at=3600.", 3 * SECOND), "{:?}", scene.urls());
    scene.sounds(5.0);
    assert!((mirror().streamed - 3605.0).abs() < 0.1, "{}", mirror().streamed);
    scene.does(Op::Seek { position: 60.0 });
    scene.waits(SECOND / 2);
    assert_eq!((scene.urls().len(), sent_about(&scene)), (2, 1));
    assert!(scene.told.0.borrow().iter().any(|js| js.contains("stellySeekTo(60") || js.contains("stellySeekTo(59.9")), "in its own time");
    scene.moves(60.0);
    scene.does(Op::Jump { index: 0 });
    assert!(scene.given_after(2, "/stream/a\"", 3 * SECOND), "{:?}", scene.urls());
}

/// One still under way is sought in as far as it is there.
#[test]
fn a_far_jump_in_a_render_under_way_stays_in_the_stream() {
    let mut scene = Scene::new();
    hours_live(&scene, false);
    assert!(scene.given_after(0, "/stream/a\"", 3 * SECOND));
    scene.sounds(1.0);
    scene.does(Op::Jump { index: 1 });
    scene.waits(SECOND);
    assert_eq!((scene.urls().len(), sent_about(&scene)), (1, 1));
}

/// The night changed after a far jump: the new render takes over from where
/// the element is, its own stream begun there too, and what it says from then
/// on is read from there.
#[test]
fn a_hand_over_after_a_far_jump_keeps_the_place() {
    let mut scene = Scene::new();
    mirror().rehearses = true;
    let base = scene.base.clone();
    scene.answers(move |path| match path.starts_with("/api/mix/render") {
        true => json(200, MixRender { seconds: 10800.0, rendered: 10800.0, ..Scene::render("a", true) }),
        false => Scene::given(&base, path, &[]),
    });
    scene.plays((1..=3).map(track).collect(), vec![hours("a", &[1, 2, 3])], 1, 100.0);
    assert!(scene.given_after(0, "/stream/a?at=3700.", 3 * SECOND), "{:?}", scene.urls());
    scene.sounds(2.0);
    mirror().clocked.session.mixing[0].key = "b".into();
    let new = |done| MixRender { seconds: 10800.0, rendered: 10800.0, ..Scene::render("b", done) };
    scene.with(|player| hand_over(player, &new(true)));
    let told = scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyHandOver(")).cloned().expect("handed over");
    assert!(told.contains(", 3700") && told.ends_with("1, undefined, true);"), "{told}");
    scene.moves(6.0);
    let streamed = || mirror().streamed;
    assert!((streamed() - 3706.0).abs() < 0.1, "still the old one's: {}", streamed());
    scene.element(serde_json::json!({ "type": "handed", "begins": 3706.0 }));
    scene.moves(2.0);
    assert!((streamed() - 3708.0).abs() < 0.1, "{}", streamed());
    assert_eq!(scene.urls().len(), 1);
}

/// A night to end after the track playing: that is heard to its own end, out of
/// the stream that would mix the next one in, and then nothing.
#[test]
fn the_track_the_night_ends_after_plays_out_by_itself() {
    let mut scene = Scene::new();
    live_with(&mut scene, Scene::render("a", true), Scene::render("a", true));
    assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
    scene.sounds(20.0);
    scene.with(|player| spawn_forever(watch_render(player)));
    scene.does(Op::EndNight { when: crate::session::Ends::AfterThis });
    scene.waits(SECOND);
    let told = scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyHandOver(")).cloned().expect("handed over to the track");
    assert!(told.contains("/audio/1") && told.contains(", 0, 1, "), "{told}");
    let mark = mirror().playing_out.unwrap().mark;
    scene.element(serde_json::json!({ "type": "handed", "mark": mark, "begins": 0.0 }));
    // Past where the next one comes in, it is still the one.
    scene.moves(130.0);
    assert_eq!((scene.row(), mirror().heard), (0, 130.0));
    scene.waits(4 * SECOND);
    assert_eq!((handed(&scene), scene.urls().len()), (1, 1), "nor is it given back to the stream");
    let ticket = scene.ticket();
    scene.element(serde_json::json!({ "type": "ended", "ticket": ticket }));
    let session = mirror().session().clone();
    assert_eq!((session.index, session.playing, session.set.unwrap().ended), (0, false, true));
}

/// Thought better of, the stream takes over again.
#[test]
fn a_night_that_goes_on_after_all_is_mixed_again() {
    let mut scene = Scene::new();
    live_with(&mut scene, Scene::render("a", true), Scene::render("a", true));
    assert!(scene.given_after(0, "/stream/a", 3 * SECOND));
    scene.sounds(20.0);
    scene.with(|player| spawn_forever(watch_render(player)));
    scene.does(Op::EndNight { when: crate::session::Ends::AfterThis });
    scene.waits(SECOND);
    // It did not come in time: the stream plays on, and it is tried again.
    scene.element(serde_json::json!({ "type": "handover-failed" }));
    assert_eq!((scene.urls().len(), mirror().loading), (1, None));
    scene.waits(4 * SECOND);
    let mark = mirror().playing_out.expect("tried again").mark;
    scene.element(serde_json::json!({ "type": "handed", "mark": mark, "begins": 0.0 }));
    scene.moves(30.0);
    scene.does(Op::EndNight { when: crate::session::Ends::AsPlanned });
    scene.waits(4 * SECOND);
    let told = scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyHandOver(")).cloned().unwrap();
    assert!(told.contains("/stream/a"), "{told}");
}

/// Playing alone, nothing done reaches the night, and none of its sound comes.
#[test]
fn what_is_played_on_this_device_alone_is_in_a_session_of_its_own() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let night = Session { queue: vec![track(1), track(2)], output: Some(9), playing: true, set: Some(Playing { name: "Friday".into(), ..Playing::default() }), ..Session::default() };
    mirror().clocked = Clocked::new(night.clone());
    mirror().nights = true;
    mirror().shared = true;
    scene.with(show);
    assert!(scene.with(may_go_alone));
    let load = Op::Load { tracks: vec![track(5)], index: 0, group: None, what: None, on: false };
    let (outbox, mut sent) = tokio::sync::mpsc::unbounded_channel();
    *OUTBOX.lock().unwrap() = Some(outbox);
    scene.with(|player| go_alone(player, vec![load]));
    let sending = sent.try_recv().unwrap();
    assert_eq!((sending.whose, sending.command.op.clone()), (Whose::Alone, Op::Load { tracks: vec![track(5)], index: 0, group: None, what: None, on: false }));
    assert!(scene.given_after(0, "/audio/5", 3 * SECOND), "it sounds here");
    // A server that would take it for everyone's: back at once.
    let update = Update { you: ME, same_queue: false, splice: None, may: May::All, digs: true, rehearses: true, nights: false, session: night };
    scene.with(|player| receive(player, update));
    assert_eq!(mirror().whose, Whose::Ours);
    while let Ok(sending) = sent.try_recv() {
        assert!(sending.whose == Whose::Alone, "only its own sound was stopped: {:?}", sending.command.op);
    }
    *OUTBOX.lock().unwrap() = None;
}

/// Far into the night with the connection lost, the file held here takes over
/// where the night is, not as far into it as the stream it was given.
#[test]
fn a_night_begun_far_in_goes_on_there_from_the_file_held_here() {
    let mut scene = Scene::new();
    let mix = hours("far", &[1, 2, 3]);
    scene.keeps(7, std::slice::from_ref(&mix));
    let base = scene.base.clone();
    scene.answers(move |path| match path.starts_with("/api/mix/render") {
        true => json(200, MixRender { seconds: 10800.0, rendered: 10800.0, ..Scene::render("far", true) }),
        false => Scene::given(&base, path, &[]),
    });
    scene.plays((1..=3).map(track).collect(), vec![mix], 1, 100.0);
    assert!(scene.given_after(0, "/mix-far?at=3700.", 3 * SECOND), "{:?}", scene.urls());
    scene.sounds(2.0);
    scene.no_answer();
    mirror().outage = true;
    scene.with(trouble::move_here);
    let told = scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyHandOver(")).cloned().expect("handed over");
    assert!(told.contains("mix-far") && told.contains(", 3700") && told.ends_with(", 1, undefined, true);"), "{told}");
}

/// A server from before `?at=` sends its stream from the top whatever it is
/// asked: far into it the element is sought, and is never told that what it
/// was given begins there.
#[test]
fn a_far_jump_on_an_older_server_is_sought_in_the_whole_stream() {
    let mut scene = Scene::new();
    hours_live(&scene, true);
    mirror().rehearses = false;
    assert!(scene.given_after(0, "/stream/a\"", 3 * SECOND));
    scene.sounds(1.0);
    scene.does(Op::Jump { index: 1 });
    scene.waits(SECOND);
    assert_eq!((scene.urls().len(), sent_about(&scene), mirror().begins), (1, 1, 0.0), "{:?}", scene.urls());
    // Nor begun far in, as a night late is.
    drop(scene);
    let mut scene = Scene::new();
    let base = scene.base.clone();
    scene.answers(move |path| match path.starts_with("/api/mix/render") {
        true => json(200, MixRender { seconds: 10800.0, rendered: 10800.0, ..Scene::render("a", true) }),
        false => Scene::given(&base, path, &[]),
    });
    scene.plays((1..=3).map(track).collect(), vec![hours("a", &[1, 2, 3])], 1, 100.0);
    assert!(scene.given_after(0, "/stream/a\", 3700", 3 * SECOND), "{:?}", scene.urls());
    assert_eq!(mirror().begins, 0.0);
    scene.sounds(3701.0);
    mirror().clocked.session.mixing[0].key = "b".into();
    let new = MixRender { seconds: 10800.0, rendered: 10800.0, ..Scene::render("b", true) };
    scene.with(|player| hand_over(player, &new));
    let told = scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyHandOver(")).cloned().expect("handed over");
    assert!(told.ends_with(", 0, 1, undefined, false);"), "{told}");
}

/// The next song, where it comes from elsewhere than what plays, is set up
/// ahead in a second element, which goes on to it by itself: not when the
/// night ends after this one.
#[test]
fn nothing_is_set_up_after_the_track_the_night_ends_after() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let pieces = vec![SetPiece { tracks: vec![track(1)], kind: None }, SetPiece { tracks: vec![track(2)], kind: None }];
    scene.does(Op::StartSet { playing: Playing::default(), pieces, at: 0, locked: vec![] });
    mirror().clocked.session.mixed = true;
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(20.0);
    scene.with(follow);
    let set_up = |scene: &Scene| scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyQueueNext(")).cloned().unwrap_or_default();
    scene.waits(SECOND);
    assert!(set_up(&scene).contains("/audio/2"), "{}", set_up(&scene));
    scene.does(Op::EndNight { when: crate::session::Ends::AfterThis });
    scene.waits(SECOND);
    assert!(!set_up(&scene).contains("/audio/"), "{}", set_up(&scene));
    // Thought better of, it is again.
    scene.does(Op::EndNight { when: crate::session::Ends::AsPlanned });
    scene.waits(SECOND);
    assert!(set_up(&scene).contains("/audio/2"), "{}", set_up(&scene));
}

/// Mixing left on, by an older app or a night that was steered, does not go on
/// to what is put on after: everyday music plays as it is.
#[test]
fn what_is_put_on_after_a_mixed_queue_plays_as_it_is() {
    let scene = Scene::new();
    scene.serves(&[]);
    let what = || crate::session::What::new(crate::session::Kind::Likes, "Liked tracks");
    let (outbox, mut sent) = tokio::sync::mpsc::unbounded_channel();
    for mixed in [true, false] {
        scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
        mirror().shared = true;
        mirror().clocked.session.mixed = mixed;
        *OUTBOX.lock().unwrap() = Some(outbox.clone());
        scene.with(|player| play_list(player, vec![track(5), track(6)], 0, what()));
        let now = mirror().session().clone();
        assert_eq!((now.mixed, now.queue[0].id), (false, 5));
        let off = ops(&mut sent).contains(&Op::Mixed { on: false });
        assert_eq!(off, mixed, "said only when it is on");
        *OUTBOX.lock().unwrap() = None;
    }
}

/// Gone alone, what is put on there is on its way when the session is first
/// heard of: as it was left the last time, which is not what plays.
#[test]
fn what_was_left_alone_last_time_does_not_come_over_what_is_put_on() {
    let scene = Scene::new();
    scene.serves(&[]);
    mirror().shared = true;
    let load = Op::Load { tracks: vec![track(5)], index: 0, group: None, what: None, on: false };
    let (outbox, mut sent) = tokio::sync::mpsc::unbounded_channel();
    *OUTBOX.lock().unwrap() = Some(outbox);
    scene.with(|player| go_alone(player, vec![load]));
    let left = Session { queue: vec![track(1), track(2)], version: 9, queue_version: 3, ..Session::default() };
    let word = |session: Session| Update { you: ME, same_queue: false, splice: None, may: May::All, digs: true, rehearses: true, nights: true, session };
    scene.with(|player| receive(player, word(left.clone())));
    let queue = || mirror().session().queue.iter().map(|track| track.id).collect::<Vec<_>>();
    assert_eq!(queue(), vec![5]);
    // The server's word once it has it.
    let sending = sent.try_recv().unwrap();
    let mut done = Clocked::new(left);
    let stamp = sending.command.stamp.expect("numbered");
    assert!(done.session.reaches(ME, &stamp));
    done.apply(sending.command.op, 3, ME).unwrap();
    mirror().pending = 0;
    let after = done.snapshot();
    assert_eq!(after.queue.len(), 1);
    scene.with(|player| receive(player, word(after)));
    assert_eq!(queue(), vec![5]);
    *OUTBOX.lock().unwrap() = None;
}

/// The device a night plays on is out of reach: play and next are asked about
/// here rather than sent to nobody, and *Play on this phone* goes on from where
/// the clock is.
#[test]
fn a_night_out_of_reach_is_asked_about_and_goes_on_here() {
    const OTHER: i64 = ME + 1;
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    let (outbox, mut sent) = tokio::sync::mpsc::unbounded_channel();
    let mut night = Session { version: 9, output: Some(OTHER), ..mirror().session().clone() };
    night.set = Some(Playing { name: "Friday".into(), ..Playing::default() });
    (night.position, night.playing) = (30.0, true);
    night.away = Some(crate::session::Away { name: "computer".into(), ..Default::default() });
    mirror().shared = true;
    mirror().outage = false;
    let word = |session: Session| Update { you: ME, same_queue: false, splice: None, may: May::All, digs: true, rehearses: true, nights: true, session };
    scene.with(|player| receive(player, word(night.clone())));
    *OUTBOX.lock().unwrap() = Some(outbox);
    let said = |scene: &Scene| scene.with(|player| player.away.peek().as_ref().map(super::super::away::words));
    assert_eq!(said(&scene).as_deref(), Some("“computer” is not connected"));
    for press in [toggle as fn(Player), |player| step(player, 1)] {
        scene.with(press);
        assert!(scene.with(|_| std::mem::take(&mut *super::super::away::ASKED.write())), "asked");
        assert!(ops(&mut sent).is_empty(), "nothing is done yet");
    }
    scene.with(|player| resume_on(player, ME));
    assert_eq!(ops(&mut sent), [Op::Output { device_id: Some(ME) }]);
    assert_eq!(said(&scene), None);
    let now = mirror().session().clone();
    assert_eq!((now.output, now.playing, now.position.round()), (Some(ME), true, 30.0));
    *OUTBOX.lock().unwrap() = None;
}

/// Over, the night is back at the start of its last track, here too: the
/// element's last word was of its end.
#[test]
fn a_night_that_is_over_shows_the_start_of_its_last_track() {
    let mut scene = Scene::new();
    scene.serves(&[]);
    let pieces = vec![SetPiece { tracks: vec![track(1)], kind: None }, SetPiece { tracks: vec![track(2)], kind: None }];
    scene.does(Op::StartSet { playing: Playing::default(), pieces, at: 0, locked: vec![] });
    assert!(scene.given_after(0, "/audio/1", 3 * SECOND));
    scene.sounds(99.0);
    scene.does(Op::EndNight { when: crate::session::Ends::AfterThis });
    let shown = |scene: &Scene| scene.with(|player| player.position.peek().0);
    assert_eq!(shown(&scene), 99.0);
    let ticket = scene.ticket();
    scene.element(serde_json::json!({ "type": "ended", "ticket": ticket }));
    let now = mirror().session().clone();
    assert_eq!((now.playing, now.position), (false, 0.0));
    assert_eq!(shown(&scene), 0.0);
    scene.moves(100.0);
    assert_eq!(shown(&scene), 0.0);
}

/// Asleep for ten minutes or more with music on, it does not go on as it
/// wakes, nor say it plays when the server is there again; and says why.
#[test]
fn what_played_as_the_machine_slept_is_paused_when_it_wakes() {
    let scene = Scene::new();
    scene.serves(&[]);
    scene.plays(vec![track(1), track(2)], vec![], 0, 0.0);
    scene.sounds(40.0);
    mirror().shared = true;
    let (outbox, mut sent) = tokio::sync::mpsc::unbounded_channel();
    *OUTBOX.lock().unwrap() = Some(outbox);
    let slept = |passed: f64| scene.element(serde_json::json!({ "type": "slept", "since": 1000.0, "passed": passed }));
    slept(1.0);
    assert!(mirror().session().playing, "only the clock was put right");
    slept(700.0);
    let away = Some(Trouble::Slept { since: 1000 });
    let paused = Op::Report { index: 0, playing: false, position: 40.0, trouble: away.clone() };
    assert_eq!(ops(&mut sent), [paused]);
    assert_eq!(*scene.player.trouble.peek(), away);
    // What the element said before it heard of it changes nothing.
    mirror().reported = None;
    scene.moves(41.0);
    assert!(ops(&mut sent).is_empty() && !mirror().session().playing);
    // The server, that thought it played on or had let go of it.
    let known = vec![crate::session::Reached { device: ME, run: *RUN, number: 90 }];
    for (output, reached) in [(Some(ME), vec![]), (Some(ME), known.clone()), (None, known)] {
        let theirs = Session { version: 90, output, reached, playing: output.is_some(), trouble: None, position: 700.0, ..mirror().session().clone() };
        mirror().outage = true;
        mirror().pending = 0;
        let word = Update { you: ME, same_queue: false, splice: None, may: May::All, digs: true, rehearses: true, nights: true, session: theirs };
        scene.with(|player| receive(player, word));
        assert!(!mirror().session().playing);
        assert_eq!(*scene.player.trouble.peek(), away);
        assert!(ops(&mut sent).iter().all(|op| !matches!(op, Op::Resume { playing: true, .. } | Op::Report { playing: true, .. })));
    }
    scene.does(Op::Play);
    assert_eq!(*scene.player.trouble.peek(), None);
    *OUTBOX.lock().unwrap() = None;
}

/// On a computer never played on, the slider has a level to show and to change
/// before any sound, and it is that sound's.
#[test]
fn the_first_sound_ever_has_a_level_before_it_plays() {
    assert!(transport_script(None).contains(&format!("window.stellyLevel = {FIRST_LEVEL};")));
    assert!(transport_script(Some(0.0)).contains("window.stellyLevel = 0;"), "left muted");
}

/// Unmuting goes back to the level from before, however it was muted, and never
/// to full: the level is kept in a file, for the app may be started again
/// meanwhile.
#[test]
fn unmuting_goes_back_to_the_level_from_before() {
    let scene = Scene::new();
    let turned = || scene.told.0.borrow().iter().rev().find(|js| js.contains("stellyVolume(")).cloned().unwrap_or_default();
    let kept = || crate::ui::prefs::Prefs::load().unmuted;
    scene.with(|player| mute(player, 0.0));
    assert!(turned().contains(&format!("({FIRST_LEVEL})")), "none known: {}", turned());
    scene.with(|player| heard_volume(player, 0.3));
    scene.with(|player| mute(player, 0.3));
    assert!(turned().contains("(0)") && kept() == Some(0.3));
    scene.with(|player| mute(player, 0.0));
    assert!(turned().contains("(0.3)"), "{}", turned());
    // The slider drawn down to nothing.
    scene.with(|player| {
        heard_volume(player, 0.6);
        turn_volume(0.0);
        let_go_volume(player, 0.0);
    });
    assert_eq!(kept(), Some(0.6));
    // The wheel turned down to nothing and on, from where it began.
    scene.with(|player| {
        heard_volume(player, 0.3);
        let mut wheeled = None;
        for _ in 0..8 {
            wheel_volume(player, &mut wheeled, false);
        }
        assert_eq!(*player.volume.peek(), Some(0.0));
    });
    assert_eq!(kept(), Some(0.3));
}
