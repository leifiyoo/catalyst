// Prepares npm for the first release. Run it once, right before that release:
//
//   npm login
//   node npm/setup.mjs [--dry-run]
//
// npm only trusts a GitHub workflow with packages that exist, so this publishes an empty
// 0.0.0 for each package that doesn't and then connects all of them to the Release
// workflow. npm asks for two-factor authentication along the way, and forgets a new
// connection that hasn't published within two days.

import { execSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const manifest = JSON.parse(fs.readFileSync(path.join(here, "catalyst-mc", "package.json"), "utf8"));
const dry = process.argv.includes("--dry-run");
const npm = (command, cwd) => {
  console.log(`\n> npm ${command}`);
  execSync(`npm ${command}`, { cwd, stdio: "inherit" });
};
const connect = (name) =>
  npm(`trust github ${name} --repo leifiyoo/catalyst --file bach-release.yml --allow-publish --yes${dry ? " --dry-run" : ""}`, work);

const [major, minor] = execSync("npm --version").toString().trim().split(".").map(Number);
if (major < 11 || (major === 11 && minor < 15)) {
  console.error("This needs npm 11.15 or newer. Update it with: npm install -g npm@latest");
  process.exit(1);
}

const names = [...Object.keys(manifest.optionalDependencies), manifest.name];
const work = fs.mkdtempSync(path.join(os.tmpdir(), "catalyst-npm-"));
try {
  for (const name of names) {
    const found = await fetch(`https://registry.npmjs.org/${name}`);
    if (found.ok) {
      console.log(`\n${name} is already on npm.`);
      continue;
    }
    if (found.status !== 404) throw new Error(`npm answered ${found.status} for ${name}.`);
    const { homepage, repository, license } = manifest;
    fs.writeFileSync(
      path.join(work, "package.json"),
      JSON.stringify({ name, version: "0.0.0", description: "Placeholder until the first Catalyst release.", homepage, repository, license }, null, 2)
    );
    fs.writeFileSync(path.join(work, "README.md"), `Placeholder until the first terminal release of [Catalyst](${homepage}).\n`);
    npm(`publish --access public${dry ? " --dry-run" : ""}`, work);
  }
  // One failure must not stop the rest, and a repeated run meets packages that are connected.
  const failed = names.filter((name) => {
    try {
      connect(name);
    } catch {
      return true;
    }
  });
  if (failed.length) {
    console.error(`\nNot connected by this run: ${failed.join(", ")}`);
    console.error("That is fine for packages an earlier run connected. Otherwise run this script again.");
    process.exitCode = 1;
  } else {
    console.log("\nDone. Run the Release workflow within two days.");
  }
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
