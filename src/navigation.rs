use std::{sync::mpsc, thread};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

use crate::directions::{Mode, Place, Route, Services, distance, duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Search,
    From,
    To,
}

#[derive(Default)]
struct Input {
    text: String,
    cursor: usize,
}

impl Input {
    fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    fn insert(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            if self.text.len() + c.len_utf8() > 512 {
                break;
            }
            self.text.insert(self.cursor, c);
            self.cursor += c.len_utf8();
        }
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        let previous = self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8());
        match key.code {
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.set(String::new())
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert(&c.to_string())
            }
            KeyCode::Backspace => {
                self.text.drain(previous..self.cursor);
                self.cursor = previous;
            }
            KeyCode::Delete => {
                self.text.drain(self.cursor..next);
            }
            KeyCode::Left => self.cursor = previous,
            KeyCode::Right => self.cursor = next,
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            _ => return false,
        }
        true
    }

    fn prompt(&self, columns: usize) -> String {
        let mut left = safe_text(&self.text[..self.cursor]);
        let right = safe_text(&self.text[self.cursor..]);
        let count = left.chars().count();
        if count >= columns {
            left = left
                .chars()
                .skip(count - columns.saturating_sub(1))
                .collect();
        }
        clip(&format!("{left}|{right}"), columns)
    }
}

enum Request {
    Search(Field, String),
    Route(Place, Place, Mode),
}
enum Response {
    Search(Field, Result<Vec<Place>>),
    Route(Result<Route>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Closed,
    Search,
    Directions,
}

pub enum Update {
    Nothing,
    Redraw,
    Go(Place),
    Fit,
}

pub struct Navigation {
    panel: Panel,
    field: Field,
    search: Input,
    from: Input,
    to: Input,
    origin: Option<Place>,
    center: [f64; 2],
    destination: Option<Place>,
    pub route: Option<Route>,
    pub pin: Option<[f64; 2]>,
    mode: Mode,
    results: Vec<Place>,
    selected: usize,
    step: usize,
    editing: bool,
    busy: bool,
    message: String,
    offline: bool,
    worker: Option<(mpsc::Sender<Request>, mpsc::Receiver<Response>)>,
}

impl Navigation {
    pub fn new(offline: bool) -> Self {
        Self {
            panel: Panel::Closed,
            field: Field::Search,
            search: Input::default(),
            from: Input::default(),
            to: Input::default(),
            origin: None,
            center: [0.0; 2],
            destination: None,
            route: None,
            pin: None,
            mode: Mode::Drive,
            results: Vec::new(),
            selected: 0,
            step: 0,
            editing: false,
            busy: false,
            message: String::new(),
            offline,
            worker: None,
        }
    }

    pub fn open(&self) -> bool {
        self.panel != Panel::Closed
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    pub fn has_route(&self) -> bool {
        self.route.is_some()
    }

    pub fn search(&mut self) {
        self.panel = Panel::Search;
        self.field = Field::Search;
        self.editing = true;
        self.results.clear();
        self.message.clear();
    }

    pub fn directions(&mut self, center: [f64; 2]) {
        self.panel = Panel::Directions;
        self.center = center;
        if self.from.text.is_empty() {
            self.use_center();
        }
        self.field = Field::To;
        self.editing = true;
        self.results.clear();
        self.message.clear();
    }

    fn use_center(&mut self) {
        self.origin = Some(Place {
            title: "Map center".into(),
            address: "Map center".into(),
            coords: self.center,
            zoom: 16.0,
        });
    }

    pub fn typing(&self) -> bool {
        self.editing
    }

    fn edited(&mut self) {
        match self.field {
            Field::From => self.origin = None,
            Field::To => self.destination = None,
            Field::Search => {}
        }
        self.route = None;
        self.results.clear();
        self.message.clear();
    }

    fn edit_key(&mut self, key: KeyEvent) -> bool {
        let input = self.input();
        let previous = input.text.len();
        let handled = input.key(key);
        if previous != input.text.len() {
            self.edited();
        }
        handled
    }

    fn input(&mut self) -> &mut Input {
        match self.field {
            Field::Search => &mut self.search,
            Field::From => &mut self.from,
            Field::To => &mut self.to,
        }
    }

    pub fn paste(&mut self, text: &str) -> bool {
        if !self.open() || !self.editing || self.busy {
            return false;
        }
        let input = self.input();
        let previous = input.text.len();
        input.insert(&text.replace(['\r', '\n', '\t'], " "));
        if previous != input.text.len() {
            self.edited();
        }
        true
    }

    fn send(&mut self, request: Request) {
        if self.offline {
            self.message = "Address search and directions need a connection.".into();
            return;
        }
        if self.worker.is_none() {
            let (send, jobs) = mpsc::channel();
            let (reply, receive) = mpsc::channel();
            let spawned = thread::Builder::new()
                .name("map-navigation".into())
                .spawn(move || {
                    let mut services = Services::new();
                    while let Ok(job) = jobs.recv() {
                        let answer = match job {
                            Request::Search(field, query) => {
                                Response::Search(field, services.search(&query))
                            }
                            Request::Route(from, to, mode) => {
                                Response::Route(services.route(&from, &to, mode))
                            }
                        };
                        if reply.send(answer).is_err() {
                            break;
                        }
                    }
                });
            if let Err(error) = spawned {
                self.message = format!("Cannot start search: {error}");
                return;
            }
            self.worker = Some((send, receive));
        }
        self.busy = self
            .worker
            .as_ref()
            .is_some_and(|w| w.0.send(request).is_ok());
        self.message = if self.busy {
            "Working...".into()
        } else {
            "Map service unavailable.".into()
        };
    }

    pub fn poll(&mut self) -> Update {
        let Some(worker) = &self.worker else {
            return Update::Nothing;
        };
        let answer = match worker.1.try_recv() {
            Ok(answer) => answer,
            Err(mpsc::TryRecvError::Empty) => return Update::Nothing,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.worker = None;
                self.busy = false;
                self.message = "Map service unavailable.".into();
                return Update::Redraw;
            }
        };
        self.busy = false;
        self.message.clear();
        if !self.open() {
            return Update::Nothing;
        }
        match answer {
            Response::Search(field, result) if field == self.field => match result {
                Ok(results) if results.is_empty() => {
                    self.message = "No matches. Try a city or postal code.".into()
                }
                Ok(results) => {
                    self.results = results;
                    self.selected = 0;
                }
                Err(error) => self.message = error.to_string(),
            },
            Response::Route(result) if self.panel == Panel::Directions => match result {
                Ok(route) => {
                    self.route = Some(route);
                    self.step = 0;
                    self.editing = false;
                    return Update::Fit;
                }
                Err(error) => self.message = error.to_string(),
            },
            _ => {}
        }
        Update::Redraw
    }

    fn calculate(&mut self) {
        match (&self.origin, &self.destination) {
            (Some(from), Some(to)) => {
                self.send(Request::Route(from.clone(), to.clone(), self.mode))
            }
            _ => self.message = "Choose both addresses first.".into(),
        }
    }

    fn select(&mut self) -> Update {
        let place = self.results.swap_remove(self.selected);
        self.results.clear();
        match self.field {
            Field::Search => {
                self.pin = Some(place.coords);
                self.panel = Panel::Closed;
                self.route = None;
                return Update::Go(place);
            }
            Field::From => {
                self.from.set(place.title.clone());
                self.origin = Some(place);
                self.field = Field::To;
            }
            Field::To => {
                self.to.set(place.title.clone());
                self.destination = Some(place);
                if self.origin.is_none() {
                    self.field = Field::From;
                }
            }
        }
        if self.origin.is_some() && self.destination.is_some() {
            self.calculate();
        }
        Update::Redraw
    }

    pub fn key(&mut self, key: KeyEvent) -> Update {
        if key.code == KeyCode::Esc {
            self.results.clear();
            self.panel = Panel::Closed;
            self.route = None;
            return Update::Redraw;
        }
        if self.busy {
            return Update::Nothing;
        }
        if self.panel == Panel::Directions {
            match key.code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.field = if self.field == Field::From {
                        Field::To
                    } else {
                        Field::From
                    };
                    self.editing = true;
                    self.results.clear();
                    return Update::Redraw;
                }
                KeyCode::F(2) => {
                    self.mode = self.mode.next();
                    if self.origin.is_some() && self.destination.is_some() {
                        self.calculate();
                    }
                    return Update::Redraw;
                }
                _ => {}
            }
        }
        if !self.results.is_empty() {
            match key.code {
                KeyCode::Enter => return self.select(),
                KeyCode::Up => self.selected = self.selected.saturating_sub(1),
                KeyCode::Down => self.selected = (self.selected + 1).min(self.results.len() - 1),
                _ if self.edit_key(key) => {}
                _ => return Update::Nothing,
            }
            return Update::Redraw;
        }
        if !self.editing {
            if let Some(route) = &self.route {
                match key.code {
                    KeyCode::Down => {
                        self.step = (self.step + 1).min(route.steps.len().saturating_sub(1))
                    }
                    KeyCode::Up => self.step = self.step.saturating_sub(1),
                    KeyCode::Char('f') => return Update::Fit,
                    _ => return Update::Nothing,
                }
                return Update::Redraw;
            }
        } else if key.code == KeyCode::Enter {
            let query = self.input().text.trim().to_owned();
            if self.field == Field::From && query.is_empty() {
                self.use_center();
            }
            let current = match self.field {
                Field::From => self.origin.as_ref(),
                Field::To => self.destination.as_ref(),
                Field::Search => None,
            };
            if let Some(coords) = crate::directions::coordinates(&query) {
                self.results = vec![Place {
                    title: query.clone(),
                    address: query,
                    coords,
                    zoom: 16.0,
                }];
                self.selected = 0;
                return self.select();
            }
            if current.is_some_and(|place| {
                query == place.title || query.is_empty() && self.field == Field::From
            }) {
                if self.field == Field::From && self.destination.is_none() {
                    self.field = Field::To;
                } else {
                    self.calculate();
                }
            } else if query.is_empty() {
                self.message = "Enter an address or place.".into();
            } else {
                self.send(Request::Search(self.field, query));
            }
            return Update::Redraw;
        } else if self.edit_key(key) {
            self.message.clear();
            return Update::Redraw;
        }
        Update::Nothing
    }

    pub fn lines(&self, columns: u16, rows: u16) -> Vec<String> {
        let w = usize::from(columns).saturating_sub(2);
        let h = usize::from(rows);
        let mut lines = Vec::new();
        let prompt = |title: &str, input: &Input, placeholder: &str, active| {
            let value = if active {
                input.prompt(w.saturating_sub(title.len() + 1))
            } else if input.text.is_empty() {
                placeholder.to_owned()
            } else {
                safe_text(&input.text)
            };
            format!("{title} {value}")
        };
        match self.panel {
            Panel::Search => {
                lines.push("Find an address or place".into());
                lines.push(prompt(">", &self.search, "", true));
            }
            Panel::Directions => {
                lines.push(format!("Directions / {}", self.mode.title()));
                lines.push(prompt(
                    "From",
                    &self.from,
                    "Map center",
                    self.editing && self.field == Field::From,
                ));
                lines.push(prompt(
                    "To  ",
                    &self.to,
                    "Address or place",
                    self.editing && self.field == Field::To,
                ));
            }
            Panel::Closed => return lines,
        }
        if !self.message.is_empty() {
            lines.push(safe_text(&self.message));
        }
        if !self.results.is_empty() {
            let available = h.saturating_sub(lines.len() + 1);
            let name_rows = if available >= 4 { 2 } else { 1 };
            let count = (available / name_rows).max(1);
            let start = self.selected.saturating_sub(count - 1);
            for (i, place) in self.results.iter().enumerate().skip(start).take(count) {
                let primary = if name_rows == 2 {
                    &place.title
                } else {
                    &place.address
                };
                lines.push(format!(
                    "{} {}",
                    if i == self.selected { ">" } else { " " },
                    safe_text(primary)
                ));
                if name_rows == 2 && place.address != place.title {
                    let context = place
                        .address
                        .strip_prefix(&place.title)
                        .and_then(|rest| rest.strip_prefix(", "))
                        .unwrap_or(&place.address);
                    lines.push(format!("  {}", safe_text(context)));
                }
            }
        } else if let Some(route) = &self.route {
            lines.push(format!(
                "{}  /  {}",
                distance(route.distance),
                duration(route.duration)
            ));
            let content_rows = h.saturating_sub(lines.len() + 2);
            for (i, step) in route.steps.iter().enumerate().skip(self.step) {
                let numbered = format!("{}. {}", i + 1, safe_text(step));
                for line in wrap(&numbered, w) {
                    if lines.len() >= h.saturating_sub(2) {
                        break;
                    }
                    lines.push(line);
                }
                if i - self.step >= content_rows || lines.len() >= h.saturating_sub(2) {
                    break;
                }
            }
        }
        lines.truncate(h.saturating_sub(1));
        if self.has_route() && h > lines.len() + 1 {
            lines.push("OSRM / FOSSGIS".into());
        }
        if h != 0 {
            lines.push(
                if !self.results.is_empty() {
                    "Arrows select  Enter choose  Esc close"
                } else if self.panel == Panel::Search {
                    "Enter search  Esc close"
                } else if self.editing {
                    "Tab field  Enter search  F2 mode  Esc"
                } else {
                    "Arrows steps  F fit  Tab edit  Esc"
                }
                .into(),
            );
        }
        lines.into_iter().map(|line| clip(&line, w)).collect()
    }
}

pub fn safe_text(text: &str) -> String {
    let mut safe = String::with_capacity(text.len());
    for c in text.chars().filter(|c| !c.is_control()) {
        if c.width() == Some(1) {
            safe.push(c);
        } else {
            safe.extend(
                deunicode::deunicode_char(c)
                    .unwrap_or("?")
                    .chars()
                    .filter(|c| !c.is_control()),
            );
        }
    }
    safe
}

fn clip(text: &str, width: usize) -> String {
    text.chars().take(width).collect()
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.chars().count() + word.chars().count() + 1 > width {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}
