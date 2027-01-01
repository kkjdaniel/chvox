# The voice engine

One library, `audiocpp.dll`, `libaudiocpp.dylib` or `libaudiocpp.so`, that goes inside the app. It is
[audio.cpp](https://github.com/0xShug0/audio.cpp) (Apache 2.0) with only VoXtream3, our own model Storyteller, and
eSpeak NG 1.52.0 (GPL 3.0 or later) built in. It runs on Vulkan, or on Metal on a Mac.

```
cmake -S app/voice/engine -B app/target/engine -G Ninja
cmake --build app/target/engine
```

This downloads the exact version everything was tested with (120 MB), applies `chvox.patch`, builds it in about 2 minutes
and puts it in `../files`, which Git ignores.

- **Windows:** run it from the "x64 Native Tools" prompt of the C++ Build Tools. If other compilers are installed, set
  `CC` and `CXX` to `cl` first. Use compiler 14.44, from Visual Studio 2022: eSpeak NG does not build with 14.52.
- **Windows and Linux** need glslc, the Vulkan headers and loader, and the SPIR-V headers, which conda-forge has: `shaderc
  libvulkan-headers libvulkan-loader spirv-headers`. If CMake does not find them, add `-DVULKAN=` with their folder. On
  Windows that is the `Library` folder inside the environment.

Our changes are marked `CHVOX`:

- `audiocpp.h` and `audiocpp.cpp`: `audiocpp_stream_push_text`, to send words as they arrive, along with the words that
  will probably follow.
- `voxtream3/generation.cpp`: speaks once five phonemes are there, from the one that is next. It used to wait for about
  30, which added a long delay. The original VoXtream3 has three, but with so few it now and then said the next word too
  early, and then again when it got to it ("going to to call"). Five makes no measurable delay, and six is no better.
  The words that will probably follow count too, so with enough of them a word is spoken to its end at once, and
  otherwise its last sounds wait for the next words. They shape how it sounds and are not meant to be spoken
  themselves, though now and then the first sound of one is. Most of the voice prompt is taken in
  when a phrase begins, not with its first words, which made those 0.1 s late. With each bit of sound it says how many
  phonemes are still to be spoken, which paces the voice. It never leaves a phoneme out: when it could, it now and
  then ran through the last words of a phrase without saying them. A phrase stays at its first phoneme until there is
  something to hear, as the model often begins with silence and went through the first word in it.
  The sound of each frame comes out with the next one. When that has to wait for words, `audiocpp_stream_finish_word`
  makes it for its sound alone, so that the last word is not cut off. It is made again once the words are there.
- `voxtream3/phonemes.cpp`: reads words together with the one that will probably follow, as "the" sounds different
  before "apple".
- `voxtream3/session.cpp`: passes those two things on.
- `audiocpp.h` and `audiocpp.cpp`: `audiocpp_storyteller_load`, `_voice`, `_convert` and `_free`.
- `espeak_static.cmake`: builds eSpeak NG with the same C runtime as the rest, and fit for a shared library.

`storyteller.h` and `storyteller.cpp` are ours, and are copied in beside them. They run Storyteller: one file has what all
of its voices share, and each voice has one of its own. The app downloads them, and `core/src/storyteller.rs` does the
rest.

The eSpeak NG version must match the pronunciation data inside the voice model.

On Windows the result may need nothing but Windows and `vulkan-1.dll`, which comes with graphics drivers. Check with
`dumpbin /DEPENDENTS` after changing anything: MSVCP140.dll or VCRUNTIME140.dll would fail on some PCs.

## The voices

`p226.wav` and the others in `../files` are line 23 of VCTK, University of Edinburgh, CC BY 4.0, which must be credited.
They are the `_enhanced` files in `vctk/` at https://huggingface.co/kyutai/tts-voices, brought down to 24 kHz and cut to
the length of `p251.wav`. The app downloads the voice model itself: `core/src/models.rs` says from where.

Only add a voice from a recording of someone who agreed to it.
