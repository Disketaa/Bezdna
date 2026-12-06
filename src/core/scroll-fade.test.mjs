import { test } from "node:test";
import assert from "node:assert/strict";
import { syncScrollFade } from "./scroll-fade.ts";

test("fades only edges with content beyond them", () => {
  const classes = new Set();
  const element = {
    scrollHeight: 300,
    clientHeight: 100,
    scrollTop: 0,
    classList: {
      toggle(name, enabled) {
        if (enabled) classes.add(name);
        else classes.delete(name);
      },
    },
  };
  syncScrollFade(element);
  assert.deepEqual([...classes], ["scroll-fade--bottom"]);
  element.scrollTop = 100;
  syncScrollFade(element);
  assert.deepEqual([...classes].sort(), ["scroll-fade--bottom", "scroll-fade--top"]);
  element.scrollTop = 200;
  syncScrollFade(element);
  assert.deepEqual([...classes], ["scroll-fade--top"]);
  syncScrollFade(element, false);
  assert.equal(classes.size, 0);
  element.scrollHeight = 100;
  syncScrollFade(element);
  assert.equal(classes.size, 0);
});
