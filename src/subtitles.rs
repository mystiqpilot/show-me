//! The OSD as a subtitle file next to each recording: `<name>.ass`, which
//! video players (VLC, mpv, MPC-HC, PotPlayer, …) open with the video by
//! themselves, and which can be switched off there like any subtitle.
//!
//! The badges are vector drawings in the template's shape and colours, and
//! the callsign's letters are drawn as outlines too, so they look right
//! without the font installed. The clock is text in the badge font (another
//! bold font where that is missing), one line per second.
//!
//! The file is written as the recording goes, by a thread of its own, so it
//! is complete up to the last second even after a crash.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use egui::{Pos2, Rect, vec2};

use crate::config::Overlay;
use crate::osd;
use crate::overlay::{self, Badge};

/// Stops the writer when dropped.
pub struct Writer {
    _stop: Sender<()>,
}

/// Starts writing the OSD of a recording that begins now, for frames of
/// `width` x `height`. `None` when the OSD has nothing to show.
pub fn start(path: PathBuf, overlay: Overlay, width: usize, height: usize) -> Option<Writer> {
    let started = Instant::now();
    let wall = chrono::Local::now().naive_local();
    if overlay::items(&overlay, wall).is_empty() || overlay::scale(height as f32, &overlay).is_none() {
        return None;
    }
    let (stop, stopped) = bounded::<()>(0);
    let spawned = std::thread::Builder::new()
        .name("subtitles".into())
        .spawn(move || {
            if let Err(e) = run(&path, &overlay, width, height, started, wall, stopped) {
                log::warn!("subtitle file {}: {e}", path.display());
            }
        });
    spawned.ok().map(|_| Writer { _stop: stop })
}

fn run(
    path: &PathBuf,
    overlay: &Overlay,
    width: usize,
    height: usize,
    started: Instant,
    wall: chrono::NaiveDateTime,
    stopped: Receiver<()>,
) -> std::io::Result<()> {
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    file.write_all(header(width, height).as_bytes())?;
    let picture = Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32));
    let k = overlay::scale(height as f32, overlay).unwrap_or(1.0);
    let px = overlay::font_px(k);

    // The callsign stays for the whole file.
    let callsign = overlay.text.trim();
    if let Some(shaped) = osd::shape(callsign, px) {
        let badge = overlay::place(picture, overlay.position, overlay, k, shaped.ink_left, shaped.ink_width, 0.0);
        let mut events = badge_events(&badge, 0.0, END);
        events.push_str(&event(
            2,
            0.0,
            END,
            &format!(
                "{{\\an7\\pos(0,0)\\p3\\bord0\\shad0\\1c&H{}&}}{}",
                bgr(badge.text_color),
                osd::ass_path(&shaped.path, badge.text_origin.x, badge.text_origin.y)
            ),
        ));
        file.write_all(events.as_bytes())?;
    }
    file.flush()?;

    let Some(format) = overlay.clock.format() else {
        let _ = stopped.recv();
        return Ok(());
    };
    let metrics = osd::win_metrics();
    // From one change of the wall clock's second to the next.
    let mut from = 0.0f64;
    let mut to = 1.0 - wall.and_utc().timestamp_subsec_millis() as f64 / 1000.0;
    loop {
        let shown = wall + chrono::Duration::milliseconds((from * 1000.0).round() as i64);
        // The text at the start of a second: the second the interval belongs to.
        let shown = if from == 0.0 { wall } else { shown };
        let text = shown.format(format).to_string();
        if let Some(shaped) = osd::shape(&text, px) {
            let box_width = osd::shape(&overlay::sizing_text(&text), px).map_or(0.0, |s| s.ink_width);
            let badge = overlay::place(
                picture,
                overlay.clock_position,
                overlay,
                k,
                shaped.ink_left,
                shaped.ink_width,
                box_width,
            );
            let mut events = badge_events(&badge, from, to);
            events.push_str(&event(2, from, to, &clock_text(&badge, &text, px, metrics)));
            file.write_all(events.as_bytes())?;
            file.flush()?;
        }
        from = to;
        to += 1.0;
        let wait = Duration::from_secs_f64(from).saturating_sub(started.elapsed());
        match stopped.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return Ok(()),
        }
    }
}

/// End of the events that last for the whole recording.
const END: f64 = 35999.99;

fn header(width: usize, height: usize) -> String {
    format!(
        "[Script Info]\n\
         ; The OSD of a Show Me recording\n\
         ScriptType: v4.00+\n\
         PlayResX: {width}\n\
         PlayResY: {height}\n\
         ScaledBorderAndShadow: yes\n\
         WrapStyle: 2\n\
         YCbCr Matrix: None\n\
         \n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, \
         Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, \
         Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: OSD,Fira Sans ExtraBold,40,&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,\
         -1,0,0,0,100,100,0,0,1,0,0,7,0,0,0,1\n\
         \n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    )
}

/// `H:MM:SS.cc`
fn time(seconds: f64) -> String {
    let cs = (seconds.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

fn event(layer: u8, from: f64, to: f64, text: &str) -> String {
    format!("Dialogue: {layer},{},{},OSD,,0,0,0,,{text}\n", time(from), time(to))
}

/// ASS colours are blue, green, red.
fn bgr([r, g, b]: [u8; 3]) -> String {
    format!("{b:02X}{g:02X}{r:02X}")
}

/// The badge's background and border as two vector shapes.
fn badge_events(badge: &Badge, from: f64, to: f64) -> String {
    let [r, g, b, a] = badge.fill;
    let mut out = String::new();
    let fill = osd::ass_path(&osd::rounded_rect(badge.area, 0.0, badge.radius, false), 0.0, 0.0);
    out.push_str(&event(
        0,
        from,
        to,
        &format!("{{\\an7\\pos(0,0)\\p3\\bord0\\shad0\\1c&H{}&\\1a&H{:02X}&}}{fill}", bgr([r, g, b]), 255 - a),
    ));
    if badge.border > 0.0 {
        let outer = osd::rounded_rect(badge.area, 0.0, badge.radius, false);
        let inner = osd::rounded_rect(badge.area, badge.border, badge.radius - badge.border, true);
        let ring = format!("{} {}", osd::ass_path(&outer, 0.0, 0.0), osd::ass_path(&inner, 0.0, 0.0));
        out.push_str(&event(
            1,
            from,
            to,
            &format!("{{\\an7\\pos(0,0)\\p3\\bord0\\shad0\\1c&H{}&}}{ring}", bgr(badge.border_color)),
        ));
    }
    out
}

/// The clock as text whose baseline lands where the badge wants it, for a
/// player that has the badge font. Players size text by the font's Windows
/// line height and place it by its Windows ascent.
fn clock_text(badge: &Badge, text: &str, px: f32, metrics: Option<(f32, f32, f32)>) -> String {
    let (ascent, descent, upem) = metrics.unwrap_or((1000.0, 300.0, 1000.0));
    let size = px * (ascent + descent) / upem;
    let top = badge.text_origin.y - ascent * px / upem;
    let mut out = String::new();
    let _ = write!(
        out,
        "{{\\an7\\pos({:.1},{:.1})\\fnFira Sans ExtraBold\\b1\\fs{:.1}\\bord0\\shad0\\1c&H{}&}}{}",
        badge.text_origin.x,
        top,
        size,
        bgr(badge.text_color),
        text
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Clock;

    #[test]
    fn times_are_written_as_ass_wants_them() {
        assert_eq!(time(0.0), "0:00:00.00");
        assert_eq!(time(61.234), "0:01:01.23");
        assert_eq!(time(3725.5), "1:02:05.50");
        assert_eq!(bgr([0x11, 0x22, 0x33]), "332211");
    }

    #[test]
    fn a_recording_gets_its_badge_and_clock_lines() {
        let dir = std::env::temp_dir().join(format!("showme-subs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("flight.ass");
        let overlay = Overlay { text: "Тест 07".into(), clock: Clock::Time, ..Overlay::default() };
        let writer = start(path.clone(), overlay, 1280, 720).expect("something to show");
        std::thread::sleep(Duration::from_millis(1300));
        drop(writer);
        std::thread::sleep(Duration::from_millis(100));
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("PlayResX: 1280\nPlayResY: 720"), "{text}");
        let lines: Vec<&str> = text.lines().filter(|l| l.starts_with("Dialogue:")).collect();
        // Callsign: background, border, letters; then each second of clock:
        // background, border, text.
        assert!(lines.len() >= 3 + 6, "{}", lines.len());
        assert!(lines[2].starts_with("Dialogue: 2,0:00:00.00,9:59:59.99,") && lines[2].contains("\\p3"));
        assert!(lines[5].contains("\\fnFira Sans ExtraBold"), "{}", lines[5]);
        assert!(lines.iter().any(|l| l.contains("&H0000FF&")), "red border");
    }

    #[test]
    fn nothing_to_show_writes_no_file() {
        let path = std::env::temp_dir().join("showme-never.ass");
        assert!(start(path.clone(), Overlay::default(), 1280, 720).is_none());
        assert!(!path.exists());
    }
}
