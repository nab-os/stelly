// Canvas map for the suggestion space.
//
// Owns rendering and all pan/zoom/hover, so dragging never crosses into Rust.
// Points arrive once as binary; only selections go back.
//
// The shape of this file is dictated by one measurement. In WebKitGTK, which
// is what the desktop webview is, filling 28k small paths costs ~300ms a frame
// and batching them into one path per colour costs ~1100ms, Cairo tessellates
// a 28k-subpath far worse than it rasterises 28k small ones. Canvas path APIs
// simply cannot draw this many points at interactive rates.
//
// So the cloud is not drawn per frame. It is rasterised once, by hand, into an
// offscreen buffer covering the viewport plus a margin, and every frame after
// that is a blit of that buffer: ~2ms to pan, ~9ms to zoom. The buffer is
// rebuilt only when the gesture settles at a new scale or the pan runs off its
// edge. Overlays, route, markers, labels, are a handful of shapes and stay
// on the normal canvas API, drawn on top each frame.

(async () => {
  const canvas = document.getElementById("map");
  if (!canvas) return;
  const ctx = canvas.getContext("2d");

  // Sent only when the app was started with STELLY_TIMINGS, see
  // src/timings.rs.
  const timing = (name, detail) => {
    if (window.stellyTimings) dioxus.send({ type: "timing", name, detail });
  };
  // Whether the canvas has a rect, and whether the frame that came with
  // getting one, the map opening, is still to be reported.
  let showing = false;
  let unreported = false;

  const PALETTE = [
    "#7aa2f7", "#9ece6a", "#e0af68", "#f7768e", "#bb9af7",
    "#7dcfff", "#ff9e64", "#73daca", "#c0caf5", "#b4f9f8",
  ];
  const RGB = PALETTE.map((h) => [
    parseInt(h.slice(1, 3), 16),
    parseInt(h.slice(3, 5), 16),
    parseInt(h.slice(5, 7), 16),
  ]);

  const TAU = Math.PI * 2;

  // Reloadable: hiding an artist removes their points, and the payload is
  // rebuilt server-side, so the views have to be rebound rather than patched.
  let meta, n, ids, xy, genre;
  // Track id -> point index. Rebuilt with the points, because the indices move.
  let byId = new Map();

  // The offscreen rasterisation of every visible point, in device pixels;
  // filled in by the cloud layer below. Declared up here because the initial
  // `bindPoints` invalidates it before that section is reached.
  const cloud = {
    canvas: null, ctx: null, img: null, bgRow: null,
    w: 0, h: 0, offX: 0, offY: 0,
    scale: 0, dpr: 0, dim: false, everyDot: false, lit: 0, valid: false,
  };

  // The tracks picked out by the map's "likes" or "heard" chip, by point
  // index, everything else drawn faint; `litIds` is the track ids Rust gave,
  // to find them again in new points. `litVersion` moves with every change,
  // for the cloud to know it is stale. Up here, with `cloud`, because the
  // initial `bindPoints` marks them before the rest of the file is reached.
  let lit = new Uint8Array(0);
  // Set before this ran when the chip was switched on first.
  let litIds = window.stellyHighlight || null;
  let litVersion = 0;
  function markLit() {
    lit = new Uint8Array(n || 0);
    if (litIds) {
      for (const id of litIds) {
        const i = byId.get(id);
        if (i !== undefined) lit[i] = 1;
      }
    }
    litVersion++;
  }

  // Groups standing in for dense patches of points, rebuilt with the cloud;
  // see the cloud layer. `hidden[i]` is set for every point inside one, so
  // hover and click reach the group rather than a point that is not drawn.
  let clusters = [];
  let hidden = new Uint8Array(0);
  // Scratch for bucketing the visible points by bin, sized to the corpus.
  let visible = new Int32Array(0);
  let visibleBin = new Int32Array(0);
  let binOrder = new Int32Array(0);
  let tally = new Int32Array(0);
  // A fixed pseudo-random rank per point, from its track id, deciding which
  // stars a crowded patch keeps. Fixed so the sky does not twinkle between
  // rebuilds, and so zooming in only ever adds stars to those already shown.
  let rank = new Float32Array(0);
  // Where each genre gathers, named on the map; see `findRegions`. Found once
  // per load of the points, in layout space, so a pan or a zoom only places
  // them again.
  let regions = [];

  function rankOf(id) {
    let h = Math.imul((id % 4294967296) | 0, 0x9e3779b1) ^ ((id / 4294967296) | 0);
    h = Math.imul(h ^ (h >>> 16), 0x85ebca6b);
    h = Math.imul(h ^ (h >>> 13), 0xc2b2ae35);
    return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
  }

  // Whether any points have been bound yet. Not at start: they are read and
  // parsed only once the map is first opened, which most sessions never do,
  // and Rust says when by calling `stellyReloadPoints`.
  let loaded = false;

  async function loadPoints() {
    const began = performance.now();
    const read = readMeta(await (await fetch("/points/meta")).arrayBuffer());
    const buffer = await (await fetch("/points/data")).arrayBuffer();
    bindPoints(read, buffer);
    loaded = true;
    timing("map-points", `${n} points, ${(performance.now() - began).toFixed(1)}ms to read`);
  }

  const decoder = new TextDecoder();

  // The meta either way it comes: binary from a server that has it, its
  // labels found and decoded only when one is first shown, or JSON from one
  // before, parsed whole before anything draws.
  function readMeta(buffer) {
    const bytes = new Uint8Array(buffer);
    if (bytes[0] !== 0) {
      const read = JSON.parse(decoder.decode(bytes));
      read.label = (i) => read.labels[i] || "";
      return read;
    }
    // Laid out as map::meta_binary documents: a JSON head, then a line per
    // label.
    const h = new DataView(buffer).getUint32(4, true);
    const read = JSON.parse(decoder.decode(bytes.subarray(8, 8 + h)));
    const text = bytes.subarray(8 + h);
    // Where each line starts, the one after the last included.
    let starts = null;
    read.label = (i) => {
      if (!(i >= 0 && i < read.n)) return "";
      if (!starts) {
        starts = new Uint32Array(read.n + 1);
        let line = 1;
        for (let at = 0; at < text.length && line < read.n; at++) {
          if (text[at] === 10) starts[line++] = at + 1;
        }
        starts[read.n] = text.length + 1;
      }
      return decoder.decode(text.subarray(starts[i], starts[i + 1] - 1));
    };
    return read;
  }

  function bindPoints(read, buffer) {
    meta = read;
    n = meta.n;
    // Views match the layout documented in map.rs.
    ids = new Float64Array(buffer, 0, n);
    xy = new Float32Array(buffer, 8 * n, 2 * n);
    genre = new Uint16Array(buffer, 16 * n, n);
    byId = new Map();
    for (let i = 0; i < n; i++) byId.set(ids[i], i);
    clusters = [];
    hidden = new Uint8Array(n);
    visible = new Int32Array(n);
    visibleBin = new Int32Array(n);
    binOrder = new Int32Array(n);
    tally = new Int32Array(Math.max(1, meta.genres.length));
    rank = new Float32Array(n);
    for (let i = 0; i < n; i++) rank[i] = rankOf(ids[i]);
    buildGrid();
    findRegions();
    markLit();
    cloud.valid = false;
  }

  // ---------------------------------------------------------------- regions
  //
  // A genre is named where it is densest and where it is most of what is
  // there, which can be more than one place: the layout scatters a genre in
  // islands as often as it gathers it in one. The layout is cut into a coarse
  // grid, each genre's counts are summed over 3x3 cells, and a cell that is a
  // local peak of that, held mostly by the genre, is a region; the strongest
  // keeps its place and weaker peaks too close to it are dropped. The name
  // sits on the mean of the genre's points around the peak, not the cell's
  // corner.

  function findRegions() {
    regions = [];
    const names = meta.genres || [];
    const ng = names.length;
    if (n === 0 || ng === 0) return;

    const S = 40;
    // Few enough that a stray handful is never named, scaled with the corpus
    // so a big one is not covered in names of specks.
    const least = Math.max(10, n / 2000);
    // How much of a window the genre has to hold to be named there.
    const share = 0.4;
    // How far apart two regions of one genre have to be, in cells.
    const apart = 5;
    // How much denser than the genre is on average a region has to be: its
    // strongest a little, any other clearly. A genre spread evenly over the
    // map gathers nowhere and is not named; one that fills half of it still
    // is, once.
    const first = 1.5;
    const more = 3;

    const b = meta.bounds;
    const cellW = (Math.max(b.max_x - b.min_x, 1e-6) * 1.0001) / S;
    const cellH = (Math.max(b.max_y - b.min_y, 1e-6) * 1.0001) / S;
    const cellX = (x) => Math.min(S - 1, Math.max(0, ((x - b.min_x) / cellW) | 0));
    const cellY = (y) => Math.min(S - 1, Math.max(0, ((y - b.min_y) / cellH) | 0));

    // A genre's cells are contiguous, `count[g * cells + c]`, so summing one
    // genre's windows walks one slice.
    const cells = S * S;
    const count = new Float32Array(cells * ng);
    const total = new Float32Array(cells);
    const size = new Float32Array(ng);
    for (let i = 0; i < n; i++) {
      const c = cellY(xy[i * 2 + 1]) * S + cellX(xy[i * 2]);
      count[genre[i] * cells + c]++;
      total[c]++;
      size[genre[i]]++;
    }
    let occupied = 0;
    for (let c = 0; c < cells; c++) if (total[c] > 0) occupied++;

    // Sums over each cell's 3x3 window, as a row pass then a column pass.
    const across = new Float32Array(cells);
    const box = (from, at, out) => {
      for (let y = 0; y < S; y++) {
        for (let x = 0; x < S; x++) {
          const c = at + y * S + x;
          across[y * S + x] = from[c] + (x > 0 ? from[c - 1] : 0) + (x < S - 1 ? from[c + 1] : 0);
        }
      }
      for (let c = 0; c < cells; c++) {
        out[c] = across[c] + (c >= S ? across[c - S] : 0) + (c < cells - S ? across[c + S] : 0);
      }
    };
    const around = new Float32Array(cells);
    box(total, 0, around);

    const peaks = [];
    const mine = new Float32Array(cells);
    for (let g = 0; g < ng; g++) {
      // Too few to reach `least` anywhere: most genres, on a big catalogue.
      if (!names[g] || size[g] < least) continue;
      box(count, g * cells, mine);
      const candidates = [];
      for (let c = 0; c < cells; c++) {
        const v = mine[c];
        if (v < least || v < around[c] * share) continue;
        const cx = c % S, cy = (c / S) | 0;
        let top = true;
        for (let y = Math.max(0, cy - 2); y <= Math.min(S - 1, cy + 2) && top; y++) {
          for (let x = Math.max(0, cx - 2); x <= Math.min(S - 1, cx + 2); x++) {
            const k = y * S + x;
            // Ties go to the lower cell, so a plateau is named once.
            if (mine[k] > v || (mine[k] === v && k < c)) { top = false; break; }
          }
        }
        if (top) candidates.push({ c, cx, cy, weight: v });
      }
      candidates.sort((p, q) => q.weight - p.weight);
      // What a 3x3 window would hold were the genre spread over every cell
      // that has points.
      const even = (9 * size[g]) / occupied;
      const kept = [];
      for (const p of candidates) {
        if (p.weight < even * (kept.length === 0 ? first : more)) continue;
        if (kept.every((q) => Math.max(Math.abs(p.cx - q.cx), Math.abs(p.cy - q.cy)) >= apart)) kept.push(p);
      }
      for (const p of kept) peaks.push({ genre: g, cx: p.cx, cy: p.cy, weight: p.weight, sx: 0, sy: 0, m: 0 });
    }
    if (peaks.length === 0) return;

    const byGenre = new Map();
    for (const p of peaks) {
      if (!byGenre.has(p.genre)) byGenre.set(p.genre, []);
      byGenre.get(p.genre).push(p);
    }
    for (let i = 0; i < n; i++) {
      const list = byGenre.get(genre[i]);
      if (!list) continue;
      const x = xy[i * 2], y = xy[i * 2 + 1];
      const cx = cellX(x), cy = cellY(y);
      for (const p of list) {
        if (Math.abs(cx - p.cx) <= 1 && Math.abs(cy - p.cy) <= 1) {
          p.sx += x;
          p.sy += y;
          p.m++;
        }
      }
    }
    regions = peaks
      .filter((p) => p.m > 0)
      .map((p) => ({ x: p.sx / p.m, y: p.sy / p.m, genre: p.genre, weight: p.weight, name: names[p.genre], width: 0 }))
      .sort((p, q) => q.weight - p.weight);
  }

  /// Name the regions on screen, strongest first, each only where it does not
  /// run into one already named, so the overview names the big genres and
  /// zooming in makes room for the rest. Tens of words, so the canvas API is
  /// fine here, every frame.
  function drawRegions(dim) {
    if (regions.length === 0) return;
    if (!background) readBackground();
    ctx.save();
    ctx.font = "600 12px 'Atkinson Hyperlegible Next', system-ui, -apple-system, sans-serif";
    ctx.textBaseline = "middle";
    ctx.lineJoin = "round";
    ctx.globalAlpha = dim ? 0.45 : 1;
    const halo = `rgb(${background[0]},${background[1]},${background[2]})`;
    const dot = 3;
    const gap = 6;
    const taken = [];
    for (const r of regions) {
      if (taken.length >= 40) break;
      if (!r.width) r.width = ctx.measureText(r.name).width;
      const x = r.x * view.scale + view.offsetX;
      const y = r.y * view.scale + view.offsetY;
      const w = dot * 2 + gap + r.width;
      const x0 = x - w / 2, x1 = x + w / 2, y0 = y - 9, y1 = y + 9;
      if (x0 < 4 || y0 < 4 || x1 > width - 4 || y1 > height - 4) continue;
      // Clear air around each name, so two never read as one.
      if (taken.some((t) => x0 < t.x1 + 24 && x1 > t.x0 - 24 && y0 < t.y1 + 8 && y1 > t.y0 - 8)) continue;
      // A genre is named once on screen: its other islands get their name
      // back as a zoom pulls them apart.
      if (taken.some((t) => t.genre === r.genre && Math.hypot(t.x - x, t.y - y) < Math.min(width, height) * 0.6)) continue;
      taken.push({ x0, x1, y0, y1, x, y, genre: r.genre });

      ctx.beginPath();
      ctx.arc(x0 + dot, y, dot + 2, 0, TAU);
      ctx.fillStyle = halo;
      ctx.fill();
      ctx.beginPath();
      ctx.arc(x0 + dot, y, dot, 0, TAU);
      ctx.fillStyle = PALETTE[r.genre % PALETTE.length];
      ctx.fill();

      const tx = x0 + dot * 2 + gap;
      ctx.lineWidth = 4;
      ctx.strokeStyle = halo;
      ctx.strokeText(r.name, tx, y);
      ctx.fillStyle = "#e5e7ef";
      ctx.fillText(r.name, tx, y);
    }
    ctx.restore();
  }

  // ------------------------------------------------------------------- grid
  //
  // A uniform grid over layout space, built once per point load. Both the
  // hot loops need the same thing, the points inside a rectangle, and at
  // any zoom past "fit" that is a small fraction of the corpus.

  let grid = null;

  function buildGrid() {
    if (n === 0) {
      grid = null;
      return;
    }
    const b = meta.bounds;
    const spanX = Math.max(b.max_x - b.min_x, 1e-6);
    const spanY = Math.max(b.max_y - b.min_y, 1e-6);
    // ~2 points per cell on average: enough that a hover test touches tens of
    // points, few enough that the cell table stays small.
    const side = Math.max(1, Math.min(512, Math.round(Math.sqrt(n / 2))));
    // A hair wider than the data, so max_x lands inside the last cell.
    const cellW = (spanX * 1.0001) / side;
    const cellH = (spanY * 1.0001) / side;

    const cellOf = new Int32Array(n);
    const counts = new Int32Array(side * side + 1);
    for (let i = 0; i < n; i++) {
      let cx = ((xy[i * 2] - b.min_x) / cellW) | 0;
      let cy = ((xy[i * 2 + 1] - b.min_y) / cellH) | 0;
      if (cx < 0) cx = 0; else if (cx >= side) cx = side - 1;
      if (cy < 0) cy = 0; else if (cy >= side) cy = side - 1;
      const cell = cy * side + cx;
      cellOf[i] = cell;
      counts[cell + 1]++;
    }
    for (let c = 0; c < side * side; c++) counts[c + 1] += counts[c];

    // Counting sort: `order` lists point indices grouped by cell, and
    // `start[c]..start[c + 1]` is the slice belonging to cell c.
    const cursor = counts.slice(0, side * side);
    const order = new Int32Array(n);
    for (let i = 0; i < n; i++) order[cursor[cellOf[i]]++] = i;

    grid = { side, minX: b.min_x, minY: b.min_y, cellW, cellH, start: counts, order };
  }

  /// Clamp a layout coordinate to a column/row index.
  function col(x) {
    const c = ((x - grid.minX) / grid.cellW) | 0;
    return c < 0 ? 0 : c >= grid.side ? grid.side - 1 : c;
  }
  function row(y) {
    const c = ((y - grid.minY) / grid.cellH) | 0;
    return c < 0 ? 0 : c >= grid.side ? grid.side - 1 : c;
  }

  // Nothing to draw until the map is opened and the points are read.
  bindPoints(
    { n: 0, genres: [], label: () => "", bounds: { min_x: 0, max_x: 0, min_y: 0, max_y: 0 }, has_layout: false },
    new ArrayBuffer(0),
  );

  let view = { scale: 1, offsetX: 0, offsetY: 0 };
  // Whether `view` has been fitted to real points yet. Not just to a real
  // rect: until the points are read there are none, an empty set's bounds
  // are all zero, and fitting those zooms in by a factor of ~1e8.
  let fitted = false;
  let hover = -1;
  let hoverCluster = -1;
  // Where the mouse last was over the canvas, so hover can be re-resolved
  // when the groups under it are rebuilt. Null on touch, which has no hover.
  let pointer = null;
  let selected = -1;
  let route = [];
  // The route as Rust gave it, track ids, kept so it can be found again in
  // points that arrive after it: on a first open the route is pushed before
  // the points are read.
  let routeIds = [];

  // The canvas rect, cached. Reading it inside draw forces a layout on every
  // frame of a drag, which is exactly when there is no budget for one. Where
  // it sits is kept too, for the fingers, and goes stale when anything
  // scrolls.
  let width = 0;
  let height = 0;
  let left = 0;
  let top = 0;
  let placed = false;

  const ratio = () => window.devicePixelRatio || 1;

  function measure() {
    const rect = canvas.getBoundingClientRect();
    width = rect.width;
    height = rect.height;
    left = rect.left;
    top = rect.top;
    placed = true;
    return rect;
  }

  // What the backing store was last sized for. Opening the map takes the
  // canvas from no rect to the same one it had before; sizing it again would
  // clear it and throw the cloud away, a full raster for nothing.
  let sized = { width: -1, height: -1, dpr: 0 };

  function resize() {
    const dpr = ratio();
    const rect = measure();
    if (rect.width === sized.width && rect.height === sized.height && dpr === sized.dpr) {
      draw();
      return;
    }
    sized = { width: rect.width, height: rect.height, dpr };
    canvas.width = rect.width * dpr;
    canvas.height = rect.height * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    cloud.valid = false;
    draw();
  }

  /// Fit the whole cloud to the canvas. False, leaving the view alone, when
  /// there is nothing to fit yet: no points or no rect.
  function fit() {
    const rect = measure();
    if (n === 0 || rect.width <= 0 || rect.height <= 0) return false;
    const spanX = Math.max(meta.bounds.max_x - meta.bounds.min_x, 1e-6);
    const spanY = Math.max(meta.bounds.max_y - meta.bounds.min_y, 1e-6);
    const pad = 30;
    const whole = Math.min((rect.width - pad * 2) / spanX, (rect.height - pad * 2) / spanY);
    let [cx, cy] = [(meta.bounds.min_x + meta.bounds.max_x) / 2, (meta.bounds.min_y + meta.bounds.max_y) / 2];
    view.scale = whole;
    // A phone held up: the sky is as wide as it is high, and all of it would
    // leave half the screen empty. It opens on where most of it is, as high as
    // the screen, what is at the sides a slide away.
    if (rect.height > rect.width * 1.2) {
      const middle = (axis) => {
        const at = [];
        for (let i = axis; i < xy.length; i += 2 * Math.max(1, Math.floor(xy.length / 8000))) at.push(xy[i]);
        at.sort((a, b) => a - b);
        return [at[Math.floor(at.length * 0.02)], at[Math.floor(at.length * 0.98)]];
      };
      const [x, y] = [middle(0), middle(1)];
      [cx, cy] = [(x[0] + x[1]) / 2, (y[0] + y[1]) / 2];
      view.scale = Math.min(whole * 2.2, Math.max(whole, (rect.height - pad * 4) / Math.max(y[1] - y[0], 1e-6)));
    }
    view.offsetX = rect.width / 2 - cx * view.scale;
    view.offsetY = rect.height / 2 - cy * view.scale;
    cloud.valid = false;
    return true;
  }

  const screenX = (i) => xy[i * 2] * view.scale + view.offsetX;
  const screenY = (i) => xy[i * 2 + 1] * view.scale + view.offsetY;
  const toScreen = (i) => [screenX(i), screenY(i)];

  const pointRadius = (scale) => Math.max(1.5, Math.min(4, scale * 0.08));
  // With every point drawn there is no thinning to make room, so each is a
  // pixel or so until zoomed well in: at "fit" a full catalogue at the
  // normal size is one overlapping smear.
  const everyDotRadius = (scale) => Math.max(0.5, Math.min(2, scale * 0.012));

  // Grouping, kept a night sky. The screen is cut into BIN-pixel bins, and a
  // bin crowded enough that its stars would cover COVERAGE of it is thinned
  // to about that many stars, with a soft glow in its main genre's colour
  // standing in for the rest, a nebula rather than a smear. Zooming in
  // shrinks the bins in layout space and grows the stars, so the thinning
  // eases off and the hidden stars come back on their own.
  const BIN = 56;
  const COVERAGE = 0.25;

  /// How many points make a bin a group at this scale. Measured in covered
  /// area rather than a flat count: twenty dots of 1.5px are a speck, twenty
  /// of 4px are already a crowd. Never fewer than a handful, a group of two
  /// hides more than it tidies.
  const clusterMin = (scale) => {
    const r = pointRadius(scale);
    return Math.max(8, Math.round((BIN * BIN * COVERAGE) / (Math.PI * r * r)));
  };

  /// How far a group's glow reaches, in CSS pixels. Wider than a bin, so
  /// neighbouring glows run together into one cloud instead of a grid of
  /// spots, and wider still the more crowded it is.
  const glowRadius = (crowding) => Math.min(BIN * 1.3, BIN * 0.75 * (1 + 0.2 * Math.log2(crowding)));

  /// How bright a group's glow is at its centre. Faint on purpose: the stars
  /// are the picture, the glow only says that there are more of them here.
  const glowAlpha = (crowding) => Math.min(0.18, 0.05 + 0.04 * Math.log2(crowding));

  const formatCount = (count) =>
    count >= 10000 ? `${Math.round(count / 1000)}k`
      : count >= 1000 ? `${(count / 1000).toFixed(1)}k`
        : `${count}`;

  /// Paint the groups' glows over the rasterised stars, into the cloud
  /// buffer. Added rather than blended, so they light the sky up the way a
  /// nebula would and never cover a star. A few hundred gradients, once per
  /// rebuild rather than per frame, which the canvas API manages fine; it is
  /// the tens of thousands of stars it cannot.
  function drawClusters(c, S, offX, offY, dpr, dim) {
    if (clusters.length === 0) return;
    c.save();
    c.setTransform(1, 0, 0, 1, 0, 0);
    c.globalCompositeOperation = "lighter";
    for (const cluster of clusters) {
      const x = cluster.x * S + offX;
      const y = cluster.y * S + offY;
      const r = cluster.glow * dpr;
      const [cr, cg, cb] = RGB[cluster.genre % PALETTE.length];
      const a = dim ? cluster.alpha * 0.25 : cluster.alpha;
      const gradient = c.createRadialGradient(x, y, 0, x, y, r);
      gradient.addColorStop(0, `rgba(${cr},${cg},${cb},${a})`);
      gradient.addColorStop(0.45, `rgba(${cr},${cg},${cb},${a * 0.4})`);
      gradient.addColorStop(1, `rgba(${cr},${cg},${cb},0)`);
      c.fillStyle = gradient;
      c.fillRect(x - r, y - r, r * 2, r * 2);
    }
    c.restore();
  }

  /// The group under a screen position, if any. The buffer may be blitted at
  /// another scale mid-gesture, so the drawn radius is scaled to match.
  function clusterAt(px, py, slop = 3) {
    if (clusters.length === 0 || !cloud.scale) return -1;
    const k = view.scale / cloud.scale;
    let best = -1;
    let bestDistance = Infinity;
    for (let c = 0; c < clusters.length; c++) {
      const cluster = clusters[c];
      const dx = cluster.x * view.scale + view.offsetX - px;
      const dy = cluster.y * view.scale + view.offsetY - py;
      const reach = cluster.glow * 0.45 * k + slop;
      const d = dx * dx + dy * dy;
      if (d <= reach * reach && d < bestDistance) {
        bestDistance = d;
        best = c;
      }
    }
    return best;
  }

  /// Fly to a group, framing the points it holds. At least doubling the zoom,
  /// so a click always makes progress even on a tight knot, and at most 4x,
  /// so a click opens the group up rather than losing everything around it.
  let flight = 0;
  function zoomTo(cluster) {
    if (width <= 0 || height <= 0) return;
    const pad = 60;
    const spanX = Math.max(cluster.maxX - cluster.minX, 1e-6);
    const spanY = Math.max(cluster.maxY - cluster.minY, 1e-6);
    const fitScale = Math.min((width - pad * 2) / spanX, (height - pad * 2) / spanY);
    const from = {
      scale: view.scale,
      x: (width / 2 - view.offsetX) / view.scale,
      y: (height / 2 - view.offsetY) / view.scale,
    };
    const to = {
      scale: Math.min(Math.max(fitScale, view.scale * 2), view.scale * 4),
      x: (cluster.minX + cluster.maxX) / 2,
      y: (cluster.minY + cluster.maxY) / 2,
    };

    // Scale eases in log space, so the zoom feels even from start to end.
    const began = performance.now();
    const duration = 280;
    const id = ++flight;
    const step = (now) => {
      if (id !== flight) return;
      const t = Math.min(1, (now - began) / duration);
      const e = 1 - Math.pow(1 - t, 3);
      const scale = Math.exp(Math.log(from.scale) + (Math.log(to.scale) - Math.log(from.scale)) * e);
      const cx = from.x + (to.x - from.x) * e;
      const cy = from.y + (to.y - from.y) * e;
      view.scale = scale;
      view.offsetX = width / 2 - cx * scale;
      view.offsetY = height / 2 - cy * scale;
      draw();
      if (t < 1) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  }

  // A pan or a wheel tick can fire several times between two frames. Painting
  // each one is wasted work that arrives on screen as lag, so collapse them.
  let pending = false;
  function schedule() {
    if (pending) return;
    pending = true;
    requestAnimationFrame(() => {
      pending = false;
      draw();
    });
  }

  // ------------------------------------------------------------- cloud layer
  //
  // `cloud` itself is declared at the top of the file. `offX`/`offY` put a
  // layout coordinate into it: px = x * scale * dpr + offX.

  // The panel colour behind the canvas. The buffer is opaque, which turns
  // alpha compositing into a plain lerp with no per-pixel division.
  let background = null;
  function readBackground() {
    const host = canvas.parentElement || canvas;
    const parsed = (getComputedStyle(host).backgroundColor || "").match(/[\d.]+/g);
    background = parsed && parsed.length >= 3
      ? [+parsed[0], +parsed[1], +parsed[2]]
      : [26, 27, 38];
  }

  // A circular coverage kernel, supersampled for a soft edge and premultiplied
  // by the layer's alpha. Rebuilt only when the radius or the dimming changes;
  // two kept, for a cloud drawn faint around the points it picks out.
  let stamps = [];
  function stampFor(radius, alpha) {
    const kept = stamps.find((k) => k.radius === radius && k.alpha === alpha);
    if (kept) return kept;
    const side = Math.ceil(radius * 2) + 2;
    const half = side / 2;
    const cov = new Uint8Array(side * side);
    const rowFrom = new Int32Array(side);
    const rowTo = new Int32Array(side);
    for (let y = 0; y < side; y++) {
      let from = -1, to = 0;
      for (let x = 0; x < side; x++) {
        let hits = 0;
        for (let sy = 0; sy < 3; sy++) {
          for (let sx = 0; sx < 3; sx++) {
            const dx = x + (sx + 0.5) / 3 - half;
            const dy = y + (sy + 0.5) / 3 - half;
            if (dx * dx + dy * dy <= radius * radius) hits++;
          }
        }
        const a = Math.round((hits / 9) * alpha * 255);
        cov[y * side + x] = a;
        if (a > 0) {
          if (from < 0) from = x;
          to = x + 1;
        }
      }
      rowFrom[y] = from < 0 ? 0 : from;
      rowTo[y] = from < 0 ? 0 : to;
    }
    const stamp = { radius, alpha, side, cov, rowFrom, rowTo, off: Math.floor(side / 2) };
    stamps = [stamp, ...stamps.slice(0, 1)];
    return stamp;
  }

  /// Rasterise every point that falls inside the buffer, by hand.
  function renderCloud() {
    const dpr = ratio();
    const vw = Math.max(1, Math.round(width * dpr));
    const vh = Math.max(1, Math.round(height * dpr));

    // Half a viewport of margin each way, so an ordinary drag never runs off
    // the buffer. Trimmed if that would make it an absurd amount of memory.
    let mx = 0, my = 0;
    for (const f of [0.5, 0.35, 0.2, 0.1, 0]) {
      mx = Math.round(vw * f);
      my = Math.round(vh * f);
      if ((vw + 2 * mx) * (vh + 2 * my) <= 4.5e6) break;
    }
    const cw = vw + 2 * mx;
    const ch = vh + 2 * my;

    if (!cloud.canvas) cloud.canvas = document.createElement("canvas");
    if (cloud.w !== cw || cloud.h !== ch) {
      cloud.canvas.width = cw;
      cloud.canvas.height = ch;
      cloud.ctx = cloud.canvas.getContext("2d");
      cloud.img = cloud.ctx.createImageData(cw, ch);
      cloud.bgRow = null;
      cloud.w = cw;
      cloud.h = ch;
    }
    if (!background) readBackground();
    if (!cloud.bgRow) {
      cloud.bgRow = new Uint8ClampedArray(cw * 4);
      for (let o = 0; o < cloud.bgRow.length; o += 4) {
        cloud.bgRow[o] = background[0];
        cloud.bgRow[o + 1] = background[1];
        cloud.bgRow[o + 2] = background[2];
        cloud.bgRow[o + 3] = 255;
      }
    }

    const d = cloud.img.data;
    const rowBytes = cw * 4;
    for (let y = 0; y < ch; y++) d.set(cloud.bgRow, y * rowBytes);

    const marking = litIds !== null;
    const dim = route.length > 0 || marking;
    // Set by Rust from the map's "every dot" chip: no thinning, no groups.
    const everyDot = window.stellyEveryDot === true;
    const S = view.scale * dpr;
    const offX = view.offsetX * dpr + mx;
    const offY = view.offsetY * dpr + my;

    clusters = [];
    hoverCluster = -1;
    hidden.fill(0);

    if (grid && n > 0) {
      const { side: gside, start, order } = grid;
      const radius = everyDot ? everyDotRadius(view.scale) : pointRadius(view.scale);
      // Picked out, the rest is barely there; under a route, only dimmed.
      const faint = stampFor(radius * dpr, marking ? 0.1 : dim ? 0.18 : 0.8);
      const bright = stampFor(radius * dpr, 0.9);
      const side = Math.max(faint.side, bright.side);

      // Layout-space extent of the buffer, widened by one stamp so a point
      // just outside still contributes the half of itself that shows.
      const pad = side;
      const lx0 = (-pad - offX) / S;
      const lx1 = (cw + pad - offX) / S;
      const ly0 = (-pad - offY) / S;
      const ly1 = (ch + pad - offY) / S;
      const cx0 = col(Math.min(lx0, lx1));
      const cx1 = col(Math.max(lx0, lx1));
      const cy0 = row(Math.min(ly0, ly1));
      const cy1 = row(Math.max(ly0, ly1));

      // Bins are BIN screen pixels wide but numbered from the layout origin,
      // floor(x * S / B), so a pan at the same scale lands every point in the
      // same bin and the groups hold still under the finger.
      const B = BIN * dpr;
      const bx0 = Math.floor(Math.min(lx0, lx1) * S / B);
      const by0 = Math.floor(Math.min(ly0, ly1) * S / B);
      const nbx = Math.floor(Math.max(lx0, lx1) * S / B) - bx0 + 1;
      const nby = Math.floor(Math.max(ly0, ly1) * S / B) - by0 + 1;
      const bins = nbx * nby;
      const least = clusterMin(view.scale);
      const binStart = new Int32Array(bins + 1);

      // Pass one: which points show at all, and how many land in each bin.
      let m = 0;
      for (let cy = cy0; cy <= cy1; cy++) {
        const base = cy * gside;
        // Cells in a row are contiguous in `order`, so one slice covers the
        // whole span rather than one lookup per cell.
        const from = start[base + cx0];
        const to = start[base + cx1 + 1];
        for (let q = from; q < to; q++) {
          const i = order[q];
          const px = xy[i * 2] * S + offX;
          const py = xy[i * 2 + 1] * S + offY;
          if (px < -pad || py < -pad || px > cw + pad || py > ch + pad) continue;
          let bx = Math.floor(xy[i * 2] * S / B) - bx0;
          let by = Math.floor(xy[i * 2 + 1] * S / B) - by0;
          if (bx < 0) bx = 0; else if (bx >= nbx) bx = nbx - 1;
          if (by < 0) by = 0; else if (by >= nby) by = nby - 1;
          const b = by * nbx + bx;
          visible[m] = i;
          visibleBin[m] = b;
          m++;
          binStart[b + 1]++;
        }
      }
      for (let b = 0; b < bins; b++) binStart[b + 1] += binStart[b];
      const cursor = binStart.slice(0, bins);
      for (let q = 0; q < m; q++) binOrder[cursor[visibleBin[q]]++] = visible[q];

      // Picked-out points are kept back and drawn last, on top, and never
      // thinned away into a group.
      const picked = [];
      const stampPoint = (i, k = faint) => {
        if (k === faint && lit[i]) {
          picked.push(i);
          return;
        }
        const { side, cov, rowFrom, rowTo, off } = k;
        const x0 = Math.round(xy[i * 2] * S + offX) - off;
        const y0 = Math.round(xy[i * 2 + 1] * S + offY) - off;
        if (x0 + side <= 0 || y0 + side <= 0 || x0 >= cw || y0 >= ch) return;

        const c = RGB[genre[i] % PALETTE.length];
        const cr = c[0], cg = c[1], cb = c[2];
        const yA = y0 < 0 ? -y0 : 0;
        const yB = y0 + side > ch ? ch - y0 : side;
        for (let yy = yA; yy < yB; yy++) {
          let a0 = rowFrom[yy], a1 = rowTo[yy];
          if (x0 + a0 < 0) a0 = -x0;
          if (x0 + a1 > cw) a1 = cw - x0;
          if (a0 >= a1) continue;
          const crow = yy * side;
          let o = ((y0 + yy) * cw + x0 + a0) * 4;
          for (let xx = a0; xx < a1; xx++, o += 4) {
            const a = cov[crow + xx];
            d[o] += ((cr - d[o]) * a) >> 8;
            d[o + 1] += ((cg - d[o + 1]) * a) >> 8;
            d[o + 2] += ((cb - d[o + 2]) * a) >> 8;
          }
        }
      };

      // How crowded each bin is, blurred over its neighbours. Thinning on the
      // raw count makes every bin edge a visible step in star density; on the
      // blurred one the sky thins out smoothly towards a crowded core.
      const crowd = new Float32Array(bins);
      for (let by = 0; by < nby; by++) {
        for (let bx = 0; bx < nbx; bx++) {
          let sum = 0, weight = 0;
          for (let dy = -1; dy <= 1; dy++) {
            const y = by + dy;
            if (y < 0 || y >= nby) continue;
            for (let dx = -1; dx <= 1; dx++) {
              const x = bx + dx;
              if (x < 0 || x >= nbx) continue;
              const w = (dx === 0 ? 2 : 1) * (dy === 0 ? 2 : 1);
              const b = y * nbx + x;
              sum += (binStart[b + 1] - binStart[b]) * w;
              weight += w;
            }
          }
          crowd[by * nbx + bx] = sum / weight;
        }
      }

      // Pass two: a sparse bin draws its stars as they are; a crowded one is
      // thinned to about `least` of them and becomes a group, whose glow
      // stands in for the rest.
      for (let b = 0; b < bins; b++) {
        const from = binStart[b];
        const to = binStart[b + 1];
        const count = to - from;
        if (count === 0) continue;
        const crowding = crowd[b] / least;
        if (everyDot || crowding < 1 || count < least) {
          for (let q = from; q < to; q++) stampPoint(binOrder[q]);
          continue;
        }

        const keep = 1 / crowding;
        let sx = 0, sy = 0;
        let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
        let lead = 0;
        for (let q = from; q < to; q++) {
          const i = binOrder[q];
          const x = xy[i * 2];
          const y = xy[i * 2 + 1];
          sx += x;
          sy += y;
          if (x < minX) minX = x;
          if (x > maxX) maxX = x;
          if (y < minY) minY = y;
          if (y > maxY) maxY = y;
          const g = genre[i];
          if (++tally[g] > tally[lead]) lead = g;
          if (rank[i] < keep || lit[i]) stampPoint(i);
          else hidden[i] = 1;
        }
        const share = tally[lead] / count;
        for (let q = from; q < to; q++) tally[genre[binOrder[q]]] = 0;

        clusters.push({
          x: sx / count,
          y: sy / count,
          count,
          genre: lead,
          share,
          glow: glowRadius(crowding),
          alpha: glowAlpha(crowding),
          minX, maxX, minY, maxY,
        });
      }

      for (const i of picked) stampPoint(i, bright);
    }

    cloud.ctx.putImageData(cloud.img, 0, 0);
    drawClusters(cloud.ctx, S, offX, offY, dpr, dim);
    cloud.offX = offX;
    cloud.offY = offY;
    cloud.scale = view.scale;
    cloud.dpr = dpr;
    cloud.dim = dim;
    cloud.everyDot = everyDot;
    cloud.lit = litVersion;
    cloud.valid = true;
    builtAt = performance.now();

    // The groups were just rebuilt, so whatever the mouse was over may now be
    // a different group, or the points that group came apart into.
    if (pointer) {
      const at = pick(pointer.x, pointer.y);
      hover = at.point;
      hoverCluster = at.group;
    }
  }

  /// Whether the buffer still reaches every corner of the viewport. When it
  /// does not, part of the screen has no points to show at all, which is worth
  /// a rebuild mid-gesture; merely being the wrong scale is not.
  function cloudCovers() {
    if (!cloud.valid) return false;
    const dpr = ratio();
    if (cloud.dpr !== dpr) return false;
    const k = view.scale / cloud.scale;
    const dx = view.offsetX * dpr - cloud.offX * k;
    const dy = view.offsetY * dpr - cloud.offY * k;
    return dx <= 0 && dy <= 0 &&
      dx + cloud.w * k >= width * dpr &&
      dy + cloud.h * k >= height * dpr;
  }

  /// True when the buffer no longer describes what should be on screen.
  function cloudStale() {
    if (!cloud.valid) return true;
    if (cloud.dpr !== ratio()) return true;
    if (cloud.dim !== (route.length > 0 || litIds !== null)) return true;
    if (cloud.lit !== litVersion) return true;
    if (cloud.everyDot !== (window.stellyEveryDot === true)) return true;
    if (cloud.scale !== view.scale) return true;
    return !cloudCovers();
  }

  /// Put the buffer on screen. A pure pan is a 1:1 crop; mid-zoom it is a
  /// scaled blit of a buffer built for a different scale, which is soft for
  /// the length of the gesture and sharp again the moment it settles.
  function blitCloud() {
    const dpr = cloud.dpr;
    ctx.save();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);

    if (cloud.scale === view.scale && dpr === ratio()) {
      let sx = Math.round(cloud.offX - view.offsetX * dpr);
      let sy = Math.round(cloud.offY - view.offsetY * dpr);
      let sw = Math.round(width * dpr);
      let sh = Math.round(height * dpr);
      let dx = 0, dy = 0;
      if (sx < 0) { dx = -sx; sw += sx; sx = 0; }
      if (sy < 0) { dy = -sy; sh += sy; sy = 0; }
      if (sx + sw > cloud.w) sw = cloud.w - sx;
      if (sy + sh > cloud.h) sh = cloud.h - sy;
      if (sw > 0 && sh > 0) {
        ctx.drawImage(cloud.canvas, sx, sy, sw, sh, dx, dy, sw, sh);
      }
    } else {
      const now = ratio();
      const k = (view.scale * now) / (cloud.scale * dpr);
      const dx = view.offsetX * now - cloud.offX * k;
      const dy = view.offsetY * now - cloud.offY * k;
      ctx.drawImage(cloud.canvas, dx, dy, cloud.w * k, cloud.h * k);
    }
    ctx.restore();
  }

  // Rebuilding costs tens of milliseconds, so it waits for the gesture to
  // stop rather than landing in the middle of one.
  let settle = 0;
  let builtAt = 0;
  function rebuildWhenIdle() {
    clearTimeout(settle);
    settle = setTimeout(() => {
      if (cloudStale()) {
        renderCloud();
        draw();
      }
    }, 90);
  }

  function draw() {
    const began = unreported ? performance.now() : 0;
    if (!loaded) {
      ctx.clearRect(0, 0, width, height);
      ctx.fillStyle = "#8b90a3";
      ctx.font = "13px system-ui, sans-serif";
      ctx.fillText("Reading the map…", 20, 30);
      return;
    }
    if (!meta.has_layout) {
      ctx.clearRect(0, 0, width, height);
      ctx.fillStyle = "#8b90a3";
      ctx.font = "13px system-ui, sans-serif";
      ctx.fillText("No layout yet, run layout from settings", 20, 30);
      return;
    }

    // First paint has nothing to blit, so it pays for the buffer up front.
    // After that, a rebuild mid-gesture is only worth its cost when the drag
    // has run off the edge of the buffer and the alternative is bare panel.
    // Rate-limited, or a fast flick spends every frame rebuilding.
    if (!cloud.valid) {
      renderCloud();
    } else if (!cloudCovers() && performance.now() - builtAt > 120) {
      renderCloud();
    }
    blitCloud();
    if (cloudStale()) rebuildWhenIdle();

    const dim = route.length > 0;

    // Under the route and the markers, which are about one track and win.
    drawRegions(dim || litIds !== null);

    // The route's own points stay at full strength while the rest is dimmed.
    // A handful of points, so the normal canvas API is fine here.
    if (dim) {
      const radius = pointRadius(view.scale);
      ctx.globalAlpha = 0.8;
      for (const i of route) {
        ctx.beginPath();
        ctx.arc(screenX(i), screenY(i), radius, 0, TAU);
        ctx.fillStyle = PALETTE[genre[i] % PALETTE.length];
        ctx.fill();
      }
      ctx.globalAlpha = 1;
    }

    // Route polyline.
    if (route.length > 1) {
      ctx.beginPath();
      route.forEach((i, k) => {
        const [x, y] = toScreen(i);
        k === 0 ? ctx.moveTo(x, y) : ctx.lineTo(x, y);
      });
      ctx.strokeStyle = "#ffffff";
      ctx.lineWidth = 1.5;
      ctx.stroke();

      route.forEach((i, k) => {
        const [x, y] = toScreen(i);
        ctx.beginPath();
        ctx.arc(x, y, 5, 0, TAU);
        ctx.fillStyle = k === 0 ? "#9ece6a" : k === route.length - 1 ? "#f7768e" : "#ffffff";
        ctx.fill();
      });
    }

    if (hoverCluster >= 0 && hoverCluster < clusters.length) clusterMarker(clusters[hoverCluster]);

    // Markers last, selection under hover, so the selected track reads as one
    // marker rather than two.
    if (selected >= 0) marker(selected, "#ffffff", true);
    if (hover >= 0 && hover !== selected) marker(hover, "#7aa2f7", false);

    placeCard();

    if (unreported && n > 0) {
      unreported = false;
      timing("map-drawn", `${n} points, ${(performance.now() - began).toFixed(1)}ms to draw`);
    }
  }

  // The selected point's card: Rust renders the box, empty, and this fills
  // it and pins it over the point every frame, so it rides along with a pan
  // or a zoom. A DOM element over the canvas rather than something drawn
  // into it, so it keeps the same size on screen at any zoom and can be
  // clicked. The canvas fills its parent, so its coordinates are the card's.
  // Moved by `transform` rather than `left`/`top`, so following the point
  // each frame costs no layout.
  //
  // Filled here so that it shows on the click itself: its title and artist
  // are in the point's label already. The cover and the album are not; Rust
  // leaves the track's row in `window.stellyCard` once it has it, which for
  // a point not seen yet is a fetch away, and the card is completed then.
  let cardAt = "";
  let cardNode = null;
  // The point the card's text is for.
  let cardFor = -1;

  function fillCard(card) {
    cardFor = selected;
    const row = window.stellyCard;
    const known = row && row.track_id === ids[selected] ? row : null;
    // "Artist - Title", or the title alone; an artist with " - " in their
    // name is split wrong until the row arrives.
    let title = meta.label(selected);
    let artist = "";
    const cut = title.indexOf(" - ");
    if (cut >= 0) {
      artist = title.slice(0, cut);
      title = title.slice(cut + 3);
    }
    const [titleNode, albumNode, artistNode] = card.querySelectorAll(".map-card-text span");
    titleNode.textContent = known ? known.title : title;
    albumNode.textContent = known ? known.album : "";
    artistNode.textContent = known ? known.artist : artist;
    card.querySelector(".cover").style.backgroundImage = known && known.image ? `url('${known.image}')` : "";
  }

  function placeCard() {
    const card = document.getElementById("map-card");
    if (!card) return;
    if (selected < 0 || width <= 0) {
      card.style.visibility = "hidden";
      return;
    }
    if (selected !== cardFor || card !== cardNode) fillCard(card);
    const [x, y] = toScreen(selected);
    const away = x < -40 || y < -40 || x > width + 40 || y > height + 40;
    card.style.visibility = away ? "hidden" : "visible";
    // Whole pixels, so the text stays sharp; the lift above the point is the
    // stylesheet's, repeated here because this replaces it.
    // Whole on the map, its tip on the point: a point near an edge has it
    // beside its middle, one near the top has it under itself.
    const half = card.offsetWidth / 2 + 8;
    const middle = width > half * 2 ? Math.min(Math.max(x, half), width - half) : width / 2;
    const under = y < card.offsetHeight + 26;
    const lift = under ? "20px" : "calc(-100% - 20px)";
    card.style.setProperty("--tip", `${Math.round(Math.min(Math.max(x - middle, 22 - half), half - 22))}px`);
    card.classList.toggle("under", under);
    const at = `translate(${Math.round(middle)}px, ${Math.round(y)}px) translate(-50%, ${lift})`;
    if (at !== cardAt || card !== cardNode) {
      card.style.transform = at;
      cardAt = at;
      cardNode = card;
    }
  }

  // Rust calls this when the selected track's row has arrived.
  window.stellyCardArrived = () => {
    cardFor = -1;
    placeCard();
  };

  /// A point worth looking at: halo, ring, core, and what it actually is.
  function marker(index, colour, persistent) {
    const [x, y] = toScreen(index);

    // Halo, so the marker separates from a dense cluster.
    ctx.beginPath();
    ctx.arc(x, y, persistent ? 15 : 12, 0, TAU);
    ctx.fillStyle = colour === "#ffffff"
      ? "rgba(255,255,255,0.12)"
      : "rgba(122,162,247,0.16)";
    ctx.fill();

    ctx.beginPath();
    ctx.arc(x, y, persistent ? 9 : 7.5, 0, TAU);
    ctx.strokeStyle = colour;
    ctx.lineWidth = 2;
    ctx.stroke();

    // A filled core keeps the marker legible once the ring is bigger than
    // the point it is ringing.
    ctx.beginPath();
    ctx.arc(x, y, 3, 0, TAU);
    ctx.fillStyle = colour;
    ctx.fill();

    // The selected point keeps a second, wider ring so it stays
    // distinguishable from whatever is merely under the cursor.
    if (persistent) {
      ctx.beginPath();
      ctx.arc(x, y, 13, 0, TAU);
      ctx.strokeStyle = colour;
      ctx.globalAlpha = 0.45;
      ctx.lineWidth = 1;
      ctx.stroke();
      ctx.globalAlpha = 1;
    }

    // The selected point has its card instead.
    const text = meta.label(index);
    if (text && !persistent) label(text, x, y, colour);
  }

  /// A group under the cursor: a ring, and what it holds.
  function clusterMarker(cluster) {
    const x = cluster.x * view.scale + view.offsetX;
    const y = cluster.y * view.scale + view.offsetY;
    const r = cluster.glow * 0.45 * (view.scale / cloud.scale);
    ctx.beginPath();
    ctx.arc(x, y, r, 0, TAU);
    ctx.strokeStyle = "#ffffff";
    ctx.globalAlpha = 0.45;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.globalAlpha = 1;

    const name = (meta.genres && meta.genres[cluster.genre]) || "unknown genre";
    const what = cluster.share >= 0.95 ? name : `mostly ${name}`;
    label(`${formatCount(cluster.count)} tracks · ${what}`, x, y, "#ffffff");
  }

  function roundRect(x, y, w, h, r) {
    ctx.beginPath();
    ctx.moveTo(x + r, y);
    ctx.arcTo(x + w, y, x + w, y + h, r);
    ctx.arcTo(x + w, y + h, x, y + h, r);
    ctx.arcTo(x, y + h, x, y, r);
    ctx.arcTo(x, y, x + w, y, r);
    ctx.closePath();
  }

  /// Name the point, flipping the chip rather than clamping it, a chip
  /// pinned to the edge covers what you are trying to read.
  function label(text, x, y, colour) {
    ctx.font = "12px system-ui, -apple-system, sans-serif";
    const padX = 8;
    const h = 22;
    const maxWidth = Math.min(280, width - 16);
    let shown = text;
    let w = ctx.measureText(shown).width + padX * 2;
    if (w > maxWidth) {
      while (shown.length > 4 && ctx.measureText(shown + "…").width + padX * 2 > maxWidth) {
        shown = shown.slice(0, -1);
      }
      shown += "…";
      w = ctx.measureText(shown).width + padX * 2;
    }

    let lx = x + 16;
    let ly = y - h - 12;
    if (lx + w > width - 6) lx = x - w - 16;
    if (lx < 6) lx = 6;
    if (ly < 6) ly = y + 16;
    if (ly + h > height - 6) ly = height - h - 6;

    ctx.fillStyle = "rgba(18,19,26,0.94)";
    roundRect(lx, ly, w, h, 6);
    ctx.fill();
    ctx.strokeStyle = colour;
    ctx.globalAlpha = 0.7;
    ctx.lineWidth = 1;
    ctx.stroke();
    ctx.globalAlpha = 1;

    ctx.fillStyle = "#e5e7ef";
    ctx.textBaseline = "middle";
    ctx.fillText(shown, lx + padX, ly + h / 2);
  }

  /// Nearest point to a screen position, searched through the grid. This runs
  /// on every mousemove, so it must not depend on the size of the corpus:
  /// only the cells within `maxDistance` are visited.
  function nearest(px, py, maxDistance = 14) {
    if (!grid) return -1;
    const reach = maxDistance / view.scale;
    const lx = (px - view.offsetX) / view.scale;
    const ly = (py - view.offsetY) / view.scale;
    const cx0 = col(lx - reach);
    const cx1 = col(lx + reach);
    const cy0 = row(ly - reach);
    const cy1 = row(ly + reach);

    const { side, start, order } = grid;
    let best = -1;
    let bestDistance = maxDistance * maxDistance;
    for (let cy = cy0; cy <= cy1; cy++) {
      const base = cy * side;
      const from = start[base + cx0];
      const to = start[base + cx1 + 1];
      for (let k = from; k < to; k++) {
        const i = order[k];
        // Inside a group: the group answers for it, see `clusterAt`.
        if (hidden[i]) continue;
        const dx = screenX(i) - px;
        const dy = screenY(i) - py;
        const d = dx * dx + dy * dy;
        if (d < bestDistance) {
          bestDistance = d;
          best = i;
        }
      }
    }
    return best;
  }

  /// What a pointer at a screen position is on. A star right under it wins,
  /// since crowded patches still show some; then the group whose glow it is
  /// in; then the nearest star within the usual reach.
  function pick(px, py, reach = 14, slop = 3) {
    const close = nearest(px, py, Math.min(6, reach));
    if (close >= 0) return { point: close, group: -1 };
    const group = clusterAt(px, py, slop);
    if (group >= 0) return { point: -1, group };
    return { point: nearest(px, py, reach), group: -1 };
  }

  let dragging = false;
  let dragMoved = false;
  let last = { x: 0, y: 0 };

  canvas.addEventListener("mousedown", (e) => {
    // The left button only: the side ones are back and forward, see back.js.
    if (e.button !== 0) return;
    flight++;
    dragging = true;
    dragMoved = false;
    last = { x: e.offsetX, y: e.offsetY };
  });

  canvas.addEventListener("mousemove", (e) => {
    if (dragging) {
      view.offsetX += e.offsetX - last.x;
      view.offsetY += e.offsetY - last.y;
      last = { x: e.offsetX, y: e.offsetY };
      dragMoved = true;
      schedule();
      return;
    }
    pointer = { x: e.offsetX, y: e.offsetY };
    const { point: found, group } = pick(e.offsetX, e.offsetY);
    if (found !== hover || group !== hoverCluster) {
      hover = found;
      hoverCluster = group;
      canvas.style.cursor = found >= 0 || group >= 0 ? "pointer" : "grab";
      schedule();
    }
  });

  canvas.addEventListener("mouseleave", () => {
    pointer = null;
    if (hover < 0 && hoverCluster < 0) return;
    hover = -1;
    hoverCluster = -1;
    schedule();
  });

  window.addEventListener("mouseup", () => {
    dragging = false;
  });

  // When a finger last picked something: the click the webview makes of that
  // tap is the same one, and is not to play it twice.
  let touchedAt = -Infinity;

  canvas.addEventListener("click", (e) => {
    if (dragMoved || performance.now() - touchedAt < 800) return;
    const { point: found, group } = pick(e.offsetX, e.offsetY);
    if (group >= 0) {
      zoomTo(clusters[group]);
      return;
    }
    if (found >= 0) {
      selected = found;
      schedule();
      // Now rather than on the next frame: the card is the answer to the
      // click.
      placeCard();
      // Small message: exactly what eval is for.
      dioxus.send({ type: "select", track_id: ids[found] });
    } else if (selected >= 0) {
      // Clicking the background clears the selection, the way clicking beside
      // a list clears that. Guarded on there being one, so an idle click on
      // empty space does not wake every effect watching the selection.
      selected = -1;
      schedule();
      dioxus.send({ type: "select", track_id: null });
    }
  });

  // Right-click a point for the same actions its row has. The canvas is the
  // one surface with no rows to right-click, which left the map able to
  // select a track and nothing else.
  canvas.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const found = nearest(e.offsetX, e.offsetY);
    if (found < 0) return;
    selected = found;
    schedule();
    dioxus.send({ type: "menu", track_id: ids[found], x: e.clientX, y: e.clientY });
  });

  canvas.addEventListener("wheel", (e) => {
    e.preventDefault();
    flight++;
    const factor = Math.exp(-e.deltaY * 0.001);
    view.offsetX = e.offsetX - (e.offsetX - view.offsetX) * factor;
    view.offsetY = e.offsetY - (e.offsetY - view.offsetY) * factor;
    view.scale *= factor;
    schedule();
  }, { passive: false });

  // ------------------------------------------------------------------ touch
  //
  // A webview synthesises click from tap, but not pan or zoom. One finger
  // pans, two pinch; tap sets `hover`, the only way to see a label.

  let touchStart = null;
  // Finger separation at the last sample, and how many fingers it was measured
  // from, a delta is only meaningful within one gesture shape.
  let pinch = 0;
  let touchCount = 0;

  // Called on every move, so from the cached rect: measuring here would force
  // a layout per touch event.
  function centre(touches) {
    if (!placed) measure();
    let x = 0;
    let y = 0;
    for (const t of touches) {
      x += t.clientX - left;
      y += t.clientY - top;
    }
    return { x: x / touches.length, y: y / touches.length };
  }

  function spread(touches) {
    const dx = touches[0].clientX - touches[1].clientX;
    const dy = touches[0].clientY - touches[1].clientY;
    return Math.hypot(dx, dy);
  }

  /// Re-measure the gesture from the fingers that are down right now.
  function reseed(touches) {
    if (touches.length === 0) {
      pinch = 0;
      touchCount = 0;
      return;
    }
    last = centre(touches);
    pinch = touches.length >= 2 ? spread(touches) : 0;
    touchCount = touches.length;
  }

  // Long press is the touch equivalent of the right-click above. The
  // document-wide handler in long-press.js only fires inside `[data-menu]`,
  // which a canvas has no way to be: a point is a coordinate, not an element.
  let pressTimer = null;
  let pressFired = false;

  const cancelPress = () => {
    if (pressTimer !== null) clearTimeout(pressTimer);
    pressTimer = null;
  };

  canvas.addEventListener("touchstart", (e) => {
    // A gesture starts with the first finger. Later fingers must not restart
    // it, or a pinch gets counted as a tap.
    if (touchCount === 0) {
      flight++;
      dragMoved = false;
      touchStart = centre(e.touches);
      pressFired = false;
      cancelPress();
      if (e.touches.length === 1) {
        const point = { x: touchStart.x, y: touchStart.y };
        const client = { x: e.touches[0].clientX, y: e.touches[0].clientY };
        pressTimer = setTimeout(() => {
          pressTimer = null;
          if (dragMoved) return;
          const found = nearest(point.x, point.y, 22);
          if (found < 0) return;
          pressFired = true;
          selected = found;
          hover = found;
          schedule();
          dioxus.send({ type: "menu", track_id: ids[found], x: client.x, y: client.y });
        }, 500);
      }
    } else {
      // A second finger means a pinch, not a press.
      cancelPress();
    }
    reseed(e.touches);
  }, { passive: true });

  canvas.addEventListener("touchmove", (e) => {
    e.preventDefault();

    // Finger count changed, so `last` describes a different gesture.
    // Re-measure rather than subtracting incomparable positions, that jumped
    // the map by half the finger separation when one finger left a pinch.
    if (e.touches.length !== touchCount) {
      reseed(e.touches);
      return;
    }

    if (e.touches.length >= 2) {
      const now = spread(e.touches);
      const mid = centre(e.touches);
      if (pinch > 0 && now > 0) {
        const factor = now / pinch;
        view.offsetX = mid.x - (mid.x - view.offsetX) * factor;
        view.offsetY = mid.y - (mid.y - view.offsetY) * factor;
        view.scale *= factor;
      }
      // Two fingers pan as well as zoom, by however far their midpoint went.
      view.offsetX += mid.x - last.x;
      view.offsetY += mid.y - last.y;
      pinch = now;
      last = mid;
      dragMoved = true;
      schedule();
      return;
    }

    const at = centre(e.touches);
    view.offsetX += at.x - last.x;
    view.offsetY += at.y - last.y;
    last = at;
    // A few pixels of slop, or every tap counts as a drag and never selects.
    if (touchStart && Math.hypot(at.x - touchStart.x, at.y - touchStart.y) > 8) {
      dragMoved = true;
    }
    schedule();
  }, { passive: false });

  canvas.addEventListener("touchend", (e) => {
    // Fingers still down: the gesture continues in a new shape, so re-measure
    // from what remains instead of carrying the old midpoint forward.
    if (e.touches.length > 0) {
      reseed(e.touches);
      return;
    }

    reseed(e.touches);
    cancelPress();
    // The press already opened a menu; ending it must not also select.
    if (pressFired) {
      pressFired = false;
      return;
    }
    if (dragMoved || !touchStart) return;
    touchedAt = performance.now();

    const { point: found, group } = pick(touchStart.x, touchStart.y, 22, 8);
    if (group >= 0) {
      zoomTo(clusters[group]);
      return;
    }
    if (found >= 0) {
      selected = found;
      // No cursor means no hover; showing the label for what was just tapped
      // is the closest equivalent.
      hover = found;
      schedule();
      placeCard();
      dioxus.send({ type: "select", track_id: ids[found] });
    } else if (selected >= 0) {
      selected = -1;
      hover = -1;
      schedule();
      dioxus.send({ type: "select", track_id: null });
    }
  }, { passive: true });

  // Android hands the gesture to the system mid-flight often enough that a
  // missing handler here leaves `touchCount` stale until the next touchstart.
  canvas.addEventListener("touchcancel", (e) => {
    reseed(e.touches);
    cancelPress();
    dragMoved = true;
  }, { passive: true });

  // Rust calls this when the selection changes elsewhere, the in-space list,
  // an "in space" button, a generated route.
  window.stellySetSelected = (trackId) => {
    if (trackId === null || trackId === undefined) {
      selected = -1;
      schedule();
      return;
    }

    const found = byId.get(trackId);
    if (found === undefined) return;

    selected = found;

    // Bring it into view, but do not re-centre a point that is already
    // plainly visible.
    const x = screenX(found);
    const y = screenY(found);
    const margin = 40;
    // A hidden pane measures 0x0; leave the view alone rather than centring
    // on a rectangle that does not exist yet.
    if (width > 0 && height > 0 &&
        (x < margin || y < margin || x > width - margin || y > height - margin)) {
      view.offsetX += width / 2 - x;
      view.offsetY += height / 2 - y;
    }

    schedule();
  };

  // Rust calls this when a path is built. Ids only, tiny payload.
  // Rust has set `window.stellyEveryDot`. Rebuilt on the next frame rather
  // than once the map is idle, it is a click on the map itself.
  window.stellySetEveryDot = () => {
    cloud.valid = false;
    schedule();
  };

  // Rust calls this when the "likes" or "heard" chip changes: the track ids
  // to pick out, or null for none. Rebuilt on the next frame, like
  // `stellySetEveryDot`, it is a click on the map itself.
  window.stellySetHighlight = (trackIds) => {
    litIds = trackIds;
    if (n === undefined) return;
    markLit();
    cloud.valid = false;
    schedule();
  };

  window.stellySetRoute = (trackIds) => {
    routeIds = trackIds;
    route = trackIds.map((id) => byId.get(id)).filter((i) => i !== undefined);
    schedule();
  };

  // Rust calls this on the first open, and whenever the points change after
  // that. The indices of the selection and the route referred to the old
  // point set, so both are found again by track id.
  window.stellyReloadPoints = async () => {
    await loadPoints();
    selected = -1;
    cardFor = -1;
    hover = -1;
    route = routeIds.map((id) => byId.get(id)).filter((i) => i !== undefined);
    // The first real points, if the map was opened before they arrived.
    if (!fitted) fitted = fit();
    schedule();
    // The indices changed, but the track id did not; re-resolve it rather
    // than leaving the map unmarked after every rebuild.
    const wanted = window.stellySelected;
    if (wanted !== undefined && wanted !== null) window.stellySetSelected(wanted);
  };

  window.addEventListener("resize", resize);
  // Any scroll may move the canvas on the page; measured again when next
  // needed rather than on each scroll event.
  document.addEventListener("scroll", () => { placed = false; }, { passive: true, capture: true });

  // The canvas can resize without the window doing so: opening the map
  // with `display: none` takes it from 0x0 to full with no resize event. `fit`
  // waits for a real rect for the same reason.
  function measured() {
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) {
      showing = false;
      return;
    }
    // A rect again after none is the map opening, whose first frame with
    // points in it is timed.
    if (!showing) {
      showing = true;
      unreported = Boolean(window.stellyTimings);
    }
    if (!fitted) fitted = fit();
    resize();
  }

  if (typeof ResizeObserver !== "undefined") {
    new ResizeObserver(measured).observe(canvas);
  }

  measured();

  // Rust may have chosen a track before this file finished loading; it leaves
  // the id here for exactly that case.
  function applyPendingSelection() {
    const wanted = window.stellySelected;
    if (wanted !== undefined && wanted !== null) {
      window.stellySetSelected(wanted);
    }
  }
  applyPendingSelection();

  // Keep the channel open so Rust can keep receiving selections.
  while (true) {
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
})();
