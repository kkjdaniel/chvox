//! A box to type one short line in.
use crate::motion::faint;
use crate::theme::{HOVER, PANEL, SOFT, SUN, TEXT, rgb};
use gpui::{
    Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, Pixels, Point, Render, ShapedLine, Styled, TextAlign, TextRun,
    UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, px, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Letters that fit in.
const MOST: usize = 40;

/// The text and what is selected of it, in bytes. Systems count in UTF-16 instead.
#[derive(Default)]
struct Line {
    text: String,
    selected: Range<usize>,
    backwards: bool,
    /// Not final yet, as with an accent that waits for its letter.
    marked: Option<Range<usize>>,
}

impl Line {
    fn cursor(&self) -> usize {
        match self.backwards {
            true => self.selected.start,
            false => self.selected.end,
        }
    }

    fn go(&mut self, to: usize, select: bool) {
        let from = match (select, self.backwards) {
            (false, _) => to,
            (true, true) => self.selected.end,
            (true, false) => self.selected.start,
        };
        self.backwards = to < from;
        self.selected = from.min(to)..from.max(to);
    }

    fn before(&self, at: usize) -> usize {
        let last = self.text[..at].grapheme_indices(true).next_back();
        last.map_or(0, |(start, _)| start)
    }

    fn after(&self, at: usize) -> usize {
        let next = self.text[at..].graphemes(true).next();
        at + next.map_or(0, str::len)
    }

    /// Puts text in place of a part, or else of what is marked or selected. Returns where it is now.
    fn put(&mut self, part: Option<Range<usize>>, new: &str) -> Range<usize> {
        let part = part.or(self.marked.take()).unwrap_or(self.selected.clone());
        let kept = self.text.chars().count() - self.text[part.clone()].chars().count();
        let plain = |c: char| if c.is_control() { ' ' } else { c };
        let new: String = (new.chars().map(plain))
            .take(MOST.saturating_sub(kept))
            .collect();
        self.text.replace_range(part.clone(), &new);
        let end = part.start + new.len();
        self.marked = None;
        self.go(end, false);
        part.start..end
    }

    fn erase(&mut self, to: usize) {
        if self.selected.is_empty() {
            self.go(to, true);
        }
        self.put(None, "");
    }

    fn in_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let count = |to: usize| self.text[..to].encode_utf16().count();
        count(range.start)..count(range.end)
    }

    fn in_bytes(&self, range: &Range<usize>) -> Range<usize> {
        let place = |wanted: usize| {
            let mut count = 0;
            let mut letters = self.text.char_indices();
            let found = letters.find(|(_, c)| {
                let there = count >= wanted;
                count += c.len_utf16();
                there
            });
            found.map_or(self.text.len(), |(at, _)| at)
        };
        let (start, end) = (place(range.start), place(range.end));
        start..end.max(start)
    }
}

pub struct Field {
    line: Line,
    hint: &'static str,
    focus: FocusHandle,
    selecting: bool,
    /// As last drawn, and where its first letter was.
    drawn: Option<(ShapedLine, Point<Pixels>)>,
}

pub enum Typed {
    Enter,
    Escape,
}

impl EventEmitter<Typed> for Field {}

impl Field {
    pub fn new(hint: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            line: Line::default(),
            hint,
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            selecting: false,
            drawn: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.line.text
    }

    /// Fills it in and selects all of it, ready to be typed over.
    pub fn suggest(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.line = Line::default();
        self.line.put(None, text);
        self.line.go(0, false);
        self.line.go(self.line.text.len(), true);
        window.focus(&self.focus, cx);
        self.changed(window, cx);
    }

    fn changed(&self, window: &Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn index_at(&self, x: Pixels) -> usize {
        match &self.drawn {
            Some((line, start)) if !self.line.text.is_empty() => {
                let index = line.closest_index_for_x(x - start.x);
                self.line.text.floor_char_boundary(index)
            }
            _ => 0,
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (held, line) = (event.keystroke.modifiers, &mut self.line);
        let (cursor, end) = (line.cursor(), line.text.len());
        // With Alt as well, it is how some keyboards type a letter.
        let main = held.secondary(cx) && !held.alt;
        let selection = !line.selected.is_empty() && !held.shift;
        match event.keystroke.key.as_str() {
            "enter" => cx.emit(Typed::Enter),
            "escape" => cx.emit(Typed::Escape),
            "backspace" if main => line.erase(0),
            "backspace" => line.erase(line.before(cursor)),
            "delete" => line.erase(line.after(cursor)),
            "home" | "up" => line.go(0, held.shift),
            "end" | "down" => line.go(end, held.shift),
            "left" if main => line.go(0, held.shift),
            "right" if main => line.go(end, held.shift),
            "left" if selection => line.go(line.selected.start, false),
            "right" if selection => line.go(line.selected.end, false),
            "left" => line.go(line.before(cursor), held.shift),
            "right" => line.go(line.after(cursor), held.shift),
            "a" if main => {
                line.go(0, false);
                line.go(end, true);
            }
            "c" | "x" if main => {
                if !line.selected.is_empty() {
                    let text = line.text[line.selected.clone()].to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if event.keystroke.key == "x" {
                        line.put(None, "");
                    }
                }
            }
            "v" if main => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    line.put(None, text.trim());
                }
            }
            // Letters come through the system, see below.
            _ => return,
        }
        cx.stop_propagation();
        self.changed(window, cx);
    }

    fn draw(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let input = ElementInputHandler::new(bounds, cx.entity());
        window.handle_input(&self.focus, input, cx);
        let style = window.text_style();
        let (text, colour) = match self.line.text.is_empty() {
            true => (self.hint.to_string(), rgb(SOFT)),
            false => (self.line.text.clone(), rgb(TEXT)),
        };
        let marked = self.line.marked.clone().unwrap_or(0..0);
        let underline = UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        };
        let runs: Vec<_> = [
            (marked.start, None),
            (marked.len(), Some(underline)),
            (text.len() - marked.end, None),
        ]
        .into_iter()
        .filter(|(len, _)| *len > 0)
        .map(|(len, underline)| TextRun {
            len,
            font: style.font(),
            color: colour.into(),
            background_color: None,
            underline,
            strikethrough: None,
        })
        .collect();
        let letters = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(text.into(), letters, &runs, None);

        let x = |at: usize| line.x_for_index(at);
        let cursor = x(self.line.cursor());
        let hidden = (cursor + px(2.) - bounds.size.width).max(px(0.));
        let start = point(bounds.left() - hidden, bounds.top());
        let height = bounds.size.height;
        let block = |from: Pixels, width: Pixels| {
            Bounds::new(point(start.x + from, start.y), size(width, height))
        };
        let focused = self.focus.is_focused(window);
        let selected = &self.line.selected;
        if focused && !selected.is_empty() {
            let from = x(selected.start);
            let behind = block(from, x(selected.end) - from);
            window.paint_quad(fill(behind, faint(rgb(SUN), 0.45)));
        }
        let _ = line.paint(start, height, TextAlign::Left, None, window, cx);
        if focused && selected.is_empty() {
            window.paint_quad(fill(block(cursor, px(2.)), rgb(TEXT)));
        }
        self.drawn = Some((line, start));
    }
}

impl Render for Field {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = cx.entity();
        let line = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                field.update(cx, |field, cx| field.draw(bounds, window, cx))
            },
        );
        let focused = self.focus.is_focused(window);
        let edge = if focused { rgb(TEXT) } else { rgb(HOVER) };
        div()
            .track_focus(&self.focus)
            .w_full()
            .h(px(42.))
            .px(px(18.))
            .flex()
            .items_center()
            .rounded(px(21.))
            .border_2()
            .border_color(edge)
            .bg(rgb(PANEL))
            .cursor_text()
            .child(
                div()
                    .flex_1()
                    .h(px(20.))
                    .overflow_hidden()
                    .child(line.size_full()),
            )
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|field, event: &MouseDownEvent, _, cx| {
                    let at = field.index_at(event.position.x);
                    field.selecting = event.click_count == 1;
                    match field.selecting {
                        true => field.line.go(at, event.modifiers.shift),
                        false => {
                            field.line.go(0, false);
                            field.line.go(field.line.text.len(), true);
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|field, event: &MouseMoveEvent, _, cx| {
                field.selecting &= event.dragging();
                if field.selecting {
                    field.line.go(field.index_at(event.position.x), true);
                    cx.notify();
                }
            }))
    }
}

/// How the system types, which is also how accents, other scripts and emoji get in.
impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.line.in_bytes(&range);
        *adjusted = Some(self.line.in_utf16(&range));
        Some(self.line.text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.line.in_utf16(&self.line.selected),
            reversed: self.line.backwards,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.line.marked.as_ref()?;
        Some(self.line.in_utf16(marked))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.line.marked = None;
        self.changed(window, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.line.in_bytes(&range));
        self.line.put(range, text);
        self.changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.line.in_bytes(&range));
        let new = self.line.put(range, text);
        if let Some(selected) = selected {
            let start = self.line.in_utf16(&new).start;
            let selected = start + selected.start..start + selected.end;
            let selected = self.line.in_bytes(&selected);
            self.line.go(selected.start.min(new.end), false);
            self.line.go(selected.end.min(new.end), true);
        }
        self.line.marked = (!new.is_empty()).then_some(new);
        self.changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (line, start) = self.drawn.as_ref()?;
        let range = self.line.in_bytes(&range);
        let x = |at: usize| start.x + line.x_for_index(at);
        Some(Bounds::from_corners(
            point(x(range.start), bounds.top()),
            point(x(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        place: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.index_at(place.x);
        Some(self.line.in_utf16(&(at..at)).start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> Line {
        let mut line = Line::default();
        line.put(None, text);
        line
    }

    #[test]
    fn whole_letters_are_erased() {
        let mut line = line("Zoe\u{308} 👩‍🚀");
        line.erase(line.before(line.cursor()));
        assert_eq!(line.text, "Zoe\u{308} ");
        line.erase(line.before(line.cursor()));
        line.erase(line.before(line.cursor()));
        assert_eq!(line.text, "Zo");
        line.go(0, false);
        line.erase(line.after(0));
        assert_eq!(line.text, "o");
    }

    #[test]
    fn typing_replaces_what_is_selected() {
        let mut line = line("Recording 12");
        line.go(9, true);
        assert_eq!((line.cursor(), line.selected.clone()), (9, 9..12));
        line.put(None, "!");
        assert_eq!((line.text.as_str(), line.cursor()), ("Recording!", 10));
        line.go(0, true);
        line.put(None, "Joe");
        assert_eq!(line.text, "Joe");
    }

    #[test]
    fn only_so_much_fits_and_all_on_one_line() {
        let mut line = line(&"é".repeat(MOST + 5));
        assert_eq!(line.text.chars().count(), MOST);
        line.put(None, "more");
        assert_eq!(line.text.chars().count(), MOST);
        line.go(0, true);
        line.put(None, "one\ntwo");
        assert_eq!(line.text, "one two");
    }

    #[test]
    fn places_are_counted_as_the_system_does() {
        let line = line("A🙂é");
        assert_eq!(line.in_utf16(&(1..5)), 1..3);
        assert_eq!(line.in_bytes(&(1..3)), 1..5);
        assert_eq!(line.in_bytes(&(3..99)), 5..7);
    }
}
