use crate::audio::{Lists, Picked, is_cable};
use crate::models::{RECOGNISERS, Recogniser, recommended};
use crate::system;
use crate::theme::{HOVER, PANEL, SOFT, TEXT, WARN, rgb};
use crate::ui::{App, LOOK};
use crate::widgets::{
    Chosen, Dropdown, Scrollbar, Slid, Slider, Toggle, Toggled, button, frame, link, percent,
    pressable, tab_key, volume_slider,
};
use gpui::{
    AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

pub const SIZE: (f32, f32) = (600.0, 685.0);
const LISTEN: Duration = Duration::from_millis(100);

pub struct SettingsView {
    app: Entity<App>,
    mic: Entity<Dropdown>,
    sensitivity: Entity<Slider>,
    hears: bool,
    output: Entity<Dropdown>,
    headset: Entity<Dropdown>,
    feedback: Entity<Toggle>,
    level: Entity<Slider>,
    original: Entity<Toggle>,
    choosing: bool,
    /// Why no folder could be chosen.
    problem: Option<String>,
    recogniser: Entity<Dropdown>,
    unfinished: Option<(&'static Recogniser, u64)>,
    scroll: ScrollHandle,
    bar: Entity<Scrollbar>,
    shown: Option<Shown>,
}

#[derive(PartialEq)]
struct Shown {
    chosen: &'static Recogniser,
    used: &'static Recogniser,
    next: Option<&'static Recogniser>,
    fetching: bool,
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

        let sensitivity = cx.new(|_| Slider::new(settings.sensitivity, 1.0));
        cx.subscribe(&sensitivity, |view, _, slid, cx| {
            cx.notify();
            view.app.update(cx, |app, _| match slid {
                Slid::To(place) => app.set_sensitivity(*place),
                Slid::Done => app.save(),
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                let looked = this.update(cx, |view: &mut Self, cx| {
                    let live = &view.app.read(cx).live;
                    let hears = live.as_ref().is_some_and(|live| live.talking.load(Relaxed));
                    if std::mem::replace(&mut view.hears, hears) != hears {
                        cx.notify();
                    }
                });
                if looked.is_err() {
                    return;
                }
                cx.background_executor().timer(LISTEN).await;
            }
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

        let original = cx.new(|_| Toggle::new(settings.original));
        cx.subscribe(&original, |view, _, Toggled(on), cx| {
            view.app.update(cx, |app, _| {
                app.settings.original = *on;
                app.save();
            });
        })
        .detach();

        let recogniser = cx.new(|_| Dropdown::new("", None));
        cx.subscribe(&recogniser, |view, _, Chosen(other), cx| {
            let named = |r: &&Recogniser| other.as_ref().is_some_and(|o| o.id == r.id);
            let chosen = RECOGNISERS.into_iter().find(named);
            let chosen = chosen.unwrap_or_else(recommended);
            view.app
                .update(cx, |app, cx| app.use_recogniser(chosen, cx));
        })
        .detach();
        cx.observe(&app, |view, _, cx| view.show_recogniser(cx))
            .detach();

        let scroll = ScrollHandle::new();
        let bar = cx.new(|_| Scrollbar::new(scroll.clone()));
        let mut view = Self {
            app,
            mic,
            sensitivity,
            hears: false,
            output,
            headset,
            feedback,
            level,
            original,
            choosing: false,
            problem: None,
            recogniser,
            unfinished: None,
            scroll,
            bar,
            shown: None,
        };
        view.show_lists(lists, cx);
        view.show_recogniser(cx);
        if !view.app.read(cx).idle {
            cx.spawn(async move |this, cx| {
                let mut shown = None;
                loop {
                    let found = cx.background_spawn(async { Lists::find() }).await;
                    let open = this.update(cx, |view: &mut Self, cx| {
                        if shown.as_ref() != Some(&found) {
                            view.show_lists(found.clone(), cx);
                        }
                    });
                    if open.is_err() {
                        return;
                    }
                    shown = Some(found);
                    cx.background_executor().timer(LOOK).await;
                }
            })
            .detach();
        }
        view
    }

    fn show_lists(&mut self, lists: Lists, cx: &mut Context<Self>) {
        let real = |all: &[Picked]| {
            all.iter()
                .filter(|d| !is_cable(&d.name))
                .cloned()
                .collect::<Vec<_>>()
        };
        let (mics, headsets) = (real(&lists.mics), real(&lists.outputs));
        self.mic.update(cx, |list, _| list.set_choices(mics));
        let mut outputs = vec![Picked::nobody()];
        outputs.extend(lists.outputs);
        self.output.update(cx, |list, _| list.set_choices(outputs));
        self.headset
            .update(cx, |list, _| list.set_choices(headsets));
        cx.notify();
    }

    fn show_recogniser(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let app = self.app.read(cx);
        let used = app.settings.recogniser;
        let chosen = app.wanted.unwrap_or(used);
        let now = Some(Shown {
            chosen,
            used,
            next: app.settings.next,
            fetching: app.fetching.is_some(),
        });
        if self.shown == now {
            return;
        }
        self.shown = now;
        let missing = |r: &'static Recogniser| r.missing(&app.models).div_ceil(1_000_000);
        let next = app.settings.next.filter(|_| app.wanted.is_none());
        self.unfinished = next.map(|r| (r, missing(r))).filter(|(_, mb)| *mb > 0);
        let best = recommended();
        let label = |recogniser: &'static Recogniser| {
            let missing = missing(recogniser);
            let mut notes = vec![];
            if recogniser == best {
                notes.push("recommended".to_string());
            }
            if missing > 0 {
                notes.push(format!("downloads {missing} MB"));
            }
            match notes.is_empty() {
                true => recogniser.name.to_string(),
                false => format!("{} ({})", recogniser.name, notes.join(", ")),
            }
        };
        let picked = |recogniser: &'static Recogniser| Picked {
            id: recogniser.id.into(),
            name: label(recogniser),
        };
        let others = RECOGNISERS.into_iter().filter(|r| *r != best);
        let others: Vec<Picked> = others.map(picked).collect();
        let (automatic, chosen) = (label(best), (chosen != best).then(|| picked(chosen)));
        self.recogniser.update(cx, |list, cx| {
            list.set_choices(others);
            list.show(automatic, chosen);
            cx.notify();
        });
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

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.choosing, true) {
            return;
        }
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |view, cx| {
            let answer = asked.await;
            let _ = view.update(cx, |view, cx| {
                (view.choosing, view.problem) = (false, None);
                match answer {
                    Ok(Ok(Some(paths))) => view.app.update(cx, |app, _| {
                        app.settings.recordings = paths.into_iter().next();
                        app.save();
                    }),
                    Ok(Err(e)) => view.problem = Some(format!("No folder could be chosen: {e}")),
                    Ok(Ok(None)) | Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn dictionary(&self, cx: &mut Context<Self>) -> Div {
        let words = &self.app.read(cx).settings.words;
        let text = match words.lines().filter(|line| !line.trim().is_empty()).count() {
            0 => "No words in dictionary".into(),
            1 => "1 word in dictionary".into(),
            count => format!("{count} words in dictionary"),
        };
        let open = opener("dictionary", text, "Edit").on_click(cx.listener(|view, _, _, cx| {
            view.app.update(cx, |app, cx| app.open_dictionary(cx));
        }));
        div().flex().child(open)
    }

    fn folder(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.app.read(cx).settings;
        let folder = settings.recordings_folder();
        let (colour, text) = match &self.problem {
            Some(problem) => (WARN, problem.clone()),
            None => (TEXT, settings.recordings_name()),
        };
        let choose = opener("folder", text, "Change")
            .text_color(rgb(colour))
            .on_click(cx.listener(|view, _, _, cx| view.choose_folder(cx)));
        let open = link("open", "Open").on_click(move |_, _, cx| {
            let _ = std::fs::create_dir_all(&folder);
            cx.open_with_system(&folder);
        });
        div()
            .flex()
            .items_center()
            .gap(px(18.))
            .child(choose)
            .child(open)
    }
}

/// Shows what is chosen, and opens something else to change it.
fn opener(id: &'static str, text: String, action: &'static str) -> Stateful<Div> {
    pressable(id)
        .flex_1()
        .min_w_0()
        .h(px(42.))
        .px(px(18.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(px(21.))
        .bg(rgb(PANEL))
        .font_weight(FontWeight::SEMIBOLD)
        .hover(|s| s.bg(rgb(HOVER)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis_start()
                .child(text),
        )
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::NORMAL)
                .text_size(px(13.))
                .text_color(rgb(SOFT))
                .child(action),
        )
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

fn unfinished(
    recogniser: &'static Recogniser,
    missing: u64,
    cx: &mut Context<SettingsView>,
) -> Div {
    let carry_on = button("carry-on", "Carry on downloading", false)
        .h(px(28.))
        .px(px(14.))
        .rounded(px(14.))
        .text_size(px(13.))
        .on_click(cx.listener(move |view, _, _, cx| {
            view.app
                .update(cx, |app, cx| app.use_recogniser(recogniser, cx));
        }));
    remark(format!("{} has {missing} MB to go.", recogniser.name))
        .flex()
        .items_center()
        .justify_between()
        .mb(px(-8.))
        .child(carry_on)
}

fn remark(text: impl Into<SharedString>) -> Div {
    div()
        .pl(px(168.))
        .text_size(px(13.))
        .text_color(rgb(SOFT))
        .child(text.into())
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
        let app = self.app.read(cx);
        let sensitivity = div()
            .flex()
            .items_center()
            .gap(px(18.))
            .child(div().flex_1().child(self.sensitivity.clone()))
            .child(percent(app.settings.sensitivity));
        let light = div()
            .size(px(8.))
            .rounded_full()
            .bg(gpui::rgb(app.settings.voice.colour));
        let hears = match self.hears {
            true => remark("It hears something now.").child(light),
            false => remark("Turn this down if it picks up background noise."),
        };
        let output = &app.settings.devices.cable;
        let heard = match output.as_ref().is_some_and(Picked::is_nobody) {
            true => "The voice is not sent to other apps. You can still record it.",
            false => system::CALL_MIC,
        };
        let used = app.settings.recogniser;
        let about = match &app.fetching {
            Some((.., percent)) if app.wanted.is_some() => {
                format!("Downloading, {percent}%. {} is used until then.", used.name)
            }
            _ if app.wanted.is_some() && app.recording.is_some() => {
                format!("{} is used until your recording ends.", used.name)
            }
            _ => format!("{}.", app.wanted.unwrap_or(used).about),
        };
        let about = match self.unfinished {
            Some((recogniser, missing)) => unfinished(recogniser, missing, cx),
            None => remark(about),
        };
        let about_original = div()
            .text_size(px(13.))
            .text_color(rgb(SOFT))
            .child("Also saves your own voice, in a second file.");
        let original = div()
            .flex()
            .items_center()
            .gap(px(18.))
            .child(self.original.clone())
            .child(about_original);
        let all = div()
            .flex()
            .flex_col()
            .px(px(24.))
            .py(px(18.))
            .gap(px(14.))
            .child(row("Microphone", self.mic.clone()))
            .child(row("Sensitivity", sensitivity))
            .child(hears.flex().items_center().gap(px(8.)).mt(px(-8.)))
            .child(row("Output", self.output.clone()))
            .child(remark(heard).mt(px(-8.)))
            .child(row("Headphones", self.headset.clone()))
            .child(rule())
            .child(row("Recognition", self.recogniser.clone()))
            .child(about.mt(px(-8.)))
            .child(row("Dictionary", self.dictionary(cx)))
            .child(row("Feedback", feedback))
            .child(rule())
            .child(row("Recordings", self.folder(cx)))
            .child(row("Original voice", original));
        // Only a small screen has no room for all of it.
        let list = div()
            .id("all")
            .track_scroll(&self.scroll)
            .size_full()
            .overflow_y_scroll()
            .child(all);
        frame("Settings").on_key_down(tab_key).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(self.bar.clone()),
        )
    }
}
