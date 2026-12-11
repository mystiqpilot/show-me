//! The sound when detection finds something: the trigger (pure, tested
//! without a device), the tone (synthesised here) and its playback on a
//! thread of its own, so no other thread ever waits for the sound card.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// A class counts as new when it was not seen within this long (longer for
/// a slow model: see `Trigger::pace`).
pub const HOLD: Duration = Duration::from_secs(2);
/// The least time between two sounds.
pub const GAP: Duration = Duration::from_secs(4);

/// Decides when a new result is worth a sound.
#[derive(Default)]
pub struct Trigger {
    seen: HashMap<String, Instant>,
    last: Option<Instant>,
    /// Classes that appeared while the gap held the sound back: told once
    /// the gap has passed, if they are still in view.
    waiting: HashSet<String>,
    /// How long one detection takes.
    took: Duration,
}

impl Trigger {
    /// Tells how long one detection takes: a model slower than `HOLD` would
    /// otherwise make every result look new and sound every `GAP`.
    pub fn pace(&mut self, took: Duration) {
        self.took = took;
    }

    fn hold(&self) -> Duration {
        HOLD.max(3 * self.took)
    }

    /// `labels` are the classes of the shown boxes of a new result, already
    /// limited to the sounding ones by the caller or not (see `Settings`).
    /// True when something appeared (now, or during the gap and still in
    /// view) and the gap since the last sound passed.
    pub fn update<'a>(&mut self, now: Instant, labels: impl Iterator<Item = &'a str>) -> bool {
        let hold = self.hold();
        for label in labels {
            let key = label.to_lowercase();
            if self.seen.get(&key).is_none_or(|t| now.saturating_duration_since(*t) > hold) {
                self.waiting.insert(key.clone());
            }
            self.seen.insert(key, now);
        }
        self.seen.retain(|_, t| now.saturating_duration_since(*t) <= 10 * hold);
        let seen = &self.seen;
        self.waiting.retain(|k| seen.get(k).is_some_and(|t| now.saturating_duration_since(*t) <= hold));
        let allowed = self.last.is_none_or(|t| now.saturating_duration_since(t) >= GAP);
        if allowed && !self.waiting.is_empty() {
            self.last = Some(now);
            self.waiting.clear();
            true
        } else {
            false
        }
    }
}

/// Whether `label` may sound, given the comma-separated list (empty: all).
pub fn listed(list: &str, label: &str) -> bool {
    let mut any = false;
    for c in list.split(',').map(|c| c.trim()).filter(|c| !c.is_empty()) {
        any = true;
        if c.eq_ignore_ascii_case(label) {
            return true;
        }
    }
    !any
}

pub const RATE: u32 = 48_000;

/// Two sine notes (880 Hz 90 ms, 1320 Hz 140 ms), mono i16 at 48 kHz, soft
/// attack, exponential decay; `volume` 0..1 (peak about 0.8 of full scale at 1).
#[cfg_attr(target_os = "android", allow(dead_code))]
pub fn synth(volume: f32) -> Vec<i16> {
    let volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
    let amp = volume * 0.8 * 32767.0;
    let mut out = Vec::new();
    for (freq, ms) in [(880.0f32, 90u32), (1320.0, 140)] {
        let n = (RATE * ms / 1000) as usize;
        let attack = (RATE as f32 * 0.005) as usize;
        let tau = n as f32 / 3.0;
        for i in 0..n {
            let t = i as f32 / RATE as f32;
            let mut env = (-(i as f32) / tau).exp();
            if i < attack {
                env *= i as f32 / attack as f32;
            }
            // Fade the very end to zero, so the note does not stop with a click.
            let tail = n - i;
            if tail < 48 {
                env *= tail as f32 / 48.0;
            }
            let s = (2.0 * std::f32::consts::PI * freq * t).sin() * env * amp;
            out.push(s.round() as i16);
        }
    }
    out
}

/// A WAV file (PCM, mono, 16 bit) of `samples`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// Plays the chime on a thread of its own; a chime asked for while one is
/// still playing is dropped. Never blocks.
pub fn play(volume: f32) {
    use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
    use std::sync::OnceLock;
    static TX: OnceLock<SyncSender<f32>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = sync_channel::<f32>(1);
        let spawned = std::thread::Builder::new().name("chime".into()).spawn(move || {
            while let Ok(volume) = rx.recv() {
                sound(volume);
            }
        });
        if let Err(e) = spawned {
            log::info!("detection sound: no thread: {e}");
        }
        tx
    });
    if let Err(TrySendError::Full(_)) = tx.try_send(volume) {
        log::debug!("detection sound: dropped, one is still playing");
    }
}

#[cfg(windows)]
fn sound(volume: f32) {
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
    let wav = wav(&synth(volume));
    // SAFETY: with SND_MEMORY the pointer is the WAV image, valid for the whole synchronous call.
    unsafe {
        PlaySoundW(wav.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_SYNC | SND_NODEFAULT);
    }
}

#[cfg(target_os = "android")]
fn sound(volume: f32) {
    let percent = (volume.clamp(0.0, 1.0) * 100.0).round() as i32;
    crate::platform::play_chime(percent);
}

#[cfg(all(unix, not(target_os = "android")))]
fn sound(volume: f32) {
    use std::ffi::{c_char, c_int, c_long, c_uint, c_void, CString};
    use std::sync::OnceLock;
    type Open = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
    type Params = unsafe extern "C" fn(*mut c_void, c_int, c_uint, c_uint, c_uint, c_uint, c_uint) -> c_int;
    type Writei = unsafe extern "C" fn(*mut c_void, *const c_void, std::ffi::c_ulong) -> c_long;
    type Close1 = unsafe extern "C" fn(*mut c_void) -> c_int;
    type Recover = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
    struct Alsa {
        _lib: libloading::Library,
        open: Open,
        params: Params,
        writei: Writei,
        drain: Close1,
        close: Close1,
        recover: Recover,
    }
    static ALSA: OnceLock<Option<Alsa>> = OnceLock::new();
    let alsa = ALSA.get_or_init(|| unsafe {
        let load = || -> Result<Alsa, libloading::Error> {
            let lib = libloading::Library::new("libasound.so.2")?;
            Ok(Alsa {
                open: *lib.get::<Open>(b"snd_pcm_open\0")?,
                params: *lib.get::<Params>(b"snd_pcm_set_params\0")?,
                writei: *lib.get::<Writei>(b"snd_pcm_writei\0")?,
                drain: *lib.get::<Close1>(b"snd_pcm_drain\0")?,
                close: *lib.get::<Close1>(b"snd_pcm_close\0")?,
                recover: *lib.get::<Recover>(b"snd_pcm_recover\0")?,
                _lib: lib,
            })
        };
        match load() {
            Ok(a) => Some(a),
            Err(e) => {
                log::info!("detection sound: no ALSA ({e}), staying silent");
                None
            }
        }
    });
    let Some(a) = alsa else { return };
    let name = std::env::var("SHOWME_SOUND_DEVICE").ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "default".into());
    let Ok(name) = CString::new(name) else { return };
    let samples = synth(volume);
    // SAFETY: plain ALSA calls on a handle this function opens and closes.
    unsafe {
        let mut pcm: *mut c_void = std::ptr::null_mut();
        // SND_PCM_STREAM_PLAYBACK = 0, mode 0 (blocking).
        let r = (a.open)(&mut pcm, name.as_ptr(), 0, 0);
        if r < 0 || pcm.is_null() {
            log::info!("detection sound: cannot open audio device {name:?} ({r}), staying silent");
            return;
        }
        // S16_LE = 2, RW_INTERLEAVED = 3, 1 channel, soft resample, 100 ms latency.
        let r = (a.params)(pcm, 2, 3, 1, RATE, 1, 100_000);
        if r < 0 {
            log::info!("detection sound: audio device {name:?} refused the format ({r})");
            (a.close)(pcm);
            return;
        }
        let mut done = 0usize;
        let mut tries = 0;
        while done < samples.len() && tries < 20 {
            let w = (a.writei)(pcm, samples[done..].as_ptr().cast(), (samples.len() - done) as std::ffi::c_ulong);
            if w < 0 {
                tries += 1;
                if (a.recover)(pcm, w as c_int, 1) < 0 {
                    break;
                }
            } else {
                done += w as usize;
            }
        }
        (a.drain)(pcm);
        (a.close)(pcm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: &Instant, s: f32) -> Instant {
        *t + Duration::from_secs_f32(s)
    }

    #[test]
    fn appear_stay_leave_return() {
        let t = Instant::now();
        let mut tr = Trigger::default();
        assert!(!tr.update(t, std::iter::empty()));
        assert!(tr.update(at(&t, 0.1), ["person"].into_iter()));
        // stays in view: silent, also past the gap
        for i in 1..30 {
            assert!(!tr.update(at(&t, 0.1 + i as f32 * 0.5), ["person"].into_iter()));
        }
        // missing for a detection or two does not count as leaving
        assert!(!tr.update(at(&t, 15.1), std::iter::empty()));
        assert!(!tr.update(at(&t, 15.6), std::iter::empty()));
        assert!(!tr.update(at(&t, 16.1), ["person"].into_iter()));
        // gone for longer than HOLD, back, gap passed: sounds again
        assert!(!tr.update(at(&t, 17.0), std::iter::empty()));
        assert!(!tr.update(at(&t, 19.0), std::iter::empty()));
        assert!(tr.update(at(&t, 19.5), ["person"].into_iter()));
    }

    #[test]
    fn gap_and_new_class() {
        let t = Instant::now();
        let mut tr = Trigger::default();
        assert!(tr.update(t, ["person"].into_iter()));
        // a new class inside the gap waits for the gap to pass
        assert!(!tr.update(at(&t, 1.0), ["person", "car"].into_iter()));
        assert!(!tr.update(at(&t, 2.0), ["person", "car"].into_iter()));
        assert!(!tr.update(at(&t, 3.0), ["person", "car"].into_iter()));
        assert!(tr.update(at(&t, 4.0), ["person", "car"].into_iter()));
        // told once: silent while both stay
        for i in 9..=18 {
            assert!(!tr.update(at(&t, i as f32 * 0.5), ["person", "car"].into_iter()));
        }
        // a new class after the gap sounds at once
        assert!(tr.update(at(&t, 9.5), ["person", "car", "dog"].into_iter()));
    }

    #[test]
    fn a_slow_model_does_not_sound_again_for_the_same_things() {
        let t = Instant::now();
        let mut tr = Trigger::default();
        tr.pace(Duration::from_millis(2500));
        assert!(tr.update(t, ["person"].into_iter()));
        for i in 1..=8 {
            assert!(!tr.update(at(&t, i as f32 * 2.5), ["person"].into_iter()));
        }
    }

    #[test]
    fn a_class_gone_before_the_gap_passed_is_not_told() {
        let t = Instant::now();
        let mut tr = Trigger::default();
        assert!(tr.update(t, ["person"].into_iter()));
        assert!(!tr.update(at(&t, 0.5), ["person", "car"].into_iter()));
        // the car left at once and stays away past HOLD
        for i in 2..=10 {
            assert!(!tr.update(at(&t, i as f32 * 0.5), ["person"].into_iter()));
        }
    }

    #[test]
    fn case_insensitive_labels() {
        let t = Instant::now();
        let mut tr = Trigger::default();
        assert!(tr.update(t, ["Person"].into_iter()));
        assert!(!tr.update(at(&t, 1.0), ["person"].into_iter()));
        assert!(!tr.update(at(&t, 2.0), ["PERSON"].into_iter()));
    }

    #[test]
    fn list_filter() {
        assert!(listed("person, Car", "car"));
        assert!(listed("person, Car", "PERSON"));
        assert!(!listed("person, car", "cat"));
        assert!(listed("", "cat"));
        assert!(listed(" , ", "cat"));
    }

    #[test]
    fn synth_shape() {
        let s = synth(1.0);
        assert_eq!(s.len(), (48_000 * 90 / 1000 + 48_000 * 140 / 1000) as usize);
        let peak = s.iter().map(|v| v.unsigned_abs()).max().unwrap() as f32;
        assert!(peak <= 0.8 * 32767.0 + 1.0 && peak > 0.5 * 32767.0, "peak {peak}");
        assert!(s[0].abs() < 300 && s[s.len() - 1].abs() < 300);
        let half = synth(0.5).iter().map(|v| v.unsigned_abs()).max().unwrap() as f32;
        assert!((half - peak / 2.0).abs() < peak * 0.05);
        assert!(synth(0.0).iter().all(|v| *v == 0));
        assert_eq!(synth(5.0), synth(1.0));
    }

    #[test]
    fn wav_header() {
        let w = wav(&synth(0.6));
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + synth(0.6).len() * 2);
    }
}
