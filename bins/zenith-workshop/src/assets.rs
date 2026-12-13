use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub const ICON: &str = "icons/zenith_icon.svg";
pub const PLAY: &str = "icons/play.svg";
pub const FULL: &str = "icons/zenith_full.svg";

/// Assets embedded into the executable.
pub struct Assets;

impl AssetSource for Assets {
	fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
		let bytes: Option<&'static [u8]> = match path {
			ICON => Some(include_bytes!("../Resources/Icons/zenith_icon.svg")),
			PLAY => Some(include_bytes!("../Resources/Icons/play.svg")),
			FULL => Some(include_bytes!("../Resources/Icons/zenith_full.svg")),
			_ => None,
		};
		Ok(bytes.map(Cow::Borrowed))
	}

	fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
		Ok(Vec::new())
	}
}
