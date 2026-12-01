//! Native build steps:
//!
//! - Android: its USB video stack is libuvc (vendored in `third_party/libuvc`)
//!   with a small C layer of ours, on top of the libusb that the `libusb1-sys`
//!   crate builds from source.
//! - Windows: the program file gets its icon, if a resource compiler is at hand.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("android") => android_usb_video(),
        Ok("windows") => windows_icon(),
        _ => {}
    }
}

fn android_usb_video() {
    // `libusb1-sys` (links = "usb-1.0") tells its dependents where libusb.h is.
    let libusb_include = std::env::vars()
        .find(|(key, _)| key.starts_with("DEP_USB") && key.ends_with("_INCLUDE"))
        .map(|(_, value)| value)
        .expect("libusb1-sys with the `vendored` feature provides the libusb headers");

    let uvc = "third_party/libuvc";
    let shim = "src/capture/uvc_shim.c";
    let mut build = cc::Build::new();
    for name in ["ctrl.c", "ctrl-gen.c", "device.c", "diag.c", "frame.c", "init.c", "misc.c", "stream.c"] {
        let file = format!("{uvc}/src/{name}");
        println!("cargo:rerun-if-changed={file}");
        build.file(file);
    }
    println!("cargo:rerun-if-changed={shim}");
    build
        .file(shim)
        .include(format!("{uvc}/include"))
        .include(libusb_include)
        // Third-party code: its warnings are not ours to fix.
        .warnings(false)
        .compile("fpvuvc");
}

/// Compiles `assets/icon/show-me.rc` into an object and links it into the
/// program, so Explorer shows the icon. The window and taskbar icon do not
/// depend on this (the app sets them itself), so without a resource compiler
/// the build goes on and only warns.
///
/// Looked for, in this order: `SHOWME_WINDRES`, `x86_64-w64-mingw32-windres`,
/// `llvm-windres` and `windres` on the PATH, and the one in the Android NDK.
fn windows_icon() {
    let icon_dir = Path::new("assets/icon");
    println!("cargo:rerun-if-changed=assets/icon/show-me.rc");
    println!("cargo:rerun-if-changed=assets/icon/show-me.ico");
    println!("cargo:rerun-if-env-changed=SHOWME_WINDRES");

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(tool) = std::env::var_os("SHOWME_WINDRES").filter(|t| !t.is_empty()) {
        candidates.push(tool.into());
    }
    candidates.extend(["x86_64-w64-mingw32-windres", "llvm-windres", "windres"].map(PathBuf::from));
    if let Some(ndk) = std::env::var_os("ANDROID_NDK_HOME") {
        candidates.push(Path::new(&ndk).join("toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-windres"));
    }

    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("show-me-icon.o");
    // LLVM's tool wants to be told the target and has no preprocessor of its
    // own at hand; GNU's knows its target and does not take that option.
    let styles: [&[&str]; 2] = [&["--target=x86_64-w64-mingw32", "--no-preprocess"], &[]];
    for tool in candidates {
        for style in styles {
            let result = Command::new(&tool)
                .current_dir(icon_dir)
                .args(style)
                .args(["-i", "show-me.rc", "-O", "coff", "-o"])
                .arg(&out)
                .output();
            if result.is_ok_and(|done| done.status.success()) && out.is_file() {
                println!("cargo:rustc-link-arg-bins={}", out.display());
                return;
            }
        }
    }
    println!("cargo:warning=no Windows resource compiler found: the program file gets no icon");
}
