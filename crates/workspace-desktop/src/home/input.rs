use std::ops::Range;

use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, Entity, EntityInputHandler,
    FocusHandle, KeyDownEvent, Keystroke, MouseButton, Pixels, Point, ShapedLine, SharedString,
    TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div, fill, point, prelude::*, px, rgb,
    size,
};

use super::super::{components, theme};

pub(crate) struct Input {
    pub value: String,
    pub focus: FocusHandle,
    placeholder: &'static str,
    placeholder_vi: Option<&'static str>,
    limit: usize,
    secret: bool,
    revealable: bool,
    revealed: bool,
    selection: TextSelection,
    layout: Option<(ShapedLine, Point<Pixels>)>,
}

struct TextSelection {
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
}

impl TextSelection {
    fn at(index: usize) -> Self {
        Self {
            anchor: index,
            caret: index,
            marked: None,
        }
    }

    fn positions(&self, value: &str) -> (usize, usize) {
        // Callers can replace Input::value directly. Old offsets may no longer be UTF-8 boundaries.
        if value.is_char_boundary(self.anchor) && value.is_char_boundary(self.caret) {
            (self.anchor, self.caret)
        } else {
            (value.len(), value.len())
        }
    }

    fn range(&self, value: &str) -> Range<usize> {
        let (anchor, caret) = self.positions(value);
        anchor.min(caret)..anchor.max(caret)
    }

    fn marked(&self, value: &str) -> Option<Range<usize>> {
        self.marked
            .clone()
            .filter(|range| value.get(range.clone()).is_some())
    }

    fn select(&mut self, value: &str, index: usize, extend: bool) {
        self.anchor = if extend {
            self.positions(value).0
        } else {
            index
        };
        self.caret = index;
        self.marked = None;
    }

    fn replace(
        &mut self,
        value: &mut String,
        range: Range<usize>,
        text: &str,
        limit: usize,
    ) -> bool {
        if value.len() - range.len() + text.len() > limit || text.chars().any(char::is_control) {
            return false;
        }
        let offset = range.start + text.len();
        value.replace_range(range, text);
        *self = Self::at(offset);
        true
    }

    fn replacement_range(&self, value: &str, utf16: Option<Range<usize>>) -> Option<Range<usize>> {
        match utf16 {
            Some(range) => byte_range(value, range),
            None => Some(self.marked(value).unwrap_or_else(|| self.range(value))),
        }
    }

    fn replace_and_mark(
        &mut self,
        value: &mut String,
        range: Range<usize>,
        text: &str,
        selection: Option<Range<usize>>,
        limit: usize,
    ) -> bool {
        let start = range.start;
        if !self.replace(value, range, text, limit) {
            return false;
        }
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
        true
    }

    fn edit_key(&mut self, value: &mut String, keystroke: &Keystroke, limit: usize) -> bool {
        if self.marked(value).is_some() {
            return false;
        }
        let mods = keystroke.modifiers;
        let key = keystroke.key.as_str();
        let selection = self.range(value);
        let (_, caret) = self.positions(value);
        let previous = value[..caret]
            .char_indices()
            .next_back()
            .map_or(0, |(offset, _)| offset);
        let next = caret + value[caret..].chars().next().map_or(0, char::len_utf8);
        match key {
            "left" | "right" if !mods.alt && !mods.control && !mods.platform => {
                let position = match (key, mods.shift || selection.is_empty()) {
                    ("left", true) => previous,
                    ("left", false) => selection.start,
                    (_, true) => next,
                    (_, false) => selection.end,
                };
                self.select(value, position, mods.shift);
            }
            "home" => self.select(value, 0, mods.shift),
            "end" => self.select(value, value.len(), mods.shift),
            "backspace" | "delete" => {
                let range = if !selection.is_empty() {
                    selection
                } else if key == "backspace" {
                    previous..caret
                } else {
                    caret..next
                };
                self.replace(value, range, "", limit);
            }
            _ => return false,
        }
        true
    }
}

impl Input {
    pub(crate) fn prefill(&mut self, value: String) {
        self.revealed = false;
        self.value = value;
        self.layout = None;
        self.selection = TextSelection::at(self.value.len());
    }

    pub fn new(
        placeholder: &'static str,
        value: String,
        limit: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            selection: TextSelection::at(value.len()),
            value,
            focus: cx.focus_handle().tab_stop(true),
            placeholder,
            placeholder_vi: None,
            limit,
            secret: false,
            revealable: false,
            revealed: false,
            layout: None,
        }
    }

    pub fn with_placeholder_vi(mut self, placeholder_vi: &'static str) -> Self {
        self.placeholder_vi = Some(placeholder_vi);
        self
    }

    pub fn has_marked_text(&self) -> bool {
        self.selection.marked(&self.value).is_some()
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

    // Password reveal and reconceal are used by the embedded macOS RDP login.
    #[cfg(target_os = "macos")]
    pub(crate) fn with_password_toggle(mut self) -> Self {
        self.revealable = self.secret;
        self
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn conceal(&mut self) {
        self.revealed = false;
        self.layout = None;
    }

    fn masked(&self) -> bool {
        self.secret && !self.revealed
    }

    pub(crate) fn clear(&mut self) {
        self.prefill(String::new());
    }

    fn replace(&mut self, range: Range<usize>, text: &str) -> bool {
        let replaced = self
            .selection
            .replace(&mut self.value, range, text, self.limit);
        if replaced {
            self.layout = None;
        }
        replaced
    }

    fn display_offset(&self, value_byte_offset: usize) -> usize {
        display_offset(&self.value, self.masked(), value_byte_offset)
    }

    fn value_offset_from_display(&self, display_byte_offset: usize) -> usize {
        value_offset_from_display(&self.value, self.masked(), display_byte_offset)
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

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        let primary = if cfg!(target_os = "macos") {
            mods.platform
        } else {
            mods.control
        };
        let key = event.keystroke.key.as_str();
        if self.has_marked_text() {
            return;
        }
        let selection = self.selection.range(&self.value);
        match key {
            "a" if primary => {
                self.selection = TextSelection {
                    caret: self.value.len(),
                    ..TextSelection::at(0)
                };
            }
            "c" | "x" if primary => {
                if !self.secret && !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.value[selection.clone()].to_owned(),
                    ));
                    if key == "x" {
                        self.replace(selection, "");
                    }
                }
            }
            "v" if primary => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                    && let Some(line) = clipboard_line(&text)
                {
                    self.replace(selection, line);
                }
            }
            _ => {
                let previous_len = self.value.len();
                if !self
                    .selection
                    .edit_key(&mut self.value, &event.keystroke, self.limit)
                {
                    return;
                }
                if self.value.len() != previous_len {
                    self.layout = None;
                }
            }
        }
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }
}

fn clipboard_line(text: &str) -> Option<&str> {
    let line = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix(['\r', '\n']))
        .unwrap_or(text);
    (!line.is_empty() && !line.contains(['\r', '\n'])).then_some(line)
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

fn byte_range(value: &str, range: Range<usize>) -> Option<Range<usize>> {
    let start = byte_offset(value, range.start)?;
    let end = byte_offset(value, range.end)?;
    (start <= end).then_some(start..end)
}

impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self
            .value
            .get(byte_range(&self.value, range.clone())?)?
            .into();
        *actual = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (anchor, caret) = self.selection.positions(&self.value);
        Some(UTF16Selection {
            range: self.utf16(anchor.min(caret))..self.utf16(anchor.max(caret)),
            reversed: caret < anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.selection
            .marked(&self.value)
            .map(|range| self.utf16(range.start)..self.utf16(range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.selection.marked = None;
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
            && let Some(range) = self.selection.replacement_range(&self.value, range)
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
        let Some(range) = self.selection.replacement_range(&self.value, range) else {
            return;
        };
        if self
            .selection
            .replace_and_mark(&mut self.value, range, text, selection, self.limit)
        {
            self.layout = None;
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
        let range = byte_range(&self.value, range)?;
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
        let element_id = SharedString::from(format!("input-{:?}", cx.entity_id()));
        div()
            .id(element_id)
            .track_focus(&self.focus)
            .when(self.revealable, |field| field.relative())
            .cursor(CursorStyle::IBeam)
            .w_full()
            .min_w_0()
            .min_h_8()
            .px_2()
            .when(self.revealable, |field| field.pr_10())
            .py_1()
            .border_1()
            .border_color(rgb(theme::border()))
            .rounded_md()
            .bg(rgb(theme::surface_elevated()))
            .focus(move |style| style.border_color(rgb(focus_border)).shadow(ring.clone()))
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    let index = this.index(event.position);
                    this.selection
                        .select(&this.value, index, event.modifiers.shift);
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
            .when(self.revealable, |field| {
                let (icon, hint) = if self.revealed {
                    (
                        components::ShellIcon::EyeOff,
                        theme::t("Hide password", "Ẩn mật khẩu"),
                    )
                } else {
                    (
                        components::ShellIcon::Eye,
                        theme::t("Show password", "Hiện mật khẩu"),
                    )
                };
                field.child(
                    components::button("password-visibility", "", false)
                        .absolute()
                        .right_1()
                        .top_0()
                        .size(px(30.))
                        .min_h(px(30.))
                        .p_0()
                        .border_0()
                        .bg(rgb(theme::surface_elevated()))
                        .child(icon.sized(17., theme::muted()))
                        .tooltip(move |_, cx| components::text_tooltip(hint, cx))
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.revealed = !this.revealed;
                            this.layout = None;
                            window.focus(&this.focus);
                            cx.notify();
                        })),
                )
            })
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
    } else if field.masked() {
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
    let runs: Vec<_> = if let Some(marked) = field.selection.marked(&field.value) {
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
    let (_, caret) = field.selection.positions(&field.value);
    let cursor = line.x_for_index(field.display_offset(caret));
    let origin = bounds.origin - point((cursor - bounds.size.width + px(2.)).max(px(0.)), px(0.));
    if focus.is_focused(window) {
        let selection = field.selection.range(&field.value);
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
    #[test]
    fn paste_preserves_password_spaces_and_rejects_multiple_lines() {
        assert_eq!(super::clipboard_line(" Đ🛠!  \r\n"), Some(" Đ🛠!  "));
        for text in ["", "\n", "a\nb", "a\rb", "a\n\n"] {
            assert_eq!(super::clipboard_line(text), None);
        }
    }

    use super::{TextSelection, byte_offset};
    use gpui::Keystroke;

    #[test]
    fn keyboard_extends_and_collapses_multilingual_selection() {
        let mut value = String::from("Đà🛠界");
        let mut selection = TextSelection::at(value.len());
        let mut press = |key: &str| {
            assert!(selection.edit_key(&mut value, &Keystroke::parse(key).unwrap(), 64));
            selection.positions(&value)
        };

        assert_eq!(press("shift-left"), (11, 8));
        assert_eq!(press("shift-left"), (11, 4));
        assert_eq!(press("right"), (11, 11));
        assert_eq!(press("shift-home"), (11, 0));
        assert_eq!(press("left"), (0, 0));
        assert_eq!(press("end"), (11, 11));
        assert_eq!(press("backspace"), (8, 8));
        assert_eq!(value, "Đà🛠");
    }

    #[test]
    fn vietnamese_marked_updates_replace_the_same_span_and_commit_once() {
        let prefix = "🛠 ";
        let mut value = format!("{prefix}!");
        let mut selection = TextSelection::at(prefix.len());
        for (marked, caret_utf16) in [("Tie", 3), ("Tie\u{302}", 4), ("Tiếng", 5)] {
            let range = selection.replacement_range(&value, None).unwrap();
            assert!(selection.replace_and_mark(
                &mut value,
                range,
                marked,
                Some(caret_utf16..caret_utf16),
                64,
            ));
            assert_eq!(value, format!("{prefix}{marked}!"));
            let end = prefix.len() + marked.len();
            assert_eq!(selection.marked(&value), Some(prefix.len()..end));
            assert_eq!(selection.positions(&value), (end, end));
            assert!(!selection.edit_key(&mut value, &Keystroke::parse("left").unwrap(), 64));
            assert_eq!(selection.positions(&value), (end, end));
        }

        let range = selection.replacement_range(&value, None).unwrap();
        assert!(selection.replace(&mut value, range, "Tiếng", 64));
        assert_eq!(value, "🛠 Tiếng!");
        assert_eq!(selection.marked(&value), None);
        assert_eq!(selection.positions(&value), (12, 12));
    }

    #[test]
    fn long_multilingual_text_respects_the_byte_limit_and_utf16_replacements() {
        let text = "Tiếng Việt 🛠 日本語 ".repeat(128);
        let limit = text.len();
        let mut value = String::new();
        let mut selection = TextSelection::at(0);
        assert!(selection.replace(&mut value, 0..0, &text, limit));
        let end = selection.replacement_range(&value, None).unwrap();
        assert!(!selection.replace(&mut value, end, "界", limit));
        assert_eq!(value, text);
        assert_eq!(selection.positions(&value), (limit, limit));

        let emoji_utf16 = "Tiếng Việt ".encode_utf16().count();
        assert_eq!(
            selection.replacement_range(&value, Some(emoji_utf16 + 1..emoji_utf16 + 2)),
            None
        );
        let valid = selection
            .replacement_range(&value, Some(emoji_utf16..emoji_utf16 + 2))
            .unwrap();
        assert!(selection.replace(&mut value, valid, "字", limit));
        assert_eq!(value, text.replacen('🛠', "字", 1));
    }

    #[test]
    fn keyboard_recovers_after_external_text_replaces_a_marked_span() {
        let mut value = String::from("old");
        let mut selection = TextSelection::at(value.len());
        assert!(selection.replace_and_mark(&mut value, 3..3, "Tiếng", None, 64));

        // Several callers assign to Input::value directly when clearing or prefilling fields.
        value = String::from("世界");
        assert!(selection.edit_key(&mut value, &Keystroke::parse("backspace").unwrap(), 64));
        assert_eq!(value, "世");
        assert_eq!(selection.positions(&value), (3, 3));
        assert_eq!(selection.marked(&value), None);
    }

    #[test]
    fn replacement_range_recovers_when_an_old_offset_splits_a_utf8_character() {
        let mut value = String::from("abcd");
        let mut selection = TextSelection::at(2);
        value.replace_range(1.., "界");

        let range = selection.replacement_range(&value, None).unwrap();
        assert!(selection.replace(&mut value, range, "ế", 64));
        assert_eq!(value, "a界ế");
    }

    #[test]
    fn paste_preserves_password_spaces_symbols_and_unicode() {
        for ending in ["", "\n", "\r", "\r\n"] {
            let text = format!(" Đ🛠!@#  {ending}");
            assert_eq!(super::clipboard_line(&text), Some(" Đ🛠!@#  "));
        }
    }

    #[test]
    fn empty_or_multiline_paste_does_not_replace_selection() {
        for text in ["", "\n", "\r\n", "a\nb", "a\rb", "a\n\n", "a\r\nb\r\n"] {
            assert_eq!(super::clipboard_line(text), None);
        }
    }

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
