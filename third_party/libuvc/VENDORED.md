# libuvc (vendored)

Source: https://github.com/libuvc/libuvc, tag `v0.0.7`
(commit `68d07a00e11d1944e27b7295ee69673239c00b4b`), BSD licence: `LICENSE.txt`.

Only what the Android build needs is kept: `src/*.c` without the example, the test and the
JPEG decoder, and the headers. `include/libuvc/libuvc_config.h` is written by hand (upstream
generates it with CMake). Nothing else is changed. Built by `build.rs` for Android targets only.
