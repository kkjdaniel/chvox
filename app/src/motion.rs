use gpui::{App, Rgba, Window};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default)]
pub struct Spring {
    pub now: f32,
    to: f32,
    pub speed: f32,
}

const STIFFNESS: f32 = 420.0;
const DAMPING: f32 = 38.0;

impl Spring {
    pub fn at(value: f32) -> Self {
        Self {
            now: value,
            to: value,
            speed: 0.0,
        }
    }

    pub fn aim(&mut self, to: f32) {
        self.to = to;
    }

    pub fn step(&mut self, seconds: f32) -> bool {
        let steps = (seconds / 0.004).ceil().max(1.0);
        for _ in 0..steps as usize {
            let push = STIFFNESS * (self.to - self.now) - DAMPING * self.speed;
            self.speed += push * seconds / steps;
            self.now += self.speed * seconds / steps;
        }
        if (self.to - self.now).abs() < 0.002 && self.speed.abs() < 0.02 {
            *self = Self::at(self.to);
        }
        self.now != self.to
    }

    pub fn jump(&mut self) {
        *self = Self::at(self.to);
    }

    pub fn share(&self) -> f32 {
        self.now.clamp(0.0, 1.0)
    }
}

pub struct Clock(Instant);

impl Default for Clock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock {
    pub fn run(&mut self, springs: &mut [&mut Spring], window: &Window, cx: &App) {
        let seconds = self.0.elapsed().as_secs_f32().min(0.05);
        self.0 = Instant::now();
        let mut moving = false;
        for spring in springs {
            if cx.reduce_motion() {
                spring.jump();
            }
            moving |= spring.step(seconds);
        }
        if moving {
            window.request_animation_frame();
        }
    }
}

/// Looks up whether animations are turned off in Windows, which GPUI does not do by itself.
#[cfg(windows)]
pub fn follow_windows(cx: &mut App) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut animated: i32 = 1;
    // SAFETY: this setting is written as one BOOL, to a variable that outlives the call.
    unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animated).cast(), 0);
    }
    cx.set_reduce_motion(animated == 0);
}
#[cfg(not(windows))]
pub fn follow_windows(_: &mut App) {}

pub fn mix(from: Rgba, to: Rgba, share: f32) -> Rgba {
    let part = |a: f32, b: f32| a + (b - a) * share.clamp(0.0, 1.0);
    Rgba {
        r: part(from.r, to.r),
        g: part(from.g, to.g),
        b: part(from.b, to.b),
        a: part(from.a, to.a),
    }
}

pub fn faint(colour: Rgba, opacity: f32) -> Rgba {
    Rgba {
        a: colour.a * opacity.clamp(0.0, 1.0),
        ..colour
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn springs_arrive_and_stop() {
        for frame in [1.0 / 144.0, 1.0 / 30.0, 0.05] {
            let mut spring = Spring::at(0.0);
            spring.aim(1.0);
            let (mut seconds, mut highest) = (0.0, 0f32);
            while spring.step(frame) {
                seconds += frame;
                highest = highest.max(spring.now);
                assert!(seconds < 1.0, "still moving after a second");
            }
            assert_eq!(spring.now, 1.0);
            assert!(highest < 1.1, "overshot to {highest}");
        }
    }
}
