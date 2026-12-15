export const supported = [
  "darwin-arm64", "darwin-x64",
  "linux-arm64", "linux-x64",
  "win32-arm64", "win32-x64",
];

export function executable(platform) {
  return platform.startsWith("win32-") ? "ascii-map.exe" : "ascii-map";
}
