import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";

const css = readFileSync(new URL("./base.css", import.meta.url), "utf8");

test("grain uses a transparent texture with sparse, tiny dots", () => {
  const match = css.match(/background-image:\s*url\("data:image\/svg\+xml,([^"]+)"\)/);
  assert.ok(match);
  const svg = decodeURIComponent(match[1]);
  assert.match(svg, /width='192' height='192'/);
  assert.doesNotMatch(svg, /<rect|<image/);
  const radii = [...svg.matchAll(/<circle\b[^>]*\br='([^']+)'/g)].map((dot) => Number(dot[1]));
  assert.ok(radii.length > 0 && radii.length <= 10);
  assert.ok(radii.every((radius) => radius > 0 && radius <= 0.7));
  assert.doesNotMatch(css, /feTurbulence/i);
});

test("grain appears briefly and infrequently, moving between appearances", () => {
  assert.match(css, /animation:\s*noise-shift\s+3s\s+ease-in-out\s+infinite/);
  assert.match(css, /body::before\s*\{[^}]*opacity:\s*0/s);
  const keyframes = css.slice(css.indexOf("@keyframes noise-shift"), css.indexOf("::selection"));
  assert.equal((keyframes.match(/opacity:\s*var\(--noise-opacity\)/g) ?? []).length, 2);
  assert.match(keyframes, /transform:\s*translate3d\(0, 0, 0\)/);
  assert.match(keyframes, /transform:\s*translate3d\(calc\(var\(--noise-size\)/);
});

test("grain animation respects playback, visual visibility and reduced motion", () => {
  assert.match(css, /body::before\s*\{[^}]*animation:\s*noise-shift[^}]*animation-play-state:\s*paused/s);
  assert.match(css, /body\[data-playing="true"\]::before\s*\{\s*animation-play-state:\s*running/);
  assert.match(css, /html\[data-visual-hidden\] \*::before[^{]*\{\s*animation-play-state:\s*paused\s*!important/);
  assert.match(css, /@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{\s*body\[data-playing="true"\]::before\s*\{\s*animation:\s*none/);
});
