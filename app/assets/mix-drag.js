// Dragging a track from any list onto the queue, or the DJ view's timeline,
// to drop it in between two of its rows: a mouse only, the desktop's. On a
// touch screen a track goes in from the queue row's menu or the timeline's
// pickers instead, see `mix_pick`.
//
// A press on a track of a list (anything carrying `data-track`, or a menu tag
// naming a track, or `data-mix-drag`, the DJ view's shelf and the track
// page), moved a few pixels with the button held, picks it up: a small label
// follows the pointer and `{type: "start"}` goes to Rust, which opens the
// queue unless the DJ view is showing, asks the server once how the track
// would go in at every gap still to come, and draws a marker on each, see
// `mix_drag.rs`. Over the queue or a timeline, the marker nearest the
// pointer is the one it would land at; let go there, its row (`data-at`, the
// row it goes in before) goes to Rust as `{type: "drop"}`, anywhere else
// `{type: "cancel"}`.
//
// It leaves the queue's own rows and cards to queue-drag.js: a press inside
// `.queue-list` is never one of these, nor one on the timeline's tracks.
// Nothing in the page moves: the markers are Rust's, this only follows the
// pointer and says which one it is over.

window.stellyMixDragSend = (message) => dioxus.send(message);

if (!window.stellyMixDragInstalled) {
  window.stellyMixDragInstalled = true;

  const SLOP_PX = 6;
  // How near the queue's top or bottom edge the pointer scrolls it.
  const EDGE_PX = 40;

  const send = (message) => window.stellyMixDragSend && window.stellyMixDragSend(message);

  // What a press can pick up, or nothing. Buttons, links and fields inside a
  // row do their own thing.
  const sourceFor = (target) => {
    if (!target.closest || target.closest("button, a, input, textarea, select, .link, .clickable")) return null;
    const strip = target.closest("[data-mix-drag]");
    if (strip) return strip;
    const row = target.closest('[data-track], [data-menu^="shelf-track:"], [data-menu^="space-track:"]');
    if (!row || row.closest(".queue-list, .queue-drawer .queue-head, .dj-timeline")) return null;
    return row;
  };

  const trackOf = (source) => {
    const id = Number(source.dataset.track);
    return Number.isFinite(id) ? id : null;
  };

  let press = null;
  let drag = null;

  let swallowClick = false;
  document.addEventListener(
    "click",
    (event) => {
      if (!swallowClick) return;
      swallowClick = false;
      event.stopPropagation();
      event.preventDefault();
    },
    true
  );

  const label = (source) => {
    const ghost = document.createElement("div");
    ghost.className = "mix-drag-ghost";
    const title = source.querySelector(".title");
    ghost.textContent = (title ? title.textContent : source.textContent || "").trim().slice(0, 80);
    document.body.appendChild(ghost);
    return ghost;
  };

  const place = (ghost, x, y) => {
    ghost.style.transform = `translate(${x + 14}px, ${y + 10}px)`;
  };

  // Where markers are dropped on: the queue's list, the DJ view's
  // timeline, which runs across the page on a wide screen and down it on a
  // phone, and Prep's night, whose drops go into the set.
  const ZONES = [".queue-drawer.open .queue-list", ".dj-timeline", ".prep-scroll"];

  // The marker the pointer would drop at: over a zone, the nearest among
  // those in view of it.
  function targetAt(x, y) {
    for (const selector of ZONES) {
      const zone = document.querySelector(selector);
      if (!zone) continue;
      const box = zone.getBoundingClientRect();
      if (x < box.left || x > box.right || y < box.top || y > box.bottom) continue;
      let best = null;
      let bestDistance = Infinity;
      zone.querySelectorAll(".drop-gap[data-at]").forEach((gap) => {
        const rect = gap.getBoundingClientRect();
        const middleX = rect.left + rect.width / 2;
        const middleY = rect.top + rect.height / 2;
        if (middleY < box.top || middleY > box.bottom || middleX < box.left || middleX > box.right) return;
        const distance = Math.hypot(middleX - x, middleY - y);
        if (distance < bestDistance) {
          bestDistance = distance;
          best = gap;
        }
      });
      return best;
    }
    return null;
  }

  // Near a zone's edges, along the way it scrolls, it scrolls on.
  function scrollNear(x, y) {
    for (const selector of ZONES) {
      const zone = document.querySelector(selector);
      if (!zone) continue;
      const box = zone.getBoundingClientRect();
      if (zone.scrollHeight > zone.clientHeight && x >= box.left && x <= box.right) {
        if (y < box.top + EDGE_PX && y > box.top - EDGE_PX) zone.scrollTop -= 12;
        else if (y > box.bottom - EDGE_PX && y < box.bottom + EDGE_PX) zone.scrollTop += 12;
      }
      if (zone.scrollWidth > zone.clientWidth && y >= box.top && y <= box.bottom) {
        if (x < box.left + EDGE_PX && x > box.left - EDGE_PX) zone.scrollLeft -= 12;
        else if (x > box.right - EDGE_PX && x < box.right + EDGE_PX) zone.scrollLeft += 12;
      }
    }
  }

  function aim(x, y) {
    const target = targetAt(x, y);
    if (drag.target && drag.target !== target) drag.target.classList.remove("target");
    drag.target = target;
    // Added again on every move: Rust sets a marker's class anew when the
    // server's answer comes in, which drops this one.
    if (target) target.classList.add("target");
  }

  function start(source, x, y) {
    const track = trackOf(source);
    const menu = source.dataset.menu || null;
    if (track === null && !menu) return false;
    drag = { ghost: label(source), target: null };
    document.body.classList.add("mix-dragging");
    const selection = window.getSelection && window.getSelection();
    if (selection) selection.removeAllRanges();
    place(drag.ghost, x, y);
    send({ type: "start", track, menu });
    return true;
  }

  function finish(dropped) {
    const { ghost, target } = drag;
    drag = null;
    ghost.remove();
    document.body.classList.remove("mix-dragging");
    if (target) target.classList.remove("target");
    const at = target ? Number(target.dataset.at) : NaN;
    const prep = !!(target && target.closest(".prep-scroll"));
    if (dropped && Number.isFinite(at)) send({ type: "drop", at, prep });
    else send({ type: "cancel" });
  }

  document.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "mouse" || event.button !== 0 || drag) return;
    const source = sourceFor(event.target);
    if (!source) return;
    press = { source, x: event.clientX, y: event.clientY };
  });

  // A cover is an image, which the webview would start dragging as one,
  // and cancel the pointer's moves for: not while a track can be picked up.
  document.addEventListener("dragstart", (event) => {
    if (press || drag || sourceFor(event.target)) event.preventDefault();
  });

  document.addEventListener("pointermove", (event) => {
    if (event.pointerType !== "mouse") return;
    if (press && !drag) {
      if (Math.hypot(event.clientX - press.x, event.clientY - press.y) < SLOP_PX) return;
      const { source } = press;
      press = null;
      if (!source.isConnected || !start(source, event.clientX, event.clientY)) return;
    }
    if (!drag) return;
    event.preventDefault();
    place(drag.ghost, event.clientX, event.clientY);
    scrollNear(event.clientX, event.clientY);
    aim(event.clientX, event.clientY);
  });

  const release = (dropped) => {
    press = null;
    if (!drag) return;
    finish(dropped);
    swallowClick = true;
    setTimeout(() => { swallowClick = false; }, 300);
  };
  document.addEventListener("pointerup", () => release(true));
  document.addEventListener("pointercancel", () => release(false));
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && drag) release(false);
  });
}
