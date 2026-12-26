//! The local voice: VoXtream3 on the graphics card, through audio.cpp.
//!
//! Words go in as they are recognised and speech comes out in one continuous go per phrase.
use crate::engine::{RATE, loudness};
use crate::session::{Event, Step};
use crate::voices::{VOICES, Voice};
use crate::{models, settings, system};
use libloading::Library;
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_float, c_int, c_void};
use std::ops::RangeInclusive;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Seconds from the first words of a phrase to the sound of them, so that the next are known by then.
const CUSHION: f64 = 0.6;
/// The most it may run ahead of what is heard, so that it knows as many words as it can.
const LEAD: f64 = 0.3;
/// How loud everything is made, before matching how loud you were.
const LEVEL: f32 = 0.1;
/// How loud a voice comes out by itself. All of them say a line at 0.08 to 0.14, give or take 3 dB.
const USUAL: RangeInclusive<f32> = 0.04..=0.25;

/// How much of all the loading is done after each step, going by the time it takes on a normal start.
const READ: f32 = 0.33;
const PREPARED: f32 = 0.6;
pub const LOADED: f32 = 0.74;

const UNPACKING: Step = Step {
    title: "Unpacking the voice engine",
    about: "Only needed the first time.",
    slow: "Only needed the first time.",
    done: 0.0,
};
const READING: Step = Step {
    title: "Loading the voice",
    about: "Moving it onto your graphics card.",
    slow: "Still working. This depends on how fast your disk is.",
    done: 0.0,
};
/// Nearly all of the wait on a first start: the driver compiles what the voice needs, then keeps it.
const PREPARING: Step = Step {
    title: "Preparing your graphics card",
    about: "Quick, except the first time.",
    slow: "The first time can take 20 seconds or more. After that it is quick.",
    done: READ,
};
const WARMING: Step = Step {
    title: "Warming up the voice",
    about: "Practising silently, so that your first words are not late.",
    slow: "Still working.",
    done: PREPARED,
};
/// Lines said to warm up at the start, and about how many 80 ms slices of speech that makes.
const LINES: usize = 3;
const SLICES: f32 = 75.0;

type Play = Box<dyn Fn(&[f32]) + Send>;
/// Pieces still to be said: about how many seconds each takes, and how loud you were. Your own sound
/// has no loudness to follow, as it is played as it is.
type Phrase = VecDeque<(f64, Option<f32>)>;

enum Job {
    Say(String),
    /// Your own laugh or murmur, for when everything before it has been said.
    Sound(Vec<f32>),
    End,
    /// Another voice was chosen.
    Change,
}

pub struct Vox {
    jobs: Mutex<Sender<(Job, Instant)>>,
    output: Mutex<Option<Play>>,
    /// What is still to be said in each phrase. The last one is still open.
    waiting: Mutex<VecDeque<Phrase>>,
    voice: Mutex<&'static Voice>,
    /// The one that is ready. Another may have been chosen since.
    ready: Mutex<&'static Voice>,
    /// What went wrong since last asked. Kept here rather than sent, so that nothing in here holds
    /// on to a session's news: that is how the window notices that a session has died.
    troubles: Mutex<Vec<Event>>,
}

static VOX: OnceLock<Vox> = OnceLock::new();

pub fn get() -> Option<&'static Vox> {
    VOX.get()
}

/// Loads the voice, telling how it goes. The first time is slower, as the graphics driver has to prepare.
pub fn start(
    models: &Path,
    voice: &'static Voice,
    tell: impl Fn(Step) + Send + 'static,
) -> Result<(), String> {
    if let Some(vox) = VOX.get() {
        vox.use_voice(voice);
        return Ok(());
    }
    let model = models.join(models::VOICE);
    let (jobs, work) = channel();
    let (ready, started) = channel();
    std::thread::spawn(move || {
        let loaded = Engine::load(&model, &tell).and_then(|mut engine| {
            tell(PREPARING);
            let gain = engine.use_voice(voice, LINES, |made| {
                let share = (made as f32 / SLICES).min(1.0);
                let done = PREPARED + share * (LOADED - PREPARED);
                tell(Step { done, ..WARMING });
            })?;
            Ok((engine, gain))
        });
        let (engine, gain) = match loaded {
            Ok(loaded) => loaded,
            Err(trouble) => return drop(ready.send(Err(trouble))),
        };
        drop(tell); // this thread never ends, and must not keep the session's news open
        let _ = VOX.set(Vox {
            jobs: Mutex::new(jobs),
            output: Mutex::default(),
            waiting: Mutex::new([Phrase::new()].into()),
            voice: Mutex::new(voice),
            ready: Mutex::new(voice),
            troubles: Mutex::default(),
        });
        let _ = ready.send(Ok(()));
        run(engine, gain, voice, &work, VOX.get().unwrap());
    });
    let ended = |_| Err("The voice stopped while loading.".into());
    started.recv().unwrap_or_else(ended)
}

impl Vox {
    pub fn play_to(&self, play: impl Fn(&[f32]) + Send + 'static) {
        *self.output.lock().unwrap() = Some(Box::new(play));
    }

    /// Speaks with another voice from the next phrase on. It gets ready at once, if nothing is being said.
    pub fn use_voice(&self, voice: &'static Voice) {
        *self.voice.lock().unwrap() = voice;
        let _ = self.send(Job::Change); // if the voice has stopped, there is nothing to change
    }

    /// Whether the voice that was chosen last still has to get ready.
    pub fn changing(&self) -> bool {
        let chosen = self.voice.lock().unwrap().id;
        chosen != self.ready.lock().unwrap().id
    }

    pub fn say(&self, text: &str, loudness: f32) -> Result<(), String> {
        if let Some(last) = self.waiting.lock().unwrap().back_mut() {
            last.push_back((seconds(text), Some(loudness)));
        }
        self.send(Job::Say(text.to_string()))
    }

    /// Plays your own sound once everything before it has been said.
    pub fn play_own(&self, sound: Vec<f32>) -> Result<(), String> {
        if let Some(last) = self.waiting.lock().unwrap().back_mut() {
            last.push_back((sound.len() as f64 / RATE as f64, None));
        }
        self.send(Job::Sound(sound))
    }

    /// The phrase is over.
    pub fn end(&self) -> Result<(), String> {
        self.waiting.lock().unwrap().push_back(Phrase::new());
        self.send(Job::End)
    }

    /// Seconds of speech still to be made, about.
    pub fn waiting(&self) -> f64 {
        let waiting = self.waiting.lock().unwrap();
        waiting.iter().flatten().map(|(seconds, _)| seconds).sum()
    }

    /// Whether it is still saying something, until the last of it has been handed over.
    pub fn speaking(&self) -> bool {
        let waiting = self.waiting.lock().unwrap();
        waiting.len() > 1 || waiting.iter().any(|phrase| !phrase.is_empty())
    }

    /// What went wrong since this was last asked, worth telling whoever is talking.
    pub fn troubles(&self) -> Vec<Event> {
        std::mem::take(&mut *self.troubles.lock().unwrap())
    }

    fn report(&self, trouble: Event) {
        self.troubles.lock().unwrap().push(trouble);
    }

    fn send(&self, job: Job) -> Result<(), String> {
        let sent = self.jobs.lock().unwrap().send((job, Instant::now()));
        sent.map_err(|_| "the voice stopped".into())
    }

    /// Plays some speech as loud as you were for those words.
    fn play(&self, sound: &mut [f32], level: &mut Level) {
        if let Some(phrase) = self.waiting.lock().unwrap().front_mut() {
            let mut made = sound.len() as f64 / RATE as f64;
            while let Some((left, Some(loudness))) = phrase.front_mut() {
                level.wanted = *loudness / LEVEL;
                if *left > made {
                    *left -= made;
                    break;
                }
                made -= *left;
                phrase.pop_front();
            }
        }
        for v in &mut *sound {
            level.now += (level.wanted - level.now) * 0.0004; // over about 0.1 s, so it never jumps
            *v *= level.now * level.gain;
        }
        self.hand_over(sound);
    }

    fn hand_over(&self, sound: &[f32]) {
        if let Some(play) = &*self.output.lock().unwrap() {
            play(sound);
        }
    }

    fn finished(&self) {
        let mut waiting = self.waiting.lock().unwrap();
        if waiting.len() > 1 {
            waiting.pop_front();
        }
    }
}

struct Level {
    /// Brings the voice to `LEVEL`.
    gain: f32,
    wanted: f32,
    now: f32,
}

/// Roughly how long it takes to say. With too long a guess there seems to be more left to say than there
/// is, so the next words come too late and the voice stops in the middle of one.
fn seconds(text: &str) -> f64 {
    (text.chars().count() + 1) as f64 / 18.0
}

fn run(
    mut engine: Engine,
    gain: f32,
    mut voice: &'static Voice,
    work: &Receiver<(Job, Instant)>,
    vox: &Vox,
) {
    let mut level = Level {
        gain,
        wanted: 1.0,
        now: 1.0,
    };
    loop {
        let chosen = *vox.voice.lock().unwrap();
        if chosen.id != voice.id {
            match engine.use_voice(chosen, 1, |_| ()) {
                Ok(gain) => {
                    (voice, level.gain) = (chosen, gain);
                    *vox.ready.lock().unwrap() = chosen;
                }
                Err(trouble) => {
                    let mut wanted = vox.voice.lock().unwrap();
                    if wanted.id == chosen.id {
                        *wanted = voice; // or it would try again after every phrase
                    }
                    drop(wanted);
                    vox.report(Event::Notice(format!(
                        "{} could not be used, so you still sound like {}: {trouble}",
                        chosen.name, voice.name
                    )));
                }
            }
        }
        let (first, came) = match work.recv() {
            Ok((Job::Say(first), came)) => (first, came),
            Ok((Job::Sound(sound), _)) => {
                vox.hand_over(&sound);
                continue;
            }
            Ok((Job::End, _)) => {
                vox.finished();
                continue;
            }
            Ok((Job::Change, _)) => continue,
            Err(_) => return,
        };
        // Some graphics cards need half of that to begin, which must not come on top.
        let spent = came.elapsed() + engine.starts.get().usual();
        std::thread::sleep(Duration::from_secs_f64(CUSHION).saturating_sub(spent));
        let (mut ended, mut own) = (false, vec![]);
        if let Err(trouble) = phrase(&engine, &first, work, &mut ended, &mut own, |sound| {
            vox.play(sound, &mut level)
        }) {
            // The rest of the phrase is skipped. Carry on with the next.
            vox.report(Event::Said {
                text: first,
                ended: true,
                trouble: Some(trouble),
            });
        }
        while !ended {
            match work.recv() {
                Ok((Job::Say(_) | Job::Change, _)) => {}
                Ok((Job::Sound(sound), _)) => own.extend(sound),
                Ok((Job::End, _)) | Err(_) => ended = true,
            }
        }
        if !own.is_empty() {
            vox.hand_over(&own);
        }
        vox.finished();
    }
}

/// Says one phrase, taking more words from `work` until it ends. A laugh at the end of it is left in
/// `own`, to be played after the words.
fn phrase(
    engine: &Engine,
    first: &str,
    work: &Receiver<(Job, Instant)>,
    ended: &mut bool,
    own: &mut Vec<f32>,
    mut play: impl FnMut(&mut [f32]),
) -> Result<(), String> {
    engine.begin()?;
    engine.push(first, false)?;
    let (mut due, mut made, mut rate) = (seconds(first), 0.0, 0.0);
    let mut started: Option<Instant> = None;
    loop {
        while !*ended {
            match work.try_recv() {
                Ok((Job::Say(text), _)) => {
                    due += seconds(&text);
                    engine.push(&text, false)?;
                }
                Ok((Job::End, _)) | Err(TryRecvError::Disconnected) => {
                    *ended = true;
                    engine.push("", true)?;
                }
                Ok((Job::Sound(sound), _)) => own.extend(sound),
                Ok((Job::Change, _)) => {} // once this phrase is over
                Err(TryRecvError::Empty) => break,
            }
        }
        if started.is_some_and(|t| made - t.elapsed().as_secs_f64() > LEAD) {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        // Hurry gently when words pile up.
        let behind = due - made - CUSHION;
        let wanted = match behind {
            _ if behind < 0.3 => 4.6,
            _ if behind < 0.8 => 5.1,
            _ => 5.6,
        };
        if wanted != rate && !*ended {
            rate = wanted;
            engine.set_rate(rate)?;
        }
        match engine.next()? {
            Some(mut sound) => {
                started.get_or_insert_with(Instant::now);
                made += sound.len() as f64 / RATE as f64;
                play(&mut sound);
            }
            None if *ended => return Ok(()),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// The parts of audiocpp.h that are used. Everything returns 0 if it worked.
struct Calls {
    last_error: unsafe extern "C" fn() -> *const c_char,
    request_create: unsafe extern "C" fn() -> *mut c_void,
    request_free: unsafe extern "C" fn(*mut c_void),
    request_voice: unsafe extern "C" fn(*mut c_void, *const c_float, usize, c_int, c_int) -> c_int,
    request_option: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    start: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    push_text:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_float, c_int) -> c_int,
    next_event: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    event_free: unsafe extern "C" fn(*mut c_void),
    event_result: unsafe extern "C" fn(*const c_void) -> *const c_void,
    audio: unsafe extern "C" fn(
        *const c_void,
        *mut *const c_float,
        *mut usize,
        *mut c_int,
        *mut c_int,
    ) -> c_int,
}

#[repr(C)]
struct ModelConfig([*const c_char; 4]);
#[repr(C)]
struct BackendConfig(*const c_char, c_int, c_int);

/// How long the graphics card takes from beginning a phrase to its first sound.
#[derive(Clone, Copy, Default)]
struct Starts {
    /// When this phrase was begun, until there is any sound of it.
    begun: Option<Instant>,
    /// How long the last two took.
    took: [Duration; 2],
}

impl Starts {
    fn begin(mut self, now: Instant) -> Self {
        self.begun = Some(now);
        self
    }

    /// It needs more words first. That is up to whoever is talking, so this phrase does not count.
    fn wait(mut self) -> Self {
        self.begun = None;
        self
    }

    fn sound(mut self, now: Instant) -> Self {
        if let Some(begun) = self.begun.take() {
            self.took = [self.took[1], now - begun];
        }
        self
    }

    /// The shorter of the two, as something else may have held up the card once. Never most of the
    /// cushion, which is there for the next words.
    fn usual(self) -> Duration {
        let [a, b] = self.took;
        a.min(b).min(Duration::from_secs_f64(CUSHION / 2.0))
    }
}

/// Lives on one thread for as long as the app does, so the session is never freed.
struct Engine {
    calls: Calls,
    session: *mut c_void,
    request: *mut c_void,
    starts: Cell<Starts>,
    /// What brings each voice used so far to `LEVEL`.
    gains: HashMap<&'static str, f32>,
}

impl Engine {
    fn load(model_file: &Path, tell: &impl Fn(Step)) -> Result<Self, String> {
        let folder = settings::folder().join("engine");
        let (name, data) = chvox_voice::ENGINE;
        unpack(&folder, name, data, || tell(UNPACKING))?;
        tell(READING);
        // The engine unpacks how words are pronounced to the temporary folder, and cannot open it there if
        // the path has the letters that `plain_folder` is about.
        let temporary = settings::plain_folder().join("temp");
        if !settings::is_plain(&std::env::temp_dir()) && std::fs::create_dir_all(&temporary).is_ok()
        {
            // SAFETY: only happens on Windows, where this may be changed at any time.
            unsafe { std::env::set_var("TMP", &temporary) };
        }
        // SAFETY: this is the file from inside this program, and it stays loaded for good.
        let library = unsafe { Library::new(folder.join(name)) }
            .map_err(|_| "The voice needs a graphics card with up-to-date drivers.")?;
        let library: &Library = Box::leak(Box::new(library));
        macro_rules! call {
            ($name:literal) => {
                match unsafe { library.get(concat!($name, "\0").as_bytes()) } {
                    Ok(found) => *found,
                    Err(_) => return Err(concat!("The voice engine has no ", $name).into()),
                }
            };
        }
        let calls = Calls {
            last_error: call!("audiocpp_last_error"),
            request_create: call!("audiocpp_request_create"),
            request_free: call!("audiocpp_request_free"),
            request_voice: call!("audiocpp_request_set_voice_audio"),
            request_option: call!("audiocpp_request_set_option"),
            start: call!("audiocpp_stream_start"),
            push_text: call!("audiocpp_stream_push_text"),
            next_event: call!("audiocpp_stream_next_event"),
            event_free: call!("audiocpp_event_free"),
            event_result: call!("audiocpp_event_as_result"),
            audio: call!("audiocpp_result_audio"),
        };
        let registry_create: unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> c_int =
            call!("audiocpp_registry_create");
        let model_load: unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            *const ModelConfig,
            *const c_void,
            *mut *mut c_void,
        ) -> c_int = call!("audiocpp_model_load");
        let options_create: unsafe extern "C" fn() -> *mut c_void =
            call!("audiocpp_options_create");
        let options_set: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int =
            call!("audiocpp_options_set");
        let options_free: unsafe extern "C" fn(*mut c_void) = call!("audiocpp_options_free");
        let session_create: unsafe extern "C" fn(
            *const c_void,
            *const c_char,
            *const c_char,
            *const BackendConfig,
            *const c_void,
            *mut *mut c_void,
        ) -> c_int = call!("audiocpp_session_create");

        let mut engine = Self {
            calls,
            session: null_mut(),
            request: null_mut(),
            starts: Cell::default(),
            gains: HashMap::new(),
        };
        let (mut registry, mut model, mut session) = (null_mut(), null_mut(), null_mut());
        let file = CString::new(model_file.to_string_lossy().as_ref());
        let file = file.map_err(|e| e.to_string())?;
        let family = ModelConfig([c"voxtream3".as_ptr(), null(), null(), null()]);
        let card = BackendConfig(system::CARD.as_ptr(), 0, 2);
        // Remembers every voice, rather than its usual four, so that each is only prepared once.
        let slots = CString::new(VOICES.len().to_string()).map_err(|e| e.to_string())?;
        unsafe {
            engine.check(registry_create(null(), &mut registry))?;
            engine.check(model_load(
                registry,
                file.as_ptr(),
                &family,
                null(),
                &mut model,
            ))?;
            let options = options_create();
            engine.check(options_set(
                options,
                c"voxtream3.voice_cache_slots".as_ptr(),
                slots.as_ptr(),
            ))?;
            engine.check(session_create(
                model,
                c"clon".as_ptr(),
                c"streaming".as_ptr(),
                &card,
                options,
                &mut session,
            ))?;
            options_free(options);
            engine.session = session;
        }
        Ok(engine)
    }

    /// Copies a voice, and says some lines with it to nobody, unless that was done before. The engine
    /// remembers every voice, so that one is ready at once. Returns what brings it to `LEVEL`.
    /// `tell` hears how many slices of speech have been made so far. If it fails, such as for want of
    /// graphics memory, the voice from before goes on working.
    fn use_voice(
        &mut self,
        voice: &'static Voice,
        lines: usize,
        tell: impl Fn(usize),
    ) -> Result<f32, String> {
        let request = unsafe { (self.calls.request_create)() };
        let before = std::mem::replace(&mut self.request, request);
        let gain = self
            .describe(&voice.copies())
            .and_then(|()| match self.gains.get(voice.id) {
                Some(gain) => Ok((*gain, true)),
                None => self.warm_up(lines, tell),
            });
        let unused = match gain {
            Ok((gain, sure)) => {
                if sure {
                    self.gains.insert(voice.id, gain);
                }
                before
            }
            Err(_) => std::mem::replace(&mut self.request, before),
        };
        if !unused.is_null() {
            unsafe { (self.calls.request_free)(unused) };
        }
        gain.map(|(gain, _)| gain)
    }

    /// Fills in the request: the recording to copy, the language and the speed.
    fn describe(&self, sound: &[f32]) -> Result<(), String> {
        let (voice, option) = (self.calls.request_voice, self.calls.request_option);
        self.check(unsafe { voice(self.request, sound.as_ptr(), sound.len(), RATE as c_int, 1) })?;
        for (name, value) in [(c"language", c"en"), (c"speaking_rate", c"4.6")] {
            self.check(unsafe { option(self.request, name.as_ptr(), value.as_ptr()) })?;
        }
        Ok(())
    }

    fn check(&self, status: c_int) -> Result<(), String> {
        if status == 0 {
            return Ok(());
        }
        let reason = unsafe { CStr::from_ptr((self.calls.last_error)()) };
        Err(reason.to_string_lossy().into_owned())
    }

    /// Says some lines to nobody. Returns what brings the voice to `LEVEL` going by the last one, and whether
    /// that is worth remembering.
    fn warm_up(&self, lines: usize, tell: impl Fn(usize)) -> Result<(f32, bool), String> {
        let (mut loud, mut made, mut sure) = (LEVEL, 0, true);
        for line in 1.. {
            // A line that came out wrong is said again, but only once.
            if line > lines && (sure || line > lines + 1) {
                break;
            }
            self.begin()?;
            self.push("I was going to call you yesterday.", true)?;
            let mut all = vec![];
            while let Some(sound) = self.next()? {
                all.extend(sound);
                made += 1;
                tell(made);
            }
            loud = loudness(&all);
            sure = USUAL.contains(&loud) && all.len() > RATE;
        }
        Ok((LEVEL / loud.clamp(*USUAL.start(), *USUAL.end()), sure))
    }

    fn begin(&self) -> Result<(), String> {
        self.starts.set(self.starts.get().begin(Instant::now()));
        self.check(unsafe { (self.calls.start)(self.session, self.request) })
    }

    fn push(&self, text: &str, last: bool) -> Result<(), String> {
        self.push_text(text, 0.0, last)
    }

    /// Syllables per second from here on.
    fn set_rate(&self, rate: f32) -> Result<(), String> {
        self.push_text("", rate, false)
    }

    fn push_text(&self, text: &str, rate: f32, last: bool) -> Result<(), String> {
        let text = CString::new(text).map_err(|e| e.to_string())?;
        let push = self.calls.push_text;
        self.check(unsafe {
            push(
                self.session,
                text.as_ptr(),
                c"en".as_ptr(),
                rate,
                last.into(),
            )
        })
    }

    /// The next 80 ms, or nothing while it needs more words or has finished.
    fn next(&self) -> Result<Option<Vec<f32>>, String> {
        let mut event = null_mut();
        self.check(unsafe { (self.calls.next_event)(self.session, &mut event) })?;
        let starts = self.starts.get();
        if event.is_null() {
            self.starts.set(starts.wait());
            return Ok(None);
        }
        self.starts.set(starts.sound(Instant::now()));
        let (mut samples, mut count) = (null(), 0);
        let sound = unsafe {
            let result = (self.calls.event_result)(event);
            let status =
                (self.calls.audio)(result, &mut samples, &mut count, null_mut(), null_mut());
            let sound = self
                .check(status)
                .map(|()| std::slice::from_raw_parts(samples, count).to_vec());
            (self.calls.event_free)(event);
            sound
        };
        sound.map(Some)
    }
}

/// Puts a file from inside the program where the system can load it, unless it is there already.
fn unpack(folder: &Path, name: &str, data: &[u8], tell: impl Fn()) -> Result<(), String> {
    let path = folder.join(name);
    if std::fs::read(&path).is_ok_and(|found| found == data) {
        return Ok(());
    }
    tell();
    // A Mac refuses to run a program file that was written over, so it is made afresh.
    let _ = std::fs::remove_file(&path);
    let written = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&path, data));
    written.map_err(|e| format!("Could not save {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After phrases that took this many milliseconds to their first sound.
    fn usual(phrases: &[u64]) -> u128 {
        let now = Instant::now();
        let one = |starts: Starts, ms: &u64| {
            let sound = now + Duration::from_millis(*ms);
            // Only the first sound counts.
            starts
                .begin(now)
                .sound(sound)
                .sound(sound + Duration::from_secs(1))
        };
        phrases
            .iter()
            .fold(Starts::default(), one)
            .usual()
            .as_millis()
    }

    #[test]
    fn one_slow_start_changes_nothing() {
        assert_eq!(usual(&[]), 0);
        assert_eq!(usual(&[200, 210]), 200);
        assert_eq!(usual(&[200, 210, 700]), 210);
        assert_eq!(usual(&[200, 700, 220]), 220);
    }

    #[test]
    fn most_of_the_cushion_always_stays() {
        assert_eq!(usual(&[700, 900]), 300);
    }

    #[test]
    fn waiting_for_words_does_not_count() {
        let now = Instant::now();
        let later = |ms| now + Duration::from_millis(ms);
        let mut starts = Starts {
            took: [Duration::from_millis(200); 2],
            ..Default::default()
        };
        for _ in 0..2 {
            starts = starts.begin(now).wait().wait().sound(later(290));
        }
        assert_eq!(starts.usual().as_millis(), 200);
    }
}
