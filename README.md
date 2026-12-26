<p align="center">
  <a href="https://kkjdaniel.github.io/chvox/"><img src=".github/images/banner.png" alt="Chvox: change your voice as you speak" width="100%"></a>
</p>

<p align="center">
  <b>A free, open source AI voice changer for Discord, D&amp;D, games and streams.</b><br>
  You talk, and another voice says your words a moment behind you. It all runs on your own computer.
</p>

<p align="center">
  <a href="../../releases/latest/download/Chvox.exe"><img src=".github/images/get-windows.png" alt="Download for Windows" height="46"></a>&nbsp;
  <a href="../../releases/latest/download/Chvox.dmg"><img src=".github/images/get-mac.png" alt="Download for Mac" height="46"></a>&nbsp;
  <a href="../../releases/latest/download/Chvox-linux-x64"><img src=".github/images/get-linux.png" alt="Download for Linux" height="46"></a>
</p>

<p align="center">
  <a href="https://kkjdaniel.github.io/chvox/#setup">Set it up in four steps</a> ·
  <a href="../../releases">All versions</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/images/window-dark.png">
    <img src=".github/images/window-light.png" alt="The Chvox window: your voice flows in from the left, and the new one flows out to the right" width="560">
  </picture>
</p>

## Features

Your new voice starts before you have finished your sentence, so the banter keeps moving. It gets quieter or louder when you do, and when you laugh, people hear your own laugh.

- Take it to Discord, D&D night, the game lobby or your stream. It works in any app that lets you choose a microphone
- Pick an American, English, Indian, Irish, New Zealand or Scottish accent, and swap it in the middle of a call when you get bored
- Break character in one press. Pause, and they hear the real you
- Play your new voice in your own headphones first, and get the giggles out before everyone joins
- The AI runs on your own computer, so nothing you say gets sent off to be changed
- Free for the whole party, with no account to make and no trial that runs out
- Someone talking behind you? Turn the sensitivity down to keep them out of it
- New versions install in one click

## What you need

- Windows, 64-bit Linux, or a Mac with Apple silicon and macOS 13.3 or newer
- About 2 GB of free graphics memory, and 1 to 1.5 GB of disk space for the AI models
- On Windows and Mac, a free virtual cable ([how to set it up](https://kkjdaniel.github.io/chvox/#setup))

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

Chvox's own code is [MIT](LICENSE). The finished app includes eSpeak NG, so as a whole it is under the GPL 3.0. The voice
model, [VoXtream3](https://huggingface.co/herimor/voxtream3), is **not for commercial use**. Everything it is made with is
in [THIRD-PARTY.md](THIRD-PARTY.md).
