import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, mkdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import { executable, supported } from "../bin/platform.js";

const platform = `${process.platform}-${process.arch}`;
const native = (key) => path.join("native", key, executable(key));
const manifest = JSON.parse(readFileSync("package.json", "utf8"));
const rust = readFileSync("Cargo.toml", "utf8").match(/^version = "([^"]+)"/m)?.[1];
if (manifest.version !== rust) throw new Error("Cargo and npm versions differ");

const [command] = process.argv.slice(2);
switch (command) {
  case "build": {
    execFileSync("cargo", ["build", "--release", "--locked"], { stdio: "inherit" });
    const target = process.env.CARGO_TARGET_DIR || "target";
    mkdirSync(path.dirname(native(platform)), { recursive: true });
    copyFileSync(path.join(target, "release", executable(platform)), native(platform));
    if (process.platform !== "win32") chmodSync(native(platform), 0o755);
    break;
  }
  case "verify":
    for (const key of supported) {
      if (!statSync(native(key)).size) throw new Error(`Empty binary for ${key}`);
    }
    break;
  case "smoke": {
    const result = execFileSync(process.execPath, ["bin/ascii-map.js", "--version"], { encoding: "utf8" });
    if (result.trim() !== `ascii-map ${manifest.version}`) throw new Error(`Unexpected version: ${result}`);
    console.log(result.trim());
    break;
  }
  default:
    throw new Error("Use build, verify, or smoke");
}
