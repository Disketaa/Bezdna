import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build } from "esbuild";

class Element {
  attributes = new Map();
  setAttribute(name, value) {
    const old = this.getAttribute(name);
    this.attributes.set(name, String(value));
    if (this.constructor.observedAttributes?.includes(name))
      this.attributeChangedCallback(name, old, String(value));
  }
  getAttribute(name) {
    return this.attributes.get(name) ?? null;
  }
  removeAttribute(name) {
    const old = this.getAttribute(name);
    this.attributes.delete(name);
    if (this.constructor.observedAttributes?.includes(name))
      this.attributeChangedCallback(name, old, null);
  }
}
globalThis.HTMLElement = Element;
globalThis.document = { createElement: () => new Element() };
globalThis.customElements = { define() {}, get() {} };
const registry = JSON.parse(readFileSync("src/ui/registry.json", "utf8")).components;

test("only one tooltip is active per document", async () => {
  const result = await build({
    entryPoints: ["src/ui/primitives/tooltip.ts"],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".css": "empty" },
  });
  const { claimTooltip, releaseTooltip } = await import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
  const doc = {};
  const otherDoc = {};
  let hidden = 0;
  const first = () => hidden++;
  const second = () => hidden++;
  claimTooltip(doc, first);
  claimTooltip(otherDoc, second);
  assert.equal(hidden, 0);
  claimTooltip(doc, second);
  assert.equal(hidden, 1);
  releaseTooltip(doc, first);
  claimTooltip(doc, first);
  assert.equal(hidden, 2);
});

test("icon registry covers the icon library", async () => {
  const result = await build({
    entryPoints: ["src/ui/icons.ts"],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".svg": "text" },
  });
  const { icons } = await import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
  const examples = registry.find((entry) => entry.id === "bezdna-icon").examples;
  assert.deepEqual(
    examples.map((example) => example.properties.name).sort(),
    Object.keys(icons).sort(),
  );
});

for (const id of ["bezdna-button", "bezdna-icon", "bezdna-text"]) {
  const entry = registry.find((item) => item.id === id);
  const result = await build({
    entryPoints: [entry.source],
    bundle: true,
    write: false,
    format: "esm",
    platform: "node",
    loader: { ".css": "empty", ".svg": "text" },
  });
  const exports = await import(
    `data:text/javascript;base64,${Buffer.from(result.outputFiles[0].contents).toString("base64")}`
  );
  const Component = Object.values(exports)[0];
  test(`${id} accepts registry values and rejects unsupported properties and attributes`, () => {
    const component = new Component();
    for (const [attribute, values] of [
      ["variant", entry.variants],
      ["size", entry.sizes],
    ]) {
      if (!values.length) continue;
      for (const value of values) {
        component[attribute] = attribute === "size" && id === "bezdna-icon" ? Number(value) : value;
        assert.equal(component.getAttribute(attribute), value);
      }
      const previous = component.getAttribute(attribute);
      assert.throws(() => {
        component[attribute] = "unsupported";
      }, RangeError);
      assert.equal(component.getAttribute(attribute), previous);
      component.setAttribute(attribute, "unsupported");
      assert.equal(component.getAttribute(attribute), previous);
      component.removeAttribute(attribute);
      component.setAttribute(attribute, "unsupported");
      assert.equal(component.getAttribute(attribute), null);
    }
  });
}
