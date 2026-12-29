//! A box to type one short line in, or a list with many.
use crate::motion::faint;
use crate::theme::{HOVER, PANEL, SOFT, SUN, TEXT, rgb};
use crate::widgets::Scrollbar;
use gpui::{
    AppContext, Bounds, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render, ScrollHandle, ShapedLine,
    StatefulInteractiveElement, Styled, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    canvas, div, fill, point, px, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

/// Letters that fit in one line, and in a list.
const MOST: usize = 40;
const MOST_IN_LIST: usize = 4000;
/// How high a line is, and how many of a list are seen at once.
const LINE: f32 = 20.0;
const LIST_LINE: f32 = 24.0;
const SEEN: f32 = 12.0;

/// The text and what is selected of it, in bytes. Systems count in UTF-16 instead.
#[derive(Default)]
struct Line {
    /// Whether it can have more than one line after all.
    list: bool,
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
        let plain = |c: char| match c.is_control() && !(self.list && c == '\n') {
            true => ' ',
            false => c,
        };
        let most = if self.list { MOST_IN_LIST } else { MOST };
        let new = new.replace("\r\n", "\n");
        let new: String = (new.chars().map(plain))
            .take(most.saturating_sub(kept))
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

    /// Where the line that this is in starts and ends.
    fn around(&self, at: usize) -> Range<usize> {
        let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let end = self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |i| at + i);
        start..end
    }

    /// Which line this is in, counted from 0.
    fn row(&self, at: usize) -> usize {
        self.text[..at].matches('\n').count()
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
    /// Its lines as last drawn, and where the first letter was.
    drawn: Option<(Vec<ShapedLine>, Point<Pixels>)>,
    /// What a list is scrolled with.
    scroll: Option<(ScrollHandle, Entity<Scrollbar>)>,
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
            scroll: None,
        }
    }

    /// Where every line is something of its own.
    pub fn list(hint: &'static str, text: &str, cx: &mut Context<Self>) -> Self {
        let mut field = Self::new(hint, cx);
        let scroll = ScrollHandle::new();
        let bar = cx.new(|_| Scrollbar::new(scroll.clone()).without_fades());
        field.scroll = Some((scroll, bar));
        field.line.list = true;
        field.line.put(None, text);
        field
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub fn text(&self) -> &str {
        &self.line.text
    }

    /// Fills it in and selects all of it, ready to be typed over.
    pub fn suggest(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.line.marked = None;
        self.select_all();
        self.line.put(None, text);
        self.select_all();
        window.focus(&self.focus, cx);
        self.changed(window, cx);
    }

    fn select_all(&mut self) {
        self.line.go(0, false);
        self.line.go(self.line.text.len(), true);
    }

    fn changed(&self, window: &Window, cx: &mut Context<Self>) {
        self.show_cursor();
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn line_height(&self) -> Pixels {
        px(if self.line.list { LIST_LINE } else { LINE })
    }

    fn show_cursor(&self) {
        let Some((scroll, _)) = &self.scroll else {
            return;
        };
        let top = self.line_height() * self.line.row(self.line.cursor()) as f32;
        let past = self.line_height() * (SEEN - 1.0);
        let offset = scroll.offset();
        scroll.set_offset(point(offset.x, offset.y.min(past - top).max(-top)));
    }

    fn index_at(&self, place: Point<Pixels>) -> usize {
        let Some((lines, start)) = &self.drawn else {
            return 0;
        };
        let row = ((place.y - start.y) / self.line_height()).max(0.0) as usize;
        let mut from = 0;
        for (i, line) in self.line.text.split('\n').enumerate() {
            let last = from + line.len() == self.line.text.len();
            if let Some(drawn) = lines.get(i).filter(|_| i == row || last) {
                let index = drawn.closest_index_for_x(place.x - start.x);
                return from + line.floor_char_boundary(index);
            }
            from += line.len() + 1;
        }
        self.line.text.len()
    }

    /// The place this many lines up or down from the cursor, or the start or end of it all past the first or last.
    fn above_or_below(&self, lines: isize) -> usize {
        let (cursor, end) = (self.line.cursor(), self.line.text.len());
        let row = self.line.row(cursor);
        let (Some((drawn, start)), Some(to)) = (&self.drawn, row.checked_add_signed(lines)) else {
            return 0;
        };
        let (Some(line), true) = (drawn.get(row), to < drawn.len()) else {
            return end;
        };
        let x = line.x_for_index(cursor - self.line.around(cursor).start);
        self.index_at(*start + point(x, self.line_height() * (to as f32 + 0.5)))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        let (up, down) = (self.above_or_below(-1), self.above_or_below(1));
        let line = &mut self.line;
        let (cursor, all) = (line.cursor(), line.text.len());
        let Range { start, end } = line.around(cursor);
        // With Alt as well, it is how some keyboards type a letter.
        let main = held.secondary(cx) && !held.alt;
        let selection = !line.selected.is_empty() && !held.shift;
        match event.keystroke.key.as_str() {
            "enter" if line.list => drop(line.put(None, "\n")),
            "enter" => cx.emit(Typed::Enter),
            "escape" => cx.emit(Typed::Escape),
            "backspace" if main => line.erase(start),
            "backspace" => line.erase(line.before(cursor)),
            "delete" => line.erase(line.after(cursor)),
            "home" | "up" if main => line.go(0, held.shift),
            "end" | "down" if main => line.go(all, held.shift),
            "up" => line.go(up, held.shift),
            "down" => line.go(down, held.shift),
            "home" => line.go(start, held.shift),
            "end" => line.go(end, held.shift),
            "left" if main => line.go(start, held.shift),
            "right" if main => line.go(end, held.shift),
            "left" if selection => line.go(line.selected.start, false),
            "right" if selection => line.go(line.selected.end, false),
            "left" => line.go(line.before(cursor), held.shift),
            "right" => line.go(line.after(cursor), held.shift),
            "a" if main => {
                line.go(0, false);
                line.go(all, true);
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
            true => (self.hint, rgb(SOFT)),
            false => (self.line.text.as_str(), rgb(TEXT)),
        };
        let marked = self.line.marked.clone().unwrap_or(0..0);
        let underline = UnderlineStyle {
            thickness: px(1.),
            ..Default::default()
        };
        let letters = style.font_size.to_pixels(window.rem_size());
        let mut from = 0;
        let mut starts = vec![];
        let shape = |line: &str| {
            let within = |at: usize| at.clamp(from, from + line.len()) - from;
            let (marked, all) = (within(marked.start)..within(marked.end), line.len());
            let runs: Vec<_> = [
                (marked.start, None),
                (marked.len(), Some(underline)),
                (all - marked.end, None),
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
            starts.push(from);
            from += all + 1;
            let system = window.text_system();
            system.shape_line(line.to_string().into(), letters, &runs, None)
        };
        let lines: Vec<ShapedLine> = text.split('\n').map(shape).collect();

        let (cursor, height) = (self.line.cursor(), self.line_height());
        let row = self.line.row(cursor);
        let cursor = lines[row].x_for_index(cursor - starts[row]);
        let hidden = (cursor + px(2.) - bounds.size.width).max(px(0.));
        let start = point(bounds.left() - hidden, bounds.top());
        let block = |row: usize, from: Pixels, width: Pixels| {
            let top = start.y + height * row as f32;
            Bounds::new(point(start.x + from, top), size(width, height))
        };
        let focused = self.focus.is_focused(window);
        let selected = &self.line.selected;
        for (i, line) in lines.iter().enumerate() {
            let place = block(i, px(0.), px(0.)).origin;
            let part = selected.start.max(starts[i])..selected.end.min(starts[i] + line.len());
            // A chosen line without letters is shown too, as is the end of a line.
            let goes_on = selected.contains(&(starts[i] + line.len()));
            if focused && !selected.is_empty() && (goes_on || part.start < part.end) {
                let x = |at: usize| line.x_for_index(at.saturating_sub(starts[i]));
                let end = x(part.end) + if goes_on { px(5.) } else { px(0.) };
                let behind = block(i, x(part.start), end - x(part.start));
                window.paint_quad(fill(behind, faint(rgb(SUN), 0.45)));
            }
            let _ = line.paint(place, height, TextAlign::Left, None, window, cx);
        }
        if focused && selected.is_empty() {
            window.paint_quad(fill(block(row, cursor, px(2.)), rgb(TEXT)));
        }
        self.drawn = Some((lines, start));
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
        let outside = div()
            .track_focus(&self.focus)
            .w_full()
            .px(px(18.))
            .rounded(px(21.))
            .border_2()
            .border_color(edge)
            .bg(rgb(PANEL))
            .cursor_text();
        let height = self.line_height();
        let outside = match &self.scroll {
            None => outside.h(px(42.)).flex().items_center().child(
                div()
                    .flex_1()
                    .h(height)
                    .overflow_hidden()
                    .child(line.size_full()),
            ),
            Some((scroll, bar)) => {
                let rows = self.line.row(self.line.text.len()) + 1;
                let lines = div()
                    .id("lines")
                    .track_scroll(scroll)
                    .size_full()
                    .overflow_y_scroll()
                    .child(line.w_full().h(height * rows as f32));
                let shown = div().h(height * SEEN).child(lines).child(bar.clone());
                outside.relative().py(px(9.)).child(shown)
            }
        };
        outside
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|field, event: &MouseDownEvent, _, cx| {
                    let at = field.index_at(event.position);
                    field.selecting = event.click_count == 1;
                    match field.selecting {
                        true => field.line.go(at, event.modifiers.shift),
                        false => {
                            let line = field.line.around(at);
                            field.line.go(line.start, false);
                            field.line.go(line.end, true);
                        }
                    }
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|field, event: &MouseMoveEvent, _, cx| {
                field.selecting &= event.dragging();
                if field.selecting {
                    field.line.go(field.index_at(event.position), true);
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
        let (lines, start) = self.drawn.as_ref()?;
        let range = self.line.in_bytes(&range);
        let (row, whole) = (self.line.row(range.start), self.line.around(range.start));
        let line = lines.get(row)?;
        let x = |at: usize| start.x + line.x_for_index(at.min(whole.end) - whole.start);
        let top = bounds.top() + self.line_height() * row as f32;
        Some(Bounds::from_corners(
            point(x(range.start), top),
            point(x(range.end), top + self.line_height()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        place: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.index_at(place);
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
    fn a_list_keeps_its_lines() {
        let mut line = Line {
            list: true,
            ..Default::default()
        };
        line.put(None, "one\r\ntwo\tthree\n\nZoë");
        assert_eq!(line.text, "one\ntwo three\n\nZoë");
        let rows = [0, 3, 4, 14, 15].map(|at| (line.row(at), line.around(at)));
        let wanted = [(0, 0..3), (0, 0..3), (1, 4..13), (2, 14..14), (3, 15..19)];
        assert_eq!(rows, wanted);
        line.go(13, false);
        line.put(None, "\n");
        assert_eq!((line.cursor(), line.row(line.cursor())), (14, 2));
        line.put(None, &"é\n".repeat(MOST_IN_LIST));
        assert_eq!(line.text.chars().count(), MOST_IN_LIST);
    }

    #[test]
    fn places_are_counted_as_the_system_does() {
        let line = line("A🙂é");
        assert_eq!(line.in_utf16(&(1..5)), 1..3);
        assert_eq!(line.in_bytes(&(1..3)), 1..5);
        assert_eq!(line.in_bytes(&(3..99)), 5..7);
    }
}
