//! FPV Recorder: a bare window that shows a UVC video source with as little
//! delay as possible and records it, one file per flight if wanted.
//!
//! Desktop (Linux, Windows) starts in `desktop_main`, Android in
//! `android_main`; both end up in the same `eframe` app.

mod app;
mod capture;
mod config;
mod decode;
mod engine;
mod ffmpeg;
mod overlay;
mod platform;
mod signal;

use eframe::egui;
use eframe::wgpu::PresentMode;

use crate::config::Config;

fn log_level() -> log::LevelFilter {
    match std::env::var("FPV_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        Ok("warn") => log::LevelFilter::Warn,
        Ok("off") => log::LevelFilter::Off,
        _ => log::LevelFilter::Info,
    }
}

/// Show each frame as soon as it is drawn instead of waiting for the
/// display's next refresh, and never queue more than one.
fn graphics(config: &Config) -> eframe::WgpuConfiguration {
    eframe::WgpuConfiguration {
        surface: eframe::SurfaceConfig {
            present_mode: if config.vsync { PresentMode::AutoVsync } else { PresentMode::AutoNoVsync },
            desired_maximum_frame_latency: Some(1),
        },
        ..Default::default()
    }
}

fn create_app(cc: &eframe::CreationContext<'_>, config: Config) -> Box<dyn eframe::App> {
    cc.egui_ctx.set_theme(egui::Theme::Dark);
    overlay::install_font(&cc.egui_ctx);
    platform::adapt_style(&cc.egui_ctx);
    let ctx = cc.egui_ctx.clone();
    let engine = engine::Engine::start(config, move || ctx.request_repaint());
    Box::new(app::App::new(engine))
}

#[cfg(not(target_os = "android"))]
mod desktop {
    use super::*;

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

    pub fn main() -> eframe::Result {
        let level = log_level();
        let logger: &'static Logger = Box::leak(Box::new(Logger(level)));
        if log::set_logger(logger).is_ok() {
            log::set_max_level(level);
        }
        let config = Config::load();

        let options = eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_title("FPV Recorder")
                .with_app_id("fpv-recorder")
                .with_inner_size([960.0, 540.0])
                .with_min_inner_size([320.0, 180.0]),
            wgpu_options: graphics(&config),
            ..Default::default()
        };
        eframe::run_native(
            "FPV Recorder",
            options,
            Box::new(move |cc| {
                // Ctrl+C, a logout or `kill` close the window the normal way,
                // so an open recording is completed like on any other exit.
                let signal_ctx = cc.egui_ctx.clone();
                let _ = ctrlc::set_handler(move || {
                    signal_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    signal_ctx.request_repaint();
                });
                Ok(create_app(cc, config))
            }),
        )
    }
}

#[cfg(not(target_os = "android"))]
pub fn desktop_main() -> eframe::Result {
    desktop::main()
}

/// Called by the Android glue once the activity's native library is loaded.
/// The Java side (`MainActivity`) has by then put the app's folders and the
/// path of the bundled ffmpeg into the environment.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log_level())
            .with_tag("fpv")
            .with_filter(android_logger::FilterBuilder::new().parse("fpv_recorder").build()),
    );
    log::info!("starting");
    platform::android::init(&app);
    let config = Config::load();
    let options = eframe::NativeOptions {
        android_app: Some(app),
        wgpu_options: graphics(&config),
        ..Default::default()
    };
    if let Err(e) =
        eframe::run_native("FPV Recorder", options, Box::new(move |cc| Ok(create_app(cc, config))))
    {
        log::error!("the app stopped: {e}");
    }
}
