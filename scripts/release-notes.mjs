import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const root = process.cwd();
const tag = process.env.GITHUB_REF_NAME || process.argv[2] || "";
const repo = process.env.GITHUB_REPOSITORY || "Disketaa/Bezdna";
const outFile = process.argv[3] || "RELEASE_NOTES.md";

const changelogPath = join(root, "update", "changelog.ts");
const raw = readFileSync(changelogPath, "utf8");

function cleanInline(text) {
  return text.replace(/<hl>([\s\S]*?)<\/hl>/g, "**$1**");
}

function parseLocale(source, locale) {
  const localeMatch = new RegExp(`\\b${locale}\\s*:\\s*\\{([\\s\\S]*?)\\n  \\},`).exec(source);
  if (!localeMatch) return null;
  const block = localeMatch[1];

  const titleMatch = /title\s*:\s*"([^"]*)"/.exec(block);
  const title = titleMatch ? titleMatch[1] : "";

  const readList = (field) => {
    const fieldMatch = new RegExp(`${field}\\s*:\\s*\\[([\\s\\S]*?)\\]`).exec(block);
    if (!fieldMatch) return [];
    const items = [];
    for (const m of fieldMatch[1].matchAll(/"((?:[^"\\]|\\.)*)"/g)) {
      items.push(cleanInline(JSON.parse(`"${m[1]}"`)));
    }
    return items;
  };

  return {
    title,
    added: readList("added"),
    changed: readList("changed"),
    fixed: readList("fixed"),
    removed: readList("removed"),
  };
}

function findHeroImage() {
  const updateDir = join(root, "update");
  if (!existsSync(updateDir)) return null;
  const entries = readdirSync(updateDir);
  return entries.find((name) => /\.(png|jpe?g|webp)$/i.test(name)) ?? null;
}

const en = parseLocale(raw, "en");
const ru = parseLocale(raw, "ru");
const lines = [];

const heroImage = findHeroImage();
if (heroImage && tag) {
  lines.push(`![Bezdna ${tag}](https://raw.githubusercontent.com/${repo}/${tag}/update/${heroImage})`, "");
}

function pushLocaleSections(data, labels) {
  if (!data) return;
  if (data.title) {
    lines.push(`## ${data.title}`, "");
  }
  const sections = [
    [labels.added, data.added],
    [labels.changed, data.changed],
    [labels.fixed, data.fixed],
    [labels.removed, data.removed],
  ];
  for (const [heading, items] of sections) {
    if (!items.length) continue;
    lines.push(`### ${heading}`);
    for (const item of items) {
      lines.push(`- ${item}`);
    }
    lines.push("");
  }
}

pushLocaleSections(en, {
  added: "Added",
  changed: "Changed",
  fixed: "Fixed",
  removed: "Removed",
});

if (ru) {
  lines.push("---", "");
  pushLocaleSections(ru, {
    added: "Добавлено",
    changed: "Изменено",
    fixed: "Исправлено",
    removed: "Удалено",
  });
}

const output = lines.join("\n").trimEnd() + "\n";
writeFileSync(join(root, outFile), output, "utf8");
console.log(`Generated ${outFile} (${output.length} bytes)`);
