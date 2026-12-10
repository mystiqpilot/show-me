//! Windows: the Microsoft Visual C++ runtime that onnxruntime.dll needs
//! (vcruntime140, vcruntime140_1, msvcp140, msvcp140_1).
//!
//! The portable zip carries it in its `onnxruntime` folder, next to
//! onnxruntime.dll and not next to show-me.exe: Windows looks in a program's
//! own folder first, so copies there would stand in for the system's for
//! every library loaded into the program (graphics and camera drivers) and
//! into ffmpeg.exe (encoders), whether detection is used or not. Here they
//! are loaded only when detection starts, the four together: the system's
//! when they are at least as new as the bundled ones, else the bundled ones.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

/// In the order they depend on each other.
const DLLS: [&str; 4] = ["vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_1.dll"];

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// A DLL's file version, its four parts in one comparable number.
fn version(path: &Path) -> Option<u64> {
    let name = wide(path);
    // SAFETY: the buffers outlive the calls, and the pointer VerQueryValueW
    // returns points into `data`, checked for size before it is read.
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_ptr(), std::ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let root = [u16::from(b'\\'), 0];
        let (mut info, mut len) = (std::ptr::null_mut(), 0u32);
        if VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) == 0
            || info.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let fixed = std::ptr::read_unaligned(info as *const VS_FIXEDFILEINFO);
        Some((u64::from(fixed.dwFileVersionMS) << 32) | u64::from(fixed.dwFileVersionLS))
    }
}

fn shown(v: u64) -> String {
    format!("{}.{}.{}.{}", v >> 48, (v >> 32) & 0xffff, (v >> 16) & 0xffff, v & 0xffff)
}

/// The oldest of the four in `dir`, or None when one is missing.
fn oldest(dir: &Path) -> Option<u64> {
    DLLS.iter().map(|dll| version(&dir.join(dll))).collect::<Option<Vec<u64>>>()?.into_iter().min()
}

fn system_dir() -> Option<PathBuf> {
    let mut buffer = [0u16; 512];
    // SAFETY: the length passed is the buffer's.
    let n = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    (n > 0 && n < buffer.len()).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..n])))
}

/// Loads the four from `dir`, all or none. They stay loaded for the
/// program's life, as ONNX Runtime does.
fn load(dir: &Path) -> Result<(), String> {
    let mut loaded: Vec<HMODULE> = Vec::new();
    for dll in DLLS {
        let path = dir.join(dll);
        // SAFETY: a full path to a runtime library, which needs nothing
        // done before it is used.
        let module = unsafe { LoadLibraryExW(wide(&path).as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() {
            let error = std::io::Error::last_os_error();
            for module in loaded {
                // SAFETY: modules loaded just above, used by nothing yet.
                unsafe { FreeLibrary(module) };
            }
            return Err(format!("{}: {error}", path.display()));
        }
        loaded.push(module);
    }
    Ok(())
}

/// Before onnxruntime.dll in `dir` is loaded: its C++ runtime.
pub fn prepare(dir: &Path) {
    // Not bundled (the winget zip): Windows finds the installed one.
    let Some(bundled) = oldest(dir) else { return };
    // Already in the program, brought by a driver: ONNX Runtime gets that one.
    // SAFETY: only asks whether a module of that name is loaded.
    if DLLS.iter().any(|dll| unsafe { !GetModuleHandleW(wide(Path::new(dll)).as_ptr()).is_null() }) {
        log::info!("detection: the Visual C++ runtime was already loaded");
        return;
    }
    if let Some(system) = system_dir() {
        if let Some(installed) = oldest(&system).filter(|v| *v >= bundled) {
            match load(&system) {
                Ok(()) => {
                    log::info!("detection: the installed Visual C++ runtime {}", shown(installed));
                    return;
                }
                Err(e) => log::debug!("detection: {e}"),
            }
        }
    }
    match load(dir) {
        Ok(()) => log::info!("detection: the Visual C++ runtime {} from {}", shown(bundled), dir.display()),
        Err(e) => log::warn!("detection: {e}"),
    }
}
