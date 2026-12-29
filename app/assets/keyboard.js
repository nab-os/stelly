// The keyboard on a touch screen: the field one writes in stays in sight.
// It comes after the focus, over the page or by making the page shorter, and
// the field may be at the end of a page as tall as the screen: what is covered
// is told to the style, which gives the page that much room, and the field is
// brought back into what is left. The bar and the places leave it to the page
// meanwhile, see `data-typing` in the style. Installed once.
(() => {
  const view = window.visualViewport;
  if (window.stellyKeyboard || !view || !matchMedia("(pointer: coarse)").matches) return;
  window.stellyKeyboard = true;

  const FIELD = "input:not([type=range], [type=checkbox], [type=radio]), textarea, [contenteditable=true]";
  const ROOM = 12;
  // Less than this gone from the screen is not a keyboard.
  const KEYBOARD = 150;
  // The tallest it was, by its width: turned round, it is another screen.
  const tallest = {};

  // What was seen of the page the last time.
  let was = { top: view.offsetTop, height: view.height };
  const shows = (focused) => {
    // Zoomed in with two fingers, it is smaller for another reason.
    const covered = view.scale > 1.01 ? 0 : Math.max(0, Math.round(window.innerHeight - view.height - view.offsetTop));
    document.documentElement.style.setProperty("--keyboard", `${covered}px`);
    const width = window.innerWidth;
    tallest[width] = Math.max(tallest[width] ?? 0, window.innerHeight);
    const field = document.activeElement;
    const writes = !!field?.matches?.(FIELD);
    const typing = writes && view.scale <= 1.01 && tallest[width] - view.height > KEYBOARD;
    document.documentElement.toggleAttribute("data-typing", typing);
    const before = was;
    was = { top: view.offsetTop, height: view.height };
    if (!writes) return;
    const at = field.getBoundingClientRect();
    // Scrolled away from before, it is not what is looked at.
    if (!focused && (at.bottom < before.top || at.top > before.top + before.height)) return;
    const top = view.offsetTop;
    if (at.top < top || at.bottom + ROOM > top + view.height) field.scrollIntoView({ block: "center" });
  };
  view.addEventListener("resize", () => shows(false));
  // With the keyboard there already, nothing is resized.
  document.addEventListener("focusin", () => requestAnimationFrame(() => shows(true)));
  document.addEventListener("focusout", () => requestAnimationFrame(() => shows(false)));
  shows(false);
})();
