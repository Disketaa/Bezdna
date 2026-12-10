import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/core/updater.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  plugins: [
    {
      name: "update-dependencies",
      setup(plugin) {
        plugin.onResolve({ filter: /^\.\/(ipc|modal-state)$/ }, (args) => ({
          path: args.path,
          namespace: "mock",
        }));
        plugin.onLoad({ filter: /.*/, namespace: "mock" }, (args) => ({
          contents:
            args.path === "./ipc"
              ? "export const updater = globalThis.updateMock; export const onUpdateProgress = globalThis.progressMock;"
              : "export const modalState = globalThis.modalMock;",
          loader: "js",
        }));
      },
    },
  ],
});
let progressHandler;
let installed = false;
let unsubscribed = false;
const requests = [];
globalThis.updateMock = {
  check: async () => ({ version: "2", downloadUrl: "https://example.test/update", sizeBytes: 100 }),
  install: async () => {
    installed = true;
    progressHandler({ stage: "downloading", percent: 40 });
  },
  cancel: async () => {},
};
globalThis.progressMock = (handler) => {
  progressHandler = handler;
  return () => {
    unsubscribed = true;
  };
};
globalThis.modalMock = {
  isOpen: false,
  request: (kind, detail) => requests.push({ kind, detail }),
};
const { UpdateState } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("update checks request presentation and install only on an explicit action", async () => {
  const state = new UpdateState();
  assert.equal(await state.check(), true);
  assert.equal(requests[0].kind, "update");
  assert.equal(installed, false);
  await state.install();
  assert.equal(installed, true);
  assert.equal(state.progress.percent, 40);
  assert.equal(unsubscribed, true);
});
