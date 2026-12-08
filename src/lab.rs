//! Stream lab (cargo feature `lab`): pushes a prepared clip through the
//! app's own streaming path — the frame queue, the pacer, the ffmpeg
//! arguments and the retry after a failure — so `tools/streamlab` can
//! measure delay and freezes behind an emulated network link.
//!
//! Every pushed frame is logged as `seq,clip_index,unix_seconds,dropped`,
//! and stream starts and failures as `#start,unix_seconds` and
//! `#fail,unix_seconds,message`.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail};

use crate::capture::{PixFmt, RawFrame};
use crate::ffmpeg::{Encoder, Output, Sink, SinkEvent, Spec, StreamShape, VideoIn};

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Splits concatenated JPEG files at each start-of-image marker.
fn split_mjpeg(data: &[u8]) -> Vec<Vec<u8>> {
    let mut starts: Vec<usize> =
        (0..data.len().saturating_sub(2)).filter(|&i| data[i] == 0xFF && data[i + 1] == 0xD8 && data[i + 2] == 0xFF).collect();
    starts.push(data.len());
    starts.windows(2).map(|w| data[w[0]..w[1]].to_vec()).collect()
}

struct Args {
    values: Vec<(String, String)>,
}

impl Args {
    fn parse() -> anyhow::Result<Args> {
        let raw: Vec<String> = std::env::args().skip(1).collect();
        let mut values = Vec::new();
        let mut i = 0;
        while i < raw.len() {
            let Some(key) = raw[i].strip_prefix("--") else { bail!("unexpected argument {}", raw[i]) };
            let value = raw.get(i + 1).with_context(|| format!("--{key} needs a value"))?;
            values.push((key.to_owned(), value.clone()));
            i += 2;
        }
        Ok(Args { values })
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.values.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn req(&self, key: &str) -> anyhow::Result<&str> {
        self.get(key).with_context(|| format!("--{key} is required"))
    }

    fn num<T: std::str::FromStr>(&self, key: &str, default: T) -> anyhow::Result<T> {
        match self.get(key) {
            None => Ok(default),
            Some(v) => v.parse().map_err(|_| anyhow::anyhow!("--{key}: bad value {v}")),
        }
    }
}

pub fn main() -> anyhow::Result<()> {
    let args = Args::parse()?;
    let fmt = match args.req("fmt")? {
        "mjpeg" => PixFmt::Mjpeg,
        "yuyv" => PixFmt::Yuyv,
        other => bail!("--fmt {other}: mjpeg or yuyv"),
    };
    let (width, height) = args
        .req("size")?
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        .context("--size WxH")?;
    let capture_fps: f64 = args.num("fps", 30.0)?;
    let stream_fps: u32 = args.num("stream-fps", capture_fps.round() as u32)?;
    let data = std::fs::read(args.req("clip")?).context("reading the clip")?;
    let clip: Vec<Vec<u8>> = match fmt.frame_bytes(width, height) {
        Some(n) => data.chunks_exact(n).map(<[u8]>::to_vec).collect(),
        None => split_mjpeg(&data),
    };
    if clip.is_empty() {
        bail!("the clip holds no frames");
    }

    let defaults = StreamShape::new(args.num("kbps", 4500)?);
    let preset: &'static str = Box::leak(args.get("preset").unwrap_or(defaults.preset).to_owned().into_boxed_str());
    let shape = StreamShape {
        kbps: defaults.kbps,
        max_height: args.num("max-height", defaults.max_height)?,
        max_fps: defaults.max_fps,
        keyframe_secs: args.num("keyframe", defaults.keyframe_secs)?,
        vbv_secs: args.num("vbv", defaults.vbv_secs)?,
        preset,
        audio_kbps: args.num("audio-kbps", defaults.audio_kbps)?,
        input_queue: args.num("input-queue", defaults.input_queue)?,
        app_queue: args.num("app-queue", defaults.app_queue)?,
        send_buffer: args.num("sndbuf", defaults.send_buffer)?,
        stall_timeout_secs: args.num("stall-timeout", defaults.stall_timeout_secs)?,
        wallclock: args.num("wallclock", 0u8)? == 1,
        denoise: args.num("denoise", 0u8)? == 1,
    };
    let encoder = Encoder::from_config(args.get("encoder").unwrap_or("x264")).context("--encoder")?;
    let spec = Spec {
        video: VideoIn { fmt, width, height, fps: (stream_fps, 1) },
        audio: None,
        encoder,
        output: Output::Stream { url: args.req("url")?.to_owned(), shape },
    };
    let ffmpeg = PathBuf::from(args.get("ffmpeg").unwrap_or("ffmpeg"));
    let seconds: f64 = args.num("seconds", 60.0)?;
    let retry_secs: f64 = args.num("retry", 5.0)?;
    let mut log = std::io::BufWriter::new(std::fs::File::create(args.req("log")?)?);

    let (events_tx, events_rx) = crossbeam_channel::unbounded::<SinkEvent>();
    let start = Instant::now();
    let mut sink: Option<Sink> = None;
    let mut retry_at = start;
    let mut finishing = Vec::new();
    let mut seq: u64 = 0;
    let mut dropped_before: u64 = 0;
    let period = Duration::from_secs_f64(1.0 / capture_fps);

    while start.elapsed().as_secs_f64() < seconds {
        let due = start + period * seq as u32;
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            std::thread::sleep(wait);
        }
        for event in events_rx.try_iter() {
            if let SinkEvent::Failed { message, .. } = event {
                writeln!(log, "#fail,{:.6},{}", unix_now(), message.replace(',', ";"))?;
            }
        }
        if sink.as_ref().is_some_and(|s| !s.alive()) {
            let old = sink.take().unwrap();
            dropped_before += old.dropped();
            finishing.push(old.finish());
            retry_at = Instant::now() + Duration::from_secs_f64(retry_secs);
            writeln!(log, "#down,{:.6}", unix_now())?;
        }
        if sink.is_none() && Instant::now() >= retry_at {
            sink = Some(Sink::spawn(&ffmpeg, spec.clone(), events_tx.clone())?);
            writeln!(log, "#start,{:.6}", unix_now())?;
        }
        let index = (seq % clip.len() as u64) as usize;
        let frame = Arc::new(RawFrame {
            fmt,
            width,
            height,
            data: clip[index].clone(),
            ts: Instant::now(),
            generation: 1,
        });
        let now = unix_now();
        if let Some(s) = &sink {
            s.push(&frame);
        }
        let dropped = dropped_before + sink.as_ref().map_or(0, |s| s.dropped());
        writeln!(log, "{seq},{index},{now:.6},{dropped}")?;
        seq += 1;
    }
    if let Some(s) = sink.take() {
        finishing.push(s.finish());
    }
    writeln!(log, "#end,{:.6}", unix_now())?;
    log.flush()?;
    for handle in finishing {
        let _ = handle.join();
    }
    Ok(())
}
