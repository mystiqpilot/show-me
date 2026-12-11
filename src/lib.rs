//! Show Me: a bare window that shows a UVC video source with as little
//! delay as possible and records it, one file per flight if wanted.
//!
//! Desktop (Linux, Windows) starts in `desktop_main`, Android in
//! `android_main`; both end up in the same `eframe` app.

mod analysis;
mod app;
mod capture;
mod chime;
mod chain;
mod config;
mod decode;
mod effect;
mod engine;
mod feed;
mod ffmpeg;
mod focus;
mod motion;
mod detect;
mod haze;
mod i18n;
mod images;
mod icons;
#[cfg(feature = "lab")]
pub mod lab;
mod look;
mod osd;
mod overlay;
mod platform;
mod shader;
mod signal;
mod subtitles;
#[cfg_attr(target_os = "android", allow(dead_code))]
mod titlebar;
mod zoom;

use eframe::egui;
use eframe::wgpu::PresentMode;

use crate::config::Config;

fn log_level() -> log::LevelFilter {
    match std::env::var("SHOWME_LOG").as_deref() {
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
    i18n::set(i18n::Lang::from_setting(&config.language));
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

    /// Messages go to the terminal. `SHOWME_LOG=debug` also shows ffmpeg's output.
    struct Logger(log::LevelFilter);

    impl log::Log for Logger {
        fn enabled(&self, metadata: &log::Metadata) -> bool {
            metadata.level() <= self.0 && metadata.target().starts_with("show_me")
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
            // The icon set here is what X11 and Windows show for the window
            // and in the task bar. Wayland takes it from the desktop entry
            // named like the app id (assets/linux/show-me.desktop).
            viewport: egui::ViewportBuilder::default()
                .with_title(titlebar::app_name())
                .with_decorations(!config.frameless)
                .with_window_level(if config.always_on_top {
                    egui::WindowLevel::AlwaysOnTop
                } else {
                    egui::WindowLevel::Normal
                })
                .with_app_id("show-me")
                .with_icon(
                    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/show-me-256.png"))
                        .expect("the built-in icon is a valid PNG"),
                )
                .with_inner_size([960.0, 540.0])
                .with_min_inner_size([320.0, 180.0]),
            wgpu_options: graphics(&config),
            ..Default::default()
        };
        eframe::run_native(
            "Show Me",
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
            .with_tag("showme")
            .with_filter(android_logger::FilterBuilder::new().parse("show_me").build()),
    );
    log::info!("starting");
    platform::android::init(&app);
    let config = Config::load();
    let options = eframe::NativeOptions {
        android_app: Some(app),
        wgpu_options: graphics(&config),
        ..Default::default()
    };
    if let Err(e) = eframe::run_native("Show Me", options, Box::new(move |cc| Ok(create_app(cc, config)))) {
        log::error!("the app stopped: {e}");
    }
}
