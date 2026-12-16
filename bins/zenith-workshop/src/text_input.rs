use std::ops::Range;

use gpui::{
	App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
	EventEmitter, FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
	Pixels, Point, ShapedLine, SharedString, TextAlign, TextRun, UTF16Selection, Window, actions, canvas, div, fill,
	point, prelude::*, px, size,
};

use crate::theme;

actions!(
	text_input,
	[
		Backspace,
		Delete,
		Left,
		Right,
		SelectLeft,
		SelectRight,
		SelectAll,
		Home,
		End,
		Copy,
		Cut,
		Paste,
		Submit,
		Cancel
	]
);

pub fn init(cx: &mut App) {
	let context = Some("TextInput");
	cx.bind_keys([
		KeyBinding::new("backspace", Backspace, context),
		KeyBinding::new("delete", Delete, context),
		KeyBinding::new("left", Left, context),
		KeyBinding::new("right", Right, context),
		KeyBinding::new("shift-left", SelectLeft, context),
		KeyBinding::new("shift-right", SelectRight, context),
		KeyBinding::new("ctrl-a", SelectAll, context),
		KeyBinding::new("ctrl-c", Copy, context),
		KeyBinding::new("ctrl-x", Cut, context),
		KeyBinding::new("ctrl-v", Paste, context),
		KeyBinding::new("home", Home, context),
		KeyBinding::new("end", End, context),
		KeyBinding::new("enter", Submit, context),
		KeyBinding::new("escape", Cancel, context),
	]);
}

pub enum TextInputEvent {
	Changed,
	Submitted,
	Cancelled,
}

/// A single line text field.
pub struct TextInput {
	focus: FocusHandle,
	content: String,
	placeholder: SharedString,
	/// Byte range, empty when there is only a cursor.
	selected: Range<usize>,
	reversed: bool,
	/// Text still being composed by an IME.
	marked: Option<Range<usize>>,
	selecting: bool,
	line: Option<ShapedLine>,
	bounds: Option<Bounds<Pixels>>,
	scroll: Pixels,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
	fn focus_handle(&self, _: &App) -> FocusHandle {
		self.focus.clone()
	}
}

impl TextInput {
	pub fn new(cx: &mut Context<Self>) -> Self {
		Self {
			focus: cx.focus_handle(),
			content: String::new(),
			placeholder: SharedString::default(),
			selected: 0..0,
			reversed: false,
			marked: None,
			selecting: false,
			line: None,
			bounds: None,
			scroll: px(0.0),
		}
	}

	pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
		self.placeholder = placeholder.into();
		self
	}

	pub fn text(&self) -> &str {
		&self.content
	}

	/// Replaces the text without emitting `Changed`.
	pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
		self.content = text.into();
		self.selected = self.content.len()..self.content.len();
		self.reversed = false;
		self.marked = None;
		cx.notify();
	}

	fn cursor(&self) -> usize {
		if self.reversed {
			self.selected.start
		} else {
			self.selected.end
		}
	}

	fn previous(&self, offset: usize) -> usize {
		let before = self.content.get(..offset).and_then(|text| text.chars().next_back());
		before.map_or(0, |char| offset - char.len_utf8())
	}

	fn next(&self, offset: usize) -> usize {
		let after = self.content.get(offset..).and_then(|text| text.chars().next());
		after.map_or(self.content.len(), |char| offset + char.len_utf8())
	}

	fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
		self.selected = offset..offset;
		self.reversed = false;
		cx.notify();
	}

	fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
		if self.reversed {
			self.selected.start = offset;
		} else {
			self.selected.end = offset;
		}
		if self.selected.end < self.selected.start {
			self.reversed = !self.reversed;
			self.selected = self.selected.end..self.selected.start;
		}
		cx.notify();
	}

	/// Returns the range of the inserted text.
	fn replace(&mut self, range_utf16: Option<Range<usize>>, text: &str, cx: &mut Context<Self>) -> Range<usize> {
		let range = range_utf16
			.map(|range| self.range_from_utf16(&range))
			.or_else(|| self.marked.clone())
			.unwrap_or_else(|| self.selected.clone());
		self.content.replace_range(range.clone(), text);

		let end = range.start + text.len();
		self.marked = None;
		self.move_to(end, cx);
		cx.emit(TextInputEvent::Changed);
		range.start..end
	}

	fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
		if self.selected.is_empty() {
			self.select_to(self.previous(self.cursor()), cx);
		}
		self.replace(None, "", cx);
	}

	fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
		if self.selected.is_empty() {
			self.select_to(self.next(self.cursor()), cx);
		}
		self.replace(None, "", cx);
	}

	fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
		let offset = if self.selected.is_empty() {
			self.previous(self.cursor())
		} else {
			self.selected.start
		};
		self.move_to(offset, cx);
	}

	fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
		let offset = if self.selected.is_empty() {
			self.next(self.cursor())
		} else {
			self.selected.end
		};
		self.move_to(offset, cx);
	}

	fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
		self.select_to(self.previous(self.cursor()), cx);
	}

	fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
		self.select_to(self.next(self.cursor()), cx);
	}

	fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
		self.move_to(0, cx);
		self.select_to(self.content.len(), cx);
	}

	fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
		self.move_to(0, cx);
	}

	fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
		self.move_to(self.content.len(), cx);
	}

	fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
		if let Some(text) = self.content.get(self.selected.clone()).filter(|text| !text.is_empty()) {
			cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
		}
	}

	fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
		if !self.selected.is_empty() {
			self.copy(&Copy, window, cx);
			self.replace(None, "", cx);
		}
	}

	fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
		if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
			self.replace(None, &text.replace(['\r', '\n'], " "), cx);
		}
	}

	fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
		cx.emit(TextInputEvent::Submitted);
	}

	fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
		cx.emit(TextInputEvent::Cancelled);
	}

	fn index_at(&self, position: Point<Pixels>) -> usize {
		match (&self.line, self.bounds) {
			(Some(line), Some(bounds)) if !self.content.is_empty() => {
				line.closest_index_for_x(position.x - bounds.left() + self.scroll)
			}
			_ => 0,
		}
	}

	fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
		// A double click selects everything.
		if event.click_count >= 2 {
			self.select_all(&SelectAll, window, cx);
			return;
		}
		self.selecting = true;
		let index = self.index_at(event.position);
		if event.modifiers.shift {
			self.select_to(index, cx);
		} else {
			self.move_to(index, cx);
		}
	}

	fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
		if self.selecting {
			self.select_to(self.index_at(event.position), cx);
		}
	}

	fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
		self.selecting = false;
	}

	// The platform counts in UTF-16, Rust strings in UTF-8.
	fn offset_from_utf16(&self, offset: usize) -> usize {
		let mut units = 0;
		for (index, char) in self.content.char_indices() {
			if units >= offset {
				return index;
			}
			units += char.len_utf16();
		}
		self.content.len()
	}

	fn offset_to_utf16(&self, offset: usize) -> usize {
		self.content
			.get(..offset)
			.unwrap_or(&self.content)
			.encode_utf16()
			.count()
	}

	fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
		self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
	}

	fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
		self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
	}
}

/// What the system needs for typing and IME.
impl EntityInputHandler for TextInput {
	fn text_for_range(
		&mut self,
		range: Range<usize>,
		actual: &mut Option<Range<usize>>,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<String> {
		let range = self.range_from_utf16(&range);
		actual.replace(self.range_to_utf16(&range));
		self.content.get(range).map(str::to_string)
	}

	fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
		Some(UTF16Selection {
			range: self.range_to_utf16(&self.selected),
			reversed: self.reversed,
		})
	}

	fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
		self.marked.as_ref().map(|range| self.range_to_utf16(range))
	}

	fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
		self.marked = None;
	}

	fn replace_text_in_range(
		&mut self,
		range: Option<Range<usize>>,
		text: &str,
		_: &mut Window,
		cx: &mut Context<Self>,
	) {
		self.replace(range, text, cx);
	}

	fn replace_and_mark_text_in_range(
		&mut self,
		range: Option<Range<usize>>,
		text: &str,
		selected: Option<Range<usize>>,
		_: &mut Window,
		cx: &mut Context<Self>,
	) {
		let inserted = self.replace(range, text, cx);
		if let Some(selected) = selected {
			let start = self.offset_to_utf16(inserted.start);
			self.selected = self.range_from_utf16(&(start + selected.start..start + selected.end));
		}
		self.marked = (!text.is_empty()).then_some(inserted);
	}

	fn bounds_for_range(
		&mut self,
		range: Range<usize>,
		bounds: Bounds<Pixels>,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<Bounds<Pixels>> {
		let line = self.line.as_ref()?;
		let range = self.range_from_utf16(&range);
		let left = bounds.left() - self.scroll;
		Some(Bounds::from_corners(
			point(left + line.x_for_index(range.start), bounds.top()),
			point(left + line.x_for_index(range.end), bounds.bottom()),
		))
	}

	fn character_index_for_point(
		&mut self,
		position: Point<Pixels>,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<usize> {
		Some(self.offset_to_utf16(self.index_at(position)))
	}
}

impl Render for TextInput {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let border = if self.focus.is_focused(window) {
			"input.focus"
		} else {
			"input.border"
		};
		let view = cx.entity();

		let text = canvas(
			|_, _, _| (),
			move |bounds, (), window, cx| {
				let input = view.read(cx);
				let style = window.text_style();
				let (text, color) = if input.content.is_empty() {
					(input.placeholder.clone(), style.color.opacity(0.4))
				} else {
					(SharedString::from(input.content.clone()), style.color)
				};
				let (focus, selected, cursor) = (input.focus.clone(), input.selected.clone(), input.cursor());

				let run = TextRun {
					len: text.len(),
					font: style.font(),
					color,
					background_color: None,
					underline: None,
					strikethrough: None,
				};
				let font_size = style.font_size.to_pixels(window.rem_size());
				let line = window.text_system().shape_line(text, font_size, &[run], None);
				let cursor_x = line.x_for_index(cursor);
				// Long text scrolls so that the cursor stays visible.
				let scroll = (cursor_x - bounds.size.width + px(2.0)).max(px(0.0));
				let left = bounds.left() - scroll;
				let height = bounds.size.height;

				window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
				window.with_content_mask(Some(ContentMask { bounds }), |window| {
					if !selected.is_empty() {
						let start = line.x_for_index(selected.start);
						let width = line.x_for_index(selected.end) - start;
						let area = Bounds::new(point(left + start, bounds.top()), size(width, height));
						window.paint_quad(fill(area, theme::color(cx, "input.selection")));
					}
					line.paint(point(left, bounds.top()), height, TextAlign::Left, None, window, cx)
						.ok();
					if selected.is_empty() && focus.is_focused(window) {
						let area = Bounds::new(point(left + cursor_x, bounds.top()), size(px(1.0), height));
						window.paint_quad(fill(area, theme::color(cx, "input.cursor")));
					}
				});

				view.update(cx, |input, _| {
					input.line = Some(line);
					input.bounds = Some(bounds);
					input.scroll = scroll;
				});
			},
		)
		.w_full()
		.h(px(18.0));

		div()
			.key_context("TextInput")
			.track_focus(&self.focus)
			.cursor(CursorStyle::IBeam)
			.w_full()
			.px_2()
			.py_0p5()
			.rounded(theme::length(cx, "input.rounding"))
			.border_1()
			.border_color(theme::color(cx, border))
			.bg(theme::color(cx, "input.background"))
			.on_action(cx.listener(Self::backspace))
			.on_action(cx.listener(Self::delete))
			.on_action(cx.listener(Self::left))
			.on_action(cx.listener(Self::right))
			.on_action(cx.listener(Self::select_left))
			.on_action(cx.listener(Self::select_right))
			.on_action(cx.listener(Self::select_all))
			.on_action(cx.listener(Self::home))
			.on_action(cx.listener(Self::end))
			.on_action(cx.listener(Self::copy))
			.on_action(cx.listener(Self::cut))
			.on_action(cx.listener(Self::paste))
			.on_action(cx.listener(Self::submit))
			.on_action(cx.listener(Self::cancel))
			.on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
			.on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
			.on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
			.on_mouse_move(cx.listener(Self::mouse_move))
			.child(text)
	}
}
