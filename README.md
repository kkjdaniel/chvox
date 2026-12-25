<p align="center">
  <a href="https://kkjdaniel.github.io/chvox/"><img src=".github/images/banner.png" alt="Chvox: change your voice as you speak" width="100%"></a>
</p>

<p align="center">
  <b>A free, open source AI voice changer that runs on your own computer.</b><br>
  You talk, and another voice says your words a moment behind you. No account, no subscription, nothing sent online.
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

- **Changes your voice live.** Keep talking, and the new voice follows right behind you in smooth, natural phrases.
- **Six voices to choose from.** American, English, Indian, Irish, New Zealand and Scottish.
- **Keeps your expression.** It gets louder and quieter with you, and your own laugh comes through.
- **Works in your favourite apps.** Calls, games, streams, recordings: anything that lets you choose a microphone.
- **Runs offline.** After the first download it needs no internet, no account and no subscription.
- **Pauses in one click.** Press the face and nobody hears a thing until you press it again.

## What you need

Windows, a Mac with Apple silicon or 64-bit Linux, and about 2 GB of free graphics memory. The first start downloads the
AI models (1.5 GB). Windows and Mac also need a free virtual cable, which
[the setup steps](https://kkjdaniel.github.io/chvox/#setup) cover. Found a problem or have an idea?
[Tell us](../../issues).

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
