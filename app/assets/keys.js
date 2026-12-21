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
