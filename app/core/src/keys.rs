//! Pausing, from the disc or with a hotkey that works even while a game has focus.
use crate::system::F8;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// Whether the voice is paused, and others hear you as you are.
#[derive(Default)]
pub struct Pause(AtomicBool);

impl Pause {
    pub fn on(&self) -> bool {
        self.0.load(Relaxed)
    }

    pub fn toggle(&self) {
        self.0.fetch_xor(true, Relaxed);
    }

    /// Watches F8 for as long as this is in use.
    pub fn watch(self: &Arc<Self>) {
        let pause: Weak<Self> = Arc::downgrade(self);
        std::thread::spawn(move || {
            let Some(key) = F8::find() else { return };
            let mut was_down = false;
            while let Some(pause) = pause.upgrade() {
                let down = key.down();
                if down && !was_down {
                    pause.toggle();
                }
                was_down = down;
                drop(pause);
                std::thread::sleep(Duration::from_millis(10));
            }
        });
    }
}
