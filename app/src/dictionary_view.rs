use crate::field::Field;
use crate::theme::{SOFT, rgb};
use crate::ui::App;
use crate::widgets::{TITLE, frame, tab_key};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, Styled,
    Window, div, px,
};

pub const SIZE: (f32, f32) = (360.0, TITLE + 392.0);

pub struct DictionaryView {
    words: Entity<Field>,
}

impl DictionaryView {
    pub fn new(app: Entity<App>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let now = app.read(cx).settings.words.clone();
        let words = cx.new(|cx| Field::list("One on each line", &now, cx));
        words.update(cx, |field, cx| field.focus(window, cx));
        cx.observe(&words, move |_, words, cx| {
            let words = words.read(cx).text().to_string();
            app.update(cx, |app, cx| app.set_words(&words, cx));
        })
        .detach();
        Self { words }
    }
}

impl Render for DictionaryView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let about = div()
            .px(px(6.))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(rgb(SOFT))
            .child("Names and other words that Chvox should know, one on each line. It uses your changes straight away.");
        let all = div()
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(about)
            .child(self.words.clone());
        frame("Dictionary").on_key_down(tab_key).child(all)
    }
}
