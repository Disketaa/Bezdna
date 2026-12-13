import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/modules/context-menu-position.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
});
const { menuPosition } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("positions a menu within the viewport, including an oversized menu", () => {
  assert.deepEqual(menuPosition(10, 20, 100, 50, 500, 300), { x: 10, y: 20 });
  assert.deepEqual(menuPosition(490, 290, 100, 50, 500, 300), { x: 400, y: 250 });
  assert.deepEqual(menuPosition(-10, -20, 600, 400, 500, 300), { x: 0, y: 0 });
});
