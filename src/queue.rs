//! The play queue. Shuffling reorders it for real, so what you see is what plays next.
use crate::plex::Track;
use rand::seq::SliceRandom;

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: u64,
    pub track: Track,
    pub failed: bool,
    /// Position in the unshuffled order.
    ord: usize,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Default)]
pub struct Queue {
    pub entries: Vec<Entry>,
    pub current: Option<usize>,
    pub shuffle: bool,
    pub repeat: Repeat,
    next_id: u64,
}

impl Queue {
    fn entry(&mut self, track: Track, ord: usize) -> Entry {
        self.next_id += 1;
        Entry { id: self.next_id, track, failed: false, ord }
    }

    /// Replace everything. `start` picks the first song; `None` lets shuffle choose it.
    pub fn replace(&mut self, tracks: Vec<Track>, start: Option<usize>) {
        self.entries = tracks.into_iter().enumerate().map(|(i, t)| self.entry(t, i)).collect();
        if self.entries.is_empty() {
            self.current = None;
            return;
        }
        if self.shuffle {
            let from = match start {
                Some(s) => {
                    self.entries.swap(0, s);
                    1
                }
                None => 0,
            };
            self.entries[from..].shuffle(&mut rand::rng());
            self.current = Some(0);
        } else {
            self.current = Some(start.unwrap_or(0));
        }
    }

    pub fn current(&self) -> Option<&Entry> {
        self.entries.get(self.current?)
    }

    pub fn append(&mut self, tracks: Vec<Track>) {
        let base = self.entries.iter().map(|e| e.ord + 1).max().unwrap_or(0);
        for (i, t) in tracks.into_iter().enumerate() {
            let e = self.entry(t, base + i);
            self.entries.push(e);
        }
    }

    /// Insert right after the current song; returns its position.
    pub fn insert_next(&mut self, track: Track) -> usize {
        let Some(c) = self.current else {
            let e = self.entry(track, 0);
            self.entries.iter_mut().for_each(|e| e.ord += 1);
            self.entries.insert(0, e);
            return 0;
        };
        let ord = self.entries[c].ord;
        self.entries.iter_mut().filter(|e| e.ord > ord).for_each(|e| e.ord += 1);
        let e = self.entry(track, ord + 1);
        self.entries.insert(c + 1, e);
        c + 1
    }

    pub fn set_shuffle(&mut self, on: bool) {
        self.shuffle = on;
        if on {
            let from = self.current.map_or(0, |c| c + 1);
            self.entries[from..].shuffle(&mut rand::rng());
        } else {
            let id = self.current().map(|e| e.id);
            self.entries.sort_by_key(|e| e.ord);
            self.current = id.and_then(|id| self.index_of(id));
        }
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.entries.iter().position(|e| e.id == id)
    }

    /// What follows the current song. `auto` is false when the user pressed "next".
    pub fn next_index(&self, auto: bool) -> Option<usize> {
        let c = self.current?;
        if auto && self.repeat == Repeat::One && !self.entries.get(c)?.failed {
            return Some(c);
        }
        let n = self.entries.len();
        let wrap = if self.repeat == Repeat::Off { 0..0 } else { 0..(c + 1).min(n) };
        (c + 1..n).chain(wrap).find(|&i| !self.entries[i].failed)
    }

    pub fn prev_index(&self) -> Option<usize> {
        let c = self.current?;
        (0..c).rev().find(|&i| !self.entries[i].failed)
    }

    /// Remove an upcoming or past song. The one playing stays.
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.entries.len() || self.current == Some(i) {
            return false;
        }
        self.entries.remove(i);
        if let Some(c) = self.current.as_mut().filter(|c| **c > i) {
            *c -= 1;
        }
        true
    }

    /// Swap two neighbouring songs.
    pub fn swap(&mut self, a: usize, b: usize) -> bool {
        if a.max(b) >= self.entries.len() {
            return false;
        }
        if !self.shuffle {
            let o = self.entries[a].ord;
            self.entries[a].ord = self.entries[b].ord;
            self.entries[b].ord = o;
        }
        self.entries.swap(a, b);
        self.current = self.current.map(|c| if c == a { b } else if c == b { a } else { c });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(n: usize) -> Vec<Track> {
        (0..n).map(|i| Track { title: i.to_string(), ..Default::default() }).collect()
    }
    fn titles(q: &Queue) -> Vec<String> {
        q.entries.iter().map(|e| e.track.title.clone()).collect()
    }
    fn plain(n: usize) -> Vec<String> {
        (0..n).map(|i| i.to_string()).collect()
    }

    #[test]
    fn shuffle_keeps_every_song_and_starts_on_the_chosen_one() {
        let mut q = Queue { shuffle: true, ..Default::default() };
        q.replace(tracks(100), Some(42));
        assert_eq!(q.current().unwrap().track.title, "42");
        assert_eq!(q.current, Some(0));
        let mut t = titles(&q);
        assert_ne!(t, plain(100));
        t.sort_by_key(|s| s.parse::<usize>().unwrap());
        assert_eq!(t, plain(100));
    }

    #[test]
    fn unshuffle_restores_order_and_keeps_current() {
        let mut q = Queue::default();
        q.replace(tracks(50), Some(10));
        q.set_shuffle(true);
        assert_eq!(titles(&q)[..11], plain(11)[..]);
        q.current = Some(30);
        let playing = q.current().unwrap().track.title.clone();
        q.set_shuffle(false);
        assert_eq!(titles(&q), plain(50));
        assert_eq!(q.current().unwrap().track.title, playing);
    }

    #[test]
    fn inserted_song_follows_current_even_after_unshuffle() {
        let mut q = Queue { shuffle: true, ..Default::default() };
        q.replace(tracks(20), Some(5));
        let i = q.insert_next(Track { title: "new".into(), ..Default::default() });
        assert_eq!(i, 1);
        q.set_shuffle(false);
        assert_eq!(q.entries[6].track.title, "new");
        assert_eq!(q.current, Some(5));
    }

    #[test]
    fn next_respects_repeat_and_skips_failures() {
        let mut q = Queue::default();
        q.replace(tracks(3), Some(0));
        q.entries[1].failed = true;
        assert_eq!(q.next_index(true), Some(2));
        q.current = Some(2);
        assert_eq!(q.next_index(true), None);
        q.repeat = Repeat::All;
        assert_eq!(q.next_index(true), Some(0));
        q.repeat = Repeat::One;
        assert_eq!(q.next_index(true), Some(2));
        assert_eq!(q.next_index(false), Some(0));
        assert_eq!(q.prev_index(), Some(0));
    }

    #[test]
    fn remove_and_swap_track_the_current_song() {
        let mut q = Queue::default();
        q.replace(tracks(5), Some(2));
        assert!(!q.remove(2));
        assert!(q.remove(0));
        assert_eq!(q.current().unwrap().track.title, "2");
        assert!(q.swap(1, 2));
        assert_eq!(q.current, Some(2));
        assert_eq!(q.current().unwrap().track.title, "2");
        assert!(!q.swap(3, 4));
    }
}
