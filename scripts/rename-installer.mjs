// Runs after `npm run app:build` (npm "post" script).
//
// Tauri names the installer after productName: Snapter_<version>_x64-setup.exe on Windows and
// Snapter_<version>_aarch64.dmg on a Mac. This renames it to the command-line friendly "snapter_…",
// while the installed app keeps its name "Snapter".

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, renameSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const tauriDir = join(root, "src-tauri");
const { productName } = JSON.parse(readFileSync(join(tauriDir, "tauri.conf.json"), "utf8"));

// Ask Cargo where it built, from the folder Tauri runs it in. That honors .cargo/config.toml
// (`target/` at the project root) and CARGO_TARGET_DIR alike.
function cargoTargetDir() {
  try {
    const metadata = execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
      cwd: tauriDir,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
    return JSON.parse(metadata).target_directory;
  } catch (err) {
    console.warn(`rename-installer: cargo metadata failed (${err.message}); assuming target/`);
    return join(root, "target");
  }
}

// The folder of each kind of installer, and how its name ends.
const kinds = [
  ["nsis", "-setup.exe"],
  ["dmg", ".dmg"],
];

let found = 0;
const targetDir = cargoTargetDir();
for (const profile of ["release", "debug"]) {
  for (const [folder, ending] of kinds) {
    const dir = join(targetDir, profile, "bundle", folder);
    if (!existsSync(dir)) continue;
    for (const name of readdirSync(dir)) {
      if (!name.startsWith(`${productName}_`) || !name.endsWith(ending)) continue;
      // Only the case differs, which neither system tells apart, so this also replaces the one from
      // an earlier build.
      const to = join(dir, productName.toLowerCase() + name.slice(productName.length));
      renameSync(join(dir, name), to);
      console.log(`Installer: ${to}`);
      found++;
    }
  }
}
if (found === 0) {
  console.warn(`rename-installer: no "${productName}" installer found under ${targetDir}`);
}
