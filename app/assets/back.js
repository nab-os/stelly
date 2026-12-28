// Android's back key, and the mouse's back and forward buttons.
//
// The app never navigates the webview. Android's back key asks the page, see
// `backKey` in MainActivity.kt: while the app has somewhere to go back to,
// Rust arms this, and the key goes to Rust as a "back". Not by way of an
// entry on the webview's history for the key to pop: the webview passes over
// one put there without a tap since the last, so the second back in a row
// closed the app.
//
// The mouse's side buttons go straight to Rust, and their default is
// cancelled so a Chromium-based webview does not also navigate on its own.

window.stellyBackSend = (message) => dioxus.send(message);

if (!window.stellyBackInstalled) {
  window.stellyBackInstalled = true;

  // On a phone the generate panel covers the main area, and back should
  // close it; on a wide screen it is docked and there is nothing to close.
  const narrow = window.matchMedia("(max-width: 900px)");
  const send = (type) =>
    window.stellyBackSend && window.stellyBackSend({ type, narrow: narrow.matches });

  let armed = false;
  window.stellyBackArm = (want) => { armed = want; };
  // Whether the key was for the app.
  window.stellyBack = () => {
    if (armed) send("back");
    return armed;
  };

  const sideButton = (event) =>
    event.button === 3 ? "back" : event.button === 4 ? "forward" : null;

  window.addEventListener("mousedown", (event) => {
    if (sideButton(event)) event.preventDefault();
  });
  window.addEventListener("mouseup", (event) => {
    const type = sideButton(event);
    if (!type) return;
    event.preventDefault();
    send(type);
  });
}
