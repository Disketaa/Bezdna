import { spawnSync } from "node:child_process";
import { join } from "node:path";

const checkOnly = process.argv.includes("--check");
const prettierBin = join(process.cwd(), "node_modules", "prettier", "bin", "prettier.cjs");

const cssRes = spawnSync(
  process.execPath,
  [prettierBin, checkOnly ? "--check" : "--write", "src/**/*.css"],
  { stdio: "inherit" },
);

const rustArgs = [
  "fmt",
  "--manifest-path",
  "src-tauri/Cargo.toml",
  ...(checkOnly ? ["--", "--check"] : []),
];

const rustRes = spawnSync("cargo", rustArgs, {
  stdio: "inherit",
});

const cssOk = (cssRes.status ?? 1) === 0;
const rustOk = (rustRes.status ?? 1) === 0;

if (!cssOk || !rustOk) {
  if (checkOnly) {
    console.error('Formatting check failed.\nHint: run "npm run format" to auto-format CSS and Rust files.');
  }
  process.exit(1);
}

console.log(
  checkOnly
    ? "Formatting check passed (CSS + Rust)"
    : "Formatted CSS (prettier) and Rust (rustfmt) — all files are formatted.",
);
