import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build } from "esbuild";
import ts from "typescript";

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

test("registry describes the public API of every registered component", () => {
  const lifecycle = new Set([
    "connectedCallback",
    "disconnectedCallback",
    "attributeChangedCallback",
  ]);
  for (const entry of registry) {
    const source = ts.createSourceFile(
      entry.source,
      readFileSync(entry.source, "utf8"),
      ts.ScriptTarget.Latest,
      true,
    );
    const component = source.statements.find(
      (statement) =>
        ts.isClassDeclaration(statement) &&
        statement.modifiers?.some((modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword) &&
        statement.heritageClauses?.some((clause) =>
          clause.types.some((type) => type.expression.getText(source) === "HTMLElement"),
        ),
    );
    assert.ok(component, `No exported component class in ${entry.source}`);
    const properties = new Set();
    const methods = new Set();
    for (const member of component.members) {
      if (
        !member.name ||
        member.modifiers?.some((modifier) =>
          [
            ts.SyntaxKind.PrivateKeyword,
            ts.SyntaxKind.ProtectedKeyword,
            ts.SyntaxKind.StaticKeyword,
          ].includes(modifier.kind),
        )
      )
        continue;
      const name = member.name.getText(source);
      if (lifecycle.has(name)) continue;
      if (
        ts.isMethodDeclaration(member) ||
        (ts.isPropertyDeclaration(member) &&
          member.initializer &&
          (ts.isArrowFunction(member.initializer) || ts.isFunctionExpression(member.initializer)))
      )
        methods.add(name);
      else if (ts.isPropertyDeclaration(member) || ts.isAccessor(member)) properties.add(name);
    }
    assert.deepEqual(
      [...properties].sort(),
      [...entry.properties].sort(),
      `${entry.id} properties`,
    );
    assert.deepEqual([...methods].sort(), [...(entry.methods ?? [])].sort(), `${entry.id} methods`);
    const customEvents = new Set();
    const collectEvents = (node) => {
      if (
        ts.isNewExpression(node) &&
        node.expression.getText(source) === "CustomEvent" &&
        node.arguments?.[0] &&
        ts.isStringLiteral(node.arguments[0])
      )
        customEvents.add(node.arguments[0].text);
      ts.forEachChild(node, collectEvents);
    };
    collectEvents(component);
    assert.deepEqual(
      [...customEvents].sort(),
      entry.events.filter((event) => event !== "click").sort(),
      `${entry.id} custom events`,
    );
  }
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
  if (id === "bezdna-button") {
    test("disabling a button dismisses its active tooltip", () => {
      const button = new Component();
      let dismissed = 0;
      button.tooltip = { dismiss: () => dismissed++ };
      button.disabled = true;
      assert.equal(button.control.disabled, true);
      assert.equal(dismissed, 1);
    });
  }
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
