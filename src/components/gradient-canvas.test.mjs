import { test } from "node:test";
import assert from "node:assert/strict";
import { build } from "esbuild";

// oxlint-disable-next-line typescript/no-extraneous-class -- minimal DOM HTMLElement stub for Node tests
globalThis.HTMLElement = class {};
globalThis.customElements = { get: () => true };
globalThis.window = { innerWidth: 800, innerHeight: 400 };

const result = await build({
  entryPoints: ["src/components/gradient-canvas.ts"],
  bundle: true,
  write: false,
  format: "esm",
  platform: "node",
  loader: { ".css": "empty" },
});
const { GradientCanvas } = await import(
  `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
);

function createComponent() {
  const component = new GradientCanvas();
  const fills = [];
  component.canvas = { width: 400, height: 200 };
  component.ctx = {
    fillRect(...rect) {
      fills.push({ rect, style: this.fillStyle, operation: this.globalCompositeOperation });
    },
    createRadialGradient() {
      return { addColorStop() {} };
    },
  };
  component.toggleAttribute = () => {};
  component.gradientEnabled = false;
  return { component, fills };
}

test("solid skips repeated draws with unchanged color and size", () => {
  const { component, fills } = createComponent();
  component.draw();
  component.draw();
  component.draw();
  assert.equal(fills.length, 1);
  assert.deepEqual(fills[0].rect, [0, 0, 400, 200]);
  assert.equal(fills[0].operation, "source-over");
});

test("solid redraws when its color changes", () => {
  const { component, fills } = createComponent();
  component.draw();
  component.currentBase = { r: 100, g: 120, b: 140 };
  component.draw();
  assert.equal(fills.length, 2);
  assert.notEqual(fills[0].style, fills[1].style);
  component.draw();
  assert.equal(fills.length, 2);
});

test("solid redraws after canvas resize", () => {
  const { component, fills } = createComponent();
  component.clientWidth = 1000;
  component.clientHeight = 600;
  component.draw();
  component.resizeCanvas();
  component.draw();
  assert.equal(fills.length, 2);
  assert.deepEqual(fills[1].rect, [0, 0, 500, 300]);
  component.draw();
  assert.equal(fills.length, 2);
});

test("returning from gradient redraws solid even with unchanged color and size", () => {
  const { component, fills } = createComponent();
  component.draw();
  component.setGradientEnabled(true);
  const afterGradient = fills.length;
  assert.ok(afterGradient > 1);
  component.setGradientEnabled(false);
  assert.equal(fills.length, afterGradient + 1);
  assert.deepEqual(fills.at(-1), fills[0]);
  component.draw();
  assert.equal(fills.length, afterGradient + 1);
});
