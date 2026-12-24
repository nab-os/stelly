// A set listened to before the night, from Build and Check.
//
// Installed once by `ui::prep::listen_player`, and driven from Rust: it
// plays the set's own renders, or a track's own file, one stretch at a time
// in an element of its own. The session's <audio> element follows the
// session, and listening is this device's alone. It never sends the session
// a command.
//
// While listening, the session's element is held: paused if it was
// sounding, that is if this device is the output and the session was
// playing, as `preview.js` holds it. The pause goes back to the session as a
// media key's would, so every device sees the session held. The hold lasts
// the whole listen, through pauses, renders waited for and runs changing,
// and takes over a hold a preview or a rehearsal had. When listening stops,
// is left or ends, the session's element plays again if it still holds what
// it held. Play pressed on the session meanwhile takes it back: listening is
// over, "taken". A transition heard on Check takes the hold over, "replaced".
// Either way nothing holds the session again until Rust says, by `since`,
// the id its plays start from now: a play it asked for before it heard is
// refused.
//
// A play asked for anew first silences the one before, `wait`, the session
// still held, so nothing plays on while what comes next is read, rendered or
// rehearsed.
//
// It tells Rust, by the id of the play asked for, "started" when the sound
// starts, "at" with the stream's second every 250 ms, "ended" once the play
// reaches its end or the stream's, and "failed" with why; "over" with why
// listening is over; and "key" for space and N pressed outside text while
// keys are on.

window.stellySetPlayerSend = (message) => dioxus.send(message);

if (!window.stellySetPlayer) {
  // Pressed in these, a key is typing, not a command to the player.
  const TYPING = ["INPUT", "TEXTAREA", "SELECT"];
  // Space presses these: it is left to them.
  const PRESSABLE = ["BUTTON", "A"];

  const send = (message) => window.stellySetPlayerSend && window.stellySetPlayerSend(message);
  const session = () => (window.stellySession ? window.stellySession() : document.getElementById("player"));

  const audio = new Audio();
  audio.preload = "auto";

  // Whether listening holds the session, and the src it paused, if any.
  let holding = false;
  let held = null;
  // The play asked for last: its id and where it ends, none once it ended.
  let current = null;
  let lastSent = 0;
  // Whether it is to sound: a pause while a play loads keeps it quiet.
  let wanted = true;
  let keysOn = false;
  // Plays asked for below this id are refused: those Rust sent before it
  // heard the session was taken back or a preview took the hold over, which
  // would hold the session again. Nothing is held from then until Rust says
  // which ids are its own again, see `since`.
  let floor = 0;
  const refused = (id) => typeof id !== "number" || id < floor;

  const taken = () => stop("taken");

  const hold = (id) => {
    if (holding || refused(id)) return;
    holding = true;
    held = null;
    const kept = window.stellyHeld;
    window.stellyHeld = null;
    if (kept) {
      kept.let();
      if (!kept.taken) held = kept.src;
    }
    if (window.stellyPreview) held = window.stellyPreview.stop("replaced") || held;
    const element = session();
    if (!element) return;
    if (!held && !element.paused) {
      held = element.currentSrc || element.src;
      element.pause();
    }
    element.addEventListener("play", taken);
  };

  const silence = () => {
    current = null;
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
  };

  // Listening is over, for `reason`: the session is let go, and played
  // again unless it was taken back or a preview takes the hold over, which
  // gets what was held.
  const stop = (reason) => {
    if (!holding) {
      silence();
      return null;
    }
    holding = false;
    silence();
    if (reason === "taken" || reason === "replaced") floor = Infinity;
    const element = session();
    if (element) element.removeEventListener("play", taken);
    const was = held;
    held = null;
    // The session first: the message may find no one listening, the Set
    // screen gone.
    if (reason !== "taken" && reason !== "replaced" && was && element && element.paused && (element.currentSrc || element.src) === was) {
      element.play().catch(() => {});
    }
    try {
      send({ type: "over", reason });
    } catch (_) {}
    return reason === "replaced" ? was : null;
  };

  const ended = (play) => {
    if (current !== play) return;
    current = null;
    audio.pause();
    send({ type: "ended", id: play.id });
  };

  const start = (play) => {
    if (current !== play) return;
    audio.currentTime = play.at;
    if (!wanted) return;
    // Said once it sounds: a seek in a stream already playing fires no
    // "playing".
    audio.play().then(() => {
      if (current === play) send({ type: "started", id: play.id });
    }, (error) => {
      if (current !== play) return;
      // Paused while it loaded: not a failure. It stays the play asked for,
      // and `resume` plays it.
      if (!wanted || (error && error.name === "AbortError")) return;
      current = null;
      send({ type: "failed", id: play.id, message: "the set could not start" });
    });
  };

  const play = (url, at, end, id) => {
    if (refused(id)) return;
    hold(id);
    const element = session();
    if (element) audio.volume = element.volume;
    const next = { id, at, end };
    current = next;
    wanted = true;
    lastSent = 0;
    if (audio.getAttribute("src") === url && audio.readyState >= 1) {
      start(next);
      return;
    }
    // Moved to its place once the element knows the stream's length, which
    // a seek before that can be lost to.
    audio.addEventListener("loadedmetadata", () => start(next), { once: true });
    audio.src = url;
  };

  audio.addEventListener("timeupdate", () => {
    const play = current;
    if (!play) return;
    const at = audio.currentTime || 0;
    if (play.end !== null && at >= play.end) {
      ended(play);
      return;
    }
    const now = performance.now();
    if (now - lastSent < 250) return;
    lastSent = now;
    send({ type: "at", id: play.id, at });
  });
  audio.addEventListener("playing", () => {
    if (current) send({ type: "started", id: current.id });
  });
  audio.addEventListener("ended", () => current && ended(current));
  audio.addEventListener("error", () => {
    const play = current;
    if (!play || !audio.getAttribute("src")) return;
    current = null;
    send({ type: "failed", id: play.id, message: "the stream could not be played" });
  });

  document.addEventListener("keydown", (event) => {
    if (!keysOn) return;
    if (event.ctrlKey || event.metaKey || event.altKey || event.repeat) return;
    const key = event.key === " " ? "space" : event.key === "n" || event.key === "N" ? "note" : null;
    if (!key) return;
    const target = event.target;
    const tag = (target && target.tagName) || "";
    const editable = !!(target && target.isContentEditable);
    if (editable || TYPING.includes(tag)) return;
    if (key === "space" && PRESSABLE.includes(tag)) return;
    event.preventDefault();
    send({ type: "key", key, tag, editable });
  });

  window.stellySetPlayer = {
    hold,
    play,
    // Nothing plays while the next play is waited for; the session stays
    // held.
    wait: () => {
      current = null;
      audio.pause();
    },
    pause: () => {
      wanted = false;
      audio.pause();
    },
    resume: () => {
      wanted = true;
      if (current) audio.play().catch(() => {});
    },
    seek: (at) => {
      if (current) audio.currentTime = at;
    },
    stop,
    since: (id) => {
      floor = id;
    },
    keys: (on) => {
      keysOn = !!on;
    },
  };
}
