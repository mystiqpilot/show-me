//! The window's graphics device on Windows: which adapters to try, in what
//! order, and what to tell the user when none of them can draw.
//!
//! Left to itself, eframe picks one adapter and configures the window's
//! surface with it before any of Show Me's code runs. When that fails (a
//! virtual machine without a graphics card, a session that cannot present),
//! wgpu's default error handler panics while the window is still hidden, and
//! the program ends without a word. Here Show Me opens the device itself,
//! watches it for errors until the app is created, and when eframe could not
//! set the window up on it, tries the next adapter: the one eframe would have
//! taken first, then the other graphics cards, then software rendering
//! (WARP), then OpenGL. When none works, a message box says so and why.
//!
//! On Linux eframe's own setup stays: it passes the display handle and checks
//! adapters against the window's surface, which OpenGL on Wayland and
//! computers with two graphics cards need. The knobs below take this path
//! there too, for tests:
//!
//! - `SHOWME_GPU=software` tries only software renderers (WARP on Windows,
//!   lavapipe or llvmpipe on Linux); `SHOWME_GPU=auto` is the normal order.
//! - `SHOWME_GPU_FAIL=<n>` makes the first `n` devices tried fail when the
//!   window's surface is configured (`all`: every one), to test the fallback
//!   and the message.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eframe::{egui_wgpu, wgpu};

use crate::i18n::tr;

/// Whether Show Me sets up the window's graphics itself (see the module).
pub fn own_setup() -> bool {
    cfg!(windows) || std::env::var_os("SHOWME_GPU").is_some() || std::env::var_os("SHOWME_GPU_FAIL").is_some()
}

fn software_only() -> bool {
    match std::env::var("SHOWME_GPU").as_deref() {
        Ok("software") => true,
        Ok("" | "auto") | Err(_) => false,
        Ok(other) => {
            log::warn!("SHOWME_GPU={other} is not known (software or auto); using auto");
            false
        }
    }
}

/// How many devices the test knob makes fail.
fn failing() -> usize {
    match std::env::var("SHOWME_GPU_FAIL").as_deref() {
        Ok("all") => usize::MAX,
        Ok(n) => n.trim().parse().unwrap_or(0),
        Err(_) => 0,
    }
}

/// What the order of trying looks at in an adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Kind {
    backend: wgpu::Backend,
    device_type: wgpu::DeviceType,
}

/// wgpu's own preference between device types (`wgpu-core`'s
/// `request_adapter`), so the first adapter here is the one eframe takes.
fn preference(device_type: wgpu::DeviceType, low_power: bool) -> u8 {
    use wgpu::DeviceType::*;
    match device_type {
        DiscreteGpu if low_power => 2,
        IntegratedGpu if low_power => 1,
        DiscreteGpu => 1,
        IntegratedGpu => 2,
        Other => 3,
        VirtualGpu => 4,
        Cpu => 5,
    }
}

/// The order to try adapters in, as indices into `kinds` (which is in wgpu's
/// enumeration order: Vulkan, DirectX 12, OpenGL).
///
/// First the adapter eframe would have taken, so a computer that draws today
/// keeps what it has; then the other graphics cards; then software rendering
/// (WARP); OpenGL last. Each sort is stable: within a group wgpu's order
/// stays. With `software`, only the software renderers.
fn rank(kinds: &[Kind], power: wgpu::PowerPreference, software: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..kinds.len()).collect();
    if power != wgpu::PowerPreference::None {
        let low_power = power == wgpu::PowerPreference::LowPower;
        order.sort_by_key(|&i| preference(kinds[i].device_type, low_power));
    }
    if software {
        order.retain(|&i| kinds[i].device_type == wgpu::DeviceType::Cpu);
    }
    let first = order.first().copied();
    order.sort_by_key(|&i| {
        let kind = kinds[i];
        if Some(i) == first {
            0
        } else if kind.backend == wgpu::Backend::Gl {
            3
        } else if kind.device_type == wgpu::DeviceType::Cpu {
            2
        } else {
            1
        }
    });
    order
}

/// What happened on one device while eframe set the window up.
#[derive(Default)]
pub struct Watch {
    errors: Mutex<Vec<String>>,
    started: AtomicBool,
}

impl Watch {
    fn record(&self, error: wgpu::Error) {
        let mut errors = self.errors.lock().unwrap_or_else(PoisonError::into_inner);
        if self.started.load(Ordering::SeqCst) {
            drop(errors);
            // Once the app runs, an error ends it as wgpu's own handler
            // would: what Show Me always did. (Going on would leave the
            // window frozen while ffmpeg keeps recording.)
            log::error!("Handling wgpu errors as fatal by default");
            panic!("wgpu error: {error}\n");
        }
        log::warn!("graphics: {}", one_line(&error.to_string()));
        errors.push(error.to_string());
    }

    /// For the app creator: what went wrong while eframe set the window up,
    /// or Ok, and from then on errors end the program.
    pub fn start(&self) -> Result<(), String> {
        let errors = self.errors.lock().unwrap_or_else(PoisonError::into_inner);
        if !errors.is_empty() {
            return Err(errors.iter().map(|e| one_line(e)).collect::<Vec<_>>().join("; "));
        }
        self.started.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn started(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }
}

/// The adapters of this computer in the order to try them.
pub struct Gpus {
    instance: wgpu::Instance,
    adapters: Vec<wgpu::Adapter>,
    fail: usize,
}

impl Gpus {
    /// Backends, instance flags and power preference as eframe reads them,
    /// `WGPU_BACKEND` and `WGPU_POWER_PREF` included.
    pub fn find() -> Gpus {
        let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY | wgpu::Backends::GL);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::from_build_config().with_env(),
            backend_options: wgpu::BackendOptions::from_env_or_default(),
            memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
            display: None,
        });
        let found = pollster::block_on(instance.enumerate_adapters(backends));
        let kinds: Vec<Kind> = found
            .iter()
            .map(|adapter| {
                let info = adapter.get_info();
                Kind { backend: info.backend, device_type: info.device_type }
            })
            .collect();
        let power = wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::HighPerformance);
        let adapters: Vec<wgpu::Adapter> =
            rank(&kinds, power, software_only()).into_iter().map(|i| found[i].clone()).collect();
        for (i, adapter) in adapters.iter().enumerate() {
            log::info!("graphics adapter {}: {}", i + 1, label(adapter));
        }
        Gpus { instance, adapters, fail: failing() }
    }

    pub fn len(&self) -> usize {
        self.adapters.len()
    }

    pub fn label(&self, index: usize) -> String {
        label(&self.adapters[index])
    }

    /// A device on the adapter at `index` with Show Me's error handler on it,
    /// for eframe to use as it is.
    pub fn open(&self, index: usize) -> Result<(egui_wgpu::WgpuSetup, Arc<Watch>), String> {
        let adapter = &self.adapters[index];
        let base = if adapter.get_info().backend == wgpu::Backend::Gl {
            wgpu::Limits::downlevel_webgl2_defaults()
        } else {
            wgpu::Limits::default()
        };
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("show-me window"),
            required_limits: wgpu::Limits {
                // As eframe asks, for windows on 4K screens. The test knob
                // asks for so little that the window's surface cannot be
                // configured, as on a computer where presenting fails.
                max_texture_dimension_2d: if index < self.fail { 256 } else { 8192 },
                ..base
            },
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor)).map_err(|e| one_line(&e.to_string()))?;
        let watch = Arc::new(Watch::default());
        let seen = Arc::clone(&watch);
        // Before eframe touches the device: its first use is configuring the
        // window's surface, and without a handler an error there panics.
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| seen.record(error)));
        let setup = egui_wgpu::WgpuSetupExisting { instance: self.instance.clone(), adapter: adapter.clone(), device, queue };
        Ok((egui_wgpu::WgpuSetup::Existing(setup), watch))
    }
}

fn label(adapter: &wgpu::Adapter) -> String {
    let info = adapter.get_info();
    let backend = match info.backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Dx12 => "DirectX 12",
        wgpu::Backend::Gl => "OpenGL",
        wgpu::Backend::Metal => "Metal",
        other => other.to_str(),
    };
    let software = if info.device_type == wgpu::DeviceType::Cpu { ", software" } else { "" };
    format!("{} ({backend}{software})", info.name.trim())
}

/// Whether another adapter might do better after this error of `run_native`
/// (the app was not created yet).
pub fn worth_another(error: &eframe::Error) -> bool {
    matches!(error, eframe::Error::AppCreation(_) | eframe::Error::Wgpu(_))
}

/// An error on one line and not too long, for the log and the message box.
pub fn one_line(text: &str) -> String {
    let mut line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 400 {
        line = line.chars().take(400).collect::<String>() + "…";
    }
    line
}

/// Tells the user that no adapter could draw the window, and why; the
/// program then ends with exit code 1.
pub fn give_up(tried: &[String]) -> eframe::Error {
    let mut text = format!(
        "{}\n\n{}",
        tr("Show Me cannot show its window: no graphics adapter could draw it."),
        tr("Show Me needs DirectX 12, Vulkan or OpenGL 3.3, and a desktop to show the window on (a remote shell has none).")
    );
    if tried.is_empty() {
        text += &format!("\n\n{}", tr("No graphics adapter was found."));
    } else {
        text += &format!("\n\n{}", tr("What was tried:"));
        for line in tried {
            text += &format!("\n• {line}");
        }
    }
    log::error!("{}", one_line(&text));
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Show Me")
        .set_description(&text)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
    eframe::Error::AppCreation("no graphics adapter could draw the window".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::Backend::{Dx12, Gl, Vulkan};
    use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other};
    use wgpu::PowerPreference::{HighPerformance, LowPower};

    fn kinds(list: &[(wgpu::Backend, wgpu::DeviceType)]) -> Vec<Kind> {
        list.iter().map(|&(backend, device_type)| Kind { backend, device_type }).collect()
    }

    #[test]
    fn a_graphics_card_keeps_its_place_then_warp_then_opengl() {
        // As wgpu lists them: Vulkan, DirectX 12 (the card, then WARP), OpenGL.
        let list = kinds(&[(Vulkan, DiscreteGpu), (Dx12, DiscreteGpu), (Dx12, Cpu), (Gl, Other)]);
        assert_eq!(rank(&list, HighPerformance, false), [0, 1, 2, 3]);
    }

    #[test]
    fn a_laptop_starts_on_the_card_eframe_picks() {
        let list = kinds(&[
            (Vulkan, IntegratedGpu),
            (Vulkan, DiscreteGpu),
            (Dx12, IntegratedGpu),
            (Dx12, DiscreteGpu),
            (Dx12, Cpu),
            (Gl, IntegratedGpu),
        ]);
        assert_eq!(rank(&list, HighPerformance, false), [1, 3, 0, 2, 4, 5]);
        assert_eq!(rank(&list, LowPower, false), [0, 2, 1, 3, 4, 5]);
    }

    #[test]
    fn opengl_only_card_stays_first_before_warp() {
        // An old card without DirectX 12 feature level 11 or Vulkan: eframe
        // takes its OpenGL over WARP today, and so does Show Me.
        let list = kinds(&[(Dx12, Cpu), (Gl, Other)]);
        assert_eq!(rank(&list, HighPerformance, false), [1, 0]);
    }

    #[test]
    fn a_machine_without_a_card_has_warp_only() {
        assert_eq!(rank(&kinds(&[(Dx12, Cpu)]), HighPerformance, false), [0]);
        assert!(rank(&[], HighPerformance, false).is_empty());
    }

    #[test]
    fn software_keeps_only_software_renderers() {
        let list = kinds(&[(Vulkan, DiscreteGpu), (Vulkan, Cpu), (Dx12, DiscreteGpu), (Dx12, Cpu), (Gl, Cpu)]);
        assert_eq!(rank(&list, HighPerformance, true), [1, 3, 4]);
        assert!(rank(&kinds(&[(Vulkan, DiscreteGpu)]), HighPerformance, true).is_empty());
    }

    #[test]
    fn errors_before_the_start_refuse_it_and_later_ones_are_fatal() {
        let watch = Watch::default();
        assert!(watch.start().is_ok());
        assert!(watch.started());

        let watch = Watch::default();
        watch.errors.lock().unwrap().push("Validation Error\n\nCaused by:\n  In Surface::configure".into());
        assert_eq!(watch.start().unwrap_err(), "Validation Error Caused by: In Surface::configure");
        assert!(!watch.started());
    }

    #[test]
    fn long_errors_are_cut() {
        let long = "x ".repeat(500);
        assert_eq!(one_line(&long).chars().count(), 401);
    }
}
