use crate::audio::{Devices, Lists};
use crate::dictionary_view::{self, DictionaryView};
use crate::engine::{NORMAL, level};
use crate::face::face;
use crate::keys::Pause;
use crate::models::{self, Model, RECOGNISERS, Recogniser, Way};
use crate::motion::{Clock, Spring, faint, mix};
use crate::recording::Recording;
use crate::session::{COLUMN, Event, Live, Session, Setup, Step, Stop};
use crate::settings::Settings;
use crate::settings_view::{self, SettingsView};
use crate::strip::{Colours, Picture, passing, strip};
use crate::system::{self, NO_CABLE};
use crate::take::Take;
use crate::theme::{
    BACK, DARK, DISPLAY, HOVER, PANEL, RED, SOFT, TEXT, WARN, WHITE, load_fonts, rgb,
};
use crate::update::{self, Release};
use crate::voices::{self, VOICES, Voice};
use crate::voices_view::{self, VoicesView};
use crate::vox::{self, Vox};
use crate::widgets::{
    DOWN, GEAR, MIC, MUTED, PAUSE, RECORD, SPEAKER, STOP, Slid, Slider, button, frame, icon, link,
    open_window, percent, pressable, spinner, tab_key, title_button, volume_slider,
};
use gpui::{
    AnyElement, AnyWindowHandle, AppContext, Application, ClipboardItem, Context, Div, Entity,
    FontWeight, InteractiveElement, IntoElement, ParentElement, QuitMode, Render,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use std::path::PathBuf;
use std::rc::Weak;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SIZE: (f32, f32) = (600.0, 284.0);
const STRIP: f32 = 164.0;
const BAND: f32 = 72.0;
const FACE: f32 = 128.0;
const NEWS: Duration = Duration::from_secs(8);
pub const LOOK: Duration = Duration::from_secs(2);

const CREDIT: &str = "Uses Parakeet by NVIDIA (CC BY 4.0), VoXtream3 (CC BY-NC 4.0), \
                      VCTK and Hi-Fi TTS (CC BY 4.0), audio.cpp and eSpeak NG.";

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
    pub left: AtomicU64,
    result: Mutex<Option<Result<(), String>>>,
}

pub enum Stage {
    Welcome(Option<String>),
    Downloading(Arc<Download>),
    Loading(Step),
    Running,
    NoCable(Option<String>),
    Stopped(String),
    Elsewhere,
}

pub enum Update {
    None,
    Found(Arc<Release>),
    Fetching(Arc<Release>, Arc<Download>, u64),
    Failed(Arc<Release>),
    Ready,
}

pub struct Ended {
    pub text: String,
    pub file: Option<PathBuf>,
    pub until: Option<Instant>,
}

pub struct App {
    pub stage: Stage,
    pub update: Update,
    pub live: Option<Arc<Live>>,
    pub pause: Arc<Pause>,
    pub lists: Lists,
    pub changing: bool,
    pub settings: Settings,
    pub idle: bool,
    pub playing: Option<(&'static str, Instant, Duration)>,
    pub wanted: Option<Way>,
    pub fetching: Option<(Way, Arc<Download>, u64)>,
    pub models: PathBuf,
    session: Option<Session>,
    news: Option<Receiver<Event>>,
    problem: Option<(String, Instant)>,
    pub recording: Option<Recording>,
    /// A new voice that waits for its name.
    pub naming: Weak<Vec<f32>>,
    recorded: u64,
    pub ended: Option<Ended>,
    began: Instant,
    step_began: Instant,
    loaded: Spring,
    speed: (Instant, u64, f64),
    volume: Entity<Slider>,
    windows: [Option<AnyWindowHandle>; 3],

    off: Spring,
    over: Spring,
    press: Spring,
    over_disc: bool,
    clock: Clock,
    main: Option<AnyWindowHandle>,
    in_front: bool,
    moving: bool,
    titled: &'static str,
    _ticker: Task<()>,
}

impl App {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut app = Self::showing(Stage::Loading(STARTING), cx);
        app.idle = false;
        app.pause.watch();
        match app.settings.next {
            Some(next) if next.files().ready(&app.models) => app.change_to(next),
            _ => app.begin(),
        }
        app.look_for_update(cx);
        app.wait_for_output(cx);
        app
    }

    fn wait_for_output(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut found_before = false;
            loop {
                cx.background_executor().timer(LOOK).await;
                let choice = this.update(cx, |app: &mut Self, _| {
                    let waiting = matches!(app.stage, Stage::NoCable(_));
                    waiting.then(|| app.settings.devices.clone())
                });
                let Ok(choice) = choice else { return };
                let Some(choice) = choice else {
                    found_before = false;
                    continue;
                };
                let look = async move { Devices::find(&choice).ok().map(|d| d.absent.is_empty()) };
                let found = cx.background_spawn(look).await;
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

    pub fn showing(stage: Stage, cx: &mut Context<Self>) -> Self {
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                let ticked = this.update(cx, |app: &mut Self, cx| {
                    if app.look_in_front(cx) | app.tick() {
                        cx.notify();
                    }
                    app.pace()
                });
                let Ok(wait) = ticked else { return };
                cx.background_executor().timer(wait).await;
            }
        });
        cx.on_app_quit(|app, _| {
            app.recording = None;
            async {}
        })
        .detach();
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
            recording: None,
            naming: Weak::new(),
            recorded: 0,
            ended: None,
            began: Instant::now(),
            step_began: Instant::now(),
            loaded: Spring::at(0.0),
            speed: (Instant::now(), 0, 0.0),
            volume,
            windows: [None; 3],
            off: Spring::at(0.0),
            over: Spring::at(0.0),
            press: Spring::at(0.0),
            over_disc: false,
            clock: Clock::default(),
            main: None,
            in_front: true,
            moving: false,
            titled: "",
            _ticker: ticker,
        }
    }

    fn begin(&mut self) {
        if self.idle {
            return;
        }
        self.end();
        self.began = Instant::now();
        self.step_began = Instant::now();
        self.loaded = Spring::at(0.0);
        if !self.settings.way().files().ready(&self.models) && !self.make_do() {
            self.stage = Stage::Welcome(None);
            return;
        }
        let setup = Setup {
            way: self.settings.way(),
            models: self.models.clone(),
            voice: self.settings.tuned(self.settings.voice),
            storyteller: (
                voices::storyteller(self.settings.storyteller.id).unwrap_or(0),
                self.settings.pitch(self.settings.storyteller),
            ),
            hear: self.settings.hear,
            volume: self.settings.volume,
            feedback: self.settings.feedback,
            sensitivity: self.settings.used_sensitivity(),
            words: self.settings.words.clone(),
            devices: self.settings.devices.clone(),
        };
        let (events, news) = channel();
        let session = Session::start(setup, self.pause.clone(), events);
        self.live = Some(session.live.clone());
        (self.session, self.news) = (Some(session), Some(news));
        self.stage = Stage::Loading(STARTING);
    }

    fn make_do(&mut self) -> bool {
        let wanted = self.settings.way();
        let standard = Way {
            model: Model::Standard,
            ..wanted
        };
        let can = wanted != standard && standard.files().ready(&self.models);
        if can {
            self.settings.use_way(standard);
            (self.wanted, self.settings.next) = (Some(wanted), Some(wanted));
        }
        can
    }

    fn end(&mut self) {
        if let Some(result) = self.recording.take().and_then(Recording::finish) {
            let (text, file) = match result {
                Ok(path) => ("Recording ended early and was saved.".into(), Some(path)),
                Err(problem) => (problem, None),
            };
            self.ended = Some(Ended {
                text,
                file,
                until: None,
            });
        }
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
        let way = Way {
            model: Model::Standard,
            recogniser,
        };
        self.settings.use_way(way);
        (self.wanted, self.settings.next) = (None, None);
        self.save();
        self.speed = (Instant::now(), way.files().have(&self.models), 0.0);
        self.stage = Stage::Downloading(self.fetch(way));
    }

    fn fetch(&self, way: Way) -> Arc<Download> {
        let download = Arc::new(Download::default());
        let (shared, folder) = (download.clone(), self.models.clone());
        std::thread::spawn(move || {
            let result = way.files().download(&folder, &shared.done);
            *shared.result.lock().unwrap() = Some(result);
        });
        download
    }

    fn follow_wanted(&mut self) -> bool {
        if self.idle {
            return false;
        }
        if let Some((way, download, percent)) = &mut self.fetching {
            let result = download.result.lock().unwrap().take();
            match result {
                Some(Ok(())) => self.fetching = None,
                Some(Err(problem)) => {
                    self.fetching = None;
                    if self.wanted.take().is_some() {
                        self.warn(problem);
                    }
                }
                None => {
                    let now = way.percent(download.done.load(Relaxed));
                    return std::mem::replace(percent, now) != now;
                }
            }
            return true;
        }
        if matches!(self.stage, Stage::Loading(_) | Stage::Downloading(_)) {
            return false;
        }
        let Some(way) = self.wanted else {
            return false;
        };
        if way.files().ready(&self.models) {
            if self.speaking() || self.recording.is_some() || self.adds_a_voice() {
                return false;
            }
            self.change_to(way);
        } else {
            self.fetching = Some((way, self.fetch(way), 0));
        }
        true
    }

    fn change_to(&mut self, way: Way) {
        // One that cannot be loaded may take the whole app down. So nothing on disk asks for it until it
        // has loaded, or that would happen at every start.
        (self.wanted, self.settings.next) = (None, None);
        self.save();
        self.settings.use_way(way);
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

    fn time_download(&mut self) -> bool {
        if self.idle {
            return false;
        }
        let Stage::Downloading(download) = &self.stage else {
            return false;
        };
        let (last, before, speed) = self.speed;
        let seconds = last.elapsed().as_secs_f64();
        if seconds < 1.0 {
            return false;
        }
        let files = self.settings.way().files();
        let done = files.have(&self.models);
        if done <= before {
            return false;
        }
        let now = (done - before) as f64 / seconds;
        let speed = if speed == 0.0 {
            now
        } else {
            speed * 0.8 + now * 0.2
        };
        let left = files.total().saturating_sub(done) as f64 / speed;
        download.left.store(left.ceil() as u64, Relaxed);
        self.speed = (Instant::now(), done, speed);
        true
    }

    fn look_in_front(&mut self, cx: &mut Context<Self>) -> bool {
        let mut windows = [self.main, self.windows[0], self.windows[1]]
            .into_iter()
            .flatten()
            .peekable();
        let in_front = windows.peek().is_none()
            || windows.any(|window| {
                let active = window.update(cx, |_, window, _| window.is_window_active());
                active.unwrap_or(false)
            });
        std::mem::replace(&mut self.in_front, in_front) != in_front
    }

    fn lively(&self) -> bool {
        if !self.in_front {
            return false;
        }
        match (&self.stage, &self.live) {
            (Stage::Loading(_) | Stage::Downloading(_), _) => true,
            (Stage::Running, Some(live)) => {
                let (columns, _) = live.columns();
                columns.iter().any(|(mic, voice)| mic.max(*voice) > 0.005)
            }
            _ => false,
        }
    }

    fn speaking(&self) -> bool {
        let second = (1.0 / COLUMN) as usize;
        let least = if self.pause.on() { 0.05 } else { 0.005 };
        self.live.as_ref().is_some_and(|live| {
            let (columns, _) = live.columns();
            columns.iter().take(second).any(|(_, voice)| *voice > least)
        })
    }

    fn passing(&self) -> bool {
        let passing = |live: &Arc<Live>| live.passing.load(Relaxed);
        self.live.as_ref().is_none_or(passing)
    }

    fn title(&self) -> &'static str {
        match (self.pause.on(), self.passing()) {
            (true, true) => "Paused, your own voice is on - Chvox",
            (true, false) => "Paused - Chvox",
            _ => "Chvox",
        }
    }

    fn pace(&self) -> Duration {
        Duration::from_millis(if self.in_front { 50 } else { 100 })
    }

    fn tick(&mut self) -> bool {
        let mut changed = self.catch_up()
            | self.follow_update()
            | self.follow_wanted()
            | self.follow_voice()
            | self.follow_recording()
            | self.time_download();
        if let Stage::Downloading(download) = &self.stage {
            let result = download.result.lock().unwrap().take();
            match result {
                Some(Ok(())) => self.begin(),
                Some(Err(problem)) => self.stage = Stage::Welcome(Some(problem)),
                None => {}
            }
        }
        let old = |(_, when): &(String, Instant)| when.elapsed() > NEWS;
        if self.problem.as_ref().is_some_and(old) {
            self.problem = None;
            changed = true;
        }
        let until = self.ended.as_ref().and_then(|ended| ended.until);
        if until.is_some_and(|until| Instant::now() > until) {
            self.ended = None;
            changed = true;
        }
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

    fn record(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(recording) = &self.recording {
            return recording.stop();
        }
        let Some(live) = &self.live else { return };
        let folder = self.settings.recordings_folder();
        self.recording = Some(live.record(folder, self.settings.original));
        (self.recorded, self.ended, self.problem) = (0, None, None);
    }

    fn follow_recording(&mut self) -> bool {
        let Some(recording) = &mut self.recording else {
            return false;
        };
        let Some(result) = recording.result() else {
            let now = recording.length().as_secs();
            return std::mem::replace(&mut self.recorded, now) != now;
        };
        self.recording = None;
        match result {
            Ok(path) => {
                self.ended = Some(Ended {
                    text: "Recording saved.".into(),
                    file: Some(path),
                    until: Some(Instant::now() + NEWS),
                });
            }
            Err(problem) => self.warn(problem),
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
        self.settings.set_sensitivity(sensitivity);
        if let Some(live) = &self.live {
            live.set_sensitivity(sensitivity);
        }
    }

    pub fn set_words(&mut self, words: &str, cx: &mut Context<Self>) {
        if self.settings.words == words {
            return;
        }
        cx.notify();
        self.settings.words = words.into();
        self.save();
        if let Some(live) = &self.live {
            live.set_words(words);
        }
    }

    fn apply_volumes(&self) {
        if let Some(live) = &self.live {
            live.set_volumes(self.settings.volume, self.settings.feedback);
        }
    }

    pub fn set_pitch(&mut self, pitch: i8, cx: &mut Context<Self>) {
        self.settings.set_pitch(self.settings.heard(), pitch);
        cx.notify();
    }

    pub fn use_voice(&mut self, voice: &'static Voice, cx: &mut Context<Self>) {
        if let Some(place) = voices::storyteller(voice.id) {
            self.settings.storyteller = &voices::STORYTELLERS[place];
            self.save();
            if let Some(live) = &self.live {
                live.storyteller.store(place, Relaxed);
                live.storyteller_pitch
                    .store(self.settings.pitch(voice), Relaxed);
            }
            cx.notify();
            return;
        }
        self.settings.voice = voice;
        self.save();
        if let Some(session) = &self.session {
            session.use_voice(self.settings.tuned(voice));
        }
        self.follow_voice();
        cx.notify();
    }

    /// Starts recording you, to make a voice from. Until the recording is dropped, nobody hears you.
    /// Whether a voice is being recorded or named. Another voice model would put an end to that.
    pub fn adds_a_voice(&self) -> bool {
        let taking = |live: &Arc<Live>| live.taking.load(Relaxed);
        self.naming.strong_count() > 0 || self.live.as_ref().is_some_and(taking)
    }

    pub fn take(&mut self) -> Result<Take, String> {
        let running = matches!(self.stage, Stage::Running);
        let live = self.live.clone().filter(|_| running);
        let live = live.ok_or("Chvox is not listening, so it cannot record you.")?;
        if self.playing.take().is_some() {
            live.hush();
        }
        Ok(Take::start(live))
    }

    pub fn add_voice(
        &mut self,
        name: &str,
        sound: &[f32],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.use_voice(voices::add(name, sound)?, cx);
        Ok(())
    }

    pub fn remove_voice(
        &mut self,
        voice: &'static Voice,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        voices::remove(voice)?;
        self.settings.set_pitch(voice, 0);
        if self.playing.is_some_and(|(id, ..)| id == voice.id) {
            self.preview(voice, cx);
        }
        if self.settings.voice.id == voice.id {
            self.use_voice(&VOICES[0], cx);
        }
        cx.notify();
        Ok(())
    }

    fn follow_voice(&mut self) -> bool {
        if self.idle {
            return false;
        }
        let now = vox::get().is_some_and(Vox::changing);
        std::mem::replace(&mut self.changing, now) != now
    }

    pub fn use_way(&mut self, way: Way, cx: &mut Context<Self>) {
        self.wanted = (way != self.settings.way()).then_some(way);
        self.settings.next = self.wanted;
        self.save();
        cx.notify();
    }

    pub fn preview(&mut self, voice: &'static Voice, cx: &mut Context<Self>) {
        cx.notify();
        let Some(live) = &self.live else { return };
        if let Some((id, ..)) = self.playing.take() {
            live.hush();
            if id == voice.id {
                return;
            }
        }
        let length = live.sample(&level(&self.settings.tuned(voice).sample(), NORMAL));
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

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        let app = cx.entity();
        let size = settings_view::size(self.settings.model);
        self.open_once(0, cx, move |cx| {
            open_window(cx, "Settings", size, |_, cx| SettingsView::new(app, cx))
        });
    }

    pub fn open_dictionary(&mut self, cx: &mut Context<Self>) {
        let app = cx.entity();
        self.open_once(2, cx, move |cx| {
            open_window(cx, "Dictionary", dictionary_view::SIZE, |window, cx| {
                DictionaryView::new(app, window, cx)
            })
        });
    }

    fn open_voices(&mut self, cx: &mut Context<Self>) {
        let app = cx.entity();
        let size = voices_view::size(self.settings.model);
        self.open_once(1, cx, move |cx| {
            open_window(cx, "Voices", size, |_, cx| VoicesView::new(app, cx))
        });
    }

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

    fn picture(&self) -> Picture {
        match (&self.stage, &self.live) {
            (Stage::Downloading(download), _) => {
                let total = self.settings.way().files().total();
                Picture::Progress(download.done.load(Relaxed) as f32 / total as f32)
            }
            (Stage::Loading(_), _) => {
                Picture::Ripple(self.began.elapsed().as_secs_f32(), self.loaded.share())
            }
            (Stage::Running, Some(live)) => {
                let (columns, ahead) = match self.in_front {
                    true => live.columns(),
                    false => Default::default(),
                };
                Picture::Sound { columns, ahead }
            }
            _ => Picture::Progress(0.0),
        }
    }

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

    fn stage_strip(&self, cx: &mut Context<Self>) -> Div {
        let off = self.off.share();
        let loud = match self.picture() {
            Picture::Sound { columns, ahead } => [-1.0, 0.0, 1.0]
                .map(|i| passing(&columns, ahead + i, |column| column.1))
                .into_iter()
                .fold(0.0, f32::max),
            _ => 0.0,
        };
        let size = FACE + self.press.now * 3.0;
        let inset = px((FACE - size) / 2.0);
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
                app.press.speed = -22.0;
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
        let ended = self.ended_recording(cx).filter(|_| problem.is_none());
        let recorded = self.recording.as_ref().map(|recording| {
            let text = match recording.stopping() {
                true => "Saving".into(),
                false => clock(self.recorded),
            };
            div()
                .absolute()
                .left(px(16.))
                .top(px(8.))
                .flex()
                .items_center()
                .gap(px(7.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().size(px(8.)).rounded_full().bg(rgb(RED)))
                .child(text)
        });
        div()
            .relative()
            .flex_none()
            .h(px(STRIP))
            .bg(rgb(PANEL))
            .child(self.sound())
            .child(disc)
            .children(problem)
            .children(ended.map(|ended| {
                let row = div().absolute().left(px(16.)).right(px(16.));
                row.bottom(px(4.)).flex().child(ended)
            }))
            .children(recorded)
    }

    fn ended_recording(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ended = self.ended.as_ref()?;
        let show = ended.file.clone().map(|file| {
            link("show", system::SHOW_FILE).on_click(cx.listener(move |app, _, _, cx| {
                cx.reveal_path(&file);
                app.ended = None;
                cx.notify();
            }))
        });
        let colour = if show.is_some() { TEXT } else { WARN };
        let text = div().min_w_0().truncate().text_color(rgb(colour));
        Some(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(px(13.))
                .child(text.child(ended.text.clone()))
                .children(show),
        )
    }

    fn names(&self) -> Div {
        let voice = div().truncate().child(self.settings.heard().name);
        let names = div().flex_1().min_w_0();
        let model = self.settings.model;
        if model == Model::Standard {
            return names.child(voice);
        }
        let beta = div()
            .px(px(5.))
            .rounded(px(4.))
            .bg(rgb(DARK))
            .text_size(px(9.))
            .line_height(px(13.))
            .text_color(rgb(WHITE))
            .child("BETA");
        let made_by = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .line_height(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(SOFT))
            .child(model.name())
            .children(model.is_beta().then_some(beta));
        names
            .child(voice.text_size(px(16.)).line_height(px(18.)))
            .child(made_by)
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
            .child(self.names())
            .child(match self.changing {
                true => spinner("changing", 16.).into_any_element(),
                false => icon(DOWN, 16.).into_any_element(),
            })
            .on_click(cx.listener(|app, _, _, cx| app.open_voices(cx)));
        let round = |id: &'static str| {
            pressable(id)
                .flex_none()
                .size(px(44.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgb(PANEL))
        };
        let stopping = self.recording.as_ref().map(Recording::stopping);
        let record = match stopping {
            None => round("record")
                .hover(|s| s.bg(rgb(HOVER)))
                .child(icon(RECORD, 24.).text_color(rgb(RED))),
            Some(false) => round("record")
                .bg(rgb(RED))
                .hover(|s| s.opacity(0.8))
                .child(icon(STOP, 20.).text_color(rgb(WHITE))),
            Some(true) => round("record").child(spinner("saving", 20.)),
        };
        let record = record.on_click(cx.listener(|app, _, _, cx| app.record(cx)));
        let gear = round("settings")
            .hover(|s| s.bg(rgb(HOVER)))
            .child(icon(GEAR, 24.))
            .on_click(cx.listener(|app, _, _, cx| app.open_settings(cx)));
        let controls = div()
            .flex()
            .items_center()
            .gap(px(16.))
            .p(px(16.))
            .child(volume)
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(voice)
                    .child(record)
                    .child(gear),
            );
        div()
            .flex_1()
            .flex()
            .flex_col()
            .child(self.stage_strip(cx))
            .child(controls)
    }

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
                    let size = recogniser.files().total() as f64 / 1e9;
                    let label = format!("{}, {size:.1} GB", recogniser.name);
                    let about = match recogniser == best {
                        true => "Best for this computer",
                        false => recogniser.about,
                    };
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
                            .children(problem.is_none().then_some(credit))
                            .into_any_element(),
                    ],
                )
            }
            Stage::Downloading(download) => {
                let done = download.done.load(Relaxed) / 1_000_000;
                let recogniser = self.settings.recogniser;
                let total = recogniser.files().total() / 1_000_000;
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
                    &format!("{about} To use another output or only record, open Settings."),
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
        self.main = Some(window.window_handle());
        if self.lively() {
            window.request_animation_frame();
        }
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
            _ => div()
                .relative()
                .flex_1()
                .flex()
                .flex_col()
                .child(self.step(cx))
                .children(self.ended_recording(cx).map(|ended| {
                    let row = div().absolute().left(px(16.)).right(px(16.));
                    let pill = ended.h(px(32.)).px(px(16.)).rounded(px(16.)).bg(rgb(BACK));
                    row.top(px((BAND - 32.0) / 2.0))
                        .flex()
                        .justify_center()
                        .child(pill)
                }))
                .into_any_element(),
        };
        frame("Chvox")
            .on_key_down(tab_key)
            .children(self.update_button(cx))
            .child(body)
    }
}

fn small(text: &'static str) -> Div {
    let text = div().child(text).text_color(rgb(SOFT));
    text.text_size(px(11.)).line_height(px(14.))
}

fn time_left(seconds: u64) -> String {
    match seconds {
        0 => String::new(),
        1..=9 => ", a few seconds left".into(),
        10..=55 => format!(", about {} seconds left", seconds.div_ceil(10) * 10),
        56..=90 => ", about a minute left".into(),
        _ => format!(", about {} minutes left", (seconds + 30) / 60),
    }
}

fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

pub fn application() -> Application {
    let app = gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed);
    app.with_assets(crate::widgets::Pictures)
}

pub fn open(cx: &mut gpui::App, build: impl FnOnce(&mut Context<App>) -> App + 'static) {
    load_fonts(cx);
    cx.on_app_quit(|_| async {
        chvox_core::logbook::finish();
        update::swap();
        system::leave();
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

#[derive(Clone, Copy, PartialEq)]
pub enum Part {
    Settings,
    Voices,
    Recorder,
}

pub fn open_part(
    cx: &mut gpui::App,
    part: Part,
    build: impl FnOnce(&mut Context<App>) -> App + 'static,
) {
    load_fonts(cx);
    let app = cx.new(build);
    let model = app.read(cx).settings.model;
    if part != Part::Settings {
        open_window(cx, "Voices", voices_view::size(model), move |window, cx| {
            let mut view = VoicesView::new(app, cx);
            if part == Part::Recorder {
                view.record(window, cx);
            }
            view
        })
        .detach();
    } else {
        open_window(cx, "Settings", settings_view::size(model), |_, cx| {
            SettingsView::new(app, cx)
        })
        .detach();
    }
    cx.activate(true);
}

#[cfg(test)]
mod tests {
    use super::{clock, time_left};

    #[test]
    fn time_left_reads_naturally() {
        assert_eq!(time_left(0), "");
        assert_eq!(time_left(12), ", about 20 seconds left");
        assert_eq!(time_left(60), ", about a minute left");
        assert_eq!(time_left(91), ", about 2 minutes left");
        assert_eq!(time_left(600), ", about 10 minutes left");
    }

    #[test]
    fn the_length_of_a_recording_reads_like_a_clock() {
        let read = [0, 9, 724, 3600, 36_610].map(clock);
        assert_eq!(read, ["0:00", "0:09", "12:04", "1:00:00", "10:10:10"]);
    }
}
