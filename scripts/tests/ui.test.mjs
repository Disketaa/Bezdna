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
    writeFileSync(join(root, "src/layouts/main.ts"), 'import type { Foo } from "../ui/element";');
    assert.doesNotMatch(inspectUi(root).join("\n"), /draft component/);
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

test("registry validates gallery size coverage and examples", () =>
  fixture((root) => {
    const entry = {
      id: "x-test",
      source: "src/ui/element.ts",
      owner: "ui",
      properties: ["size"],
      events: [],
      variants: [],
      sizes: ["compact"],
      states: [],
      dependencies: [],
      examples: [{ name: "bad", properties: { size: "large" } }],
      status: "draft",
    };
    writeFileSync(join(root, "src/ui/registry.json"), JSON.stringify({ components: [entry] }));
    const errors = inspectUi(root).join("\n");
    assert.match(errors, /Missing gallery size compact/);
    assert.match(errors, /Undeclared size large/);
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

test("development imports cannot leak into production or bypass core boundaries", () =>
  fixture((root) => {
    const layout = join(root, "src/layouts/main.ts");
    writeFileSync(layout, 'if (import.meta.env.DEV) { import("../dev/tool"); }');
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(layout, 'import "../dev/tool"; import("../dev/tool");');
    let errors = inspectUi(root).join("\n");
    assert.match(errors, /static development import leaks/);
    assert.match(errors, /development import must be guarded/);
    writeFileSync(layout, "");
    writeFileSync(join(root, "src/core/state.ts"), 'import("../dev/tool");');
    errors = inspectUi(root).join("\n");
    assert.match(errors, /core cannot import visual implementation/);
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

test("components must consume semantic color tokens instead of the raw palette", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    mkdirSync(join(root, "src/layouts"), { recursive: true });
    writeFileSync(
      join(root, "src/design/colors.css"),
      ":root { --palette-violet-500: #cebafa; --alpha-12: 12%; --color-accent: var(--palette-violet-500); }",
    );
    writeFileSync(
      join(root, "src/design/palette-approvals.json"),
      JSON.stringify({ approved: { "--palette-violet-500": "#cebafa" } }),
    );
    const path = join(root, "src/layouts/main.css");
    writeFileSync(path, ".layout { color: var(--color-accent); }");
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(
      path,
      ".layout { color: var(--palette-violet-500); background: color-mix(in srgb, var(--color-accent) var(--alpha-12), transparent); }",
    );
    const errors = inspectUi(root).join("\n");
    assert.match(errors, /raw --palette-violet-500/);
    assert.match(errors, /arbitrary visual value/);
  }));

test("opacity must use alpha tokens outside animation keyframes", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    mkdirSync(join(root, "src/layouts"), { recursive: true });
    writeFileSync(join(root, "src/design/colors.css"), ":root { --alpha-12: 12%; }");
    const path = join(root, "src/layouts/main.css");
    writeFileSync(path, ".layout { opacity: 0.5; }");
    assert.match(inspectUi(root).join("\n"), /arbitrary opacity value/);
    writeFileSync(path, ".layout { opacity: var(--alpha-12); }");
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(path, "@keyframes fade { to { opacity: 0.5; } }");
    assert.deepEqual(inspectUi(root), []);
  }));

test("palette values and color literals stay inside colors.css", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    writeFileSync(join(root, "src/design/colors.css"), ":root { --palette-violet-500: #cebafa; }");
    writeFileSync(
      join(root, "src/design/theme.css"),
      ":root { --palette-violet-400: #d5c6fc; --color-surface: #ffffff; }",
    );
    const errors = inspectUi(root).join("\n");
    assert.match(errors, /palette tokens belong to colors.css/);
    assert.match(errors, /color literal outside palette/);
  }));

test("named colors require semantic tokens", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/layouts"), { recursive: true });
    writeFileSync(join(root, "src/layouts/main.css"), ".layout { color: red; }");
    assert.match(inspectUi(root).join("\n"), /named color "red"/);
  }));

test("system focus color is restricted to the forced-colors outline", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    writeFileSync(join(root, "src/design/tokens.css"), ":root { --focus-width: 2px; }");
    const path = join(root, "src/layouts/main.css");
    writeFileSync(
      path,
      "@media (forced-colors: active) { .a { outline: var(--focus-width) solid Highlight; } }",
    );
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(path, ".a { outline: var(--focus-width) solid Highlight; }");
    assert.match(inspectUi(root).join("\n"), /named color "highlight"/);
    writeFileSync(path, "@media (forced-colors: active) { .a { color: Highlight; } }");
    assert.match(inspectUi(root).join("\n"), /named color "highlight"/);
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

test("owned module styles cannot target another component", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    mkdirSync(join(root, "src/modules"), { recursive: true });
    writeFileSync(join(root, "src/design/colors.css"), ":root { --alpha-12: 12%; }");
    const entry = (id, source, style) => ({
      id,
      source,
      style,
      owner: "ui",
      properties: [],
      events: [],
      variants: [],
      sizes: [],
      states: [],
      dependencies: [],
      examples: [{ name: "default" }],
      status: "approved",
    });
    writeFileSync(
      join(root, "src/ui/registry.json"),
      JSON.stringify({
        components: [
          entry("x-bar", "src/ui/bar.ts", "src/modules/bar.css"),
          entry("x-icon", "src/ui/icon.ts", "src/ui/icon.css"),
        ],
      }),
    );
    const path = join(root, "src/modules/bar.css");
    writeFileSync(
      path,
      ".bar x-icon { opacity: var(--alpha-12); } .bar .x-icon__glyph { opacity: var(--alpha-12); }",
    );
    assert.match(inspectUi(root).join("\n"), /cross-component style override for x-icon/);
    writeFileSync(path, ".bar { opacity: var(--alpha-12); }");
    assert.deepEqual(inspectUi(root), []);
  }));

test("production styles cannot reach draft palette values", () =>
  fixture((root) => {
    mkdirSync(join(root, "src/design"), { recursive: true });
    writeFileSync(
      join(root, "src/design/colors.css"),
      ":root { --palette-neutral-50: #0e0f18; --palette-neutral-900: #f4f1fc; --color-approved: var(--palette-neutral-50); --color-draft: var(--color-intermediate); --color-intermediate: var(--palette-neutral-900); }",
    );
    writeFileSync(
      join(root, "src/design/palette-approvals.json"),
      JSON.stringify({ approved: { "--palette-neutral-50": "#0e0f18" } }),
    );
    const path = join(root, "src/layouts/main.css");
    writeFileSync(path, ".layout { color: var(--color-approved); }");
    assert.deepEqual(inspectUi(root), []);
    writeFileSync(path, ".layout { color: var(--color-draft); }");
    assert.match(
      inspectUi(root).join("\n"),
      /production token --color-draft depends on draft palette --palette-neutral-900/,
    );
    writeFileSync(
      join(root, "src/design/palette-approvals.json"),
      JSON.stringify({ approved: { "--palette-neutral-50": "#ffffff" } }),
    );
    assert.match(
      inspectUi(root).join("\n"),
      /Approved palette value changed: --palette-neutral-50/,
    );
  }));
