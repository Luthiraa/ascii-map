use std::{
    collections::HashMap,
    env,
    io::Read,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub title: String,
    pub address: String,
    pub coords: [f64; 2], // latitude, longitude
    pub zoom: f64,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Mode {
    #[default]
    Drive,
    Walk,
    Bike,
}

impl Mode {
    pub fn next(self) -> Self {
        match self {
            Self::Drive => Self::Walk,
            Self::Walk => Self::Bike,
            Self::Bike => Self::Drive,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Drive => "Drive",
            Self::Walk => "Walk",
            Self::Bike => "Bike",
        }
    }

    fn profile(self) -> &'static str {
        match self {
            Self::Drive => "car",
            Self::Walk => "foot",
            Self::Bike => "bike",
        }
    }
}

pub struct Route {
    pub points: Vec<[f64; 2]>,
    pub distance: f64,
    pub duration: f64,
    pub steps: Vec<String>,
}

pub struct Services {
    agent: ureq::Agent,
    geocoder: String,
    router: String,
    cache: HashMap<String, Vec<Place>>,
    last_search: Option<Instant>,
    last_route: Option<Instant>,
}

impl Services {
    pub fn new() -> Self {
        #[allow(
            deprecated,
            reason = "ring keeps the TLS build small and needs no CMake"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let agent = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .unversioned_rustls_crypto_provider(Arc::new(provider))
                    .build(),
            )
            .timeout_global(Some(Duration::from_secs(12)))
            .user_agent(concat!(
                "ascii-map/",
                env!("CARGO_PKG_VERSION"),
                " (https://github.com/Luthiraa/ascii-map)"
            ))
            .build()
            .into();
        Self {
            agent,
            geocoder: env::var("ASCII_MAP_GEOCODER")
                .unwrap_or_else(|_| "https://photon.komoot.io".into()),
            router: env::var("ASCII_MAP_ROUTER")
                .unwrap_or_else(|_| "https://routing.openstreetmap.de".into()),
            cache: HashMap::new(),
            last_search: None,
            last_route: None,
        }
    }

    fn get<T: serde::de::DeserializeOwned>(&self, url: &str, query: &[(&str, &str)]) -> Result<T> {
        let mut request = self.agent.get(url);
        for &(name, value) in query {
            request = request.query(name, value);
        }
        let mut response = request.call().context("Map service request failed")?;
        let mut data = Vec::new();
        const MAX_BYTES: usize = 8 * 1024 * 1024;
        response
            .body_mut()
            .as_reader()
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut data)?;
        ensure!(data.len() <= MAX_BYTES, "Map service response is too large");
        serde_json::from_slice(&data).context("Invalid map service response")
    }

    pub fn search(&mut self, query: &str) -> Result<Vec<Place>> {
        let query = query.trim();
        if let Some(coords) = coordinates(query) {
            return Ok(vec![Place {
                title: query.into(),
                address: query.into(),
                coords,
                zoom: 16.0,
            }]);
        }
        ensure!(!query.is_empty(), "Enter an address or place");
        let key = query.to_lowercase();
        if let Some(results) = self.cache.get(&key) {
            return Ok(results.clone());
        }
        let url = format!("{}/api/", self.geocoder.trim_end_matches('/'));
        self.last_search = Some(wait_for_service(self.last_search));
        let data: Photon = self.get(&url, &[("q", query), ("limit", "6"), ("lang", "en")])?;
        let mut results = Vec::new();
        for feature in data.features {
            let [lon, lat] = feature.geometry.coordinates;
            if !valid([lat, lon]) {
                continue;
            }
            let p = feature.properties;
            let street = match (p.housenumber, p.street.as_deref()) {
                (Some(number), Some(street)) => Some(format!("{number} {street}")),
                (_, Some(street)) => Some(street.to_owned()),
                _ => None,
            };
            let Some(title) = p.name.or_else(|| street.clone()).or_else(|| p.city.clone()) else {
                continue;
            };
            let mut fields = vec![title.clone()];
            for field in [street, p.city, p.state, p.country].into_iter().flatten() {
                if !fields.contains(&field) {
                    fields.push(field);
                }
            }
            let zoom = match p.kind.as_deref() {
                Some("country") => 6.0,
                Some("state" | "county") => 9.0,
                Some("city" | "district" | "locality") => 13.0,
                _ => 16.0,
            };
            results.push(Place {
                title,
                address: fields.join(", "),
                coords: [lat, lon],
                zoom,
            });
        }
        if self.cache.len() >= 128 {
            self.cache.clear();
        }
        self.cache.insert(key, results.clone());
        Ok(results)
    }

    pub fn route(&mut self, from: &Place, to: &Place, mode: Mode) -> Result<Route> {
        let [a, b] = from.coords;
        let [c, d] = to.coords;
        let url = format!(
            "{}/routed-{}/route/v1/driving/{b:.6},{a:.6};{d:.6},{c:.6}",
            self.router.trim_end_matches('/'),
            mode.profile()
        );
        self.last_route = Some(wait_for_service(self.last_route));
        let data: Osrm = self.get(
            &url,
            &[
                ("steps", "true"),
                ("geometries", "geojson"),
                ("overview", "simplified"),
                ("generate_hints", "false"),
            ],
        )?;
        let route = data
            .routes
            .into_iter()
            .next()
            .context(format!("No route found ({})", data.code))?;
        let points: Vec<_> = route
            .geometry
            .coordinates
            .into_iter()
            .map(|[lon, lat]| [lat, lon])
            .filter(|&p| valid(p))
            .collect();
        ensure!(
            !points.is_empty(),
            "The routing service did not return a map line"
        );
        let steps = route
            .legs
            .into_iter()
            .flat_map(|leg| leg.steps)
            .map(|step| step.instruction())
            .collect();
        Ok(Route {
            points,
            distance: route.distance,
            duration: route.duration,
            steps,
        })
    }
}

fn wait_for_service(last: Option<Instant>) -> Instant {
    if let Some(last) = last {
        thread::sleep(Duration::from_secs(1).saturating_sub(last.elapsed()));
    }
    Instant::now()
}

pub fn coordinates(query: &str) -> Option<[f64; 2]> {
    let (lat, lon) = query.split_once(',')?;
    let coords = [lat.trim().parse().ok()?, lon.trim().parse().ok()?];
    valid(coords).then_some(coords)
}

fn valid([lat, lon]: [f64; 2]) -> bool {
    (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)
}

pub fn distance(metres: f64) -> String {
    if metres < 1000.0 {
        format!("{metres:.0} m")
    } else {
        format!("{:.1} km", metres / 1000.0)
    }
}

pub fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    if minutes < 60 {
        format!("{} min", minutes.max(1))
    } else {
        format!("{} h {} min", minutes / 60, minutes % 60)
    }
}

#[derive(Deserialize)]
struct Photon {
    features: Vec<Feature>,
}
#[derive(Deserialize)]
struct Feature {
    geometry: Point,
    properties: Properties,
}
#[derive(Deserialize)]
struct Point {
    coordinates: [f64; 2],
}
#[derive(Deserialize)]
struct Properties {
    name: Option<String>,
    street: Option<String>,
    housenumber: Option<String>,
    city: Option<String>,
    state: Option<String>,
    country: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Osrm {
    code: String,
    #[serde(default)]
    routes: Vec<OsrmRoute>,
}
#[derive(Deserialize)]
struct OsrmRoute {
    geometry: Line,
    distance: f64,
    duration: f64,
    legs: Vec<Leg>,
}
#[derive(Deserialize)]
struct Line {
    coordinates: Vec<[f64; 2]>,
}
#[derive(Deserialize)]
struct Leg {
    steps: Vec<Step>,
}
#[derive(Deserialize)]
struct Step {
    name: String,
    distance: f64,
    maneuver: Maneuver,
}
#[derive(Deserialize)]
struct Maneuver {
    #[serde(rename = "type")]
    kind: String,
    modifier: Option<String>,
    exit: Option<u32>,
}

impl Step {
    fn instruction(self) -> String {
        let modifier = self.maneuver.modifier.as_deref().unwrap_or("straight");
        let action = match self.maneuver.kind.as_str() {
            "depart" => "Head out".to_owned(),
            "arrive" => return "Arrive at destination".to_owned(),
            "roundabout" | "rotary" => self.maneuver.exit.map_or_else(
                || "Enter the roundabout".to_owned(),
                |n| format!("Take exit {n} at the roundabout"),
            ),
            "exit roundabout" | "exit rotary" => "Exit the roundabout".to_owned(),
            "on ramp" | "off ramp" => format!("Take the {modifier} ramp"),
            "fork" => format!("Keep {modifier}"),
            "merge" => format!("Merge {modifier}"),
            _ if modifier == "uturn" => "Make a U-turn".to_owned(),
            _ if modifier == "straight" => "Continue straight".to_owned(),
            _ => format!("Turn {modifier}"),
        };
        if self.name.is_empty() {
            format!("{action}  ({})", distance(self.distance))
        } else {
            format!("{action} on {}  ({})", self.name, distance(self.distance))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_are_in_latitude_longitude_order_and_validated() {
        assert_eq!(coordinates("35.65, 139.75"), Some([35.65, 139.75]));
        assert_eq!(coordinates("91, 0"), None);
        assert_eq!(coordinates("0, NaN"), None);
        assert_eq!(coordinates("Toronto, Canada"), None);
    }

    #[test]
    fn roundabout_steps_include_the_exit_and_street() {
        let step: Step = serde_json::from_str(r#"{"name":"Rue des Fleurs","distance":120.0,"maneuver":{"type":"roundabout","exit":2}}"#).unwrap();
        assert_eq!(
            step.instruction(),
            "Take exit 2 at the roundabout on Rue des Fleurs  (120 m)"
        );
    }
}
