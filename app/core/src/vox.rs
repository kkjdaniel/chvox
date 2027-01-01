use crate::audio::EDGE;
use crate::engine::{RATE, loudest, loudness};
use crate::library::{self, BACKEND, Backend, LastError};
use crate::session::{Event, Step};
use crate::voices::{Tuned, VOICES};
use crate::{logbook, models};
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_float, c_int, c_void};
use std::ops::RangeInclusive;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CLEAR: f64 = 5.2;
const CUSHION_SECS: f64 = 0.3;
const HOLD_SECS: f64 = 0.3;
const SLOWDOWN_PER_SEC_SHORT: f64 = 0.6;
/// A phrase of a word or two, like "No." or "Sure.", is said at this speed when it ends before the voice
/// has begun it. At the usual one the voice cuts every twentieth of them short, and more are hard to make out.
const CALM: f32 = 3.4;
const CALM_PHRASE_MAX_WORDS: usize = 2;
const SECS_PER_PHONEME: f64 = 0.08;
const SOUND_AHEAD_SECS: RangeInclusive<f64> = 0.1..=0.3;
const SLOWEST_FRAMES_AHEAD: f64 = 5.0;
/// A frame of sound with nothing louder than this in it is silence, at the usual level. The engine makes
/// many after the last word of a phrase, which would keep the next phrase waiting. The faintest sounds of
/// speech, like the end of "off", are twice as loud.
const SILENT: f32 = 0.005;
/// The engine often begins a phrase with a frame of nothing. A first frame with a sound of the first word in it is
/// louder than this.
const START: f32 = 0.015;
/// Once it is on the last phoneme of a phrase, so many frames this quiet mean that the voice is done. Now and then
/// it went on after them, and said the last word again like an echo. The gap before the "t" in "fact" is shorter.
const DONE: f32 = 0.01;
const DONE_FRAMES: usize = 2;
const FINISH_FRAMES_AHEAD: f64 = 1.5;
const FINISH_AHEAD_SECS: RangeInclusive<f64> = 0.03..=0.15;
const DEVICE_SECS: f64 = 0.01;
/// The engine's first sound of every phrase jumps up from nothing, and that click takes this long to fade.
const CLICK: usize = RATE * 3 / 100;
/// Every word is louder than this in places. Now and then the voice makes nothing but silence of a short
/// phrase like "No.", and then it has another go at it: up to so many times, as the engine does itself when
/// it is given a whole text at once.
const VOICED: f32 = 0.03;
const GOES: usize = 3;
const BACKLOG_SECS_TO_SKIP_SILENCE: f64 = 0.2;

const LEVEL: f32 = 0.1;
const USUAL: RangeInclusive<f32> = 0.04..=0.25;

const READ: f32 = 0.33;
const PREPARED: f32 = 0.6;
pub const LOADED: f32 = 0.74;

const READING: Step = Step {
    title: "Loading the voice",
    about: "Moving it onto your graphics card.",
    slow: "Still working. This depends on how fast your disk is.",
    done: 0.0,
};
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
const LINES: usize = 3;
/// How many voices that people added stay ready, besides all of Chvox's own. The engine has to listen to the
/// recordings of any others again.
const ADDED: usize = 24;
const SLICES: f32 = 75.0;

type Play = Box<dyn Fn(&[f32]) + Send>;
type Phrase = VecDeque<(f64, f32)>;

enum Job {
    PreparePhrase,
    Say { text: String, look_ahead: String },
    LookAhead(String),
    End,
    Change,
}

pub struct Vox {
    jobs: Mutex<Sender<Job>>,
    output: Mutex<Option<Play>>,
    waiting: Mutex<VecDeque<Phrase>>,
    voice: Mutex<Tuned>,
    ready: Mutex<Tuned>,
    troubles: Mutex<Vec<Event>>,
}

static VOX: OnceLock<Vox> = OnceLock::new();

pub fn get() -> Option<&'static Vox> {
    VOX.get()
}

pub fn start(
    models: &Path,
    voice: impl Into<Tuned>,
    tell: impl Fn(Step) + Send + 'static,
) -> Result<(), String> {
    let voice = voice.into();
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
        drop(tell);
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
    pub fn use_voice(&self, voice: impl Into<Tuned>) {
        *self.voice.lock().unwrap() = voice.into();
        let _ = self.send(Job::Change);
    }

    pub fn changing(&self) -> bool {
        let chosen = self.voice.lock().unwrap().key();
        chosen != self.ready.lock().unwrap().key()
    }

    pub fn begin(&self) {
        let _ = self.send(Job::PreparePhrase);
    }

    /// `next` is what will probably follow: it is not said, but the words sound as if it were coming.
    pub fn say(&self, text: &str, next: &str, loudness: f32) -> Result<(), String> {
        if let Some(last) = self.waiting.lock().unwrap().back_mut() {
            last.push_back((seconds(text), loudness));
        }
        self.send(Job::Say {
            text: text.to_string(),
            look_ahead: next.to_string(),
        })
    }

    pub fn expect(&self, next: &str) {
        let _ = self.send(Job::LookAhead(next.to_string()));
    }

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
        let sent = self.jobs.lock().unwrap().send(job);
        sent.map_err(|_| "the voice stopped".into())
    }

    fn play(&self, sound: &mut [f32], level: &mut Level) {
        if let Some(phrase) = self.waiting.lock().unwrap().front_mut() {
            let mut made = sound.len() as f64 / RATE as f64;
            while let Some((left, loudness)) = phrase.front_mut() {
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
            level.now += (level.wanted - level.now) * 0.0004;
            *v *= level.now * level.gain;
        }
        self.hand_over(sound);
    }

    fn hand_over(&self, sound: &[f32]) {
        logbook::played(sound);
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
    gain: f32,
    wanted: f32,
    now: f32,
}

fn seconds(text: &str) -> f64 {
    (text.chars().count() + 1) as f64 / 18.0
}

fn run(mut engine: Engine, gain: f32, mut voice: Tuned, work: &Receiver<Job>, vox: &Vox) {
    logbook::about("Voice", &voice.name());
    let mut level = Level {
        gain,
        wanted: 1.0,
        now: 1.0,
    };
    let mut state = AcrossPhrases {
        phrase_prepared: false,
        heard_until: Instant::now(),
        slowest_frame_secs: 0.0,
        gain_to_usual_level: gain,
    };
    loop {
        let chosen = *vox.voice.lock().unwrap();
        if chosen.key() != voice.key() {
            state.phrase_prepared = false;
            match engine.use_voice(chosen, 1, |_| ()) {
                Ok(gain) => {
                    (voice, level.gain, state.gain_to_usual_level) = (chosen, gain, gain);
                    logbook::about("Voice", &voice.name());
                    *vox.ready.lock().unwrap() = chosen;
                }
                Err(trouble) => {
                    let mut wanted = vox.voice.lock().unwrap();
                    if wanted.key() == chosen.key() {
                        *wanted = voice;
                    }
                    drop(wanted);
                    vox.report(Event::Notice(format!(
                        "{} could not be used, so you still sound like {}: {trouble}",
                        chosen.name(),
                        voice.name()
                    )));
                }
            }
        }
        let (first, look_ahead) = match work.recv() {
            Ok(Job::Say { text, look_ahead }) => (text, look_ahead),
            Ok(Job::PreparePhrase) => {
                state.phrase_prepared = state.phrase_prepared || engine.begin().is_ok();
                continue;
            }
            Ok(Job::End) => {
                vox.finished();
                continue;
            }
            Ok(Job::Change | Job::LookAhead(_)) => continue,
            Err(_) => return,
        };
        let mut ended = false;
        let play = |sound: &mut [f32]| vox.play(sound, &mut level);
        let said = phrase(
            &engine,
            (&first, look_ahead),
            work,
            &mut ended,
            &mut state,
            play,
        );
        if let Err(trouble) = said {
            vox.report(Event::Said {
                text: first,
                ended: true,
                trouble: Some(trouble),
            });
        }
        while !ended {
            match work.recv() {
                Ok(Job::Say { .. } | Job::LookAhead(_) | Job::Change | Job::PreparePhrase) => {}
                Ok(Job::End) | Err(_) => ended = true,
            }
        }
        vox.finished();
    }
}

struct AcrossPhrases {
    phrase_prepared: bool,
    heard_until: Instant,
    slowest_frame_secs: f64,
    gain_to_usual_level: f32,
}

impl AcrossPhrases {
    fn enough_sound_ahead(&self) -> bool {
        let ahead = self.heard_until.saturating_duration_since(Instant::now());
        let wanted = (SLOWEST_FRAMES_AHEAD * self.slowest_frame_secs)
            .clamp(*SOUND_AHEAD_SECS.start(), *SOUND_AHEAD_SECS.end());
        ahead.as_secs_f64() > wanted
    }

    fn about_to_run_out(&self) -> bool {
        let ahead = self.heard_until.saturating_duration_since(Instant::now());
        let needed = (FINISH_FRAMES_AHEAD * self.slowest_frame_secs)
            .clamp(*FINISH_AHEAD_SECS.start(), *FINISH_AHEAD_SECS.end());
        ahead.as_secs_f64() < needed + f64::from(EDGE) / RATE as f64 + DEVICE_SECS
    }
}

fn syllables_per_sec(unsaid_phonemes: f64) -> f32 {
    let secs_short = (CUSHION_SECS - unsaid_phonemes * SECS_PER_PHONEME).max(0.0);
    let eased = CLEAR * (1.0 - SLOWDOWN_PER_SEC_SHORT * secs_short);
    ((eased * 5.0).round() / 5.0) as f32
}

fn syllables_per_sec_for_unbegun_phrase(words: &str) -> f32 {
    match words.split_whitespace().count() <= CALM_PHRASE_MAX_WORDS {
        true => CALM,
        false => syllables_per_sec(estimated_phonemes(words)),
    }
}

fn estimated_phonemes(text: &str) -> f64 {
    text.chars().filter(|c| c.is_alphanumeric()).count() as f64 * 0.8
}

fn phrase(
    engine: &Engine,
    (first, mut look_ahead): (&str, String),
    work: &Receiver<Job>,
    ended: &mut bool,
    state: &mut AcrossPhrases,
    mut play: impl FnMut(&mut [f32]),
) -> Result<(), String> {
    if !std::mem::take(&mut state.phrase_prepared) {
        engine.begin()?;
    }
    engine.push(first, &look_ahead, false)?;
    logbook::note("voice", || format!("begins a phrase with \"{first}\""));
    let (mut unsaid_phonemes, mut told_rate) = (estimated_phonemes(first), 0.0);
    let mut unvoiced_words = Some(first.to_string());
    let (mut spoke, mut goes) = (false, GOES);
    let mut trailing_silence: Vec<Vec<f32>> = vec![];
    let mut quiet_frames_at_the_end = 0;
    let mut first_frame = true;
    let mut last_word_finished = false;
    let came = Instant::now();
    loop {
        while !*ended {
            match work.try_recv() {
                Ok(Job::Say {
                    text,
                    look_ahead: after,
                }) => {
                    unsaid_phonemes += estimated_phonemes(&text);
                    look_ahead = after;
                    engine.push(&text, &look_ahead, false)?;
                    unvoiced_words = unvoiced_words.map(|words| format!("{words} {text}"));
                }
                Ok(Job::LookAhead(after)) => {
                    look_ahead = after;
                    engine.push("", &look_ahead, false)?;
                }
                Ok(Job::End) | Err(TryRecvError::Disconnected) => {
                    *ended = true;
                    let rate = match (spoke, &unvoiced_words) {
                        (false, Some(words)) => syllables_per_sec_for_unbegun_phrase(words),
                        _ => syllables_per_sec(unsaid_phonemes),
                    };
                    engine.end(rate)?;
                    logbook::note("voice", || {
                        format!("is told the end, and says the rest at {rate} syllables a second")
                    });
                }
                Ok(Job::Change | Job::PreparePhrase) => {}
                Err(TryRecvError::Empty) => break,
            }
        }
        let few_words = unsaid_phonemes * SECS_PER_PHONEME < CUSHION_SECS + HOLD_SECS;
        let may_wait = first_frame && !*ended && came.elapsed().as_secs_f64() < HOLD_SECS;
        if few_words && may_wait {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let finish_now_to_free_the_engine = *ended;
        if !finish_now_to_free_the_engine && state.enough_sound_ahead() {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let wanted = syllables_per_sec(unsaid_phonemes);
        if wanted != told_rate && !*ended {
            told_rate = wanted;
            engine.set_rate(&look_ahead, told_rate)?;
        }
        let asked = Instant::now();
        let mut made = engine.make()?;
        let words_are_late = matches!(made, Made::AllSaid) && spoke && !*ended;
        let finishes_word = words_are_late && !last_word_finished && state.about_to_run_out();
        if finishes_word {
            made = engine.finish_word()?;
        }
        match made {
            Made::Frame {
                mut sound,
                unsaid_phonemes: left,
            } => {
                last_word_finished = finishes_word;
                if std::mem::take(&mut first_frame) {
                    hush_click(&mut sound);
                }
                match finishes_word {
                    true => leave_out_the_next_word(&mut sound),
                    false => logbook::voice_goes_on(),
                }
                let took = asked.elapsed().as_secs_f64();
                state.slowest_frame_secs = took.max(state.slowest_frame_secs * 0.98);
                unsaid_phonemes = left as f64;
                let backlog_secs = unsaid_phonemes * SECS_PER_PHONEME;
                let loudest = loudest(&sound) * state.gain_to_usual_level;
                if loudest > VOICED {
                    unvoiced_words = None;
                }
                let at_the_end = *ended && unvoiced_words.is_none() && left <= 1;
                quiet_frames_at_the_end = match at_the_end && loudest < DONE {
                    true => quiet_frames_at_the_end + 1,
                    false => 0,
                };
                if quiet_frames_at_the_end == DONE_FRAMES {
                    logbook::note("voice", || "has said the phrase".into());
                    return Ok(());
                }
                let silent = loudest < SILENT;
                if !spoke && loudest < START
                    || silent && backlog_secs > BACKLOG_SECS_TO_SKIP_SILENCE
                {
                    continue;
                }
                if silent && *ended {
                    trailing_silence.push(sound);
                    continue;
                }
                if !spoke {
                    logbook::note("voice", || "makes its first sound".into());
                }
                spoke = true;
                for mut sound in trailing_silence.drain(..).chain([sound]) {
                    let length = Duration::from_secs_f64(sound.len() as f64 / RATE as f64);
                    state.heard_until = state.heard_until.max(Instant::now()) + length;
                    play(&mut sound);
                }
            }
            Made::AllSaid if *ended => {
                let Some(words) = unvoiced_words.as_ref().filter(|_| goes > 0) else {
                    logbook::note("voice", || "has said the phrase".into());
                    return Ok(());
                };
                logbook::note("voice", || {
                    format!("made nothing but silence, so it says \"{words}\" again")
                });
                goes -= 1;
                trailing_silence.clear();
                first_frame = true;
                engine.begin()?;
                engine.push(words, "", false)?;
                engine.end(syllables_per_sec_for_unbegun_phrase(words))?;
            }
            Made::AllSaid => {
                logbook::voice_waits(unsaid_phonemes);
                unsaid_phonemes = 0.0;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn hush_click(sound: &mut [f32]) {
    for (i, v) in sound.iter_mut().take(CLICK).enumerate() {
        *v *= (i as f32 / CLICK as f32).powi(2);
    }
}

fn leave_out_the_next_word(sound: &mut Vec<f32>) {
    const PART: usize = RATE / 100;
    const TWICE_AS_LOUD: f32 = 4.0;
    const DIES_AWAY: f32 = 2.5;
    let power = |part: &[f32]| part.iter().map(|v| v * v).sum::<f32>();
    let powers: Vec<f32> = sound.chunks(PART).map(power).collect();
    let quietest = (0..powers.len()).min_by(|a, b| powers[*a].total_cmp(&powers[*b]));
    let Some(quietest) = quietest else { return };
    let loudest_after = powers[quietest..].iter().copied().fold(0.0, f32::max);
    let gets_louder = loudest_after > powers[quietest] * TWICE_AS_LOUD;
    let dies_away = loudest_after > powers[powers.len() - 1] * DIES_AWAY;
    if gets_louder && !dies_away {
        sound.truncate((quietest + 1) * PART);
    }
}

struct Calls {
    last_error: LastError,
    request_create: unsafe extern "C" fn() -> *mut c_void,
    request_free: unsafe extern "C" fn(*mut c_void),
    request_voice: unsafe extern "C" fn(*mut c_void, *const c_float, usize, c_int, c_int) -> c_int,
    request_option: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    start: unsafe extern "C" fn(*mut c_void, *const c_void) -> c_int,
    finish_word: unsafe extern "C" fn(*mut c_void) -> c_int,
    push_text: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_char,
        *const c_char,
        c_float,
        c_int,
    ) -> c_int,
    next_event: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
    event_free: unsafe extern "C" fn(*mut c_void),
    event_result: unsafe extern "C" fn(*const c_void) -> *const c_void,
    text: unsafe extern "C" fn(*const c_void, *mut *const c_char, *mut *const c_char) -> c_int,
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

enum Made {
    Frame {
        sound: Vec<f32>,
        unsaid_phonemes: usize,
    },
    AllSaid,
}

struct Engine {
    calls: Calls,
    session: *mut c_void,
    request: *mut c_void,
    gains: HashMap<(&'static str, i8), f32>,
}

impl Engine {
    fn load(model_file: &Path, tell: &impl Fn(Step)) -> Result<Self, String> {
        let library = library::load(tell)?;
        tell(READING);
        macro_rules! call {
            ($name:literal) => {
                library::call!(library, $name)
            };
        }
        let calls = Calls {
            last_error: call!("audiocpp_last_error"),
            request_create: call!("audiocpp_request_create"),
            request_free: call!("audiocpp_request_free"),
            request_voice: call!("audiocpp_request_set_voice_audio"),
            request_option: call!("audiocpp_request_set_option"),
            start: call!("audiocpp_stream_start"),
            finish_word: call!("audiocpp_stream_finish_word"),
            push_text: call!("audiocpp_stream_push_text"),
            next_event: call!("audiocpp_stream_next_event"),
            event_free: call!("audiocpp_event_free"),
            event_result: call!("audiocpp_event_as_result"),
            text: call!("audiocpp_result_text"),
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
            *const Backend,
            *const c_void,
            *mut *mut c_void,
        ) -> c_int = call!("audiocpp_session_create");

        let mut engine = Self {
            calls,
            session: null_mut(),
            request: null_mut(),
            gains: HashMap::new(),
        };
        let (mut registry, mut model, mut session) = (null_mut(), null_mut(), null_mut());
        let file = CString::new(model_file.to_string_lossy().as_ref());
        let file = file.map_err(|e| e.to_string())?;
        let family = ModelConfig([c"voxtream3".as_ptr(), null(), null(), null()]);
        let slots = CString::new((VOICES.len() + ADDED).to_string()).map_err(|e| e.to_string())?;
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
                &BACKEND,
                options,
                &mut session,
            ))?;
            options_free(options);
            engine.session = session;
        }
        Ok(engine)
    }

    fn use_voice(
        &mut self,
        voice: Tuned,
        lines: usize,
        tell: impl Fn(usize),
    ) -> Result<f32, String> {
        let request = unsafe { (self.calls.request_create)() };
        let before = std::mem::replace(&mut self.request, request);
        let gain =
            self.describe(&voice.copies())
                .and_then(|()| match self.gains.get(&voice.key()) {
                    Some(gain) => Ok((*gain, true)),
                    None => self.warm_up(lines, tell),
                });
        let unused = match gain {
            Ok((gain, sure)) => {
                if sure {
                    self.gains.insert(voice.key(), gain);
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

    fn describe(&self, sound: &[f32]) -> Result<(), String> {
        let (voice, option) = (self.calls.request_voice, self.calls.request_option);
        self.check(unsafe { voice(self.request, sound.as_ptr(), sound.len(), RATE as c_int, 1) })?;
        for (name, value) in [(c"language", c"en"), (c"speaking_rate", c"4.6")] {
            self.check(unsafe { option(self.request, name.as_ptr(), value.as_ptr()) })?;
        }
        Ok(())
    }

    fn check(&self, status: c_int) -> Result<(), String> {
        library::check(self.calls.last_error, status)
    }

    fn warm_up(&self, lines: usize, tell: impl Fn(usize)) -> Result<(f32, bool), String> {
        let (mut loud, mut made, mut sure) = (LEVEL, 0, true);
        for line in 1.. {
            if line > lines && (sure || line > lines + 1) {
                break;
            }
            self.begin()?;
            self.push("I was going to call you yesterday.", "", true)?;
            let mut all = vec![];
            while let Made::Frame { sound, .. } = self.make()? {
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
        self.check(unsafe { (self.calls.start)(self.session, self.request) })
    }

    fn push(&self, text: &str, look_ahead: &str, last: bool) -> Result<(), String> {
        self.push_text(text, look_ahead, 0.0, last)
    }

    fn end(&self, syllables_per_sec_for_the_rest: f32) -> Result<(), String> {
        self.push_text("", "", syllables_per_sec_for_the_rest, true)
    }

    fn set_rate(&self, look_ahead: &str, syllables_per_sec: f32) -> Result<(), String> {
        self.push_text("", look_ahead, syllables_per_sec, false)
    }

    fn push_text(
        &self,
        text: &str,
        look_ahead: &str,
        syllables_per_sec: f32,
        last: bool,
    ) -> Result<(), String> {
        let text = CString::new(text).map_err(|e| e.to_string())?;
        let look_ahead = CString::new(look_ahead).map_err(|e| e.to_string())?;
        let push = self.calls.push_text;
        self.check(unsafe {
            push(
                self.session,
                text.as_ptr(),
                c"en".as_ptr(),
                look_ahead.as_ptr(),
                syllables_per_sec,
                last.into(),
            )
        })
    }

    fn finish_word(&self) -> Result<Made, String> {
        self.check(unsafe { (self.calls.finish_word)(self.session) })?;
        self.make()
    }

    fn make(&self) -> Result<Made, String> {
        let mut event = null_mut();
        self.check(unsafe { (self.calls.next_event)(self.session, &mut event) })?;
        if event.is_null() {
            return Ok(Made::AllSaid);
        }
        let (mut samples, mut count) = (null(), 0);
        let (mut text, mut language) = (null(), null());
        unsafe {
            let result = (self.calls.event_result)(event);
            let status =
                (self.calls.audio)(result, &mut samples, &mut count, null_mut(), null_mut());
            let sound = self
                .check(status)
                .map(|()| std::slice::from_raw_parts(samples, count).to_vec());
            let unsaid = match (self.calls.text)(result, &mut text, &mut language) {
                0 if !text.is_null() => CStr::from_ptr(text).to_str().ok(),
                _ => None,
            };
            let unsaid_phonemes = unsaid.and_then(|count| count.parse().ok()).unwrap_or(0);
            (self.calls.event_free)(event);
            sound.map(|sound| Made::Frame {
                sound,
                unsaid_phonemes,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talks_at_the_clear_speed_with_a_cushion_of_words() {
        let cushion = CUSHION_SECS / SECS_PER_PHONEME;
        assert_eq!(syllables_per_sec(cushion), CLEAR as f32);
        assert_eq!(syllables_per_sec(cushion * 10.0), CLEAR as f32);
    }

    #[test]
    fn only_a_phrase_of_a_word_or_two_is_said_calmly_when_it_ends_before_it_is_begun() {
        let rates = ["No.", "Okay, good."].map(syllables_per_sec_for_unbegun_phrase);
        assert_eq!(rates, [CALM; 2]);
        let whole = "I was going to call you yesterday, but my phone died.";
        assert_eq!(syllables_per_sec_for_unbegun_phrase(whole), CLEAR as f32);
        assert!(syllables_per_sec_for_unbegun_phrase("Give me one") > CALM + 1.0);
    }

    #[test]
    fn the_click_at_the_start_goes_and_the_first_word_stays() {
        let click = |i: usize| 0.0107 * (-(i as f32) / (RATE as f32 * 0.008)).exp();
        let mut sound: Vec<f32> = (0..RATE * 2 / 25).map(click).collect();
        let before = loudest(&sound);
        hush_click(&mut sound);
        assert!(loudest(&sound) < before / 10.0, "{}", loudest(&sound));
        let mut word = vec![0.3; RATE * 2 / 25];
        hush_click(&mut word);
        assert_eq!(word[0], 0.0);
        assert!(word[CLICK..].iter().all(|v| *v == 0.3));
    }

    #[test]
    fn the_end_of_a_word_stops_before_the_next_one() {
        let sound = |levels: [f32; 8]| -> Vec<f32> {
            let parts = levels.iter().map(|level| vec![*level; RATE / 100]);
            parts.flatten().collect()
        };
        let mut fades = sound([0.3, 0.2, 0.1, 0.05, 0.02, 0.01, 0.005, 0.001]);
        let whole = fades.clone();
        leave_out_the_next_word(&mut fades);
        assert_eq!(fades, whole);
        let mut goes_on = sound([0.3, 0.1, 0.01, 0.05, 0.1, 0.2, 0.3, 0.3]);
        leave_out_the_next_word(&mut goes_on);
        assert_eq!(goes_on.len(), RATE * 3 / 100);
        let mut ends_in_t = sound([0.1, 0.02, 0.001, 0.001, 0.001, 0.1, 0.05, 0.02]);
        let whole = ends_in_t.clone();
        leave_out_the_next_word(&mut ends_in_t);
        assert_eq!(ends_in_t, whole);
    }

    #[test]
    fn talks_slower_when_the_words_are_about_to_run_out() {
        let rates = [3.0, 2.0, 1.0, 0.0].map(syllables_per_sec);
        assert!(rates.is_sorted_by(|a, b| a >= b), "{rates:?}");
        assert!(rates[3] < CLEAR as f32 - 0.5 && rates[3] > 4.0, "{rates:?}");
    }

    #[test]
    fn the_speed_changes_in_steps() {
        for unsaid in 0..40 {
            let fifths = syllables_per_sec(f64::from(unsaid)) * 5.0;
            assert!((fifths - fifths.round()).abs() < 1e-3, "{unsaid}");
        }
    }
}
