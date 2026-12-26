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

- **Keeps up with you.** Your new voice starts before you reach the end of your sentence, so nobody is left waiting
- **Six accents to try on.** American, English, Indian, Irish, New Zealand and Scottish
- **Plays along with your mood.** Speak softly or get loud and it follows, and your laugh is still your own
- **Goes where your friends are.** Discord calls, D&D nights, games and streams, in any app with a microphone setting
- **Keeps it between you and them.** The AI runs on your computer, with no account, no subscription and no online service
- **Lets you drop the act.** One click and they hear the real you, another and you're back in character
- **Tunes out the room.** Turn down the sensitivity and quieter voices behind you stay out of it
- **Stays fresh.** New versions install themselves in one click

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
