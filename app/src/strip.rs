//! The moving strip of sound: the microphone flows in from the left, and what others hear flows out
//! to the right.
use crate::motion::{faint, mix};
use gpui::{Bounds, IntoElement, Pixels, Rgba, Styled, Window, canvas, fill, point, px, size};

/// Width of a bar and the distance from one to the next.
const BAR: f32 = 5.0;
const STEP: f32 = 8.0;
/// How far from the middle the bars end, to make room for the character.
const ROOM: f32 = 58.0;

pub struct Colours {
    pub mic: Rgba,
    pub voice: Rgba,
}

pub enum Picture {
    /// Levels of (microphone, voice), newest first, and how far along the next column is.
    Sound { columns: Vec<(f32, f32)>, part: f32 },
    /// A download, 0 to 1.
    Progress(f32),
    /// Something is loading: seconds since it began, and how much is done, 0 to 1.
    Ripple(f32, f32),
}

pub fn strip(picture: Picture, colours: Colours) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, _, window: &mut Window, _: &mut gpui::App| {
        let area = Area {
            left: f32::from(bounds.left()),
            middle: f32::from(bounds.top() + bounds.size.height / 2.0),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height) * 0.68,
        };
        match &picture {
            Picture::Sound { columns, part } => area.sound(columns, *part, &colours, window),
            Picture::Progress(share) => area.progress(*share, &colours, window),
            Picture::Ripple(seconds, share) => area.ripple(*seconds, *share, &colours, window),
        }
    };
    canvas(|_, _, _| (), paint).size_full()
}

/// How tall a sound looks: evenly spaced in loudness as people hear it, from -46 dB up.
pub fn height(level: f32) -> f32 {
    ((20.0 * level.max(1e-6).log10() + 46.0) / 46.0)
        .clamp(0.0, 1.0)
        .powf(1.3)
}

struct Area {
    left: f32,
    middle: f32,
    width: f32,
    height: f32,
}

impl Area {
    fn bar(&self, x: f32, share: f32, colour: Rgba, window: &mut Window) {
        let tall = (share * self.height).max(BAR);
        let corner = point(px(self.left + x), px(self.middle - tall / 2.0));
        let bounds = Bounds::new(corner, size(px(BAR), px(tall)));
        window.paint_quad(fill(bounds, colour).corner_radii(px(BAR / 2.0)));
    }

    fn sound(&self, columns: &[(f32, f32)], part: f32, colours: &Colours, window: &mut Window) {
        let centre = self.width / 2.0;
        let count = (centre / STEP) as usize + 1;
        for i in 0..count {
            let (mic, voice) = columns.get(i).copied().unwrap_or_default();
            let x = (i as f32 + part - 1.0) * STEP;
            // Bars shrink and fade into the character on one side, and grow out of it on the other.
            let near = |x: f32| ((((x - centre).abs() - ROOM - 4.0) / 50.0).clamp(0.0, 1.0)).sqrt();
            let share = near(x);
            if x < centre - ROOM {
                self.bar(
                    x,
                    height(mic) * (0.35 + 0.65 * share),
                    faint(colours.mic, share),
                    window,
                );
            }
            let x = centre + x;
            let share = near(x);
            if x > centre + ROOM && x < self.width {
                let tall = height(voice) * (0.35 + 0.65 * share);
                self.bar(x, tall, faint(colours.voice, share), window);
            }
        }
    }

    /// Every bar of the strip, shaped like speech, with the first part of them lit.
    fn progress(&self, share: f32, colours: &Colours, window: &mut Window) {
        let count = (self.width / STEP) as usize + 1;
        for i in 0..count {
            let x = i as f32;
            let shape = (x * 0.5).sin() * (x * 0.133 + 1.0).sin() * (x * 0.034 + 0.6).sin();
            let lit = (share * count as f32 - x).clamp(0.0, 1.0);
            let colour = mix(faint(colours.voice, 0.25), colours.voice, lit);
            self.bar(x * STEP + 1.0, 0.1 + 0.8 * shape.abs(), colour, window);
        }
    }

    /// Waves that keep moving, so a long step does not look stuck, with the first part of them lit.
    fn ripple(&self, seconds: f32, share: f32, colours: &Colours, window: &mut Window) {
        let count = (self.width / STEP) as usize + 1;
        for i in 0..count {
            let away = (i as f32 / count as f32 - 0.5).abs() * 2.0;
            let wave = (away * 9.0 - seconds * 4.5).sin().max(0.0).powi(3) * (1.0 - away);
            let lit = (share * count as f32 - i as f32).clamp(0.0, 1.0);
            let colour = mix(faint(colours.voice, 0.25), colours.voice, lit);
            self.bar(i as f32 * STEP + 1.0, wave, colour, window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::height;

    #[test]
    fn heights_cover_quiet_to_loud() {
        assert_eq!(height(0.0), 0.0);
        assert_eq!(height(1.0), 1.0);
        assert!(height(0.05) > 0.2 && height(0.05) < 0.6);
    }
}
