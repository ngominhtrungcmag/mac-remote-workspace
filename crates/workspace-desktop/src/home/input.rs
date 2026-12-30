use std::ops::Range;

use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, KeyDownEvent, MouseButton, Pixels, Point, ShapedLine, SharedString, TextRun,
    UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, prelude::*, px, rgb, size,
};

use super::super::{components, theme};

pub(crate) struct Input {
    pub value: String,
    pub focus: FocusHandle,
    placeholder: &'static str,
    placeholder_vi: Option<&'static str>,
    limit: usize,
    secret: bool,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    layout: Option<(ShapedLine, Point<Pixels>)>,
}

impl Input {
    pub(crate) fn prefill(&mut self, value: String) {
        self.value = value;
        self.layout = None;
        self.select(self.value.len(), false);
    }

    pub fn new(
        placeholder: &'static str,
        value: String,
        limit: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            anchor: value.len(),
            caret: value.len(),
            value,
            focus: cx.focus_handle().tab_stop(true),
            placeholder,
            placeholder_vi: None,
            limit,
            secret: false,
            marked: None,
            layout: None,
        }
    }

    pub fn with_placeholder_vi(mut self, placeholder_vi: &'static str) -> Self {
        self.placeholder_vi = Some(placeholder_vi);
        self
    }

    pub fn has_marked_text(&self) -> bool {
        self.marked.is_some()
    }

    fn display_placeholder(&self) -> &'static str {
        if theme::is_vi() {
            self.placeholder_vi.unwrap_or(self.placeholder)
        } else {
            self.placeholder
        }
    }

    pub fn new_secret(
        placeholder: &'static str,
        value: String,
        limit: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = Self::new(placeholder, value, limit, cx);
        input.secret = true;
        input
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> bool {
        if self.value.len() - range.len() + text.len() > self.limit
            || text.chars().any(char::is_control)
        {
            return false;
        }
        let offset = range.start + text.len();
        self.value.replace_range(range, text);
        self.layout = None;
        self.anchor = offset;
        self.caret = offset;
        self.marked = None;
        true
    }

    fn select(&mut self, index: usize, extend: bool) {
        if !extend {
            self.anchor = index;
        }
        self.caret = index;
        self.marked = None;
    }

    fn display_offset(&self, value_byte_offset: usize) -> usize {
        display_offset(&self.value, self.secret, value_byte_offset)
    }

    fn value_offset_from_display(&self, display_byte_offset: usize) -> usize {
        value_offset_from_display(&self.value, self.secret, display_byte_offset)
    }

    fn index(&self, point: Point<Pixels>) -> usize {
        if self.value.is_empty() {
            return 0;
        }
        self.layout
            .as_ref()
            .map_or(self.value.len(), |(line, origin)| {
                self.value_offset_from_display(line.closest_index_for_x(point.x - origin.x))
            })
    }

    fn utf16(&self, offset: usize) -> usize {
        self.value[..offset].encode_utf16().count()
    }

    fn byte_range(&self, range: Range<usize>) -> Option<Range<usize>> {
        let start = byte_offset(&self.value, range.start)?;
        let end = byte_offset(&self.value, range.end)?;
        (start <= end).then_some(start..end)
    }

    fn replacement_range(&self, utf16: Option<Range<usize>>) -> Option<Range<usize>> {
        match utf16 {
            Some(range) => self.byte_range(range),
            None => Some(self.marked.clone().unwrap_or_else(|| self.selection())),
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        let primary = if cfg!(target_os = "macos") {
            mods.platform
        } else {
            mods.control
        };
        let key = event.keystroke.key.as_str();
        if self.marked.is_some() {
            return;
        }
        let selection = self.selection();
        let previous = self.value[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(offset, _)| offset);
        let next = self.caret
            + self.value[self.caret..]
                .chars()
                .next()
                .map_or(0, char::len_utf8);
        match key {
            "a" if primary => {
                self.anchor = 0;
                self.caret = self.value.len();
            }
            "c" | "x" if primary && !self.secret => {
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.value[selection.clone()].to_owned(),
                    ));
                    if key == "x" {
                        self.replace(selection, "");
                    }
                }
            }
            "v" if primary && !self.secret => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.replace(selection, &text);
                }
            }
            "left" | "right" if !mods.alt && !mods.control && !mods.platform => {
                let position = match (key, mods.shift || selection.is_empty()) {
                    ("left", true) => previous,
                    ("left", false) => selection.start,
                    (_, true) => next,
                    (_, false) => selection.end,
                };
                self.select(position, mods.shift);
            }
            "home" => self.select(0, mods.shift),
            "end" => self.select(self.value.len(), mods.shift),
            "backspace" | "delete" => {
                let range = if !selection.is_empty() {
                    selection
                } else if key == "backspace" {
                    previous..self.caret
                } else {
                    self.caret..next
                };
                self.replace(range, "");
            }
            _ => return,
        }
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }
}

fn display_offset(value: &str, secret: bool, value_byte_offset: usize) -> usize {
    let clamped = value_byte_offset.min(value.len());
    if !secret {
        return clamped;
    }
    value[..clamped].chars().count() * '•'.len_utf8()
}

fn value_offset_from_display(value: &str, secret: bool, display_byte_offset: usize) -> usize {
    if !secret {
        let mut clamped = display_byte_offset.min(value.len());
        while clamped > 0 && !value.is_char_boundary(clamped) {
            clamped -= 1;
        }
        return clamped;
    }
    let char_index = display_byte_offset / '•'.len_utf8();
    value
        .char_indices()
        .nth(char_index)
        .map_or(value.len(), |(idx, _)| idx)
}

fn byte_offset(value: &str, target: usize) -> Option<usize> {
    let mut utf16 = 0;
    for (position, character) in value.char_indices() {
        if utf16 == target {
            return Some(position);
        }
        utf16 += character.len_utf16();
    }
    (utf16 == target).then_some(value.len())
}

impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.value.get(self.byte_range(range.clone())?)?.into();
        *actual = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let range = self.selection();
        Some(UTF16Selection {
            range: self.utf16(range.start)..self.utf16(range.end),
            reversed: self.caret < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|range| self.utf16(range.start)..self.utf16(range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus.is_focused(window)
            && let Some(range) = self.replacement_range(range)
            && self.replace(range, text)
        {
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus.is_focused(window) {
            return;
        }
        let Some(range) = self.replacement_range(range) else {
            return;
        };
        let start = range.start;
        if self.replace(range, text) {
            self.marked = (!text.is_empty()).then_some(start..start + text.len());
            if let Some(selection) = selection
                && let (Some(anchor), Some(caret)) = (
                    byte_offset(text, selection.start),
                    byte_offset(text, selection.end),
                )
            {
                self.anchor = start + anchor;
                self.caret = start + caret;
            }
            cx.notify();
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        mut bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.byte_range(range)?;
        let (line, origin) = self.layout.as_ref()?;
        let x = line.x_for_index(self.display_offset(range.start));
        bounds.origin.x = origin.x + x;
        bounds.size.width = line.x_for_index(self.display_offset(range.end)) - x;
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.utf16(self.index(point)))
    }
}

impl Render for Input {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = cx.entity();
        let focus = self.focus.clone();
        let focus_border = theme::accent();
        let ring = components::focus_ring();
        div()
            .id(self.placeholder)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .w_full()
            .min_w_0()
            .min_h_8()
            .px_2()
            .py_1()
            .border_1()
            .border_color(rgb(theme::border()))
            .rounded_md()
            .bg(rgb(theme::bg()))
            .focus(move |style| style.border_color(rgb(focus_border)).shadow(ring.clone()))
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    this.select(this.index(event.position), event.modifiers.shift);
                    cx.notify();
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, input.clone()),
                            cx,
                        );
                        paint(&input, &focus, bounds, window, cx);
                    },
                )
                .w_full()
                .h(px(22.)),
            )
    }
}

fn paint(
    input: &Entity<Input>,
    focus: &FocusHandle,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    let field = input.read(cx);
    let placeholder = field.value.is_empty();
    let value: SharedString = if placeholder {
        field.display_placeholder().into()
    } else if field.secret {
        "•".repeat(field.value.chars().count()).into()
    } else {
        field.value.clone().into()
    };
    let style = window.text_style();
    let run = |len, marked: bool| TextRun {
        len,
        font: style.font(),
        color: rgb(if placeholder {
            theme::muted()
        } else {
            theme::text()
        })
        .into(),
        background_color: None,
        underline: marked.then_some(UnderlineStyle {
            color: None,
            thickness: px(1.),
            wavy: false,
        }),
        strikethrough: None,
    };
    let runs: Vec<_> = if let Some(marked) = field.marked.as_ref() {
        let marked_start = field.display_offset(marked.start);
        let marked_end = field.display_offset(marked.end);
        [
            (marked_start, false),
            (marked_end - marked_start, true),
            (value.len() - marked_end, false),
        ]
        .into_iter()
        .filter(|(len, _)| *len > 0)
        .map(|(len, marked)| run(len, marked))
        .collect()
    } else {
        vec![run(value.len(), false)]
    };
    let line = window.text_system().shape_line(value, px(14.), &runs, None);
    let cursor = line.x_for_index(field.display_offset(field.caret));
    let origin = bounds.origin - point((cursor - bounds.size.width + px(2.)).max(px(0.)), px(0.));
    if focus.is_focused(window) {
        let selection = field.selection();
        let left = line.x_for_index(field.display_offset(selection.start));
        let right = line.x_for_index(field.display_offset(selection.end));
        if !selection.is_empty() {
            window.paint_quad(fill(
                Bounds::new(
                    origin + point(left.min(right), px(0.)),
                    size((right - left).abs(), px(22.)),
                ),
                rgb(theme::selection_bg()),
            ));
        } else {
            window.paint_quad(fill(
                Bounds::new(origin + point(cursor, px(0.)), size(px(1.), px(22.))),
                rgb(theme::text()),
            ));
        }
    }
    let _ = line.paint(origin, px(22.), window, cx);
    input.update(cx, |field, _| field.layout = Some((line, origin)));
}

#[cfg(test)]
mod tests {
    use super::byte_offset;

    #[test]
    fn refuses_offsets_inside_surrogate_pairs() {
        assert_eq!(byte_offset("Đ🛠a", 1), Some(2));
        assert_eq!(byte_offset("Đ🛠a", 2), None);
        assert_eq!(byte_offset("Đ🛠a", 3), Some(6));
        assert_eq!(byte_offset("Đ🛠a", 4), Some(7));
        assert_eq!(byte_offset("Đ🛠a", 5), None);
    }

    #[test]
    fn secret_offsets_map_between_value_bytes_and_bullet_bytes() {
        let value = "aĐ🛠b";
        let bullet = '•'.len_utf8();
        assert_eq!(super::display_offset(value, true, 0), 0);
        assert_eq!(super::display_offset(value, true, 1), bullet);
        assert_eq!(super::display_offset(value, true, 3), 2 * bullet);
        assert_eq!(super::display_offset(value, true, 7), 3 * bullet);
        assert_eq!(super::display_offset(value, true, 8), 4 * bullet);

        assert_eq!(super::value_offset_from_display(value, true, 0), 0);
        assert_eq!(super::value_offset_from_display(value, true, bullet), 1);
        assert_eq!(super::value_offset_from_display(value, true, 2 * bullet), 3);
        assert_eq!(super::value_offset_from_display(value, true, 3 * bullet), 7);
        assert_eq!(super::value_offset_from_display(value, true, 4 * bullet), 8);
        assert_eq!(super::value_offset_from_display(value, true, 99), 8);

        assert_eq!(super::value_offset_from_display(value, false, 2), 1);
        assert_eq!(super::value_offset_from_display(value, false, 99), 8);
    }
}
