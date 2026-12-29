// Playback transport.
//
// Owns the <audio> element, so seeking and progress never round-trip through
// Rust. Only track-boundary events come back.

(async () => {
  // Scheduled from the render that mounts the element, so poll briefly rather
  // than assuming the DOM has flushed.
  let audio = document.getElementById("player");
  for (let attempt = 0; attempt < 60 && !audio; attempt++) {
    await new Promise((resolve) => setTimeout(resolve, 50));
    audio = document.getElementById("player");
  }
  if (!audio) return;
  // The element that sounds: another one takes over from it at a gapless
  // change or a hand-over, and the page's own is then empty.
  window.stellySession = () => audio;

  // How loud it plays here: as it was left the last time, null until the
  // first sound ever has told. The system remembers one level for every
  // program that plays music and WebKitGTK gives it to each new sound, unless
  // the element was given one of its own first. So each is, before it loads
  // and before it plays. Given what it says it has already, it counts as not
  // given, so it goes there from beside it.
  let level = window.stellyLevel ?? null;
  // When it was last given: for a moment after, and for as long as it is
  // paused, WebKitGTK says the level before instead.
  let levelGiven = -Infinity;
  function keepLevel(element) {
    if (level === null) return;
    levelGiven = performance.now();
    if (element.volume === level) element.volume = level > 0 ? level * 0.999 : 1e-6;
    element.volume = level;
  }

  // `start` is where the session is by now, which is not always the top: a
  // device taking over the sound picks up mid-track. Says "loaded" once the
  // element has started or given up, so Rust can tell the pause a src swap
  // causes from someone pausing.
  //
  // Taking over mid-track, the session's clock runs on while the element
  // fetches enough to start, a second or so from the CDN. So it waits until
  // it can play and only then moves up to where the session is by now, rather
  // than starting where it was when asked and sounding behind.
  //
  // A mix's stream is one long file holding many tracks, and Rust sends it
  // somewhere in it with a `mark`, which every time report after carries:
  // a report sent before the element got there is then told apart from one
  // sent after, and not read as the stream being somewhere it no longer is.
  //
  // Each load has its `ticket`, which what is said of it carries: the word
  // of one given up on meanwhile is not about the one after it. None while
  // the element holds nothing, of which nothing is said.
  let swaps = 0;
  let marked = 0;
  let ticketed = null;
  // Whether `element` can seek to its second `at` now. Not asked before the
  // file has answered: WebKitGTK looks for its length to tell, finds none, and
  // keeps to that for good, a file 0 seconds long that can't be sought in.
  function covers(element, at) {
    if (element.readyState === 0) return false;
    const seekable = element.seekable;
    for (let i = 0; i < seekable.length; i++) {
      if (seekable.start(i) <= at && at <= seekable.end(i)) return true;
    }
    return false;
  }
  // Seek `element` to `there()` once it can, asking again every tenth of a
  // second, then `then()`; nothing while `still()` is false. WebKitGTK knows
  // a stream's length, and so where it can seek, a moment after its metadata,
  // and a seek before then lands on 0: the start of the song, or another one
  // of the mix. So it waits for as long as it takes, `late()` called after
  // five seconds.
  // Seconds into a stream below which a start plays from its top instead
  // of seeking there.
  const NEAR_THE_TOP = 2;
  function seekSoon(element, there, still, then, late) {
    const until = performance.now() + 5000;
    const settle = () => {
      if (!still()) return;
      const at = there();
      if (!covers(element, at)) {
        if (late && performance.now() >= until) late();
        setTimeout(settle, 100);
        return;
      }
      element.currentTime = at;
      lastAt = Infinity;
      if (then) then();
    };
    settle();
  }
  //
  // A track cut into and out of starts at `from` and ends at `until`, with
  // its music rather than its silences; neither for one played whole. With
  // `exact`, a dig's, it is heard from `start` and nowhere before or after,
  // however long the file takes to come.
  let endsAt = null;
  // It is over, and stands at its end until it is sent elsewhere: what is left
  // of the file is not to be heard.
  let over = false;
  // Where the part starts that is all there is of the track to the system's
  // own controls, a dig's: they count from there, and none past its end.
  let partFrom = null;
  function tellPlace() {
    if (!("mediaSession" in navigator)) return;
    const long = partFrom === null || endsAt === null ? null : endsAt - partFrom;
    navigator.mediaSession.setPositionState?.(long === null ? undefined : { duration: long, playbackRate: 1, position: Math.max(0, Math.min(long, audio.currentTime - partFrom)) });
  }
  window.stellyEndsAt = (until) => {
    endsAt = until || null;
    over = false;
    if (endsAt === null) partFrom = null;
    tellPlace();
  };
  window.stellyPlayUrl = (url, start, autoplay, ticket, mark, from, until, exact) => {
    endsAt = until || null;
    over = false;
    partFrom = exact ? from || 0 : null;
    if (mark !== undefined) marked = mark;
    ticketed = ticket;
    dropHanding();
    dropPending();
    const swap = ++swaps;
    looks = 0;
    lastAt = Infinity;
    const asked = performance.now();
    keepLevel(audio);
    audio.src = url;
    // A start a moment in is the session's clock running while the URL was
    // signed, not a place to seek to: played from the top at once. Waiting
    // to seek there held every first play up by seekSoon's five seconds.
    const top = from || 0;
    const fromTop = !(exact && start > 0) && !(start >= top + NEAR_THE_TOP);
    // Set even when it is 0: a previous track's position survives a src swap
    // in some webviews.
    audio.currentTime = fromTop ? 0 : start;
    const loaded = () => dioxus.send({ type: "loaded", ticket });
    if (fromTop) {
      if (autoplay) audio.play().then(loaded, loaded);
      else setTimeout(loaded, 0);
      // On to its music as soon as it can be, if that is not there by then.
      if (top > 0) seekSoon(audio, () => top, () => swap === swaps && audio.currentTime < top);
      return;
    }
    // Somewhere into the stream: there once the element can seek there,
    // which WebKitGTK says only a little after the metadata and with no
    // event of its own, every position set before then landing on 0.
    if (!autoplay) setTimeout(loaded, 0);
    // Never past the end of a track, which ends there.
    const last = () => (mark === undefined && audio.duration > 0 ? audio.duration : Infinity);
    const there = () => Math.min(last(), autoplay && !exact ? start + (performance.now() - asked) / 1000 : start);
    seekSoon(audio, there, () => swap === swaps, () => {
      if (autoplay) audio.play().then(loaded, loaded);
    });
  };
  // Another track is on its way, or can't come: what the element holds is no
  // longer what is on the screen, and goes quiet, at once or when nothing has
  // taken its place shortly.
  const LEAVING = 1000;
  window.stellyHush = () => {
    dropHanding();
    dropPending();
    swaps++;
    ticketed = null;
    endsAt = null;
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
  };
  window.stellyLeave = () => {
    const swap = swaps;
    setTimeout(() => {
      if (swap === swaps) window.stellyHush();
    }, LEAVING);
  };
  window.stellyResume = () => {
    keepLevel(audio);
    audio.play().catch(() => {});
  };
  window.stellyPause = () => audio.pause();
  window.stellySeekTo = (seconds, mark) => {
    if (mark !== undefined) marked = mark;
    // A hand-over was timed against where the element was: Rust sends the
    // element to the new stream itself instead, from where it now is.
    if (handing) {
      dropHanding();
      dioxus.send({ type: "handover-failed" });
    }
    audio.currentTime = Math.max(0, seconds);
    over = false;
    tellPlace();
    lastAt = Infinity;
  };

  // A mix edited while it plays is another render, whose stream sounds the
  // same as the one playing up to `until`, short of where the edit starts to
  // be heard. A second element fetches it a few seconds ahead of where the
  // first is, waits there, and takes over when the first gets there: the
  // two hold the same sound at that moment, so the swap is not heard. The
  // second is the element from then on, out of the page, which an audio
  // element need not be in to play. If it cannot be ready before `until`,
  // Rust is told, and sends the element to the new stream itself.
  const LEAD = 4;
  // How far it has to move to be taken for sounding, how far behind it may be
  // then, seconds, and how often it is sent on for that.
  const MOVED = 0.05;
  const BEHIND = 0.3;
  const SENDS = 5;
  let handing = null;
  function dropHanding() {
    if (!handing) return;
    clearTimeout(handing.timer);
    handing.next.removeAttribute("src");
    handing.next.load();
    handing = null;
  }
  //
  // The element may also be playing a track itself, in place of a stream
  // not rendered there yet: its second `t` is then the stream's
  // `offset + t * rate`, which `until` and the takeover go by, and once the
  // stream has taken over Rust is told, with the `mark` its reports carry.
  //
  // With `cut`, a rehearsal's or a night's far into it, the server is asked for the stream from there
  // on, whose own time begins there, see `Mirror::begins`.
  window.stellyHandOver = (url, until, offset, rate, mark, cut) => {
    // The same file already.
    if (audio.src === url) return;
    dropHanding();
    const o = offset || 0;
    const r = rate || 1;
    const there = () => o + audio.currentTime * r;
    const target = there() + LEAD;
    if (target >= until) {
      dioxus.send({ type: "handover-failed" });
      return;
    }
    const begins = cut ? target : 0;
    const swap = swaps;
    const next = document.createElement("audio");
    next.preload = "auto";
    keepLevel(next);
    next.muted = audio.muted;
    const mine = () => handing !== null && handing.next === next && swap === swaps;
    const failed = () => {
      if (!mine()) return;
      dropHanding();
      dioxus.send({ type: "handover-failed" });
    };
    // Given up on in time for Rust to send the element over itself.
    handing = { next, timer: setTimeout(failed, Math.max(1000, ((until - there()) / r - 1) * 1000)) };
    next.addEventListener("error", failed, { once: true });
    // Whether the second element holds a second from `at` on already.
    const holds = (at) => {
      for (let i = 0; i < next.buffered.length; i++) {
        if (next.buffered.start(i) <= at && at + 1 <= next.buffered.end(i)) return true;
      }
      return false;
    };
    const take = () => {
      if (!mine()) return;
      const now = there();
      const left = target - now;
      // Ready late, past where it waited: it takes over all the same when
      // it holds what is playing now.
      if (now >= until || (left <= 0 && !holds(now - begins))) {
        failed();
        return;
      }
      if (left > 0 || audio.paused) {
        setTimeout(take, Math.min(250, Math.max(5, (left / r) * 1000)));
        return;
      }
      // Not seekable there yet, see `seekSoon`: a moment more.
      if (!covers(next, there() - begins)) {
        setTimeout(take, 50);
        return;
      }
      // Unheard until it moves: WebKitGTK says it plays before it has read its
      // way there, seconds before it sounds, and what sounds goes on until
      // then. Behind by then, it is sent on to where that is.
      next.muted = true;
      let from, sent = 0;
      const send = () => {
        next.currentTime = Math.max(0, there() - begins);
        from = next.currentTime;
        sent++;
      };
      const moves = () => {
        if (!mine()) {
          next.pause();
          return;
        }
        if (there() >= until) {
          failed();
          return;
        }
        // Paused meanwhile: once it is played again.
        if (audio.paused) {
          next.pause();
          setTimeout(take, 250);
          return;
        }
        const moved = next.currentTime > from + MOVED;
        const behind = moved && sent < SENDS && there() - begins - next.currentTime > BEHIND;
        if (behind) send();
        if (!moved || behind) {
          setTimeout(moves, 30);
          return;
        }
        keepLevel(next);
        next.muted = audio.muted;
        clearTimeout(handing.timer);
        handing = null;
        const old = audio;
        unwire(old);
        old.pause();
        old.removeAttribute("src");
        old.load();
        audio = next;
        wire(audio);
        endsAt = null;
        if (mark !== undefined) marked = mark;
        dioxus.send({ type: "handed", mark, begins });
      };
      send();
      next.play().then(moves, failed);
    };
    next.addEventListener("canplaythrough", take, { once: true });
    next.src = cut ? `${url}?at=${target.toFixed(3)}` : url;
    if (!cut) next.currentTime = target;
  };
  // While the queue is mixed, what the element goes on to when it ends, a
  // plain track or another stream, which Rust sets up as soon as it knows:
  // fetched by a second element from `PRELOAD` seconds before the end, and
  // played the moment the first one ends, so the next track starts without
  // a gap rather than after a load. Rust is told with the `next` mark,
  // which the second element's reports carry from then on.
  const PRELOAD = 30;
  let pending = null;
  function dropPending() {
    if (!pending) return;
    if (pending.next) {
      pending.next.removeAttribute("src");
      pending.next.load();
    }
    pending = null;
  }
  window.stellyQueueNext = (url, start, mark, until, exact) => {
    dropPending();
    if (url) pending = { url, start: start || 0, mark, until: until || null, exact, next: null };
    preload();
  };
  function preload() {
    if (!pending || pending.next) return;
    const end = Math.min(Number.isFinite(audio.duration) ? audio.duration : Infinity, endsAt ?? Infinity);
    const left = end - audio.currentTime;
    if (left > PRELOAD) return;
    const next = document.createElement("audio");
    next.preload = "auto";
    next.addEventListener(
      "error",
      () => {
        if (pending && pending.next === next) dropPending();
      },
      { once: true },
    );
    pending.next = next;
    keepLevel(next);
    next.src = pending.url;
    next.currentTime = pending.start;
    if (pending.start > 0) {
      const start = pending.start;
      // Late, it is left for Rust to load.
      seekSoon(next, () => start, () => pending && pending.next === next, null, dropPending);
    }
  }
  // The element has ended: the second one takes over if it has something
  // to play, and says so. Otherwise Rust loads what comes next itself.
  function goOn() {
    const ready = pending && pending.next && pending.next.readyState >= 2;
    if (!ready) {
      dropPending();
      return false;
    }
    const { next, start, mark, until, exact } = pending;
    pending = null;
    endsAt = until;
    over = false;
    partFrom = exact ? start : null;
    keepLevel(next);
    next.muted = audio.muted;
    const old = audio;
    unwire(old);
    old.pause();
    old.removeAttribute("src");
    old.load();
    audio = next;
    wire(audio);
    swaps++;
    marked = mark;
    audio.play().catch(() => {});
    dioxus.send({ type: "ended", next: mark });
    return true;
  }
  window.stellyVolume = (value) => {
    level = Math.max(0, Math.min(1, value));
    levelGiven = performance.now();
    audio.volume = level;
    // Said again when nothing moved: the slider let go where it was.
    volume();
  };
  // Whatever moves it, this page or the system's mixer, which WebKitGTK
  // passes on to the element, a hair off what it was given.
  const volume = () => {
    const heard = !audio.paused && performance.now() - levelGiven > 1000;
    if (level === null || (heard && Math.abs(audio.volume - level) >= 0.005)) level = audio.volume;
    dioxus.send({ type: "volume", level });
  };
  // Once now, for the slider's starting point, when it is known.
  if (level !== null) {
    keepLevel(audio);
    volume();
  }

  // What the OS shows as "now playing", and where a hardware or mouse
  // previous/next button (and a lock screen's transport row) actually comes
  // from, without this, WebKitGTK has nothing to hand to MPRIS/PipeWire's
  // media-session bridge, so the app's name and art never reach it and its
  // buttons have nothing registered to call.
  window.stellySetMetadata = (title, artist, album, artwork) => {
    if (!("mediaSession" in navigator)) return;
    navigator.mediaSession.metadata = new MediaMetadata({
      title,
      artist,
      album,
      artwork: artwork ? [{ src: artwork, sizes: "512x512", type: "image/jpeg" }] : [],
    });
  };

  if ("mediaSession" in navigator) {
    // Play/pause stay local, the audio element's own events below already
    // tell Rust when they fire, the same as a click on the transport bar.
    // With nothing in it to play or to pause, the wish to is passed on.
    navigator.mediaSession.setActionHandler("play", () => {
      if (ticketed === null || over) dioxus.send({ type: "transport", action: "play" });
      else window.stellyResume();
    });
    navigator.mediaSession.setActionHandler("pause", () => {
      if (audio.paused) dioxus.send({ type: "transport", action: "pause" });
      else audio.pause();
    });
    // Previous/next change *which track*, which only Rust knows how to pick
    // (the queue, not this element), so these cross back over the channel
    // rather than touching `audio` directly.
    navigator.mediaSession.setActionHandler("previoustrack", () => {
      dioxus.send({ type: "transport", action: "previous" });
    });
    navigator.mediaSession.setActionHandler("nexttrack", () => {
      dioxus.send({ type: "transport", action: "next" });
    });
    // A seek moves the session's position, which every device follows, so
    // it goes through Rust like the seek line's. WebKitGTK passes MPRIS's
    // relative Seek on as an absolute time, which nothing here can undo.
    navigator.mediaSession.setActionHandler("seekto", (details) => {
      if (!Number.isFinite(details.seekTime)) return;
      const at = Math.max(0, details.seekTime);
      const position = partFrom === null || endsAt === null ? at : partFrom + Math.min(at, endsAt - partFrom);
      dioxus.send({ type: "transport", action: "seek", position });
    });
  }

  // The last look at the element, by the wall clock, the one that runs on
  // while the machine sleeps, and where it was then.
  let looked = { at: Date.now(), now: performance.now(), audio, place: 0 };
  // Whether nothing was looked at for ten minutes in which the song did not go
  // on either: asleep. Not so a phone that slows the page down in the
  // background, its music playing. Said before the element says more, so that
  // nothing goes on by itself: Rust pauses it.
  const ASLEEP = 600;
  function slept() {
    const was = looked;
    looked = { at: Date.now(), now: performance.now(), audio, place: audio.currentTime };
    const went = audio === was.audio ? Math.max(0, looked.place - was.place) : 0;
    if ((looked.at - was.at) / 1000 - went < ASLEEP) return false;
    dioxus.send({ type: "slept", since: was.at / 1000, passed: (looked.now - was.now) / 1000 });
    return true;
  }

  // What the element says, from the element that is the player only: one a
  // hand-over has left goes quiet before it is paused, so its pause is
  // nobody's.
  let lastSent = 0;
  // Where it was then, none since it was sent elsewhere.
  let lastAt = Infinity;
  const events = {
    volumechange: volume,
    ended: () => {
      if (over || goOn()) return;
      over = true;
      dioxus.send({ type: "ended", ticket: ticketed });
      audio.pause();
    },
    // Out of what it has fetched: in a mix, maybe waiting on the render.
    waiting: () => dioxus.send({ type: "waiting" }),
    play: () => {
      // Played again it ends again, and what was put next since comes then.
      over = false;
      looks = 0;
      tellPlace();
      if ("mediaSession" in navigator) navigator.mediaSession.playbackState = "playing";
      dioxus.send({ type: "playing", playing: true, position: audio.currentTime || 0, ticket: ticketed });
    },
    // At its end it pauses too, which is nobody's wish.
    pause: () => {
      if ("mediaSession" in navigator) navigator.mediaSession.playbackState = "paused";
      if (audio.ended || over) return;
      dioxus.send({ type: "playing", playing: false, position: audio.currentTime || 0, ticket: ticketed });
    },
    // Signed URLs expire, so a late click on a stale queue entry lands here
    // rather than on the Qobuz error path.
    error: () => dioxus.send({ type: "failed", ticket: ticketed }),
    // timeupdate fires about four times a second; twice is plenty for a
    // progress bar and leaves room on the channel for the map's selection
    // messages.
    timeupdate: () => {
      preload();
      if (over) return;
      if (endsAt !== null && audio.currentTime >= endsAt) {
        events.ended();
        return;
      }
      const now = performance.now();
      const passed = (now - lastSent) / 1000;
      if (passed < 0.5) return;
      lastSent = now;
      // On from where it was, by no more than the time that passed: sound
      // comes out. In the background that may be many seconds.
      tellPlace();
      const moved = audio.currentTime - lastAt;
      // The first sound ever, at the level it says it has: no word of it comes.
      if (level === null) volume();
      lastAt = audio.currentTime;
      dioxus.send({
        type: "time",
        position: audio.currentTime || 0,
        duration: Number.isFinite(audio.duration) ? audio.duration : 0,
        mark: marked,
        moves: moved > 0 && moved < passed + 1,
      });
    },
  };
  // `play` is the element being asked, `playing` the sound starting. Only
  // timed, see src/timings.rs.
  if (window.stellyTimings) {
    events.playing = () => dioxus.send({ type: "heard" });
  }
  // Of an element that holds nothing, only the volume means something.
  const ofWhatPlays = ([name, listener]) => [name, name === "volumechange" ? listener : () => ticketed !== null && !slept() && listener()];
  const heard = Object.fromEntries(Object.entries(events).map(ofWhatPlays));
  function wire(element) {
    for (const [name, listener] of Object.entries(heard)) element.addEventListener(name, listener);
  }
  function unwire(element) {
    for (const [name, listener] of Object.entries(heard)) element.removeEventListener(name, listener);
  }
  wire(audio);

  // Whether sound comes out: its time stands still when the element has run
  // out of what it had, or waits to start, and nothing else tells. Said from
  // `QUIET` looks on, a second apart, for as long as it lasts, paused or not:
  // whether it should play is the session's to know. With it whether more of
  // the file still `comes`, which a slow line needs time for.
  const QUIET = 3;
  let looks = 0;
  let last = 0;
  let dry = 0;
  let had = 0;
  setInterval(() => {
    if (slept()) looks = 0;
    looks = audio.currentTime === last ? looks + 1 : 0;
    last = audio.currentTime;
    const has = audio.readyState && audio.buffered.length ? audio.buffered.end(audio.buffered.length - 1) : 0;
    dry = has === had ? dry + 1 : 0;
    had = has;
    if (ticketed !== null && looks >= QUIET) dioxus.send({ type: "silent", ticket: ticketed, src: audio.src, comes: dry < QUIET });
  }, 1000);

  // Keep the channel open so Rust keeps receiving transport events.
  while (true) {
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
})();
