import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import ts from "typescript";

const root = process.cwd();
const errors = [];

function check(file) {
  const source = ts.createSourceFile(
    file,
    readFileSync(file, "utf8"),
    ts.ScriptTarget.Latest,
    true,
  );
  function report(node) {
    const { line } = source.getLineAndCharacterOfPosition(node.getStart(source));
    errors.push(
      `${relative(root, file)}:${line + 1}: native title tooltip; use TooltipController with an accessible label instead`,
    );
  }
  function visit(node) {
    if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.EqualsToken) {
      const left = node.left;
      if (
        (ts.isPropertyAccessExpression(left) && left.name.text === "title") ||
        (ts.isElementAccessExpression(left) &&
          ts.isStringLiteral(left.argumentExpression) &&
          left.argumentExpression.text === "title")
      )
        report(node);
    }
    if (
      ts.isCallExpression(node) &&
      ts.isPropertyAccessExpression(node.expression) &&
      node.expression.name.text === "setAttribute" &&
      node.arguments[0] &&
      ts.isStringLiteral(node.arguments[0]) &&
      node.arguments[0].text.toLowerCase() === "title"
    )
      report(node);
    if (
      ts.isStringLiteral(node) ||
      ts.isNoSubstitutionTemplateLiteral(node) ||
      ts.isTemplateExpression(node)
    ) {
      const text = ts.isTemplateExpression(node)
        ? node.head.text +
          node.templateSpans.map((span) => `{{expression}}${span.literal.text}`).join("")
        : node.text;
      if (/<[a-z][^>]*\s(?<![\w-])title\s*=/i.test(text)) report(node);
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
}

function walk(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) walk(path);
    else if (/\.[cm]?[jt]sx?$/.test(entry.name) && !entry.name.endsWith(".d.ts")) check(path);
    else if (entry.name.endsWith(".html")) {
      const html = readFileSync(path, "utf8");
      for (const match of html.matchAll(/<[a-z][^>]*\s(?<![\w-])title\s*=/gi)) {
        errors.push(
          `${relative(root, path)}:${html.slice(0, match.index).split("\n").length}: native title tooltip; use TooltipController with an accessible label instead`,
        );
      }
    }
  }
}

walk(join(root, "src"));
if (errors.length) {
  console.error(`Tooltip check failed (${errors.length}):\n${errors.join("\n")}`);
  process.exit(1);
}
console.log("Tooltip check passed");
