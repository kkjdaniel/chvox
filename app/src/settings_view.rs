//! The settings window.
use crate::audio::{Lists, Picked, is_cable};
use crate::system;
use crate::theme::{PANEL, SOFT, rgb};
use crate::ui::App;
use crate::widgets::{
    Chosen, Dropdown, Slid, Slider, Toggle, Toggled, frame, percent, tab_key, volume_slider,
};
use gpui::{
    AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Window, div, px,
};

pub const SIZE: (f32, f32) = (600.0, 336.0);

pub struct SettingsView {
    app: Entity<App>,
    mic: Entity<Dropdown>,
    output: Entity<Dropdown>,
    headset: Entity<Dropdown>,
    feedback: Entity<Toggle>,
    level: Entity<Slider>,
}

impl SettingsView {
    pub fn new(app: Entity<App>, cx: &mut Context<Self>) -> Self {
        let (settings, lists) = (app.read(cx).settings.clone(), app.read(cx).lists.clone());
        let devices = settings.devices;
        let mic = cx.new(|_| Dropdown::new(system::DEFAULT, devices.mic));
        let output = cx.new(|_| Dropdown::new(system::CABLES[0], devices.cable));
        let headset = cx.new(|_| Dropdown::new(system::DEFAULT, devices.headset));
        cx.subscribe(&mic, |view, _, Chosen(device), cx| {
            view.choose(device, cx, |d| &mut d.mic)
        })
        .detach();
        cx.subscribe(&output, |view, _, Chosen(device), cx| {
            view.choose(device, cx, |d| &mut d.cable)
        })
        .detach();
        cx.subscribe(&headset, |view, _, Chosen(device), cx| {
            view.choose(device, cx, |d| &mut d.headset)
        })
        .detach();

        let feedback = cx.new(|_| Toggle::new(settings.hear));
        cx.subscribe(&feedback, |view, _, Toggled(on), cx| {
            view.app.update(cx, |app, _| app.set_feedback(*on));
        })
        .detach();
        let level = cx.new(|_| volume_slider(settings.feedback));
        cx.subscribe(&level, |view, _, slid, cx| {
            cx.notify();
            view.app.update(cx, |app, _| match slid {
                Slid::To(place) => app.set_feedback_volume(place * 2.0),
                Slid::Done => app.save(),
            });
        })
        .detach();

        let mut view = Self {
            app,
            mic,
            output,
            headset,
            feedback,
            level,
        };
        view.show_lists(lists, cx);
        // Looking devices up can take a moment, so the window does not wait for it.
        if !view.app.read(cx).idle {
            let work = cx.background_spawn(async { Lists::find() });
            cx.spawn(async move |this, cx| {
                let lists = work.await;
                let _ = this.update(cx, |view: &mut Self, cx| view.show_lists(lists, cx));
            })
            .detach();
        }
        view
    }

    fn show_lists(&mut self, lists: Lists, cx: &mut Context<Self>) {
        // Never offer the cable where it would feed the voice back into itself.
        let real = |all: &[Picked]| {
            all.iter()
                .filter(|d| !is_cable(&d.name))
                .cloned()
                .collect::<Vec<_>>()
        };
        let (mics, headsets) = (real(&lists.mics), real(&lists.outputs));
        self.mic.update(cx, |list, _| list.set_choices(mics));
        self.output
            .update(cx, |list, _| list.set_choices(lists.outputs));
        self.headset
            .update(cx, |list, _| list.set_choices(headsets));
        cx.notify();
    }

    fn choose(
        &mut self,
        device: &Option<Picked>,
        cx: &mut Context<Self>,
        which: fn(&mut crate::audio::Choice) -> &mut Option<Picked>,
    ) {
        self.app.update(cx, |app, cx| {
            *which(&mut app.settings.devices) = device.clone();
            app.devices_changed();
            cx.notify();
        });
    }
}

fn row(name: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .min_h(px(42.))
        .child(
            div()
                .w(px(150.))
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// A quieter line under a control, in line with it.
fn remark(text: &'static str) -> Div {
    div()
        .pl(px(168.))
        .text_size(px(13.))
        .text_color(rgb(SOFT))
        .child(text)
}

fn rule() -> Div {
    div().h(px(2.)).w_full().bg(rgb(PANEL))
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let feedback = div()
            .flex()
            .items_center()
            .gap(px(18.))
            .child(self.feedback.clone())
            .child(div().flex_1().child(self.level.clone()))
            .child(percent(self.app.read(cx).settings.feedback));
        frame("Settings").on_key_down(tab_key).child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .px(px(24.))
                .pt(px(18.))
                .gap(px(14.))
                .child(row("Microphone", self.mic.clone()))
                .child(row("Output", self.output.clone()))
                .child(remark(system::CALL_MIC).mt(px(-8.)))
                .child(row("Headphones", self.headset.clone()))
                .child(rule())
                .child(row("Feedback", feedback)),
        )
    }
}
