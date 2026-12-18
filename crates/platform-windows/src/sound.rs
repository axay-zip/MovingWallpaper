//! Sound for one display, kept in step with the picture.
//!
//! The sound track is read by a second reader and played through Windows'
//! shared audio output on a thread of its own. Its clock counts on across
//! loops; at normal speed the picture follows it (see
//! `engine::pacing::SoundPacer`), as people notice sound that is off far
//! sooner than a picture that is.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use engine::Display;
use engine::settings::{Settings, Spread};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::{GUID, HSTRING};

use crate::source::{Failure, Result};
use crate::video::MediaRuntime;

const AUDIO_STREAM: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
const ALL_STREAMS: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const SECOND: i64 = 10_000_000;
/// What Windows keeps queued: long enough for a busy moment, short enough
/// that a pause is heard at once.
const BUFFER: i64 = 2_000_000;
/// How often the queue is topped up.
const TICK: Duration = Duration::from_millis(10);
/// How long opening may take before the picture goes on without sound.
const OPEN_LIMIT: Duration = Duration::from_secs(2);
/// After the sound device is gone, how often another one is looked for.
const RETRY: Duration = Duration::from_millis(500);
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// The display whose wallpaper is heard, or `None` when it is silent. Only
/// one display ever plays sound: the chosen one, or the primary one when
/// none is chosen or the chosen one is not connected. When one picture is
/// spread over all displays, it is the primary display's wallpaper.
pub fn choose_sound(displays: &[Display], s: &Settings) -> Option<String> {
    let primary = displays.iter().find(|d| d.primary).or(displays.first())?;
    let chosen = s
        .sound_display
        .as_ref()
        .filter(|id| displays.iter().any(|d| &d.id == *id));
    let display = match (s.spread, chosen) {
        (Spread::Span, _) | (_, None) => &primary.id,
        (_, Some(id)) => id,
    };
    let wallpaper = s
        .assigned
        .get(&primary.id)
        .filter(|_| s.spread == Spread::Span);
    let wallpaper = wallpaper.or_else(|| s.assigned.get(display))?;
    let w = s.library.iter().find(|w| w.id == *wallpaper)?;
    (w.volume > 0.0 && w.volume.is_finite()).then(|| display.clone())
}

/// Where the clock stood when the sound thread last looked.
#[derive(Clone, Copy)]
struct Stamp {
    /// 100-nanosecond units since the start of the file, across loops.
    position: i64,
    /// The performance counter then, in 100-nanosecond units.
    at: i64,
    running: bool,
}

struct Shared {
    volume: AtomicU32,
    held: AtomicBool,
    stop: AtomicBool,
    /// `None` while no sound device plays it.
    stamp: Mutex<Option<Stamp>>,
    /// One loop of the sound.
    length: AtomicI64,
}

/// A playing sound track. Dropping it stops it.
pub struct Sound {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

enum Opened {
    Ready,
    /// No sound track, no sound device, or nothing Windows can decode.
    Silent(String),
}

impl Sound {
    /// Starts playing the sound of `path` from `at` (100 ns units), at
    /// `volume` from 0 to 1. `None` when there is nothing to hear: a volume
    /// of 0, a file without sound, or no sound device. The picture plays on
    /// either way.
    pub fn open(path: &Path, at: i64, volume: f32) -> Result<Option<Sound>> {
        let volume = clamp_volume(volume);
        if volume == 0.0 {
            return Ok(None);
        }
        let shared = Arc::new(Shared {
            volume: AtomicU32::new(volume.to_bits()),
            held: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            stamp: Mutex::new(None),
            length: AtomicI64::new(0),
        });
        let (tx, rx) = mpsc::sync_channel(1);
        let (path, thread_shared) = (path.to_path_buf(), shared.clone());
        let thread = std::thread::Builder::new()
            .name("sound".into())
            .spawn(move || feed(&path, at.max(0), &thread_shared, &tx))
            .map_err(|_| Failure::new("The sound could not be started"))?;
        let sound = Sound {
            shared,
            thread: Some(thread),
        };
        match rx.recv_timeout(OPEN_LIMIT) {
            Ok(Opened::Ready) => Ok(Some(sound)),
            Ok(Opened::Silent(why)) => {
                tracing::info!("no sound: {why}");
                Ok(None)
            }
            Err(_) => {
                tracing::warn!("the sound took too long to start; the picture plays without it");
                Ok(None)
            }
        }
    }

    pub fn set_volume(&self, volume: f32) {
        let volume = clamp_volume(volume);
        self.shared
            .volume
            .store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn hold(&self) {
        self.shared.held.store(true, Ordering::Relaxed);
    }

    pub fn resume(&self) {
        self.shared.held.store(false, Ordering::Relaxed);
    }

    /// The time in the file being heard now, counting on across loops. `None`
    /// while no sound device plays it.
    pub fn clock(&self) -> Option<i64> {
        let stamp = (*self.shared.stamp.lock().unwrap_or_else(|e| e.into_inner()))?;
        Some(if stamp.running {
            stamp.position + (performance_now() - stamp.at).max(0)
        } else {
            stamp.position
        })
    }

    /// One loop of the sound, in 100-nanosecond units.
    pub fn loop_length(&self) -> i64 {
        self.shared.length.load(Ordering::Relaxed)
    }
}

impl Drop for Sound {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn clamp_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The performance counter in 100-nanosecond units, as `IAudioClock` gives it.
fn performance_now() -> i64 {
    let (mut count, mut frequency) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    if frequency <= 0 {
        return 0;
    }
    (i128::from(count) * i128::from(SECOND) / i128::from(frequency)) as i64
}

/// Decoded sound, as 32-bit float samples, interleaved.
struct Track {
    reader: IMFSourceReader,
    channels: u32,
    rate: u32,
    waiting: Vec<f32>,
    /// Samples of `waiting` already given out.
    used: usize,
    /// Frames since the start of this loop, and whether a loop has ended.
    frames_in_loop: u64,
    looped: bool,
}

impl Track {
    fn open(path: &Path, at: i64) -> std::result::Result<Track, String> {
        let plain = |e: windows::core::Error| Failure::from(e).text;
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).map_err(plain)?;
            reader
                .SetStreamSelection(ALL_STREAMS, false)
                .map_err(plain)?;
            if reader.SetStreamSelection(AUDIO_STREAM, true).is_err() {
                return Err("the file has no sound".into());
            }
            let native = reader
                .GetNativeMediaType(AUDIO_STREAM, 0)
                .map_err(|_| "the file has no sound".to_string())?;
            let rate = native
                .GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
                .map_err(plain)?;
            // Two channels where the decoder can mix down to them.
            let float = |channels: Option<u32>| -> windows::core::Result<()> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
                if let Some(c) = channels {
                    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, c)?;
                }
                reader.SetCurrentMediaType(AUDIO_STREAM, None, &t)
            };
            float(Some(2))
                .or_else(|_| float(None))
                .map_err(|_| "Windows cannot decode this sound".to_string())?;
            let current = reader.GetCurrentMediaType(AUDIO_STREAM).map_err(plain)?;
            let channels = current
                .GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
                .map_err(plain)?;
            if channels == 0 || rate == 0 {
                return Err("the sound has no channels".into());
            }
            if at > 0 {
                let position =
                    windows::Win32::System::Com::StructuredStorage::PROPVARIANT::from(at);
                let _ = reader.SetCurrentPosition(&GUID::zeroed(), &position);
            }
            Ok(Track {
                reader,
                channels,
                rate,
                waiting: Vec::new(),
                used: 0,
                frames_in_loop: 0,
                looped: false,
            })
        }
    }

    fn duration(&self) -> Option<i64> {
        let source = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
        let value = unsafe {
            self.reader
                .GetPresentationAttribute(source, &MF_PD_DURATION)
        }
        .ok()?;
        u64::try_from(&value)
            .ok()
            .and_then(|d| i64::try_from(d).ok())
    }

    /// Fills `out` with whole frames, looping at the end of the file. Returns
    /// the length of a loop once one has ended.
    fn fill(&mut self, out: &mut [f32]) -> windows::core::Result<Option<i64>> {
        let mut written = 0;
        let mut ended_loop = None;
        let mut empty_reads = 0;
        while written < out.len() {
            if self.used >= self.waiting.len() {
                match self.read()? {
                    Some(true) => empty_reads = 0,
                    Some(false) => {
                        // The end: from the start again, without a gap.
                        if !self.looped || ended_loop.is_none() {
                            let frames = self.frames_in_loop;
                            ended_loop = Some(frames as i64 * SECOND / i64::from(self.rate));
                        }
                        self.looped = true;
                        self.frames_in_loop = 0;
                        let zero =
                            windows::Win32::System::Com::StructuredStorage::PROPVARIANT::from(0i64);
                        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &zero)? };
                        empty_reads += 1;
                        if empty_reads > 2 {
                            // A file with no sound in it: silence.
                            out[written..].fill(0.0);
                            return Ok(ended_loop);
                        }
                        continue;
                    }
                    None => continue,
                }
            }
            let take = (out.len() - written).min(self.waiting.len() - self.used);
            out[written..written + take]
                .copy_from_slice(&self.waiting[self.used..self.used + take]);
            self.used += take;
            written += take;
            self.frames_in_loop += (take / self.channels as usize) as u64;
        }
        Ok(ended_loop.filter(|l| *l > 0))
    }

    /// Reads the next block. `Some(false)` at the end of the file, `None` for
    /// a read that gave nothing.
    fn read(&mut self) -> windows::core::Result<Option<bool>> {
        let (mut flags, mut sample) = (0u32, None);
        unsafe {
            self.reader.ReadSample(
                AUDIO_STREAM,
                0,
                None,
                Some(&mut flags),
                None,
                Some(&mut sample),
            )?;
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(Some(false));
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        unsafe {
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0u32);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            let count = length as usize / 4;
            self.waiting.clear();
            // SAFETY: the locked buffer holds `length` bytes of f32 samples.
            let samples = std::slice::from_raw_parts(data.cast::<f32>(), count);
            // Only whole frames.
            let whole = count - count % self.channels as usize;
            self.waiting.extend_from_slice(&samples[..whole]);
            buffer.Unlock()?;
        }
        self.used = 0;
        Ok(Some(true))
    }
}

/// Windows' shared audio output for one stream.
struct Output {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    volume: ISimpleAudioVolume,
    frames: u32,
    frequency: u64,
    running: bool,
}

impl Output {
    fn open(channels: u32, rate: u32) -> windows::core::Result<Output> {
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let block = (channels * 4) as u16;
            let format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
                nChannels: channels as u16,
                nSamplesPerSec: rate,
                nAvgBytesPerSec: rate * u32::from(block),
                nBlockAlign: block,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            // Windows converts the rate and channels to the device's own.
            let flags =
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, &format, None)?;
            let frames = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            let clock: IAudioClock = client.GetService()?;
            let volume: ISimpleAudioVolume = client.GetService()?;
            let frequency = clock.GetFrequency()?.max(1);
            Ok(Output {
                client,
                render,
                clock,
                volume,
                frames,
                frequency,
                running: false,
            })
        }
    }

    /// Played so far, in 100-nanosecond units, and the counter then.
    fn played(&self) -> windows::core::Result<(i64, i64)> {
        let (mut position, mut at) = (0u64, 0u64);
        unsafe { self.clock.GetPosition(&mut position, Some(&mut at))? };
        let played = (u128::from(position) * SECOND as u128 / u128::from(self.frequency)) as i64;
        Ok((played, at as i64))
    }

    /// Tops the queue up from `track`.
    fn top_up(
        &self,
        track: &mut Track,
        scratch: &mut Vec<f32>,
    ) -> windows::core::Result<Option<i64>> {
        let free = unsafe { self.frames - self.client.GetCurrentPadding()? };
        if free == 0 {
            return Ok(None);
        }
        scratch.resize(free as usize * track.channels as usize, 0.0);
        let looped = track.fill(scratch)?;
        unsafe {
            let data = self.render.GetBuffer(free)?;
            // SAFETY: Windows gave room for `free` frames of the format given.
            std::ptr::copy_nonoverlapping(scratch.as_ptr(), data.cast::<f32>(), scratch.len());
            self.render.ReleaseBuffer(free, 0)?;
        }
        Ok(looped)
    }

    fn set_running(&mut self, on: bool) -> windows::core::Result<()> {
        if on != self.running {
            unsafe {
                if on {
                    self.client.Start()?;
                } else {
                    self.client.Stop()?;
                }
            }
            self.running = on;
        }
        Ok(())
    }
}

/// The sound thread: reads, plays and keeps the clock until told to stop.
fn feed(path: &Path, at: i64, shared: &Shared, opened: &SyncSender<Opened>) {
    let _runtime = match MediaRuntime::start() {
        Ok(r) => r,
        Err(e) => {
            let _ = opened.send(Opened::Silent(Failure::from(e).text));
            return;
        }
    };
    let mut track = match Track::open(path, at) {
        Ok(t) => t,
        Err(why) => {
            let _ = opened.send(Opened::Silent(why));
            return;
        }
    };
    if let Some(length) = track.duration() {
        shared.length.store(length, Ordering::Relaxed);
    }
    let mut output = match Output::open(track.channels, track.rate) {
        Ok(o) => Some(o),
        Err(e) => {
            let _ = opened.send(Opened::Silent(format!("no sound device: {e}")));
            return;
        }
    };
    // Where the clock stood when the current output started.
    let mut offset = at;
    let mut volume = f32::NAN;
    let mut scratch = Vec::new();
    let mut ready = Some(opened.clone());
    let mut last_played = 0;
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        let Some(out) = output.as_mut() else {
            // Looking for a sound device again.
            std::thread::sleep(RETRY);
            match Output::open(track.channels, track.rate) {
                Ok(o) => {
                    output = Some(o);
                    volume = f32::NAN;
                }
                Err(_) => continue,
            }
            continue;
        };
        let step = (|| -> windows::core::Result<()> {
            let wanted = f32::from_bits(shared.volume.load(Ordering::Relaxed));
            if wanted != volume {
                unsafe { out.volume.SetMasterVolume(wanted, &GUID::zeroed())? };
                volume = wanted;
            }
            if let Some(length) = out.top_up(&mut track, &mut scratch)? {
                shared.length.store(length, Ordering::Relaxed);
            }
            out.set_running(!shared.held.load(Ordering::Relaxed))?;
            let (played, stamped) = out.played()?;
            last_played = played;
            *shared.stamp.lock().unwrap_or_else(|e| e.into_inner()) = Some(Stamp {
                position: offset + played,
                at: stamped,
                running: out.running,
            });
            Ok(())
        })();
        match step {
            Ok(()) => {
                if let Some(tx) = ready.take() {
                    let _ = tx.send(Opened::Ready);
                }
            }
            Err(e) => {
                // Unplugged, or the default device changed. What was queued
                // is lost; the clock goes on from what was heard.
                tracing::info!("the sound device went away: {e}");
                offset += last_played;
                last_played = 0;
                output = None;
                *shared.stamp.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if let Some(tx) = ready.take() {
                    let _ = tx.send(Opened::Silent(format!("the sound device failed: {e}")));
                    return;
                }
            }
        }
        std::thread::sleep(TICK);
    }
    if let Some(out) = output.as_mut() {
        let _ = out.set_running(false);
    }
}

#[cfg(test)]
mod tests;
