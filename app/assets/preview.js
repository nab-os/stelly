// A transition heard on asking, from "Where to go next" on a track's page.
//
// Called by `ui::mix_preview` with a rendered mix's stream and the stretch of
// it to play, which this plays in an element of its own: the session's
// <audio> element follows the session, and a preview is this device's
// alone. Only one plays at a time: a new one stops the one before.
//
// While it plays, the session's element is paused if it was sounding, that
// is if this device is the output and the session was playing. The pause
// goes back to the session as any pause of the element does, a media key's
// or a headset's, so every device sees the session held rather than its
// clock running on through music nobody hears. When the preview is over the
// element plays again, if it still holds what it held: a track loaded
// since, or the sound sent to another device, is left as it is. Pressing
// play on the session while a preview plays ends the preview instead.
//
// With `more`, a rehearsal has another transition to play after this one:
// played out or failed, the preview keeps the session held for it, in
// `window.stellyHeld`, rather than playing it again between the two. The
// next preview takes the hold over; `window.stellyHeld.resume()` lets it go
// when the rehearsal ends otherwise. Play pressed on the session meanwhile
// ends the rehearsal: the next preview says it was taken and plays nothing.
//
// It tells Rust "started" when the sound starts, "at" with how far through
// the stretch it is, and "over" once, with why (ended, failed, taken,
// replaced, stopped or left) and a message if it failed, then lets its
// channel go.
(async (url, start, end, id, more) => {
  const session = window.stellySession ? window.stellySession() : document.getElementById("player");

  // The one playing stops first, and hands over what it held, so the session
  // is not played again between the two; so do a rehearsal's last one and a
  // set being listened to, see `set-player.js`, which pauses where it was.
  let held = null;
  const kept = window.stellyHeld;
  window.stellyHeld = null;
  if (kept) {
    kept.let();
    if (kept.taken) {
      dioxus.send({ type: "over", reason: "taken", message: null });
      await new Promise((resolve) => setTimeout(resolve, 100));
      return;
    }
    held = kept.src;
  }
  if (window.stellySetPlayer) held = window.stellySetPlayer.stop("replaced") || held;
  if (window.stellyPreview) held = window.stellyPreview.stop("replaced") || held;
  if (!held && session && !session.paused) {
    held = session.currentSrc || session.src;
    session.pause();
  }

  const audio = new Audio();
  audio.preload = "auto";
  if (session) audio.volume = session.volume;

  let over = false;
  let release;
  const released = new Promise((resolve) => (release = resolve));

  const taken = () => stop("taken");
  const stop = (reason, message) => {
    if (over) return null;
    over = true;
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
    if (session) session.removeEventListener("play", taken);
    if (window.stellyPreview === preview) window.stellyPreview = null;
    dioxus.send({ type: "over", reason, message: message || null });
    // A little later, so the message is on its way before the channel goes.
    setTimeout(release, 100);
    if (reason === "replaced") return held;
    if (more && held && session && (reason === "ended" || reason === "failed")) {
      keep(held);
      return null;
    }
    resume(held);
    return null;
  };
  const resume = (held) => {
    if (held && session && session.paused && (session.currentSrc || session.src) === held) {
      session.play().catch(() => {});
    }
  };
  // The session held on for the rehearsal's next preview, see above.
  const keep = (src) => {
    const hold = { src, taken: false };
    const mark = () => (hold.taken = true);
    hold.let = () => session.removeEventListener("play", mark);
    hold.resume = () => {
      hold.let();
      if (window.stellyHeld === hold) window.stellyHeld = null;
      if (!hold.taken) resume(src);
    };
    session.addEventListener("play", mark);
    window.stellyHeld = hold;
  };
  // Paused before it could start, or since: a play a pause cut short is no
  // failure.
  let halted = false;
  let ready = false;
  const play = () =>
    audio.play().catch((error) => {
      if (error.name !== "AbortError") stop("failed", "the preview could not start");
    });
  // Held where it is, and on again: Dig's own play and pause.
  const toggle = () => {
    if (over) return;
    halted = !halted;
    if (halted) {
      audio.pause();
      dioxus.send({ type: "paused" });
    } else if (ready) {
      play();
    }
  };
  const preview = { id, stop, toggle };
  window.stellyPreview = preview;
  if (session) session.addEventListener("play", taken);

  let lastSent = 0;
  audio.addEventListener("timeupdate", () => {
    if (over) return;
    const at = audio.currentTime || 0;
    if (at >= end) {
      stop("ended");
      return;
    }
    const now = performance.now();
    if (now - lastSent < 250) return;
    lastSent = now;
    dioxus.send({ type: "at", progress: Math.max(0, Math.min(1, (at - start) / (end - start))) });
  });
  audio.addEventListener("playing", () => {
    if (!over) dioxus.send({ type: "started" });
  });
  audio.addEventListener("pause", () => {
    if (over || audio.ended) return;
    halted = true;
    dioxus.send({ type: "paused" });
  });
  audio.addEventListener("ended", () => stop("ended"));
  audio.addEventListener("error", () => stop("failed", "the stream could not be played"));

  // Moved to the start once the element knows the stream's length, which a
  // seek before that can be lost to.
  audio.addEventListener(
    "loadedmetadata",
    () => {
      if (over) return;
      audio.currentTime = start;
      ready = true;
      if (!halted) play();
    },
    { once: true },
  );
  audio.src = url;

  await released;
})
