#!/usr/bin/env node
import { spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { constants } from "node:os";
import { fileURLToPath } from "node:url";
import { executable, supported } from "./platform.js";

const platform = `${process.platform}-${process.arch}`;
const name = executable(platform);
const binary = fileURLToPath(new URL(`../native/${platform}/${name}`, import.meta.url));
if (!supported.includes(platform) || !existsSync(binary)) {
  console.error(supported.includes(platform)
    ? `ascii-map: the ${platform} executable is missing from this package. In a source checkout, run npm run build.`
    : `ascii-map: no packaged executable for ${platform}. Build from https://github.com/Luthiraa/ascii-map.`);
  process.exitCode = 1;
} else {
  const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    process.on(signal, () => child.kill(signal));
  }
  child.once("error", (error) => {
    console.error(`ascii-map: could not start the ${platform} executable (${error.message})`);
    process.exitCode = 1;
  });
  child.once("exit", (code, signal) => {
    process.exitCode = code ?? (128 + (constants.signals[signal] ?? 1));
  });
}
