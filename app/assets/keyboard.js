// The keyboard on a touch screen: the field one writes in stays in sight.
// It comes after the focus, over the page or by making the page shorter, and
// the field may be at the end of a page as tall as the screen: what is covered
// is told to the style, which gives the page that much room, and the field is
// brought back into what is left. Installed once.
(() => {
  const view = window.visualViewport;
  if (window.stellyKeyboard || !view || !matchMedia("(pointer: coarse)").matches) return;
  window.stellyKeyboard = true;

  const FIELD = "input:not([type=range], [type=checkbox], [type=radio]), textarea, [contenteditable=true]";
  const ROOM = 12;

  const shows = () => {
    // Zoomed in with two fingers, it is smaller for another reason.
    const covered = view.scale > 1.01 ? 0 : Math.max(0, Math.round(window.innerHeight - view.height - view.offsetTop));
    document.documentElement.style.setProperty("--keyboard", `${covered}px`);
    const field = document.activeElement;
    if (!field?.matches?.(FIELD)) return;
    const at = field.getBoundingClientRect();
    const top = view.offsetTop;
    if (at.top < top || at.bottom + ROOM > top + view.height) field.scrollIntoView({ block: "center" });
  };
  view.addEventListener("resize", shows);
  // With the keyboard there already, nothing is resized.
  document.addEventListener("focusin", () => requestAnimationFrame(shows));
})();
