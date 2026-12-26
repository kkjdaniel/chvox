//! The voices window: a row for each voice, to hear it and to choose it.
use crate::theme::{DARK, DISPLAY, HOVER, PANEL, SOFT, rgb};
use crate::ui::App;
use crate::voices::{VOICES, Voice};
use crate::widgets::{PLAY, STOP, TICK, TITLE, frame, icon, pressable, spinner, tab_key};
use gpui::{
    Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

const ROW: f32 = 44.0;
const GAP: f32 = 4.0;
const EDGE: f32 = 12.0;
/// Just big enough for every voice.
pub const SIZE: (f32, f32) = (
    360.0,
    TITLE + EDGE * 2.0 + VOICES.len() as f32 * (ROW + GAP) - GAP,
);

pub struct VoicesView {
    app: Entity<App>,
}

impl VoicesView {
    pub fn new(app: Entity<App>, cx: &mut Context<Self>) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        Self { app }
    }

    fn row(&self, voice: &'static Voice, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let app = self.app.read(cx);
        let used = voice.id == app.settings.voice.id;
        let changing = used && app.changing;
        let playing = app.playing.is_some_and(|(id, ..)| id == voice.id);
        let sign = match playing {
            true => STOP,
            false => PLAY,
        };
        let play = pressable(SharedString::from(format!("play-{}", voice.id)))
            .flex_none()
            .size(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(gpui::rgb(voice.colour))
            .hover(|s| s.opacity(0.8))
            .child(icon(sign, 14.).text_color(rgb(DARK)))
            .on_click(cx.listener(move |view, _, _, cx| {
                cx.stop_propagation(); // hearing a voice is not choosing it
                view.app.update(cx, |app, cx| app.preview(voice, cx));
            }));
        let name = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_family(DISPLAY)
            .font_weight(FontWeight::BOLD)
            .text_size(px(16.))
            .child(voice.name);
        let row = pressable(SharedString::from(format!("voice-{}", voice.id)))
            .flex_none()
            .h(px(ROW))
            .pl(px(6.))
            .pr(px(14.))
            .flex()
            .items_center()
            .gap(px(11.))
            .rounded(px(ROW / 2.0))
            .child(play)
            .child(name)
            .child(
                div()
                    .flex_none()
                    .text_size(px(13.))
                    .text_color(rgb(SOFT))
                    .child(if changing {
                        "Getting ready"
                    } else {
                        voice.about
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(16.))
                    .children((used && !changing).then(|| icon(TICK, 16.)))
                    .children(changing.then(|| spinner("changing", 16.))),
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                view.app.update(cx, |app, cx| app.use_voice(voice, cx));
            }));
        match used {
            true => row.bg(rgb(PANEL)),
            false => row.hover(|s| s.bg(rgb(HOVER))),
        }
    }
}

impl Render for VoicesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = VOICES
            .iter()
            .map(|voice| self.row(voice, cx).into_any_element())
            .collect();
        frame("Voices").on_key_down(tab_key).child(
            div()
                .id("list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(EDGE))
                .flex()
                .flex_col()
                .gap(px(GAP))
                .children(rows),
        )
    }
}
