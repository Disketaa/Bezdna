import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";
const result = await build({
  entryPoints: ["src/modules/context-menu-operations.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
});
const { runContextOperation } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);
test("clipboard failures report errors whether thrown or rejected", async () => {
  let errors = 0;
  runContextOperation(
    () => {
      throw new Error("unavailable");
    },
    () => assert.fail(),
    () => errors++,
  );
  runContextOperation(
    () => Promise.reject(new Error("denied")),
    () => assert.fail(),
    () => errors++,
  );
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(errors, 2);
});
