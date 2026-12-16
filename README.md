<h1 align="center"><samp>ascii-map</samp></h1>

<p align="center"><samp>explore cities in 3d, search for places, and get directions in your terminal.</samp></p>

<p align="center">
  <a href="docs/ascii-map-demo.mp4">
    <img src="https://raw.githubusercontent.com/Luthiraa/ascii-map/c21bbc4dbdd87799e803d6c6244c086c669c19a9/docs/ascii-map-demo.gif" width="640" alt="3d landmark views including the sydney opera house, a pan along central park, and a pass across tower bridge">
  </a>
  <br>
  <samp><a href="docs/ascii-map-demo.mp4">watch the full demo at 60 fps</a></samp>
</p>

## <samp>install and run</samp>

```sh
npm install -g ascii-map-cli@latest
ascii-map
```

<samp>requires node.js 18+. supports macos, windows, and linux (glibc 2.35+) on x64 and arm64.</samp>
<samp>use <code>--city</code> or <code>--address</code> to start at a specific place.</samp>

## <samp>controls</samp>

| <samp>key</samp> | <samp>action</samp> |
| --- | --- |
| <samp>wasd or arrow keys</samp> | <samp>pan</samp> |
| `+` / `-` | <samp>zoom</samp> |
| `j` / `l` · `i` / `k` | <samp>rotate · tilt</samp> |
| `tab` | <samp>switch between 3d and 2d</samp> |
| `/` · `r` | <samp>search · directions</samp> |
| `?` · `q` | <samp>help · quit</samp> |

<samp>in directions, use <kbd>tab</kbd> to switch fields, <kbd>enter</kbd> to search or select, and <kbd>f2</kbd> to change travel mode. run <code>ascii-map --help</code> for all options.</samp>

## <samp>build from source</samp>

```sh
cargo run --release --locked
```

<samp>requires stable rust and a native c toolchain. add <code>--no-default-features</code> before <code>--</code> for a cpu-only build.</samp>

---

<samp>map data © <a href="https://www.openstreetmap.org/copyright">openstreetmap contributors</a> · tiles by <a href="https://openfreemap.org/">openfreemap</a> · search by photon · directions by osrm</samp>
