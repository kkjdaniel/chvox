//! Colours and lettering. They are the website's, so change both together.
use gpui::{App, Rgba, Window, WindowAppearance};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// A colour in Windows' light mode, and in its dark mode.
#[derive(Clone, Copy)]
pub struct Shade(u32, u32);

const fn both(colour: u32) -> Shade {
    Shade(colour, colour)
}

/// The title bar, and the knobs that can be moved.
pub const SUN: Shade = both(0xffd23f);
/// Whatever is drawn on the sun or on a voice's own colour.
pub const DARK: Shade = both(0x1c1a17);
pub const WHITE: Shade = both(0xffffff);
pub const BACK: Shade = Shade(0xffffff, 0x171614);
pub const PANEL: Shade = Shade(0xf4f1ea, 0x3a3731);
pub const HOVER: Shade = Shade(0xe2ddd2, 0x4a463f);
pub const TEXT: Shade = Shade(0x1c1a17, 0xf6f3ec);
pub const SOFT: Shade = Shade(0x5d584f, 0xb9b3a7);
pub const WARN: Shade = Shade(0xb3261e, 0xff9d8a);
/// Paused.
pub const RED: Shade = both(0xd9403a);
/// The main button and whatever is switched on, under the mouse, and its text.
pub const MAIN: Shade = Shade(0x1c1a17, 0xffd23f);
pub const MAIN_OVER: Shade = Shade(0x45413a, 0xffe07a);
pub const MAIN_TEXT: Shade = Shade(0xffffff, 0x1c1a17);
/// The knob of a switch that is on.
pub const ON_MAIN: Shade = Shade(0xffd23f, 0x1c1a17);
/// The character, awake and asleep.
pub const SKIN: Shade = both(0xff8f6b);
pub const ASLEEP: Shade = both(0xd8d2c5);

/// For names and headings, in bold. Everything else is in `BODY`, regular or semi-bold.
pub const DISPLAY: &str = "Gabarito";
pub const BODY: &str = "Figtree";

static IS_DARK: AtomicBool = AtomicBool::new(false);

/// A colour as it is in the mode in use.
pub fn rgb(shade: Shade) -> Rgba {
    gpui::rgb(if IS_DARK.load(Relaxed) {
        shade.1
    } else {
        shade.0
    })
}

pub fn load_fonts(cx: &App) {
    let fonts: [&[u8]; 3] = [
        include_bytes!("../fonts/Gabarito-Bold.ttf"),
        include_bytes!("../fonts/Figtree-Regular.ttf"),
        include_bytes!("../fonts/Figtree-SemiBold.ttf"),
    ];
    // Without them the letters are plainer, but everything works.
    let _ = cx
        .text_system()
        .add_fonts(fonts.into_iter().map(Into::into).collect());
}

/// Uses light or dark as Windows does, now and whenever that changes.
pub fn follow(window: &Window) {
    fn look(window: &Window) {
        use WindowAppearance::{Dark, VibrantDark};
        IS_DARK.store(matches!(window.appearance(), Dark | VibrantDark), Relaxed);
    }
    look(window);
    window
        .observe_window_appearance(|window, cx| {
            look(window);
            cx.refresh_windows();
        })
        .detach();
}
