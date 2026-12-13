import test from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

const result = await build({
  entryPoints: ["src/modules/window-titlebar.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  plugins: [
    {
      name: "window-stubs",
      setup(bundler) {
        bundler.onResolve({ filter: /(?:core\/ipc|core\/i18n|\.\/titlebar)$/ }, (args) => ({
          path: args.path,
          namespace: "window-stubs",
        }));
        bundler.onLoad({ filter: /.*/, namespace: "window-stubs" }, (args) => ({
          contents: args.path.endsWith("ipc")
            ? "export const windowControls = globalThis.testWindowControls;"
            : args.path.endsWith("i18n")
              ? "export const t = (key) => key;"
              : "export class BezdnaTitlebar {}",
          loader: "js",
        }));
      },
    },
  ],
});

function deferred() {
  let resolve;
  const promise = new Promise((done) => (resolve = done));
  return { promise, resolve };
}

const queries = [];
const toggles = [];
globalThis.testWindowControls = {
  isMaximized: () => {
    const request = deferred();
    queries.push(request);
    return request.promise;
  },
  toggleMaximize: () => {
    const request = deferred();
    toggles.push(request);
    return request.promise;
  },
  minimize: async () => {},
  close: async () => {},
};
const { bindWindowTitlebar } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

test("stale window queries cannot override newer resize or maximize actions", async () => {
  queries.length = 0;
  toggles.length = 0;
  globalThis.document = { body: { dataset: {} } };
  globalThis.window = new EventTarget();
  let frame;
  globalThis.requestAnimationFrame = (callback) => {
    frame = callback;
    return 1;
  };
  globalThis.cancelAnimationFrame = () => {};
  const titlebar = new EventTarget();
  const dispose = bindWindowTitlebar(titlebar);
  frame();
  const action = new Event("titlebar-action");
  action.detail = { action: "maximize" };
  titlebar.dispatchEvent(action);
  window.dispatchEvent(new Event("resize"));
  frame();
  queries[0].resolve(false);
  toggles[0].resolve(true);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(titlebar.maximized, undefined);
  frame();
  queries[1].resolve(true);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(titlebar.maximized, true);
  assert.equal(document.body.dataset.maximized, "true");
  window.dispatchEvent(new Event("resize"));
  frame();
  dispose();
  queries[2].resolve(false);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(titlebar.maximized, true);
});
