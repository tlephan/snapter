# AGENTS.md

Guidance for AI coding agents and contributors working on this repository.

Snapter is a 100% local screenshot app with a simple editor and video recording, for Windows and macOS. It has a Rust + Tauri 2 backend that captures natively (Win32/GDI, and Media Foundation for videos; ScreenCaptureKit, AVFoundation and AppKit on macOS) and a framework-free TypeScript editor built with Vite. Read [ARCHITECTURE.md](ARCHITECTURE.md) before making structural changes. User-facing behavior is documented in [README.md](README.md); keep it in sync.

## Commands

```powershell
npm install            # once: frontend deps + Tauri CLI
npm run typecheck      # tsc --noEmit
npm run build          # typecheck + Vite build into dist/
npm test               # UI unit tests (Vitest, src/*.test.ts)
npm run test:rust      # cargo test
npm run app:dev        # run the app with hot reload
npm run app:build      # release build + installer (renamed by scripts/rename-installer.mjs)
```

## Build environment gotchas

- The first debug build and every release build (fat LTO) take several minutes. Run them in the background and don't kill them early.
- Build output goes to `target/` at the project root, set in `.cargo/config.toml`. Keep that setting.
- When piping cargo output, check `${PIPESTATUS[0]}`: the pipe's exit code hides build failures.
- Debug builds of this crate use `opt-level = 1`, because pixel loops are far too slow without. Measure speed only in release builds.
- Tauri is pinned to major version 2. Keep the `windows` and `objc2` crates at the versions Tauri uses, so they are built once.
- The macOS app can only be linked, tested and run on a Mac. The job *Rust on macOS* of the CI workflow is turned off for now, because of the limit on Mac runners (commented out in `ci.yml`), so without a Mac nothing checks that code: say so when you change it.

## Definition of done

Before you report a change as finished:

1. `npm run typecheck`, `npm run build` and `npm test` pass.
2. `npm run test:rust` passes with **zero compiler warnings**, and so do `cargo clippy --all-targets -- -D warnings` and `cargo fmt -- --check`.
3. New Rust logic has unit tests next to it. New UI logic goes in pure functions with a `src/<module>.test.ts` (Vitest runs in Node without a page). What needs the page is tested through `src/test-page.ts`.
4. Changes to the overlay, recording, the clipboard, the shortcuts or `snapter-cli` were tried in the running app, on each system they are for: unit tests don't cover the system's side. Say so if you couldn't.
5. If you changed the installer, bundling or the version, `npm run app:build` works.
6. README.md and ARCHITECTURE.md still describe reality, and user-visible changes have a line under `## Unreleased` in CHANGELOG.md.

The CI workflow (`.github/workflows/ci.yml`) repeats 1 and 2 for every pull request and every push to `main`. It lints and builds the Rust code on Ubuntu, for the target `x86_64-pc-windows-gnu`, and runs the Rust tests on Windows. The job that lints and tests the code for macOS on a Mac is turned off for now. All use `--profile ci` (`src-tauri/Cargo.toml`), which compiles faster than `dev`.

## Safety rules for local testing

- **Never touch the user's real captures.** Set `SNAPTER_HOME` to a scratch folder when you launch the app. Without it, the app uses `%USERPROFILE%\.snapter`.
- **A running test instance takes over Print Screen and the clipboard.** Turn off its shortcuts and *Copy it to the clipboard* in its scratch `config.json`, unless they are what you test. Then restore what was on the clipboard.
- **Only one instance runs per app identifier,** whatever its `SNAPTER_HOME`: with the user's Snapter running, a test instance hands over to it and ends. Build one with its own identifier: `npx tauri build --debug --no-bundle --config '{"identifier":"com.tlephan.snapter.test"}'`. Set the same `SNAPTER_HOME` for `snapter-cli`, or it asks the user's own app.
- **Captures show whatever is on the screen.** Test on a window of your own, and don't keep or share pictures of the user's desktop.
- **A recording also has sound.** *Computer sound* is everything the computer plays, also from the user's other apps. Leave the microphone off, and delete test recordings when you are done.
- **Don't run the installer or uninstaller on a developer machine without asking.**
- Close test instances gracefully (`WM_CLOSE`, the tray's Quit) rather than killing them, so the exit path is exercised.

## Invariants: don't break these

- **What differs between the systems is in `platform/`,** with the same names in `windows/` and `macos/` (`platform/mod.rs` lists them), and in `src/platform.ts` for the page. No `#[cfg(windows)]` elsewhere for something that belongs there.
- **The key press comes first.** Nothing may delay the overlay, and the editor gets the pixels before anything is encoded or written. Don't move capture or picking into the page.
- **`image.png` is written once**, and so are the pictures on a canvas (`picture-1.png` and so on). Edits live in `edits.json`. Don't bake them into the image. A picture's file stays when it is removed from the canvas: undo needs it. A recorded video is written once, too; cuts are edits.
- **Older `edits.json` files must open.** Unknown or broken items are left out, not fatal.
- **No data loss.** Every edit goes through `Saver`. Quitting goes through `tray::request_quit`, which asks the page to save, also when macOS asks for it (`platform/macos/quit.rs`); writes in Rust are counted in `Writes`, so exiting waits for them. Files that get replaced use `paths::write_atomic`.
- **The overlay must always be able to close.** It covers every screen: `Esc`, losing focus and a change of the screens all end it. Don't let it wait for anything else.
- **A recording is never lost, and never a surprise.** Quitting and shutting down complete the file first. The microphone is off until the user turns it on. The bar, the frame and the countdown stay out of the picture, and the bar doesn't take the keyboard while it records.
- **Physical pixels** everywhere in `capture/` and `record/` (on macOS those of the sharpest screen, see `platform/macos/screen.rs`). Their threads set their own DPI awareness.
- **On macOS, only the main thread touches windows,** and a recording never waits for it: when the app quits, the main thread waits for the recording. Calls of AVFoundation go through `guarded` (`platform/macos/record/media.rs`), because it throws exceptions. The app starts on macOS 14: a constant or function that is newer keeps it from starting there.
- **What you see is what you get.** The editor, copies, saved files and previews all draw through `render.ts`.
- **Blur removes information** from the copied and saved picture. It must stay below the other items, but above the pictures on a canvas, and be computed from the capture with those pictures on it, never be only a visual effect in the page. It replaces the pixels it hides: drawn on top, a blur of a see-through picture would leave it readable. `BlurCache` is for the screen only.
- **Local only.** No telemetry, and no remote fonts, scripts or images. The one use of the network is the daily question about new versions (`update.rs`). It says nothing about the user, stops when they turn it off, and downloads nothing. Don't add another, or send more with this one. Don't loosen the CSP or widen `capabilities/default.json`. The CSP names the app's own scheme for previews and recordings, and nothing else. Plugins are used from Rust only.
- **Media Foundation is loaded at runtime** (`platform/windows/record/media.rs`). Don't link to `mfplat.dll` or `mfreadwrite.dll`: an N edition of Windows has neither, and the app wouldn't start.
- **AI agents get finished pictures only,** and only while the user allows it (*Settings → AI agents*, off by default). `snapter-cli` must never return `image.png` of an edited capture, change or delete captures, return or start a recording, or capture anything the user didn't pick. The app checks the setting for every request.
- **`snapter-cli --help` is the interface.** Agents learn from it what they can do, so keep it complete, in plain ASCII, and the exit codes stable.
- **Ids from the page are checked** (`library::is_id`) before they become a path. The page never sends a file path.
- **Deleting goes to the Recycle Bin** or the Trash, or fails (`platform/…/recycle.rs`). Never delete a capture for good.
- **Logs** never contain window titles, captured text or images.

## Code conventions

**Rust**
- Edition 2021, default `cargo fmt` style. Errors go through `AppError` / `AppResult`; no `unwrap()` / `expect()` on runtime paths.
- Every `unsafe` block has a `// SAFETY:` comment. Handles are released in `Drop` or right after use.
- Commands stay thin. Slow work runs in `commands::blocking`.
- Structs shared with the UI use `#[serde(rename_all = "camelCase")]` and match `src/types.ts`.

**TypeScript / UI**
- Strict mode, no UI framework, no new runtime dependencies without a strong reason.
- Items and documents are never changed in place; undo relies on it.
- Styling: use the CSS custom properties in `styles.css`, support light and dark, and respect `prefers-reduced-motion`.
- UI text is plain, sentence case, and short.

## Common tasks

- **Version bump:** `package.json`, `package-lock.json` (both root entries), `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`. The next build updates `src-tauri/Cargo.lock`; commit that too, or CI fails. In CHANGELOG.md, rename `## Unreleased` to `## <version> - <date>` and add a new, empty one. The landing page (`docs/index.html`) names no version, and its download buttons open the latest published release on GitHub: only correct the size on the page if it changed. Pushing `docs/` to `main` publishes it on GitHub Pages (`pages.yml`).
- **Release:** after the version bump is committed, push a tag `v<version>`. The Build workflow (`build.yml`) runs the checks of `ci.yml` and builds the installer for Windows, at the same time, then creates a draft release with it if everything succeeds. The installer for macOS is turned off for now (commented out in `build.yml`): build it on a Mac with `npm run app:build` and add it to the draft by hand. A run by hand on `main` in the week before makes it faster: it keeps the compiled dependencies. Publishing it is up to the user.
- **App icons:** edit `app-icon.svg`, then run `npx tauri icon app-icon.svg`. Delete the generated `android/` and `ios/` folders.
- **A tool, a setting, a command or a CLI option:** follow *Extending* in ARCHITECTURE.md.

## Repository hygiene

- Don't commit `node_modules/`, `dist/`, `target/`, `src-tauri/gen/schemas` or `*.local`.
- Commit only when asked. Keep each commit to one logical change.
