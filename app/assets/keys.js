// The keyboard, app-wide: Escape shuts what is open over the page, and space
// plays and pauses, wherever nothing else has a use for the key. Installed
// once; what a screen handles itself (Prep's own player, a dialog, a field)
// comes first and marks the event as handled.
(() => {
  if (window.stellyKeys) return;
  window.stellyKeys = true;

  const TYPING = ["INPUT", "TEXTAREA", "SELECT"];
  const PRESSABLE = ["BUTTON", "SUMMARY", "A"];

  // The menu on top, if any: every one of them, the row's, the sort's and the
  // sets to add to, sits on a backdrop that shuts it when pressed.
  const backdrop = () => [...document.querySelectorAll(".menu-backdrop")].pop();

  // In the capture phase and stopped there: one press shuts one thing, the
  // menu and not the queue or the map under it too.
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape") return;
    const open = backdrop();
    if (!open) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    open.click();
  }, { capture: true });

  // A page whose buttons have keys of their own, Dig's: each carries its
  // key, and is pressed by it.
  window.addEventListener("keydown", (event) => {
    if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
    const at = event.target;
    if (at && (at.isContentEditable || TYPING.includes(at.tagName))) return;
    // Space on a button come to by the keyboard presses that one; on one
    // clicked before, it would answer for the next track.
    if (event.key === " " && at && PRESSABLE.includes(at.tagName) && at.matches(":focus-visible")) return;
    if (backdrop() || document.querySelector(".guard, .tour")) return;
    // Under the map, nobody sees what they would answer for.
    if (document.querySelector(".map-wrap:not(.hidden)")) return;
    const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
    const button = [...document.querySelectorAll(".dig [data-key]")].find((each) => each.dataset.key === key);
    if (!button || button.disabled) return;
    event.preventDefault();
    // Once per press, however long.
    if (!event.repeat) button.click();
  });

  // Out of sight, Dig stops and gives the music back: nobody is listening to
  // choose. Android tells it itself, see MainActivity's `OnScreen`, as the
  // page there is kept believing it shows.
  window.stellyAway = () => {
    if (!document.querySelector(".dig")) return;
    if (window.stellyPreview) window.stellyPreview.stop("left");
    if (window.stellyHeld) window.stellyHeld.resume();
  };
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) window.stellyAway();
  });

  // On the window, after the document's own listeners, so that Prep, which
  // plays the set it has open with space, has had it.
  window.addEventListener("keydown", (event) => {
    if (event.key !== " " || event.defaultPrevented || event.repeat) return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const at = event.target;
    if (at && (at.isContentEditable || TYPING.includes(at.tagName) || PRESSABLE.includes(at.tagName) || at.closest?.("[role=button]"))) return;
    if (backdrop() || document.querySelector(".guard, .tour")) return;
    const play = document.querySelector(".player .icon-btn.play");
    if (!play || play.disabled) return;
    // Before the page takes it as "scroll down".
    event.preventDefault();
    play.click();
  });
})();
