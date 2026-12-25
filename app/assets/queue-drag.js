// Gestures for the queue drawer: reorder by dragging a row, move a whole
// segment (an album, a generated list) by dragging its card's head, remove a
// row by swiping it away, pull the drawer down to close it.
//
// A mouse drags a row as soon as it moves a few pixels with the button held;
// a plain click still plays it. A finger has to hold still first (a long
// press), because a finger moving straight away is scrolling the list. A
// finger moving sideways instead swipes the row out of the queue.
//
// Touch events rather than pointer events on a touch screen: once a row is
// being dragged the list must stop scrolling, and cancelling `touchmove` is
// the one way to do that which Android's WebView honours mid-gesture. A
// pointer-event drag there gets a `pointercancel` the moment the browser
// decides the finger is scrolling.
//
// Nothing here reorders the DOM. Rows are translated to show where the
// dragged one would land, then `{from, to}` goes to Rust, which owns the
// queue and re-renders it in the new order. A segment goes as
// `{group, to}`, `to` being the row it lands before.
//
// A folded card's rows are not in the page, so nothing here counts `li`s to
// find a row's place in the queue: each row says it, as `data-row`, and each
// card says where a card dropped onto it lands, as `data-first`. A row moves
// among the rows of its own card, which are one unbroken run of the queue,
// and a card among the cards of the list, past those still to play.

window.stellyQueueSend = (message) => dioxus.send(message);

if (!window.stellyQueueGesturesInstalled) {
  window.stellyQueueGesturesInstalled = true;

  const HOLD_MS = 350;
  const SLOP_PX = 8;
  const MOUSE_SLOP_PX = 4;

  const send = (message) => window.stellyQueueSend && window.stellyQueueSend(message);

  const rowsOf = (list) =>
    Array.from(list.children).filter((node) => node.tagName === "LI");

  // A row's place in the queue, which its place in the page is not.
  const indexOf = (row) => Number(row.dataset.row);

  // Buttons and names inside a row do their own thing; a press on one of
  // them is never the start of a drag.
  const rowFor = (target) => {
    if (!target.closest || target.closest("button, .clickable")) return null;
    const row = target.closest(".card-rows > li");
    return row || null;
  };

  // A card, by its head, which drags its segment. Only the cards of the list
  // itself: those of what has played sit apart and stay put, and rows in no
  // segment have no group to move.
  const cardFor = (target) => {
    if (!target.closest || target.closest("button, .clickable")) return null;
    const head = target.closest(".queue-list > .queue-card[data-group] > .card-head");
    return head ? head.parentElement : null;
  };

  // What a press can drag: a row, or a segment by its card.
  const grabFor = (target) => rowFor(target) || cardFor(target);

  // The cards a card can be dragged past, each with the row a card dropped
  // onto it lands before.
  const cardsOf = (list) =>
    Array.from(list.children)
      .filter((node) => node.classList.contains("queue-card"))
      .map((card) => ({ nodes: [card], first: Number(card.dataset.first) }));

  const height = (nodes) => nodes.reduce((sum, node) => sum + node.getBoundingClientRect().height, 0);

  // A drag ends on a mouseup over the row it started on, which the webview
  // then reports as a click on that row: play it. Swallow that one click.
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

  // ------------------------------------------------------------ reordering

  let drag = null;

  // A row, or a card, picked up at `y`. Either way the drag is of one unit
  // among others: a row among its card's rows, or a card among the cards.
  // `first` is each unit's row in the queue.
  function startDrag(grabbed, y) {
    // A long press outlives a redraw: the card may have been folded, or the
    // row taken out, while the finger was held down.
    if (!grabbed.isConnected) return false;
    const list = grabbed.parentElement;
    let units;
    let rows = 0;
    if (grabbed.classList.contains("queue-card")) {
      units = cardsOf(list);
      rows = Number(list.dataset.rows);
    } else {
      units = rowsOf(list).map((row) => ({ nodes: [row], first: indexOf(row) }));
    }
    const from = units.findIndex((unit) => unit.nodes[0] === grabbed);
    if (from < 0 || Number.isNaN(rows) || units.some((unit) => Number.isNaN(unit.first))) return false;
    drag = {
      grabbed,
      group: grabbed.dataset.group,
      from,
      to: from,
      startY: y,
      units,
      rows,
      // Measured once: re-measuring per move would read rows this drag has
      // already translated.
      heights: units.map((unit) => height(unit.nodes)),
    };
    units[from].nodes.forEach((node) => node.classList.add("dragging"));
    if (navigator.vibrate) navigator.vibrate(12);
    return true;
  }

  const shift = (unit, px) =>
    unit.nodes.forEach((node) => {
      node.style.transform = px ? `translateY(${px}px)` : "";
    });

  function moveDrag(y) {
    const offset = y - drag.startY;
    shift(drag.units[drag.from], offset);

    // Walk outward from the original slot, consuming neighbour heights, until
    // the pointer no longer clears the next unit's midpoint.
    let to = drag.from;
    if (offset > 0) {
      let edge = 0;
      for (let i = drag.from + 1; i < drag.units.length; i++) {
        if (offset <= edge + drag.heights[i] / 2) break;
        edge += drag.heights[i];
        to = i;
      }
    } else if (offset < 0) {
      let edge = 0;
      for (let i = drag.from - 1; i >= 0; i--) {
        if (-offset <= edge + drag.heights[i] / 2) break;
        edge += drag.heights[i];
        to = i;
      }
    }
    drag.to = to;

    const gap = drag.heights[drag.from];
    drag.units.forEach((unit, i) => {
      if (i === drag.from) return;
      let px = 0;
      if (to > drag.from && i > drag.from && i <= to) px = -gap;
      if (to < drag.from && i >= to && i < drag.from) px = gap;
      shift(unit, px);
    });
  }

  function endDrag() {
    const { from, to, units, group, rows } = drag;
    drag = null;
    // Cleared before reporting: Rust re-renders these rows in the new order,
    // and a stale transform would offset whatever lands in that slot.
    units.forEach((unit) => {
      shift(unit, 0);
      unit.nodes.forEach((node) => node.classList.remove("dragging"));
    });
    if (from === to) return;
    if (group === undefined) {
      // A card's rows are one unbroken run of the queue, so the row dropped
      // on is the place the dragged one takes.
      send({ type: "move", from: units[from].first, to: units[to].first });
    } else {
      // The row it lands before: the dropped-on unit's first going up, the
      // one after it going down, or past the end.
      const before = to < from ? units[to].first : to + 1 < units.length ? units[to + 1].first : rows;
      send({ type: "move-group", group: Number(group), to: before });
    }
  }

  // ---------------------------------------------------------------- mouse

  let mouse = null;

  document.addEventListener("pointerdown", (event) => {
    if (event.pointerType !== "mouse" || event.button !== 0) return;
    const row = grabFor(event.target);
    if (!row) return;
    mouse = { row, y: event.clientY, dragging: false };
  });

  document.addEventListener("pointermove", (event) => {
    if (!mouse || event.pointerType !== "mouse") return;
    if (!mouse.dragging) {
      if (Math.abs(event.clientY - mouse.y) < MOUSE_SLOP_PX) return;
      if (!startDrag(mouse.row, mouse.y)) {
        mouse = null;
        return;
      }
      mouse.dragging = true;
    }
    event.preventDefault();
    moveDrag(event.clientY);
  });

  const mouseUp = () => {
    if (!mouse) return;
    if (mouse.dragging && drag) {
      endDrag();
      swallowClick = true;
      setTimeout(() => { swallowClick = false; }, 300);
    }
    mouse = null;
  };
  document.addEventListener("pointerup", mouseUp);
  document.addEventListener("pointercancel", mouseUp);

  // ---------------------------------------------------------------- touch

  let touch = null;

  const resetSwipe = (row) => {
    row.style.transition = "";
    row.style.transform = "";
    row.style.opacity = "";
  };

  document.addEventListener(
    "touchstart",
    (event) => {
      if (event.touches.length !== 1) return;
      const row = grabFor(event.target);
      if (!row) return;
      const point = event.touches[0];
      touch = {
        row,
        x: point.clientX,
        y: point.clientY,
        mode: "pending",
        timer: setTimeout(() => {
          if (touch && touch.mode === "pending" && startDrag(touch.row, touch.y)) {
            touch.mode = "drag";
          }
        }, HOLD_MS),
      };
    },
    { passive: true }
  );

  const rowMove = (event) => {
    if (!touch) return;
    const point = event.touches[0];
    const dx = point.clientX - touch.x;
    const dy = point.clientY - touch.y;

    if (touch.mode === "pending") {
      if (Math.abs(dx) < SLOP_PX && Math.abs(dy) < SLOP_PX) return;
      clearTimeout(touch.timer);
      // A pinned row is not swiped out: it is kept from being dropped.
      if (Math.abs(dx) > Math.abs(dy) && touch.row.tagName === "LI" && !touch.row.dataset.pinned) {
        touch.mode = "swipe";
        touch.row.style.transition = "none";
      } else {
        // Moving before the hold: this is a scroll, leave it alone.
        touch = null;
        return;
      }
    }

    if (touch.mode === "drag") {
      event.preventDefault();
      moveDrag(point.clientY);
    } else if (touch.mode === "swipe") {
      event.preventDefault();
      const width = touch.row.getBoundingClientRect().width || 1;
      touch.row.style.transform = `translateX(${dx}px)`;
      touch.row.style.opacity = String(Math.max(0.2, 1 - Math.abs(dx) / width));
      touch.dx = dx;
    }
  };

  const touchEnd = () => {
    if (!touch) return;
    clearTimeout(touch.timer);
    const { row, mode, dx = 0 } = touch;
    touch = null;

    if (mode === "drag" && drag) {
      endDrag();
      swallowClick = true;
      setTimeout(() => { swallowClick = false; }, 300);
    } else if (mode === "swipe") {
      swallowClick = true;
      setTimeout(() => { swallowClick = false; }, 300);
      const width = row.getBoundingClientRect().width || 1;
      if (Math.abs(dx) > width * 0.35) {
        const index = indexOf(row);
        row.style.transition = "transform 140ms ease, opacity 140ms ease";
        row.style.transform = `translateX(${dx > 0 ? width : -width}px)`;
        row.style.opacity = "0";
        setTimeout(() => {
          resetSwipe(row);
          if (index >= 0) send({ type: "remove", index });
        }, 140);
      } else {
        row.style.transition = "transform 140ms ease, opacity 140ms ease";
        row.style.transform = "";
        row.style.opacity = "";
        setTimeout(() => resetSwipe(row), 160);
      }
    }
  };
  document.addEventListener("touchend", touchEnd, { passive: true });
  document.addEventListener("touchcancel", touchEnd, { passive: true });

  // --------------------------------------------------------------- handle
  //
  // The phone drawer, pulled down to close: by its grab bar or its head, or
  // by the list when it is scrolled to the top and the finger goes down. The
  // drawer follows the finger; let go far enough down, or flicked down, it
  // slides on shut from where it is, else back up. A tap closes nothing: the
  // queue button does.
  //
  // Pulled up by its bar or its head, it grows with the finger, however few
  // rows it holds; let go past halfway, or flicked up, it stays the full
  // height (`data-full`) until it is shut.

  const CLOSE_PX = 80;
  const FLICK_PX_PER_MS = 0.5;
  const SLIDE_MS = 200;

  let handle = null;

  document.addEventListener(
    "touchstart",
    (event) => {
      if (event.touches.length !== 1 || !event.target.closest) return;
      const drawer = event.target.closest(".queue-drawer.open");
      if (!drawer || !window.matchMedia("(max-width: 900px)").matches) return;
      const top = event.target.closest(".drawer-handle, .queue-head");
      const list = !top && event.target.closest(".queue-list");
      if (!top && !list) return;
      // A fader slid is not the drawer pulled, however crooked the finger.
      if (event.target.closest(".tuner")) return;
      const y = event.touches[0].clientY;
      // From the list only once the finger shows it is pulling down from
      // the top: until then it may be a scroll, a hold or a swipe.
      const height = drawer.getBoundingClientRect().height;
      const room = drawer.parentElement ? drawer.parentElement.clientHeight : height;
      handle = { drawer, list, y, dy: 0, up: 0, height, room, last: y, at: event.timeStamp, speed: 0, pulling: !list };
      if (handle.pulling) drawer.style.transition = "none";
    },
    { passive: true }
  );

  // True while the drawer has the gesture.
  const handleMove = (event) => {
    if (!handle) return false;
    const y = event.touches[0].clientY;
    if (!handle.pulling) {
      const dy = y - handle.y;
      if (Math.abs(dy) < SLOP_PX) return false;
      // Down, from the top, and no row already held or swiped: the drawer's.
      if (dy > 0 && handle.list.scrollTop <= 0 && (!touch || touch.mode === "pending")) {
        if (touch) {
          clearTimeout(touch.timer);
          touch = null;
        }
        handle.pulling = true;
        handle.y = y;
        handle.drawer.style.transition = "none";
      } else {
        handle = null;
        return false;
      }
    }
    event.preventDefault();
    const elapsed = Math.max(1, event.timeStamp - handle.at);
    handle.speed = (y - handle.last) / elapsed;
    handle.last = y;
    handle.at = event.timeStamp;
    const moved = y - handle.y;
    handle.dy = Math.max(0, moved);
    handle.drawer.style.transform = `translateY(${handle.dy}px)`;
    // Up, from the bar or the head: taller, up to the room there is.
    if (!handle.list) {
      handle.up = Math.max(0, Math.min(-moved, handle.room - handle.height));
      handle.drawer.style.maxHeight = "none";
      handle.drawer.style.height = `${handle.height + handle.up}px`;
    }
    return true;
  };

  const handleEnd = () => {
    if (!handle) return;
    const { drawer, dy, up, height, room, speed, pulling } = handle;
    handle = null;
    if (!pulling) return;
    drawer.style.height = "";
    drawer.style.maxHeight = "";
    if (up > 0) {
      drawer.style.transition = "";
      drawer.style.transform = "";
      if (height + up > (height + room) / 2 || (up > SLOP_PX && speed < -FLICK_PX_PER_MS)) drawer.dataset.full = "";
      return;
    }
    if (dy > CLOSE_PX || (dy > SLOP_PX && speed > FLICK_PX_PER_MS)) {
      // On down from where it was let go, then shut for good.
      drawer.style.transition = `transform ${SLIDE_MS}ms ease-out`;
      drawer.style.transform = "translateY(calc(100% + 16px))";
      send({ type: "close" });
      setTimeout(() => {
        delete drawer.dataset.full;
        drawer.style.transition = "";
        drawer.style.transform = "";
      }, SLIDE_MS + 60);
    } else {
      drawer.style.transition = "";
      drawer.style.transform = "";
    }
  };
  document.addEventListener("touchend", handleEnd, { passive: true });
  // Taken from the drawer by the system, not let go: back as it was.
  document.addEventListener("touchcancel", () => {
    if (handle) Object.assign(handle, { dy: 0, up: 0, speed: 0 });
    handleEnd();
  }, { passive: true });

  // ------------------------------------------------------------ touchmove
  //
  // The one listener that can cancel a scroll, so the one that makes the
  // browser hold every scroll it covers until this thread has answered. On
  // the document that was every list in the app; on the drawer it is only
  // the queue, the one list a finger can drag in. It cannot instead be added
  // when a press starts: the WebView settles whether a gesture's moves wait
  // for this thread when it begins, before any listener here has run.
  //
  // The drawer stays mounted while the queue view is, but a new view brings
  // a new drawer, so binding is retried until one is found and redone once
  // the bound one has left the page.

  let bound = null;

  const onTouchMove = (event) => {
    if (handleMove(event)) return;
    rowMove(event);
  };

  window.stellyQueueBind = () => {
    if (bound && bound.isConnected) return true;
    const drawer = document.querySelector(".queue-drawer");
    if (bound) bound.removeEventListener("touchmove", onTouchMove);
    bound = drawer;
    if (drawer) {
      drawer.addEventListener("touchmove", onTouchMove, { passive: false });
      // Shut by any way, it opens again at its own height.
      // After it has slid shut, so it does not shrink on the way down.
      new MutationObserver(() => {
        if (drawer.classList.contains("open")) return;
        setTimeout(() => {
          if (!drawer.classList.contains("open")) delete drawer.dataset.full;
        }, SLIDE_MS + 60);
      }).observe(drawer, { attributes: true, attributeFilter: ["class"] });
    }
    return !!drawer;
  };

  // Late is better than never: a drawer that appeared unnoticed is bound by
  // the first touch anywhere, and drags from the next one on.
  document.addEventListener("touchstart", () => window.stellyQueueBind(), {
    passive: true,
    capture: true,
  });
}

// Run on each evaluation, so a remounted queue view rebinds its new drawer.
// Its first render may not have reached the page yet: try again each frame
// for a little while.
{
  let tries = 60;
  const bind = () => {
    if (!window.stellyQueueBind() && --tries > 0) requestAnimationFrame(bind);
  };
  bind();
}
