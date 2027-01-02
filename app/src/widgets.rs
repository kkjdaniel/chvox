use crate::audio::Picked;
use crate::motion::{Clock, Spring, faint, follow_windows, mix};
use crate::theme::{
    BACK, BODY, DARK, HOVER, MAIN, MAIN_OVER, MAIN_TEXT, ON_MAIN, PANEL, SOFT, SUN, TEXT, WHITE,
    follow, rgb,
};
use gpui::prelude::FluentBuilder;
use gpui::{
    Animation, AnimationExt, AnyWindowHandle, App, AppContext, Bounds, Context, DispatchPhase, Div,
    EventEmitter, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Task, TitlebarOptions,
    Transformation, Window, WindowBounds, WindowControlArea, WindowDecorations, WindowOptions,
    anchored, canvas, deferred, div, fill, linear_color_stop, linear_gradient, percentage, point,
    px, relative, size,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const TITLE: f32 = 44.0;
pub const MAIN_WINDOW: &str = "Chvox";
const MAC: bool = cfg!(target_os = "macos");
pub const GEAR: &str = "gear-six-bold";
pub const SPEAKER: &str = "speaker-high-bold";
pub const MIC: &str = "microphone-bold";
pub const MUTED: &str = "microphone-slash-bold";
pub const PAUSE: &str = "pause-fill";
pub const PLAY: &str = "play-fill";
pub const STOP: &str = "stop-fill";
pub const RECORD: &str = "record-fill";
pub const DOWN: &str = "caret-down-bold";
pub const TICK: &str = "check-bold";
pub const BIN: &str = "trash-bold";
const NOTCH: &str = "circle-notch-bold";
pub const SHRINK: &str = "minus-bold";
pub const CLOSE: &str = "x-bold";

pub fn icon(name: &'static str, size: f32) -> gpui::Svg {
    // Unlike letters, a drawing does not take its colour from what it is in.
    let drawing = gpui::svg().path(name).text_color(rgb(TEXT));
    drawing.flex_none().size(px(size))
}

pub fn spinner(id: &'static str, size: f32) -> impl IntoElement {
    let round = Animation::new(Duration::from_millis(900)).repeat();
    icon(NOTCH, size).with_animation(id, round, |drawing, share| {
        drawing.with_transformation(Transformation::rotate(percentage(share)))
    })
}

pub struct Pictures;

impl gpui::AssetSource for Pictures {
    fn load(&self, name: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let picture: Option<&[u8]> = match name {
            GEAR => Some(include_bytes!("../icons/gear-six-bold.svg")),
            SPEAKER => Some(include_bytes!("../icons/speaker-high-bold.svg")),
            MIC => Some(include_bytes!("../icons/microphone-bold.svg")),
            MUTED => Some(include_bytes!("../icons/microphone-slash-bold.svg")),
            PAUSE => Some(include_bytes!("../icons/pause-fill.svg")),
            PLAY => Some(include_bytes!("../icons/play-fill.svg")),
            STOP => Some(include_bytes!("../icons/stop-fill.svg")),
            RECORD => Some(include_bytes!("../icons/record-fill.svg")),
            DOWN => Some(include_bytes!("../icons/caret-down-bold.svg")),
            NOTCH => Some(include_bytes!("../icons/circle-notch-bold.svg")),
            TICK => Some(include_bytes!("../icons/check-bold.svg")),
            BIN => Some(include_bytes!("../icons/trash-bold.svg")),
            SHRINK => Some(include_bytes!("../icons/minus-bold.svg")),
            CLOSE => Some(include_bytes!("../icons/x-bold.svg")),
            _ => None,
        };
        Ok(picture.map(Into::into))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub fn pressable(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .cursor_pointer()
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(|s| s.border_color(rgb(TEXT)))
}

pub fn button(id: &'static str, label: impl Into<SharedString>, main: bool) -> Stateful<Div> {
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
        .child(label.into())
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

fn title_bar(title: &'static str) -> impl IntoElement {
    let control = |id: &'static str, sign: &'static str, area: WindowControlArea| {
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
            .child(icon(sign, 16.).text_color(rgb(DARK)));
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
        .child(control("close", CLOSE, WindowControlArea::Close));
    let bar = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(TITLE))
        .flex()
        .items_center()
        .justify_end()
        .bg(rgb(SUN))
        .window_control_area(WindowControlArea::Drag)
        .children((!MAC).then_some(controls));
    match cfg!(windows) {
        true => bar,
        false => bar.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
    }
}

pub fn title_button(id: &'static str, label: impl Into<SharedString>) -> Stateful<Div> {
    pressable(id)
        .absolute()
        .occlude()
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

pub fn fit(window: &Window, (width, height): (f32, f32), cx: &mut App) {
    window.defer(cx, move |window, _| {
        window.resize(size(px(width), px(height)))
    });
}

#[cfg(not(windows))]
fn paint_edges(_: &Window) {}
#[cfg(windows)]
fn paint_edges(window: &Window) {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DwmSetWindowAttribute,
    };
    let Some(window) = hwnd(window) else {
        return;
    };
    let colour = DWMWA_COLOR_NONE;
    // SAFETY: the window exists, and the pointer and size describe one u32 that outlives the call.
    unsafe {
        let value = (&raw const colour).cast();
        DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR as u32, value, 4);
    }
}

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}

/// Windows still counts a window as visible when another one hides all of it.
#[cfg(windows)]
pub fn covered(window: &Window) -> bool {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GW_HWNDPREV, GetForegroundWindow, GetWindow, GetWindowRect,
    };
    let Some(ours) = hwnd(window) else {
        return false;
    };
    // SAFETY: these only read, they fail for a window that is gone, and each RECT outlives the call.
    unsafe {
        let place = |window: HWND| {
            let mut place = RECT::default();
            (GetWindowRect(window, &mut place) != 0).then_some(place)
        };
        let on_screen = |part: RECT| {
            part.left < part.right
                && part.top < part.bottom
                && !MonitorFromRect(&part, MONITOR_DEFAULTTONULL).is_null()
        };
        let next_above = |window: &HWND| {
            let above = GetWindow(*window, GW_HWNDPREV);
            (!above.is_null()).then_some(above)
        };
        let front = GetForegroundWindow();
        let (Some(over), Some(under)) = (place(front), place(ours)) else {
            return false;
        };
        let uncovered = [
            RECT {
                right: under.right.min(over.left),
                ..under
            },
            RECT {
                left: under.left.max(over.right),
                ..under
            },
            RECT {
                bottom: under.bottom.min(over.top),
                ..under
            },
            RECT {
                top: under.top.max(over.bottom),
                ..under
            },
        ];
        // Windows can change the order during the walk, which could then go round for ever.
        let mut above = std::iter::successors(next_above(&ours), next_above).take(5000);
        !uncovered.into_iter().any(on_screen) && above.any(|window| window == front)
    }
}
#[cfg(not(windows))]
pub fn covered(_: &Window) -> bool {
    false
}

pub fn tab_key(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.key == "tab" {
        match event.keystroke.modifiers.shift {
            true => window.focus_prev(cx),
            false => window.focus_next(cx),
        }
    }
}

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

pub struct Slider {
    value: f32,
    usual: f32,
    step: Option<f32>,
    dragging: bool,
    over: bool,
    grow: Spring,
    clock: Clock,
    track: Rc<Cell<(f32, f32)>>,
}

pub enum Slid {
    To(f32),
    Done,
}

impl EventEmitter<Slid> for Slider {}

const KNOB: f32 = 24.0;

impl Slider {
    pub fn new(value: f32, usual: f32) -> Self {
        Self {
            value,
            usual,
            step: None,
            dragging: false,
            over: false,
            grow: Spring::at(0.0),
            clock: Clock::default(),
            track: Rc::default(),
        }
    }

    pub fn with_places(mut self, places: u8) -> Self {
        self.step = Some(1.0 / f32::from(places - 1));
        self
    }

    pub fn set(&mut self, value: f32) {
        let value = value.clamp(0.0, 1.0);
        self.value = match self.step {
            Some(step) => (value / step).round() * step,
            None => value,
        };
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
                let step = slider.step.unwrap_or(0.05);
                let step = match event.keystroke.key.as_str() {
                    "left" | "down" => -step,
                    "right" | "up" => step,
                    _ => return,
                };
                slider.set(slider.value + step);
                cx.emit(Slid::To(slider.value));
                cx.notify();
                cx.emit(Slid::Done);
            }))
    }
}

pub struct Scrollbar {
    list: ScrollHandle,
    fades: bool,
    held: Option<f32>,
    over: bool,
}

const FADE: f32 = 40.0;
const SHORTEST: f32 = 36.0;
const MARGIN: f32 = 4.0;

struct Bar {
    top: f32,
    height: f32,
    room: f32,
    most: f32,
}

impl Scrollbar {
    pub fn new(list: ScrollHandle) -> Self {
        Self {
            list,
            fades: true,
            held: None,
            over: false,
        }
    }

    pub fn without_fades(mut self) -> Self {
        self.fades = false;
        self
    }

    fn bar(&self) -> Option<Bar> {
        let most = f32::from(self.list.max_offset().y);
        let view = f32::from(self.list.bounds().size.height);
        if most < 1.0 {
            return None;
        }
        let track = view - MARGIN * 2.0;
        let height = (track * view / (view + most)).max(SHORTEST);
        let room = (track - height).max(1.0);
        let top = f32::from(self.list.bounds().top()) + MARGIN;
        let top = top + room * self.scrolled() / most;
        Some(Bar {
            top,
            height,
            room,
            most,
        })
    }

    fn scrolled(&self) -> f32 {
        -f32::from(self.list.offset().y)
    }

    fn grab(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let Some(bar) = self.bar() else { return };
        let within = f32::from(y) - bar.top;
        let on_it = (0.0..bar.height).contains(&within);
        self.held = Some(if on_it { within } else { bar.height / 2.0 });
        self.drag(y, cx);
    }

    fn drag(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let (Some(held), Some(bar)) = (self.held, self.bar()) else {
            return;
        };
        let moved = f32::from(y) - held - bar.top;
        let to = self.scrolled() + moved / bar.room * bar.most;
        let to = point(px(0.), px(-to.clamp(0.0, bar.most)));
        self.list.set_offset(to);
        cx.notify();
    }

    fn draw(&self, window: &mut Window) {
        let Some(bar) = self.bar() else { return };
        let list = self.list.bounds();
        let mut fade = |top: Pixels, angle: f32, hidden: f32| {
            let part = Bounds::new(point(list.left(), top), size(list.size.width, px(FADE)));
            let edge = faint(rgb(BACK), (hidden / FADE).clamp(0.0, 1.0));
            let clear = linear_color_stop(faint(edge, 0.0), 0.0);
            let shades = linear_gradient(angle, clear, linear_color_stop(edge, 1.0));
            window.paint_quad(fill(part, shades));
        };
        if self.fades {
            fade(list.top(), 0.0, self.scrolled());
            let below = bar.most - self.scrolled();
            fade(list.bottom() - px(FADE), 180.0, below);
        }
        let busy = self.over || self.held.is_some();
        let width = if busy { 6.0 } else { 4.0 };
        let place = Bounds::new(
            point(list.right() - px(MARGIN + width), px(bar.top)),
            size(px(width), px(bar.height)),
        );
        let colour = faint(rgb(SOFT), if busy { 1.0 } else { 0.55 });
        window.paint_quad(fill(place, colour).corner_radii(px(width / 2.0)));
    }
}

impl Render for Scrollbar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = cx.entity();
        let drawing = canvas(
            |_, _, _| (),
            move |_, (), window, cx| {
                bar.read(cx).draw(window);
                let (moved, let_go) = (bar.downgrade(), bar.downgrade());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = moved.update(cx, |bar, cx| bar.drag(event.position.y, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        let _ = let_go.update(cx, |bar, cx| {
                            if bar.held.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
            },
        );
        let handle = div()
            .id("scrollbar")
            .absolute()
            .top_0()
            .right_0()
            .w(px(12.))
            .h_full()
            .on_hover(cx.listener(|bar, over, _, cx| {
                bar.over = *over;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|bar, event: &MouseDownEvent, _, cx| bar.grab(event.position.y, cx)),
            );
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(drawing.absolute().size_full())
            .child(handle)
    }
}

pub struct Dropdown {
    automatic: SharedString,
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
pub const GAP: f32 = 3.0;

impl Dropdown {
    pub fn new(automatic: impl Into<SharedString>, chosen: Option<Picked>) -> Self {
        Self {
            automatic: automatic.into(),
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

    pub fn show(&mut self, automatic: String, chosen: Option<Picked>) {
        self.automatic = automatic.into();
        self.chosen = chosen;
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
                        .w(px(16.))
                        .flex_none()
                        .children(same.then(|| icon(TICK, 16.))),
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
        let gone = self.chosen.as_ref().is_some_and(|chosen| {
            !self.choices.is_empty() && self.choices.iter().all(|d| d.id != chosen.id)
        });
        let gone = gone.then(|| {
            div()
                .flex_none()
                .font_weight(FontWeight::NORMAL)
                .text_size(px(13.))
                .text_color(rgb(SOFT))
                .child("Not connected")
        });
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
            .children(gone)
            .child(icon(DOWN, 16.))
            .on_click(cx.listener(|list, _, _, cx| {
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
