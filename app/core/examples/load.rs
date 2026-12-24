//! What the voice costs by itself, at real speed. Nothing is played.
use chvox_core::{models, voices::VOICES, vox};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn main() {
    let start = Instant::now();
    let tell = move |step: chvox_core::session::Step| {
        let (seconds, share) = (start.elapsed().as_secs_f64(), step.done * 100.0);
        println!("{seconds:.2} s {share:3.0}% {}", step.title);
    };
    vox::start(&models::folder(), &VOICES[0], tell).expect("the voice starts");
    println!("loaded in {:.1} s", start.elapsed().as_secs_f64());
    let vox = vox::get().unwrap();
    let made = Arc::new(Mutex::new((0usize, None::<Instant>)));
    let shared = made.clone();
    vox.play_to(move |sound| {
        let mut made = shared.lock().unwrap();
        made.0 += sound.len();
        made.1.get_or_insert_with(Instant::now);
    });
    println!("READY");
    std::thread::sleep(Duration::from_secs(6));
    println!("TALKING");
    let line = "Wait, there are two of them behind the wall, so go left and I will cover you. Honestly, that was the funniest thing I have seen all week.";
    let words: Vec<&str> = line.split(' ').collect();
    for _ in 0..2 {
        let begun = Instant::now();
        *made.lock().unwrap() = (0, None);
        for three in words.chunks(3) {
            vox.say(&three.join(" "), 0.1).unwrap();
            std::thread::sleep(Duration::from_millis(900));
        }
        vox.end().unwrap();
        while vox.waiting() > 0.0 && begun.elapsed().as_secs() < 14 {
            std::thread::sleep(Duration::from_millis(20));
        }
        let (count, first) = *made.lock().unwrap();
        println!(
            "first sound {:.0} ms after the 0.6 s wait, {:.1} s of speech",
            first.unwrap().duration_since(begun).as_secs_f64() * 1000.0 - 600.0,
            count as f64 / 24000.0
        );
    }
    println!("DONE");
}
