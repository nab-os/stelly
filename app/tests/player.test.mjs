// player.js on an <audio> that is not one: what it tells Rust, and what it
// does to the element. Run by player_js.rs.

import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const script = readFileSync(new URL("../assets/player.js", import.meta.url), "utf8");

class Audio {
  constructor() {
    Object.assign(this, { listeners: {}, src: "", time: 0, paused: true, ended: false, duration: NaN, level: 1, muted: false, readyState: 0 });
    this.seekable = { length: 0 };
    this.buffered = { length: 0 };
  }
  // Given what it has already, WebKitGTK takes it for not given, and the next
  // sound for the system's to choose the level of.
  get volume() { return this.level; }
  set volume(level) {
    if (level !== this.level) this.own = true;
    this.level = level;
    this.fire("volumechange");
  }
  // The level the system has for music programs, given to a sound with none.
  sounds(remembered) {
    if (!this.own) this.level = remembered;
    this.fire("volumechange");
    return this.level;
  }
  addEventListener(name, listener) { this.listeners[name] = listener; }
  removeEventListener(name) { delete this.listeners[name]; }
  fire(name) { this.listeners[name]?.(); }
  get currentTime() { return this.time; }
  // Before it can seek, WebKitGTK lands on 0.
  set currentTime(at) { this.time = this.seekable.length ? at : 0; }
  ready(seconds) { this.readyState = 4; this.duration = seconds; this.seekable = { length: 1, start: () => 0, end: () => seconds }; }
  play() { this.paused = false; this.fire("play"); return Promise.resolve(); }
  pause() { if (!this.paused) { this.paused = true; this.fire("pause"); } }
  removeAttribute() { this.src = ""; }
  load() {}
}

// The script started, its clock turned by hand.
async function started(t, left) {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] });
  let now = 0, wall = 1_800_000_000_000;
  const audio = new Audio(), others = [], sent = [], keys = {}, window = left === undefined ? {} : { stellyLevel: left };
  const globals = {
    window,
    document: { getElementById: () => audio, createElement: () => others[others.push(new Audio()) - 1] },
    navigator: { mediaSession: { setActionHandler: (name, handler) => (keys[name] = handler), setPositionState: (state) => (window.state = state) } },
    dioxus: { send: (message) => sent.push(message) },
    performance: { now: () => now },
    Date: { now: () => wall },
  };
  new Function(...Object.keys(globals), script)(...Object.values(globals));
  await Promise.resolve();
  const passes = async (seconds) => {
    for (let tenth = 0; tenth < seconds * 10; tenth++) {
      now += 100;
      wall += 100;
      t.mock.timers.tick(100);
      await Promise.resolve();
    }
  };
  const said = (type) => sent.filter((message) => message.type === type);
  // The machine asleep, its own clock with it, but not the wall's.
  const sleeps = (seconds) => (wall += seconds * 1000);
  return { audio, others, window, keys, said, passes, sleeps };
}

test("an element that stands still says so for as long as it does, paused or not, and whether more comes", async (t) => {
  const { audio, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 0, true, 4);
  await passes(2);
  assert.equal(said("silent").length, 0);
  await passes(8);
  assert.ok(said("silent").length >= 4, `${said("silent").length} times`);
  assert.deepEqual(said("silent").at(-1), { type: "silent", ticket: 4, src: "http://x/a", comes: false });
  audio.pause();
  const before = said("silent").length;
  Object.assign(audio, { readyState: 1, buffered: { length: 1, start: () => 0, end: () => 12 } });
  await passes(2);
  assert.ok(said("silent").length > before);
  assert.equal(said("silent").at(-1).comes, true);
  audio.play();
  const paused = said("silent").length;
  await passes(2);
  assert.equal(said("silent").length, paused, "started again, it is given the time to");
  window.stellyHush();
  const held = said("silent").length;
  await passes(5);
  assert.equal(said("silent").length, held, "it holds nothing, which Rust knows");
});

test("a song that can't be sought in yet is waited for, not started from its top", async (t) => {
  const { audio, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 60, true, 1);
  await passes(8);
  assert.ok(audio.paused);
  assert.ok(said("silent").length >= 2, "and that is said");
  audio.ready(200);
  await passes(0.2);
  assert.ok(!audio.paused && Math.abs(audio.time - 68) < 0.5, `at ${audio.time}`);
});

test("where it can seek and what it has are not asked before the file has answered", async (t) => {
  const { audio, window, passes } = await started(t);
  let early = 0;
  const asked = (value) => ({ get: () => { if (audio.readyState === 0) early++; return value(); }, configurable: true });
  const length = () => (audio.readyState ? { length: 1, start: () => 0, end: () => 200 } : { length: 0 });
  Object.defineProperty(audio, "seekable", asked(length));
  Object.defineProperty(audio, "buffered", asked(length));
  window.stellyPlayUrl("http://x/a", 60, true, 1);
  // The stand-in itself looks, to place it.
  early = 0;
  await passes(3);
  assert.equal(early, 0, "WebKitGTK would then have it 0 seconds long for good");
  Object.assign(audio, { readyState: 4, duration: 200 });
  await passes(0.2);
  assert.ok(!audio.paused);
});

test("a play key on an element that holds nothing is a wish, not a sound", async (t) => {
  const { audio, window, keys, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 0, true, 1);
  await passes(0.1);
  window.stellyHush();
  const before = said("playing").length;
  keys.play();
  await passes(0.1);
  assert.ok(audio.paused);
  assert.equal(said("playing").length, before);
  assert.deepEqual(said("transport"), [{ type: "transport", action: "play" }]);
});

test("time moving on is told from a jump and from standing still", async (t) => {
  const { audio, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 0, true, 1);
  audio.ready(200);
  const reports = async (at) => {
    await passes(0.6);
    audio.currentTime = at;
    audio.fire("timeupdate");
    return said("time").at(-1).moves;
  };
  assert.equal(await reports(0), false);
  assert.equal(await reports(0.6), true);
  assert.equal(await reports(0.6), false);
  assert.equal(await reports(90), false);
  assert.equal(await reports(90.6), true);
});

test("time moving on is known however seldom it is reported, as in the background", async (t) => {
  const { audio, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 60, true, 1);
  audio.ready(300);
  await passes(0.2);
  const reports = async (after, at) => {
    await passes(after);
    audio.currentTime = at;
    audio.fire("timeupdate");
    return said("time").at(-1).moves;
  };
  assert.equal(await reports(0.6, 60.6), false, "sent there");
  assert.equal(await reports(10, 70.6), true);
  assert.equal(await reports(10, 70.6), false);
  window.stellySeekTo(75);
  assert.equal(await reports(10, 75), false);
});

test("a pause key with nothing playing is passed on, and an end is no pause", async (t) => {
  const { audio, window, keys, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 0, true, 1);
  await passes(0.1);
  audio.ended = true;
  audio.pause();
  assert.equal(said("playing").filter((message) => !message.playing).length, 0);
  audio.ended = false;
  window.stellyHush();
  keys.pause();
  assert.deepEqual(said("transport"), [{ type: "transport", action: "pause" }]);
});

test("a part is heard from its start however late the file, and stops where it ends", async (t) => {
  const { audio, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 60, true, 1, undefined, 60, 90, true);
  await passes(4);
  assert.ok(audio.paused, "nothing of its beginning meanwhile");
  audio.ready(200);
  await passes(0.2);
  assert.ok(!audio.paused && audio.time === 60, `at ${audio.time}`);
  // Heard whole after all, its end is the file's.
  window.stellyEndsAt(0);
  audio.time = 95;
  audio.fire("timeupdate");
  assert.equal(said("ended").length, 0);
  window.stellyEndsAt(90);
  audio.fire("timeupdate");
  assert.equal(said("ended").length, 1);
});

test("a part that is over stops there, whether anything follows or not", async (t) => {
  const { audio, window, keys, said, passes } = await started(t);
  const over = async () => {
    window.stellyPlayUrl("http://x/a", 60, true, 1, undefined, 60, 90, true);
    audio.ready(200);
    await passes(0.2);
    audio.time = 90.1;
    audio.fire("timeupdate");
  };
  await over();
  assert.equal(said("ended").length, 1);
  assert.ok(audio.paused, "the song does not go on");
  assert.ok(!said("playing").some((message) => !message.playing), "nobody paused it");
  audio.fire("timeupdate");
  assert.equal(said("ended").length, 1, "said once");
  // Played from outside the app, it is Rust's to say from where.
  keys.play();
  assert.ok(audio.paused);
  assert.deepEqual(said("transport"), [{ type: "transport", action: "play" }]);
  window.stellySeekTo(60);
  window.stellyResume();
  audio.time = 90.1;
  audio.fire("timeupdate");
  assert.equal(said("ended").length, 2, "again, it ends again");
  // Not sent back first: a song whose music is over, with more put next since.
  window.stellyResume();
  audio.fire("timeupdate");
  assert.equal(said("ended").length, 3);
  assert.ok(audio.paused);
  // The next one set up, and not come yet.
  await over();
  window.stellyQueueNext("http://x/b", 30, 7, 60, true);
  audio.time = 90.1;
  audio.fire("timeupdate");
  assert.ok(audio.paused);
});

test("the system's controls have the part, and nothing around it", async (t) => {
  const { audio, window, keys, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 60, true, 1, undefined, 60, 90, true);
  audio.ready(200);
  await passes(0.2);
  assert.deepEqual(window.state, { duration: 30, playbackRate: 1, position: 0 });
  keys.seekto({ seekTime: 12 });
  keys.seekto({ seekTime: 150 });
  assert.deepEqual(said("transport").map((message) => message.position), [72, 90]);
  // Heard whole, it is the track again.
  window.stellyEndsAt(0);
  assert.equal(window.state, undefined);
  keys.seekto({ seekTime: 12 });
  assert.equal(said("transport").at(-1).position, 12);
});

// A place in a stream still being rendered is not come to by reading up to it:
// the stream is asked for from there on.
test("a track playing in place of a rehearsed stream gives way to the stream from there on", async (t) => {
  const { audio, others, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/track", 10, true, 1, 1, undefined, undefined, true);
  audio.ready(200);
  await passes(1);
  // The track's own second is the stream's 1000 more.
  window.stellyHandOver("http://x/stream", 1190, 1000, 1, 2, true);
  const [next] = others;
  assert.equal(next.src, "http://x/stream?at=1014.000");
  next.ready(500);
  next.buffered = { length: 1, start: () => 0, end: () => 30 };
  next.fire("canplaythrough");
  audio.time = 14.2;
  await passes(0.3);
  assert.ok(Math.abs(next.time - 0.2) < 0.01, `${next.time}`);
  next.time += 0.1;
  await passes(1);
  assert.deepEqual(said("handed"), [{ type: "handed", mark: 2, begins: 1014 }]);
  assert.equal(audio.src, "");
});

// One that will not move is not given the sound, however it says it plays:
// what sounds goes on, and one long to come is sent on to where that is by
// then.
test("a stream takes over once it moves, unheard until then, and where the other one is", async (t) => {
  for (const comes of ["at once", "late", "never"]) {
    const { audio, others, window, said, passes } = await started(t);
    window.stellyPlayUrl("http://x/track", 0, true, 1, 1);
    audio.ready(200);
    window.stellyHandOver("http://x/stream", 100, 0, 1, 2);
    const [next] = others;
    next.ready(500);
    next.buffered = { length: 1, start: () => 0, end: () => 300 };
    next.fire("canplaythrough");
    audio.time = 4.1;
    await passes(0.3);
    assert.deepEqual([next.muted, next.paused, audio.paused, said("handed").length], [true, false, false, 0], comes);
    if (comes === "late") {
      audio.time = 7.1;
      next.time += 0.1;
      await passes(0.1);
      assert.deepEqual([said("handed").length, next.time], [0, 7.1], "3 seconds behind: sent on, still unheard");
    }
    if (comes === "never") audio.time = 100.1;
    else next.time += 0.1;
    await passes(1);
    const [handed, failed] = [said("handed").length, said("handover-failed").length];
    assert.deepEqual([handed, failed, audio.paused], comes === "never" ? [0, 1, false] : [1, 0, true], comes);
    if (comes !== "never") assert.equal(next.muted, false);
    t.mock.timers.reset();
  }
});

test("a pause while a stream is about to take over stays a pause", async (t) => {
  const { audio, others, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/track", 0, true, 1, 1);
  audio.ready(200);
  window.stellyHandOver("http://x/stream", 100, 0, 1, 2);
  const [next] = others;
  next.ready(500);
  next.buffered = { length: 1, start: () => 0, end: () => 300 };
  next.fire("canplaythrough");
  audio.time = 4.1;
  await passes(0.3);
  audio.pause();
  next.time += 0.1;
  await passes(1);
  assert.deepEqual([next.paused, said("handed").length], [true, 0]);
  audio.play();
  await passes(0.5);
  next.time += 0.1;
  await passes(1);
  assert.equal(said("handed").length, 1);
});

test("ten minutes asleep are said before anything else is, and not of a song that went on", async (t) => {
  const { audio, others, window, said, passes, sleeps } = await started(t);
  window.stellyPlayUrl("http://x/a", 0, true, 1);
  audio.ready(4000);
  audio.currentTime = 30;
  await passes(1);
  sleeps(590);
  await passes(1);
  assert.equal(said("slept").length, 0, "a nap");
  const since = 1_800_000_000 + 1 + 590 + 1;
  sleeps(3600);
  // The song ends as it wakes: what is next is not played.
  window.stellyQueueNext("http://x/b", 0, 7);
  audio.ended = true;
  audio.fire("ended");
  assert.deepEqual(said("slept").map(({ since }) => Math.round(since)), [since]);
  assert.equal(said("ended").length, 0);
  await passes(5);
  assert.equal(said("slept").length, 1, "said once");
  // Slowed down in the background, it played all along.
  sleeps(1200);
  audio.currentTime += 1190;
  await passes(1);
  assert.equal(said("slept").length, 1);
  // It stopped there after five minutes.
  sleeps(1200);
  audio.currentTime += 300;
  audio.fire("timeupdate");
  assert.equal(said("slept").length, 2);
});

test("each sound starts as loud as the last, whatever the system has for music programs", async (t) => {
  for (const left of [0.25, 1]) {
    t.mock.timers.reset();
    const { audio, others, window, said, passes } = await started(t, left);
    assert.equal(said("volume").at(-1).level, left, "said before any sound");
    window.stellyPlayUrl("http://x/a", 0, true, 1);
    assert.equal(audio.sounds(0.8), left, "the first one");
    audio.ready(20);
    window.stellyQueueNext("http://x/b", 0, 2);
    await passes(0.2);
    assert.equal(others[0].sounds(0.8), left, "fetched ahead of its time");
    others[0].ready(200);
    audio.fire("ended");
    window.stellyHandOver("http://x/c", 100, 0, 1, 3);
    assert.equal(others[1].sounds(0.8), left, "taking over a stream");
  }
});

test("with no level left from before, it is the first sound's, and holds from there", async (t) => {
  const { audio, window, said, passes } = await started(t);
  assert.equal(said("volume").length, 0, "nothing is known yet");
  window.stellyPlayUrl("http://x/a", 0, true, 1);
  assert.equal(audio.sounds(0.2), 0.2);
  assert.equal(said("volume").at(-1).level, 0.2);
  window.stellyPlayUrl("http://x/b", 0, true, 2);
  assert.equal(audio.sounds(0.8), 0.2);
  window.stellyVolume(0.6);
  window.stellyVolume(0.6);
  assert.deepEqual(said("volume").slice(-2).map(({ level }) => level), [0.6, 0.6], "said once more when let go");
  await passes(1);
});

test("turned while paused, it is that loud at once and when it plays on, whatever the element says", async (t) => {
  const { audio, window, said, passes } = await started(t, 0.5);
  window.stellyPlayUrl("http://x/a", 0, true, 1);
  audio.sounds(0.5);
  audio.ready(100);
  await passes(2);
  // Paused, WebKitGTK takes a level and says the one before it.
  let given = 0.5, says = 0.5;
  Object.defineProperty(audio, "volume", {
    get: () => says,
    set: (level) => {
      [says, given] = [given, level];
      audio.fire("volumechange");
    },
  });
  window.stellyPause();
  for (const level of [0, 0.28, 0]) {
    window.stellyVolume(level);
    await passes(2);
    audio.fire("volumechange");
    assert.equal(said("volume").at(-1).level, level);
  }
  window.stellyResume();
  audio.fire("volumechange");
  assert.deepEqual([given, said("volume").at(-1).level], [0, 0]);
  // Turned in the system's mixer once it sounds, that is what holds.
  await passes(2);
  says = 0.7;
  audio.fire("volumechange");
  assert.equal(said("volume").at(-1).level, 0.7);
});

test("a first sound the system has at full says so too", async (t) => {
  const { audio, window, said, passes } = await started(t);
  window.stellyPlayUrl("http://x/a", 0, true, 1);
  audio.ready(100);
  await passes(1);
  audio.fire("timeupdate");
  assert.equal(said("volume").at(-1)?.level, 1);
});
