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
/// The voices of our own model, which has nothing to copy here, so there is only a sample of each.
macro_rules! storytellers {
    ($($name:ident $file:literal,)*) => {
        $(pub static $name: [&[u8]; 2] = [&[], include_bytes!(concat!("../files/storyteller-", $file, "-sample.wav"))];)*
    };
}
storytellers! {
    STORYTELLER_FIRST "first",
    STORYTELLER_IRISH_MAN "irish-man",
    STORYTELLER_INDIAN_MAN "indian-man",
    STORYTELLER_NEW_ZEALAND_WOMAN "new-zealand-woman",
}
voices! {
    P226 "p226",
    P245 "p245",
    P251 "p251",
    P262 "p262",
    P294 "p294",
    P335 "p335",
}
