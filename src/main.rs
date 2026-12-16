mod ansi;
mod directions;
mod glyphs;
mod labels;
mod landmarks;
mod mesh;
mod navigation;
mod render;
mod route_overlay;
mod spatial;
mod terminal;
mod tiles;
mod view;

use std::{
    io::{self, IsTerminal, Write},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use render::{Choice, Renderer};
use spatial::Geometry;
use terminal::{CHROME_ROWS, Terminal};
use tiles::{Progress, Tiles};
use view::{Placement, View};

const MAX_SIZE: [u16; 2] = [360, 160];
const ATTRIBUTION: &str = "(c) OpenStreetMap contributors | OpenMapTiles | OpenFreeMap";
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const PAN_INTERVAL: Duration = Duration::from_millis(16);

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Start at a downtown city preset
    #[arg(long, value_enum)]
    city: Option<City>,
    /// Search for an address or place at startup
    #[arg(long, conflicts_with_all = ["lat", "lon"])]
    address: Option<String>,
    /// Override the starting latitude
    #[arg(long, allow_negative_numbers = true, value_parser = latitude)]
    lat: Option<f64>,
    /// Override the starting longitude
    #[arg(long, allow_negative_numbers = true, value_parser = longitude)]
    lon: Option<f64>,
    /// Set the starting zoom, from 0 to 19
    #[arg(long, value_parser = zoom)]
    zoom: Option<f64>,
    /// Set the starting map rotation in degrees
    #[arg(long, value_parser = bearing, allow_negative_numbers = true)]
    bearing: Option<f64>,
    /// Set the starting camera elevation between 22 and 80 degrees
    #[arg(long, value_parser = pitch)]
    pitch: Option<f64>,
    /// Hide map labels
    #[arg(long)]
    no_labels: bool,
    /// Start with a north-up 2D map
    #[arg(long)]
    flat: bool,
    /// Select the rasterizer
    #[arg(long, value_enum, default_value = "auto")]
    renderer: Choice,
    /// Use only tiles already on disk
    #[arg(long)]
    offline: bool,
    /// Disable terminal color
    #[arg(long)]
    no_color: bool,
    /// Use printable ASCII glyphs
    #[arg(long)]
    ascii: bool,
    /// Force terminal colors in snapshots or when NO_COLOR is set
    #[arg(long, conflicts_with = "no_color")]
    color: bool,
    /// Use Unicode mosaics in snapshots
    #[arg(long, conflicts_with = "ascii")]
    unicode: bool,
    /// Print one frame at COLUMNSxROWS
    #[arg(long, value_name = "SIZE", value_parser = dimensions)]
    snapshot: Option<[u16; 2]>,
}

#[derive(Clone, Copy, ValueEnum)]
enum City {
    Toronto,
    #[value(name = "new-york")]
    NewYork,
    Chicago,
    London,
    Paris,
    Tokyo,
}

impl City {
    const ALL: [Self; 6] = [
        Self::Toronto,
        Self::NewYork,
        Self::Chicago,
        Self::London,
        Self::Paris,
        Self::Tokyo,
    ];

    fn data(self) -> (&'static str, f64, f64, f64) {
        match self {
            Self::Toronto => ("Toronto", 43.6441, -79.3860, 14.7),
            Self::NewYork => ("New York", 40.7680, -73.9820, 14.75),
            Self::Chicago => ("Chicago", 41.8879, -87.6307, 14.75),
            Self::London => ("London", 51.5063, -0.0790, 15.0),
            Self::Paris => ("Paris", 48.8577, 2.2951, 15.0),
            Self::Tokyo => ("Tokyo", 35.6586, 139.7475, 15.0),
        }
    }
}

fn range(input: &str, min: f64, max: f64) -> Result<f64, String> {
    let value = input
        .parse()
        .map_err(|_| format!("expected a number between {min} and {max}"))?;
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(format!("expected a number between {min} and {max}"))
    }
}

fn latitude(input: &str) -> Result<f64, String> {
    range(input, -90.0, 90.0)
}

fn longitude(input: &str) -> Result<f64, String> {
    range(input, -180.0, 180.0)
}

fn zoom(input: &str) -> Result<f64, String> {
    range(input, 0.0, 19.0)
}

fn bearing(input: &str) -> Result<f64, String> {
    range(input, -360.0, 360.0)
}
fn pitch(input: &str) -> Result<f64, String> {
    range(input, 22.0, 80.0)
}

fn dimensions(input: &str) -> Result<[u16; 2], String> {
    let error = || {
        format!(
            "expected COLUMNSxROWS between 12x8 and {}x{}",
            MAX_SIZE[0], MAX_SIZE[1]
        )
    };
    let (width, height) = input.split_once('x').ok_or_else(error)?;
    let size = [
        width.parse().map_err(|_| error())?,
        height.parse().map_err(|_| error())?,
    ];
    if (12..=MAX_SIZE[0]).contains(&size[0]) && (8..=MAX_SIZE[1]).contains(&size[1]) {
        Ok(size)
    } else {
        Err(error())
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    let interactive =
        args.snapshot.is_none() && io::stdin().is_terminal() && io::stdout().is_terminal();
    let map_height = if interactive {
        crossterm::terminal::size()?.1.saturating_sub(CHROME_ROWS)
    } else {
        args.snapshot.unwrap_or([100, 35])[1]
    };
    let coordinate_zoom = if args.lat.is_some() || args.lon.is_some() {
        14.7
    } else {
        0.0
    };
    let (name, mut lat, mut lon, mut zoom) =
        args.city
            .map(City::data)
            .unwrap_or(("", 0.0, 0.0, coordinate_zoom));
    let place = match &args.address {
        Some(address) if args.offline => {
            let coords = directions::coordinates(address)
                .context("Address search needs a connection; enter coordinates for offline maps")?;
            Some(directions::Place {
                title: address.clone(),
                address: address.clone(),
                coords,
                zoom: 16.0,
            })
        }
        Some(address) => Some(
            directions::Services::new()
                .search(address)?
                .into_iter()
                .next()
                .context("No matching address or place")?,
        ),
        None => None,
    };
    if let Some(place) = &place {
        [lat, lon] = place.coords;
        zoom = place.zoom;
    }
    let mut view = View::new(
        args.lat.unwrap_or(lat),
        args.lon.unwrap_or(lon),
        args.zoom
            .unwrap_or_else(|| fit_zoom(zoom, map_height).max(0.0)),
        args.flat,
    );
    if let Some(bearing) = args.bearing {
        view.bearing = bearing.rem_euclid(360.0) as f32;
    }
    if let Some(pitch) = args.pitch {
        view.pitch = pitch as f32;
    }
    let ascii = args.ascii || (!interactive && !args.color && !args.unicode);
    let color =
        args.color || (interactive && !args.no_color && std::env::var_os("NO_COLOR").is_none());
    if args.color {
        crossterm::style::force_color_output(true);
    }
    let mut map = Map::new(args.offline, args.renderer, ascii, color, !args.no_labels)?;
    if interactive {
        let mut nav = navigation::Navigation::new(args.offline);
        let label = if let Some(place) = place {
            nav.pin = Some(place.coords);
            navigation::safe_text(&place.title)
        } else if args.lat.is_some() || args.lon.is_some() {
            String::new()
        } else {
            name.to_owned()
        };
        interact(&mut view, &mut map, color, label, args.offline, nav)
    } else {
        snapshot(
            &view,
            &mut map,
            args.snapshot.unwrap_or([100, 35]),
            color,
            place.as_ref().map(|place| place.coords),
        )
    }
}

struct Map {
    tiles: Tiles,
    renderer: Renderer,
    scene: Scene,
    samples: Vec<u8>,
    cells: Vec<glyphs::Cell>,
    surface: glyphs::Surface,
    pan: Option<[i16; 2]>,
    ascii: bool,
    color: bool,
    labels: bool,
}

impl Map {
    fn new(
        offline: bool,
        renderer: Choice,
        ascii: bool,
        color: bool,
        labels: bool,
    ) -> Result<Self> {
        Ok(Self {
            tiles: Tiles::new(offline)?,
            renderer: Renderer::new(renderer)?,
            scene: Scene::default(),
            samples: Vec::new(),
            cells: Vec::new(),
            surface: glyphs::Surface::default(),
            pan: None,
            ascii,
            color,
            labels,
        })
    }

    fn draw(
        &mut self,
        view: &View,
        size: [u16; 2],
        locations: &[Placement],
        route: &[[f64; 2]],
        pin: Option<[f64; 2]>,
    ) -> Result<()> {
        self.scene.update(view, locations, &self.tiles);
        let transform = view.transform(size, self.scene.origin);
        self.pan = self
            .renderer
            .draw(&self.scene.geometry, transform, size, &mut self.samples)?;
        let surface = self
            .surface
            .compose(&self.samples, size, self.ascii, self.color, self.pan);
        self.cells.clear();
        self.cells.extend_from_slice(surface);
        route_overlay::draw(
            view,
            &transform,
            self.scene.origin,
            size,
            &mut self.cells,
            route,
            pin,
        );
        if self.labels {
            let names =
                landmarks::labels(view, size, &transform, self.scene.origin, &mut self.cells);
            if view.flat {
                let nearby = locations
                    .iter()
                    .filter_map(|placement| {
                        let [x, y] = self.scene.origin;
                        let mesh = self.tiles.mesh(placement.id)?;
                        let offset = [(placement.x - x) as f32, (placement.id.y as i32 - y) as f32];
                        Some(mesh.labels.iter().map(move |label| (label, offset)))
                    })
                    .flatten();
                labels::draw(
                    nearby,
                    &transform,
                    size,
                    view.zoom,
                    self.ascii,
                    &names,
                    &mut self.cells,
                );
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Scene {
    geometry: Geometry,
    contributors: Vec<Placement>,
    origin: [i32; 2],
    flat: bool,
    source_zoom: u8,
}

impl Scene {
    fn update(&mut self, view: &View, locations: &[Placement], tiles: &Tiles) {
        const RETAINED_VERTICES: usize = 1_500_000;
        let center = view.origin();
        let source_zoom = view.tile_zoom();
        let moved = (0..2).any(|i| (center[i] - self.origin[i]).abs() > 2);
        let added_vertices = locations
            .iter()
            .filter(|p| !self.contributors.contains(p))
            .filter_map(|p| tiles.mesh(p.id))
            .map(|mesh| mesh.vertices.len())
            .sum::<usize>();
        let trim = added_vertices != 0
            && self.geometry.vertices.len() + added_vertices > RETAINED_VERTICES
            && self.contributors.iter().any(|p| !locations.contains(p));
        if moved || self.source_zoom != source_zoom || self.flat != view.flat || trim {
            self.origin = center;
            self.source_zoom = source_zoom;
            self.flat = view.flat;
            self.geometry.clear();
            self.contributors.clear();
            if !view.flat {
                landmarks::append_models(&mut self.geometry, center, source_zoom);
            }
        }

        // Keep nearby meshes resident as the camera moves across a tile edge.
        for placement in locations {
            if !self.contributors.contains(placement)
                && let Some(mesh) = tiles.mesh(placement.id)
            {
                let dx = (placement.x - self.origin[0]) as f32;
                let dy = (placement.id.y as i32 - self.origin[1]) as f32;
                self.geometry.append(mesh, [dx, dy, 0.0]);
                self.contributors.push(*placement);
            }
        }
    }
}

fn snapshot(
    view: &View,
    map: &mut Map,
    size: [u16; 2],
    color: bool,
    pin: Option<[f64; 2]>,
) -> Result<()> {
    let locations = view.tiles(size[0], size[1]);
    let deadline = Instant::now() + Duration::from_secs(20);
    let progress = loop {
        map.tiles.update(&locations);
        let progress = map.tiles.progress();
        if progress.ready + progress.failed == progress.total || Instant::now() >= deadline {
            break progress;
        }
        thread::sleep(POLL_INTERVAL);
    };
    let reason = map
        .tiles
        .error()
        .unwrap_or("timed out waiting for vector tiles");
    ensure!(progress.ready > 0, "{reason}");
    if progress.ready != progress.total {
        eprintln!(
            "ascii-map: loaded {}/{} tiles. {reason}",
            progress.ready, progress.total
        );
    }
    map.draw(view, size, &locations, &[], pin)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    terminal::snapshot(&mut out, size[0], &map.cells, color)?;
    writeln!(out, "{ATTRIBUTION}")?;
    out.flush()?;
    Ok(())
}

fn interact(
    view: &mut View,
    map: &mut Map,
    color: bool,
    mut label: String,
    offline: bool,
    mut nav: navigation::Navigation,
) -> Result<()> {
    let mut term = Terminal::open(color)?;
    let (width, height) = crossterm::terminal::size()?;
    let mut terminal_size = [width, height];
    let mut changed = true;
    let mut panel_changed = false;
    let mut reset = true;
    let mut help = false;
    let mut previous_status = String::new();
    let mut locations = Vec::new();
    let mut previous_size = [0; 2];
    let mut previous_route = false;
    let mut pan = Pan::default();
    loop {
        let [width, height] = terminal_size;
        let small = width < 12 || height < CHROME_ROWS + 8;
        let content = [
            width.min(MAX_SIZE[0]),
            height.saturating_sub(CHROME_ROWS).min(MAX_SIZE[1]),
        ];
        let (size, panel_size) = layout(content, nav.open());
        let update = nav.poll();
        if matches!(update, navigation::Update::Go(_) | navigation::Update::Fit) {
            pan = Pan::default();
        }
        panel_changed |= apply_navigation(update, view, &mut label, &nav, size, &mut changed);
        changed |= !help && pan.advance(view);
        let mut loading = false;
        if small || help {
            if reset {
                if small {
                    term.message(
                        terminal_size,
                        &["Resize the terminal to view the map.", "Q quits"],
                    )?;
                } else {
                    term.message(terminal_size, HELP)?;
                }
            }
        } else {
            let resized = size != previous_size;
            if changed || resized || reset {
                locations = view.tiles(size[0], size[1]);
            }
            let improved = map.tiles.update(&locations);
            let renderer_changed = map.renderer.refresh();
            let progress = map.tiles.progress();
            loading = progress.ready + progress.failed < progress.total;
            let status = status(&progress, offline);
            let redraw_map = changed
                || resized
                || improved
                || renderer_changed
                || reset
                || previous_route != nav.has_route();
            if redraw_map {
                let points = nav
                    .route
                    .as_ref()
                    .map_or(&[][..], |route| route.points.as_slice());
                map.draw(view, size, &locations, points, nav.pin)?;
            }
            if redraw_map || panel_changed || status != previous_status {
                let (lat, lon) = view.coords();
                let mode = if view.flat { "2D" } else { "3D" };
                let heading = if label.is_empty() {
                    "ascii-map".to_string()
                } else {
                    format!("ascii-map / {label}")
                };
                let title = format!(" {heading} ");
                let detail = format!(
                    "  {mode} / {}    {lat:.4}, {lon:.4}    Zoom {:.2}",
                    map.renderer.name(),
                    view.zoom
                );
                let footer = if nav.has_route() {
                    "(c) OpenStreetMap contributors | OSRM/FOSSGIS | OpenMapTiles | OpenFreeMap | Fix map: osm.org/fixthemap"
                } else {
                    ATTRIBUTION
                };
                let panel = nav.lines(panel_size[0], panel_size[1]);
                term.frame(terminal::Frame {
                    size,
                    content,
                    panel: &panel,
                    cells: redraw_map.then_some(map.cells.as_slice()),
                    title: &title,
                    detail: &detail,
                    status: &status,
                    footer,
                    pan: map
                        .pan
                        .take()
                        .filter(|_| !reset && !nav.open() && size[0] == width),
                })?;
                previous_status = status;
                previous_size = size;
                previous_route = nav.has_route();
            }
        }
        changed = false;
        panel_changed = false;
        reset = false;

        let delay = if loading || nav.busy() {
            POLL_INTERVAL
        } else {
            Duration::from_millis(150)
        };
        if !event::poll(pan.delay().map_or(delay, |next| delay.min(next)))? {
            continue;
        }
        for _ in 0..32 {
            match event::read()? {
                Event::Resize(width, height) => {
                    terminal_size = [width, height];
                    reset = true;
                }
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        return Ok(());
                    }
                    if key.code == KeyCode::Char('q') && (!nav.open() || !nav.typing()) {
                        return Ok(());
                    }
                    if !help && nav.open() {
                        let update = nav.key(key);
                        if matches!(update, navigation::Update::Nothing)
                            && nav.has_route()
                            && matches!(
                                key.code,
                                KeyCode::Char('w' | 'a' | 's' | 'd' | '+' | '-' | '=')
                            )
                        {
                            changed |= handle(view, key, &mut label, size[1], &mut pan);
                        } else {
                            if matches!(update, navigation::Update::Go(_) | navigation::Update::Fit)
                            {
                                pan = Pan::default();
                            }
                            let (next_size, _) = layout(content, nav.open());
                            panel_changed |= apply_navigation(
                                update,
                                view,
                                &mut label,
                                &nav,
                                next_size,
                                &mut changed,
                            );
                        }
                    } else if !help && !nav.busy() && key.code == KeyCode::Char('/') {
                        nav.search();
                        panel_changed = true;
                    } else if !help && !nav.busy() && matches!(key.code, KeyCode::Char('r' | 'R')) {
                        let (lat, lon) = view.coords();
                        nav.directions([lat, lon]);
                        panel_changed = true;
                    } else if matches!(key.code, KeyCode::Char('?') | KeyCode::F(1))
                        || help && key.code == KeyCode::Esc
                    {
                        help = !help;
                        pan = Pan::default();
                        reset = true;
                    } else if !help && key.code == KeyCode::Char('n') {
                        map.labels = !map.labels;
                        changed = true;
                    } else if !help {
                        changed |= handle(view, key, &mut label, size[1], &mut pan);
                    }
                }
                Event::Paste(text) if !help => panel_changed |= nav.paste(&text),
                _ => {}
            }
            if !event::poll(Duration::ZERO)? {
                break;
            }
        }
    }
}

fn layout([width, height]: [u16; 2], open: bool) -> ([u16; 2], [u16; 2]) {
    if !open {
        return ([width, height], [0, 0]);
    }
    if width >= 76 {
        let side = (width / 3).clamp(32, 48);
        ([width - side, height], [side, height])
    } else {
        let rows = (height / 2).max(6).min(height.saturating_sub(1));
        ([width, (height - rows).max(1)], [width, rows])
    }
}

fn apply_navigation(
    update: navigation::Update,
    view: &mut View,
    label: &mut String,
    nav: &navigation::Navigation,
    size: [u16; 2],
    changed: &mut bool,
) -> bool {
    match update {
        navigation::Update::Nothing => false,
        navigation::Update::Redraw => true,
        navigation::Update::Go(place) => {
            *changed = true;
            view.center = view::mercator(place.coords[0], place.coords[1]);
            view.zoom = place.zoom;
            *label = navigation::safe_text(&place.title);
            true
        }
        navigation::Update::Fit => {
            *changed = true;
            if let Some(route) = &nav.route {
                route_overlay::fit(view, &route.points, size);
                label.clear();
            }
            true
        }
    }
}

fn status(progress: &Progress, offline: bool) -> String {
    let controls = "/ search   R directions   Arrows pan   +/- zoom   Tab 2D/3D   ? help   Q quit";
    let waiting = progress.total - progress.ready - progress.failed;
    if waiting > 0 {
        format!(
            " Loading {}/{} tiles  |  {controls}",
            progress.ready, progress.total
        )
    } else if progress.failed > 0 {
        let location = if offline {
            "offline cache"
        } else {
            "OpenFreeMap"
        };
        format!(
            " {} missing from {location}  |  {controls}",
            progress.failed
        )
    } else {
        format!(" {controls}")
    }
}

fn fit_zoom(zoom: f64, height: u16) -> f64 {
    zoom + (f64::from(height.clamp(18, 38)) / 38.0).log2()
}

#[derive(Default)]
struct Pan {
    pending: [i16; 2],
    next: Option<Instant>,
}

impl Pan {
    fn push(&mut self, direction: [i16; 2]) {
        for (distance, delta) in self.pending.iter_mut().zip(direction) {
            *distance = distance.saturating_add(delta);
        }
        self.next = (self.pending != [0; 2]).then(|| self.next.unwrap_or_else(Instant::now));
    }

    fn delay(&self) -> Option<Duration> {
        self.next
            .map(|next| next.saturating_duration_since(Instant::now()))
    }

    fn advance(&mut self, view: &mut View) -> bool {
        let now = Instant::now();
        if !self.next.is_some_and(|next| next <= now) {
            return false;
        }
        let [dx, dy] = std::array::from_fn(|i| {
            let distance = self.pending[i];
            let minimum = if i == 0 && distance.unsigned_abs() > 1 {
                2
            } else {
                1
            };
            let step =
                distance.signum() * (distance.unsigned_abs().div_ceil(3) as i16).clamp(minimum, 10);
            self.pending[i] -= step;
            step
        });
        self.next = (self.pending != [0; 2]).then_some(now + PAN_INTERVAL);
        view.pan(f32::from(dx), f32::from(dy));
        true
    }
}

fn handle(view: &mut View, key: KeyEvent, label: &mut String, height: u16, pan: &mut Pan) -> bool {
    let step = if key.modifiers.contains(KeyModifiers::SHIFT) {
        2
    } else {
        1
    };
    if let Some(direction) = match key.code {
        KeyCode::Up | KeyCode::Char('w' | 'W') => Some([0, -3]),
        KeyCode::Down | KeyCode::Char('s' | 'S') => Some([0, 3]),
        KeyCode::Left | KeyCode::Char('a' | 'A') => Some([-5, 0]),
        KeyCode::Right | KeyCode::Char('d' | 'D') => Some([5, 0]),
        _ => None,
    } {
        pan.push(direction.map(|delta| delta * step));
        return false;
    }
    match key.code {
        KeyCode::Char('j') => view.bearing = (view.bearing - 10.0).rem_euclid(360.0),
        KeyCode::Char('l') => view.bearing = (view.bearing + 10.0).rem_euclid(360.0),
        KeyCode::Char('i') => view.pitch = (view.pitch + 5.0).min(80.0),
        KeyCode::Char('k') => view.pitch = (view.pitch - 5.0).max(22.0),
        KeyCode::Char('+' | '=') => view.zoom = (view.zoom + 0.25).min(19.0),
        KeyCode::Char('-' | '_') => view.zoom = (view.zoom - 0.25).max(0.0),
        KeyCode::Tab => view.flat = !view.flat,
        KeyCode::Char('0') => {
            view.bearing = 45.0;
            view.pitch = 35.26439;
        }
        KeyCode::Char(digit @ '1'..='6') => {
            let (name, lat, lon, zoom) = City::ALL[(digit as u8 - b'1') as usize].data();
            *view = View::new(lat, lon, fit_zoom(zoom, height), view.flat);
            *label = name.to_owned();
        }
        _ => return false,
    }
    *pan = Pan::default();
    true
}

const HELP: &[&str] = &[
    " ascii-map / Controls",
    "",
    " Arrows or WASD   Pan (Shift moves twice as far)",
    " J / L            Rotate",
    " I / K            Tilt",
    " + / -            Zoom",
    " Tab              Switch between 2D and 3D",
    " 0                Set the isometric angle",
    " /                Search for an address or place",
    " R                Directions",
    " N                Toggle map labels",
    " 1-6              Toronto, New York, Chicago, London, Paris, Tokyo",
    " ? / Esc          Close help",
    " Q / Ctrl+C       Quit",
    "",
    " Pale roofs   Slate walls   Gray streets   Ochre arterials",
    " Mauve rail   Blue water    Green parks",
    "",
    ATTRIBUTION,
];
