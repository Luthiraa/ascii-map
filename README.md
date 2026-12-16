# ascii-map

Explore real cities in your terminal. Orbit 3D buildings, switch to a north-up street map, and look up places or get directions.

[![60 fps landmark reel featuring the CN Tower, Tower Bridge, the Colosseum, Tokyo Tower, and Marina Bay Sands](https://raw.githubusercontent.com/Luthiraa/ascii-map/v2.2.1/docs/landmarks.webp)](https://github.com/Luthiraa/ascii-map/releases/download/v2.2.1/ascii-map-landmarks.mp4)

## Install and run

```sh
npm install -g https://github.com/Luthiraa/ascii-map/releases/download/v2.2.1/ascii-map-cli-2.2.1.tgz
ascii-map --city toronto
ascii-map --city tokyo --flat
```

Once npm lists version 2.2.1, install from the registry with `npm install -g ascii-map-cli@latest`.

Requires Node.js 18+. Native builds are bundled for macOS, Windows, and Linux (glibc 2.35+) on x64 and ARM64.

## Controls

| Key | Action |
| --- | --- |
| Arrows or WASD | Pan |
| `+` / `-` | Zoom |
| `J` / `L` · `I` / `K` | Rotate · tilt |
| `Tab` | Switch between 3D and 2D |
| `/` · `R` | Search · directions |
| `?` · `Q` | Help · quit |

In Directions, use `Tab` to switch fields, `Enter` to search or select, and `F2` to change travel mode. Run `ascii-map --help` for CLI options.

## Build from source

```sh
cargo run --release --locked -- --city toronto
```

Requires stable Rust and a native C toolchain. Add `--no-default-features` before `--` for a CPU-only build.

Map data © OpenStreetMap contributors, served by OpenFreeMap. Search uses Photon and directions use OSRM. [OpenStreetMap](https://www.openstreetmap.org/copyright) · [OpenFreeMap](https://openfreemap.org/)
