//! The main window, and everything the windows share: what is going on and what can be done.
use crate::audio::{Devices, Lists};
use crate::engine::{NORMAL, level};
use crate::face::face;
use crate::keys::Pause;
use crate::models::{self, RECOGNISERS, Recogniser};
use crate::motion::{Clock, Spring, faint, mix};
use crate::session::{COLUMN, Event, Live, Session, Setup, Step, Stop};
use crate::settings::Settings;
use crate::settings_view::{self, SettingsView};
use crate::strip::{Colours, Picture, height, strip};
use crate::system::{self, NO_CABLE};
use crate::theme::{DARK, DISPLAY, HOVER, PANEL, RED, SOFT, TEXT, WARN, WHITE, load_fonts, rgb};
use crate::update::{self, Release};
use crate::voices::Voice;
use crate::voices_view::{self, VoicesView};
use crate::vox::{self, Vox};
use crate::widgets::{
    DOWN, GEAR, MIC, MUTED, PAUSE, SPEAKER, Slid, Slider, button, frame, icon, link, open_window,
    percent, pressable, spinner, tab_key, title_button, volume_slider,
};
use gpui::{
    AnyElement, AnyWindowHandle, AppContext, Application, ClipboardItem, Context, Div, Entity,
    FontWeight, InteractiveElement, IntoElement, ParentElement, QuitMode, Render,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (560.0, 284.0);
/// Height of the strip of sound.
const STRIP: f32 = 164.0;
/// The same when there is something to read below it.
const BAND: f32 = 72.0;
/// Size of the character.
const FACE: f32 = 128.0;
/// How long a problem stays on show.
const PROBLEM: Duration = Duration::from_secs(8);
/// How often to look for devices that were connected or unplugged.
pub const LOOK: Duration = Duration::from_secs(2);

/// Whose work is being downloaded, which has to be said.
const CREDIT: &str = "Uses Parakeet by NVIDIA (CC BY 4.0), VoXtream3 (CC BY-NC 4.0), \
                      VCTK (CC BY 4.0), audio.cpp and eSpeak NG.";

/// How long a step may take before saying why.
const SLOW: Duration = Duration::from_secs(5);
const STARTING: Step = Step {
    title: "Starting",
    about: "Looking for your sound devices.",
    slow: "Looking for your sound devices.",
    done: 0.0,
};

#[derive(Default)]
pub struct Download {
    pub done: AtomicU64,
    /// Seconds it still needs, about. 0 until that is known.
    pub left: AtomicU64,
    result: Mutex<Option<Result<(), String>>>,
}

pub enum Stage {
    Welcome(Option<String>),
    Downloading(Arc<Download>),
    Loading(Step),
    Running,
    /// With the name of the output that was picked, if it is that which is missing.
    NoCable(Option<String>),
    Stopped(String),
    /// Another copy is running, and two would talk over each other.
    Elsewhere,
}

/// A newer version of Chvox, and how far along it is.
pub enum Update {
    None,
    Found(Arc<Release>),
    /// Being fetched, and how many percent are done.
    Fetching(Arc<Release>, Arc<Download>, u64),
    Failed(Arc<Release>),
    /// Takes over once this version closes.
    Ready,
}

pub struct App {
    pub stage: Stage,
    pub update: Update,
    pub live: Option<Arc<Live>>,
    pub pause: Arc<Pause>,
    pub lists: Lists,
    /// The chosen voice is still getting ready.
    pub changing: bool,
    pub settings: Settings,
    /// Only shows things: nothing is started, saved or changed.
    pub idle: bool,
    /// The voice whose sample is playing, when that began and how long it is.
    pub playing: Option<(&'static str, Instant, Duration)>,
    /// The recogniser to change to, as soon as it is here and nothing is being loaded.
    pub wanted: Option<&'static Recogniser>,
    /// A recogniser being fetched while the voice goes on, and how many percent are done.
    pub fetching: Option<(&'static Recogniser, Arc<Download>, u64)>,
    pub models: PathBuf,
    session: Option<Session>,
    news: Option<Receiver<Event>>,
    /// Something worth knowing, and when it happened.
    problem: Option<(String, Instant)>,
    began: Instant,
    /// When the present step of the loading began, and how much is lit.
    step_began: Instant,
    loaded: Spring,
    /// When the download was last looked at, how far it was, and its speed in bytes a second.
    speed: (Instant, u64, f64),
    volume: Entity<Slider>,
    /// The settings and voices windows, once opened.
    windows: [Option<AnyWindowHandle>; 2],

    /// 0 while the voice is on, 1 while it is paused.
    off: Spring,
    /// 1 while the mouse is on the disc.
    over: Spring,
    /// The disc's bounce when pressed.
    press: Spring,
    over_disc: bool,
    clock: Clock,
    active: bool,
    /// Whether the strip was moving when last looked at.
    moving: bool,
    /// What the window's title says.
    titled: &'static str,
    _ticker: Task<()>,
}

impl App {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut app = Self::showing(Stage::Loading(STARTING), cx);
        app.idle = false;
        app.pause.watch();
        match app.settings.next {
            // Everything had arrived when Chvox was last closed, but it was not in use yet.
            Some(next) if next.ready(&app.models) => app.change_to(next),
            _ => app.begin(),
        }
        app.look_for_update(cx);
        app.wait_for_output(cx);
        app
    }

    /// Begins again by itself once there is somewhere for the voice to go.
    fn wait_for_output(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut found_before = false;
            loop {
                cx.background_executor().timer(LOOK).await;
                let choice = this.update(cx, |app: &mut Self, _| {
                    let waiting = matches!(app.stage, Stage::NoCable(_));
                    waiting.then(|| app.settings.devices.clone())
                });
                let Ok(choice) = choice else { return }; // the window has closed
                let Some(choice) = choice else {
                    found_before = false;
                    continue;
                };
                let look = async move { Devices::find(&choice).ok().map(|d| d.absent.is_empty()) };
                let found = cx.background_spawn(look).await;
                // The microphone of a headset may turn up a moment after the rest of it.
                if found == Some(true) || found.is_some() && found_before {
                    let _ = this.update(cx, |app, cx| {
                        if matches!(app.stage, Stage::NoCable(_)) {
                            app.begin();
                            cx.notify();
                        }
                    });
                }
                found_before = found.is_some();
            }
        })
        .detach();
    }

    /// A window that shows `stage` and starts nothing.
    pub fn showing(stage: Stage, cx: &mut Context<Self>) -> Self {
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                let ticked = this.update(cx, |app: &mut Self, cx| {
                    if app.tick() {
                        cx.notify();
                    }
                    app.pace()
                });
                let Ok(wait) = ticked else { return }; // the window has closed
                cx.background_executor().timer(wait).await;
            }
        });
        let settings = Settings::load();
        let volume = cx.new(|_| volume_slider(settings.volume));
        cx.subscribe(&volume, |app, _, slid, cx| match slid {
            Slid::To(place) => {
                app.settings.volume = place * 2.0;
                app.apply_volumes();
                cx.notify();
            }
            Slid::Done => app.save(),
        })
        .detach();
        Self {
            stage,
            update: Update::None,
            live: None,
            pause: Arc::default(),
            lists: Lists::default(),
            changing: false,
            settings,
            idle: true,
            playing: None,
            wanted: None,
            fetching: None,
            models: models::folder(),
            session: None,
            news: None,
            problem: None,
            began: Instant::now(),
            step_began: Instant::now(),
            loaded: Spring::at(0.0),
            speed: (Instant::now(), 0, 0.0),
            volume,
            windows: [None, None],
            off: Spring::at(0.0),
            over: Spring::at(0.0),
            press: Spring::at(0.0),
            over_disc: false,
            clock: Clock::default(),
            active: true,
            moving: false,
            titled: "",
            _ticker: ticker,
        }
    }

    /// Goes to whichever step is needed next; with nothing missing, starts listening.
    fn begin(&mut self) {
        if self.idle {
            return;
        }
        self.end();
        self.began = Instant::now();
        self.step_began = Instant::now();
        self.loaded = Spring::at(0.0);
        if !self.settings.recogniser.ready(&self.models) {
            self.stage = Stage::Welcome(None);
            return;
        }
        let setup = Setup {
            models: self.models.clone(),
            recogniser: self.settings.recogniser,
            voice: self.settings.voice,
            hear: self.settings.hear,
            volume: self.settings.volume,
            feedback: self.settings.feedback,
            sensitivity: self.settings.sensitivity,
            devices: self.settings.devices.clone(),
        };
        let (events, news) = channel();
        let session = Session::start(setup, self.pause.clone(), events);
        self.live = Some(session.live.clone());
        (self.session, self.news) = (Some(session), Some(news));
        self.stage = Stage::Loading(STARTING);
    }

    fn end(&mut self) {
        (self.session, self.live, self.news) = (None, None, None);
        (self.playing, self.problem) = (None, None);
    }

    pub fn save(&self) {
        if !self.idle {
            self.settings.save();
        }
    }

    fn download(&mut self, recogniser: &'static Recogniser) {
        if self.idle {
            return;
        }
        self.settings.recogniser = recogniser;
        (self.wanted, self.settings.next) = (None, None);
        self.save();
        self.speed = (Instant::now(), recogniser.have(&self.models), 0.0);
        self.stage = Stage::Downloading(self.fetch(recogniser));
    }

    /// Fetches whatever is missing to run with a recogniser, without waiting for it.
    fn fetch(&self, recogniser: &'static Recogniser) -> Arc<Download> {
        let download = Arc::new(Download::default());
        let (shared, folder) = (download.clone(), self.models.clone());
        std::thread::spawn(move || {
            let result = recogniser.download(&folder, &shared.done);
            *shared.result.lock().unwrap() = Some(result);
        });
        download
    }

    /// Changes to the recogniser that was asked for in the settings, once it can. Until then the voice
    /// goes on with the old one. Returns whether anything looks any different.
    fn follow_recogniser(&mut self) -> bool {
        if self.idle {
            return false;
        }
        if let Some((recogniser, download, percent)) = &mut self.fetching {
            let result = download.result.lock().unwrap().take();
            match result {
                Some(Ok(())) => self.fetching = None,
                Some(Err(problem)) => {
                    self.fetching = None;
                    // Still the next one in the settings, where it can be carried on with.
                    if self.wanted.take().is_some() {
                        self.warn(problem);
                    }
                }
                None => {
                    let now = recogniser.percent(download.done.load(Relaxed));
                    return std::mem::replace(percent, now) != now;
                }
            }
            return true;
        }
        // Loading twice at once would load the voice twice.
        if matches!(self.stage, Stage::Loading(_) | Stage::Downloading(_)) {
            return false;
        }
        let Some(recogniser) = self.wanted else {
            return false;
        };
        if recogniser.ready(&self.models) {
            // Loading takes a moment, and would cut off what is being said.
            if self.speaking() {
                return false;
            }
            self.change_to(recogniser);
        } else {
            self.fetching = Some((recogniser, self.fetch(recogniser), 0));
        }
        true
    }

    /// Loads another recogniser, which has to be here.
    fn change_to(&mut self, recogniser: &'static Recogniser) {
        // One that cannot be loaded may take the whole app down. So nothing on disk asks for it until it
        // has loaded, or that would happen at every start.
        (self.wanted, self.settings.next) = (None, None);
        self.save();
        self.settings.recogniser = recogniser;
        self.begin();
    }

    fn look_for_update(&self, cx: &mut Context<Self>) {
        let work = cx.background_spawn(async {
            update::tidy();
            update::check()
        });
        cx.spawn(async move |this, cx| {
            if let Some(release) = work.await {
                let _ = this.update(cx, |app, cx| {
                    app.update = Update::Found(Arc::new(release));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The next step of an update: fetch it, or else restart into it.
    fn use_update(&mut self, cx: &mut Context<Self>) {
        if self.idle {
            return;
        }
        let release = match &self.update {
            Update::Found(release) | Update::Failed(release) => release.clone(),
            Update::Ready => return cx.restart(),
            Update::None | Update::Fetching(..) => return,
        };
        let Some(app) = release.app.clone() else {
            return cx.open_url(update::PAGE);
        };
        let download = Arc::new(Download::default());
        let (shared, wanted) = (download.clone(), release.clone());
        std::thread::spawn(move || {
            let result = update::prepare(&wanted, &app, &shared.done);
            *shared.result.lock().unwrap() = Some(result);
        });
        self.update = Update::Fetching(release, download, 0);
        cx.notify();
    }

    // ---- What happens over time ----

    /// Works out how long the download still needs, once a second.
    fn time_download(&mut self) {
        if self.idle {
            return;
        }
        let Stage::Downloading(download) = &self.stage else {
            return;
        };
        let (last, before, speed) = self.speed;
        let seconds = last.elapsed().as_secs_f64();
        if seconds < 1.0 {
            return;
        }
        // What is on the disk, as `done` jumps at a file that was here before, in part or whole.
        let recogniser = self.settings.recogniser;
        let done = recogniser.have(&self.models);
        if done <= before {
            return;
        }
        let now = (done - before) as f64 / seconds;
        // Eased, so that the time does not jump about.
        let speed = if speed == 0.0 {
            now
        } else {
            speed * 0.8 + now * 0.2
        };
        let left = recogniser.total().saturating_sub(done) as f64 / speed;
        download.left.store(left.ceil() as u64, Relaxed);
        self.speed = (Instant::now(), done, speed);
    }

    /// Whether the strip is moving by itself.
    fn lively(&self) -> bool {
        match (&self.stage, &self.live) {
            (Stage::Loading(_) | Stage::Downloading(_), _) => true,
            (Stage::Running, Some(live)) => {
                let (columns, _) = live.columns();
                columns.iter().any(|(mic, voice)| mic.max(*voice) > 0.005)
            }
            _ => false,
        }
    }

    /// Whether others heard the voice within the last second, or you while it is paused. The room behind you
    /// is then heard as well, and is never quite silent.
    fn speaking(&self) -> bool {
        let second = (1.0 / COLUMN) as usize;
        let least = if self.pause.on() { 0.05 } else { 0.005 };
        self.live.as_ref().is_some_and(|live| {
            let (columns, _) = live.columns();
            columns.iter().take(second).any(|(_, voice)| *voice > least)
        })
    }

    /// Whether others hear you while the voice is paused, as they mostly do.
    fn passing(&self) -> bool {
        let passing = |live: &Arc<Live>| live.passing.load(Relaxed);
        self.live.as_ref().is_none_or(passing)
    }

    /// The taskbar shows this too, so it can be checked from inside a game.
    fn title(&self) -> &'static str {
        match (self.pause.on(), self.passing()) {
            (true, true) => "Paused, your own voice is on - Chvox",
            (true, false) => "Paused - Chvox",
            _ => "Chvox",
        }
    }

    /// How long to wait before looking again. Slower behind a game, to leave it the graphics card.
    fn pace(&self) -> Duration {
        Duration::from_millis(match (self.lively(), self.active) {
            (true, true) => 16,
            (true, false) => 100,
            _ => 50,
        })
    }

    /// Catches up with what has happened. Returns whether anything needs redrawing.
    fn tick(&mut self) -> bool {
        let mut changed =
            self.catch_up() | self.follow_update() | self.follow_recogniser() | self.follow_voice();
        self.time_download();
        if let Stage::Downloading(download) = &self.stage {
            let result = download.result.lock().unwrap().take();
            match result {
                Some(Ok(())) => self.begin(),
                Some(Err(problem)) => self.stage = Stage::Welcome(Some(problem)),
                None => {}
            }
        }
        let old = |(_, when): &(String, Instant)| when.elapsed() > PROBLEM;
        if self.problem.as_ref().is_some_and(old) {
            self.problem = None;
            changed = true;
        }
        // Drawn once more after it stops, to leave it at rest.
        let moving = self.lively();
        let moved = std::mem::replace(&mut self.moving, moving);
        changed || self.titled != self.title() || moving || moved
    }

    fn catch_up(&mut self) -> bool {
        let mut changed = false;
        while let Some(news) = &self.news {
            match news.try_recv() {
                Ok(event) => self.show(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.end();
                    self.stage = Stage::Stopped("Something went wrong inside Chvox.".into());
                }
            }
            changed = true;
        }
        changed
    }

    /// Whether an update that is being fetched looks any different.
    fn follow_update(&mut self) -> bool {
        let Update::Fetching(release, download, percent) = &mut self.update else {
            return false;
        };
        let result = download.result.lock().unwrap().take();
        match result {
            Some(Ok(())) => self.update = Update::Ready,
            Some(Err(problem)) => {
                self.update = Update::Failed(release.clone());
                self.warn(problem);
            }
            None => {
                let now = download.done.load(Relaxed) * 100 / release.size.max(1);
                return std::mem::replace(percent, now) != now;
            }
        }
        true
    }

    fn warn(&mut self, problem: String) {
        self.problem = Some((problem, Instant::now()));
    }

    pub fn show(&mut self, event: Event) {
        match event {
            Event::Loading(step) => {
                if !matches!(&self.stage, Stage::Loading(now) if now.title == step.title) {
                    self.step_began = Instant::now();
                }
                self.stage = Stage::Loading(step);
            }
            Event::Ready => {
                self.save();
                self.stage = Stage::Running;
            }
            Event::Notice(notice) => self.warn(notice),
            Event::Said {
                text,
                trouble: Some(reason),
                ..
            } => self.warn(format!("Not heard: \"{text}\" ({reason})")),
            Event::Said { .. } => {}
            Event::Stopped(stop) => {
                self.save();
                self.end();
                self.stage = match stop {
                    Stop::NoCable(picked) => Stage::NoCable(picked),
                    Stop::Problem(problem) => Stage::Stopped(problem),
                };
            }
        }
    }

    // ---- What people do ----

    pub fn devices_changed(&mut self) {
        self.save();
        match &self.live {
            Some(live) => live.use_devices(self.settings.devices.clone()),
            None if matches!(self.stage, Stage::Stopped(_) | Stage::NoCable(_)) => self.begin(),
            None => {}
        }
    }

    pub fn set_feedback(&mut self, on: bool) {
        self.settings.hear = on;
        self.save();
        if let Some(live) = &self.live {
            live.hear.store(on, Relaxed);
        }
    }

    pub fn set_feedback_volume(&mut self, volume: f32) {
        self.settings.feedback = volume;
        self.apply_volumes();
    }

    pub fn set_sensitivity(&mut self, sensitivity: f32) {
        self.settings.sensitivity = sensitivity;
        if let Some(live) = &self.live {
            live.set_sensitivity(sensitivity);
        }
    }

    fn apply_volumes(&self) {
        if let Some(live) = &self.live {
            live.set_volumes(self.settings.volume, self.settings.feedback);
        }
    }

    pub fn use_voice(&mut self, voice: &'static Voice, cx: &mut Context<Self>) {
        self.settings.voice = voice;
        self.save();
        if let Some(session) = &self.session {
            session.use_voice(voice);
        }
        self.follow_voice();
        cx.notify();
    }

    /// Whether another voice has begun or finished getting ready.
    fn follow_voice(&mut self) -> bool {
        if self.idle {
            return false;
        }
        let now = vox::get().is_some_and(Vox::changing);
        std::mem::replace(&mut self.changing, now) != now
    }

    /// Changes what recognises your words, which may have to be fetched first.
    pub fn use_recogniser(&mut self, recogniser: &'static Recogniser, cx: &mut Context<Self>) {
        self.wanted = (recogniser != self.settings.recogniser).then_some(recogniser);
        self.settings.next = self.wanted; // outlives this start, but is then only offered
        self.save(); // or the next start would pick one itself, and both may be here by then
        cx.notify();
    }

    /// Plays a voice's sample in the headset, or stops it if it is playing.
    pub fn preview(&mut self, voice: &'static Voice, cx: &mut Context<Self>) {
        cx.notify();
        let Some(live) = &self.live else { return };
        if let Some((id, ..)) = self.playing.take() {
            live.hush();
            if id == voice.id {
                return;
            }
        }
        let length = live.sample(&level(&voice.sample(), NORMAL));
        let playing = Some((voice.id, Instant::now(), length));
        self.playing = playing;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(length).await;
            let _ = this.update(cx, |app, cx| {
                if app.playing == playing {
                    app.playing = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        let app = cx.entity();
        self.open_once(0, cx, move |cx| {
            open_window(cx, "Settings", settings_view::SIZE, |_, cx| {
                SettingsView::new(app, cx)
            })
        });
    }

    fn open_voices(&mut self, cx: &mut Context<Self>) {
        let app = cx.entity();
        self.open_once(1, cx, move |cx| {
            open_window(cx, "Voices", voices_view::SIZE, |_, cx| {
                VoicesView::new(app, cx)
            })
        });
    }

    /// Brings a window forward, or opens it if it is not there.
    fn open_once(
        &mut self,
        which: usize,
        cx: &mut Context<Self>,
        open: impl FnOnce(&mut gpui::App) -> Task<Option<AnyWindowHandle>> + 'static,
    ) {
        let known = self.windows[which];
        cx.spawn(async move |this, cx| {
            if let Some(known) = known
                && known
                    .update(cx, |_, window, _| window.activate_window())
                    .is_ok()
            {
                return;
            }
            let opening = cx.update(open);
            let opened = opening.await;
            let _ = this.update(cx, |app, _| app.windows[which] = opened);
        })
        .detach();
    }

    // ---- What it looks like ----

    fn picture(&self) -> Picture {
        match (&self.stage, &self.live) {
            (Stage::Downloading(download), _) => {
                let total = self.settings.recogniser.total();
                Picture::Progress(download.done.load(Relaxed) as f32 / total as f32)
            }
            (Stage::Loading(_), _) => {
                Picture::Ripple(self.began.elapsed().as_secs_f32(), self.loaded.share())
            }
            (Stage::Running, Some(live)) => {
                let (columns, part) = live.columns();
                // Silence stays still, even when something else in the window is redrawn.
                let part = if self.lively() { part } else { 0.0 };
                Picture::Sound { columns, part }
            }
            _ => Picture::Progress(0.0),
        }
    }

    /// How far the sign on the character has appeared.
    fn icon_share(&self) -> f32 {
        self.over.share().max(self.off.share())
    }

    fn sound(&self) -> impl IntoElement + use<> {
        let off = self.off.share();
        let colours = Colours {
            mic: faint(rgb(TEXT), 0.4 - 0.2 * off),
            voice: faint(rgb(TEXT), 1.0 - 0.65 * off),
        };
        strip(self.picture(), colours)
    }

    /// The strip, with the character in the middle, which pauses the voice when pressed.
    fn stage_strip(&self, cx: &mut Context<Self>) -> Div {
        let off = self.off.share();
        let columns = self.live.as_ref().map(|live| live.columns().0);
        let loud = columns.map_or(0.0, |columns| {
            let newest = columns.iter().take(3).map(|(_, voice)| height(*voice));
            newest.fold(0.0, f32::max)
        });
        let size = FACE + self.press.now * 3.0;
        let inset = px((FACE - size) / 2.0);
        // Paused shows whether others hear you instead. Otherwise it shows what pressing would do.
        let sign = match (off > 0.5, self.passing()) {
            (true, true) => icon(MIC, 24.),
            (true, false) => icon(MUTED, 24.),
            _ => icon(PAUSE, 20.),
        };
        let badge = div()
            .absolute()
            .right(px(-6.))
            .bottom(px(18.))
            .size(px(42.))
            .rounded_full()
            .border_3()
            .border_color(rgb(WHITE))
            .bg(mix(rgb(DARK), rgb(RED), off))
            .flex()
            .items_center()
            .justify_center()
            .opacity(self.icon_share())
            .child(sign.text_color(rgb(WHITE)));
        let disc = pressable("disc")
            .absolute()
            .left(px((SIZE.0 - FACE) / 2.0))
            .top(px(18.))
            .size(px(FACE))
            .rounded(px(36.))
            .child(
                div()
                    .absolute()
                    .left(inset)
                    .top(inset)
                    .size(px(size))
                    .child(face(loud * (1.0 - off), off)),
            )
            .child(badge)
            .on_hover(cx.listener(|app, over, _, cx| {
                app.over_disc = *over;
                cx.notify();
            }))
            .on_click(cx.listener(|app, _, _, cx| {
                app.pause.toggle();
                app.press.speed = -22.0; // pressed in, then springs back
                cx.notify();
            }));
        let problem = self.problem.as_ref().map(|(problem, _)| {
            div()
                .absolute()
                .left_0()
                .bottom(px(2.))
                .w_full()
                .px(px(16.))
                .truncate()
                .text_size(px(13.))
                .text_color(rgb(WARN))
                .child(problem.clone())
        });
        div()
            .relative()
            .flex_none()
            .h(px(STRIP))
            .bg(rgb(PANEL))
            .child(self.sound())
            .child(disc)
            .children(problem)
    }

    fn running(&self, cx: &mut Context<Self>) -> Div {
        let volume = div()
            .flex_1()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(icon(SPEAKER, 24.))
            .child(div().flex_1().child(self.volume.clone()))
            .child(percent(self.settings.volume));
        let voice = pressable("voice")
            .flex_none()
            .w(px(236.))
            .h(px(44.))
            .px(px(18.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(22.))
            .bg(rgb(PANEL))
            .hover(|s| s.bg(rgb(HOVER)))
            .font_family(DISPLAY)
            .font_weight(FontWeight::BOLD)
            .text_size(px(17.6))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.settings.voice.name),
            )
            .child(match self.changing {
                true => spinner("changing", 16.).into_any_element(),
                false => icon(DOWN, 16.).into_any_element(),
            })
            .on_click(cx.listener(|app, _, _, cx| app.open_voices(cx)));
        let gear = pressable("settings")
            .flex_none()
            .size(px(44.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(PANEL))
            .hover(|s| s.bg(rgb(HOVER)))
            .child(icon(GEAR, 24.))
            .on_click(cx.listener(|app, _, _, cx| app.open_settings(cx)));
        let controls = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .p(px(16.))
            .child(volume)
            .child(div().flex().gap(px(10.)).child(voice).child(gear));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .child(self.stage_strip(cx))
            .child(controls)
    }

    /// In the title bar when there is a newer version, so that it never gets in the way.
    fn update_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let label = match &self.update {
            Update::None => return None,
            Update::Found(new) if new.app.is_none() => format!("Get version {}", new.version),
            Update::Found(new) => format!("Update to {}", new.version),
            Update::Fetching(_, _, percent) => format!("Updating, {percent}%"),
            Update::Failed(_) => "Update failed, try again".into(),
            Update::Ready => "Restart to update".into(),
        };
        let click = cx.listener(|app, _, _, cx| app.use_update(cx));
        Some(title_button("update", label).on_click(click))
    }

    /// Whatever has to happen before the voice can run.
    fn step(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = |title: &str, body: &str, problem: Option<&str>, row: Vec<AnyElement>| {
            let colour = if problem.is_some() { WARN } else { SOFT };
            let heading = div()
                .font_family(DISPLAY)
                .font_weight(FontWeight::BOLD)
                .text_size(px(22.))
                .line_height(px(26.))
                .child(title.to_string());
            let words = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(heading)
                .child(
                    div()
                        .text_color(rgb(colour))
                        .child(problem.unwrap_or(body).to_string()),
                )
                .children((!row.is_empty()).then(|| {
                    let row = div().children(row);
                    row.flex().items_center().gap(px(8.)).pt(px(8.))
                }));
            let asleep = f32::from(u8::from(problem.is_some()));
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .h(px(BAND))
                        .bg(rgb(PANEL))
                        .child(self.sound()),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(20.))
                        .px(px(20.))
                        .child(div().flex_none().size(px(96.)).child(face(0.0, asleep)))
                        .child(words),
                )
        };
        let again = |label: &'static str, main: bool, cx: &mut Context<Self>| {
            button("again", label, main).on_click(cx.listener(|app, _, _, cx| {
                app.begin();
                cx.notify();
            }))
        };
        let settings = |cx: &mut Context<Self>| {
            link("devices", "Settings")
                .ml(px(4.))
                .on_click(cx.listener(|app, _, _, cx| app.open_settings(cx)))
        };
        let news = self.problem.as_ref().map(|(news, _)| news.as_str());
        match &self.stage {
            Stage::Welcome(problem) => {
                let best = models::recommended();
                let choice = |recogniser: &'static Recogniser| {
                    let size = recogniser.total() as f64 / 1e9;
                    let label = format!("{}, {size:.1} GB", recogniser.name);
                    let about = match recogniser == best {
                        true => "Best for this computer",
                        false => recogniser.about,
                    };
                    // The one chosen before, if its download was interrupted.
                    let main = recogniser == self.settings.recogniser;
                    let get = button(recogniser.id, label, main)
                        .justify_center()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.download(recogniser);
                            cx.notify();
                        }));
                    let about = small(about).text_center();
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(get)
                        .child(about)
                };
                let choices = div().flex().gap(px(12.)).children(RECOGNISERS.map(choice));
                let credit = small(CREDIT);
                page(
                    "Welcome to Chvox",
                    "Pick what to download. You can change this in Settings.",
                    problem.as_deref(),
                    vec![
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(choices)
                            .children(problem.is_none().then_some(credit)) // no room for both
                            .into_any_element(),
                    ],
                )
            }
            Stage::Downloading(download) => {
                let done = download.done.load(Relaxed) / 1_000_000;
                let recogniser = self.settings.recogniser;
                let total = recogniser.total() / 1_000_000;
                let what = recogniser.fetching(download.done.load(Relaxed));
                let left = time_left(download.left.load(Relaxed));
                page(
                    "Downloading",
                    &format!("{what}, {done} of {total} MB{left}"),
                    None,
                    vec![],
                )
            }
            Stage::Loading(step) => {
                let slow = self.step_began.elapsed() > SLOW;
                let about = if slow { step.slow } else { step.about };
                page(step.title, about, news, vec![])
            }
            Stage::NoCable(Some(picked)) => page(
                "Output not connected",
                &format!("The voice goes to {picked}. Connect it, and Chvox carries on by itself."),
                None,
                vec![
                    button("other", "Choose another output", true)
                        .on_click(cx.listener(|app, _, _, cx| app.open_settings(cx)))
                        .into_any_element(),
                    again("Check again", false, cx).into_any_element(),
                ],
            ),
            Stage::NoCable(None) => {
                let get =
                    button("get-cable", NO_CABLE.button, true).on_click(|_, _, cx| match NO_CABLE
                        .does
                        .starts_with("https:")
                    {
                        true => cx.open_url(NO_CABLE.does),
                        false => {
                            cx.write_to_clipboard(ClipboardItem::new_string(NO_CABLE.does.into()))
                        }
                    });
                let about = NO_CABLE.about;
                page(
                    NO_CABLE.title,
                    &format!("{about} Or choose another output in Settings."),
                    news,
                    vec![
                        get.into_any_element(),
                        again("Check again", false, cx).into_any_element(),
                        settings(cx).into_any_element(),
                    ],
                )
            }
            Stage::Stopped(problem) => page(
                "Stopped",
                "",
                Some(news.unwrap_or(problem)),
                vec![
                    again("Try again", true, cx).into_any_element(),
                    settings(cx).into_any_element(),
                ],
            ),
            Stage::Elsewhere => page(
                "Chvox is already open",
                "Use the other window.",
                None,
                vec![],
            ),
            Stage::Running => div(),
        }
        .into_any_element()
    }
}

impl Render for App {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.active = window.is_window_active();
        let paused = self.pause.on();
        self.off.aim(f32::from(u8::from(paused)));
        self.over.aim(f32::from(u8::from(self.over_disc)));
        if let Stage::Loading(step) = &self.stage {
            self.loaded.aim(step.done);
        }
        self.clock.run(
            &mut [
                &mut self.off,
                &mut self.over,
                &mut self.press,
                &mut self.loaded,
            ],
            window,
            cx,
        );
        if self.titled != self.title() {
            self.titled = self.title();
            window.set_window_title(self.titled);
        }
        let body = match self.stage {
            Stage::Running => self.running(cx).into_any_element(),
            _ => self.step(cx),
        };
        frame("Chvox")
            .on_key_down(tab_key)
            .children(self.update_button(cx))
            .child(body)
    }
}

/// The smallest print.
fn small(text: &'static str) -> Div {
    let text = div().child(text).text_color(rgb(SOFT));
    text.text_size(px(11.)).line_height(px(14.))
}

/// How long is left, in words.
fn time_left(seconds: u64) -> String {
    match seconds {
        0 => String::new(),
        1..=9 => ", a few seconds left".into(),
        10..=55 => format!(", about {} seconds left", seconds.div_ceil(10) * 10),
        56..=90 => ", about a minute left".into(),
        _ => format!(", about {} minutes left", (seconds + 30) / 60),
    }
}

/// What every window of the app belongs to.
pub fn application() -> Application {
    let app = gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed);
    app.with_assets(crate::widgets::Pictures)
}

/// Opens the main window with whatever `build` makes. Closing it closes everything.
pub fn open(cx: &mut gpui::App, build: impl FnOnce(&mut Context<App>) -> App + 'static) {
    load_fonts(cx);
    cx.on_app_quit(|_| {
        update::swap();
        system::leave();
        async {}
    })
    .detach();
    open_window(cx, "Chvox", SIZE, |window, cx| {
        window.on_window_should_close(cx, |_, cx| {
            cx.quit();
            true
        });
        build(cx)
    })
    .detach();
    cx.activate(true);
}

/// Opens only the settings or the voices, for looking at them.
pub fn open_part(
    cx: &mut gpui::App,
    voices: bool,
    build: impl FnOnce(&mut Context<App>) -> App + 'static,
) {
    load_fonts(cx);
    let app = cx.new(build);
    if voices {
        open_window(cx, "Voices", voices_view::SIZE, |_, cx| {
            VoicesView::new(app, cx)
        })
        .detach();
    } else {
        open_window(cx, "Settings", settings_view::SIZE, |_, cx| {
            SettingsView::new(app, cx)
        })
        .detach();
    }
    cx.activate(true);
}

#[cfg(test)]
mod tests {
    use super::time_left;

    #[test]
    fn time_left_reads_naturally() {
        assert_eq!(time_left(0), "");
        assert_eq!(time_left(12), ", about 20 seconds left");
        assert_eq!(time_left(60), ", about a minute left");
        assert_eq!(time_left(91), ", about 2 minutes left");
        assert_eq!(time_left(600), ", about 10 minutes left");
    }
}
