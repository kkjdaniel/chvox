//! Colours, controls and windows shared by every part of the interface.
use crate::audio::Picked;
use crate::motion::{Clock, Spring, faint, follow_windows, mix};
use crate::theme::{
    BACK, BODY, DARK, DISPLAY, HOVER, MAIN, MAIN_OVER, MAIN_TEXT, ON_MAIN, PANEL, SOFT, SUN, Shade,
    TEXT, WHITE, follow, rgb,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, DispatchPhase, Div, EventEmitter,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, LineCap, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, PathStyle, Pixels,
    Render, Rgba, SharedString, Stateful, StatefulInteractiveElement, StrokeOptions, Styled, Task,
    TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowDecorations, WindowOptions,
    anchored, canvas, deferred, div, point, px, relative, size,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Height of the title bar.
pub const TITLE: f32 = 44.0;
/// The title of the window that closes the others with it.
pub const MAIN_WINDOW: &str = "Chvox";
const MAC: bool = cfg!(target_os = "macos");
/// The icons come from a font that every Windows has. Elsewhere they are drawings, as on the website.
#[cfg(windows)]
mod icons {
    pub const GEAR: &str = "\u{E713}";
    pub const SPEAKER: &str = "\u{E767}";
    pub const MIC: &str = "\u{E720}";
}
#[cfg(not(windows))]
mod icons {
    pub const GEAR: &str = "gear";
    pub const SPEAKER: &str = "speaker";
    pub const MIC: &str = "mic";
}
pub use icons::*;

#[cfg(windows)]
pub fn icon(glyph: &'static str, size: f32) -> Div {
    div()
        .flex_none()
        .font_family("Segoe MDL2 Assets")
        .text_size(px(size))
        .line_height(px(size + 2.0))
        .child(glyph)
}

#[cfg(not(windows))]
pub fn icon(name: &'static str, size: f32) -> gpui::Svg {
    // Unlike letters, a drawing does not take its colour from what it is in.
    let drawing = gpui::svg().path(name).text_color(rgb(TEXT));
    drawing.flex_none().size(px(size + 2.0))
}

#[cfg(not(windows))]
pub struct Pictures;

#[cfg(not(windows))]
impl gpui::AssetSource for Pictures {
    fn load(&self, name: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let picture: Option<&[u8]> = match name {
            GEAR => Some(include_bytes!("../icons/gear.svg")),
            SPEAKER => Some(include_bytes!("../icons/speaker.svg")),
            MIC => Some(include_bytes!("../icons/mic.svg")),
            _ => None,
        };
        Ok(picture.map(Into::into))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// A microphone in `ink`, with a line through it if `crossed`. `back` is the colour behind it.
pub fn microphone(crossed: bool, ink: Rgba, back: Rgba) -> Div {
    let line = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
        let place = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
        // First a gap in the background's colour, then the line beside it.
        for (shift, width, colour) in [(1.6, 2.4, back), (0.0, 2.2, ink)] {
            let mut path = PathBuilder::stroke(px(width));
            path.move_to(place(3.0 + shift, 3.0 - shift));
            path.line_to(place(23.0 + shift, 23.0 - shift));
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        }
    };
    div()
        .relative()
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(MIC, 24.).text_color(ink))
        .children(crossed.then(|| canvas(|_, _, _| (), line).absolute().size_full()))
}

/// Anything that can be pressed, by mouse or keyboard.
pub fn pressable(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(|s| s.border_color(rgb(TEXT)))
}

pub fn button(id: &'static str, label: &'static str, main: bool) -> Stateful<Div> {
    let (back, over, text, edge) = match main {
        true => (rgb(MAIN), rgb(MAIN_OVER), MAIN_TEXT, rgb(MAIN)),
        false => (rgb(BACK), rgb(PANEL), TEXT, rgb(TEXT)),
    };
    pressable(id)
        .flex_none()
        .h(px(42.))
        .px(px(20.))
        .flex()
        .items_center()
        .rounded(px(21.))
        .border_2()
        .border_color(edge)
        .bg(back)
        .hover(move |s| s.bg(over))
        .active(|s| s.opacity(0.8))
        .text_color(rgb(text))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

pub fn link(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    pressable(id)
        .flex_none()
        .rounded(px(4.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(SOFT))
        .hover(|s| s.text_color(rgb(TEXT)))
        .child(label.into())
}

/// The outermost part of a window: its colours, its text and its title bar.
pub fn frame(title: &'static str) -> Div {
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .pt(px(TITLE))
        .flex()
        .flex_col()
        .bg(rgb(BACK))
        .text_color(rgb(TEXT))
        .text_size(px(15.))
        .line_height(px(20.))
        .font_family(BODY)
        .child(title_bar(title))
}

/// The window's own title bar. Windows treats it like a real one: it can be dragged, and its buttons
/// work as usual. Elsewhere it does both itself.
fn title_bar(title: &'static str) -> impl IntoElement {
    let control = |id: &'static str, lines: &'static [[f32; 4]], area: WindowControlArea| {
        let button = div()
            .id(id)
            .window_control_area(area)
            .occlude()
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(faint(rgb(DARK), 0.12)))
            .child(canvas(|_, _, _| (), sign(lines, DARK)).size(px(12.)));
        // Windows does this by itself.
        match cfg!(windows) {
            true => button,
            false => button.on_click(move |_, window, cx| match (area, title) {
                (WindowControlArea::Min, _) => window.minimize_window(),
                (_, MAIN_WINDOW) => cx.quit(),
                _ => window.remove_window(),
            }),
        }
    };
    let controls = div()
        .h_full()
        .flex()
        .child(control("shrink", SHRINK, WindowControlArea::Min))
        .child(control("close", CROSS, WindowControlArea::Close));
    let bar = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(TITLE))
        .flex()
        .items_center()
        .pl(px(if MAC { 84. } else { 16. }))
        .bg(rgb(SUN))
        .text_color(rgb(DARK))
        .window_control_area(WindowControlArea::Drag)
        .child(
            div()
                .flex_1()
                .font_family(DISPLAY)
                .font_weight(FontWeight::BOLD)
                .text_size(px(17.6))
                // The main window needs no name: the character is in the middle of it.
                .children((title != MAIN_WINDOW).then_some(title)),
        )
        .children((!MAC).then_some(controls)); // a Mac puts its own on the left
    match cfg!(windows) {
        true => bar,
        false => bar.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
    }
}

/// A button on the right of the main window's title bar, beside whatever the system has there.
pub fn title_button(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    pressable(id)
        .absolute()
        .occlude() // or it would drag the window
        .top(px(8.))
        .right(px(if MAC { 12. } else { 104. }))
        .h(px(TITLE - 16.))
        .px(px(14.))
        .flex()
        .items_center()
        .rounded(px(14.))
        .bg(rgb(DARK))
        .hover(|s| s.bg(mix(rgb(DARK), rgb(WHITE), 0.2)))
        .active(|s| s.opacity(0.8))
        .text_color(rgb(WHITE))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label.into())
}

const SHRINK: &[[f32; 4]] = &[[1.0, 6.0, 11.0, 6.0]];
const CROSS: &[[f32; 4]] = &[[1.0, 1.0, 11.0, 11.0], [11.0, 1.0, 1.0, 11.0]];

const DOWN: &[[f32; 4]] = &[[2.0, 4.0, 7.0, 9.0], [7.0, 9.0, 12.0, 4.0]];
const DONE: &[[f32; 4]] = &[[2.0, 7.5, 5.5, 11.0], [5.5, 11.0, 12.0, 3.5]];

/// The arrow on something that opens a list.
pub fn chevron() -> Div {
    let arrow = canvas(|_, _, _| (), sign(DOWN, TEXT)).size(px(14.));
    div().flex_none().child(arrow)
}

/// The mark on what is in use.
pub fn tick(colour: Shade) -> Div {
    let mark = canvas(|_, _, _| (), sign(DONE, colour)).size(px(14.));
    div().flex_none().child(mark)
}

/// A sign made of lines with round ends, each given by where it starts and ends.
fn sign(
    lines: &'static [[f32; 4]],
    colour: Shade,
) -> impl Fn(Bounds<Pixels>, (), &mut Window, &mut App) {
    move |bounds, _, window, _| {
        for [x, y, to_x, to_y] in lines {
            let style = StrokeOptions {
                line_width: 2.2,
                line_cap: LineCap::Round,
                ..Default::default()
            };
            let mut path = PathBuilder::fill().with_style(PathStyle::Stroke(style));
            path.move_to(bounds.origin + point(px(*x), px(*y)));
            path.line_to(bounds.origin + point(px(*to_x), px(*to_y)));
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(colour));
            }
        }
    }
}

/// Opens a window of fixed size with whatever `build` makes in it.
pub fn open_window<V: Render>(
    cx: &mut App,
    title: &'static str,
    (width, height): (f32, f32),
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) -> Task<Option<AnyWindowHandle>> {
    follow_windows(cx);
    let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
    let titlebar = TitlebarOptions {
        title: Some(title.into()),
        appears_transparent: true,
        traffic_light_position: MAC.then(|| point(px(16.), px(15.))),
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(titlebar),
        is_resizable: false,
        app_owns_titlebar_drag: MAC,
        app_id: cfg!(target_os = "linux").then(|| MAIN_WINDOW.into()),
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| {
        follow(window);
        paint_edges(window);
        cx.new(|cx| build(window, cx))
    });
    cx.spawn(async move |_| opening.await.ok().map(Into::into))
}

/// Takes away the thin line that Windows 11 draws around a window.
#[cfg(not(windows))]
fn paint_edges(_: &Window) {}
#[cfg(windows)]
fn paint_edges(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DwmSetWindowAttribute,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let colour = DWMWA_COLOR_NONE;
    // SAFETY: the window exists, and the pointer and size describe one u32 that outlives the call.
    unsafe {
        let value = (&raw const colour).cast();
        DwmSetWindowAttribute(handle.hwnd.get() as _, DWMWA_BORDER_COLOR as u32, value, 4);
    }
}

/// Lets Tab move between controls.
pub fn tab_key(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.key == "tab" {
        match event.keystroke.modifiers.shift {
            true => window.focus_prev(cx),
            false => window.focus_next(cx),
        }
    }
}

// ---- A switch ----

pub struct Toggle {
    on: bool,
    knob: Spring,
    clock: Clock,
}

pub struct Toggled(pub bool);

impl EventEmitter<Toggled> for Toggle {}

impl Toggle {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            knob: Spring::at(f32::from(u8::from(on))),
            clock: Clock::default(),
        }
    }
}

impl Render for Toggle {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.knob.aim(f32::from(u8::from(self.on)));
        self.clock.run(&mut [&mut self.knob], window, cx);
        let stretch = (self.knob.speed.abs() * 0.5).min(5.0);
        let on = self.knob.share();
        pressable("toggle")
            .relative()
            .flex_none()
            .w(px(48.))
            .h(px(28.))
            .rounded(px(14.))
            .bg(mix(rgb(PANEL), rgb(MAIN), on))
            .child(
                div()
                    .absolute()
                    .top(px(3.))
                    .left(px(3.0 + self.knob.now * 20.0 - stretch / 2.0))
                    .w(px(20.0 + stretch))
                    .h(px(20.))
                    .rounded(px(10.))
                    .bg(mix(rgb(SOFT), rgb(ON_MAIN), on)),
            )
            .on_click(cx.listener(|toggle, _, _, cx| {
                toggle.on = !toggle.on;
                cx.emit(Toggled(toggle.on));
                cx.notify();
            }))
    }
}

// ---- A slider ----

pub struct Slider {
    /// 0 to 1.
    value: f32,
    /// The normal value: easy to land on, and a double click away.
    usual: f32,
    dragging: bool,
    over: bool,
    grow: Spring,
    clock: Clock,
    /// Left edge and width of the track on screen.
    track: Rc<Cell<(f32, f32)>>,
}

pub enum Slid {
    To(f32),
    /// Let go, so this is worth saving.
    Done,
}

impl EventEmitter<Slid> for Slider {}

const KNOB: f32 = 24.0;

impl Slider {
    pub fn new(value: f32, usual: f32) -> Self {
        Self {
            value,
            usual,
            dragging: false,
            over: false,
            grow: Spring::at(0.0),
            clock: Clock::default(),
            track: Rc::default(),
        }
    }

    pub fn set(&mut self, value: f32) {
        self.value = value.clamp(0.0, 1.0);
    }

    fn slide(&mut self, value: f32, cx: &mut Context<Self>) {
        let near = (value - self.usual).abs() < 0.03;
        self.set(if near { self.usual } else { value });
        cx.emit(Slid::To(self.value));
        cx.notify();
    }

    fn slide_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let (left, width) = self.track.get();
        self.slide(
            (f32::from(x) - left - KNOB / 2.0) / (width - KNOB).max(1.0),
            cx,
        );
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        self.dragging = false;
        cx.emit(Slid::Done);
        cx.notify();
    }
}

impl Render for Slider {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.grow
            .aim(f32::from(u8::from(self.over || self.dragging)));
        self.clock.run(&mut [&mut self.grow], window, cx);
        let (track, slider) = (self.track.clone(), cx.entity().downgrade());
        // Dragging goes on outside the slider, so it listens to the whole window meanwhile.
        let listen = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                track.set((f32::from(bounds.left()), f32::from(bounds.size.width)));
                let moved = slider.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moved.update(cx, |slider, cx| {
                            if slider.dragging {
                                slider.slide_to(event.position.x, cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = slider.update(cx, |slider, cx| {
                            if slider.dragging {
                                slider.finish(cx);
                            }
                        });
                    }
                });
            },
        );
        let size = KNOB + self.grow.now * 2.0;
        // Placed by share rather than by measured width, so it is right from the first frame.
        let along = |share: f32| div().absolute().left(relative(share));
        pressable("slider")
            .relative()
            .w_full()
            .h(px(30.))
            .rounded(px(15.))
            .child(listen.absolute().size_full())
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left_0()
                    .w_full()
                    .h(px(8.))
                    .rounded(px(4.))
                    .bg(rgb(PANEL)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(KNOB / 2.0))
                    .right(px(KNOB / 2.0))
                    .top_0()
                    .h_full()
                    .child(
                        // Reaches the middle of the knob, so that its end is never seen.
                        along(0.0)
                            .w(relative(self.value))
                            .top(px(10.))
                            .h(px(8.))
                            .child(
                                div()
                                    .absolute()
                                    .left(px(-KNOB / 2.0))
                                    .right_0()
                                    .h_full()
                                    .rounded_l(px(4.))
                                    .bg(rgb(MAIN)),
                            ),
                    )
                    .child(
                        along(self.value)
                            .ml(px(-size / 2.0))
                            .top(px(14.0 - size / 2.0))
                            .size(px(size))
                            .rounded_full()
                            .border_4()
                            .border_color(rgb(MAIN))
                            .bg(rgb(SUN)),
                    ),
            )
            .on_hover(cx.listener(|slider, over, _, cx| {
                slider.over = *over;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|slider, event: &MouseDownEvent, _, cx| {
                    if event.click_count == 2 {
                        slider.slide(slider.usual, cx);
                        slider.finish(cx);
                    } else {
                        slider.dragging = true;
                        slider.slide_to(event.position.x, cx);
                    }
                }),
            )
            .on_key_down(cx.listener(|slider, event: &KeyDownEvent, _, cx| {
                let step = match event.keystroke.key.as_str() {
                    "left" | "down" => -0.05,
                    "right" | "up" => 0.05,
                    _ => return,
                };
                slider.set(slider.value + step);
                cx.emit(Slid::To(slider.value));
                cx.notify();
                cx.emit(Slid::Done);
            }))
    }
}

// ---- A drop-down list ----

pub struct Dropdown {
    /// Shown for the first choice, which leaves it to the program.
    automatic: &'static str,
    choices: Vec<Picked>,
    chosen: Option<Picked>,
    open: bool,
    drop: Spring,
    clock: Clock,
    closed: Instant,
    width: Rc<Cell<f32>>,
}

pub struct Chosen(pub Option<Picked>);

impl EventEmitter<Chosen> for Dropdown {}

const ROW: f32 = 36.0;
/// Between rows, so that one lit under the mouse stands apart from the one in use.
pub const GAP: f32 = 3.0;

impl Dropdown {
    pub fn new(automatic: &'static str, chosen: Option<Picked>) -> Self {
        Self {
            automatic,
            choices: vec![],
            chosen,
            open: false,
            drop: Spring::at(0.0),
            clock: Clock::default(),
            closed: Instant::now(),
            width: Rc::default(),
        }
    }

    pub fn set_choices(&mut self, choices: Vec<Picked>) {
        self.choices = choices;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        (self.open, self.closed) = (false, Instant::now());
        cx.notify();
    }

    fn menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut choices = vec![(None, self.automatic.to_string())];
        choices.extend(
            self.choices
                .iter()
                .map(|d| (Some(d.clone()), d.name.clone())),
        );
        let height = (choices.len() as f32 * (ROW + GAP) - GAP + 14.0).min(ROW * 6.5);
        let chosen = self.chosen.as_ref().map(|d| d.id.clone());
        let rows = choices.into_iter().enumerate().map(|(i, (device, name))| {
            let same = device.as_ref().map(|d| &d.id) == chosen.as_ref();
            pressable(("choice", i))
                .h(px(ROW))
                .flex_none()
                .px(px(12.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(18.))
                .hover(|s| s.bg(rgb(HOVER)))
                .child(
                    div()
                        .w(px(14.))
                        .flex_none()
                        .text_color(rgb(TEXT))
                        .children(same.then(|| tick(TEXT))),
                )
                .child(div().flex_1().min_w_0().truncate().child(name))
                .on_click(cx.listener(move |list, _, _, cx| {
                    list.chosen = device.clone();
                    cx.emit(Chosen(device.clone()));
                    list.close(cx);
                }))
        });
        let list = div()
            .id("choices")
            .size_full()
            .overflow_y_scroll()
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .children(rows);
        div()
            .occlude()
            .w(px(self.width.get()))
            .h(px(height * self.drop.share()))
            .overflow_hidden()
            .rounded(px(24.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(HOVER))
            .shadow_lg()
            .opacity(self.drop.share())
            .on_mouse_down_out(cx.listener(|list, _, _, cx| {
                if list.open {
                    list.close(cx);
                }
            }))
            .child(list)
    }
}

impl Render for Dropdown {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drop.aim(f32::from(u8::from(self.open)));
        self.clock.run(&mut [&mut self.drop], window, cx);
        let width = self.width.clone();
        let measure = canvas(
            |_, _, _| (),
            move |bounds, _, _, _| width.set(f32::from(bounds.size.width)),
        );
        let name = self
            .chosen
            .as_ref()
            .map_or(self.automatic.to_string(), |d| d.name.clone());
        let trigger = pressable("trigger")
            .relative()
            .h(px(42.))
            .px(px(18.))
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(21.))
            .bg(rgb(PANEL))
            .font_weight(FontWeight::SEMIBOLD)
            .border_color(rgb(if self.open { SOFT } else { PANEL }))
            .hover(|s| s.bg(rgb(HOVER)))
            .child(measure.absolute().left_0().top_0().size_full())
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(chevron())
            .on_click(cx.listener(|list, _, _, cx| {
                // Pressing it while open has just closed the list, so do not open it again.
                if list.closed.elapsed() > Duration::from_millis(250) {
                    list.open = true;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|list, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && list.open {
                    list.close(cx);
                }
            }));
        div()
            .w_full()
            .child(trigger)
            .when(self.drop.now > 0.0, |area| {
                let place = anchored()
                    .snap_to_window_with_margin(px(8.))
                    .offset(point(px(0.), px(4.)));
                area.child(deferred(place.child(self.menu(cx))).with_priority(1))
            })
    }
}

/// A volume from 0 to 2 as a place on its slider and as text.
pub fn volume_slider(volume: f32) -> Slider {
    Slider::new(volume / 2.0, 0.5)
}

pub fn percent(volume: f32) -> Div {
    div()
        .flex_none()
        .w(px(44.))
        .text_right()
        .font_weight(FontWeight::SEMIBOLD)
        .child(format!("{:.0}%", volume * 100.0))
}
