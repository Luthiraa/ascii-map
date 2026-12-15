use std::{
    collections::{HashMap, HashSet, VecDeque},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;

use crate::{
    mesh,
    spatial::Geometry,
    view::{Placement, TileId},
};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const RETRY: Duration = Duration::from_secs(8);

#[derive(Default)]
struct Queue {
    pending: VecDeque<TileId>,
    active: HashSet<TileId>,
    closed: bool,
}

type Jobs = Arc<(Mutex<Queue>, Condvar)>;
type Loaded = (TileId, Result<Geometry>);

pub struct Tiles {
    jobs: Jobs,
    results: mpsc::Receiver<Loaded>,
    tiles: HashMap<TileId, Cached>,
    visible: HashSet<TileId>,
    offline: bool,
}

enum Cached {
    Ready(Geometry, Instant),
    Failed(String, Instant),
}

pub struct Progress {
    pub total: usize,
    pub ready: usize,
    pub failed: usize,
}

impl Tiles {
    pub fn new(offline: bool) -> Result<Self> {
        let jobs = Jobs::default();
        let (sender, results) = mpsc::channel();
        #[allow(
            deprecated,
            reason = "ring keeps the TLS build small and needs no CMake"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let tls = ureq::tls::TlsConfig::builder()
            .unversioned_rustls_crypto_provider(Arc::new(provider))
            .build();
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(6)))
            .user_agent(concat!(
                "ascii-map/",
                env!("CARGO_PKG_VERSION"),
                " (https://github.com/Luthiraa/ascii-map)"
            ))
            .build()
            .into();
        let cache = Arc::new(Cache::new());
        let tiles = Self {
            jobs,
            results,
            tiles: HashMap::new(),
            visible: HashSet::new(),
            offline,
        };
        for index in 0..4 {
            let jobs = Arc::clone(&tiles.jobs);
            let cache = Arc::clone(&cache);
            let agent = agent.clone();
            let sender = sender.clone();
            thread::Builder::new()
                .name(format!("map-tile-{index}"))
                .spawn(move || {
                    while let Some(id) = take_job(&jobs) {
                        let result = cache.load(id, &agent, offline);
                        if sender.send((id, result)).is_err() {
                            return;
                        }
                    }
                })?;
        }
        Ok(tiles)
    }

    pub fn update(&mut self, placements: &[Placement]) -> bool {
        self.visible.clear();
        self.visible.extend(placements.iter().map(|p| p.id));
        let now = Instant::now();
        let mut changed = false;
        let mut queue = self.jobs.0.lock().unwrap();
        for (id, result) in self.results.try_iter() {
            queue.active.remove(&id);
            let entry = match result {
                Ok(mesh) => {
                    changed |= self.visible.contains(&id);
                    Cached::Ready(mesh, now)
                }
                Err(error) => Cached::Failed(format!("{error:#}"), now + RETRY),
            };
            self.tiles.insert(id, entry);
        }
        queue.pending.clear();
        for p in placements {
            let id = p.id;
            let needed = match self.tiles.get_mut(&id) {
                Some(Cached::Ready(_, access)) => {
                    *access = now;
                    false
                }
                Some(Cached::Failed(_, retry)) => !self.offline && now >= *retry,
                None => true,
            };
            if needed && !queue.active.contains(&id) && !queue.pending.contains(&id) {
                queue.pending.push_back(id);
            }
        }
        if !queue.pending.is_empty() {
            self.jobs.1.notify_all();
        }
        drop(queue);
        self.evict();
        changed
    }

    fn evict(&mut self) {
        const MAX_TILES: usize = 96;
        const MAX_VERTICES: usize = 1_500_000;
        let mut vertices = self.tiles.values().map(Cached::vertices).sum::<usize>();
        if self.tiles.len() <= MAX_TILES && vertices <= MAX_VERTICES {
            return;
        }
        let mut unused: Vec<_> = self
            .tiles
            .iter()
            .filter(|(id, _)| !self.visible.contains(id))
            .map(|(&id, entry)| (entry.timestamp(), id))
            .collect();
        unused.sort_unstable_by_key(|(time, _)| *time);
        for (_, id) in unused {
            if self.tiles.len() <= MAX_TILES && vertices <= MAX_VERTICES {
                break;
            }
            if let Some(entry) = self.tiles.remove(&id) {
                vertices -= entry.vertices();
            }
        }
    }

    pub fn mesh(&self, id: TileId) -> Option<&Geometry> {
        match self.tiles.get(&id) {
            Some(Cached::Ready(mesh, _)) => Some(mesh),
            _ => None,
        }
    }

    pub fn progress(&self) -> Progress {
        let mut progress = Progress {
            total: self.visible.len(),
            ready: 0,
            failed: 0,
        };
        let queue = self.jobs.0.lock().unwrap();
        for id in &self.visible {
            match self.tiles.get(id) {
                Some(Cached::Ready(..)) => progress.ready += 1,
                Some(Cached::Failed(..))
                    if !queue.active.contains(id) && !queue.pending.contains(id) =>
                {
                    progress.failed += 1;
                }
                _ => {}
            }
        }
        progress
    }

    pub fn error(&self) -> Option<&str> {
        self.visible.iter().find_map(|id| match self.tiles.get(id) {
            Some(Cached::Failed(error, _)) => Some(error.as_str()),
            _ => None,
        })
    }
}

impl Cached {
    fn vertices(&self) -> usize {
        match self {
            Self::Ready(mesh, _) => mesh.vertices.len(),
            Self::Failed(..) => 0,
        }
    }

    fn timestamp(&self) -> Instant {
        match self {
            Self::Ready(_, time) | Self::Failed(_, time) => *time,
        }
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        self.jobs.0.lock().unwrap().closed = true;
        self.jobs.1.notify_all();
    }
}

fn take_job(jobs: &Jobs) -> Option<TileId> {
    let mut queue = jobs.0.lock().unwrap();
    while !queue.closed {
        if let Some(id) = queue.pending.pop_front() {
            queue.active.insert(id);
            return Some(id);
        }
        queue = jobs.1.wait(queue).unwrap();
    }
    None
}

struct Cache {
    root: PathBuf,
    legacy: Option<PathBuf>,
}

impl Cache {
    fn new() -> Self {
        let home = env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let default = env::var_os("XDG_CACHE_HOME")
            .or_else(|| env::var_os("LOCALAPPDATA"))
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".cache")))
            .unwrap_or_else(env::temp_dir)
            .join("ascii-map")
            .join("tiles");
        let custom = env::var_os("ASCII_MAP_CACHE_DIR").map(PathBuf::from);
        Self {
            legacy: custom
                .is_none()
                .then(|| home.map(|p| p.join(".asciimaps/cache")))
                .flatten(),
            root: custom.unwrap_or(default),
        }
    }

    fn load(&self, id: TileId, agent: &ureq::Agent, offline: bool) -> Result<Geometry> {
        let relative = PathBuf::from(id.z.to_string())
            .join(id.x.to_string())
            .join(format!("{}.pbf", id.y));
        let path = self.root.join(&relative);
        let mut stale = None;
        for candidate in
            std::iter::once(path.clone()).chain(self.legacy.iter().map(|p| p.join(&relative)))
        {
            let Ok(file) = fs::File::open(&candidate) else {
                continue;
            };
            let fresh = file
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|age| age < MAX_AGE);
            if let Ok(mesh) = read_limited(file).and_then(|bytes| decode_bytes(&bytes, id)) {
                if fresh || offline {
                    return Ok(mesh);
                }
                stale.get_or_insert(mesh);
            }
        }
        ensure!(
            !offline,
            "tile {}/{}/{} is missing from the offline cache",
            id.z,
            id.x,
            id.y
        );
        let url = format!(
            "https://tiles.openfreemap.org/planet/latest/{}/{}/{}.pbf",
            id.z, id.x, id.y
        );
        let result = (|| -> Result<_> {
            let mut response = agent
                .get(&url)
                .call()
                .context("OpenFreeMap request failed")?;
            let bytes = read_limited(response.body_mut().as_reader())?;
            let mesh = decode_bytes(&bytes, id)?;
            let _ = write_cache(&path, &bytes);
            Ok(mesh)
        })();
        match result {
            Ok(mesh) => Ok(mesh),
            Err(_) if stale.is_some() => Ok(stale.unwrap()),
            Err(error) => Err(error),
        }
    }
}

fn read_limited(reader: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "vector tile exceeds the size limit"
    );
    Ok(bytes)
}

fn decode_bytes(bytes: &[u8], id: TileId) -> Result<Geometry> {
    let (vertices, labels) = if bytes.starts_with(&[0x1f, 0x8b]) {
        mesh::decode(&read_limited(GzDecoder::new(bytes))?, id)?
    } else {
        mesh::decode(bytes, id)?
    };
    let mut geometry = Geometry::partition(vertices);
    geometry.labels = labels;
    Ok(geometry)
}

fn write_cache(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = fs::write(&temp, bytes).and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
