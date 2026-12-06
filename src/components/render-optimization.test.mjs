import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

async function loadComponent(path) {
  const result = await build({
    entryPoints: [path],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".css": "empty" },
  });
  return import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
}

test("gradient fills cover each radius while keeping screen composition", async () => {
  // oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
  globalThis.HTMLElement = class {};
  globalThis.customElements = { get: () => true };
  const { GradientCanvas } = await loadComponent("src/components/gradient-canvas.ts");
  const component = new GradientCanvas();
  const fills = [];
  const gradients = [];
  component.canvas = { width: 800, height: 400 };
  component.ctx = {
    createRadialGradient(x, y, inner, x2, y2, radius) {
      const gradient = {
        x,
        y,
        radius,
        stops: [],
        addColorStop(offset, color) {
          this.stops.push([offset, color]);
        },
      };
      gradients.push(gradient);
      return gradient;
    },
    fillRect(...rect) {
      fills.push({ rect, operation: this.globalCompositeOperation });
    },
  };
  component.draw();
  assert.deepEqual(fills[0], { rect: [0, 0, 800, 400], operation: "source-over" });
  assert.equal(gradients.length, 7);
  assert.ok(fills.slice(1).some(({ rect }) => rect[2] * rect[3] < 800 * 400));
  for (const [i, gradient] of gradients.entries()) {
    const {
      rect: [x, y, width, height],
      operation,
    } = fills[i + 1];
    assert.equal(operation, "screen");
    assert.equal(gradient.stops.at(-1)[0], 1);
    assert.match(gradient.stops.at(-1)[1], /,\s*0\)$/);
    assert.ok(x <= Math.max(0, gradient.x - gradient.radius));
    assert.ok(y <= Math.max(0, gradient.y - gradient.radius));
    assert.ok(x + width >= Math.min(800, gradient.x + gradient.radius));
    assert.ok(y + height >= Math.min(400, gradient.y + gradient.radius));
  }
});

test("progress skips redundant text and frames but repaints duration changes", async () => {
  // oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
  globalThis.HTMLElement = class {};
  globalThis.customElements = { get: () => true };
  globalThis.document = {
    hidden: false,
    createElement: () => ({ innerHTML: "", setAttribute() {} }),
    body: { append() {} },
    documentElement: {},
    addEventListener() {},
  };
  globalThis.window = { addEventListener() {} };
  globalThis.MutationObserver = class {
    observe() {}
    disconnect() {}
  };
  let frames = [];
  globalThis.requestAnimationFrame = (callback) => {
    frames.push(callback);
    return frames.length;
  };
  const { TrackProgress } = await loadComponent("src/components/track-progress.ts");
  const component = new TrackProgress();
  const attributes = { position: "10", duration: "100" };
  component.getAttribute = (name) => attributes[name] ?? null;
  component.hasAttribute = () => false;
  let writes = 0;
  const text = () => ({
    value: "",
    get textContent() {
      return this.value;
    },
    set textContent(v) {
      writes++;
      this.value = v;
    },
  });
  component.current = text();
  component.total = text();
  const paints = [];
  component.fill = { style: { setProperty: (name, value) => paints.push(value) } };
  component.apply();
  assert.deepEqual(paints, ["0.1"]);
  assert.equal(frames.length, 0);
  component.apply();
  assert.equal(writes, 2);
  assert.equal(frames.length, 1);
  attributes.duration = "200";
  component.apply();
  assert.equal(frames.length, 1);
  frames.shift()(100);
  assert.equal(paints.at(-1), "0.05");
  assert.equal(component.raf, 0);
  attributes.position = "11";
  component.apply();
  assert.equal(frames.length, 1);
  frames.shift()(200);
  assert.equal(frames.length, 1);
});
