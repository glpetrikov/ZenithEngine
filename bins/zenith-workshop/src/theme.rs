use std::{
	fs,
	path::PathBuf,
	time::{Duration, SystemTime},
};

use gpui::{
	AbsoluteLength, App, AsyncApp, BoxShadow, EdgesRefinement, Global, ParentElement, Pixels, Rgba, Styled,
	WindowBackgroundAppearance, div, point, px,
};
use zenith_error::{Report, WrapErr, ensure};
use zenith_theme::{ResolvedTheme, Theme};

pub struct ActiveTheme {
	pub name: String,
	theme: ResolvedTheme,
}

impl Global for ActiveTheme {}

impl ActiveTheme {
	/// Loads a theme by name together with every theme it is based on.
	pub fn load(name: &str) -> Result<Self, Report> {
		let mut chain = Vec::new();
		let mut next = Some(name.to_string());

		while let Some(name) = next.take() {
			ensure!(
				chain.len() < 8,
				"theme `{name}`: the BasedOn chain is too long or loops"
			);
			let theme = read(&name)?;
			next.clone_from(&theme.based_on);
			chain.push(theme);
		}

		Ok(Self {
			name: name.to_string(),
			theme: ResolvedTheme::new(&chain)?,
		})
	}
}

/// Switches the theme; on error the current one stays.
pub fn select(name: &str, cx: &mut App) {
	match ActiveTheme::load(name) {
		Ok(theme) => {
			cx.set_global(theme);
			cx.refresh_windows();
		}
		Err(error) => eprintln!("theme not loaded: {error:?}"),
	}
}

/// Names of all themes in the themes folder.
pub fn list() -> Vec<String> {
	let Ok(entries) = fs::read_dir(themes_dir()) else {
		return Vec::new();
	};

	let mut names: Vec<String> = entries
		.filter_map(|entry| {
			let text = fs::read_to_string(entry.ok()?.path()).ok()?;
			Some(Theme::parse(&text).ok()?.name)
		})
		.collect();
	names.sort();
	names
}

/// Reloads the current theme whenever a file in the themes folder changes.
pub fn watch(cx: &mut App) {
	let mut last = last_modified();

	cx.spawn(async move |cx: &mut AsyncApp| {
		loop {
			cx.background_executor().timer(Duration::from_millis(500)).await;

			let now = last_modified();
			if now == last {
				continue;
			}
			last = now;

			cx.update(|cx| {
				let name = cx.global::<ActiveTheme>().name.clone();
				select(&name, cx);
			});
		}
	})
	.detach();
}

/// The newest change among all theme files, base themes included.
fn last_modified() -> Option<SystemTime> {
	fs::read_dir(themes_dir())
		.ok()?
		.filter_map(|entry| entry.ok()?.metadata().ok()?.modified().ok())
		.max()
}

/// Finds the theme whose `Name` is `name`, whatever its file is called.
fn read(name: &str) -> Result<Theme, Report> {
	let dir = themes_dir();
	let entries = fs::read_dir(&dir).wrap_err_with(|| format!("can't read {}", dir.display()))?;

	for entry in entries.flatten() {
		let path = entry.path();
		let Ok(text) = fs::read_to_string(&path) else { continue };
		let theme = Theme::parse(&text).wrap_err_with(|| format!("bad theme {}", path.display()))?;
		if theme.name == name {
			return Ok(theme);
		}
	}
	Err(zenith_error::eyre!("no theme named `{name}` in {}", dir.display()))
}
/// `Resources/Themes` next to the executable, or in the crate during
/// development.
fn themes_dir() -> PathBuf {
	let bundled = std::env::current_exe()
		.ok()
		.and_then(|exe| exe.parent().map(|dir| dir.join("Resources/Themes")));

	match bundled {
		Some(dir) if dir.is_dir() => dir,
		_ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Resources/Themes"),
	}
}

/// A missing color is magenta, so it is easy to spot.
pub fn color(cx: &App, key: &str) -> Rgba {
	cx.global::<ActiveTheme>().theme.color(key).map_or(
		Rgba {
			r: 1.0,
			g: 0.0,
			b: 1.0,
			a: 1.0,
		},
		|c| Rgba {
			r: c.r,
			g: c.g,
			b: c.b,
			a: c.a,
		},
	)
}

pub fn length(cx: &App, key: &str) -> Pixels {
	px(cx.global::<ActiveTheme>().theme.style(key).unwrap_or_default())
}

/// The look of `key` (`files.tile`, `menu`, ...) on any element: background,
/// text, border, padding, rounding, font and glow.
pub fn styled<E: Styled>(mut element: E, cx: &App, key: &str) -> E {
	let theme = &cx.global::<ActiveTheme>().theme;
	let at = |name: &str| format!("{key}.{name}");
	let number = |name: &str| theme.style(&at(name)).unwrap_or_default();

	// `border_width` on every side, `border_top` and friends override one.
	let width = number("border_width");
	let edge = |name: &str| -> Option<AbsoluteLength> { Some(px(theme.style(&at(name)).unwrap_or(width)).into()) };
	element.style().border_widths = EdgesRefinement {
		top: edge("border_top"),
		right: edge("border_right"),
		bottom: edge("border_bottom"),
		left: edge("border_left"),
	};

	// `padding` on every side, `padding_x` / `padding_y` override an axis.
	let padding = number("padding");
	let padding_x = theme.style(&at("padding_x")).unwrap_or(padding);
	let padding_y = theme.style(&at("padding_y")).unwrap_or(padding);

	element = element
		.bg(color(cx, &at("background")))
		.text_color(color(cx, &at("text")))
		.border_color(color(cx, &at("border")))
		.px(px(padding_x))
		.py(px(padding_y))
		.rounded(px(number("rounding")));

	if let Some(font) = theme.text(&at("font")) {
		element = element.font_family(font.to_string());
	}
	if let Some(size) = theme.style(&at("font_size")) {
		element = element.text_size(px(size));
	}
	if let Some(glow) = theme.style(&at("glow")).filter(|glow| *glow > 0.0) {
		element = element.shadow(vec![BoxShadow {
			color: color(cx, &at("glow_color")).into(),
			offset: point(px(0.0), px(0.0)),
			blur_radius: px(glow),
			spread_radius: px(0.0),
			inset: false,
		}]);
	}
	element
}

/// `text` in the case the theme asks for at `key.text_case`.
pub fn label(cx: &App, key: &str, text: &str) -> String {
	match cx.global::<ActiveTheme>().theme.text(&format!("{key}.text_case")) {
		Some("upper") => text.to_uppercase(),
		Some("lower") => text.to_lowercase(),
		_ => text.to_string(),
	}
}

/// `[Style.window] appearance`: `opaque`, `transparent`, `blurred`,
/// `mica` or `mica_alt` (the last two are Windows 11 only).
pub fn appearance(cx: &App) -> WindowBackgroundAppearance {
	match cx.global::<ActiveTheme>().theme.text("window.appearance") {
		Some("transparent") => WindowBackgroundAppearance::Transparent,
		Some("blurred") => WindowBackgroundAppearance::Blurred,
		Some("mica") => WindowBackgroundAppearance::MicaBackdrop,
		Some("mica_alt") => WindowBackgroundAppearance::MicaAltBackdrop,
		_ => WindowBackgroundAppearance::Opaque,
	}
}

/// L-shaped corner marks over `element`, sized by `{key}.corner` (0 = none).
pub fn corners<E: ParentElement + Styled>(element: E, cx: &App, key: &str) -> E {
	let theme = &cx.global::<ActiveTheme>().theme;
	let size = theme.style(&format!("{key}.corner")).unwrap_or_default();
	if size <= 0.0 {
		return element;
	}
	let radius = px(theme.style(&format!("{key}.rounding")).unwrap_or_default());
	let color = color(cx, &format!("{key}.corner_color"));
	let mark = |top: bool, left: bool| {
		let mark = div().absolute().size(px(size)).border_color(color);
		let mark = if top {
			mark.top_0().border_t_2()
		} else {
			mark.bottom_0().border_b_2()
		};
		let mark = if left {
			mark.left_0().border_l_2()
		} else {
			mark.right_0().border_r_2()
		};
		// Follows the panel's own rounding.
		match (top, left) {
			(true, true) => mark.rounded_tl(radius),
			(true, false) => mark.rounded_tr(radius),
			(false, true) => mark.rounded_bl(radius),
			(false, false) => mark.rounded_br(radius),
		}
	};
	element
		.relative()
		.child(mark(true, true))
		.child(mark(true, false))
		.child(mark(false, true))
		.child(mark(false, false))
}
