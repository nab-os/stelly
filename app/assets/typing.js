// What is typed fast stays as typed. Each letter goes to Rust, which writes
// the field's text back once it has it: by then more may have been typed, and
// the older text written over it loses those letters, and a word a phone's
// keyboard is still composing. So a text the field had a moment ago is not
// written over what it has now. Any other is the app's own: a field cleared,
// or filled in.
(() => {
  if (window.stellyTyping) return;
  window.stellyTyping = true;

  // As long as an answer may take on a slow phone.
  const LATE = 3000;
  // Not a slider: one put back where it was is the app's doing.
  const TEXT = ["text", "search", "url", "email", "password", "textarea"];
  let field = null;
  let typed = [];

  document.addEventListener("input", (event) => {
    if (!TEXT.includes(event.target.type)) return;
    if (event.target !== field) {
      field = event.target;
      typed = [];
    }
    const now = Date.now();
    typed = typed.filter((each) => now - each.at < LATE);
    typed.push({ text: field.value, at: now });
  }, { capture: true });
  // Left for a button that clears or fills it: what comes next is meant.
  document.addEventListener("focusout", () => { field = null; typed = []; }, { capture: true });

  for (const kind of [HTMLInputElement, HTMLTextAreaElement]) {
    const value = Object.getOwnPropertyDescriptor(kind.prototype, "value");
    Object.defineProperty(kind.prototype, "value", {
      ...value,
      set(text) {
        const echo = this === field && typed.some((each) => each.text === String(text) && Date.now() - each.at < LATE);
        if (!echo) value.set.call(this, text);
      },
    });
  }
})();
