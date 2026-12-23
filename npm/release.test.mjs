import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import vm from "node:vm";

const launcher = new URL("catalyst-mc/bin/catalyst.js", import.meta.url);
const pack = new URL("pack.mjs", import.meta.url);
const license = new URL("../LICENSE", import.meta.url);
const installer = new URL("../scripts/install.sh", import.meta.url);
const packager = new URL("../scripts/package-macos-app.sh", import.meta.url);
const version = "2.1.0";
const platforms = ["linux-x64", "linux-arm64", "darwin-x64", "darwin-arm64", "win32-x64"];

function scratch(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "catalyst-release-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}

for (const platform of ["win32", "linux"]) {
  test(`launcher shutdown on ${platform}`, () => {
    const process = Object.assign(new EventEmitter(), {
      platform,
      arch: "x64",
      argv: ["node", "catalyst", "--version"],
    });
    const child = Object.assign(new EventEmitter(), { exitCode: null });
    const signals = [];
    child.kill = (signal) => signals.push(signal);
    const bin = platform === "win32" ? "catalyst-tui.exe" : "catalyst-tui";
    const require = Object.assign((name) => {
      if (name === "node:fs") return { accessSync() {}, constants: { X_OK: 1 } };
      assert.equal(name, "node:child_process");
      return {
        spawn(file, args, options) {
          assert.equal(file, bin);
          assert.deepEqual(args, ["--version"]);
          assert.equal(options.stdio, "inherit");
          return child;
        },
      };
    }, {
      resolve(name) {
        assert.equal(name, `@catalystmc/cli-${platform}-x64/bin/${bin}`);
        return bin;
      },
    });
    vm.runInNewContext(fs.readFileSync(launcher, "utf8"), { process, require });
    for (const signal of ["SIGHUP", "SIGINT", "SIGTERM"]) process.emit(signal);
    assert.deepEqual(signals, platform === "win32" ? [] : ["SIGHUP", "SIGINT", "SIGTERM"]);
    // Node ends the launcher on Ctrl-Break unless it listens, while the app is still saving.
    if (platform === "win32") assert.equal(process.listenerCount("SIGBREAK"), 1);
    process.exit = (code) => assert.equal(code, 7);
    child.emit("exit", 7, null);
  });
}

test("npm tarballs contain the license and launcher dependencies", (t) => {
  const root = scratch(t);
  const binaries = path.join(root, "binaries");
  const out = path.join(root, "out");
  for (const platform of platforms) {
    const folder = path.join(binaries, platform);
    const executable = platform === "win32-x64" ? "catalyst-tui.exe" : "catalyst-tui";
    fs.mkdirSync(folder, { recursive: true });
    fs.writeFileSync(path.join(folder, executable), '#!/bin/sh\necho "Catalyst 2.1.0"\n');
  }
  execFileSync(process.execPath, [fs.realpathSync(pack), version, binaries, out]);
  const names = platforms.map((platform) => `@catalystmc/cli-${platform}`);
  const manifest = JSON.parse(fs.readFileSync(path.join(out, "catalyst-mc", "package.json")));
  assert.deepEqual(manifest.optionalDependencies, Object.fromEntries(names.map((name) => [name, version])));

  for (const name of [...names, "catalyst-mc"]) {
    const cwd = path.join(out, name);
    assert.deepEqual(fs.readFileSync(path.join(cwd, "LICENSE")), fs.readFileSync(license));
    const args = ["pack", "--offline", "--ignore-scripts", "--json"];
    const [command, ...argv] = process.platform === "win32"
      ? ["cmd.exe", "/d", "/c", "npm.cmd", ...args]
      : ["npm", ...args];
    const report = JSON.parse(execFileSync(command, argv, {
      cwd,
      env: { ...process.env, npm_config_cache: path.join(root, "cache") },
    }));
    // npm 12 keys the report by package name; older versions return a list.
    const [tarball] = Object.values(report);
    assert.equal(tarball.filename, `${name.replace("@", "").replace("/", "-")}-${version}.tgz`);
    assert.ok(tarball.files.some((file) => file.path === "LICENSE"));
  }

  const target = `@catalystmc/cli-${process.platform}-${process.arch}`;
  if (process.platform !== "win32" && names.includes(target)) {
    const modules = path.join(out, "catalyst-mc", "node_modules");
    fs.mkdirSync(path.dirname(path.join(modules, target)), { recursive: true });
    fs.symlinkSync(path.join(out, target), path.join(modules, target), "dir");
    const entry = path.join(out, "catalyst-mc", "bin", "catalyst.js");
    assert.equal(execFileSync(process.execPath, [entry, "--version"], { encoding: "utf8" }).trim(),
      `Catalyst ${version}`);
  }
});

test("installer probes the staged binary before replacing an install", {
  skip: !["linux", "darwin"].includes(process.platform),
}, (t) => {
  const root = scratch(t);
  const installDir = path.join(root, "installed");
  const binDir = path.join(root, "bin");
  fs.mkdirSync(installDir);
  fs.mkdirSync(binDir);
  const installed = path.join(installDir, "catalyst");
  fs.writeFileSync(installed, "previous install");
  fs.writeFileSync(path.join(binDir, "curl"), '#!/bin/sh\ncp "$CATALYST_FIXTURE/${2##*/}" "$4"\n', {
    mode: 0o755,
  });
  const platform = `${process.platform}-${process.arch}`;
  const archive = `catalyst-${platform}.tar.gz`;
  const env = {
    ...process.env,
    PATH: `${binDir}:${process.env.PATH}`,
    CATALYST_INSTALL_DIR: installDir,
    CATALYST_FIXTURE: root,
  };
  function runInstaller(program) {
    fs.writeFileSync(path.join(root, "catalyst"), `#!/bin/sh\n${program}\n`);
    execFileSync("tar", ["-czf", path.join(root, archive), "-C", root, "catalyst"]);
    const hash = createHash("sha256").update(fs.readFileSync(path.join(root, archive))).digest("hex");
    fs.writeFileSync(path.join(root, "SHA256SUMS"), `${hash}  ${archive}\n`);
    return spawnSync("sh", [fs.realpathSync(installer)], { env, encoding: "utf8" });
  }
  const interrupted = runInstaller('kill -TERM "$PPID"; sleep 1');
  assert.equal(interrupted.status, 143, interrupted.stderr);
  assert.deepEqual(fs.readdirSync(installDir), ["catalyst"]);
  assert.equal(fs.readFileSync(installed, "utf8"), "previous install");
  const failed = runInstaller("exit 126");
  assert.equal(failed.status, 1, failed.stderr);
  assert.match(failed.stderr, /Catalyst could not run/);
  assert.doesNotMatch(failed.stdout, /Installed/);
  assert.equal(fs.readFileSync(installed, "utf8"), "previous install");
  const success = runInstaller('test "$1" = --version && echo "Catalyst 2.1.0"');
  assert.equal(success.status, 0, success.stderr);
  assert.match(success.stdout, /Installed Catalyst 2\.1\.0/);
  assert.deepEqual(fs.readdirSync(installDir), ["catalyst"]);
});

test("macOS packager builds Catalyst.app for the Bach installer", {
  skip: process.platform !== "darwin",
}, (t) => {
  const root = scratch(t);
  const binary = path.join(root, "catalyst");
  fs.writeFileSync(binary, "#!/bin/sh\necho \"Catalyst 2.1.0\"\n", { mode: 0o755 });
  const out = path.join(root, "out");
  execFileSync("bash", [fs.realpathSync(packager), "2.1.0", binary, "darwin-arm64", out]);
  const app = path.join(out, "Catalyst.app", "Contents", "MacOS", "catalyst");
  assert.equal(fs.existsSync(app), true);
  assert.equal(fs.existsSync(path.join(out, "Catalyst.icns")), true);
  assert.equal(execFileSync(app, ["--version"], { encoding: "utf8" }).trim(), "Catalyst 2.1.0");
});
