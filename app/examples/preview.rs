//! cargo run --example preview -- SCREEN, one of: welcome downloading loading cable elsewhere
//! stopped running paused quiet problem update updating settings voices playing trouble switching
//! interrupted changing unplugged recording saved storyteller fetching recorder
use chvox::audio::{Lists, Picked};
use chvox::models::{FULL, LIGHT, Model, Way};
use chvox::session::{Event, Live, Step};
use chvox::ui::{App, Download, Ended, Part, Stage, Update, application, open, open_part};
use chvox::update::Release;
use chvox::voices::VOICES;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

fn talk(live: &Live, quiet: bool) {
    let loud = |i: f32| {
        let word = (i * 0.21).sin() * (i * 0.057 + 0.8).sin();
        match quiet {
            true => 0.0,
            false => (word.max(0.0) * (0.55 + 0.45 * (i * 1.9).sin())).powi(2) * 0.5,
        }
    };
    for i in 0..=u32::MAX {
        live.push(loud(i as f32), loud(i as f32 - 33.0) * 1.3);
        live.taken.pass(16_000, [loud(i as f32); 512].into_iter());
        live.begun.store(true, Relaxed);
        if i > 100 {
            std::thread::sleep(Duration::from_millis(32));
        }
    }
}

fn device(name: &str) -> Picked {
    Picked {
        id: name.into(),
        name: name.into(),
    }
}

fn stage(screen: &str) -> Stage {
    match screen {
        "welcome" => Stage::Welcome(None),
        "trouble" => Stage::Welcome(Some(
            "The download stopped: the connection was cut off. Try again to carry on.".into(),
        )),
        "downloading" => {
            let download = Download::default();
            download.done.store(91_000_000, Relaxed);
            download.left.store(170, Relaxed);
            Stage::Downloading(Arc::new(download))
        }
        "loading" => Stage::Loading(Step {
            title: "Preparing your graphics card",
            about: "Quick, except the first time.",
            slow: "The first time can take 20 seconds or more. After that it is quick.",
            done: 0.33,
        }),
        "cable" => Stage::NoCable(None),
        "unplugged" => Stage::NoCable(Some("Headphones (HyperX Cloud II Wireless)".into())),
        "elsewhere" => Stage::Elsewhere,
        "stopped" => Stage::Stopped("No microphone was found.".into()),
        _ => Stage::Running,
    }
}

fn update(screen: &str) -> Update {
    let release = Arc::new(Release {
        version: "0.3.0".into(),
        app: Some("Chvox".into()),
        url: String::new(),
        size: 100,
        sha256: String::new(),
    });
    match screen {
        "update" => Update::Found(release),
        "updating" => {
            let download = Download::default();
            download.done.store(45, Relaxed);
            Update::Fetching(release, Arc::new(download), 0)
        }
        _ => Update::None,
    }
}

fn pretend(screen: &str, cx: &mut gpui::Context<App>) -> App {
    let mut app = App::showing(stage(screen), cx);
    app.update = update(screen);
    if screen == "paused" {
        app.pause.toggle();
    }
    let live = Arc::new(Live::default());
    app.live = Some(live.clone());
    let folder = std::env::temp_dir().join("chvox-preview");
    if screen == "recording" {
        app.recording = Some(live.record(folder.clone(), true));
    }
    if screen == "saved" {
        app.ended = Some(Ended {
            text: "Recording saved.".into(),
            file: Some(folder.join("Chvox.wav")),
            until: None,
        });
    }
    app.settings.recordings = Some(folder);
    let quiet = screen == "quiet";
    std::thread::spawn(move || talk(&live, quiet));
    if screen == "playing" {
        app.playing = Some((VOICES[0].id, Instant::now(), Duration::from_secs(6)));
    }
    app.settings.recogniser = &LIGHT;
    let way = |model| Way {
        model,
        recogniser: if model == Model::Standard {
            &FULL
        } else {
            &LIGHT
        },
    };
    if let Some(way) = match screen {
        "switching" => Some(way(Model::Standard)),
        "fetching" => Some(way(Model::Storyteller)),
        _ => None,
    } {
        app.wanted = Some(way);
        app.fetching = Some((way, Arc::default(), 45));
    }
    if screen == "interrupted" {
        app.settings.next = Some(way(Model::Standard));
        app.models = "nowhere".into();
    }
    if screen == "storyteller" {
        app.settings.model = Model::Storyteller;
    }
    app.changing = screen == "changing";
    if screen == "problem" {
        let notice = "Webcam (C920) is not connected, so another device is used.";
        app.show(Event::Notice(notice.into()));
    }
    app.lists = Lists {
        mics: vec![
            device("Microphone (HyperX Cloud II Wireless)"),
            device("Webcam (C920)"),
        ],
        outputs: vec![
            device("Headphones (HyperX Cloud II Wireless)"),
            device("Speakers (Realtek(R) Audio)"),
            device("CABLE Input (VB-Audio Virtual Cable)"),
        ],
    };
    app
}

fn main() {
    let screen = std::env::args().nth(1).unwrap_or_else(|| "running".into());
    application().run(move |cx| {
        let shown = screen.clone();
        let build = move |cx: &mut gpui::Context<App>| pretend(&shown, cx);
        match screen.as_str() {
            "settings" | "switching" | "interrupted" | "storyteller" | "fetching" => {
                open_part(cx, Part::Settings, build)
            }
            "voices" | "playing" | "changing" => open_part(cx, Part::Voices, build),
            "recorder" => open_part(cx, Part::Recorder, build),
            _ => open(cx, build),
        }
    });
}
