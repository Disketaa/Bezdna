import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { inspectUi } from "../check-ui.mjs";

function fixture(run) {
  const root = mkdtempSync(join(tmpdir(), "bezdna-ui-"));
  try {
    for (const dir of ["src/ui", "src/core", "src/layouts"])
      mkdirSync(join(root, dir), { recursive: true });
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [] }));
    run(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("empty registry and core are accepted", () =>
  fixture((root) => {
    assert.deepEqual(inspectUi(root), []);
  }));

test("unregistered custom elements and forbidden core imports are rejected", () =>
  fixture((root) => {
    writeFileSync(join(root, "src/ui/element.ts"), 'customElements.define("x-test", Element);');
    writeFileSync(join(root, "src/core/state.ts"), 'import "../dev/tool";');
    const errors = inspectUi(root).join("\n");
    assert.match(errors, /unregistered component/);
    assert.match(errors, /core cannot import/);
  }));

test("draft components cannot be imported by layouts", () =>
  fixture((root) => {
    const entry = {
      id: "x-test",
      source: "src/ui/element.ts",
      owner: "ui",
      properties: [],
      events: [],
      variants: [],
      sizes: [],
      states: [],
      dependencies: [],
      examples: [{ name: "default" }],
      status: "draft",
    };
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [entry] }));
    writeFileSync(join(root, "src/layouts/main.ts"), 'import "../ui/element";');
    assert.match(inspectUi(root).join("\n"), /draft component/);
  }));

test("CSS rules reject unauthorized values, tokens, !important and unowned styles", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    writeFileSync(join(root, "src/design/tokens.css"), ":root { --space-one: 4px; }");
    writeFileSync(
      join(root, "src/ui/element.css"),
      ".x { color: #fff !important; gap: var(--missing); }",
    );
    const errors = inspectUi(root).join("\n");
    for (const expected of [
      /unauthorized !important/,
      /arbitrary visual value/,
      /unauthorized token/,
      /unowned component style/,
    ])
      assert.match(errors, expected);
  }));

test("approved tokens and pure type imports remain allowed", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    mkdirSync(join(root, "src/styles"), { recursive: true });
    writeFileSync(join(root, "src/design/tokens.css"), ":root { --space-one: 4px; }");
    writeFileSync(join(root, "src/styles/base.css"), ".x { gap: var(--space-one); }");
    writeFileSync(join(root, "src/core/state.ts"), 'import type { Foo } from "../dev/tool";');
    assert.deepEqual(inspectUi(root), []);
  }));

test("raw controls, static inline styles and UI cycles are rejected", () =>
  fixture((root) => {
    writeFileSync(
      join(root, "src/layouts/main.ts"),
      'import "./other"; document.createElement("button"); element.style.width = "12px";',
    );
    writeFileSync(join(root, "src/layouts/other.ts"), 'import "./main";');
    const errors = inspectUi(root).join("\n");
    for (const expected of [
      /unauthorized raw control/,
      /static inline style/,
      /circular UI dependency/,
    ])
      assert.match(errors, expected);
  }));

test("registry rejects undeclared variants and missing state coverage", () =>
  fixture((root) => {
    const entry = {
      id: "x-test",
      source: "src/ui/element.ts",
      owner: "ui",
      properties: [],
      events: [],
      variants: ["primary"],
      sizes: [],
      states: ["disabled"],
      dependencies: [],
      examples: [{ name: "bad", variant: "invented" }],
      status: "draft",
    };
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [entry] }));
    const errors = inspectUi(root).join("\n");
    assert.match(errors, /Undeclared variant/);
    assert.match(errors, /Missing gallery variant/);
    assert.match(errors, /Missing gallery state/);
  }));

test("markup violations fail while registered approved markup passes", () =>
  fixture((root) => {
    const entry = {
      id: "x-test",
      source: "src/ui/element.ts",
      owner: "ui",
      properties: [],
      events: [],
      variants: ["primary"],
      sizes: [],
      states: [],
      dependencies: [],
      examples: [{ name: "primary", variant: "primary" }],
      status: "approved",
    };
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [entry] }));
    writeFileSync(
      join(root, "src/layouts/main.ts"),
      'const html = `<x-test variant="primary"></x-test>`;',
    );
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(
      join(root, "src/layouts/main.ts"),
      'const html = `<x-test variant="unknown" style="width:2px"></x-test><button></button><x-other></x-other>`;',
    );
    const errors = inspectUi(root).join("\n");
    for (const expected of [
      /undeclared variant/,
      /static inline style/,
      /unauthorized raw control/,
      /unregistered component/,
    ])
      assert.match(errors, expected);
  }));

test("dynamic imports and JSX enforce production restrictions", () =>
  fixture((root) => {
    const entry = {
      id: "x-test",
      source: "src/ui/element.ts",
      owner: "ui",
      properties: [],
      events: [],
      variants: [],
      sizes: [],
      states: [],
      dependencies: [],
      examples: [{ name: "default" }],
      status: "draft",
    };
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [entry] }));
    writeFileSync(
      join(root, "src/layouts/main.tsx"),
      'import("../ui/element"); const ui = <button />;',
    );
    const errors = inspectUi(root).join("\n");
    assert.match(errors, /draft component/);
    assert.match(errors, /unauthorized raw control/);
  }));

test("draft components may reuse declared draft dependencies only", () =>
  fixture((root) => {
    const entry = (id, source, dependencies = []) => ({
      id,
      source,
      owner: "ui",
      properties: [],
      events: [],
      variants: [],
      sizes: [],
      states: [],
      dependencies,
      examples: [{ name: "default" }],
      status: "draft",
    });
    const icon = entry("x-icon", "src/ui/icon.ts");
    const bar = entry("x-bar", "src/ui/bar.ts", ["x-icon"]);
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [icon, bar] }));
    writeFileSync(
      join(root, "src/ui/bar.ts"),
      'import "./icon"; document.createElement("x-icon");',
    );
    assert.deepEqual(inspectUi(root), []);
    bar.dependencies = [];
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [icon, bar] }));
    assert.match(inspectUi(root).join("\n"), /draft component/);
  }));

test("raw controls are limited to their canonical implementation and named development tools", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/ui/primitives"), { recursive: true });
    mkdirSync(join(root, "src/dev"), { recursive: true });
    writeFileSync(join(root, "src/ui/primitives/button.ts"), 'document.createElement("button");');
    writeFileSync(join(root, "src/dev/gallery.ts"), 'const markup = "<select></select>";');
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(join(root, "src/ui/primitives/other.ts"), 'document.createElement("button");');
    writeFileSync(join(root, "src/dev/other.ts"), 'const markup = "<input>";');
    const errors = inspectUi(root).join("\n");
    assert.match(errors, /primitives\/other.ts: unauthorized raw control button/);
    assert.match(errors, /dev\/other.ts: unauthorized raw control input/);
  }));

test("typography requires typography tokens or inherited values", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    writeFileSync(
      join(root, "src/design/tokens.css"),
      ":root { --font-family-ui: Arial; --space: 4px; }",
    );
    const path = join(root, "src/layouts/main.css");
    writeFileSync(path, ".layout { font-family: var(--font-family-ui); font: inherit; }");
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(
      path,
      ".layout { font-family: Arial; font-weight: 400; line-height: 1.5; letter-spacing: var(--space); }",
    );
    const errors = inspectUi(root).join("\n");
    for (const property of ["font-family", "font-weight", "line-height", "letter-spacing"])
      assert.ok(errors.includes("unauthorized typography value for " + property));
  }));
