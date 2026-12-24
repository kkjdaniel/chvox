//! The files that go inside Chvox. Kept apart so that they are not rebuilt with everything else.

/// The voice engine and its file name: audio.cpp with only VoXtream3, and eSpeak NG. It has to be
/// built once, with voice/engine, before anything else here can be.
macro_rules! engine {
    ($name:literal) => {
        pub const ENGINE: (&str, &[u8]) = ($name, include_bytes!(concat!("../files/", $name)));
    };
}
#[cfg(windows)]
engine!("audiocpp.dll");
#[cfg(target_os = "macos")]
engine!("libaudiocpp.dylib");
#[cfg(target_os = "linux")]
engine!("libaudiocpp.so");

/// Speakers of VCTK (University of Edinburgh, CC BY 4.0), which the voices copy, each with a sample
/// of what that sounds like. All are 16-bit mono at 24 kHz. Not const, which
/// would store them more than once.
macro_rules! voices {
    ($($name:ident $id:literal,)*) => {
        $(pub static $name: [&[u8]; 2] = [
            include_bytes!(concat!("../files/", $id, ".wav")),
            include_bytes!(concat!("../files/", $id, "-sample.wav")),
        ];)*
    };
}
voices! {
    P226 "p226",
    P245 "p245",
    P251 "p251",
    P262 "p262",
    P294 "p294",
    P335 "p335",
}
