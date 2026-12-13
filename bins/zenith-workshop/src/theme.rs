use std::{
	fs,
	path::PathBuf,
	time::{Duration, SystemTime},
};

use gpui::{App, AsyncApp, Global, Pixels, Rgba, px};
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

		while let Some(name) = next {
			ensure!(
				chain.len() < 8,
				"theme `{name}`: the BasedOn chain is too long or loops"
			);
			let theme = read(&name)?;
			next = theme.based_on.clone();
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

/// "Zenith Dark" is stored in `zenith_dark.toml`.
fn read(name: &str) -> Result<Theme, Report> {
	let file = format!("{}.toml", name.to_lowercase().replace(' ', "_"));
	let path = themes_dir().join(file);
	let text = fs::read_to_string(&path).wrap_err_with(|| format!("can't read {}", path.display()))?;

	Theme::parse(&text).wrap_err_with(|| format!("bad theme {}", path.display()))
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
