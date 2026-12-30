//! The voice engine, one library that is inside the app. `voice/engine` says what it is made of.
use crate::session::Step;
use crate::{settings, system};
use libloading::Library;
use std::ffi::{CStr, c_char, c_int};
use std::path::Path;

const UNPACKING: Step = Step {
    title: "Unpacking the voice engine",
    about: "Only needed the first time.",
    slow: "Only needed the first time.",
    done: 0.0,
};

/// The graphics card to use, and how many threads beside it.
#[repr(C)]
pub struct Backend(*const c_char, c_int, c_int);

pub const BACKEND: Backend = Backend(system::CARD.as_ptr(), 0, 2);

/// Finds a function of the engine by its name.
macro_rules! call {
    ($library:expr, $name:literal) => {
        // SAFETY: the types are those in audiocpp.h.
        match unsafe { $library.get(concat!($name, "\0").as_bytes()) } {
            Ok(found) => *found,
            Err(_) => return Err(concat!("The voice engine has no ", $name).into()),
        }
    };
}
pub(crate) use call;

pub type LastError = unsafe extern "C" fn() -> *const c_char;

/// What went wrong if a call did not return 0.
pub fn check(last_error: LastError, status: c_int) -> Result<(), String> {
    if status == 0 {
        return Ok(());
    }
    // SAFETY: always a text, which stays until this thread calls the engine again.
    let reason = unsafe { CStr::from_ptr(last_error()) };
    Err(reason.to_string_lossy().into_owned())
}

/// It stays loaded for good.
pub fn load(tell: impl Fn(Step)) -> Result<&'static Library, String> {
    let folder = settings::folder().join("engine");
    let (name, data) = chvox_voice::ENGINE;
    unpack(&folder, name, data, || tell(UNPACKING))?;
    // The engine unpacks how words are pronounced to the temporary folder, and cannot open it there if
    // the path has the letters that `plain_folder` is about.
    let temporary = settings::plain_folder().join("temp");
    if !settings::is_plain(&std::env::temp_dir()) && std::fs::create_dir_all(&temporary).is_ok() {
        // SAFETY: only happens on Windows, where this may be changed at any time.
        unsafe { std::env::set_var("TMP", &temporary) };
    }
    // SAFETY: this is the file from inside this program.
    let library = unsafe { Library::new(folder.join(name)) }
        .map_err(|_| "The voice needs a graphics card with up-to-date drivers.")?;
    Ok(Box::leak(Box::new(library)))
}

fn unpack(folder: &Path, name: &str, data: &[u8], tell: impl Fn()) -> Result<(), String> {
    let path = folder.join(name);
    if std::fs::read(&path).is_ok_and(|found| found == data) {
        return Ok(());
    }
    tell();
    // A Mac refuses to run a program file that was written over, so it is made afresh.
    let _ = std::fs::remove_file(&path);
    let written = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, data));
    written.map_err(|e| format!("Could not save {}: {e}", path.display()))
}
