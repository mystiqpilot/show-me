//! Where a model's files come from: a `.onnx` file, a folder, or a model id
//! on the Hugging Face Hub (`owner/name`), whose files are fetched once into
//! a cache and used from there afterwards, also without a network.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::model::Files;

const HUB: &str = "https://huggingface.co";

/// How far a download is: the file, bytes so far, bytes in all (0 if unknown).
pub type Progress<'a> = &'a mut dyn FnMut(&str, u64, u64);

/// The folder models are kept in.
pub fn cache() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    let base = crate::config::Config::path()?.parent()?.to_path_buf();
    #[cfg(not(target_os = "android"))]
    let base = dirs::cache_dir()?.join("show-me");
    Some(base.join("models"))
}

/// Whether `text` looks like a Hub id: `owner/name` of letters, digits, `-`, `_`, `.`.
pub fn is_hub_id(text: &str) -> bool {
    let ok = |s: &str| !s.is_empty() && s != "." && s != ".." && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    matches!(text.split('/').collect::<Vec<_>>()[..], [owner, name] if ok(owner) && ok(name))
}

/// The files of `model` (a path or a Hub id); `file` names the `.onnx` in a
/// folder or repository when it should not be the usual one.
pub fn resolve(model: &str, file: &str, progress: Progress) -> Result<Files, String> {
    let model = model.trim();
    let path = Path::new(model);
    if path.is_file() {
        return Ok(beside(path.to_path_buf()));
    }
    if path.is_dir() {
        let onnx = pick(&list_folder(path), file).ok_or_else(|| format!("no .onnx file in {model}"))?;
        return Ok(beside(path.join(onnx)));
    }
    if !is_hub_id(model) {
        return Err(format!("{model}: no such file, and not a Hugging Face model id (owner/name)"));
    }
    let folder = cache().ok_or("no folder to keep models in")?.join(model.replace('/', "--"));
    match fetch(model, file, &folder, progress) {
        Ok(files) => Ok(files),
        // Offline: what was fetched before.
        Err(e) => {
            log::info!("detection: {e}; trying the copy fetched before");
            cached(&folder, file).ok_or(e)
        }
    }
}

/// A model file with the configuration that sits beside it, or one folder up
/// (the Hub's `onnx/model.onnx` layout).
fn beside(onnx: PathBuf) -> Files {
    let find = |name: &str| {
        let here = onnx.parent()?;
        [here.join(name), here.parent()?.join(name)].into_iter().find(|p| p.is_file())
    };
    Files { config: find("config.json"), preprocessor: find("preprocessor_config.json"), onnx }
}

fn list_folder(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for sub in ["", "onnx"] {
        if let Ok(entries) = std::fs::read_dir(folder.join(sub)) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                found.push(if sub.is_empty() { name } else { format!("{sub}/{name}") });
            }
        }
    }
    found
}

/// The `.onnx` to use among `files`: the one asked for, else the full
/// precision model, else the first.
fn pick(files: &[String], wanted: &str) -> Option<String> {
    let wanted = wanted.trim();
    if !wanted.is_empty() {
        return files.iter().find(|f| *f == wanted || f.ends_with(&format!("/{wanted}"))).cloned();
    }
    let mut onnx: Vec<&String> = files.iter().filter(|f| f.ends_with(".onnx")).collect();
    onnx.sort();
    ["onnx/model.onnx", "model.onnx"]
        .iter()
        .find_map(|usual| onnx.iter().find(|f| **f == usual))
        .or_else(|| onnx.first())
        .map(|f| (*f).clone())
}

fn cached(folder: &Path, file: &str) -> Option<Files> {
    let onnx = pick(&list_folder(folder), file)?;
    Some(beside(folder.join(onnx)))
}

// ring rather than aws-lc-rs: no CMake or NASM for the Windows and Android
// builds. rustls marks it as lacking post-quantum key exchange, which public
// model downloads do not need.
#[allow(deprecated)]
fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(20)))
        // A connection that stops sending fails instead of hanging: a model
        // fetched before is then used as it is.
        .timeout_per_read(Some(Duration::from_secs(30)))
        .user_agent(concat!("show-me/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

fn fetch(id: &str, file: &str, folder: &Path, progress: Progress) -> Result<Files, String> {
    let agent = agent();
    log::debug!("detection: asking the Hub about {id}");
    let info: Value = agent
        .get(&format!("{HUB}/api/models/{id}?blobs=true"))
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .call()
        .map_err(|e| format!("{id}: {e}"))?
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("{id}: {e}"))
        .and_then(|text| serde_json::from_str(&text).map_err(|e| format!("{id}: {e}")))?;
    let siblings: Vec<(String, u64)> = info
        .get("siblings")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|s| Some((s.get("rfilename")?.as_str()?.to_owned(), s.get("size").and_then(Value::as_u64).unwrap_or(0))))
                .collect()
        })
        .unwrap_or_default();
    log::debug!("detection: the Hub lists {} files of {id}", siblings.len());
    let names: Vec<String> = siblings.iter().map(|(n, _)| n.clone()).collect();
    let onnx = pick(&names, file).ok_or_else(|| {
        if file.trim().is_empty() {
            format!("{id} has no ONNX files; look for an ONNX copy of it (often named …-ONNX)")
        } else {
            format!("{id} has no file {file}")
        }
    })?;
    // Weights over 2 GB sit in a file of their own beside the model.
    let data = [format!("{onnx}_data"), format!("{onnx}.data")];
    let wanted: Vec<&(String, u64)> = siblings
        .iter()
        .filter(|(n, _)| n == "config.json" || n == "preprocessor_config.json" || *n == onnx || data.contains(n))
        .collect();
    for (name, size) in wanted {
        let path = folder.join(name);
        if path.metadata().is_ok_and(|m| *size == 0 || m.len() == *size) {
            continue;
        }
        download(&agent, &format!("{HUB}/{id}/resolve/main/{name}"), &path, name, *size, progress)?;
    }
    Ok(beside(folder.join(&onnx)))
}

fn download(agent: &ureq::Agent, url: &str, path: &Path, name: &str, size: u64, progress: Progress) -> Result<(), String> {
    let fail = |e: &dyn std::fmt::Display| format!("{name}: {e}");
    std::fs::create_dir_all(path.parent().ok_or("bad path")?).map_err(|e| fail(&e))?;
    let mut response = agent.get(url).call().map_err(|e| fail(&e))?;
    let total = response.body().content_length().unwrap_or(size);
    let mut reader = response.body_mut().with_config().limit(u64::MAX).reader();
    let part = path.with_extension("part");
    let mut out = std::fs::File::create(&part).map_err(|e| fail(&e))?;
    let mut buffer = vec![0u8; 1 << 16];
    let (mut done, mut told) = (0u64, Instant::now());
    progress(name, 0, total);
    loop {
        let n = reader.read(&mut buffer).map_err(|e| fail(&e))?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n]).map_err(|e| fail(&e))?;
        done += n as u64;
        if told.elapsed() > Duration::from_millis(200) {
            progress(name, done, total);
            told = Instant::now();
        }
    }
    out.flush().map_err(|e| fail(&e))?;
    drop(out);
    if total > 0 && done != total {
        return Err(fail(&format!("{done} of {total} bytes")));
    }
    std::fs::rename(&part, path).map_err(|e| fail(&e))?;
    progress(name, done, total);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_ids_and_paths_are_told_apart() {
        assert!(is_hub_id("onnx-community/rtdetr_v2_r18vd-ONNX"));
        assert!(!is_hub_id("model.onnx"));
        assert!(!is_hub_id("../models/x"));
        assert!(!is_hub_id("/opt/models/x"));
        assert!(!is_hub_id("a/b/c"));
    }

    #[test]
    fn the_usual_model_file_is_picked() {
        let files: Vec<String> =
            ["config.json", "onnx/model_fp16.onnx", "onnx/model.onnx", "onnx/model_int8.onnx"].map(String::from).into();
        assert_eq!(pick(&files, "").as_deref(), Some("onnx/model.onnx"));
        assert_eq!(pick(&files, "model_int8.onnx").as_deref(), Some("onnx/model_int8.onnx"));
        assert_eq!(pick(&files, "nothing.onnx"), None);
        assert_eq!(pick(&["a.onnx".into(), "b.onnx".into()], "").as_deref(), Some("a.onnx"));
    }
}
