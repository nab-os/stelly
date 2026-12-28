// The keyboard, app-wide: Escape shuts what is open over the page, and space
// plays and pauses, wherever nothing else has a use for the key. Installed
// once; what a screen handles itself (Prep's own player, a dialog, a field)
// comes first and marks the event as handled.
(() => {
  if (window.stellyKeys) return;
  window.stellyKeys = true;

  const TYPING = ["INPUT", "TEXTAREA", "SELECT"];
  const PRESSABLE = "button, summary, a, [role=button]";

  // The button last clicked, for as long as it keeps the focus the click gave
  // it. Not `:focus-visible`: the browser says that of a clicked button too,
  // from the first key pressed on it.
  let clicked = null;
  // A press by the keyboard is a click as well, of no detail.
  window.addEventListener("click", (event) => {
    if (event.detail) clicked = event.target.closest?.(PRESSABLE) ?? null;
  }, { capture: true });
  document.addEventListener("focusin", (event) => {
    if (event.target !== clicked) clicked = null;
  });

  // Whether space is to press `at`: a button come to by the keyboard. On one
  // clicked before, it would press it again when what is wanted is a pause.
  window.stellyPresses = (at) => !!at?.closest?.(PRESSABLE) && at !== clicked;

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
    if (event.key === " " && window.stellyPresses(at)) return;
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
    if (event.key !== " " || event.defaultPrevented) return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const at = event.target;
    if (at && (at.isContentEditable || TYPING.includes(at.tagName))) return;
    if (window.stellyPresses(at)) return;
    if (backdrop() || document.querySelector(".guard, .tour")) return;
    const play = document.querySelector(".player .icon-btn.play");
    if (!play || play.disabled) return;
    // Before the page takes it as "scroll down", and the button clicked
    // before as a press: held, each repeat too, but playing goes on or stops
    // once.
    event.preventDefault();
    if (!event.repeat) play.click();
  });
})();
