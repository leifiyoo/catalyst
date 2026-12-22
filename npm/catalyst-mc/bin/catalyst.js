#!/usr/bin/env node
"use strict";

// Starts the native Catalyst terminal app that npm installed for this platform.

const { spawn } = require("node:child_process");
const fs = require("node:fs");

const target = `${process.platform}-${process.arch}`;
const supported = ["linux-x64", "linux-arm64", "darwin-x64", "darwin-arm64", "win32-x64"];

if (!supported.includes(target)) {
  console.error(`Catalyst has no terminal build for ${target} yet.`);
  process.exit(1);
}

const name = process.platform === "win32" ? "catalyst-tui.exe" : "catalyst-tui";
let binary;
try {
  binary = require.resolve(`@catalystmc/cli-${target}/bin/${name}`);
} catch {
  console.error(
    `The @catalystmc/cli-${target} package is missing. Reinstall with optional dependencies enabled:\n` +
      "  npm install -g catalyst-mc"
  );
  process.exit(1);
}

if (process.platform !== "win32") {
  try {
    fs.accessSync(binary, fs.constants.X_OK);
  } catch {
    fs.chmodSync(binary, 0o755);
  }
}

const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });
const forwarded = process.platform === "win32" ? [] : ["SIGINT", "SIGTERM", "SIGHUP"];
for (const signal of forwarded) {
  process.on(signal, () => {
    if (child.exitCode === null) child.kill(signal);
  });
}
// Windows sends console events to the app directly; the launcher only has to outlive them.
if (process.platform === "win32") {
  for (const signal of ["SIGINT", "SIGBREAK", "SIGHUP"]) process.on(signal, () => {});
}
child.on("error", (error) => {
  console.error(`Couldn't start Catalyst: ${error.message}`);
  process.exit(1);
});
child.on("exit", (code, signal) => {
  if (signal) {
    for (const name of forwarded) process.removeAllListeners(name);
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code ?? 1);
});
