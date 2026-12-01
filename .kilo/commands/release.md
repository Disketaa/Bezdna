---
description: Prepare changelog and publish a Bezdna release with CI build
---

# Release Workflow

Use this command when preparing a new release of Bezdna.

## 1. Review changes since the last release

Check the latest release tag and commits since that tag:

```bash
git describe --tags --abbrev=0
git log <last-tag>..HEAD --oneline
```

If there are no tags yet, inspect recent commits with `git log --oneline`.

## 2. Update the changelog (`update/`)

Before bumping or building, update `update/changelog.ts`. Old updates are **not** preserved — replace the contents of `updateChangelog` with the notes for the upcoming release only.

### Supported structure in `update/changelog.ts`

- Both languages are required: `ru` and `en` (`Record<Language, UpdateChangelog>`).
- `title`: clean, human-friendly release name shown in the modal header — **never use `&`** (e.g. `"Smooth Scroll and Search"`, `"Плавность и поиск"`, not `"Smooth Scroll & Search"`). Falls back to localized `"What's New"` / `"Что нового"` if omitted.
- Supported categories (all optional; empty arrays `[]` are automatically hidden in the UI):
  - `added`: new features (rendered with `+` icon)
  - `changed`: updates and improvements (rendered with `pencil.svg`)
  - `fixed`: bug fixes (rendered with `tag.svg`)
  - `removed`: removed features (rendered with `trash.svg` in danger/red color)
- Inline highlighting: wrap key words or phrases in `<hl>...</hl>` to highlight them softly (e.g. `"Добавлено <hl>окно изменений</hl>."`).
- Optional hero banner image: place any `.png`, `.jpg`, `.jpeg`, or `.webp` in `update/` (e.g. `update/title.png` or `update/image.png`). The modal picks it up automatically and sizes it to the image's natural height; if absent, a 16:4 gradient placeholder is shown.

## 3. Run frontend checks

Verify TypeScript, translations, CSS tokens, and Vite build before releasing:

```bash
npm run build
```

Check `git status` and commit **all** pending changes (including `update/changelog.ts` and `update/*.png` if changed) so the working tree is clean before bumping or creating the release tag.

### Commit message rules
- **No Conventional Commits prefixes**: never use `feat:`, `fix:`, `chore:`, `docs:`, `perf:`, etc. Write plain, direct titles (e.g. `Add queue collapse shortcut`, `Bump version to 0.6`).
- **Single-line only (no description/body)**: commit messages must be a single concise subject line without any multi-line body.

## 4. Bump version and tag

Run `scripts/release.mjs` via npm:

- **Regular (minor) release** (`0.1` → `0.2` → `0.3`...):
  ```bash
  npm run release -- --no-build
  ```
- **Global changes (major) release** (`0.x` → `1.0`, `1.x` → `2.0`...):
  ```bash
  npm run release:major -- --no-build
  # or: npm run release -- --major --no-build
  ```
- **Preview without modifying files**:
  ```bash
  node scripts/release.mjs --dry-run
  node scripts/release.mjs --major --dry-run
  ```
Do not run a local Tauri release build by default. GitHub Actions performs the full build after the tag is pushed; build failures will be detected there rather than before the push.

### What `scripts/release.mjs` does

1. Computes the next semver (`X.(Y+1).0` by default, `(X+1).0.0` with `--major`/`--global`/`-m`).
2. Updates the version in:
   - `package.json`
   - `package-lock.json`
   - `src-tauri/tauri.conf.json`
   - `src-tauri/Cargo.toml`
   - `src-tauri/Cargo.lock`
   (`window-titlebar.ts`, `changelog-modal.ts`, and `listenbrainz.rs` read the version automatically from these manifests.)
3. Skips `npm run tauri -- build` when called with `--no-build`.
4. Creates an annotated git tag on the current `HEAD`: `v<major>.<minor>` (e.g. `v0.2`, `v1.0`).

The script creates the tag before the version changes are committed. Before pushing, commit the five version files with a single-line message such as `Bump version to 0.8`, then delete the newly created local tag and recreate the annotated tag on that version commit. Never delete or replace a tag that already existed before this release or has been pushed. Verify that the tag points to the version commit and that the working tree is clean.

## 5. Publish GitHub Release

Push the commit and tag to trigger `.github/workflows/release.yml`, which builds `Bezdna.exe` and creates the GitHub Release with notes and image from `update/`:

```bash
git push origin main --follow-tags
```
