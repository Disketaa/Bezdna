import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import ts from "typescript";

const root = process.cwd();
const errors = [];
const displayAttributes = new Set(["aria-label", "title", "placeholder", "label"]);
const displayProperties = new Set(["textContent", "innerText", "title", "placeholder"]);
const allowedText = new Set(["Bezdna"]);
const hasWords = (text) => /[a-zа-яё]/i.test(text) && !allowedText.has(text.trim());

function report(file, source, node, text) {
  const { line } = source.getLineAndCharacterOfPosition(node.getStart(source));
  errors.push(`${relative(root, file)}:${line + 1}: untranslated text: ${text.trim()}`);
}

function checkLiteral(file, source, node) {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    if (hasWords(node.text)) report(file, source, node, node.text);
  } else if (ts.isConditionalExpression(node)) {
    checkLiteral(file, source, node.whenTrue);
    checkLiteral(file, source, node.whenFalse);
  } else if (ts.isParenthesizedExpression(node)) {
    checkLiteral(file, source, node.expression);
  } else if (ts.isTemplateExpression(node)) {
    for (const part of [node.head, ...node.templateSpans.map((span) => span.literal)]) {
      if (hasWords(part.text)) report(file, source, part, part.text);
    }
  }
}

function checkHtml(file, source, node) {
  let html;
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) html = node.text;
  else if (ts.isTemplateExpression(node))
    html =
      node.head.text +
      node.templateSpans.map((span) => `{{expression}}${span.literal.text}`).join("");
  else return;
  for (const match of html.matchAll(/>([^<>]+)</g)) {
    const text = match[1].replace(/\{\{expression\}\}/g, "").trim();
    if (hasWords(text)) report(file, source, node, text);
  }
  for (const match of html.matchAll(
    /\b(aria-label|title|placeholder|label)\s*=\s*["']([^"']*)["']/g,
  )) {
    const text = match[2].replace(/\{\{expression\}\}/g, "").trim();
    if (hasWords(text)) report(file, source, node, text);
  }
}

function checkFile(file) {
  const source = ts.createSourceFile(
    file,
    readFileSync(file, "utf8"),
    ts.ScriptTarget.Latest,
    true,
  );
  function visit(node) {
    if (
      ts.isBinaryExpression(node) &&
      node.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
      ts.isPropertyAccessExpression(node.left)
    ) {
      const property = node.left.name.text;
      if (displayProperties.has(property)) checkLiteral(file, source, node.right);
      if (property === "innerHTML") checkHtml(file, source, node.right);
    }
    if (
      ts.isCallExpression(node) &&
      ts.isPropertyAccessExpression(node.expression) &&
      node.expression.name.text === "setAttribute"
    ) {
      const [name, value] = node.arguments;
      if (name && value && ts.isStringLiteral(name) && displayAttributes.has(name.text))
        checkLiteral(file, source, value);
    }
    if (
      ts.isCallExpression(node) &&
      ts.isPropertyAccessExpression(node.expression) &&
      node.expression.name.text === "createTextNode" &&
      node.arguments[0]
    ) {
      checkLiteral(file, source, node.arguments[0]);
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
}

function walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) walk(path);
    else if (
      entry.name.endsWith(".ts") &&
      !entry.name.endsWith(".d.ts") &&
      path !== join(root, "src", "assets", "translations.ts")
    )
      checkFile(path);
  }
}

walk(join(root, "src"));
if (errors.length) {
  console.error(
    `Translation check failed (${errors.length}):\n${errors.join("\n")}\n\nAdd the same key to en and ru in src/assets/translations.ts, import t from src/core/i18n, and replace the text with t("key").`,
  );
  process.exit(1);
}
console.log("Translation check passed");
