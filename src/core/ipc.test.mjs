import { test } from "node:test";
import assert from "node:assert/strict";
import { onDiveRecovered, player } from "./ipc.ts";

test("experimental rotor uses the targeted command and returns its config", async () => {
  const previousWindow = globalThis.window;
  const config = { experimental_russian_rotor: true, popularity_preset: "niche" };
  globalThis.window = {
    __TAURI__: {
      core: {
        invoke: async (command, args) => {
          assert.equal(command, "dive_set_experimental_russian_rotor");
          assert.deepEqual(args, { enabled: true });
          return config;
        },
      },
    },
  };
  try {
    assert.equal(await player.setExperimentalRussianRotor(true), config);
  } finally {
    globalThis.window = previousWindow;
  }
});

test("dive recovery subscribes without a payload and can be unsubscribed", async () => {
  const previousWindow = globalThis.window;
  let callback;
  let unsubscribed = false;
  globalThis.window = {
    __TAURI__: {
      event: {
        listen: async (name, handler) => {
          assert.equal(name, "dive:recovered");
          callback = handler;
          return () => {
            unsubscribed = true;
          };
        },
      },
    },
  };
  try {
    let calls = 0;
    const unlisten = onDiveRecovered(() => {
      calls += 1;
    });
    await Promise.resolve();
    callback({ payload: null });
    assert.equal(calls, 1);
    unlisten();
    assert.equal(unsubscribed, true);
  } finally {
    globalThis.window = previousWindow;
  }
});
