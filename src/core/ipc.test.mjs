import { test } from "node:test";
import assert from "node:assert/strict";
import { onDiveRecovered } from "./ipc.ts";

test("dive recovery subscribes without a payload and can be unsubscribed", async () => {
  const previousWindow = globalThis.window;
  let callback;
  let unsubscribed = false;
  globalThis.window = {
    __TAURI__: { event: { listen: async (name, handler) => {
      assert.equal(name, "dive:recovered");
      callback = handler;
      return () => { unsubscribed = true; };
    } } },
  };
  try {
    let calls = 0;
    const unlisten = onDiveRecovered(() => { calls += 1; });
    await Promise.resolve();
    callback({ payload: null });
    assert.equal(calls, 1);
    unlisten();
    assert.equal(unsubscribed, true);
  } finally {
    globalThis.window = previousWindow;
  }
});
