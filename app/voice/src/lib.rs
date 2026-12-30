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

/// Speakers of VCTK (University of Edinburgh, CC BY 4.0), which the voices copy, each with a sample of what
/// that sounds like.
macro_rules! voices {
    ($($name:ident $id:literal,)*) => {
        $(pub static $name: [&[u8]; 2] = [
            include_bytes!(concat!("../files/", $id, ".wav")),
            include_bytes!(concat!("../files/", $id, "-sample.wav")),
        ];)*
    };
}
/// Our own model learnt its voice from recordings, so there is nothing for it to copy here.
pub static STARLING: [&[u8]; 2] = [&[], include_bytes!("../files/starling-sample.wav")];
voices! {
    P226 "p226",
    P245 "p245",
    P251 "p251",
    P262 "p262",
    P294 "p294",
    P335 "p335",
}
