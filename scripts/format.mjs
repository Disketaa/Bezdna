import { spawnSync } from "node:child_process";
import { join } from "node:path";

const checkOnly = process.argv.includes("--check");
const prettierBin = join(
  process.cwd(),
  "node_modules",
  "prettier",
  "bin",
  "prettier.cjs",
);

const tasks = [
  {
    name: "Prettier",
    command: process.execPath,
    args: [
      prettierBin,
      checkOnly ? "--check" : "--write",
      ".",
      "--ignore-unknown",
    ],
  },
  {
    name: "Rustfmt",
    command: "cargo",
    args: [
      "fmt",
      "--manifest-path",
      "src-tauri/Cargo.toml",
      ...(checkOnly ? ["--", "--check"] : []),
    ],
  },
];

let failed = false;

for (const { name, command, args } of tasks) {
  console.log(`\n=== ${name} ===`);

  const result = spawnSync(command, args, {
    stdio: "inherit",
  });

  if (result.status !== 0) {
    failed = true;
    console.error(`${name} failed`);
  }
}

if (failed) {
  process.exit(1);
}

console.log(
  checkOnly
    ? "All formatting checks passed."
    : "All supported files formatted.",
);
