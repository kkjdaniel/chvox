//! The speech models: too big to ship inside the program, so fetched once on first start.
use crate::download::{Remote, agent, fetch};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// The voice model, which `vox` loads.
pub const VOICE: &str = "voxtream3-q8_0.gguf";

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
const MODELS: [Remote; 6] = [
    Remote {
        name: "silero_vad.onnx",
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
        size: 643_854,
        sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    },
    Remote {
        name: "tokens.txt",
        url: parakeet!("tokens.txt"),
        size: 9_384,
        sha256: "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
    },
    Remote {
        name: "joiner.int8.onnx",
        url: parakeet!("joiner.int8.onnx"),
        size: 1_739_080,
        sha256: "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428",
    },
    Remote {
        name: "decoder.int8.onnx",
        url: parakeet!("decoder.int8.onnx"),
        size: 7_257_753,
        sha256: "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41",
    },
    Remote {
        name: "encoder.int8.onnx",
        url: parakeet!("encoder.int8.onnx"),
        size: 652_282_309,
        sha256: "92a10bd9c23936ea0566c29f963bc57c2a5df4261b6a8921c39abea66557ca8b",
    },
    Remote {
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
    let model = |m: &Remote| match complete(folder, m) {
        true => m.size,
        false => size(&format!("{}.part", m.name)).min(m.size),
    };
    MODELS.iter().map(model).sum()
}

pub fn folder() -> PathBuf {
    crate::settings::plain_folder().join("models")
}

fn complete(folder: &Path, model: &Remote) -> bool {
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
