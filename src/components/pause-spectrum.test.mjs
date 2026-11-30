import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const here = dirname(fileURLToPath(import.meta.url));

function read(name) {
  return readFileSync(join(here, name), "utf8");
}

function rule(css, selector) {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const re = new RegExp(`(?:^|}|,)\\s*${escaped}\\s*(?:,[^{]*)?\\{([^}]*)\\}`);
  const match = css.match(re);
  return match ? match[1] : "";
}

function decl(block, prop) {
  const re = new RegExp(`(?:^|;)\\s*${prop}\\s*:\\s*([^;]+)`);
  const match = block.match(re);
  return match ? match[1].trim() : null;
}

test("pause and play icons share the same icon size", () => {
  const transport = read("icon-button.css");
  const pause = read("pause-spectrum.css");

  const playIcon = rule(transport, ".icon-button__icon");
  const spectrum = rule(pause, ".pause-spectrum");

  assert.equal(decl(playIcon, "width"), "var(--icon-size)");
  assert.equal(decl(playIcon, "height"), "var(--icon-size)");
  assert.equal(decl(spectrum, "width"), "var(--icon-size)");
  assert.equal(decl(spectrum, "height"), "var(--icon-size)");
});

test("pause and play sit in the same circular button", () => {
  const transport = read("icon-button.css");
  const toggle = rule(transport, ".icon-button");

  assert.equal(decl(toggle, "width"), "var(--transport-size)");
  assert.equal(decl(toggle, "height"), "var(--transport-size)");
  assert.equal(decl(toggle, "border-radius"), "50%");
});

test("pause bars keep rounded ends while animating height", () => {
  const pause = read("pause-spectrum.css");
  const bar = rule(pause, ".pause-spectrum__bar");

  assert.equal(decl(bar, "border-radius"), "var(--radius-full)");
  assert.equal(decl(bar, "height"), "100%");
});

test("pause bars are centered and match the original pause proportions", () => {
  const pause = read("pause-spectrum.css");
  const bars = rule(pause, ".pause-spectrum__bars");
  const bar = rule(pause, ".pause-spectrum__bar");

  assert.equal(decl(bars, "justify-content"), "center");
  assert.equal(decl(bars, "gap"), "var(--space-1)");
  assert.equal(decl(bar, "width"), "calc(var(--icon-size) * 0.2083)");
});
