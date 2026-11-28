//! Only Android needs a native build step: its USB video stack is libuvc
//! (vendored in `third_party/libuvc`) with a small C layer of ours, on top of
//! the libusb that the `libusb1-sys` crate builds from source.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
        return;
    }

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
