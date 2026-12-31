use crate::audio::{Choice, Devices, Missing, Player};
use crate::engine::{CHUNK, Engine, MIC_RATE, RATE, loudest, loudness};
use crate::keys::Pause;
use crate::models::{Model, Way};
use crate::recording::{Recording, Tap};
use crate::storyteller::{Converter, Cushion};
use crate::streamer::{Piece, Streamer, least};
use crate::voices::Tuned;
use crate::{logbook, vox};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Event {
    Loading(Step),
    /// Listening. Sent again whenever the devices change.
    Ready,
    Notice(String),
    Said {
        text: String,
        ended: bool,
        /// Why nobody heard it, if the voice failed.
        trouble: Option<String>,
    },
    Stopped(Stop),
}

#[derive(Clone, Copy)]
pub struct Step {
    pub title: &'static str,
    pub about: &'static str,
    /// Said instead if it is taking a while.
    pub slow: &'static str,
    /// How much of all the loading is done, 0 to 1.
    pub done: f32,
}

const RECOGNITION: Step = Step {
    title: "Loading speech recognition",
    about: "This is what hears your words.",
    slow: "Still working. This depends on how fast your disk is.",
    done: vox::LOADED,
};

pub enum Stop {
    /// With the name of the output that was picked, if it is that which is missing.
    NoCable(Option<String>),
    Problem(String),
}

/// Seconds of sound in one column of the strip: one microphone chunk.
pub const COLUMN: f32 = CHUNK as f32 / MIC_RATE as f32;
const COLUMNS: usize = 80;
/// Some microphones hand over their sound in bursts. Columns wait for this many, so that they still move evenly.
const WAIT: f32 = 2.0;

pub const LAST_WORDS: Duration = Duration::from_secs(4);

#[derive(Default)]
struct Columns {
    levels: VecDeque<(f32, f32)>,
    /// When the newest came, had they all come evenly.
    newest: Option<Instant>,
}

#[derive(Default)]
pub struct Live {
    columns: Mutex<Columns>,
    pub hear: AtomicBool,
    pub talking: AtomicBool,
    /// Which voice of our own model speaks, by its place in `voices::STORYTELLERS`.
    pub storyteller: AtomicUsize,
    least: AtomicU32,
    /// Until the recogniser has been told.
    words: Mutex<Option<String>>,
    pub passes: AtomicBool,
    pub passing: AtomicBool,
    shared: AtomicBool,
    voice: Arc<Player>,
    headset: Arc<Player>,
    original: Arc<Tap>,
    choice: Mutex<Choice>,
    reopen: AtomicBool,
    stop: AtomicBool,
}

/// The time of a column that comes now, moved close to one column after the last.
fn evenly(last: Option<Instant>, now: Instant) -> Instant {
    const FAR: Duration = Duration::from_millis(250);
    let Some(last) = last else { return now };
    let due = last + Duration::from_secs_f32(COLUMN);
    let (late, early) = (
        now.saturating_duration_since(due),
        due.saturating_duration_since(now),
    );
    match late.max(early) > FAR {
        true => now,
        false => due + late / 20 - early / 20,
    }
}

impl Live {
    pub fn push(&self, mic: f32, voice: f32) {
        let mut columns = self.columns.lock().unwrap();
        columns.levels.push_front((mic, voice));
        columns.levels.truncate(COLUMNS);
        columns.newest = Some(evenly(columns.newest, Instant::now()));
    }

    /// The columns, newest first, and how many of them are still to be shown.
    pub fn columns(&self) -> (Vec<(f32, f32)>, f32) {
        let columns = self.columns.lock().unwrap();
        let now = Instant::now();
        let ahead = columns.newest.map_or(0.0, |newest| {
            let early = newest.saturating_duration_since(now).as_secs_f32();
            let late = now.saturating_duration_since(newest).as_secs_f32();
            (WAIT + (early - late) / COLUMN).max(0.0)
        });
        (columns.levels.iter().copied().collect(), ahead)
    }

    /// Volumes of the voice others hear and of the feedback, as `Player::set_volume` takes them.
    pub fn set_volumes(&self, voice: f32, feedback: f32) {
        self.voice.set_volume(voice);
        self.headset.set_volume(feedback);
    }

    /// How quiet a sound still counts as you talking, from 0 to 1.
    pub fn set_sensitivity(&self, sensitivity: f32) {
        self.least.store(least(sensitivity).to_bits(), Relaxed);
    }

    /// Names and other words to listen out for, each on its own line.
    pub fn set_words(&self, words: &str) {
        *self.words.lock().unwrap() = Some(words.into());
    }

    /// Plays something to the headset only, over whatever else is heard there. Returns how long it lasts.
    pub fn sample(&self, sound: &[f32]) -> Duration {
        self.headset.lay_over(sound);
        Duration::from_secs_f64(sound.len() as f64 / RATE as f64)
    }

    pub fn hush(&self) {
        self.headset.lay_over(&[]);
    }

    /// Records what others hear from now on, and your original voice too if wanted.
    pub fn record(self: &Arc<Self>, folder: PathBuf, original: bool) -> Recording {
        let (live, own) = (self.clone(), original.then(|| self.original.clone()));
        Recording::start(folder, self.voice.tap.clone(), own, move || live.busy())
    }

    /// Whether something you said is still on its way to the others.
    fn busy(&self) -> bool {
        self.talking.load(Relaxed) || unsaid(&self.voice)
    }

    pub fn use_devices(&self, choice: Choice) {
        *self.choice.lock().unwrap() = choice;
        self.reopen.store(true, Relaxed);
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}

pub struct Setup {
    pub way: Way,
    pub models: PathBuf,
    pub voice: Tuned,
    /// The voice of our own model, by its place in `voices::STORYTELLERS`.
    pub storyteller: usize,
    pub hear: bool,
    pub volume: f32,
    pub feedback: f32,
    pub sensitivity: f32,
    pub words: String,
    pub devices: Choice,
}

/// A running voice changer. Dropping it stops it.
pub struct Session {
    pub live: Arc<Live>,
}

impl Session {
    pub fn start(setup: Setup, pause: Arc<Pause>, events: Sender<Event>) -> Self {
        let live = Arc::new(Live {
            hear: setup.hear.into(),
            storyteller: setup.storyteller.into(),
            choice: Mutex::new(setup.devices.clone()),
            ..Default::default()
        });
        live.set_volumes(setup.volume, setup.feedback);
        live.set_sensitivity(setup.sensitivity);
        live.set_words(&setup.words);
        let shared = live.clone();
        std::thread::spawn(move || {
            if let Err(stop) = run(setup, &pause, &shared, &events) {
                let _ = events.send(Event::Stopped(stop));
            }
        });
        Self { live }
    }

    /// Speaks with another voice from the next phrase on.
    pub fn use_voice(&self, voice: Tuned) {
        if let Some(vox) = vox::get() {
            vox.use_voice(voice);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.live.stop();
    }
}

fn run(
    setup: Setup,
    pause: &Arc<Pause>,
    live: &Arc<Live>,
    events: &Sender<Event>,
) -> Result<(), Stop> {
    let find = || {
        let choice = live.choice.lock().unwrap().clone();
        Devices::find(&choice).map_err(|missing| match missing {
            Missing::Cable(picked) => Stop::NoCable(picked),
            Missing::Other(problem) => Stop::Problem(problem),
        })
    };
    find()?;
    let changer = Changer::load(&setup, events).map_err(Stop::Problem)?;
    logbook::about("Model", setup.way.model.name());

    let mut before = Before::default();
    while !live.stop.load(Relaxed) {
        live.reopen.store(false, Relaxed);
        let players = [live.voice.clone(), live.headset.clone()];
        let ended = find().and_then(|devices| {
            use_devices(
                &changer,
                &devices,
                players,
                pause,
                live,
                events,
                &mut before,
            )
        });
        match ended {
            Ok(End::Asked) => {}
            Ok(End::Broken) => before.lost_at = Some(Instant::now()),
            // Windows takes a moment to settle when a headset is unplugged or switched off.
            Err(_)
                if before
                    .lost_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(5)) => {}
            Err(stop) => return Err(stop),
        }
        if before.lost_at.is_some() {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    Ok(())
}

/// What turns your voice into the new one, loaded and ready.
enum Changer {
    Storyteller(Converter),
    Standard(Arc<Engine>),
}

impl Changer {
    fn load(setup: &Setup, events: &Sender<Event>) -> Result<Self, String> {
        let news = events.clone();
        let tell = move |step| drop(news.send(Event::Loading(step)));
        if setup.way.model == Model::Storyteller {
            return Converter::start(&setup.models, setup.storyteller, tell).map(Self::Storyteller);
        }
        vox::start(&setup.models, setup.voice, tell)?;
        let _ = events.send(Event::Loading(RECOGNITION));
        let engine = Engine::new(&setup.models, setup.way.recogniser)?;
        logbook::about("Recognition", setup.way.recogniser.name);
        Ok(Self::Standard(Arc::new(engine)))
    }
}

#[derive(Default)]
struct Before {
    lost_at: Option<Instant>,
    names: [String; 3],
}

impl Before {
    /// Bluetooth headphones stop for a moment whenever their microphone is opened, which is not worth a
    /// word if they are used again.
    fn notice(&self, names: &[String; 3], absent: &[String]) -> Option<String> {
        if let Some(name) = absent.first() {
            return Some(format!(
                "{name} is not connected, so another device is used."
            ));
        }
        let changed = self.lost_at.is_some() && self.names != *names;
        changed.then(|| format!("A sound device changed. Listening to {}.", names[0]))
    }
}

fn use_devices(
    changer: &Changer,
    devices: &Devices,
    players: [Arc<Player>; 2],
    pause: &Arc<Pause>,
    live: &Arc<Live>,
    events: &Sender<Event>,
    before: &mut Before,
) -> Result<End, Stop> {
    let (lost, broken) = channel();
    let (chunks, mic) = channel();
    let [cable, headset] = &players;
    let to_cable = devices.play_to_cable(cable.clone(), lost.clone());
    let _cable = to_cable.map_err(Stop::Problem)?;
    live.shared.store(devices.shared_output(), Relaxed);
    let to_headset = devices.play_to_headset(headset.clone(), lost.clone());
    let _headset = to_headset.map_err(Stop::Problem)?;
    let (strip, voice) = (live.clone(), cable.clone());
    let hear = move |chunk: Vec<f32>| {
        strip.push(loudest(&chunk), voice.take_peak());
        let _ = chunks.send(chunk);
    };
    live.passes.store(devices.takes_your_voice(), Relaxed);
    let (paused, state) = (pause.clone(), live.clone());
    let direct = move || paused.on() && state.passing.load(Relaxed);
    let original = live.original.clone();
    let mic_opened = devices.listen(cable.clone(), direct, original, hear, lost);
    let _mic = mic_opened.map_err(Stop::Problem)?;
    let _ = events.send(Event::Ready);
    let names = [
        &devices.mic_name,
        &devices.cable_name,
        &devices.headset_name,
    ]
    .map(String::clone);
    let about_devices = before.notice(&names, &devices.absent);
    if let Some(notice) = about_devices.or_else(logbook::notice) {
        let _ = events.send(Event::Notice(notice));
    }
    *before = Before {
        lost_at: None,
        names,
    };
    match changer {
        Changer::Storyteller(converter) => {
            convert(converter, &mic, players, pause, live, &broken).map_err(Stop::Problem)
        }
        Changer::Standard(engine) => Ok(listen(
            engine.clone(),
            &mic,
            players,
            pause,
            live,
            events,
            &broken,
        )),
    }
}

/// Sends the microphone through our model, and what comes back to the others.
fn convert(
    converter: &Converter,
    mic: &Receiver<Vec<f32>>,
    players: [Arc<Player>; 2],
    pause: &Pause,
    live: &Arc<Live>,
    broken: &Receiver<String>,
) -> Result<End, String> {
    let [cable, headset] = players;
    let (to_cable, to_headset, state) = (cable.clone(), headset.clone(), live.clone());
    let mut cushions = [(); 2].map(|()| Cushion::default());
    converter.play_to(move |sound| {
        cushions[0].add(&to_cable, sound);
        if state.hear.load(Relaxed) && !state.shared.load(Relaxed) {
            cushions[1].add(&to_headset, sound);
        }
    });
    converter.reset()?;
    live.passing.store(false, Relaxed);
    let mut paused = pause.on();
    let mut since = Instant::now();
    let mut faint = usize::MAX;
    let end = loop {
        if live.stop.load(Relaxed) || live.reopen.load(Relaxed) {
            break End::Asked;
        }
        if broken.try_recv().is_ok() {
            break End::Broken;
        }
        let chunk = match mic.recv_timeout(Duration::from_millis(200)) {
            Ok(chunk) => chunk,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break End::Asked,
        };
        converter.speak_as(live.storyteller.load(Relaxed))?;
        let before = std::mem::replace(&mut paused, pause.on());
        if paused != before {
            if paused {
                converter.reset()?;
                since = Instant::now();
            }
            headset.beep(if paused { 330.0 } else { 660.0 });
        }
        if paused {
            live.talking.store(false, Relaxed);
            let over = cable.seconds() == 0.0 || since.elapsed() > LAST_WORDS;
            if over && live.passes.load(Relaxed) {
                live.passing.store(true, Relaxed);
            }
            continue;
        }
        live.passing.store(false, Relaxed);
        let least = f32::from_bits(live.least.load(Relaxed));
        faint = match loudness(&chunk) >= least.max(0.001) {
            true => 0,
            false => faint.saturating_add(chunk.len()),
        };
        live.talking.store(faint < MIC_RATE * 3 / 10, Relaxed);
        converter.feed(least, chunk)?;
    };
    live.talking.store(false, Relaxed);
    Ok(end)
}

pub enum End {
    Asked,
    Broken,
}

pub fn listen(
    engine: Arc<Engine>,
    mic: &Receiver<Vec<f32>>,
    players: [Arc<Player>; 2],
    pause: &Pause,
    live: &Arc<Live>,
    events: &Sender<Event>,
    broken: &Receiver<String>,
) -> End {
    let [cable, headset] = players;
    let speaker = Speaker::start(cable.clone(), headset.clone(), live.clone(), events.clone());
    let mut streamer = Streamer::new(engine.clone());
    let mut paused = pause.on();
    let mut since = Instant::now();
    live.passing.store(false, Relaxed);
    let mut next = None;
    let end = loop {
        if live.stop.load(Relaxed) || live.reopen.load(Relaxed) {
            break End::Asked;
        }
        if broken.try_recv().is_ok() {
            break End::Broken;
        }
        if let Some(vox) = vox::get() {
            for trouble in vox.troubles() {
                let _ = events.send(trouble);
            }
        }
        let chunk = match next
            .take()
            .map_or_else(|| mic.recv_timeout(Duration::from_millis(200)), Ok)
        {
            Ok(chunk) => chunk,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break End::Asked,
        };
        next = mic.try_recv().ok();

        let before = std::mem::replace(&mut paused, pause.on());
        if paused != before {
            if paused {
                speaker.finish(&mut streamer);
                logbook::end_entry();
                since = Instant::now();
            }
            headset.beep(if paused { 330.0 } else { 660.0 });
        }
        if paused {
            live.talking.store(false, Relaxed);
            let over = !speaker.busy() || since.elapsed() > LAST_WORDS;
            if over && live.passes.load(Relaxed) {
                live.passing.store(true, Relaxed);
            }
            continue;
        }
        live.passing.store(false, Relaxed);
        streamer.gate.least = f32::from_bits(live.least.load(Relaxed));
        if let Some(words) = live.words.lock().unwrap().take() {
            engine.use_words(&words);
        }
        let was = streamer.talking;
        logbook::heard(&chunk, || streamer.talking || speaker.busy());
        let piece = streamer.feed(&chunk, next.is_some());
        let phrase_break = streamer.talking && piece.as_ref().is_some_and(|piece| piece.ended);
        if let Some(piece) = piece {
            speaker.say(piece);
        }
        live.talking.store(streamer.talking, Relaxed);
        if was && (phrase_break || !streamer.talking) {
            speaker.end();
        }
        if streamer.talking && (phrase_break || !was) {
            speaker.begin();
        }
    };
    speaker.finish(&mut streamer);
    logbook::finish();
    live.talking.store(false, Relaxed);
    end
}

struct Speaker {
    cable: Arc<Player>,
    events: Sender<Event>,
}

impl Speaker {
    fn start(
        cable: Arc<Player>,
        headset: Arc<Player>,
        live: Arc<Live>,
        events: Sender<Event>,
    ) -> Self {
        if let Some(vox) = vox::get() {
            let cable = cable.clone();
            vox.play_to(move |sound| {
                cable.add(sound);
                if live.hear.load(Relaxed) && !live.shared.load(Relaxed) {
                    headset.add(sound);
                }
            });
        }
        Self { cable, events }
    }

    fn say(&self, piece: Piece) {
        logbook::given(&piece);
        if piece.text.is_empty() {
            if let Some(vox) = vox::get() {
                vox.expect(&piece.next);
            }
            return;
        }
        let sent = match vox::get() {
            Some(vox) => vox.say(&piece.text, &piece.next, piece.loudness),
            None => Err("the voice is not running".into()),
        };
        let _ = self.events.send(Event::Said {
            text: piece.text,
            ended: piece.ended,
            trouble: sent.err(),
        });
    }

    fn begin(&self) {
        if let Some(vox) = vox::get() {
            vox.begin();
        }
    }

    fn end(&self) {
        logbook::note("given", || "the end of the phrase".into());
        if let Some(vox) = vox::get() {
            let _ = vox.end();
        }
    }

    fn finish(&self, streamer: &mut Streamer) {
        let was = streamer.talking;
        if let Some(piece) = streamer.flush() {
            self.say(piece);
        }
        if was {
            self.end();
        }
    }

    fn busy(&self) -> bool {
        unsaid(&self.cable)
    }
}

fn unsaid(cable: &Player) -> bool {
    cable.seconds() > 0.0 || vox::get().is_some_and(|vox| vox.speaking())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_move_evenly_even_if_they_come_in_bursts() {
        let start = Instant::now() + Duration::from_secs(1);
        let after = |ms: f32| start + Duration::from_secs_f32(ms / 1000.0);
        for burst in [1, 2, 3] {
            let mut newest = None;
            for i in 0..300 {
                let came = after((i / burst * burst) as f32 * COLUMN * 1000.0);
                let before = newest;
                newest = Some(evenly(before, came));
                if let (Some(before), Some(newest)) = (before, newest)
                    && i > 100
                {
                    let moved = (newest - before).as_secs_f32() / COLUMN;
                    assert!((moved - 1.0).abs() < 0.06, "{burst}: {moved}");
                    let off = came.max(newest) - came.min(newest);
                    assert!(off.as_secs_f32() < WAIT * COLUMN, "{burst}: {off:?}");
                }
            }
        }
        let long_after = after(60_000.0);
        assert_eq!(evenly(Some(start), long_after), long_after);
    }

    #[test]
    fn only_other_devices_are_worth_a_notice() {
        let names = |mic: &str| [mic, "Cable", "Headphones"].map(String::from);
        let mut before = Before {
            lost_at: None,
            names: names("AirPods"),
        };
        assert_eq!(before.notice(&names("Webcam"), &[]), None, "chosen");
        before.lost_at = Some(Instant::now());
        assert_eq!(
            before.notice(&names("AirPods"), &[]),
            None,
            "the same again"
        );
        let changed = before.notice(&names("Webcam"), &[]).unwrap();
        assert!(changed.ends_with("Listening to Webcam."), "{changed}");
        let absent = before
            .notice(&names("Webcam"), &["AirPods".into()])
            .unwrap();
        assert!(absent.starts_with("AirPods is not connected"), "{absent}");
    }
}
