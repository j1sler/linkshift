# Portable Windows package

`release.cjs` is a local harness. It builds a portable Windows x64 folder and zip containing the Electron runtime, the app and the Rust engine. Users unzip it and run **LinkShift.exe**, with nothing installed and nothing downloaded at first launch. The harness only packages; it never publishes.

## Commands

```powershell
npm.cmd ci                          # once: locked dependencies, including the Electron binary
node release.cjs --dry-run          # validate manifest and inputs; builds and writes nothing
npm.cmd run release                 # build into %LOCALAPPDATA%\LinkShift\builds\<id>\release\
node release.cjs --out <dir>        # build into <dir>; ./release/ is gitignored
```

Requirements:

- Windows 10 or 11, x64
- Node.js 22
- Rust stable (MSVC)

No installer builder, CMake, NASM or signing tool is needed. The zip is written with Windows' own `tar.exe`.

## What a real run does

1. **Validate.** Checks `package.json` (version and productName) and `packaging/portable.json`:
   - known roots only
   - relative paths only: no `..`, drive or root
   - no symlinks
   - no two inputs writing the same file
2. **Build the app.** Type-checks it and runs `build.cjs`.
3. **Build the engine** with `cargo --release --locked` into its own target folder (`engine-dist`). Cargo-home and repository paths are remapped (`--remap-path-prefix`) so the build machine's paths are not compiled in. The developer link `backend\linkshift.exe` is left alone.
4. **Copy** exactly the files the manifest lists, then generate:
   - `resources/app/package.json`
   - `release.json` (version, Electron version, source commit, marked `-dirty` if there are uncommitted changes)
   - `README.txt`
   - a `.linkshift-release` marker
5. **Check the output.**
   - Every `required` file must be present.
   - The `scan` paths must not contain the user profile, Cargo home or repository path.
   - If a path is found, the run stops before zipping.
6. **Zip** to `linkshift-<version>-win-x64.zip` through a temporary file.

**Overwriting rules:**
- An existing package folder is replaced only if it carries the marker. Any other folder with that name stops the run.
- Nothing outside the output folder is written.

## Adding runtime files

Add an entry to `packaging/portable.json`:

```json
{ "root": "build", "src": "desktop/electron/new.js", "dest": "resources/app/desktop/electron/new.js" }
```

Roots:

| Root | Location |
|---|---|
| `electron` | `node_modules/electron/dist` |
| `build` | the `output.cjs` build folder |
| `engine` | the remapped engine build |

Add the file to `required` if the app cannot start without it, and keep shipped app and engine files under a `scan` path. Run `node release.cjs --dry-run` to see the result.

## Package layout and runtime paths

```
LinkShift.exe                       Electron runtime, renamed
resources/app/package.json, desktop/electron/{main,preload}.js, ui/
resources/backend/linkshift.exe     engine
release.json, README.txt, LICENSE, LICENSES.chromium.html
```

`electron/main.ts` looks for the engine in `resources\backend` when packaged, and in `backend\` in a source checkout.

The package itself is never written to. State lives in the user profile:

| Path | Contents |
|---|---|
| `%APPDATA%\LinkShift` | Preferences |
| `%LOCALAPPDATA%\LinkShift\engine` | Engine state |

The app starts in Demo mode.

## Checking a package

Unzip it to a new folder and run `node tests/package.cjs <folder>`. It starts the packaged app with an isolated profile, so an installed LinkShift is not touched.

## Known gaps

- **Unsigned.** Windows may show a security warning.
- **Stock exe metadata.** The exe keeps Electron's default icon and file properties.

## Licenses in the package

- **LinkShift:** MIT, shipped as `LICENSE.txt`.
- **Third-party components:** `packaging/notices.cjs` runs during the build. It:
  - writes `THIRD_PARTY_NOTICES.md` (84 Rust crates and 45 npm packages as of 0.2.0)
  - copies each component's own license files into `licenses/`
  - fails the build on a copyleft or unknown license (`--check`)
- **Electron and Chromium:** their notices ship as `LICENSE` and `LICENSES.chromium.html`.

## First real run (2026-12-21)

- **Leak guard passed:** no build-machine path in the app or engine files. Remapping works.
- **Byte scan:** the user name appears only in two unmodified Electron files: Chromium's contributor credits and ICU locale data.
- **License files:** 183 collected. Every bundled component ships one.
- **Smoke test of the unzipped package:** packaged mode, bundled engine found, Demo mode at start, user data outside the package, package folder unchanged.
- **Workflow not reviewed.** `.github/workflows/windows-portable.yml` was drafted before the packaging scope was narrowed. It is manual-only, artifact-only and read-only, but it has not been reviewed or run. Keep or delete it as you decide.
