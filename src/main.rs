//! FPV Recorder: a bare window that shows a UVC video source with as little
//! delay as possible and records it, one file per flight if wanted.

// No console window beside the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod capture;
mod config;
mod decode;
mod engine;
mod ffmpeg;
mod overlay;
mod signal;

use eframe::egui;
use eframe::wgpu::PresentMode;

/// Messages go to the terminal. `FPV_LOG=debug` also shows ffmpeg's output.
struct Logger(log::LevelFilter);

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= self.0 && metadata.target().starts_with("fpv_recorder")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {}", record.level().as_str().to_lowercase(), record.args());
        }
    }

    fn flush(&self) {}
}

fn init_logging() {
    let level = match std::env::var("FPV_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("warn") => log::LevelFilter::Warn,
        Ok("off") => log::LevelFilter::Off,
        _ => log::LevelFilter::Info,
    };
    let logger: &'static Logger = Box::leak(Box::new(Logger(level)));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(level);
    }
}

fn main() -> eframe::Result {
    init_logging();
    let config = config::Config::load();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FPV Recorder")
            .with_app_id("fpv-recorder")
            .with_inner_size([960.0, 540.0])
            .with_min_inner_size([320.0, 180.0]),
        wgpu_options: eframe::WgpuConfiguration {
            // Show each frame as soon as it is drawn instead of waiting for
            // the display's next refresh, and never queue more than one.
            surface: eframe::SurfaceConfig {
                present_mode: if config.vsync { PresentMode::AutoVsync } else { PresentMode::AutoNoVsync },
                desired_maximum_frame_latency: Some(1),
            },
            ..Default::default()
        },
        ..Default::default()
    };

    eframe::run_native(
        "FPV Recorder",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            overlay::install_font(&cc.egui_ctx);
            // Ctrl+C, a logout or `kill` close the window the normal way, so
            // an open recording is completed like on any other exit.
            let signal_ctx = cc.egui_ctx.clone();
            let _ = ctrlc::set_handler(move || {
                signal_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                signal_ctx.request_repaint();
            });
            let ctx = cc.egui_ctx.clone();
            let engine = engine::Engine::start(config, move || ctx.request_repaint());
            Ok(Box::new(app::App::new(engine)))
        }),
    )
}
