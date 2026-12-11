import { test } from "node:test";
import assert from "node:assert/strict";
import { ImageResources } from "./image-resources.ts";

test("shared images are fetched once and released after the last owner", async () => {
  let requests = 0;
  const resources = new ImageResources(async () => {
    requests += 1;
    return new Uint8Array([1]).buffer;
  });
  const first = resources.acquire("cover");
  const second = resources.acquire("cover");
  const url = await first.url;
  assert.ok(url);
  assert.equal(await second.url, url);
  assert.equal(requests, 1);
  first.release();
  assert.equal((await fetch(url)).status, 200);
  second.release();
  await assert.rejects(fetch(url));
});

test("released pending requests cannot publish stale object URLs", async () => {
  let finish;
  const resources = new ImageResources(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const stale = resources.acquire("cover");
  await Promise.resolve();
  stale.release();
  finish(new Uint8Array([1]).buffer);
  assert.equal(await stale.url, null);
});

test("a stale response cannot replace a newer request for the same image", async () => {
  const pending = [];
  const resources = new ImageResources(() => new Promise((resolve) => pending.push(resolve)));
  const first = resources.acquire("cover");
  await Promise.resolve();
  first.release();
  const second = resources.acquire("cover");
  await Promise.resolve();
  pending[0](new Uint8Array([1]).buffer);
  pending[1](new Uint8Array([2]).buffer);
  assert.equal(await first.url, null);
  const url = await second.url;
  assert.deepEqual([...new Uint8Array(await (await fetch(url)).arrayBuffer())], [2]);
  resources.dispose();
});

test("dispose revokes loaded images and discards pending responses", async () => {
  let finish;
  const resources = new ImageResources((url) =>
    url === "ready"
      ? Promise.resolve(new Uint8Array([1]).buffer)
      : new Promise((resolve) => {
          finish = resolve;
        }),
  );
  const loaded = resources.acquire("ready");
  const pending = resources.acquire("pending");
  const url = await loaded.url;
  resources.dispose();
  finish(new Uint8Array([2]).buffer);
  assert.equal(await pending.url, null);
  await assert.rejects(fetch(url));
  loaded.release();
  pending.release();
});
