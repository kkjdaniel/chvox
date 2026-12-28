use crate::motion::{faint, mix};
use gpui::{Bounds, IntoElement, Pixels, Rgba, Styled, Window, canvas, fill, point, px, size};

const BAR: f32 = 5.0;
const STEP: f32 = 8.0;
const ROOM: f32 = 58.0;

pub struct Colours {
    pub mic: Rgba,
    pub voice: Rgba,
}

pub enum Picture {
    Sound {
        columns: Vec<(f32, f32)>,
        ahead: f32,
    },
    Progress(f32),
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
            Picture::Sound { columns, ahead } => area.sound(columns, *ahead, &colours, window),
            Picture::Progress(share) => area.progress(*share, &colours, window),
            Picture::Ripple(seconds, share) => area.ripple(*seconds, *share, &colours, window),
        }
    };
    canvas(|_, _, _| (), paint).size_full()
}

pub fn height(level: f32) -> f32 {
    ((20.0 * level.max(1e-6).log10() + 46.0) / 46.0)
        .clamp(0.0, 1.0)
        .powf(1.3)
}

/// How tall the sound is this many columns after the newest one, which is mostly between two of them.
pub fn passing(columns: &[(f32, f32)], place: f32, side: fn(&(f32, f32)) -> f32) -> f32 {
    let place = place.max(0.0);
    let tall = |i: usize| columns.get(i).map_or(0.0, |column| height(side(column)));
    let before = place as usize;
    tall(before) + (tall(before + 1) - tall(before)) * place.fract()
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

    /// The bars stay where they are and only the sound moves through them, so that silence is still.
    fn sound(&self, columns: &[(f32, f32)], ahead: f32, colours: &Colours, window: &mut Window) {
        let centre = self.width / 2.0;
        let count = ((centre - ROOM) / STEP) as usize + 1;
        for i in 0..count {
            let away = ROOM + 4.0 + i as f32 * STEP;
            let share = (i as f32 * STEP / 50.0).clamp(0.0, 1.0).sqrt();
            let size = 0.35 + 0.65 * share;
            let x = centre - away - BAR;
            let mic = passing(columns, x / STEP + ahead, |column| column.0);
            self.bar(x, mic * size, faint(colours.mic, share), window);
            let voice = passing(columns, away / STEP + ahead, |column| column.1);
            let x = centre + away;
            self.bar(x, voice * size, faint(colours.voice, share), window);
        }
    }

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
    use super::{height, passing};

    #[test]
    fn heights_cover_quiet_to_loud() {
        assert_eq!(height(0.0), 0.0);
        assert_eq!(height(1.0), 1.0);
        assert!(height(0.05) > 0.2 && height(0.05) < 0.6);
    }

    #[test]
    fn sound_moves_on_without_a_jump() {
        let mic = |columns: &[(f32, f32)], place| passing(columns, place, |column| column.0);
        let (before, after) = (
            [(1.0, 0.0), (0.0, 0.0)],
            [(0.1, 0.0), (1.0, 0.0), (0.0, 0.0)],
        );
        assert_eq!(mic(&before, 0.0), 1.0);
        assert_eq!(mic(&before, 0.5), 0.5);
        for bar in 0..3 {
            let bar = bar as f32;
            assert_eq!(mic(&before, bar), mic(&after, bar + 1.0), "{bar}");
        }
        assert_eq!(mic(&[], 7.3), 0.0);
    }
}
