//! The character: a smiling speech bubble, whose mouth opens with the voice. The website and the icon
//! have the same drawing, on a square of 200 units.
use crate::motion::mix;
use crate::theme::{ASLEEP, DARK, SKIN, WHITE, rgb};
use gpui::{
    Bounds, IntoElement, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, Point, Rgba,
    StrokeOptions, Styled, Window, canvas, point, px,
};

/// How it is drawn. Small, it needs heavier lines and bigger eyes to be recognised.
#[derive(Clone, Copy)]
struct Look {
    line: f32,
    /// The right eye, mirrored for the left: distance from the middle, height, and radii.
    eye: [f32; 4],
    glint: f32,
    /// Half the width of the mouth and the height of its top.
    mouth: (f32, f32),
}

const LARGE: Look = Look {
    line: 8.0,
    eye: [28.0, 78.0, 9.0, 11.0],
    glint: 3.0,
    mouth: (24.0, 104.0),
};
const SMALL: Look = Look {
    line: 11.0,
    eye: [32.0, 74.0, 12.0, 14.4],
    glint: 4.6,
    mouth: (26.0, 106.0),
};

/// The character, filling its box. `level` is how loud it is talking and `asleep` how far its eyes have
/// closed, both 0 to 1.
pub fn face(level: f32, asleep: f32) -> impl IntoElement {
    draw(LARGE, 12.0 + 30.0 * level, asleep)
}

/// The character as a small sign.
pub fn logo() -> impl IntoElement {
    draw(SMALL, 26.0, 0.0)
}

fn draw(look: Look, open: f32, asleep: f32) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut gpui::App| {
        let pen = Pen {
            corner: bounds.origin,
            scale: f32::from(bounds.size.width) / 200.0,
        };
        pen.paint(look, open, asleep, window);
    };
    canvas(|_, _, _| (), paint).size_full()
}

struct Pen {
    corner: Point<Pixels>,
    scale: f32,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        // The drawing is a little low in its square.
        self.corner + self.by(x, y - 6.0)
    }

    fn by(&self, x: f32, y: f32) -> Point<Pixels> {
        point(px(x * self.scale), px(y * self.scale))
    }

    /// Fills a shape, or draws round its edge with a line this wide.
    fn shape(
        &self,
        line: Option<f32>,
        colour: Rgba,
        window: &mut Window,
        trace: impl Fn(&mut PathBuilder),
    ) {
        let mut path = match line {
            None => PathBuilder::fill(),
            Some(width) => PathBuilder::fill().with_style(PathStyle::Stroke(StrokeOptions {
                line_width: width * self.scale,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            })),
        };
        trace(&mut path);
        if let Ok(path) = path.build() {
            window.paint_path(path, colour);
        }
    }

    fn oval(&self, x: f32, y: f32, (wide, tall): (f32, f32), colour: Rgba, window: &mut Window) {
        self.shape(None, colour, window, |path| {
            path.move_to(self.at(x - wide, y));
            for side in [wide, -wide] {
                let end = self.at(x + side, y);
                path.arc_to(self.by(wide, tall), px(0.), false, true, end);
            }
            path.close();
        });
    }

    fn paint(&self, look: Look, open: f32, asleep: f32, window: &mut Window) {
        let ink = rgb(DARK);
        let bubble = |path: &mut PathBuilder| {
            let turn = |path: &mut PathBuilder, x: f32, y: f32| {
                path.arc_to(self.by(46.0, 46.0), px(0.), false, true, self.at(x, y));
            };
            path.move_to(self.at(56.0, 16.0));
            path.line_to(self.at(144.0, 16.0));
            turn(path, 190.0, 62.0);
            path.line_to(self.at(190.0, 114.0));
            turn(path, 144.0, 160.0);
            // The tail.
            path.line_to(self.at(98.0, 160.0));
            path.line_to(self.at(56.0, 192.0));
            path.line_to(self.at(61.0, 160.0));
            path.line_to(self.at(56.0, 160.0));
            turn(path, 10.0, 114.0);
            path.line_to(self.at(10.0, 62.0));
            turn(path, 56.0, 16.0);
            path.close();
        };
        self.shape(None, mix(rgb(SKIN), rgb(ASLEEP), asleep), window, bubble);
        self.shape(Some(look.line), ink, window, bubble);

        let [away, height, wide, tall] = look.eye;
        for side in [-away, away] {
            let x = 100.0 + side;
            if asleep > 0.5 {
                self.shape(Some(look.line), ink, window, |path| {
                    path.move_to(self.at(x - 11.0, height));
                    path.curve_to(self.at(x + 11.0, height), self.at(x, height + 9.0));
                });
            } else {
                self.oval(x, height, (wide, tall), ink, window);
                let (x, y) = (x + look.glint, height - look.glint * 1.25);
                self.oval(x, y, (look.glint, look.glint), rgb(WHITE), window);
            }
        }

        let (half, top) = look.mouth;
        let mouth = |path: &mut PathBuilder| {
            path.move_to(self.at(100.0 - half, top));
            path.line_to(self.at(100.0 + half, top));
            let bottom = top + open;
            path.curve_to(self.at(100.0, bottom), self.at(100.0 + half, bottom));
            path.curve_to(self.at(100.0 - half, top), self.at(100.0 - half, bottom));
            path.close();
        };
        self.shape(None, ink, window, mouth);
        self.shape(Some(look.line * 0.8), ink, window, mouth);
    }
}
