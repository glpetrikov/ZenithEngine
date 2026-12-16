use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub const ICON: &str = "icons/zenith_icon.svg";
pub const PLAY: &str = "icons/play.svg";
pub const FULL: &str = "icons/zenith_full.svg";
pub const FOLDER: &str = "icons/folder.svg";
pub const FILE: &str = "icons/file.svg";
pub const ARROW_RIGHT: &str = "icons/arrow_right.svg";
pub const ARROW_DOWN: &str = "icons/arrow_down.svg";
pub const ARROW_LEFT: &str = "icons/arrow_left.svg";

/// Assets embedded into the executable.
pub struct Assets;

impl AssetSource for Assets {
	fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
		let bytes: Option<&'static [u8]> = match path {
			ICON => Some(include_bytes!("../Resources/Icons/zenith_icon.svg")),
			PLAY => Some(include_bytes!("../Resources/Icons/play.svg")),
			FULL => Some(include_bytes!("../Resources/Icons/zenith_full.svg")),
			FOLDER => Some(include_bytes!("../Resources/Icons/folder.svg")),
			FILE => Some(include_bytes!("../Resources/Icons/file.svg")),
			ARROW_RIGHT => Some(include_bytes!("../Resources/Icons/arrow_right.svg")),
			ARROW_DOWN => Some(include_bytes!("../Resources/Icons/arrow_down.svg")),
			ARROW_LEFT => Some(include_bytes!("../Resources/Icons/arrow_left.svg")),
			_ => None,
		};
		Ok(bytes.map(Cow::Borrowed))
	}

	fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
		Ok(Vec::new())
	}
}
