<p align="center">
  <a href="https://chvox.app/"><img src=".github/images/banner.png" alt="Chvox: change your voice in real time with AI" width="100%"></a>
</p>

**Chvox is a free, open source, real-time AI voice changer for Windows, Mac and Linux.**

Most voice changers alter the voice you have. Chvox speaks your words in a completely new one, accent and all. Pick one of its voices or add your own. It's easy to set up, runs on your own computer and works with Discord, games, D&D and streams.

<p>
  <a href="../../releases/latest/download/Chvox.exe"><img src=".github/images/get-windows.png" alt="Download for Windows" height="46"></a>&nbsp;
  <a href="../../releases/latest/download/Chvox.dmg"><img src=".github/images/get-mac.png" alt="Download for Mac" height="46"></a>&nbsp;
  <a href="../../releases/latest/download/Chvox-linux-x64"><img src=".github/images/get-linux.png" alt="Download for Linux" height="46"></a>
</p>

<p>
  <a href="https://chvox.app/setup/">How to set it up</a> ·
  <a href="../../releases">All versions</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/images/window-dark.png">
    <img src=".github/images/window-light.png" alt="The Chvox window: your voice flows in from the left, and the new one flows out to the right" width="600">
  </picture>
</p>

## Features

Chvox is speech to speech: you talk, and the AI says your words in your new voice, a moment behind you. It starts before you have finished your sentence and gets quieter or louder as you do. It says your "um"s and "hmm"s too, and leaves out laughs, so that people don't hear your own voice.

- Your voice is changed on your own computer. No third party processes it, and nothing is recorded unless you press record
- Works offline once the AI models have downloaded
- Free to use, with no subscription, no paid upgrades and no account
- Works in Discord, games, streaming software and any other app that lets you choose a microphone
- New, in beta: Storyteller, our own AI voice model. It follows how you say things, a split second behind you. Its voice options are limited so far, and you choose it in Settings
- Custom voices: clone one from a clear recording of at least 5 seconds, made in Chvox or elsewhere, which stays on your computer. Only add a voice that you have permission to use
- American, English, Indian, Irish, New Zealand and Scottish accents, which you can switch between at any time
- Make any voice higher or lower, with either voice model
- Press pause and people hear your normal voice
- Record your new voice, and your original one beside it if you like, to a folder you choose
- Adjustable microphone sensitivity, to keep out people talking in the background
- Your own dictionary, so that the standard voices get names and other unusual words right
- Updates install in one click

## What you need

- Windows, 64-bit Linux, or a Mac with Apple silicon and macOS 13.3 or newer
- About 2 GB of free graphics memory, and 1 to 1.5 GB of disk space for the AI models (0.4 GB more for Storyteller)
- English speech, as that is the only language it understands
- On Windows and Mac, a free virtual cable ([how to set it up](https://chvox.app/setup/)), unless you only want to record

Found a problem or have an idea? [Tell us](../../issues).

## Build it

You need [Rust](https://rustup.rs), CMake, Ninja, Git and a C++ compiler. On Windows and Linux you also need the Vulkan
headers and `glslc`. The voice engine is built once, in about two minutes, and then the app:

```sh
cd app
cmake -S voice/engine -B target/engine -G Ninja && cmake --build target/engine
cargo run --release
```

[`build.yml`](.github/workflows/build.yml) has the exact steps for each system.

## Licence

Copyright (c) 2026 kkjdaniel. Chvox is under the [GNU AGPL 3.0](LICENSE): you can use, change and share it, but if you
give anyone a version of it, or let people use your changed version over a network, you must give them its full source
code under the same licence. Versions up to 0.7.0 came out with Chvox's own code under the MIT licence.

The voice models are separate. The standard one, [VoXtream3](https://huggingface.co/herimor/voxtream3), is **not for
commercial use**. Our own, Storyteller, is not open source ([all rights reserved](licenses/Storyteller.txt)), but you may
earn money from what you make with it in Chvox, such as a monetised stream. Everything Chvox is made with is in
[THIRD-PARTY.md](THIRD-PARTY.md).
