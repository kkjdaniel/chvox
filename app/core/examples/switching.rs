//! Changes voice again and again, for watching how much memory that takes. Nothing is played.
//!
//! switching [ROUNDS]     goes through every voice ROUNDS times, 4 unless given
use chvox_core::{models, voices::VOICES, vox};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

fn main() {
    let rounds = std::env::args().nth(1).map_or(4, |n| n.parse().unwrap());
    vox::start(&models::folder(), &VOICES[0], |_| ()).expect("the voice starts");
    let vox = vox::get().unwrap();
    let (made, heard) = channel();
    vox.play_to(move |_| made.send(()).unwrap());
    for round in 1..=rounds {
        for voice in VOICES {
            while heard.recv_timeout(Duration::from_millis(300)).is_ok() {} // the last one finishes
            let begun = Instant::now();
            vox.use_voice(voice);
            vox.say("Yes.", 0.1).unwrap();
            vox.end().unwrap();
            let said = heard.recv_timeout(Duration::from_secs(15)).is_ok();
            let seconds = begun.elapsed().as_secs_f64();
            println!("round {round} {}: {seconds:.2} s, said: {said}", voice.id);
        }
    }
}
