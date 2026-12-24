//! The speech models: too big to ship inside the program, so fetched once on first start.
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// The voice model, which `vox` loads.
pub const VOICE: &str = "voxtream3-q8_0.gguf";

struct Model {
    name: &'static str,
    url: &'static str,
    size: u64,
    sha256: &'static str,
}

macro_rules! parakeet {
    ($file:literal) => {
        concat!(
            "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/resolve/",
            "84b478d541cdbf0c296a7ab5f1e20a6f8f998114/",
            $file
        )
    };
}

/// NVIDIA Parakeet TDT 0.6B v2 (CC-BY-4.0), the Silero speech detector, and VoXtream3 by Nikita
/// Torgashov (CC-BY-NC-4.0) as converted for audio.cpp. The checksums are those of the files the program was tuned with, so a changed or damaged download is refused.
const MODELS: [Model; 6] = [
    Model {
        name: "silero_vad.onnx",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
        size: 643_854,
        sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    },
    Model {
        name: "tokens.txt",
        url: parakeet!("tokens.txt"),
        size: 9_384,
        sha256: "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
    },
    Model {
        name: "joiner.int8.onnx",
        url: parakeet!("joiner.int8.onnx"),
        size: 1_739_080,
        sha256: "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428",
    },
    Model {
        name: "decoder.int8.onnx",
        url: parakeet!("decoder.int8.onnx"),
        size: 7_257_753,
        sha256: "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41",
    },
    Model {
        name: "encoder.int8.onnx",
        url: parakeet!("encoder.int8.onnx"),
        size: 652_282_309,
        sha256: "92a10bd9c23936ea0566c29f963bc57c2a5df4261b6a8921c39abea66557ca8b",
    },
    Model {
        name: VOICE,
        url: "https://huggingface.co/audio-cpp/audio.cpp-gguf/resolve/\
              11e3c47bb075d56ca5ecce2a71efd10a912188a9/VoXtream3-GGUF/voxtream3-q8_0.gguf",
        size: 876_675_936,
        sha256: "573e7cbc0d1820256a3ae36313ca15669745500113a6bfcd737bcfcb2aaaaaaf",
    },
];

/// Bytes in all the models together.
pub fn total() -> u64 {
    MODELS.iter().map(|m| m.size).sum()
}

/// What is being fetched once this many bytes are done.
pub fn fetching(done: u64) -> &'static str {
    match done + MODELS[MODELS.len() - 1].size < total() {
        true => "Speech recognition",
        false => "The voice",
    }
}

/// Bytes that are here already, from before.
pub fn have(folder: &Path) -> u64 {
    let size = |name: &str| fs::metadata(folder.join(name)).map_or(0, |m| m.len());
    let model = |m: &Model| match complete(folder, m) {
        true => m.size,
        false => size(&format!("{}.part", m.name)).min(m.size),
    };
    MODELS.iter().map(model).sum()
}

pub fn folder() -> PathBuf {
    crate::settings::plain_folder().join("models")
}

fn complete(folder: &Path, model: &Model) -> bool {
    fs::metadata(folder.join(model.name)).is_ok_and(|m| m.len() == model.size)
}

/// Files only get their final name once checked, so being there at full size is enough.
pub fn ready(folder: &Path) -> bool {
    MODELS.iter().all(|m| complete(folder, m))
}

/// Fetches whatever is missing, carrying on from where an interrupted download stopped.
pub fn download(folder: &Path, done: &AtomicU64) -> Result<(), String> {
    fs::create_dir_all(folder)
        .map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
    done.store(0, Relaxed);
    let agent = agent();
    for model in &MODELS {
        if complete(folder, model) {
            done.fetch_add(model.size, Relaxed);
        } else {
            fetch(&agent, folder, model, done)?;
        }
    }
    Ok(())
}

fn agent() -> ureq::Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .http_status_as_error(false)
        .user_agent("Chvox")
        .timeout_connect(Some(Duration::from_secs(10)))
        .build()
        .new_agent()
}

fn fetch(
    agent: &ureq::Agent,
    folder: &Path,
    model: &Model,
    done: &AtomicU64,
) -> Result<(), String> {
    let part = folder.join(format!("{}.part", model.name));
    let disk = |e: io::Error| format!("Could not save {}: {e}", model.name);
    let network =
        |e: &dyn std::fmt::Display| format!("The download stopped: {e}. Try again to carry on.");
    let before = done.load(Relaxed);

    let mut hash = Sha256::new();
    let mut have = 0;
    if let Ok(mut file) = File::open(&part) {
        have = io::copy(&mut file, &mut hash).map_err(disk)?;
        if have > model.size {
            (have, hash) = (0, Sha256::new());
        }
    }
    if have < model.size {
        let mut request = agent.get(model.url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let config = request
            .config()
            .timeout_per_read(Some(Duration::from_secs(30)));
        let reply = config.build().call().map_err(|e| network(&e))?;
        match reply.status().as_u16() {
            206 if have > 0 => {}
            200 => (have, hash) = (0, Sha256::new()), // the server is sending it all again
            status => return Err(network(&format!("the server answered {status}"))),
        }
        done.store(before + have, Relaxed);
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(have == 0)
            .open(&part)
            .map_err(disk)?;
        file.set_len(have).map_err(disk)?;
        io::Seek::seek(&mut file, io::SeekFrom::End(0)).map_err(disk)?;
        // One byte over the limit, so a reply that is too long is noticed rather than cut to fit.
        let mut reply = reply
            .into_body()
            .into_with_config()
            .limit(u64::MAX)
            .reader()
            .take(model.size - have + 1);
        let mut buffer = vec![0; 1 << 17];
        loop {
            let n = reply.read(&mut buffer).map_err(|e| network(&e))?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n]).map_err(disk)?;
            hash.update(&buffer[..n]);
            have += n as u64;
            done.store(before + have, Relaxed);
        }
        file.sync_all().map_err(disk)?;
    }
    if have < model.size {
        return Err(network(&"the connection was cut off"));
    }
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if found != model.sha256 {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "{} arrived damaged and was thrown away. Try again.",
            model.name
        ));
    }
    done.store(before + model.size, Relaxed); // also if all of it was here already, only not yet checked
    fs::rename(&part, folder.join(model.name)).map_err(disk)
}
