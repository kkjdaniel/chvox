//! Everything that differs between Windows, Mac and Linux, apart from how the windows are drawn.
//! Only Windows has been tried for real so far.
pub use here::*;

/// What to do when there is no virtual cable. The button opens `does` if it is a page, or else copies it.
pub struct NoCable {
    pub title: &'static str,
    pub about: &'static str,
    pub button: &'static str,
    pub does: &'static str,
}

#[cfg(windows)]
mod here {
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F8};

    /// What the voice engine runs on.
    pub const CARD: &std::ffi::CStr = c"vulkan";
    pub const AUDIO: &str = "Windows audio";
    /// Whether outputs take sound at any rate, and the system converts it to what the device runs at.
    pub const CONVERTS: bool = true;
    /// What the system's own choice of device is called.
    pub const DEFAULT: &str = "Windows default";
    /// How the names begin of outputs that lead into other apps, best first.
    pub const CABLES: &[&str] = &["CABLE Input"];
    /// Found in the names of all parts of a virtual cable, in small letters.
    pub const CABLE_PARTS: &[&str] = &["vb-audio"];
    /// The microphone to choose in other apps.
    pub const CALL_MIC: &str = "In your call app, choose CABLE Output as the microphone.";
    pub const MIC_BLOCKED: &str = "Windows is blocking the microphone. Allow desktop apps under Settings > \
         Privacy & security > Microphone.";
    pub const NO_CABLE: super::NoCable = super::NoCable {
        title: "No virtual cable found",
        about: "Other apps receive the voice through VB-CABLE, which is free. Install it, then restart your PC.",
        button: "Get VB-CABLE",
        does: "https://vb-audio.com/Cable/",
    };

    pub fn data() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }

    /// The file of a release that is for this system.
    pub const DOWNLOAD: &str = "Chvox.exe";

    /// Where the app itself is, which is what an update replaces.
    pub fn app() -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    /// Makes an app at `to` out of a downloaded release.
    pub fn unpack(release: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::copy(release, to).map(|_| ())
    }

    /// Called last of all when the app closes.
    pub fn leave() {}

    /// Looks at the F8 key, even while a game has focus.
    pub struct F8;

    impl F8 {
        pub fn find() -> Option<Self> {
            Some(Self)
        }

        pub fn down(&self) -> bool {
            // SAFETY: takes a key code and returns a number; there is nothing to get wrong.
            unsafe { GetAsyncKeyState(VK_F8.into()) < 0 }
        }
    }
}

#[cfg(target_os = "macos")]
mod here {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub const CARD: &std::ffi::CStr = c"metal";
    pub const AUDIO: &str = "Mac audio";
    /// cpal would switch the device itself to the rate, and most cannot run at the voice's.
    pub const CONVERTS: bool = false;
    pub const DEFAULT: &str = "Mac default";
    pub const CABLES: &[&str] = &["VB-Cable", "BlackHole"];
    pub const CABLE_PARTS: &[&str] = &["vb-cable", "blackhole"];
    pub const CALL_MIC: &str = "In your call app, choose VB-Cable as the microphone.";
    pub const MIC_BLOCKED: &str = "Your Mac is blocking the microphone. Allow Chvox under System Settings > \
         Privacy & Security > Microphone.";
    pub const NO_CABLE: super::NoCable = super::NoCable {
        title: "No virtual cable found",
        about: "Other apps receive the voice through VB-CABLE, which is free. Install it, then restart your Mac.",
        button: "Get VB-CABLE",
        does: "https://vb-audio.com/Cable/",
    };

    pub fn data() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support"))
    }

    pub const DOWNLOAD: &str = "Chvox.dmg";

    /// The whole Chvox.app. While working on Chvox there is only the program, and so nothing to replace.
    pub fn app() -> Option<PathBuf> {
        let program = std::env::current_exe().ok()?;
        let app = program.ancestors().nth(3)?; // Chvox.app/Contents/MacOS/Chvox
        (app.extension()? == "app").then(|| app.to_path_buf())
    }

    /// The release is a disk image with the app on it.
    pub fn unpack(release: &Path, to: &Path) -> io::Result<()> {
        let run = |command: &mut Command| {
            let output = command.output()?;
            let said = || String::from_utf8_lossy(&output.stderr).trim().to_string();
            match output.status.success() {
                true => Ok(()),
                false => Err(io::Error::other(said())),
            }
        };
        let disk = release.with_extension("disk");
        let hdiutil = || Command::new("/usr/bin/hdiutil");
        let close = || run(hdiutil().args(["detach", "-force"]).arg(&disk));
        let _ = close(); // still open if Chvox was closed at just the wrong moment
        std::fs::create_dir_all(&disk)?;
        let quietly = ["-readonly", "-nobrowse", "-noautoopen", "-mountpoint"];
        run(hdiutil()
            .arg("attach")
            .args(quietly)
            .arg(&disk)
            .arg(release))?;
        let app = disk.join("Chvox.app");
        let copied = run(Command::new("/usr/bin/ditto").arg(app).arg(to));
        let _ = close();
        copied
    }

    unsafe extern "C" {
        fn _exit(status: i32) -> !;
    }

    /// Ends the app at once. A normal exit takes the voice engine apart while the voice is still loaded,
    /// which it treats as a crash. There is nothing left to save, and the system frees the rest.
    pub fn leave() {
        // SAFETY: never returns, so nothing can use what is gone.
        unsafe { _exit(0) }
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    }

    pub struct F8;

    impl F8 {
        pub fn find() -> Option<Self> {
            Some(Self)
        }

        pub fn down(&self) -> bool {
            // SAFETY: takes two numbers, for this login and the F8 key, and returns whether it is down.
            unsafe { CGEventSourceKeyState(0, 100) }
        }
    }
}

#[cfg(target_os = "linux")]
mod here {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    pub const CARD: &std::ffi::CStr = c"vulkan";
    pub const AUDIO: &str = "Linux audio";
    pub const CONVERTS: bool = true;
    pub const DEFAULT: &str = "System default";
    pub const CABLES: &[&str] = &["Chvox"];
    pub const CABLE_PARTS: &[&str] = &["chvox"];
    pub const CALL_MIC: &str = "In your call app, choose Chvox-Microphone as the microphone.";
    pub const MIC_BLOCKED: &str = "The microphone may not be used. Check your sound settings.";
    /// The website gives the same command.
    pub const NO_CABLE: super::NoCable = super::NoCable {
        title: "No virtual microphone found",
        about: "Other apps receive the voice through it. Copy the command, run it in a terminal, then check \
             again.",
        button: "Copy command",
        does: "pactl load-module module-null-sink sink_name=chvox \
             sink_properties=device.description=Chvox && pactl load-module module-remap-source \
             master=chvox.monitor source_name=chvox_mic \
             source_properties=device.description=Chvox-Microphone",
    };

    pub fn data() -> Option<PathBuf> {
        let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share"));
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(home)
    }

    pub const DOWNLOAD: &str = "Chvox-linux-x64";

    pub fn app() -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    pub fn unpack(release: &Path, to: &Path) -> std::io::Result<()> {
        fs::copy(release, to)?;
        fs::set_permissions(to, fs::Permissions::from_mode(0o755)) // a download may not be run
    }

    pub fn leave() {}

    /// Asks X11. On Wayland that only knows about the key while an X11 app has focus.
    pub struct F8 {
        x11: RustConnection,
        key: u8,
    }

    const XK_F8: u32 = 0xffc5;

    impl F8 {
        pub fn find() -> Option<Self> {
            let (x11, _) = x11rb::connect(None).ok()?;
            let (first, last) = (x11.setup().min_keycode, x11.setup().max_keycode);
            let asked = x11.get_keyboard_mapping(first, last - first + 1).ok()?;
            let map = asked.reply().ok()?;
            let mut keys = map.keysyms.chunks(map.keysyms_per_keycode.max(1).into());
            let place = keys.position(|meanings| meanings.contains(&XK_F8))?;
            let key = first + u8::try_from(place).ok()?;
            Some(Self { x11, key })
        }

        pub fn down(&self) -> bool {
            let asked = self.x11.query_keymap().ok();
            let map = asked.and_then(|asked| asked.reply().ok());
            map.is_some_and(|map| map.keys[usize::from(self.key / 8)] & (1 << (self.key % 8)) != 0)
        }
    }
}
