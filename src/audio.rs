//! Gapless playback: one engine thread decodes ahead into a ring buffer that the sound card drains.
use crate::{
    stream::{Cache, Download, Reader, Wanted},
};
use anyhow::{Context, Result, anyhow, bail};
use cpal::{
    BufferSize, FromSample, SampleFormat, SizedSample, SupportedBufferSize,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use portable_atomic::AtomicU64;
use rubato::{Fft, FixedSync, Indexing, Resampler, audioadapter_buffers::direct::InterleavedSlice};
use std::{
    collections::VecDeque,
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::*},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use symphonia::core::{
    codecs::audio::AudioDecoder,
    errors::Error as SymError,
    formats::{FormatReader, SeekMode, SeekTo, TrackType, probe::Hint},
    io::MediaSourceStream,
    units::{Time, Timestamp},
};

#[derive(Clone)]
pub struct Request {
    pub id: u64,
    pub song: Wanted,
}

enum Cmd {
    Play(Request),
    Next(Option<Request>),
    Seek(f64),
    Stop,
}

#[derive(Debug)]
pub enum Event {
    Started(u64),
    Failed(u64, String),
    Finished,
    Notice(String),
}

#[derive(Default)]
struct Shared {
    paused: AtomicBool,
    volume: AtomicU32,
    flush: AtomicU32,
    flushed: AtomicU32,
    /// Frames taken from the ring buffer, played or discarded.
    consumed: AtomicU64,
    position_ms: AtomicU64,
    /// The read in progress, so a skip can interrupt it when the network stalls.
    active: Mutex<Option<(Arc<AtomicBool>, Arc<Download>)>>,
}

pub struct Audio {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
}

impl Audio {
    pub fn start(events: Sender<Event>, cache: Arc<Cache>) -> Result<Audio> {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let sh = shared.clone();
        thread::spawn(move || {
            // The output stream lives on this thread for as long as the engine runs.
            match open_output(sh.clone(), events.clone()) {
                Ok((_stream, producer, rate)) => {
                    let _ = ready_tx.send(Ok(()));
                    Engine::new(sh, events, cache, producer, rate).run(rx);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
        });
        ready_rx.recv().context("the audio engine did not start")??;
        Ok(Audio { tx, shared })
    }

    fn interrupt(&self) {
        if let Some((stop, d)) = self.shared.active.lock().unwrap().take() {
            stop.store(true, Relaxed);
            d.wake();
        }
    }
    pub fn play(&self, r: Request) {
        self.interrupt();
        let _ = self.tx.send(Cmd::Play(r));
    }
    pub fn stop(&self) {
        self.interrupt();
        let _ = self.tx.send(Cmd::Stop);
    }
    pub fn set_next(&self, r: Option<Request>) {
        let _ = self.tx.send(Cmd::Next(r));
    }
    pub fn seek(&self, secs: f64) {
        self.shared.position_ms.store((secs * 1000.0) as u64, Relaxed);
        let _ = self.tx.send(Cmd::Seek(secs));
    }
    pub fn pause(&self, on: bool) {
        self.shared.paused.store(on, Relaxed);
    }
    pub fn position_ms(&self) -> u64 {
        self.shared.position_ms.load(Relaxed)
    }
    pub fn set_volume(&self, percent: u8) {
        // Squared, so each step sounds about equally large.
        let v = (percent as f32 / 100.0).powi(2);
        self.shared.volume.store(v.to_bits(), Relaxed);
    }
}

// ---- Output -------------------------------------------------------------------------------

/// Runs in the audio callback: takes frames, applies volume, and fades across pauses.
struct Mixer {
    shared: Arc<Shared>,
    ring: rtrb::Consumer<f32>,
    gain: f32,
    smooth: f32,
}

impl Mixer {
    fn begin(&mut self) -> (f32, bool) {
        let want = self.shared.flush.load(Acquire);
        if want != self.shared.flushed.load(Relaxed) {
            let n = self.ring.slots();
            if let Ok(c) = self.ring.read_chunk(n) {
                c.commit_all();
            }
            self.shared.consumed.fetch_add(n as u64 / 2, Relaxed);
            self.shared.flushed.store(want, Release);
        }
        let paused = self.shared.paused.load(Relaxed);
        let vol = f32::from_bits(self.shared.volume.load(Relaxed));
        (if paused { 0.0 } else { vol }, paused)
    }

    fn fill(&mut self, frames: usize, mut write: impl FnMut(usize, [f32; 2])) {
        let (target, paused) = self.begin();
        let mut taken = 0;
        for i in 0..frames {
            self.gain += (target - self.gain) * self.smooth;
            if (paused && self.gain < 1e-3) || self.ring.slots() < 2 {
                write(i, [0.0; 2]);
                continue;
            }
            let (l, r) = (self.ring.pop().unwrap_or(0.0), self.ring.pop().unwrap_or(0.0));
            taken += 1;
            write(i, [l * self.gain, r * self.gain]);
        }
        self.shared.consumed.fetch_add(taken, Relaxed);
    }
}

type Output = (Option<cpal::Stream>, rtrb::Producer<f32>, u32);

fn open_output(shared: Arc<Shared>, events: Sender<Event>) -> Result<Output> {
    let mixer = |rate: u32| {
        // One second of audio. Always a whole number of stereo frames.
        let (p, ring) = rtrb::RingBuffer::new(rate as usize * 2);
        (p, Mixer { shared: shared.clone(), ring, gain: 0.0, smooth: 200.0 / rate as f32 })
    };
    // For testing without a sound card: consume in real time, optionally recording raw f32.
    if let Some(path) = std::env::var_os("HIFITTY_NULL_AUDIO") {
        let (p, mut m) = mixer(48000);
        let mut file = (path != "1").then(|| std::fs::File::create(path)).transpose()?;
        thread::spawn(move || {
            let begin = Instant::now();
            let mut sent = 0;
            loop {
                let due = (begin.elapsed().as_secs_f64() * 48000.0) as usize;
                let mut buf = Vec::new();
                m.fill(due - sent, |_, f| buf.extend(f.iter().flat_map(|s| s.to_le_bytes())));
                sent = due;
                if let Some(f) = &mut file {
                    let _ = f.write_all(&buf);
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        return Ok((None, p, 48000));
    }
    let device = cpal::default_host().default_output_device().context("no sound output found")?;
    let config = device.default_output_config().context("the sound output is not usable")?;
    let rate = config.sample_rate();
    // Slow computers whose sound card only takes 16 bits can skip a costly conversion in the system.
    let format = if std::env::var_os("HIFITTY_SOUND_16BIT").is_some() { SampleFormat::I16 } else { config.sample_format() };
    let open = |size: BufferSize| -> Result<Output> {
        let (p, m) = mixer(rate);
        let (events, mut c) = (events.clone(), cpal::StreamConfig::from(config.clone()));
        c.buffer_size = size;
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, c, m, events),
            SampleFormat::I16 => build::<i16>(&device, c, m, events),
            SampleFormat::I32 => build::<i32>(&device, c, m, events),
            SampleFormat::U8 => build::<u8>(&device, c, m, events),
            f => bail!("unsupported sound output format {f}"),
        }?;
        stream.play()?;
        Ok((Some(stream), p, rate))
    };
    let ms = std::env::var("HIFITTY_SOUND_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(170);
    match block_size(rate, ms, config.buffer_size()) {
        Some(n) => open(BufferSize::Fixed(n)).or_else(|_| open(BufferSize::Default)),
        None => open(BufferSize::Default),
    }
}

/// Frames per block, for about `ms` of sound in the two blocks that are queued. Left to themselves,
/// plain sound cards pick their smallest block, a few milliseconds, and a slow computer then crackles.
fn block_size(rate: u32, ms: u32, supported: &SupportedBufferSize) -> Option<u32> {
    let want = (rate as u64 * ms.clamp(10, 2000) as u64 / 2000) as u32;
    match *supported {
        SupportedBufferSize::Range { min, max } if min <= max => {
            Some(want.next_power_of_two().clamp(min, max))
        }
        _ => None,
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut mixer: Mixer,
    events: Sender<Event>,
) -> Result<cpal::Stream> {
    let ch = config.channels as usize;
    Ok(device.build_output_stream(
        config,
        move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
            let silence = T::from_sample_(0.0);
            mixer.fill(out.len() / ch, |i, [l, r]| {
                let frame = &mut out[i * ch..(i + 1) * ch];
                if ch == 1 {
                    frame[0] = T::from_sample_((l + r) * 0.5);
                } else {
                    frame.fill(silence);
                    frame[0] = T::from_sample_(l);
                    frame[1] = T::from_sample_(r);
                }
            });
        },
        move |e| {
            use cpal::ErrorKind::*;
            if !matches!(e.kind(), Xrun | RealtimeDenied | DeviceChanged) {
                let _ = events.send(Event::Notice(format!("Sound output: {e}")));
            }
        },
        None,
    )?)
}

// ---- Decoding -----------------------------------------------------------------------------

struct Decoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    stop: Arc<AtomicBool>,
    /// Frames to discard after an accurate seek, which lands slightly early.
    skip: usize,
    interleaved: Vec<f32>,
    rate: u32,
}

impl Decoder {
    fn open(dl: Arc<Download>, stop: Arc<AtomicBool>) -> Result<Decoder> {
        let mut hint = Hint::new();
        if let Some(e) = dl.ext() {
            hint.with_extension(e);
        }
        let mss = MediaSourceStream::new(Box::new(Reader::new(dl.clone(), stop.clone())?), Default::default());
        let format =
            symphonia::default::get_probe().probe(&hint, mss, Default::default(), Default::default())?;
        let t = format.default_track(TrackType::Audio).context("no audio in this file")?;
        let params = t.codec_params.as_ref().and_then(|p| p.audio()).context("unknown audio codec")?;
        let decoder = symphonia::default::get_codecs().make_audio_decoder(params, &Default::default())?;
        let rate = params.sample_rate.unwrap_or(44100);
        let track = t.id;
        Ok(Decoder { format, decoder, track, stop, skip: 0, interleaved: vec![], rate })
    }

    /// Appends the next block as stereo. Returns false at the end of the track.
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) | Err(SymError::ResetRequired) => return Ok(false),
                Err(e) => return Err(e.into()),
            };
            if packet.track_id != self.track {
                continue;
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(b) => b,
                // A damaged packet costs a few milliseconds, not the song.
                Err(SymError::DecodeError(_) | SymError::IoError(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            self.rate = buf.spec().rate();
            let ch = buf.spec().channels().count();
            self.interleaved.clear();
            buf.copy_to_vec_interleaved(&mut self.interleaved);
            if ch == 0 || self.interleaved.is_empty() {
                continue;
            }
            let frames = self.interleaved.len() / ch;
            let drop = self.skip.min(frames);
            self.skip -= drop;
            for f in self.interleaved.chunks_exact(ch).skip(drop) {
                out.extend(match *f {
                    [m] => [m, m],
                    [l, r] => [l, r],
                    // Front left/right plus centre; surround channels at reduced level.
                    [l, r, c, ref rest @ ..] => {
                        let pick = |o: usize| rest.iter().skip(1 + o).step_by(2).sum::<f32>() * 0.5;
                        [(l + 0.7 * c + pick(0)) * 0.5, (r + 0.7 * c + pick(1)) * 0.5]
                    }
                    [] => unreachable!(),
                });
            }
            return Ok(true);
        }
    }

    /// Start somewhere other than the beginning. Streams of unknown length cannot jump, so
    /// those are decoded and discarded up to the right place.
    fn start_at(&mut self, secs: f64) {
        if self.seek(secs).is_err() {
            self.skip = (secs * self.rate as f64) as usize;
        }
    }

    fn seek(&mut self, secs: f64) -> Result<()> {
        let time = Time::try_from_secs_f64(secs).context("bad seek position")?;
        let to = self.format.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) })?;
        self.decoder.reset();
        let early = to.required_ts.duration_from(to.actual_ts).map_or(0, |d| d.get());
        let tb = self.format.tracks().iter().find(|t| t.id == self.track).and_then(|t| t.time_base);
        let early_secs = tb
            .and_then(|tb| tb.calc_time(Timestamp::new(early as i64)))
            .map_or(0.0, |t| t.as_secs_f64());
        self.skip = (early_secs * self.rate as f64).round() as usize;
        Ok(())
    }
}

/// Converts to the output rate. Kept across tracks so that joins stay seamless.
struct Converter {
    out_rate: u32,
    in_rate: u32,
    fft: Option<Fft<f32>>,
    pending: Vec<f32>,
    trim: usize,
    frames_in: u64,
    frames_out: u64,
}

impl Converter {
    fn new(out_rate: u32) -> Self {
        Converter { out_rate, in_rate: out_rate, fft: None, pending: vec![], trim: 0, frames_in: 0, frames_out: 0 }
    }

    fn reset(&mut self, in_rate: u32) -> Result<()> {
        *self = Converter { in_rate, ..Converter::new(self.out_rate) };
        if in_rate != self.out_rate {
            let fft = Fft::new(in_rate as usize, self.out_rate as usize, 1024, 2, FixedSync::Input)
                .map_err(|e| anyhow!("cannot convert from {in_rate} Hz: {e}"))?;
            self.trim = fft.output_delay();
            self.fft = Some(fft);
        }
        Ok(())
    }

    fn push(&mut self, rate: u32, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        if rate != self.in_rate {
            self.finish(out)?;
            self.reset(rate)?;
        }
        if self.fft.is_none() {
            out.extend_from_slice(input);
            return Ok(());
        }
        self.frames_in += input.len() as u64 / 2;
        self.pending.extend_from_slice(input);
        self.drain(out)
    }

    fn drain(&mut self, out: &mut Vec<f32>) -> Result<()> {
        let Some(fft) = &mut self.fft else { return Ok(()) };
        let mut used = 0;
        loop {
            let need = fft.input_frames_next();
            let have = self.pending.len() / 2 - used;
            if have < need {
                break;
            }
            let n = fft.output_frames_next();
            let at = out.len();
            out.resize(at + n * 2, 0.0);
            let src = InterleavedSlice::new(&self.pending[..], 2, used + have)?;
            let mut dst = InterleavedSlice::new_mut(&mut out[at..], 2, n)?;
            let idx = Indexing::new().input_offset(used);
            let (i, o) = fft.process_into_buffer(&src, &mut dst, Some(&idx))?;
            used += i;
            let cut = self.trim.min(o);
            self.trim -= cut;
            out.truncate(at + o * 2);
            out.drain(at..at + cut * 2);
            self.frames_out += (o - cut) as u64;
        }
        self.pending.drain(..used * 2);
        Ok(())
    }

    /// Push out what the filter still holds, to exactly the right length.
    fn finish(&mut self, out: &mut Vec<f32>) -> Result<()> {
        if self.fft.is_some() && self.frames_in > 0 {
            let want = (self.frames_in * self.out_rate as u64).div_ceil(self.in_rate as u64);
            while self.frames_out < want {
                self.pending.extend(std::iter::repeat_n(0.0, 2048));
                self.drain(out)?;
            }
            out.truncate(out.len() - (self.frames_out - want) as usize * 2);
        }
        self.reset(self.in_rate)
    }
}

// ---- Engine -------------------------------------------------------------------------------

/// A song somewhere between the decoder and the speakers.
struct Segment {
    req: Request,
    first_frame: u64,
    offset_ms: u64,
}

struct Engine {
    shared: Arc<Shared>,
    events: Sender<Event>,
    cache: Arc<Cache>,
    ring: rtrb::Producer<f32>,
    rate: u32,
    conv: Converter,
    cur: Option<Decoder>,
    next: Option<Request>,
    /// The first is audible; the last is being decoded. Usually they are the same.
    segments: VecDeque<Segment>,
    /// Converted samples waiting for room in the ring.
    out: Vec<f32>,
    out_at: usize,
    pushed: u64,
    active: bool,
}

impl Engine {
    fn new(
        shared: Arc<Shared>,
        events: Sender<Event>,
        cache: Arc<Cache>,
        ring: rtrb::Producer<f32>,
        rate: u32,
    ) -> Self {
        Engine {
            shared,
            events,
            cache,
            ring,
            rate,
            conv: Converter::new(rate),
            cur: None,
            next: None,
            segments: VecDeque::new(),
            out: vec![],
            out_at: 0,
            pushed: 0,
            active: false,
        }
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            // Gather everything pending: when skipping or seeking fast, only the last one counts.
            let mut wait = Duration::from_millis(if self.active { 0 } else { 100 });
            let (mut play, mut seek) = (None, None);
            loop {
                match rx.recv_timeout(wait) {
                    Ok(Cmd::Play(r)) => (play, seek) = (Some(r), None),
                    Ok(Cmd::Seek(s)) => seek = Some(s),
                    Ok(Cmd::Next(r)) if play.is_some() => self.next = r,
                    Ok(Cmd::Next(r)) => self.set_next(r),
                    Ok(Cmd::Stop) => {
                        (play, seek) = (None, None);
                        self.next = None;
                        self.halt();
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
                wait = Duration::ZERO;
            }
            if let Some(r) = play {
                self.halt();
                self.active = true;
                self.begin(r, seek.unwrap_or(0.0));
            } else if let Some(s) = seek {
                self.restart_audible(s);
            }
            self.track_position();
            if self.active && !self.step() {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    fn halt(&mut self) {
        self.flush();
        self.cur = None;
        self.segments.clear();
        self.active = false;
        self.shared.position_ms.store(0, Relaxed);
    }

    /// Discard everything queued for the sound card.
    fn flush(&mut self) {
        self.out.clear();
        self.out_at = 0;
        let want = self.shared.flush.fetch_add(1, AcqRel).wrapping_add(1);
        let begin = Instant::now();
        while self.shared.flushed.load(Acquire) != want && begin.elapsed() < Duration::from_secs(1) {
            thread::sleep(Duration::from_millis(1));
        }
        self.pushed = self.shared.consumed.load(Relaxed);
        // Dropping the converter's leftovers cannot fail for a rate it already accepted.
        let _ = self.conv.reset(self.conv.in_rate);
    }

    fn set_next(&mut self, r: Option<Request>) {
        let buffered = self.segments.get(1).map(|s| s.req.id);
        if buffered.is_some() && buffered == r.as_ref().map(|r| r.id) {
            return;
        }
        self.next = r;
        if buffered.is_some() {
            // The previous choice is already in the buffer: rejoin what is audible without it.
            self.segments.truncate(1);
            self.restart_audible(self.shared.position_ms.load(Relaxed) as f64 / 1000.0);
        }
    }

    /// Restart the song being heard from a given time. Its data is already in memory.
    fn restart_audible(&mut self, at: f64) {
        let Some(audible) = self.segments.front().map(|s| s.req.clone()) else { return };
        if let Some(s) = self.segments.get(1) {
            self.next = Some(s.req.clone());
        }
        self.halt();
        self.active = true;
        self.begin(audible, at);
    }

    fn begin(&mut self, req: Request, at: f64) {
        let mut error = anyhow!("nothing to play");
        for i in 0..req.song.streams.len() {
            let dl = self.cache.play(&req.song, i);
            let stop = Arc::new(AtomicBool::new(false));
            *self.shared.active.lock().unwrap() = Some((stop.clone(), dl.clone()));
            match Decoder::open(dl, stop.clone()) {
                Ok(mut d) => {
                    if at > 0.0 {
                        d.start_at(at);
                    }
                    self.cur = Some(d);
                    let id = req.id;
                    self.segments.push_back(Segment {
                        req,
                        first_frame: self.pushed + (self.out.len() - self.out_at) as u64 / 2,
                        offset_ms: (at * 1000.0) as u64,
                    });
                    if self.segments.len() == 1 {
                        let _ = self.events.send(Event::Started(id));
                    }
                    return;
                }
                Err(_) if stop.load(Relaxed) => {
                    // Interrupted by a skip; its command is already on the way.
                    self.active = false;
                    return;
                }
                Err(e) => error = e,
            }
        }
        let _ = self.events.send(Event::Failed(req.id, error.to_string()));
    }

    fn track_position(&mut self) {
        let consumed = self.shared.consumed.load(Relaxed);
        while self.segments.get(1).is_some_and(|s| consumed >= s.first_frame) {
            self.segments.pop_front();
            let _ = self.events.send(Event::Started(self.segments[0].req.id));
        }
        if let Some(s) = self.segments.front() {
            let ms = consumed.saturating_sub(s.first_frame) * 1000 / self.rate as u64;
            self.shared.position_ms.store(s.offset_ms + ms, Relaxed);
        }
    }

    /// Do one piece of work. Returns false when there is nothing to do right now.
    fn step(&mut self) -> bool {
        if self.out_at < self.out.len() {
            let n = self.ring.slots().min(self.out.len() - self.out_at) & !1;
            if n == 0 {
                return false;
            }
            if let Ok(chunk) = self.ring.write_chunk_uninit(n) {
                chunk.fill_from_iter(self.out[self.out_at..].iter().copied());
            }
            self.out_at += n;
            self.pushed += n as u64 / 2;
            return true;
        }
        self.out.clear();
        self.out_at = 0;
        if let Some(d) = &mut self.cur {
            let mut block = vec![];
            let result = d.next(&mut block);
            if d.stop.load(Relaxed) {
                self.cur = None;
                self.active = false;
                return true;
            }
            match result {
                Ok(true) => {
                    if let Err(e) = self.conv.push(d.rate, &block, &mut self.out) {
                        let _ = self.events.send(Event::Notice(e.to_string()));
                        self.cur = None;
                    }
                }
                Ok(false) => self.cur = None,
                Err(e) => {
                    let _ = self.events.send(Event::Notice(format!("Song cut short: {e}")));
                    self.cur = None;
                }
            }
            return true;
        }
        if let Some(r) = self.next.take() {
            self.begin(r, 0.0);
            return true;
        }
        if self.conv.frames_in > 0 {
            if self.conv.finish(&mut self.out).is_err() {
                self.out.clear();
            }
            return true;
        }
        if self.shared.consumed.load(Relaxed) >= self.pushed {
            self.active = false;
            if !self.segments.is_empty() {
                self.segments.clear();
                let _ = self.events.send(Event::Finished);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plex::Stream;
    use std::{f64::consts::TAU, io::Read, net::TcpListener};

    fn wav(samples: impl Iterator<Item = i16>) -> Vec<u8> {
        let data: Vec<u8> = samples.flat_map(|s| [s, s]).flat_map(i16::to_le_bytes).collect();
        let mut w = b"RIFF".to_vec();
        w.extend((36 + data.len() as u32).to_le_bytes());
        w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        w.extend(44100u32.to_le_bytes());
        w.extend((44100u32 * 4).to_le_bytes());
        w.extend(b"\x04\0\x10\0data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        w
    }

    #[test]
    fn sound_card_blocks_leave_time_for_slow_computers() {
        let range = |min, max| SupportedBufferSize::Range { min, max };
        assert_eq!(block_size(48000, 170, &range(256, 16384)), Some(4096));
        assert_eq!(block_size(44100, 170, &range(256, 16384)), Some(4096));
        assert_eq!(block_size(48000, 340, &range(256, 16384)), Some(8192));
        assert_eq!(block_size(96000, 170, &range(256, 16384)), Some(8192));
        assert_eq!(block_size(48000, 170, &range(64, 1024)), Some(1024));
        assert_eq!(block_size(48000, 170, &SupportedBufferSize::Unknown), None);
    }

    /// Two halves of one tone, downloaded, decoded and converted, must come out as one tone.
    #[test]
    fn songs_join_without_a_gap() {
        const HALF: usize = 44100;
        let tone = |n: usize| ((n as f64 * 440.0 * TAU / 44100.0).sin() * 16000.0) as i16;
        let files = [wav((0..HALF).map(tone)), wav((HALF..2 * HALF).map(tone))];
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        thread::spawn(move || {
            for c in server.incoming() {
                let mut c = c.unwrap();
                let mut head = vec![];
                while !head.ends_with(b"\r\n\r\n") {
                    let mut b = [0];
                    c.read_exact(&mut b).unwrap();
                    head.push(b[0]);
                }
                let body = &files[(head[5] - b'0') as usize];
                let h = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = c.write_all(h.as_bytes()).and_then(|_| c.write_all(body));
            }
        });
        let cache = Cache::new(1 << 20);
        let (mut conv, mut out) = (Converter::new(48000), vec![]);
        for i in 0..2 {
            let url = format!("http://{addr}/{i}");
            let stream = Stream { url, headers: vec![], ext: Some("wav".into()) };
            let song = Wanted { key: i.to_string(), streams: vec![stream] };
            let mut d = Decoder::open(cache.play(&song, 0), Default::default()).unwrap();
            let mut block = vec![];
            while d.next(&mut block).unwrap() {}
            assert_eq!(block.len(), HALF * 2);
            conv.push(d.rate, &block, &mut out).unwrap();
        }
        conv.finish(&mut out).unwrap();
        assert_eq!(out.len(), 96000 * 2);
        // In a pure tone every sample follows from its neighbours, so a jump or gap stands out.
        let left: Vec<f64> = out.iter().step_by(2).map(|&s| s as f64).collect();
        let k = 2.0 * (440.0 * TAU / 48000.0).cos();
        let middle = &left[2000..94000];
        let worst = middle.windows(3).map(|w| (w[0] + w[2] - k * w[1]).abs()).fold(0.0, f64::max);
        let peak = middle.iter().fold(0.0f64, |m, s| m.max(s.abs()));
        assert!(worst < 0.001, "discontinuity of {worst}");
        assert!((peak - 16000.0 / 32768.0).abs() < 0.01, "level {peak}");
    }
}
