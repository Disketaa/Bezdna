import { readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import ts from "typescript";
import postcss from "postcss";

const rawControls = new Set(["button", "input", "select", "textarea", "summary"]);
const rawControlOwners = new Map([
  ["src/ui/primitives/button.ts", ["button"]],
  ["src/ui/primitives/seek-bar.ts", ["input"]],
  ["src/dev/gallery.ts", ["button", "input", "select"]],
  ["src/dev/gallery-colors.ts", ["button", "select"]],
  ["src/dev/layout-inspector.ts", ["button"]],
]);

const namedColorKeywords = new Set([
  "auto",
  "currentcolor",
  "dashed",
  "dotted",
  "double",
  "groove",
  "hidden",
  "inherit",
  "initial",
  "inset",
  "none",
  "outset",
  "revert",
  "revert-layer",
  "ridge",
  "solid",
  "transparent",
  "unset",
]);
const colorProperties =
  /^(?:color|background|background-color|border|border-(?:top|right|bottom|left)(?:-color)?|border-color|outline|outline-color|fill|stroke|caret-color|text-decoration-color|column-rule-color|box-shadow|text-shadow)$/;

function insideKeyframes(node) {
  let parent = node.parent;
  while (parent) {
    if (parent.type === "atrule" && /keyframes$/i.test(parent.name)) return true;
    parent = parent.parent;
  }
  return false;
}

function unauthorizedColorValue(decl) {
  if (!colorProperties.test(decl.prop)) return null;
  const value = decl.value.trim();
  if (/^(?:transparent|currentcolor|none|inherit|initial|unset|revert|revert-layer)$/i.test(value))
    return null;
  const rest = value
    .replace(/var\(\s*--[\w-]+\s*\)/g, " ")
    .replace(/\b\d+(?:\.\d+)?(?:px|rem|em|%|ch|vw|vh)?\b/g, " ")
    .toLowerCase();
  for (const word of rest.match(/[a-z-]+/g) ?? []) if (!namedColorKeywords.has(word)) return word;
  return null;
}

function unauthorizedOpacity(decl) {
  if (decl.prop !== "opacity" || insideKeyframes(decl)) return false;
  const value = decl.value.trim();
  return !(
    /^(?:0|1|100%|0%)$/.test(value) ||
    /^var\(\s*--alpha-\d+\s*\)$/.test(value) ||
    /^(?:inherit|initial|unset|revert|revert-layer)$/i.test(value)
  );
}

function unauthorizedControl(path, tag) {
  return rawControls.has(tag) && !rawControlOwners.get(path)?.includes(tag);
}

function referencesComponent(selector, id) {
  return new RegExp(`(^|[^\\w-])${id}(?![-A-Za-z0-9])`).test(selector);
}

function unauthorizedTypography(path, decl, tokens, devTokens) {
  if (!/^(?:font(?:-.+)?|line-height|letter-spacing|word-spacing)$/.test(decl.prop)) return false;
  if (path === "src/design/typography.css" && decl.parent?.name === "font-face") return false;
  const token = /^var\(\s*(--[\w-]+)\s*\)$/.exec(decl.value)?.[1];
  return (
    !["inherit", "unset", "initial", "revert", "revert-layer"].includes(decl.value) &&
    !(
      token &&
      ((tokens.has(token) &&
        /^(?:--font-|--line-height-|--letter-spacing-|--word-spacing-)/.test(token)) ||
        (path.startsWith("src/dev/") && devTokens.has(token) && token.startsWith("--dev-font-")))
    )
  );
}

export function inspectUi(root) {
  const errors = [];
  const registry = JSON.parse(readFileSync(join(root, "src/ui/registry.json"), "utf8"));
  const entries = registry.components;
  const ids = new Set();
  const sources = new Set();
  for (const entry of entries) {
    for (const key of [
      "id",
      "source",
      "owner",
      "properties",
      "events",
      "variants",
      "sizes",
      "states",
      "dependencies",
      "examples",
      "status",
    ]) {
      if (!(key in entry)) errors.push(`Registry entry missing ${key}`);
    }
    if (ids.has(entry.id)) errors.push(`Duplicate component: ${entry.id}`);
    if (sources.has(entry.source)) errors.push(`Duplicate component source: ${entry.source}`);
    ids.add(entry.id);
    sources.add(entry.source);
    if (!["draft", "approved", "deprecated"].includes(entry.status))
      errors.push(`Invalid status: ${entry.id}`);
    if (!Array.isArray(entry.examples) || !entry.examples.length)
      errors.push(`Missing gallery examples: ${entry.id}`);
    for (const variant of entry.variants ?? [])
      if (!(entry.examples ?? []).some((example) => example.variant === variant))
        errors.push(`Missing gallery variant ${variant}: ${entry.id}`);
    for (const size of entry.sizes ?? [])
      if (!(entry.examples ?? []).some((example) => String(example.properties?.size) === size))
        errors.push(`Missing gallery size ${size}: ${entry.id}`);
    for (const state of entry.states ?? [])
      if (!(entry.examples ?? []).some((example) => example.state === state))
        errors.push(`Missing gallery state ${state}: ${entry.id}`);
    for (const example of entry.examples ?? []) {
      if (example.variant && !(entry.variants ?? []).includes(example.variant))
        errors.push(`Undeclared variant ${example.variant}: ${entry.id}`);
      if (example.state && !(entry.states ?? []).includes(example.state))
        errors.push(`Undeclared state ${example.state}: ${entry.id}`);
      if (
        example.properties?.size !== undefined &&
        !(entry.sizes ?? []).includes(String(example.properties.size))
      )
        errors.push(`Undeclared size ${example.properties.size}: ${entry.id}`);
    }
  }
  const files = [];
  const cssFiles = [];
  const graph = new Map();
  function walk(dir) {
    for (const item of readdirSync(dir, { withFileTypes: true })) {
      const file = join(dir, item.name);
      if (item.isDirectory()) walk(file);
      else if (/\.tsx?$/.test(file)) files.push(file);
      else if (file.endsWith(".css")) cssFiles.push(file);
    }
  }
  walk(join(root, "src"));
  const designDir = join(root, "src/design");
  const palettePath = join(designDir, "colors.css");
  const designTokenFiles = new Set();
  try {
    for (const name of readdirSync(designDir))
      if (name.endsWith(".css")) designTokenFiles.add(join(designDir, name));
  } catch (error) {
    if (error.code !== "ENOENT") errors.push(`Invalid design tokens: ${error.message}`);
  }
  const tokenNames = new Set();
  const tokenValues = new Map();
  const paletteTokens = new Set();
  for (const file of designTokenFiles) {
    try {
      postcss.parse(readFileSync(file, "utf8")).walkDecls((decl) => {
        if (!decl.prop.startsWith("--")) return;
        tokenNames.add(decl.prop);
        tokenValues.set(decl.prop, decl.value);
        if (decl.prop.startsWith("--palette-")) paletteTokens.add(decl.prop);
      });
    } catch (error) {
      errors.push(`Invalid tokens: ${error.message}`);
    }
  }
  const approvedPalette = new Set();
  try {
    const approvals = JSON.parse(readFileSync(join(designDir, "palette-approvals.json"), "utf8"));
    if (
      !approvals.approved ||
      typeof approvals.approved !== "object" ||
      Array.isArray(approvals.approved)
    ) {
      errors.push("Palette approvals must map tokens to approved values");
    } else {
      for (const [token, value] of Object.entries(approvals.approved)) {
        if (typeof token !== "string" || !token.startsWith("--palette-"))
          errors.push(`Invalid approved palette token: ${String(token)}`);
        else if (
          typeof value !== "string" ||
          tokenValues.get(token)?.toLowerCase() !== value.toLowerCase()
        )
          errors.push(`Approved palette value changed: ${token}`);
        else approvedPalette.add(token);
      }
    }
  } catch (error) {
    if (error.code !== "ENOENT") errors.push(`Invalid palette approvals: ${error.message}`);
  }
  for (const token of approvedPalette)
    if (!paletteTokens.has(token)) errors.push(`Unknown approved palette token: ${token}`);
  const devTokens = new Set();
  const devTokensPath = join(root, "src/dev/tokens.css");
  if (cssFiles.includes(devTokensPath)) {
    postcss
      .parse(readFileSync(devTokensPath, "utf8"))
      .walkDecls((decl) => devTokens.add(decl.prop));
  }
  const productionTokens = new Map();
  for (const file of cssFiles) {
    const path = relative(root, file).replaceAll("\\", "/");
    if (path === "src/dev/tokens.css") continue;
    const designTokenFile = designTokenFiles.has(file);
    const paletteFile = file === palettePath;
    try {
      const css = postcss.parse(readFileSync(file, "utf8"), { from: file });
      css.walkDecls((decl) => {
        if (unauthorizedTypography(path, decl, tokenNames, devTokens))
          errors.push(`${path}: unauthorized typography value for ${decl.prop}`);
        if (path.startsWith("src/dev/")) return;
        if (designTokenFile) {
          if (!paletteFile && /^--(?:palette|alpha)-/.test(decl.prop))
            errors.push(`${path}: palette tokens belong to colors.css`);
          if (
            !paletteFile &&
            /(?:#[\da-f]{3,8}\b|\b(?:rgb|hsl|lab|lch|oklch|color)\s*\()/i.test(decl.value)
          )
            errors.push(`${path}: color literal outside palette`);
          return;
        }
        if (decl.important) errors.push(`${path}: unauthorized !important`);
        const interactionOverride =
          path === "src/ui/primitives/button.css" &&
          decl.parent?.type === "rule" &&
          [
            'bezdna-button > button:active,\nbezdna-button[data-preview="pressed"] > button',
            'bezdna-button[variant="close"] > button:active,\nbezdna-button[variant="close"][data-preview="pressed"] > button',
            'bezdna-button[variant="playback"] > button[aria-pressed="true"]',
          ].includes(decl.parent.selector.replaceAll("\r\n", "\n")) &&
          ((decl.prop === "--icon-interaction-color" &&
            ["var(--color-text-primary)", "var(--color-text-inverse)"].includes(decl.value)) ||
            (decl.prop === "--icon-interaction-scale" &&
              decl.value === "var(--motion-press-scale)"));
        const iconGlowOverride =
          path === "src/ui/primitives/button.css" &&
          decl.parent?.type === "rule" &&
          decl.parent.selector ===
            'bezdna-button[variant="navigation"]:not([data-danger]) > button[aria-pressed="true"]' &&
          decl.prop === "--icon-interaction-glow" &&
          decl.value === "var(--icon-glow-active)";
        const dangerPressOverride =
          path === "src/ui/primitives/button.css" &&
          decl.parent?.type === "rule" &&
          decl.parent.selector.replaceAll("\r\n", "\n") ===
            'bezdna-button[data-danger] > button:active:not(:disabled),\nbezdna-button[data-danger][data-preview="pressed"] > button:not(:disabled)' &&
          ((decl.prop === "--icon-interaction-color" &&
            decl.value === "var(--color-text-danger)") ||
            (decl.prop === "--icon-interaction-glow" &&
              decl.value === "var(--icon-glow-active) var(--icon-glow-active)"));
        if (
          decl.prop.startsWith("--") &&
          !interactionOverride &&
          !iconGlowOverride &&
          !dangerPressOverride
        )
          errors.push(`${path}: token definition outside design tokens`);
        for (const match of decl.value.matchAll(/var\(\s*(--[\w-]+)/g)) {
          if (!tokenNames.has(match[1])) errors.push(`${path}: unauthorized token ${match[1]}`);
          else if (/^--(?:palette|alpha)-/.test(match[1])) {
            const opacityAlpha = decl.prop === "opacity" && /^--alpha-\d+$/.test(match[1]);
            if (!opacityAlpha)
              errors.push(`${path}: raw ${match[1]} must be consumed through a semantic token`);
          }
          if (!productionTokens.has(match[1])) productionTokens.set(match[1], path);
        }
        if (unauthorizedOpacity(decl))
          errors.push(`${path}: arbitrary opacity value for ${decl.prop}`);
        const color = unauthorizedColorValue(decl);
        const forcedColors =
          decl.parent?.parent?.type === "atrule" &&
          decl.parent.parent.name === "media" &&
          decl.parent.parent.params === "(forced-colors: active)" &&
          decl.prop === "outline" &&
          decl.value === "var(--focus-width) solid Highlight";
        if (color && !forcedColors)
          errors.push(`${path}: named color "${color}" requires a semantic token`);
        if (
          /(?:#[\da-f]{3,8}\b|\b(?:rgb|hsl|lab|lch|oklch|color)\s*\(|\bcolor-mix\s*\(|\b\d+(?:\.\d+)?(?:px|rem|em|ms|s)\b)/i.test(
            decl.value,
          )
        )
          errors.push(`${path}: arbitrary visual value`);
      });
      css.walkRules((rule) => {
        if (path.startsWith("src/dev/")) return;
        const owner = entries.find((entry) => entry.style === path);
        for (const entry of entries) {
          if (owner?.id === entry.id) continue;
          if (referencesComponent(rule.selector, entry.id))
            errors.push(`${path}: cross-component style override for ${entry.id}`);
        }
      });
      if (/^src\/(?:ui|modules)\//.test(path) && !entries.some((entry) => entry.style === path))
        errors.push(`${path}: unowned component style`);
    } catch (error) {
      errors.push(`${path}: invalid CSS: ${error.message}`);
    }
  }
  function paletteDependencies(token, seen) {
    const palette = new Set();
    if (seen.has(token)) return palette;
    seen.add(token);
    if (token.startsWith("--palette-")) {
      palette.add(token);
      return palette;
    }
    const value = tokenValues.get(token);
    if (!value) return palette;
    for (const match of value.matchAll(/var\(\s*(--[\w-]+)/g))
      for (const dependency of paletteDependencies(match[1], seen)) palette.add(dependency);
    return palette;
  }
  const draftReports = new Set();
  for (const [token, path] of productionTokens)
    for (const paletteToken of paletteDependencies(token, new Set())) {
      if (approvedPalette.has(paletteToken)) continue;
      const key = `${token}|${paletteToken}`;
      if (draftReports.has(key)) continue;
      draftReports.add(key);
      errors.push(`${path}: production token ${token} depends on draft palette ${paletteToken}`);
    }
  for (const file of files) {
    const path = relative(root, file).replaceAll("\\", "/");
    const source = ts.createSourceFile(
      file,
      readFileSync(file, "utf8"),
      ts.ScriptTarget.Latest,
      true,
    );
    const imports = [];
    const owner = entries.find((entry) => entry.source === path);
    const allowedDraftDependency = (entry) =>
      owner?.status === "draft" && owner.dependencies?.includes(entry.id);
    graph.set(path, imports);
    function inDevelopmentBranch(node) {
      let parent = node.parent;
      while (parent) {
        if (
          ts.isIfStatement(parent) &&
          parent.expression.getText(source) === "import.meta.env.DEV" &&
          parent.thenStatement.pos <= node.pos &&
          node.end <= parent.thenStatement.end
        )
          return true;
        parent = parent.parent;
      }
      return false;
    }
    function checkMarkup(markup) {
      for (const match of markup.matchAll(/<([a-z][\w-]*)([^>]*)>/gi)) {
        const [, tag, attributes] = match;
        if (unauthorizedControl(path, tag.toLowerCase()))
          errors.push(`${path}: unauthorized raw control ${tag}`);
        if (path.startsWith("src/dev/")) continue;
        const entry = entries.find((item) => item.id === tag);
        if (tag.includes("-") && !entry) errors.push(`${path}: unregistered component ${tag}`);
        if (entry && entry.status !== "approved" && !allowedDraftDependency(entry))
          errors.push(`${path}: ${entry.status} component ${tag} used outside development`);
        const variant = attributes.match(/\bvariant\s*=\s*["']([^"']+)["']/);
        if (entry && variant && !(entry.variants ?? []).includes(variant[1]))
          errors.push(`${path}: undeclared variant ${variant[1]}`);
        if (/\bstyle\s*=/.test(attributes)) errors.push(`${path}: static inline style`);
      }
    }
    function visit(node) {
      if (
        (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) &&
        node.text.includes("<")
      )
        checkMarkup(node.text);
      if (ts.isTemplateExpression(node)) {
        checkMarkup(node.head.text + node.templateSpans.map((span) => span.literal.text).join(""));
      }
      if (
        ts.isCallExpression(node) &&
        ts.isPropertyAccessExpression(node.expression) &&
        node.expression.name.text === "createElement" &&
        node.arguments[0] &&
        ts.isStringLiteral(node.arguments[0])
      ) {
        const tag = node.arguments[0].text;
        if (unauthorizedControl(path, tag.toLowerCase()))
          errors.push(`${path}: unauthorized raw control ${tag}`);
        const entry = entries.find((item) => item.id === tag);
        const devOnly = inDevelopmentBranch(node);
        if (tag.includes("-") && !entry && !path.startsWith("src/dev/") && !devOnly)
          errors.push(`${path}: unregistered component ${tag}`);
        if (
          entry &&
          entry.status !== "approved" &&
          !path.startsWith("src/dev/") &&
          !devOnly &&
          !allowedDraftDependency(entry)
        )
          errors.push(`${path}: ${entry.status} component ${tag} used outside development`);
      }
      if (
        ts.isBinaryExpression(node) &&
        node.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
        ts.isPropertyAccessExpression(node.left) &&
        node.left.expression.getText(source).endsWith(".style") &&
        (ts.isStringLiteral(node.right) || ts.isNumericLiteral(node.right)) &&
        !path.startsWith("src/dev/")
      )
        errors.push(`${path}: static inline style`);
      if (
        ts.isCallExpression(node) &&
        ts.isPropertyAccessExpression(node.expression) &&
        node.expression.expression.getText(source) === "customElements" &&
        node.expression.name.text === "define" &&
        !path.startsWith("src/dev/") &&
        !sources.has(path)
      )
        errors.push(`${path}: unregistered component`);
      if (
        ts.isCallExpression(node) &&
        ts.isPropertyAccessExpression(node.expression) &&
        node.expression.name.text === "setAttribute" &&
        node.arguments.length >= 2 &&
        ts.isStringLiteral(node.arguments[0]) &&
        node.arguments[0].text === "style" &&
        ts.isStringLiteral(node.arguments[1]) &&
        !path.startsWith("src/dev/")
      )
        errors.push(`${path}: static inline style`);
      if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
        const attrs = node.attributes.properties
          .map((attribute) => attribute.getText(source))
          .join(" ");
        checkMarkup(`<${node.tagName.getText(source)} ${attrs}>`);
      }
      if (
        ts.isCallExpression(node) &&
        node.expression.kind === ts.SyntaxKind.ImportKeyword &&
        node.arguments[0] &&
        ts.isStringLiteral(node.arguments[0])
      ) {
        const spec = node.arguments[0].text;
        const target = relative(root, resolve(file, "..", spec)).replaceAll("\\", "/");
        imports.push(target.replace(/\.tsx?$/, ""));
        if (
          target.startsWith("src/dev/") &&
          !path.startsWith("src/dev/") &&
          !inDevelopmentBranch(node)
        )
          errors.push(`${path}: development import must be guarded by import.meta.env.DEV`);
        if (
          path.startsWith("src/core/") &&
          (target.startsWith("src/dev/") ||
            target.endsWith(".css") ||
            entries.some(
              (item) => item.source.replace(/\.tsx?$/, "") === target.replace(/\.tsx?$/, ""),
            ))
        )
          errors.push(`${path}: core cannot import visual implementation ${target}`);
        const entry = entries.find(
          (item) => item.source.replace(/\.tsx?$/, "") === target.replace(/\.tsx?$/, ""),
        );
        if (
          entry &&
          entry.status !== "approved" &&
          !path.startsWith("src/dev/") &&
          !allowedDraftDependency(entry)
        )
          errors.push(`${path}: ${entry.status} component ${entry.id} cannot be imported`);
      }
      if (ts.isImportDeclaration(node) && ts.isStringLiteral(node.moduleSpecifier)) {
        const spec = node.moduleSpecifier.text;
        if (spec.startsWith(".")) {
          const target = relative(root, resolve(file, "..", spec)).replaceAll("\\", "/");
          const normalized = target.replace(/\.tsx?$/, "");
          imports.push(normalized);
          if (
            target.startsWith("src/dev/") &&
            !path.startsWith("src/dev/") &&
            !node.importClause?.isTypeOnly
          )
            errors.push(`${path}: static development import leaks into production`);
          if (
            path.startsWith("src/core/") &&
            !node.importClause?.isTypeOnly &&
            (target.endsWith(".css") ||
              target.startsWith("src/dev/") ||
              entries.some((entry) => entry.source.replace(/\.tsx?$/, "") === normalized))
          )
            errors.push(`${path}: core cannot import visual implementation ${target}`);
          const targetEntry = entries.find(
            (entry) => entry.source.replace(/\.tsx?$/, "") === target.replace(/\.tsx?$/, ""),
          );
          if (
            targetEntry &&
            !node.importClause?.isTypeOnly &&
            targetEntry.status !== "approved" &&
            !path.startsWith("src/dev/") &&
            !allowedDraftDependency(targetEntry)
          )
            errors.push(
              `${path}: ${targetEntry.status} component ${targetEntry.id} cannot be imported`,
            );
        }
      }
      ts.forEachChild(node, visit);
    }
    visit(source);
  }
  const visiting = new Set();
  const visited = new Set();
  function visitDependency(path) {
    if (visiting.has(path)) {
      errors.push(`${path}: circular UI dependency`);
      return;
    }
    if (visited.has(path)) return;
    visiting.add(path);
    for (const dependency of graph.get(path) ?? [])
      if (graph.has(`${dependency}.ts`) && /^src\/(ui|modules|layouts|design)\//.test(dependency))
        visitDependency(`${dependency}.ts`);
    visiting.delete(path);
    visited.add(path);
  }
  for (const path of graph.keys())
    if (/^src\/(ui|modules|layouts|design)\//.test(path)) visitDependency(path);
  return errors;
}

if (process.argv[1] && resolve(process.argv[1]) === resolve("scripts/check-ui.mjs")) {
  const errors = inspectUi(process.cwd());
  if (errors.length) {
    console.error(errors.join("\n"));
    process.exitCode = 1;
  } else console.log("UI registry and boundary checks passed");
}
