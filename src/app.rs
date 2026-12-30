//! Application state: turns keys and engine events into queue and playback changes.
use crate::{
    art::{Art, Palette},
    audio::{Audio, Event, Request},
    plex::{Collection, Config, Plex, Track},
    queue::{Entry, Queue, Repeat},
    stream::{Cache, Wanted},
    theme::Theme,
};
use anyhow::Result;
use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind},
    layout::{Position, Rect},
    widgets::ListState,
};
use std::{
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Playlists,
    Search,
    Queue,
    Albums,
    Now,
}

impl View {
    pub const ALL: [(View, &str); 5] = [
        (View::Playlists, "Playlists"),
        (View::Search, "Search"),
        (View::Queue, "Queue"),
        (View::Albums, "Albums"),
        (View::Now, "Playing"),
    ];
    fn step(self, by: usize) -> View {
        let at = View::ALL.iter().position(|v| v.0 == self).unwrap_or(0);
        View::ALL[(at + by) % 5].0
    }
}

/// A list of playlists or albums, and the one that is open.
#[derive(Default)]
pub struct Shelf {
    pub items: Option<Vec<Collection>>,
    pub at: ListState,
    pub open: Option<(Collection, Vec<Track>)>,
    pub open_at: ListState,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Play {
    Stopped,
    Playing,
    Paused,
}

pub enum Msg {
    /// A suggestion for the console font.
    Font(String),
    Playlists(Result<Vec<Collection>>),
    Albums(Result<Vec<Collection>>),
    /// Songs of a playlist or album, and whether to shuffle-play or queue them right away.
    Tracks(Collection, Then, Result<Vec<Track>>),
    Found(u64, Result<Vec<Track>>),
    Cover(String, Result<(image::DynamicImage, Palette)>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Then {
    Open,
    Play,
    Shuffle,
    Append,
}

/// A search result.
pub enum Found {
    Album(Collection),
    Song(Track),
}

/// Whether every word appears somewhere in the text.
fn has_words(text: &str, words: &[String]) -> bool {
    let text = text.to_lowercase();
    words.iter().all(|w| text.contains(w))
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split_whitespace().map(String::from).collect()
}

/// Albums with a matching title come first, then songs, then other albums by a matching artist.
fn combine(query: &str, albums: &[Collection], songs: Vec<Track>) -> Vec<Found> {
    let words = words(query);
    if words.is_empty() {
        return vec![];
    }
    let (mut by_title, rest): (Vec<_>, Vec<_>) = albums.iter().partition(|a| has_words(&a.title, &words));
    // The closest titles first: the same, then beginning alike, then containing the phrase.
    let phrase = words.join(" ");
    by_title.sort_by_key(|a| {
        let title = a.title.to_lowercase();
        (title != phrase, !title.starts_with(&phrase), !title.contains(&phrase))
    });
    let by_artist = rest.into_iter().filter(|a| has_words(&format!("{} {}", a.artist, a.title), &words));
    let album = |a: &Collection| Found::Album(a.clone());
    by_title.into_iter().map(album).chain(songs.into_iter().map(Found::Song)).chain(by_artist.map(album)).collect()
}

pub struct App {
    pub theme: Theme,
    pub plex: Arc<Plex>,
    pub cfg: Config,
    pub audio: Audio,
    pub cache: Arc<Cache>,
    pub queue: Queue,
    pub state: Play,
    pub view: View,
    pub playlists: Shelf,
    pub albums: Shelf,
    /// The whole library; `albums` shows the part that matches `filter`.
    all_albums: Vec<Collection>,
    pub filter: String,
    pub input: String,
    pub typing: bool,
    pub found: Vec<Found>,
    /// The open album was reached from the search results, so that is where Esc leads.
    from_search: bool,
    pub found_at: ListState,
    pub searching: bool,
    search_no: u64,
    search_due: Option<Instant>,
    pub queue_at: ListState,
    pub help: bool,
    pub art: Option<Art>,
    /// The cover being shown or fetched.
    art_for: Option<String>,
    pub picker: Option<ratatui_image::picker::Picker>,
    pub volume: u8,
    pub status: Option<(String, bool, Instant)>,
    pub font_advice: Option<String>,
    pub loading: bool,
    pub quit: bool,
    /// Where the cover was last drawn.
    pub cover_at: Rect,
    /// Clickable areas on screen, each standing for a key.
    pub buttons: Vec<(Rect, KeyCode)>,
    /// List height, for paging.
    pub page: usize,
    failures: u32,
    seek_to: Option<(u64, Instant)>,
    /// A new song was asked for but is not audible yet.
    starting: bool,
    tx: Sender<Msg>,
    reports: Sender<(String, &'static str, u64, u64)>,
    reported: Option<(String, Play, Instant)>,
}

pub fn mmss(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl App {
    pub fn new(theme: Theme, plex: Plex, cfg: Config, audio: Audio, cache: Arc<Cache>, tx: Sender<Msg>) -> App {
        let plex = Arc::new(plex);
        let (reports, rx) = mpsc::channel::<(String, &'static str, u64, u64)>();
        let p = plex.clone();
        thread::spawn(move || {
            // Reporting is best effort: a failure must never disturb the music.
            while let Ok((k, s, t, d)) = rx.recv() {
                let _ = p.report(&k, s, t, d);
            }
        });
        let volume = cfg.volume.unwrap_or(80).min(100);
        audio.set_volume(volume);
        let app = App {
            theme,
            plex,
            cfg,
            audio,
            cache,
            queue: Queue::default(),
            state: Play::Stopped,
            view: View::Playlists,
            playlists: Shelf { at: ListState::default().with_selected(Some(0)), ..Default::default() },
            albums: Shelf::default(),
            all_albums: vec![],
            filter: String::new(),
            input: String::new(),
            typing: false,
            found: vec![],
            from_search: false,
            found_at: ListState::default(),
            searching: false,
            search_no: 0,
            search_due: None,
            queue_at: ListState::default(),
            help: false,
            art: None,
            art_for: None,
            picker: None,
            volume,
            status: None,
            font_advice: None,
            loading: false,
            quit: false,
            cover_at: Rect::default(),
            buttons: vec![],
            page: 10,
            failures: 0,
            seek_to: None,
            starting: false,
            tx,
            reports,
            reported: None,
        };
        app.load_shelves();
        app
    }

    fn use_colours(&mut self) {
        let p = self.art.as_ref().map(|a| a.palette.clone()).unwrap_or_default();
        self.theme.set_accent(p.accent());
        if self.theme.own_palette {
            print!("{}", p.console_sequence());
        }
    }

    fn update_cover(&mut self) {
        let Some(e) = self.queue.current() else { return };
        if e.track.thumb == self.art_for {
            return;
        }
        self.art_for = e.track.thumb.clone();
        let Some(thumb) = self.art_for.clone() else {
            self.art = None;
            return self.use_colours();
        };
        let (p, tx) = (self.plex.clone(), self.tx.clone());
        thread::spawn(move || {
            let r = p.cover(&thumb).map(|img| {
                let colours = Palette::from_cover(&img);
                (img, colours)
            });
            tx.send(Msg::Cover(thumb, r))
        });
    }

    /// Changes whenever the screen must be repainted in full: images leave traces behind that
    /// ordinary updates do not know about, and a new palette only affects fresh text.
    pub fn scene(&self) -> (Rect, bool, Option<String>) {
        (self.cover_at, self.help, self.art.as_ref().map(|a| a.thumb.clone()))
    }

    fn load_shelves(&self) {
        let (p, tx) = (self.plex.clone(), self.tx.clone());
        thread::spawn(move || tx.send(Msg::Playlists(p.playlists())));
        let (p, tx) = (self.plex.clone(), self.tx.clone());
        thread::spawn(move || tx.send(Msg::Albums(p.albums())));
    }

    fn apply_filter(&mut self) {
        let words = words(&self.filter);
        let hit = |c: &&Collection| has_words(&format!("{} {}", c.title, c.artist), &words);
        let items: Vec<_> = self.all_albums.iter().filter(hit).cloned().collect();
        self.albums.at = ListState::default().with_selected((!items.is_empty()).then_some(0));
        self.albums.items = Some(items);
        self.albums.open = None;
    }

    /// The playlists or albums on screen, if that is what is on screen.
    pub fn shelf(&mut self) -> Option<&mut Shelf> {
        match self.view {
            View::Playlists => Some(&mut self.playlists),
            View::Albums => Some(&mut self.albums),
            _ => None,
        }
    }

    fn load_tracks(&mut self, pl: Collection, then: Then) {
        self.loading = true;
        let (p, tx) = (self.plex.clone(), self.tx.clone());
        thread::spawn(move || {
            let r = p.tracks(&pl);
            tx.send(Msg::Tracks(pl, then, r))
        });
    }

    fn search(&mut self) {
        self.search_due = None;
        self.search_no += 1;
        let q = self.input.trim().to_string();
        if q.is_empty() {
            self.found.clear();
            self.searching = false;
            return;
        }
        self.searching = true;
        let (p, tx, n) = (self.plex.clone(), self.tx.clone(), self.search_no);
        thread::spawn(move || tx.send(Msg::Found(n, p.search(&q))));
    }

    fn say(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), false, Instant::now()));
    }
    fn complain(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), true, Instant::now()));
    }

    pub fn message(&mut self, m: Msg) {
        match m {
            Msg::Playlists(Ok(p)) => self.playlists.items = Some(p),
            Msg::Font(s) => {
                // Dated a little ahead, so it stays long enough to be written down.
                self.status = Some((s.clone(), false, Instant::now() + Duration::from_secs(12)));
                self.font_advice = Some(s);
            }
            Msg::Albums(Ok(a)) => {
                self.all_albums = a;
                self.apply_filter();
                if !self.input.trim().is_empty() {
                    self.search();
                }
            }
            Msg::Albums(Err(e)) => {
                self.albums.items.get_or_insert_default();
                self.complain(format!("Could not load albums: {e}"));
            }
            Msg::Playlists(Err(e)) => {
                self.playlists.items.get_or_insert_default();
                self.complain(format!("Could not load playlists: {e}"));
            }
            Msg::Tracks(p, then, r) => {
                self.loading = false;
                match r {
                    Err(e) => self.complain(format!("Could not load \"{}\": {e}", p.title)),
                    Ok(t) if t.is_empty() => self.say(format!("\"{}\" has no songs", p.title)),
                    Ok(t) => match then {
                        Then::Open => {
                            if p.is_album && self.from_search {
                                self.view = View::Albums;
                            }
                            let s = if p.is_album { &mut self.albums } else { &mut self.playlists };
                            s.open = Some((p, t));
                            s.open_at = ListState::default().with_selected(Some(0));
                        }
                        Then::Append => self.append(t),
                        Then::Play => self.play_in_order(t),
                        Then::Shuffle => self.play_all(t, None, true),
                    },
                }
            }
            Msg::Found(n, r) if n == self.search_no => {
                self.searching = false;
                match r {
                    Ok(t) => {
                        self.found = combine(&self.input, &self.all_albums, t);
                        self.found_at = ListState::default().with_selected((!self.found.is_empty()).then_some(0));
                    }
                    Err(e) => self.complain(format!("Search failed: {e}")),
                }
            }
            Msg::Found(..) => {}
            Msg::Cover(thumb, r) if Some(&thumb) == self.art_for.as_ref() => {
                // A missing cover is normal and not worth a complaint.
                self.art = r.ok().map(|(img, p)| Art::new(thumb, img, p));
                self.use_colours();
            }
            Msg::Cover(..) => {}
        }
    }

    pub fn engine(&mut self, e: Event) {
        match e {
            Event::Started(id) => {
                self.failures = 0;
                if let Some(i) = self.queue.index_of(id) {
                    let moved = self.queue.current != Some(i);
                    self.queue.current = Some(i);
                    self.starting = false;
                    if moved && self.view != View::Queue {
                        self.queue_at.select(Some(i));
                    }
                    self.reported = None;
                    self.sync();
                } else if let Some(i) = self.queue.next_index(true) {
                    // The song was removed at the very moment it began.
                    self.play_at(i);
                }
            }
            Event::Failed(id, why) => {
                self.failures += 1;
                let Some(i) = self.queue.index_of(id) else { return };
                self.queue.entries[i].failed = true;
                let title = self.queue.entries[i].track.title.clone();
                self.complain(format!("Could not play \"{title}\": {why}"));
                if self.queue.current != Some(i) {
                    self.sync();
                } else if let Some(n) = self.queue.next_index(true).filter(|_| self.failures < 5) {
                    self.play_at(n);
                } else {
                    self.stop();
                }
            }
            Event::Finished => match self.queue.next_index(true) {
                Some(n) => self.play_at(n),
                None => self.stop(),
            },
            Event::Notice(s) => self.complain(s),
        }
    }

    // ---- Playback ----

    fn wanted(&self, e: &Entry) -> Wanted {
        Wanted { key: e.track.key.clone(), streams: self.plex.streams(&e.track) }
    }
    fn request(&self, i: usize) -> Request {
        let e = &self.queue.entries[i];
        Request { id: e.id, song: self.wanted(e) }
    }

    /// Tell the engine and the downloader what comes next. Call after any queue change.
    fn sync(&mut self) {
        if self.state == Play::Stopped {
            return;
        }
        self.audio.set_next(self.queue.next_index(true).map(|i| self.request(i)));
        let Some(c) = self.queue.current else { return };
        let q = &self.queue.entries;
        let keep = q[c.saturating_sub(1)..=c].iter().map(|e| e.track.key.clone()).collect();
        let wrap = if self.queue.repeat == Repeat::All { 0..c } else { 0..0 };
        let ahead = (c + 1..q.len())
            .chain(wrap)
            .filter(|&i| !q[i].failed)
            .take(self.cfg.ahead_songs.unwrap_or(10))
            .map(|i| self.wanted(&q[i]))
            .collect();
        self.cache.plan(keep, ahead);
    }

    fn play_at(&mut self, i: usize) {
        if i >= self.queue.entries.len() {
            return;
        }
        self.queue.current = Some(i);
        self.queue.entries[i].failed = false;
        self.queue_at.select(Some(i));
        self.state = Play::Playing;
        self.seek_to = None;
        self.starting = true;
        self.audio.pause(false);
        self.audio.play(self.request(i));
        self.sync();
    }

    fn play_all(&mut self, t: Vec<Track>, start: Option<usize>, shuffle: bool) {
        self.queue.shuffle |= shuffle;
        self.failures = 0;
        self.queue.replace(t, start);
        if let Some(c) = self.queue.current {
            self.play_at(c);
            let how = if self.queue.shuffle { "shuffled" } else { "in order" };
            self.say(format!("Playing {} songs, {how}", self.queue.entries.len()));
        }
    }

    /// Play everything from the top. Asking for this turns shuffle off.
    fn play_in_order(&mut self, t: Vec<Track>) {
        self.queue.shuffle = false;
        self.play_all(t, None, false);
    }

    fn play_album_of(&mut self, t: &Track) {
        if t.album_key.is_empty() {
            return self.say("This song has no album");
        }
        let album = Collection {
            key: t.album_key.clone(),
            title: t.album.clone(),
            is_album: true,
            ..Default::default()
        };
        self.load_tracks(album, Then::Play);
    }

    fn append(&mut self, t: Vec<Track>) {
        self.say(match &t[..] {
            [one] => format!("Added \"{}\" to the queue", one.title),
            many => format!("Added {} songs to the queue", many.len()),
        });
        self.queue.append(t);
        self.sync();
    }

    fn stop(&mut self) {
        self.audio.stop();
        self.state = Play::Stopped;
        self.seek_to = None;
        self.report();
    }

    fn toggle_pause(&mut self) {
        match self.state {
            Play::Playing => self.state = Play::Paused,
            Play::Paused => self.state = Play::Playing,
            Play::Stopped => {
                if !self.queue.entries.is_empty() {
                    self.play_at(self.queue.current.unwrap_or(0));
                }
                return;
            }
        }
        self.audio.pause(self.state == Play::Paused);
    }

    pub fn position(&self) -> u64 {
        match self.seek_to {
            Some((ms, _)) => ms,
            None if self.starting => 0,
            None => self.audio.position_ms(),
        }
    }

    fn seek(&mut self, delta: i64) {
        let Some(e) = self.queue.current().filter(|_| self.state != Play::Stopped) else { return };
        let end = e.track.duration_ms.saturating_sub(1000);
        let to = self.position().saturating_add_signed(delta).min(end);
        // Collect repeated presses into one jump.
        self.seek_to = Some((to, Instant::now() + Duration::from_millis(200)));
    }

    fn previous(&mut self) {
        match self.queue.prev_index() {
            Some(i) if self.position() < 3000 => self.play_at(i),
            _ if self.state != Play::Stopped => self.seek(i64::MIN + 1),
            _ => {}
        }
    }

    fn report(&mut self) {
        let Some(t) = self.queue.current().map(|e| e.track.clone()) else { return };
        let name = match self.state {
            Play::Playing => "playing",
            Play::Paused => "paused",
            Play::Stopped => "stopped",
        };
        let _ = self.reports.send((t.key.clone(), name, self.position(), t.duration_ms));
        self.reported = Some((t.key, self.state, Instant::now()));
    }

    /// Runs many times a second.
    pub fn tick(&mut self) {
        let now = Instant::now();
        self.update_cover();
        if self.search_due.is_some_and(|d| now >= d) {
            self.search();
        }
        if let Some((ms, _)) = self.seek_to.filter(|s| now >= s.1) {
            self.audio.seek(ms as f64 / 1000.0);
            self.seek_to = None;
        }
        if self.status.as_ref().is_some_and(|s| s.2.elapsed() > Duration::from_secs(6)) {
            self.status = None;
        }
        if self.state != Play::Stopped {
            let key = self.queue.current().map(|e| &e.track.key);
            let fresh = self.reported.as_ref().is_some_and(|(k, s, at)| {
                Some(k) == key && *s == self.state && at.elapsed() < Duration::from_secs(10)
            });
            if !fresh {
                self.report();
            }
        }
    }

    pub fn shutdown(&mut self) {
        if self.state != Play::Stopped {
            self.stop();
            thread::sleep(Duration::from_millis(150));
        }
        self.cfg.volume = Some(self.volume);
        let _ = self.cfg.save();
    }

    // ---- Keys ----

    fn list(&mut self) -> (&mut ListState, usize) {
        match self.view {
            View::Search => (&mut self.found_at, self.found.len()),
            View::Queue => (&mut self.queue_at, self.queue.entries.len()),
            // Nothing to select here.
            View::Now => (&mut self.queue_at, 0),
            View::Playlists | View::Albums => {
                let s = if self.view == View::Albums { &mut self.albums } else { &mut self.playlists };
                match &s.open {
                    Some((_, t)) => (&mut s.open_at, t.len()),
                    None => (&mut s.at, s.items.as_ref().map_or(0, Vec::len)),
                }
            }
        }
    }

    fn move_by(&mut self, d: isize) {
        let (st, n) = self.list();
        if n > 0 {
            let at = st.selected().unwrap_or(0).saturating_add_signed(d).min(n - 1);
            st.select(Some(at));
        }
    }

    fn selected(&mut self) -> Option<usize> {
        let (st, n) = self.list();
        st.selected().filter(|&i| i < n)
    }

    fn go(&mut self, v: View) {
        self.view = v;
        self.from_search = false;
        self.typing = v == View::Search && self.found.is_empty();
        if v == View::Queue && self.queue_at.selected().is_none() {
            self.queue_at.select(self.queue.current);
        }
    }

    /// Change the text box of the current view and act on the new text.
    fn edit(&mut self, change: impl FnOnce(&mut String)) {
        if self.view == View::Albums {
            change(&mut self.filter);
            self.apply_filter();
        } else {
            change(&mut self.input);
            self.search_due = Some(Instant::now() + Duration::from_millis(300));
        }
    }

    pub fn paste(&mut self, s: &str) {
        if self.typing {
            self.edit(|t| t.extend(s.chars().filter(|c| !c.is_control())));
        }
    }

    pub fn mouse(&mut self, m: MouseEvent) {
        match m.kind {
            MouseEventKind::ScrollUp => self.move_by(-3),
            MouseEventKind::ScrollDown => self.move_by(3),
            MouseEventKind::Down(MouseButton::Left) => {
                let at = Position::new(m.column, m.row);
                if let Some(&(_, code)) = self.buttons.iter().find(|b| b.0.contains(at)) {
                    self.typing = false;
                    self.key(KeyEvent::new(code, KeyModifiers::NONE));
                }
            }
            _ => {}
        }
    }

    pub fn key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if self.help {
            self.help = false;
            return;
        }
        if self.typing {
            match k.code {
                KeyCode::Char('u') if ctrl => self.edit(String::clear),
                KeyCode::Char('w') if ctrl => self.edit(|t| {
                    let cut = t.trim_end().rfind(' ').map_or(0, |i| i + 1);
                    t.truncate(cut);
                }),
                KeyCode::Char(c) if !ctrl => self.edit(|t| t.push(c)),
                KeyCode::Backspace => self.edit(|t| {
                    t.pop();
                }),
                KeyCode::Enter => {
                    self.typing = false;
                    if self.search_due.is_some() {
                        self.search();
                    }
                    return;
                }
                KeyCode::Down | KeyCode::Esc => {
                    self.typing = false;
                    return;
                }
                KeyCode::Tab => return self.go(self.view.step(1)),
                KeyCode::BackTab => return self.go(self.view.step(4)),
                _ => {}
            }
            return;
        }
        if ctrl {
            return;
        }
        let page = self.page.max(2) as isize - 1;
        match k.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
            KeyCode::Char('1') => self.go(View::Playlists),
            KeyCode::Char('2') => self.go(View::Search),
            KeyCode::Char('3') => self.go(View::Queue),
            KeyCode::Char('4') => self.go(View::Albums),
            KeyCode::Char('5') => self.go(View::Now),
            KeyCode::Char('A') if self.view == View::Now => {
                if let Some(t) = self.queue.current().map(|e| e.track.clone()) {
                    self.play_album_of(&t);
                }
            }
            KeyCode::Tab => self.go(self.view.step(1)),
            KeyCode::BackTab => self.go(self.view.step(4)),
            KeyCode::Char('/') => {
                // Among albums it narrows the list; everywhere else it finds songs.
                if self.view != View::Albums {
                    self.view = View::Search;
                }
                self.albums.open = None;
                self.typing = true;
            }
            KeyCode::Up if self.view == View::Search && self.found_at.selected().unwrap_or(0) == 0 => {
                self.typing = true;
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::PageUp => self.move_by(-page),
            KeyCode::PageDown => self.move_by(page),
            KeyCode::Home | KeyCode::Char('g') => self.move_by(isize::MIN + 1),
            KeyCode::End | KeyCode::Char('G') => self.move_by(isize::MAX),
            KeyCode::Char(' ') => self.toggle_pause(),
            KeyCode::Right | KeyCode::Char('n') => {
                if let Some(i) = self.queue.next_index(false) {
                    self.play_at(i);
                }
            }
            KeyCode::Left | KeyCode::Char('p') => self.previous(),
            KeyCode::Char(',') | KeyCode::Char('<') => self.seek(-10_000),
            KeyCode::Char('.') | KeyCode::Char('>') => self.seek(10_000),
            KeyCode::Char('+') | KeyCode::Char('=') => self.set_volume(self.volume.saturating_add(5)),
            KeyCode::Char('-') => self.set_volume(self.volume.saturating_sub(5)),
            KeyCode::Char('s') => {
                self.queue.set_shuffle(!self.queue.shuffle);
                self.queue_at.select(self.queue.current);
                self.say(if self.queue.shuffle { "Shuffle on" } else { "Shuffle off" });
                self.sync();
            }
            KeyCode::Char('r') => {
                (self.queue.repeat, _) = match self.queue.repeat {
                    Repeat::Off => (Repeat::All, self.say("Repeat all")),
                    Repeat::All => (Repeat::One, self.say("Repeat this song")),
                    Repeat::One => (Repeat::Off, self.say("Repeat off")),
                };
                self.sync();
            }
            KeyCode::Esc | KeyCode::Backspace if self.shelf().is_some() => {
                let was_open = self.shelf().is_some_and(|s| s.open.take().is_some());
                if was_open && self.view == View::Albums && self.from_search {
                    self.from_search = false;
                    self.view = View::Search;
                    return;
                }
                if !was_open && self.view == View::Albums && !self.filter.is_empty() {
                    self.edit(String::clear);
                }
            }
            KeyCode::F(5) => {
                self.load_shelves();
                self.say("Reloading playlists and albums");
            }
            _ => self.act(k.code),
        }
    }

    fn set_volume(&mut self, v: u8) {
        self.volume = v.min(100);
        self.audio.set_volume(self.volume);
    }

    /// Keys that act on the selected row.
    fn act(&mut self, code: KeyCode) {
        let Some(i) = self.selected() else { return };
        if self.view == View::Queue {
            match code {
                KeyCode::Char('A') => {
                    let t = self.queue.entries[i].track.clone();
                    self.play_album_of(&t);
                }
                KeyCode::Enter => self.play_at(i),
                KeyCode::Char('d') | KeyCode::Delete => {
                    if self.queue.remove(i) {
                        self.move_by(0);
                        self.sync();
                    } else {
                        self.say("That song is current; skip it with n");
                    }
                }
                KeyCode::Char('J') if self.queue.swap(i, i + 1) => {
                    self.move_by(1);
                    self.sync();
                }
                KeyCode::Char('K') if i > 0 && self.queue.swap(i, i - 1) => {
                    self.move_by(-1);
                    self.sync();
                }
                KeyCode::Char('c') => self.queue_at.select(self.queue.current),
                _ => {}
            }
            return;
        }
        let shelved = match self.shelf() {
            Some(s) => match &s.open {
                None => {
                    let c = s.items.as_ref().unwrap()[i].clone();
                    let then = match code {
                        KeyCode::Enter => Then::Open,
                        KeyCode::Char('P') => Then::Play,
                        KeyCode::Char('S') => Then::Shuffle,
                        KeyCode::Char('a') => Then::Append,
                        _ => return,
                    };
                    return self.load_tracks(c, then);
                }
                Some((_, songs)) => Some(songs.clone()),
            },
            None => None,
        };
        if let Some(songs) = &shelved {
            match code {
                KeyCode::Enter => return self.play_all(songs.clone(), Some(i), false),
                KeyCode::Char('P') => return self.play_in_order(songs.clone()),
                KeyCode::Char('S') => return self.play_all(songs.clone(), None, true),
                _ => {}
            }
        }
        let track = match (&shelved, self.found.get(i)) {
            (Some(songs), _) => songs[i].clone(),
            (None, Some(Found::Song(t))) => t.clone(),
            (None, Some(Found::Album(c))) => {
                let c = c.clone();
                let then = match code {
                    KeyCode::Enter => Then::Open,
                    KeyCode::Char('P' | 'A') => Then::Play,
                    KeyCode::Char('S') => Then::Shuffle,
                    KeyCode::Char('a') => Then::Append,
                    _ => return,
                };
                self.from_search = then == Then::Open;
                return self.load_tracks(c, then);
            }
            (None, None) => return,
        };
        match code {
            KeyCode::Char('A') => self.play_album_of(&track),
            KeyCode::Enter => {
                // Play a found song now and carry on with the queue afterwards.
                let at = self.queue.insert_next(track);
                self.play_at(at);
            }
            KeyCode::Char('a') => self.append(vec![track]),
            KeyCode::Char('e') => {
                self.say(format!("\"{}\" plays next", track.title));
                self.queue.insert_next(track);
                self.sync();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_albums_by_title_and_by_artist() {
        let album = |title: &str, artist: &str| Collection {
            title: title.into(),
            artist: artist.into(),
            is_album: true,
            ..Default::default()
        };
        let albums = [album("Post", "Björk"), album("Bjork Covers", "Various"), album("OK Computer", "Radiohead")];
        let song = Track { title: "Airbag".into(), ..Default::default() };
        let names = |q: &str| -> Vec<String> {
            let found = combine(q, &albums, vec![song.clone()]);
            found.iter().map(|f| match f { Found::Album(a) => a.title.clone(), Found::Song(s) => s.title.clone() }).collect()
        };
        assert_eq!(names("computer ok"), ["OK Computer", "Airbag"]);
        assert_eq!(names("radiohead"), ["Airbag", "OK Computer"]);
        assert_eq!(names("BJÖRK post"), ["Airbag", "Post"]);
        assert!(names("  ").is_empty());
        let albums = [album("Album A", "x"), album("The Album B", "x"), album("Album B Live", "x"), album("Album B", "x")];
        let order: Vec<_> = combine("album b", &albums, vec![])
            .into_iter()
            .map(|f| match f { Found::Album(a) => a.title, Found::Song(s) => s.title })
            .collect();
        assert_eq!(order, ["Album B", "Album B Live", "The Album B", "Album A"]);
    }
}
