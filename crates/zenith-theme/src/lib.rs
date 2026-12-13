use std::collections::HashMap;

pub use csscolorparser::Color;
use serde::{Deserialize, Serialize};
use zenith_error::{ZResult, ZenithError};

#[derive(Debug, Clone)]
pub enum ColorValue {
	Literal(Color),
	Reference(String),
}

impl<'de> Deserialize<'de> for ColorValue {
	fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
	where
		D: serde::Deserializer<'de>,
	{
		let s = String::deserialize(deserializer)?;
		if s.starts_with('$') {
			return Ok(Self::Reference(s));
		}
		s.parse::<Color>()
			.map(ColorValue::Literal)
			.map_err(serde::de::Error::custom)
	}
}

impl Serialize for ColorValue {
	fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: serde::Serializer,
	{
		match self {
			Self::Literal(color) => serializer.collect_str(&color.to_css_hex()),
			Self::Reference(name) => serializer.serialize_str(name),
		}
	}
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeType {
	#[default]
	Dark,
	#[serde(alias = "White")]
	Light,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Theme {
	pub name: String,
	#[serde(default)]
	pub theme_type: ThemeType,
	#[serde(default)]
	pub description: String,
	pub based_on: Option<String>,
	#[serde(default)]
	pub palette: HashMap<String, Color>,
	#[serde(default)]
	pub colors: HashMap<String, ColorValue>,
	#[serde(default)]
	pub style: HashMap<String, f32>,
}

/// A theme that is ready to draw with: palette references are gone.
#[derive(Debug, Clone)]
pub struct ResolvedTheme {
	/// From the most specific theme to the base one.
	layers: Vec<Layer>,
	kind: ThemeType,
}

#[derive(Debug, Clone)]
struct Layer {
	colors: HashMap<String, Color>,
	style: HashMap<String, f32>,
}

impl ResolvedTheme {
	/// Builds a theme from `themes`: the chosen one first, then its bases.
	///
	/// # Errors
	/// Returns `Err` if a color references a name that no palette has.
	pub fn new(themes: &[Theme]) -> ZResult<Self> {
		// One palette for all layers, so a child can recolor its base.
		let mut palette = HashMap::new();
		for theme in themes.iter().rev() {
			palette.extend(theme.palette.clone());
		}

		let layers = themes
			.iter()
			.map(|theme| Layer::new(theme, &palette))
			.collect::<ZResult<_>>()?;

		let kind = themes.first().map(|theme| theme.theme_type).unwrap_or_default();

		Ok(Self { layers, kind })
	}

	#[must_use]
	pub const fn kind(&self) -> ThemeType {
		self.kind
	}

	/// Each theme is asked for `menu.hover`, then `hover`, before its base.
	#[must_use]
	pub fn color(&self, key: &str) -> Option<&Color> {
		self.layers.iter().find_map(|layer| lookup(&layer.colors, key))
	}

	/// Same order as [`Self::color`].
	#[must_use]
	pub fn style(&self, key: &str) -> Option<f32> {
		self.layers.iter().find_map(|layer| lookup(&layer.style, key)).copied()
	}
}

impl Layer {
	fn new(theme: &Theme, palette: &HashMap<String, Color>) -> ZResult<Self> {
		let colors = theme
			.colors
			.iter()
			.map(|(key, value)| {
				let color = match value {
					ColorValue::Literal(color) => color.clone(),
					ColorValue::Reference(name) => {
						let palette_key = name.strip_prefix('$').unwrap_or(name.as_str());
						palette
							.get(palette_key)
							.cloned()
							.ok_or_else(|| ZenithError::UnknownPaletteReference(name.clone(), key.clone()))?
					}
				};
				Ok((key.clone(), color))
			})
			.collect::<ZResult<_>>()?;

		Ok(Self {
			colors,
			style: theme.style.clone(),
		})
	}
}

fn lookup<'a, T>(map: &'a HashMap<String, T>, key: &str) -> Option<&'a T> {
	map.get(key)
		.or_else(|| key.rsplit_once('.').and_then(|(_, name)| map.get(name)))
}

impl Theme {
	/// Reads a theme from TOML text.
	///
	/// # Errors
	/// Returns `Err` if the text is not a valid theme.
	pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
		toml::from_str(text)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn child_general_key_beats_base_specific_key() -> Result<(), Box<dyn std::error::Error>> {
		let base = Theme::parse("Name = \"Base\"\n[Colors]\n\"menu.hover\" = \"#000000\"")?;
		let child = Theme::parse("Name = \"Red\"\n[Colors]\nhover = \"#ff0000\"")?;
		let theme = ResolvedTheme::new(&[child, base])?;

		assert_eq!(
			theme.color("menu.hover").map(|color| color.to_css_hex().to_string()),
			Some("#ff0000".to_string()),
			"child wins"
		);
		Ok(())
	}
}
