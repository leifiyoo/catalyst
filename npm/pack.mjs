// Builds the npm packages for a release.
//
//   node npm/pack.mjs <version> <binaries> <out>
//
// <binaries> holds one folder per platform (linux-x64, linux-arm64, darwin-x64,
// darwin-arm64, win32-x64), each with the catalyst-tui executable. Every platform
// found becomes @catalystmc/cli-<platform> in <out>, next to the catalyst-mc launcher.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const [version, binaries, out] = process.argv.slice(2);
if (!version || !binaries || !out) {
  console.error("Usage: node npm/pack.mjs <version> <binaries> <out>");
  process.exit(1);
}
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
  console.error(`Not a release version: ${version}`);
  process.exit(1);
}

const here = path.dirname(fileURLToPath(import.meta.url));
const launcher = path.join(here, "catalyst-mc");
const license = path.join(here, "..", "LICENSE");
const manifest = JSON.parse(fs.readFileSync(path.join(launcher, "package.json"), "utf8"));
const platforms = {
  "linux-x64": { os: "linux", cpu: "x64" },
  "linux-arm64": { os: "linux", cpu: "arm64" },
  "darwin-x64": { os: "darwin", cpu: "x64" },
  "darwin-arm64": { os: "darwin", cpu: "arm64" },
  "win32-x64": { os: "win32", cpu: "x64" },
};

fs.rmSync(out, { recursive: true, force: true });
const built = [];
for (const [platform, { os, cpu }] of Object.entries(platforms)) {
  const file = os === "win32" ? "catalyst-tui.exe" : "catalyst-tui";
  const source = path.join(binaries, platform, file);
  if (!fs.existsSync(source)) {
    console.warn(`No binary for ${platform}, skipping it.`);
    continue;
  }
  const name = `@catalystmc/cli-${platform}`;
  const folder = path.join(out, name);
  fs.mkdirSync(path.join(folder, "bin"), { recursive: true });
  fs.copyFileSync(source, path.join(folder, "bin", file));
  fs.copyFileSync(license, path.join(folder, "LICENSE"));
  fs.chmodSync(path.join(folder, "bin", file), 0o755);
  const platformManifest = {
    name,
    version,
    description: `The ${platform} build of catalyst-mc.`,
    homepage: manifest.homepage,
    repository: manifest.repository,
    license: manifest.license,
    os: [os],
    cpu: [cpu],
    files: ["bin"],
    preferUnplugged: true,
  };
  fs.writeFileSync(path.join(folder, "package.json"), JSON.stringify(platformManifest, null, 2) + "\n");
  fs.writeFileSync(path.join(folder, "README.md"), `The ${platform} executable for [catalyst-mc](https://www.npmjs.com/package/catalyst-mc). Install catalyst-mc instead.\n`);
  built.push(name);
}
if (built.length === 0) {
  console.error("No binaries found.");
  process.exit(1);
}

const main = path.join(out, "catalyst-mc");
fs.cpSync(launcher, main, { recursive: true });
fs.copyFileSync(license, path.join(main, "LICENSE"));
manifest.version = version;
manifest.optionalDependencies = Object.fromEntries(built.map((name) => [name, version]));
fs.writeFileSync(path.join(main, "package.json"), JSON.stringify(manifest, null, 2) + "\n");
for (const name of [...built, "catalyst-mc"]) console.log(path.join(out, name));
