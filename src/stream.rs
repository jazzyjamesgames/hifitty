//! Songs downloading into memory: the playing one first, then the queue ahead of it.
use crate::plex::{Stream, agent};
use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering::*},
    },
    thread,
    time::Duration,
};
use symphonia::core::io::MediaSource;

/// Reads further ahead than this fetch their own piece rather than waiting.
const AHEAD: u64 = 512 << 10;
const WINDOW: u64 = 256 << 10;

#[derive(Default)]
struct State {
    data: Vec<u8>,
    total: Option<u64>,
    ready: bool,
    done: bool,
    cancelled: bool,
    error: Option<String>,
}

pub struct Download {
    stream: Stream,
    state: Mutex<State>,
    changed: Condvar,
    /// Set while a more important song needs the bandwidth.
    held: AtomicBool,
}

impl Download {
    fn start(stream: Stream) -> Arc<Self> {
        let d = Arc::new(Download {
            stream,
            state: Default::default(),
            changed: Condvar::new(),
            held: AtomicBool::new(false),
        });
        let d2 = d.clone();
        thread::spawn(move || d2.run());
        d
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
        self.changed.notify_all();
    }

    fn cancel(&self) {
        self.update(|s| s.cancelled = true);
    }
    /// Complete or given up on: either way it no longer needs bandwidth.
    fn settled(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.done || s.error.is_some() || s.cancelled
    }
    fn failed(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.error.is_some() || s.cancelled
    }
    fn size(&self) -> u64 {
        let s = self.state.lock().unwrap();
        s.total.unwrap_or(0).max(s.data.len() as u64)
    }
    fn wait_while_held(&self) {
        while self.held.load(Relaxed) && !self.state.lock().unwrap().cancelled {
            thread::sleep(Duration::from_millis(20));
        }
    }
    /// Wake a reader so it notices that it has been interrupted.
    pub fn wake(&self) {
        drop(self.state.lock().unwrap());
        self.changed.notify_all();
    }
    pub fn ext(&self) -> Option<&str> {
        self.stream.ext.as_deref()
    }

    fn request(&self, range: Option<String>) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        let mut r = agent().get(&self.stream.url);
        for (k, v) in self.stream.headers.iter().filter(|(k, _)| k != "Accept") {
            r = r.header(k, v);
        }
        if let Some(range) = range {
            r = r.header("Range", range);
        }
        r.call()
    }

    fn run(&self) {
        let (mut tries, mut before) = (0, 0);
        loop {
            self.wait_while_held();
            match self.fetch() {
                Ok(()) => {
                    return self.update(|s| {
                        s.total = Some(s.data.len() as u64);
                        s.done = true;
                    });
                }
                Err(e) => {
                    let s = self.state.lock().unwrap();
                    let resumable = s.data.is_empty() || s.total.is_some();
                    let permanent = e.starts_with("http status: 4");
                    if s.cancelled {
                        return;
                    }
                    // Only give up when repeated attempts make no headway.
                    if s.data.len() > before {
                        (tries, before) = (0, s.data.len());
                    }
                    drop(s);
                    tries += 1;
                    if tries > 4 || !resumable || permanent {
                        return self.update(|s| {
                            s.error = Some(e);
                            s.ready = true;
                        });
                    }
                    thread::sleep(Duration::from_millis(400 * tries));
                }
            }
        }
    }

    fn fetch(&self) -> Result<(), String> {
        let have = self.state.lock().unwrap().data.len() as u64;
        let resp = self
            .request((have > 0).then(|| format!("bytes={have}-")))
            .map_err(|e| e.to_string())?;
        if have > 0 && resp.status() != 206 {
            return Err("the server cannot resume this download".into());
        }
        let len = resp.body().content_length();
        self.update(|s| {
            if have == 0 {
                s.total = len;
                s.data.reserve(len.unwrap_or(0).min(1 << 30) as usize);
            }
            s.ready = true;
        });
        let mut body = resp.into_body().into_with_config().limit(u64::MAX).reader();
        let mut chunk = vec![0; 64 << 10];
        loop {
            let n = body.read(&mut chunk).map_err(|e| e.to_string())?;
            let mut s = self.state.lock().unwrap();
            if s.cancelled {
                return Err("cancelled".into());
            }
            if n == 0 {
                return match s.total {
                    Some(t) if (s.data.len() as u64) < t => Err("connection closed early".into()),
                    _ => Ok(()),
                };
            }
            s.data.extend_from_slice(&chunk[..n]);
            drop(s);
            self.changed.notify_all();
            self.wait_while_held();
        }
    }
}

pub struct Reader {
    dl: Arc<Download>,
    stop: Arc<AtomicBool>,
    pos: u64,
    window: (u64, Vec<u8>),
}

impl Reader {
    /// Waits until the server has answered, so the length is known.
    pub fn new(dl: Arc<Download>, stop: Arc<AtomicBool>) -> io::Result<Self> {
        let mut s = dl.state.lock().unwrap();
        while !s.ready && !s.cancelled && !stop.load(Relaxed) {
            s = dl.changed.wait_timeout(s, Duration::from_millis(500)).unwrap().0;
        }
        if let (Some(e), true) = (&s.error, s.data.is_empty()) {
            return Err(io::Error::other(e.clone()));
        }
        drop(s);
        Ok(Reader { dl, stop, pos: 0, window: (0, vec![]) })
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let dl = self.dl.clone();
        let mut s = dl.state.lock().unwrap();
        loop {
            if s.cancelled || self.stop.load(Relaxed) {
                return Err(io::Error::other("cancelled"));
            }
            let have = s.data.len() as u64;
            if self.pos < have {
                let n = (&s.data[self.pos as usize..]).read(out)?;
                self.pos += n as u64;
                return Ok(n);
            }
            if s.done || s.total.is_some_and(|t| self.pos >= t) {
                return Ok(0);
            }
            if let Some(mut w) =
                self.pos.checked_sub(self.window.0).and_then(|o| self.window.1.get(o as usize..)).filter(|w| !w.is_empty())
            {
                let n = w.read(out)?;
                self.pos += n as u64;
                return Ok(n);
            }
            if let Some(e) = &s.error {
                return Err(io::Error::other(e.clone()));
            }
            if s.total.is_some() && self.pos - have > AHEAD {
                drop(s);
                let range = format!("bytes={}-{}", self.pos, self.pos + WINDOW - 1);
                if let Ok(r) = dl.request(Some(range)) {
                    if r.status() == 206 {
                        let mut buf = vec![];
                        if r.into_body().into_reader().read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                            self.window = (self.pos, buf);
                            s = dl.state.lock().unwrap();
                            continue;
                        }
                    }
                }
                s = dl.state.lock().unwrap();
            }
            // Nothing to serve yet: wait for the main download to get here.
            s = dl.changed.wait_timeout(s, Duration::from_millis(500)).unwrap().0;
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let total = || self.dl.state.lock().unwrap().total.ok_or(io::ErrorKind::Unsupported);
        let pos = match to {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::Current(d) => self.pos as i64 + d,
            SeekFrom::End(d) => total()? as i64 + d,
        };
        self.pos = u64::try_from(pos).map_err(|_| io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        self.dl.state.lock().unwrap().total.is_some()
    }
    fn byte_len(&self) -> Option<u64> {
        self.dl.state.lock().unwrap().total
    }
}

// ---- Download manager ---------------------------------------------------------------------

/// A song the queue wants: its identity and the ways to stream it.
#[derive(Clone)]
pub struct Wanted {
    pub key: String,
    pub streams: Vec<Stream>,
}

struct Item {
    key: String,
    stream: usize,
    dl: Arc<Download>,
}

#[derive(Default)]
struct Inner {
    items: Vec<Item>,
    /// Upcoming songs in play order.
    ahead: Vec<Wanted>,
    /// Songs to hold on to but not fetch: the one before the current one, then the current one.
    keep: Vec<String>,
    foreground: Option<Arc<Download>>,
}

pub struct Cache {
    inner: Mutex<Inner>,
    max_bytes: u64,
}

impl Cache {
    pub fn new(max_bytes: u64) -> Arc<Cache> {
        let c = Arc::new(Cache { inner: Default::default(), max_bytes });
        let weak = Arc::downgrade(&c);
        thread::spawn(move || {
            while let Some(c) = weak.upgrade() {
                c.tick();
                drop(c);
                thread::sleep(Duration::from_millis(100));
            }
        });
        c
    }

    /// The download for a song that is about to be decoded. Everything else yields to it.
    pub fn play(&self, w: &Wanted, stream: usize) -> Arc<Download> {
        let mut i = self.inner.lock().unwrap();
        let found = i.items.iter().find(|x| x.key == w.key && x.stream == stream && !x.dl.failed());
        let dl = match found {
            Some(x) => x.dl.clone(),
            None => {
                i.items.retain(|x| x.key != w.key || x.stream != stream);
                let dl = Download::start(w.streams[stream].clone());
                i.items.push(Item { key: w.key.clone(), stream, dl: dl.clone() });
                dl
            }
        };
        i.foreground = Some(dl.clone());
        i.set_holds();
        dl
    }

    pub fn plan(&self, keep: Vec<String>, ahead: Vec<Wanted>) {
        let mut i = self.inner.lock().unwrap();
        i.keep = keep;
        i.ahead = ahead;
        drop(i);
        self.tick();
    }

    fn tick(&self) {
        let mut i = self.inner.lock().unwrap();
        let Inner { items, ahead, keep, foreground } = &mut *i;
        items.retain(|x| {
            let wanted = foreground.as_ref().is_some_and(|f| Arc::ptr_eq(f, &x.dl))
                || keep.contains(&x.key)
                || ahead.iter().any(|w| w.key == x.key);
            if !wanted {
                x.dl.cancel();
            }
            wanted
        });
        i.set_holds();
        // Wait for the current song to finish downloading, or indeed to begin.
        let begun = i.keep.last().is_none_or(|k| i.items.iter().any(|x| x.key == *k));
        if !begun || i.foreground.as_ref().is_some_and(|f| !f.settled()) {
            return;
        }
        // One at a time, in play order. A song that failed is left for playback to deal with.
        let used: u64 = i.items.iter().map(|x| x.dl.size()).sum();
        let missing = i.ahead.iter().position(|w| !i.items.iter().any(|x| x.key == w.key));
        let busy = i.items.iter().any(|x| !x.dl.settled());
        if let Some(n) = missing.filter(|&n| !busy && (n == 0 || used < self.max_bytes)) {
            let w = i.ahead[n].clone();
            let dl = Download::start(w.streams[0].clone());
            i.items.push(Item { key: w.key, stream: 0, dl });
        }
    }

    /// How much of a song is here, in percent.
    pub fn progress(&self, key: &str) -> Option<u8> {
        let i = self.inner.lock().unwrap();
        let x = i.items.iter().rev().find(|x| x.key == key)?;
        let s = x.dl.state.lock().unwrap();
        if s.done {
            return Some(100);
        }
        Some((s.data.len() as u64 * 99 / s.total.unwrap_or(u64::MAX).max(1)) as u8)
    }
}

impl Inner {
    /// While the playing song is incomplete nothing else may use the connection. After that,
    /// only the unfinished song that plays soonest may.
    fn set_holds(&self) {
        let first = match &self.foreground {
            Some(f) if !f.settled() => Some(f),
            _ => (self.ahead.iter())
                .filter_map(|w| self.items.iter().find(|x| x.key == w.key))
                .map(|x| &x.dl)
                .find(|d| !d.settled()),
        };
        for x in &self.items {
            x.dl.held.store(first.is_some_and(|f| !Arc::ptr_eq(f, &x.dl)), Relaxed);
        }
    }
}
