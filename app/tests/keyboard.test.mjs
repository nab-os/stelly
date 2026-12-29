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
  const view = { scale: 1, height: 889, offsetTop: 0, addEventListener: (what, does) => (on[what] = does) };
  const window = { visualViewport: view, innerHeight: 889 };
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
    documentElement: { style: { setProperty: (name, value) => (told[name] = value) } },
    addEventListener: (what, does) => (on[what] = does),
  };
  const context = { window, document, matchMedia: () => ({ matches: true }), requestAnimationFrame: (does) => does() };
  vm.runInNewContext(readFileSync(new URL("../assets/keyboard.js", import.meta.url), "utf8"), context);

  on.focusin();
  assert.equal(brought, 0, "in sight as it is");
  // Over the page.
  view.height = 560;
  on.resize();
  on.resize();
  assert.deepEqual([brought, told["--keyboard"]], [1, "329px"]);
  // The page made shorter instead.
  at = { top: 560, bottom: 604 };
  window.innerHeight = 560;
  on.resize();
  assert.deepEqual([brought, told["--keyboard"]], [2, "0px"]);
  // And gone.
  window.innerHeight = view.height = 889;
  on.resize();
  assert.deepEqual([brought, told["--keyboard"]], [2, "0px"]);
});
