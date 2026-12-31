# What Chvox is made with

Chvox's own code is under the **[GNU AGPL 3.0](LICENSE)**. Its voice model Storyteller is not: see below. The finished app also contains the parts below, each under its
own licence. Its complete source is this repository, plus the exact sources named in
[`app/voice/engine/CMakeLists.txt`](app/voice/engine/CMakeLists.txt), which the build downloads.

## Inside the app

| | Licence |
|---|---|
| [eSpeak NG](https://github.com/espeak-ng/espeak-ng) 1.52.0, turns words into sounds | [GPL 3.0](licenses/GPL-3.0.txt) or later |
| [audio.cpp](https://github.com/0xShug0/audio.cpp), runs the voice, with [our changes](app/voice/engine/chvox.patch) | [Apache 2.0](licenses/Apache-2.0.txt) |
| [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), runs speech recognition | Apache 2.0 |
| [Symphonia](https://github.com/pdeljanov/Symphonia), reads the recordings that people add as voices | [MPL 2.0](https://www.mozilla.org/MPL/2.0/) |
| [GPUI](https://gpui.rs), draws the windows | Apache 2.0 |
| [Gabarito](app/fonts/Gabarito-OFL.txt) and [Figtree](app/fonts/Figtree-OFL.txt), the typefaces | SIL Open Font License 1.1 |
| [Phosphor Icons](https://phosphoricons.com) 2.1.1, the [icons](app/icons), also on the website | [MIT](licenses/Phosphor-MIT.txt) |
| Lists of [common](app/core/src/common.txt) and [well known](app/core/src/known.txt) words from [SCOWL](http://wordlist.aspell.net) 2020.12.07, which tell real words from misheard names | [Its own](licenses/SCOWL.txt), like MIT |
| Recordings of six speakers from the [CSTR VCTK Corpus](https://doi.org/10.7488/ds/2645), University of Edinburgh, cut and cleaned up, which the voices are modelled on | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |

The other Rust libraries are listed in [`app/Cargo.lock`](app/Cargo.lock), each under its own open source licence.

## Downloaded by the app when it first starts

| | Licence |
|---|---|
| [VoXtream3](https://huggingface.co/herimor/voxtream3) by Nikita Torgashov, the voice, [converted for audio.cpp](https://huggingface.co/audio-cpp/audio.cpp-gguf) | [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/): **not for commercial use** |
| [Parakeet TDT-CTC 110M](https://huggingface.co/nvidia/parakeet-tdt_ctc-110m) by NVIDIA, the light speech recognition, converted for sherpa-onnx | CC BY 4.0 |
| [Parakeet TDT 0.6B v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) by NVIDIA, the full speech recognition, converted for sherpa-onnx | CC BY 4.0 |
| [Silero VAD](https://github.com/snakers4/silero-vad), notices when someone speaks | MIT |

And if you choose the voice model Storyteller:

| | Licence |
|---|---|
| Storyteller itself, made for Chvox | [Its own](licenses/Storyteller.txt), all rights reserved: free to use in Chvox, also for speech that you earn money from, but **not open source** |
| [ContentVec](https://github.com/auspicious3000/contentvec), which hears what you say for it, in the same file | [MIT](licenses/ContentVec-MIT.txt) |
| [Vocos](https://github.com/gemelo-ai/vocos), which turns what it makes into sound, in the same file | [MIT](licenses/Vocos-MIT.txt) |
| [Hi-Fi TTS](https://www.openslr.org/109/) by NVIDIA, from LibriVox: the recordings of one reader that its voice was learnt from, and a piece of them that plays in the app | CC BY 4.0 |
| [CSTR VCTK Corpus](https://doi.org/10.7488/ds/2645), University of Edinburgh, which it learnt how different people speak from | CC BY 4.0 |

Chvox is not made or endorsed by any of them, or by VB-Audio, whose VB-CABLE it works with.
