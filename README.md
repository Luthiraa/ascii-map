# ascii-map

Explore real cities in your terminal. Switch between 3D buildings and a labeled 2D street map, search for addresses, and get turn-by-turn directions.

## Demo

[![Terminal demo of 3D Paris, address search, and directions in Toronto. Click to watch at 60 fps.](https://raw.githubusercontent.com/Luthiraa/ascii-map/main/docs/demo.webp)](https://github.com/Luthiraa/ascii-map/releases/download/v2.1.0/ascii-map-demo.mp4)

## Install

```sh
npm install -g https://github.com/Luthiraa/ascii-map/releases/download/v2.1.0/ascii-map-cli-2.1.0.tgz
ascii-map --city toronto
```

Requires Node.js 18+. The package bundles binaries for macOS, Windows, and Linux (glibc 2.35+), on x64 and ARM64.

## Controls

| Key | Action |
| --- | --- |
| Arrows or WASD | Pan |
| `+` / `-` | Zoom |
| `J` / `L` · `I` / `K` | Rotate · tilt |
| `Tab` | Switch between 3D and 2D |
| `/` | Search for an address or place |
| `R` | Open directions |
| `?` | Show all controls |

In directions, use `Tab` to switch fields, `Enter` to search, and `F2` to change travel mode. Run `ascii-map --help` for command-line options.

## Build from source

With stable Rust and a native C compiler and linker, run `cargo install --path . --locked`. Append `--no-default-features` for a CPU-only build. The release workflow builds and tests the npm package across all six platforms. [GitHub Actions workflow](.github/workflows/npm.yml)

Map data © OpenStreetMap contributors, served by OpenFreeMap. Address search uses Photon and directions use OSRM. [OpenStreetMap](https://www.openstreetmap.org/copyright) · [OpenFreeMap](https://openfreemap.org/)
