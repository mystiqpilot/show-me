# nokhwa-bindings-windows (vendored)

Source: crates.io `nokhwa-bindings-windows` 0.4.6 (https://github.com/l1npengtul/nokhwa),
Apache License 2.0: `LICENSE`. Used through `[patch.crates-io]` in the top `Cargo.toml`;
Windows builds only.

One change, in `src/lib.rs` (`raw_bytes`): when Media Foundation's source reader hands back
no sample with its error or end-of-stream flag set, as it does when the camera is unplugged,
the read returns an error instead of asking again for ever. Nothing else is changed.
