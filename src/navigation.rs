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

#[derive(Clone, Copy)]
pub enum LineStyle {
    Title,
    InputRow,
    Focus,
    Selected,
    Text,
    Muted,
    Status,
    Hint,
}

pub struct PanelLine {
    pub row: u16,
    pub text: String,
    pub style: LineStyle,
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
            Field::From => {
                self.origin = None;
                self.route = None;
            }
            Field::To => {
                self.destination = None;
                self.route = None;
            }
            Field::Search => {}
        }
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
        let pending = match &request {
            Request::Search(..) => "Searching...",
            Request::Route(..) => "Finding route...",
        };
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
            pending.into()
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
                    self.route = None;
                    self.editing = true;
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

    pub fn lines(&self, columns: u16, rows: u16) -> Vec<PanelLine> {
        use LineStyle::*;

        let width = usize::from(columns.saturating_sub(3));
        let limit = usize::from(rows.saturating_sub(1));
        let mut lines = Vec::new();
        if !self.open() || limit == 0 || width == 0 {
            return lines;
        }
        let mut push = |row: usize, text: String, style| {
            if row < limit {
                lines.push(PanelLine {
                    row: row as u16,
                    text: ellipsis(&text, width),
                    style,
                });
            }
        };
        let field = |label: &str, input: &Input, placeholder: &str, focused| {
            let value = if focused {
                input.prompt(width.saturating_sub(label.len() + 1))
            } else if input.text.is_empty() {
                placeholder.to_owned()
            } else {
                safe_text(&input.text)
            };
            (
                format!("{label} {value}"),
                if focused { Focus } else { InputRow },
            )
        };

        let mut row = if self.panel == Panel::Search {
            push(0, "Search".into(), Title);
            let (text, style) = field(">", &self.search, "", true);
            push(1, text, style);
            2
        } else {
            push(0, format!("Directions / {}", self.mode.title()), Title);
            let (text, style) = field(
                "From",
                &self.from,
                "Map center",
                self.editing && self.field == Field::From,
            );
            push(1, text, style);
            let (text, style) = field(
                "To  ",
                &self.to,
                "Address or place",
                self.editing && self.field == Field::To,
            );
            push(2, text, style);
            3
        };

        if !self.message.is_empty() {
            // Keep the first status line next to the fields in short terminals.
            row += usize::from(limit > row + 2);
            for line in wrap(&safe_text(&self.message), width).into_iter().take(2) {
                push(row, line, Status);
                row += 1;
            }
        } else if !self.results.is_empty() {
            row += usize::from(limit > row + 3);
            let available = limit.saturating_sub(row);
            let result_rows = if available >= 4 { 2 } else { 1 };
            let count = available / result_rows;
            let start = (self.selected + 1)
                .saturating_sub(count)
                .min(self.results.len().saturating_sub(count));
            for (i, place) in self.results.iter().enumerate().skip(start).take(count) {
                let (marker, style) = if i == self.selected {
                    (">", Selected)
                } else {
                    (" ", Text)
                };
                let title = if result_rows == 2 {
                    &place.title
                } else {
                    &place.address
                };
                push(row, format!("{marker} {}", safe_text(title)), style);
                row += 1;
                if result_rows == 2 {
                    let context = place
                        .address
                        .strip_prefix(&place.title)
                        .and_then(|rest| rest.strip_prefix(", "))
                        .unwrap_or(&place.address);
                    if context != place.title {
                        push(row, format!("  {}", safe_text(context)), Muted);
                    }
                    row += 1;
                }
            }
        } else if let Some(route) = &self.route {
            row += usize::from(limit > row + 3);
            push(
                row,
                format!(
                    "{}  /  {}",
                    duration(route.duration),
                    distance(route.distance)
                ),
                Title,
            );
            row += 1;
            for (i, step) in route.steps.iter().enumerate().skip(self.step) {
                let focused = i == self.step;
                let marker = if focused { ">" } else { " " };
                let prefix = format!("{marker} {}. ", i + 1);
                let indent = " ".repeat(prefix.len());
                let text = safe_text(step);
                for (j, line) in wrap(&text, width.saturating_sub(prefix.len()))
                    .into_iter()
                    .enumerate()
                {
                    let start = if j == 0 { &prefix } else { &indent };
                    push(
                        row,
                        format!("{start}{line}"),
                        if focused { Selected } else { Text },
                    );
                    row += 1;
                    if row >= limit {
                        break;
                    }
                }
                if row >= limit {
                    break;
                }
            }
        } else if self.panel == Panel::Search && limit > row + 1 {
            push(row + 1, "Address, place, or coordinates".into(), Muted);
        }

        let hints: [&str; 3] = if !self.results.is_empty() {
            [
                "Up/Down select  Enter choose  Esc",
                "Enter choose  Esc",
                "Enter",
            ]
        } else if self.panel == Panel::Search {
            ["Enter search  Esc close", "Enter search  Esc", "Enter"]
        } else if self.editing {
            [
                "Tab fields  Enter search  F2 mode  Esc",
                "Tab  Enter  F2  Esc",
                "Tab / F2",
            ]
        } else {
            [
                "Up/Down steps  F fit  Tab edit  Esc",
                "Steps  F fit  Tab  Esc",
                "F fit",
            ]
        };
        let hint = hints
            .into_iter()
            .find(|text| text.len() <= width)
            .unwrap_or(hints[2]);
        lines.push(PanelLine {
            row: rows - 1,
            text: clip(hint, width),
            style: Hint,
        });
        lines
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

fn ellipsis(text: &str, width: usize) -> String {
    if width > 0 && text.chars().count() > width {
        let mut clipped = clip(text, width - 1);
        clipped.push('…');
        clipped
    } else {
        clip(text, width)
    }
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
