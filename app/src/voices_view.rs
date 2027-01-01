use crate::clip;
use crate::field::{Field, Typed};
use crate::models::Model;
use crate::motion::faint;
use crate::pitch::MOST;
use crate::strip::height;
use crate::take::{ENOUGH, Take};
use crate::theme::{DARK, DISPLAY, HOVER, PANEL, RED, SOFT, TEXT, WARN, WHITE, rgb};
use crate::ui::App;
use crate::voices::{self, STORYTELLERS, VOICES, Voice};
use crate::widgets::{
    BIN, PLAY, STOP, Scrollbar, Slid, Slider, TICK, TITLE, button, fit, frame, icon, pressable,
    spinner, tab_key,
};
use gpui::{
    AppContext, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Window, div, point, px,
};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

const ROW: f32 = 44.0;
const GAP: f32 = 4.0;
const EDGE: f32 = 12.0;
const FOOT: f32 = 130.0;
const OUR_FOOT: f32 = 168.0;
const LIST: f32 = EDGE + (VOICES.len() as f32 + 0.5) * (ROW + GAP);
const OURS: f32 = EDGE + STORYTELLERS.len() as f32 * (ROW + GAP) - GAP;

pub fn size(model: Model) -> (f32, f32) {
    match model {
        Model::Storyteller => (360.0, TITLE + OURS + OUR_FOOT),
        Model::Standard => (360.0, TITLE + LIST + FOOT),
    }
}

const LISTEN: Duration = Duration::from_millis(50);
const LEAST: f32 = 5.0;
const LONGEST: f32 = 30.0;
const BARS: usize = 39;
/// From Alice's Adventures in Wonderland, by Lewis Carroll. It takes about 20 seconds to read.
const TEXT_TO_READ: &str = "Alice was beginning to get very tired of sitting by her sister on the bank, and of \
    having nothing to do: once or twice she had peeped into the book her sister was reading, but it had no pictures \
    or conversations in it, \u{201c}and what is the use of a book,\u{201d} thought Alice, \u{201c}without pictures \
    or conversations?\u{201d}";

pub struct VoicesView {
    app: Entity<App>,
    pitch: Entity<Slider>,
    name: Entity<Field>,
    adding: Adding,
    removing: Option<&'static str>,
    problem: Option<String>,
    fits: Model,
    scroll: ScrollHandle,
    bar: Entity<Scrollbar>,
}

enum Adding {
    No,
    Choosing,
    /// With how loud it was lately, newest last, and when it started.
    Recording(Take, VecDeque<f32>, Instant),
    Naming(Rc<Vec<f32>>),
}

impl VoicesView {
    pub fn new(app: Entity<App>, cx: &mut Context<Self>) -> Self {
        cx.observe(&app, |view, _, cx| view.show_pitch(cx)).detach();
        let pitch = cx.new(|_| Slider::new(0.5, 0.5).with_places(MOST as u8 * 2 + 1));
        cx.subscribe(&pitch, |view, _, slid, cx| {
            view.app.update(cx, |app, cx| match slid {
                Slid::To(place) => app.set_pitch(pitch_at(*place), cx),
                Slid::Done => app.use_voice(app.settings.heard(), cx),
            });
        })
        .detach();
        let name = cx.new(|cx| Field::new("Name", cx));
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&name, |view, _, typed, cx| match typed {
            Typed::Enter => view.add(cx),
            Typed::Escape => view.cancel(cx),
        })
        .detach();
        let scroll = ScrollHandle::new();
        let used = app.read(cx).settings.voice.id;
        let mut all = VOICES.iter().chain(voices::added());
        let row = all.position(|voice| voice.id == used).unwrap_or(0) as f32;
        let middle = EDGE + row * (ROW + GAP) + ROW / 2.0;
        scroll.set_offset(point(px(0.), px((LIST / 2.0 - middle).min(0.0))));
        let bar = cx.new(|_| Scrollbar::new(scroll.clone()));
        let fits = app.read(cx).settings.model;
        let mut view = Self {
            app,
            pitch,
            name,
            adding: Adding::No,
            removing: None,
            problem: None,
            fits,
            scroll,
            bar,
        };
        view.show_pitch(cx);
        view
    }

    fn show_pitch(&mut self, cx: &mut Context<Self>) {
        let settings = &self.app.read(cx).settings;
        let place = place_of(settings.pitch(settings.heard()));
        self.pitch.update(cx, |slider, cx| {
            slider.set(place);
            cx.notify();
        });
        cx.notify();
    }

    fn choose(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !matches!(self.adding, Adding::No) {
            return;
        }
        (self.adding, self.problem) = (Adding::Choosing, None);
        let asked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let path = match asked.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(problem)) => {
                    let problem = format!("No file could be chosen: {problem}");
                    let _ = view.update(cx, |view, cx| view.stop(Some(problem), cx));
                    return;
                }
                Err(_) => None,
            };
            let Some(path) = path else {
                let _ = view.update(cx, |view, cx| view.stop(None, cx));
                return;
            };
            let file = path.clone();
            let work = cx.background_spawn(async move { clip::read(&file) });
            let sound = work.await;
            let _ = view.update_in(cx, |view, window, cx| match sound {
                Ok(sound) => {
                    let name = path.file_stem().unwrap_or_default().to_string_lossy();
                    view.ask_name(sound, name.trim(), window, cx);
                }
                Err(problem) => view.stop(Some(problem), cx),
            });
        })
        .detach();
        cx.notify();
    }

    pub fn record(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !matches!(self.adding, Adding::No) {
            return;
        }
        let take = match self.app.update(cx, |app, _| app.take()) {
            Ok(take) => take,
            Err(problem) => return self.stop(Some(problem), cx),
        };
        let now = cx.background_executor().now();
        (self.adding, self.problem) = (Adding::Recording(take, [0.0; BARS].into(), now), None);
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(LISTEN).await;
                let goes_on = view.update_in(cx, |view, window, cx| view.follow_take(window, cx));
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn follow_take(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Adding::Recording(take, levels, started) = &mut self.adding else {
            return false;
        };
        let live = &self.app.read(cx).live;
        if !live.as_ref().is_some_and(|live| take.is_from(live)) {
            let problem = "Chvox stopped listening, so the recording ended.";
            self.stop(Some(problem.into()), cx);
            return false;
        }
        levels.push_back(take.catch_up());
        levels.pop_front();
        let waited = cx.background_executor().now() - *started;
        if !take.begun() && waited.as_secs_f32() >= LONGEST {
            self.stop(Some("Nothing was heard. Is your microphone on?".into()), cx);
            return false;
        }
        if take.seconds() >= LONGEST {
            self.end_take(window, cx);
            return false;
        }
        cx.notify();
        true
    }

    fn end_take(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let long_enough = |take: &Take| take.seconds() >= LEAST;
        if !matches!(&self.adding, Adding::Recording(take, ..) if long_enough(take)) {
            return;
        }
        let Adding::Recording(take, ..) = std::mem::replace(&mut self.adding, Adding::No) else {
            return;
        };
        match clip::of(&take.finish()) {
            Ok(sound) => self.ask_name(sound, "My voice", window, cx),
            Err(problem) => self.stop(Some(problem), cx),
        }
    }

    pub fn ask_name(
        &mut self,
        sound: Vec<f32>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sound = Rc::new(sound);
        let waiting = Rc::downgrade(&sound);
        self.app.update(cx, |app, _| app.naming = waiting);
        self.adding = Adding::Naming(sound);
        self.name
            .update(cx, |field, cx| field.suggest(name, window, cx));
        cx.notify();
    }

    fn stop(&mut self, problem: Option<String>, cx: &mut Context<Self>) {
        (self.adding, self.problem) = (Adding::No, problem);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.stop(None, cx);
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).text().trim().to_string();
        let Adding::Naming(sound) = &self.adding else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let added = self
            .app
            .update(cx, |app, cx| app.add_voice(&name, sound, cx));
        match added {
            Ok(()) => {
                self.scroll.scroll_to_bottom();
                self.stop(None, cx);
            }
            Err(problem) => self.problem = Some(problem),
        }
        cx.notify();
    }

    fn remove(&mut self, voice: &'static Voice, cx: &mut Context<Self>) {
        if self.removing.replace(voice.id) == Some(voice.id) {
            self.removing = None;
            let removed = self.app.update(cx, |app, cx| app.remove_voice(voice, cx));
            self.problem = removed.err();
        }
        cx.notify();
    }

    fn bin(&self, voice: &'static Voice, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bin = pressable(SharedString::from(format!("remove-{}", voice.id)))
            .flex_none()
            .h(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(14.))
            .on_click(cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                view.remove(voice, cx);
            }));
        match self.removing == Some(voice.id) {
            true => bin
                .px(px(12.))
                .bg(rgb(RED))
                .hover(|s| s.opacity(0.8))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(WHITE))
                .child("Remove?")
                .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                    view.removing = None;
                    cx.notify();
                })),
            false => bin
                .w(px(28.))
                .opacity(0.6)
                .hover(|s| s.opacity(1.0))
                .child(icon(BIN, 16.).text_color(rgb(TEXT))),
        }
    }

    fn pitch(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.app.read(cx).settings;
        let shown = match settings.pitch(settings.heard()) {
            pitch @ ..0 => format!("\u{2212}{}", -pitch),
            0 => "0".into(),
            pitch => format!("+{pitch}"),
        };
        div()
            .h(px(30.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child("Pitch")
            .child(div().flex_1().child(self.pitch.clone()))
            .child(div().flex_none().w(px(24.)).text_right().child(shown))
    }

    fn foot(&self, cx: &mut Context<Self>) -> Div {
        let small = |text: &str| {
            let colour = if self.problem.is_some() { WARN } else { SOFT };
            let text = self.problem.as_deref().unwrap_or(text).to_string();
            div()
                .px(px(6.))
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(rgb(colour))
                .child(text)
        };
        let foot = div()
            .flex_none()
            .px(px(EDGE))
            .pt(px(8.))
            .pb(px(EDGE))
            .flex()
            .flex_col();
        let model = self.app.read(cx).settings.model;
        if model == Model::Storyteller {
            let change = button("model", "Change the voice model", false)
                .justify_center()
                .on_click(cx.listener(|view, _, _, cx| {
                    view.app.update(cx, |app, cx| app.open_settings(cx));
                }));
            let name = model.name();
            let about = format!(
                "{name} has limited voice options. The standard model has more, and you can add your own to it."
            );
            return foot
                .child(self.pitch(cx))
                .child(small(&about).mt(px(8.)))
                .child(change.mt(px(14.)));
        }
        if !matches!(self.adding, Adding::Naming(_)) {
            let half = |id, label| button(id, label, false).flex_1().px_0().justify_center();
            let record = half("record", "Record a voice")
                .on_click(cx.listener(|view, _, window, cx| view.record(window, cx)));
            let choose = half("add", "Choose a file")
                .on_click(cx.listener(|view, _, window, cx| view.choose(window, cx)));
            let ways = div().flex().gap(px(8.)).child(record).child(choose);
            let about = small("Needs a clear recording of at least 5 seconds.");
            return foot
                .child(self.pitch(cx))
                .child(ways.mt(px(14.)))
                .child(about.mt(px(6.)).text_center());
        }
        let nameless = self.name.read(cx).text().trim().is_empty();
        let add = button("save", "Add", true)
            .flex_1()
            .justify_center()
            .opacity(if nameless { 0.4 } else { 1.0 })
            .on_click(cx.listener(|view, _, _, cx| view.add(cx)));
        let cancel = button("cancel", "Cancel", false)
            .flex_1()
            .justify_center()
            .on_click(cx.listener(|view, _, _, cx| view.cancel(cx)));
        foot.gap(px(10.))
            .child(self.name.clone())
            .child(small(
                "The recording stays on this computer. Only add a voice that you have permission to use.",
            ))
            .child(div().flex().gap(px(8.)).child(cancel).child(add))
    }

    fn recorder(&self, take: &Take, levels: &VecDeque<f32>, cx: &mut Context<Self>) -> Div {
        let (begun, seconds) = (take.begun(), take.seconds());
        let bar = |level: &f32| {
            div()
                .w(px(5.))
                .h(px((height(*level) * 44.0).max(5.0)))
                .rounded(px(2.5))
                .bg(faint(
                    rgb(TEXT),
                    if begun && *level > 0.0 { 1.0 } else { 0.25 },
                ))
        };
        let bars = div()
            .h(px(48.))
            .flex()
            .items_center()
            .justify_between()
            .children(levels.iter().map(bar));
        let advice = match seconds {
            _ if !begun => "Starts when you talk",
            ..LEAST => "Keep going",
            ..ENOUGH => "A little more is better",
            _ => "That\u{2019}s enough, finish when you like",
        };
        let time = div()
            .flex()
            .justify_between()
            .text_size(px(13.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("0:{:02}", seconds as u32)),
            )
            .child(div().text_color(rgb(SOFT)).child(advice));
        let heading = div()
            .font_family(DISPLAY)
            .font_weight(FontWeight::BOLD)
            .text_size(px(20.))
            .line_height(px(26.))
            .child("Read this aloud");
        let words = div()
            .text_size(px(16.))
            .line_height(px(25.))
            .child(TEXT_TO_READ);
        let small = |text: &'static str| {
            let text = div().child(text).text_color(rgb(SOFT));
            text.text_size(px(13.)).line_height(px(18.))
        };
        let cancel = button("cancel", "Cancel", false)
            .flex_1()
            .justify_center()
            .on_click(cx.listener(|view, _, _, cx| view.cancel(cx)));
        let done = button("done", "Done", true)
            .flex_1()
            .justify_center()
            .opacity(if seconds < LEAST { 0.4 } else { 1.0 })
            .on_click(cx.listener(|view, _, window, cx| view.end_take(window, cx)));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .px(px(EDGE + 6.0))
            .pt(px(16.))
            .pb(px(EDGE))
            .child(heading)
            .child(small("Or say anything else, in the voice that you want.").mt(px(2.)))
            .child(words.mt(px(12.)))
            .child(div().flex_1())
            .child(bars)
            .child(time.mt(px(6.)))
            .child(small("Others hear nothing while you record.").mt(px(12.)))
            .child(
                div()
                    .mt(px(12.))
                    .mx(px(-6.))
                    .flex()
                    .gap(px(8.))
                    .child(cancel)
                    .child(done),
            )
    }

    fn row(&self, voice: &'static Voice, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let app = self.app.read(cx);
        let used = voice.id == app.settings.heard().id;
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
                cx.stop_propagation();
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
            .child(match voice.is_added() && !changing {
                true => self.bin(voice, cx).into_any_element(),
                false => div()
                    .flex_none()
                    .text_size(px(13.))
                    .text_color(rgb(SOFT))
                    .child(if changing {
                        "Getting ready"
                    } else {
                        voice.about
                    })
                    .into_any_element(),
            })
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

fn place_of(pitch: i8) -> f32 {
    f32::from(pitch + MOST) / f32::from(MOST * 2)
}
fn pitch_at(place: f32) -> i8 {
    (place * f32::from(MOST * 2)).round() as i8 - MOST
}

impl Render for VoicesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.app.read(cx).settings.model;
        if std::mem::replace(&mut self.fits, model) != model {
            fit(window, size(model), cx);
            if !matches!(self.adding, Adding::Choosing | Adding::Naming(_)) {
                (self.adding, self.problem) = (Adding::No, None);
            }
        }
        if let Adding::Recording(take, levels, _) = &self.adding {
            let recorder = self.recorder(take, levels, cx);
            return frame("Voices").on_key_down(tab_key).child(recorder);
        }
        let all: Vec<_> = match model {
            Model::Storyteller => STORYTELLERS.iter().collect(),
            Model::Standard => VOICES.iter().chain(voices::added()).collect(),
        };
        let rows: Vec<_> = (all.into_iter())
            .map(|voice| self.row(voice, cx).into_any_element())
            .collect();
        let list = div()
            .id("list")
            .track_scroll(&self.scroll)
            .size_full()
            .overflow_y_scroll()
            .p(px(EDGE))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .children(rows);
        frame("Voices")
            .on_key_down(tab_key)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(self.bar.clone()),
            )
            .child(self.foot(cx))
    }
}
