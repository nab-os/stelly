// keyboard.js, with a screen of its own.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import vm from "node:vm";

test("a field the keyboard covers is brought back in sight, once", () => {
  const told = {};
  const on = {};
  let at = { top: 560, bottom: 604 };
  let brought = 0;
  let typing = false;
  const view = { scale: 1, height: 889, offsetTop: 0, addEventListener: (what, does) => (on[what] = does) };
  const window = { visualViewport: view, innerHeight: 889, innerWidth: 412 };
  const field = {
    matches: () => true,
    getBoundingClientRect: () => at,
    scrollIntoView: () => {
      brought++;
      at = { top: 200, bottom: 244 };
    },
  };
  const document = {
    activeElement: field,
    documentElement: { style: { setProperty: (name, value) => (told[name] = value) }, toggleAttribute: (name, on) => name === "data-typing" && (typing = on) },
    addEventListener: (what, does) => (on[what] = does),
  };
  const context = { window, document, matchMedia: () => ({ matches: true }), requestAnimationFrame: (does) => does() };
  vm.runInNewContext(readFileSync(new URL("../assets/keyboard.js", import.meta.url), "utf8"), context);

  on.focusin();
  assert.equal(brought, 0, "in sight as it is");
  assert.equal(typing, false, "no keyboard yet");
  // Over the page.
  view.height = 560;
  on.resize();
  on.resize();
  assert.deepEqual([brought, told["--keyboard"]], [1, "329px"]);
  // The page made shorter instead.
  at = { top: 560, bottom: 604 };
  window.innerHeight = 560;
  on.resize();
  assert.deepEqual([brought, told["--keyboard"], typing], [2, "0px", true]);
  // Turned round without one, it is shorter all the same.
  Object.assign(window, { innerHeight: 390, innerWidth: 889 });
  view.height = 390;
  on.resize();
  assert.equal(typing, false);
  window.innerWidth = 412;
  // And gone, with what was found scrolled to since.
  at = { top: -1300, bottom: -1256 };
  window.innerHeight = view.height = 889;
  on.resize();
  assert.deepEqual([brought, told["--keyboard"], typing], [2, "0px", false]);
});
