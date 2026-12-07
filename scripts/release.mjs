import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join } from "node:path";

const root = process.cwd();
const args = new Set(process.argv.slice(2));

if (args.has("--help") || args.has("-h")) {
  console.log(`Usage: node scripts/release.mjs [options]

Options:
  --major, --global, -m   Bump major version (0.x -> 1.0, 1.x -> 2.0)
  --no-build              Update version files only, skip Tauri build
  --dry-run               Preview version bump without modifying files
  -h, --help              Show this help message`);
  process.exit(0);
}

const isMajor = args.has("--major") || args.has("--global") || args.has("-m");
const noBuild = args.has("--no-build");
const dryRun = args.has("--dry-run");

function detectEol(text) {
  return text.includes("\r\n") ? "\r\n" : "\n";
}

function formatShortVersion(semver) {
  const [maj, min, patch] = semver.split(".");
  return patch === "0" ? `${maj}.${min}` : semver;
}

function bumpSemver(current, majorRelease) {
  const match = /^(\d+)\.(\d+)\.(\d+)$/.exec(current.trim());
  if (!match) {
    throw new Error(`Unsupported version format "${current}". Expected X.Y.Z`);
  }
  const major = Number(match[1]);
  const minor = Number(match[2]);
  return majorRelease ? `${major + 1}.0.0` : `${major}.${minor + 1}.0`;
}

function updateJsonVersion(relPath, updater) {
  const fullPath = join(root, relPath);
  if (!existsSync(fullPath)) return false;
  const raw = readFileSync(fullPath, "utf8");
  const eol = detectEol(raw);
  const data = JSON.parse(raw);
  updater(data);
  const next = JSON.stringify(data, null, 2).replace(/\n/g, eol) + (raw.endsWith("\n") ? eol : "");
  if (!dryRun) {
    writeFileSync(fullPath, next, "utf8");
  }
  return true;
}

function updateCargoToml(relPath, nextVersion) {
  const fullPath = join(root, relPath);
  if (!existsSync(fullPath)) return false;
  const raw = readFileSync(fullPath, "utf8");
  const updated = raw.replace(
    /(^\[package\][\s\S]*?^version\s*=\s*")([^"]+)(")/m,
    `$1${nextVersion}$3`,
  );
  if (updated === raw) {
    throw new Error(`Could not find [package] version in ${relPath}`);
  }
  if (!dryRun) {
    writeFileSync(fullPath, updated, "utf8");
  }
  return true;
}

function updateCargoLock(relPath, nextVersion) {
  const fullPath = join(root, relPath);
  if (!existsSync(fullPath)) return false;
  const raw = readFileSync(fullPath, "utf8");
  const updated = raw.replace(
    /(\[\[package\]\]\r?\nname = "bezdna"\r?\nversion = ")([^"]+)(")/,
    `$1${nextVersion}$3`,
  );
  if (updated !== raw && !dryRun) {
    writeFileSync(fullPath, updated, "utf8");
  }
  return updated !== raw;
}

function validateReleaseAssets() {
  const errors = [];
  const changelogPath = join(root, "update", "changelog.ts");
  if (!existsSync(changelogPath)) {
    errors.push("update/changelog.ts is missing.");
  } else {
    const raw = readFileSync(changelogPath, "utf8");
    for (const locale of ["en", "ru"]) {
      const localeMatch = new RegExp(`\\b${locale}\\s*:\\s*\\{([\\s\\S]*?)\\n  \\},`).exec(raw);
      const titleMatch = localeMatch ? /title\s*:\s*"([^"]*)"/.exec(localeMatch[1]) : null;
      const title = titleMatch ? titleMatch[1] : "";
      if (title.includes("&")) {
        errors.push(
          `update/changelog.ts (${locale}.title) contains "&": "${title}". Use a clean title without "&".`,
        );
      }
    }
  }

  const lastTagRes = spawnSync("git", ["describe", "--tags", "--abbrev=0"], {
    cwd: root,
    encoding: "utf8",
  });
  if (lastTagRes.status === 0) {
    const lastTag = lastTagRes.stdout.trim();
    const diffRes = spawnSync("git", ["diff", "--name-only", `${lastTag}..HEAD`], {
      cwd: root,
      encoding: "utf8",
    });
    const statusRes = spawnSync("git", ["status", "--porcelain", "--", "update/"], {
      cwd: root,
      encoding: "utf8",
    });
    const changed = new Set([
      ...(diffRes.stdout || "")
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean),
      ...(statusRes.stdout || "")
        .split(/\r?\n/)
        .map((s) => s.slice(3).trim())
        .filter(Boolean),
    ]);

    if (!changed.has("update/changelog.ts")) {
      errors.push(
        `update/changelog.ts has not been updated since ${lastTag}. Hint: update its notes for this release and commit it.`,
      );
    }
    const hasUpdatedImage = Array.from(changed).some((file) =>
      /^update\/.*\.(png|jpe?g|webp)$/i.test(file),
    );
    if (!hasUpdatedImage) {
      errors.push(
        `No image in update/ has been updated since ${lastTag}. Hint: ask the user to provide/update the hero image (e.g. update/image.png) and commit it before releasing.`,
      );
    }
  }

  if (errors.length > 0) {
    console.error(`Release blocked:\n- ${errors.join("\n- ")}`);
    process.exit(1);
  }
}

validateReleaseAssets();

const pkgPath = join(root, "package.json");
const pkg = JSON.parse(readFileSync(pkgPath, "utf8"));
const currentVersion = pkg.version;
const nextVersion = bumpSemver(currentVersion, isMajor);

console.log(
  `Release (${isMajor ? "major" : "minor"}): ${formatShortVersion(currentVersion)} (${currentVersion}) -> ${formatShortVersion(nextVersion)} (${nextVersion})${dryRun ? " [dry-run]" : ""}`,
);

const updatedFiles = [];

if (
  updateJsonVersion("package.json", (d) => {
    d.version = nextVersion;
  })
) {
  updatedFiles.push("package.json");
}
if (
  updateJsonVersion("package-lock.json", (d) => {
    d.version = nextVersion;
    if (d.packages && d.packages[""]) {
      d.packages[""].version = nextVersion;
    }
  })
) {
  updatedFiles.push("package-lock.json");
}
if (
  updateJsonVersion("src-tauri/tauri.conf.json", (d) => {
    d.version = nextVersion;
  })
) {
  updatedFiles.push("src-tauri/tauri.conf.json");
}
if (updateCargoToml("src-tauri/Cargo.toml", nextVersion)) {
  updatedFiles.push("src-tauri/Cargo.toml");
}
if (updateCargoLock("src-tauri/Cargo.lock", nextVersion)) {
  updatedFiles.push("src-tauri/Cargo.lock");
}

console.log(`${dryRun ? "Would update" : "Updated"}: ${updatedFiles.join(", ")}`);

if (!dryRun) {
  const jsonFiles = updatedFiles.filter((file) => file.endsWith(".json"));
  if (jsonFiles.length > 0) {
    execFileSync("npx", ["prettier", "--write", ...jsonFiles], {
      cwd: root,
      stdio: "inherit",
      shell: process.platform === "win32",
    });
  }
}

const tagName = `v${formatShortVersion(nextVersion)}`;

if (dryRun) {
  console.log(`Would create git tag: ${tagName} on HEAD`);
  process.exit(0);
}

if (!noBuild) {
  const npmCmd = process.platform === "win32" ? "npm.cmd" : "npm";
  const result = spawnSync(npmCmd, ["run", "tauri", "--", "build"], {
    cwd: root,
    stdio: "inherit",
  });
  if ((result.status ?? 1) !== 0) {
    process.exit(result.status ?? 1);
  }
}

const existingTag = spawnSync("git", ["rev-parse", "-q", "--verify", `refs/tags/${tagName}`], {
  cwd: root,
  stdio: "ignore",
});
if (existingTag.status === 0) {
  console.error(`Git tag ${tagName} already exists.`);
  process.exit(1);
}

const tagResult = spawnSync(
  "git",
  ["tag", "-a", tagName, "-m", `Release ${formatShortVersion(nextVersion)}`],
  { cwd: root, stdio: "inherit" },
);
if ((tagResult.status ?? 1) !== 0) {
  process.exit(tagResult.status ?? 1);
}

console.log(`Created git tag ${tagName} on HEAD`);
