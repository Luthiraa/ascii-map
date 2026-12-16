# ascii-map

A Rust terminal map of real cities with an orthographic 3D camera. The viewer uses shaded building footprints, directional streets, rivers, and parks. The default city views include named landmarks so you can orient yourself as you pan or rotate.

## Demo

[![Animated terminal demo showing 3D Paris, address search, and directions in Toronto](https://raw.githubusercontent.com/Luthiraa/ascii-map/main/docs/demo.webp)](https://github.com/Luthiraa/ascii-map/releases/download/v2.1.0/ascii-map-demo.mp4)

[Watch the 16-second demo at 60 fps](https://github.com/Luthiraa/ascii-map/releases/download/v2.1.0/ascii-map-demo.mp4)

## Run

Build with a recent stable Rust toolchain and a native C compiler and linker.

```sh
cargo run --release --locked -- --city toronto
cargo install --path . --locked
```

```sh
ascii-map --address "301 Front Street West, Toronto"
ascii-map --city paris
ascii-map --city tokyo --pitch 42 --bearing 30
ascii-map --lat 41.8902 --lon 12.4922 --zoom 15.5
ascii-map --city chicago --flat
ascii-map --city toronto --snapshot 128x44 --color
ascii-map --city london --snapshot 120x40 --ascii > london.txt
```

The interactive map uses color and Unicode mosaic glyphs by default. Use `--ascii` for printable ASCII or `--no-color` for monochrome. Redirected output defaults to a single 100×35 ASCII frame, followed by attribution. Use `--snapshot` to set the dimensions, `--unicode` for monochrome mosaic glyphs, or `--color` for ANSI truecolor mosaics. `--no-labels` hides map labels. The north-up 2D view shows names from the tiles for streets, neighborhoods, parks, water, and stations. Zoom in for local streets. The viewer uses Latin or romanized names where supplied and preserves supported accents in Unicode mode.

## Controls

| Key | Action |
| --- | --- |
| Arrows or WASD | Pan. Hold Shift to move twice as far. |
| J / L | Rotate |
| I / K | Tilt |
| + / − | Zoom |
| Tab | Switch between 3D and north-up 2D |
| 0 | Set the isometric angle |
| / | Find an address or place |
| R | Open directions |
| N | Toggle map labels |
| 1–6 | Toronto, New York, Chicago, London, Paris, Tokyo |
| ? or F1 | Show the controls |
| Q or Ctrl+C | Quit |

## Address search and directions

Press `/`, type an address or place, and press Enter. Pick a result with the arrow keys and Enter to go to it. Include the city or country for ambiguous addresses. Both search and directions accept `latitude, longitude` as well.

Press `R` for directions. The map center is the initial origin. Use Tab to edit either endpoint, Enter to search, and the arrow keys and Enter to select an address. Once both endpoints are resolved, the panel shows the route, estimated duration, and turn-by-turn steps. The route is drawn between `A` and `B` on the 2D map. F2 cycles through driving, walking, and cycling. Use the arrow keys to scroll steps, `F` to fit the route, and Esc to close directions. The panel moves below the map in a narrow terminal.

Address lookups are sent to Photon, and routing coordinates are sent to OSRM. The defaults are public services for occasional use. Coverage and availability depend on the providers and OpenStreetMap data. Set `ASCII_MAP_GEOCODER` to a Photon server base URL and `ASCII_MAP_ROUTER` to an OSRM host with `/routed-car`, `/routed-foot`, and `/routed-bike` endpoints for a deployment that needs dedicated service capacity. `--offline` keeps the map on cached tiles and allows direct coordinate navigation. [Photon](https://github.com/komoot/photon#demo-server) · [FOSSGIS routing](https://routing.openstreetmap.de/about.html) · [Fix the map](https://www.openstreetmap.org/fixthemap)

## npm packaging

The existing `ascii-map-cli` package provides the `ascii-map` command. Published releases bundle native executables for Linux, macOS, and Windows on x64 and ARM64. The Linux builds target glibc 2.35 or later. A source checkout needs Node.js 18 or later, a current Rust toolchain, and a native compiler and linker.

```sh
npm ci
npm run build
npm test
npm start -- --flat
npm pack
```

The local pack contains the binary for the platform that built it. The [Native npm package workflow](.github/workflows/npm.yml) builds and tests all six platforms, assembles a single tarball, and smoke-tests the installed CLI. It uploads the tarball as the `ascii-map-cli-npm` artifact. To publish a release, configure the package's npm trusted publisher for `Luthiraa/ascii-map` and `npm.yml`, leave **Environment** blank, and enable **Allow npm publish**. Run the workflow on `main` with **Publish** enabled. Increment the version in both manifests and update both lockfiles before a subsequent release. [npm trusted publishing](https://docs.npmjs.com/trusted-publishers/)

## Rendering and map data

Both renderers rasterize eight depth-tested samples per character cell. The viewer fits solid block glyphs to building faces and shorelines, reserves Braille for thin detail, and uses separate palettes for building façades, streets, rail, and water. Subtle seams separate adjacent building roofs with the same surface color. Ratatui lays out the interface. On compatible terminals, panning shifts the existing map cells within the map area and sends only the changes. Other terminals use a standard cell diff.

`--renderer auto` starts drawing on the CPU while it probes for a Vulkan, Metal, or Direct3D 12 hardware adapter. Map tiles load in the background, and the renderers skip geometry outside the camera. For small pans the viewer shifts the previous samples and rasterizes the newly exposed strips. Nearby meshes stay resident across tile boundaries, and the GPU uploads newly loaded geometry incrementally. Use `--renderer gpu` to require the graphics backend, `--renderer cpu` to select software rasterization, or `cargo install --path . --locked --no-default-features` for a CPU-only build.

OpenFreeMap serves the underlying OSM data as OpenMapTiles vector tiles. Building heights and elevated bases use the source's render-height fields where available. Other buildings use an 8 m height and a flat roof. Street widths and bridge deck heights are approximations based on feature classes. At detailed zooms the CN Tower, Eiffel Tower, and Tokyo Tower use simplified profiles with published overall heights. Source detail goes up to tile zoom 14. Higher camera zooms make that geometry easier to inspect. [CN Tower height diagram](https://www.cntower.ca/media/2216/download?inline) · [Eiffel Tower dimensions](https://www.toureiffel.paris/en/the-monument/key-figures) · [Tokyo Tower](https://www.gotokyo.org/en/spot/4/index.html)

Four background workers fetch tiles and build spatially grouped meshes. Source tiles are cached under `$XDG_CACHE_HOME/ascii-map/tiles` or `~/.cache/ascii-map/tiles` on Unix, and `%LOCALAPPDATA%/ascii-map/tiles` on Windows. Set `ASCII_MAP_CACHE_DIR` to override the path. The previous viewer's `~/.asciimaps/cache` can also be read automatically. Use `--offline` for cached areas.

Map data © OpenStreetMap contributors, delivered by OpenFreeMap using OpenMapTiles. [OpenStreetMap copyright](https://www.openstreetmap.org/copyright) · [OpenFreeMap](https://openfreemap.org/) · [OpenMapTiles schema](https://openmaptiles.org/docs/schema/)
