//! Loads everything, then listens and speaks until told to stop.
use crate::audio::{Choice, Devices, Missing, Player};
use crate::engine::{CHUNK, Engine, MIC_RATE, RATE, loudest};
use crate::keys::Pause;
use crate::models::Recogniser;
use crate::streamer::{Piece, Streamer, least};
use crate::voices::Voice;
use crate::vox;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// News for whoever is showing what goes on.
pub enum Event {
    Loading(Step),
    /// Listening. Sent again whenever the devices change.
    Ready,
    /// Not serious enough to stop for.
    Notice(String),
    Said {
        text: String,
        ended: bool,
        /// Why nobody heard it, if the voice failed.
        trouble: Option<String>,
    },
    Stopped(Stop),
}

/// What is being loaded.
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
/// Columns kept, enough to fill the window.
const COLUMNS: usize = 80;

/// Longest that the voice may take over its last words before others hear you after pausing.
const LAST_WORDS: Duration = Duration::from_secs(4);

/// Loudness over the last few seconds, for the moving strip.
#[derive(Default)]
struct Columns {
    /// (microphone, voice), newest first.
    levels: VecDeque<(f32, f32)>,
    newest: Option<Instant>,
}

/// Things that change all the time, shared with the interface.
#[derive(Default)]
pub struct Live {
    columns: Mutex<Columns>,
    pub hear: AtomicBool,
    /// Whether it takes what it hears for you talking.
    pub talking: AtomicBool,
    /// How loud that has to be, as bits.
    least: AtomicU32,
    /// Whether others hear you while the voice is paused. Not if the voice goes to a loudspeaker.
    pub passes: AtomicBool,
    /// And whether they can by now, as the voice has said its last words.
    pub passing: AtomicBool,
    /// The voice and the headset come out of the same device, so the voice is only played once.
    shared: AtomicBool,
    voice: Arc<Player>,
    headset: Arc<Player>,
    choice: Mutex<Choice>,
    reopen: AtomicBool,
    stop: AtomicBool,
}

impl Live {
    /// Adds one column to the strip.
    pub fn push(&self, mic: f32, voice: f32) {
        let mut columns = self.columns.lock().unwrap();
        columns.levels.push_front((mic, voice));
        columns.levels.truncate(COLUMNS);
        columns.newest = Some(Instant::now());
    }

    /// The columns, newest first, and how far along the next one is, 0 to 1.
    pub fn columns(&self) -> (Vec<(f32, f32)>, f32) {
        let columns = self.columns.lock().unwrap();
        let part = columns
            .newest
            .map_or(0.0, |t| t.elapsed().as_secs_f32() / COLUMN);
        (columns.levels.iter().copied().collect(), part.min(1.0))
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

    /// Plays something to the headset only, over whatever else is heard there. Returns how long it lasts.
    pub fn sample(&self, sound: &[f32]) -> Duration {
        self.headset.lay_over(sound);
        Duration::from_secs_f64(sound.len() as f64 / RATE as f64)
    }

    /// Stops the sample at once.
    pub fn hush(&self) {
        self.headset.lay_over(&[]);
    }

    /// Changes devices without loading anything again.
    pub fn use_devices(&self, choice: Choice) {
        *self.choice.lock().unwrap() = choice;
        self.reopen.store(true, Relaxed);
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }
}

/// What a session needs to begin.
pub struct Setup {
    pub models: PathBuf,
    pub recogniser: &'static Recogniser,
    pub voice: &'static Voice,
    pub hear: bool,
    pub volume: f32,
    pub feedback: f32,
    pub sensitivity: f32,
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
            choice: Mutex::new(setup.devices.clone()),
            ..Default::default()
        });
        live.set_volumes(setup.volume, setup.feedback);
        live.set_sensitivity(setup.sensitivity);
        let shared = live.clone();
        std::thread::spawn(move || {
            if let Err(stop) = run(setup, &pause, &shared, &events) {
                let _ = events.send(Event::Stopped(stop));
            }
        });
        Self { live }
    }

    /// Speaks with another voice from the next phrase on.
    pub fn use_voice(&self, voice: &'static Voice) {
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
    find()?; // before anything slow, so a missing cable is noticed at once
    let news = events.clone();
    let tell = move |step| drop(news.send(Event::Loading(step)));
    vox::start(&setup.models, setup.voice, tell).map_err(Stop::Problem)?;
    let _ = events.send(Event::Loading(RECOGNITION));
    let engine = Arc::new(Engine::new(&setup.models, setup.recogniser).map_err(Stop::Problem)?);

    let mut before = Before::default();
    while !live.stop.load(Relaxed) {
        live.reopen.store(false, Relaxed);
        let players = [live.voice.clone(), live.headset.clone()];
        let ended = find().and_then(|devices| {
            use_devices(&engine, &devices, players, pause, live, events, &mut before)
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

/// The devices from before, for when one of them has stopped working.
#[derive(Default)]
struct Before {
    lost_at: Option<Instant>,
    /// What they were called.
    names: [String; 3],
}

impl Before {
    /// What to tell about the devices that are used now. Bluetooth headphones stop for a moment whenever
    /// their microphone is opened, which is not worth a word if they are used again.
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

/// Opens the devices and listens until something changes.
fn use_devices(
    engine: &Arc<Engine>,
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
    // Opened even if both are the same device, for the samples and beeps.
    live.shared.store(devices.shared_output(), Relaxed);
    let to_headset = devices.play_to_headset(headset.clone(), lost.clone());
    let _headset = to_headset.map_err(Stop::Problem)?;
    // The strip moves as the sound comes in. The main loop is often busy with recognition for several
    // columns, and the strip would stand still and then jump.
    let (strip, voice) = (live.clone(), cable.clone());
    let hear = move |chunk: Vec<f32>| {
        strip.push(loudest(&chunk), voice.take_peak());
        let _ = chunks.send(chunk);
    };
    // While the voice is paused, others hear you instead, so that nobody has to change microphones.
    live.passes.store(devices.takes_your_voice(), Relaxed);
    let (paused, state) = (pause.clone(), live.clone());
    let direct = move || paused.on() && state.passing.load(Relaxed);
    let mic_opened = devices.listen(cable.clone(), direct, hear, lost);
    let _mic = mic_opened.map_err(Stop::Problem)?;
    let _ = events.send(Event::Ready);
    let names = [
        &devices.mic_name,
        &devices.cable_name,
        &devices.headset_name,
    ]
    .map(String::clone);
    if let Some(notice) = before.notice(&names, &devices.absent) {
        let _ = events.send(Event::Notice(notice));
    }
    *before = Before {
        lost_at: None,
        names,
    };
    Ok(listen(
        engine.clone(),
        &mic,
        players,
        pause,
        live,
        events,
        &broken,
    ))
}

/// Why listening ended.
pub enum End {
    /// Told to stop, or to change devices.
    Asked,
    /// A device went away.
    Broken,
}

/// The main loop.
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
    let mut streamer = Streamer::new(engine);
    let mut paused = pause.on(); // it may have been for a while, if only the devices changed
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
                since = Instant::now();
            }
            headset.beep(if paused { 330.0 } else { 660.0 });
        }
        if paused {
            live.talking.store(false, Relaxed);
            // Never both at once, which would sound like two people talking.
            let over = !speaker.busy() || since.elapsed() > LAST_WORDS;
            if over && live.passes.load(Relaxed) {
                live.passing.store(true, Relaxed);
            }
            continue;
        }
        live.passing.store(false, Relaxed);
        streamer.gate.least = f32::from_bits(live.least.load(Relaxed));
        let was = streamer.talking;
        if let Some(piece) = streamer.feed(&chunk, speaker.queued(), next.is_some()) {
            speaker.say(piece);
        }
        live.talking.store(streamer.talking, Relaxed);
        if was && !streamer.talking {
            speaker.end();
        }
    };
    // Otherwise the voice would wait for the rest of the phrase, which goes on without this microphone.
    speaker.finish(&mut streamer);
    live.talking.store(false, Relaxed);
    end
}

/// Hands the words to the voice, and plays what it makes.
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
        // Your own sounds go through the voice too, which may still be saying what came before.
        let sent = match (vox::get(), piece.sound) {
            (Some(vox), Some(sound)) => vox.play_own(sound),
            (Some(vox), None) => vox.say(&piece.text, piece.loudness),
            (None, _) => Err("the voice is not running".into()),
        };
        let _ = self.events.send(Event::Said {
            text: piece.text,
            ended: piece.ended,
            trouble: sent.err(),
        });
    }

    /// You stopped talking, so the voice can finish the phrase.
    fn end(&self) {
        if let Some(vox) = vox::get() {
            let _ = vox.end();
        }
    }

    /// Says the last words you said, if you were in the middle of something, and ends the phrase.
    fn finish(&self, streamer: &mut Streamer) {
        let was = streamer.talking;
        if let Some(piece) = streamer.flush(self.queued()) {
            self.say(piece);
        }
        if was {
            self.end();
        }
    }

    /// Whether others still hear the voice, or are about to.
    fn busy(&self) -> bool {
        self.cable.seconds() > 0.0 || vox::get().is_some_and(|vox| vox.speaking())
    }

    /// Seconds of speech not heard yet, including what is still to be made.
    fn queued(&self) -> f64 {
        self.cable.seconds() + vox::get().map_or(0.0, |vox| vox.waiting())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
