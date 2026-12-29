//! GPUI's events in the terms of `zenith_input`.

use gpui::{Keystroke, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollEvent};
use zenith_input::{InputEvent, Vec2, ZKeyCode, ZMouseButton};

/// Pixels a trackpad scrolls for one line of a wheel.
const PIXELS_PER_LINE: f32 = 20.0;

pub const fn mouse_button(button: MouseButton) -> Option<ZMouseButton> {
	match button {
		MouseButton::Left => Some(ZMouseButton::Left),
		MouseButton::Right => Some(ZMouseButton::Right),
		MouseButton::Middle => Some(ZMouseButton::Middle),
		MouseButton::Navigate(_) => None,
	}
}

/// GPUI names keys like "w", "space", "up"; `ZKeyCode` parses the same names.
/// Digits are `Digit1` there.
pub fn key(keystroke: &Keystroke) -> Option<ZKeyCode> {
	let name = keystroke.key.as_str();
	if name.len() == 1 && name.as_bytes()[0].is_ascii_digit() {
		return format!("Digit{name}").parse().ok();
	}
	name.parse().ok()
}

/// GPUI reports modifiers as a set; this turns a change into key events.
pub fn modifier_events(old: Modifiers, new: Modifiers) -> Vec<InputEvent> {
	[
		(old.shift, new.shift, ZKeyCode::LeftShift),
		(old.control, new.control, ZKeyCode::LeftControl),
		(old.alt, new.alt, ZKeyCode::LeftAlt),
		(old.platform, new.platform, ZKeyCode::LeftSuper),
	]
	.into_iter()
	.filter(|(was, is, _)| was != is)
	.map(|(_, is, key)| {
		if is {
			InputEvent::KeyDown(key)
		} else {
			InputEvent::KeyUp(key)
		}
	})
	.collect()
}

pub fn position(position: Point<Pixels>, scale: f32) -> Vec2 {
	Vec2::new(f32::from(position.x), f32::from(position.y)) * scale
}

/// The wheel in lines, positive away from the user.
pub fn scroll(event: &ScrollEvent) -> Vec2 {
	match event.delta {
		ScrollDelta::Lines(lines) => Vec2::new(lines.x, lines.y),
		ScrollDelta::Pixels(pixels) => Vec2::new(f32::from(pixels.x), f32::from(pixels.y)) / PIXELS_PER_LINE,
	}
}
