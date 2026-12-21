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

/// A style value: a number (`width = 2`) or a text (`font = "JetBrains Mono"`).
#[derive(Debug, Clone, PartialEq)]
pub enum StyleValue {
	Number(f32),
	Text(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeType {
	#[default]
	Dark,
	#[serde(alias = "White")]
	Light,
}

#[derive(Debug, Clone, Deserialize)]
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
	#[serde(default, deserialize_with = "flat_colors")]
	pub colors: HashMap<String, ColorValue>,
	#[serde(default, deserialize_with = "flat_style")]
	pub style: HashMap<String, StyleValue>,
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
	style: HashMap<String, StyleValue>,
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

		let kind = themes.first().map_or_default(|theme| theme.theme_type);

		Ok(Self { layers, kind })
	}

	#[must_use]
	pub const fn kind(&self) -> ThemeType {
		self.kind
	}

	/// Each theme is asked for `files.tile.hover`, `tile.hover`, then
	/// `hover`, before its base.
	#[must_use]
	pub fn color(&self, key: &str) -> Option<&Color> {
		self.layers.iter().find_map(|layer| lookup(&layer.colors, key))
	}

	/// A number style; a text under the same key counts as missing.
	#[must_use]
	pub fn style(&self, key: &str) -> Option<f32> {
		self.layers.iter().find_map(|layer| match lookup(&layer.style, key)? {
			StyleValue::Number(n) => Some(*n),
			StyleValue::Text(_) => None,
		})
	}

	/// A text style, like a font name or `upper`.
	#[must_use]
	pub fn text(&self, key: &str) -> Option<&str> {
		self.layers.iter().find_map(|layer| match lookup(&layer.style, key)? {
			StyleValue::Text(s) => Some(s.as_str()),
			StyleValue::Number(_) => None,
		})
	}
}

impl Layer {
	fn new(theme: &Theme, palette: &HashMap<String, Color>) -> ZResult<Self> {
		let colors = theme
			.colors
			.iter()
			.map(|(key, value)| {
				let color = match value {
					ColorValue::Literal(color) => *color,
					ColorValue::Reference(name) => {
						let palette_key = name.strip_prefix('$').unwrap_or(name.as_str());
						palette
							.get(palette_key)
							.copied()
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
/// `files.tile.hover`, then `tile.hover`, then `hover`.
fn lookup<'a, T>(map: &'a HashMap<String, T>, key: &str) -> Option<&'a T> {
	let mut rest = key;
	loop {
		if let Some(value) = map.get(rest) {
			return Some(value);
		}
		rest = rest.split_once('.')?.1;
	}
}

/// `[Colors.menu] hover`, `menu.hover` and `"menu.hover"` all become the
/// key `menu.hover`.
fn flatten(table: toml::Table, prefix: &str, out: &mut Vec<(String, toml::Value)>) {
	for (key, value) in table {
		let key = if prefix.is_empty() {
			key
		} else {
			format!("{prefix}.{key}")
		};
		match value {
			toml::Value::Table(inner) => flatten(inner, &key, out),
			value => out.push((key, value)),
		}
	}
}

fn leaves<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<(String, toml::Value)>, D::Error> {
	let mut out = Vec::new();
	flatten(toml::Table::deserialize(deserializer)?, "", &mut out);
	Ok(out)
}

fn flat_colors<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<HashMap<String, ColorValue>, D::Error> {
	leaves(deserializer)?
		.into_iter()
		.map(|(key, value)| {
			let color = ColorValue::deserialize(value)
				.map_err(|error| serde::de::Error::custom(format!("color `{key}`: {error}")))?;
			Ok((key, color))
		})
		.collect()
}

fn flat_style<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<HashMap<String, StyleValue>, D::Error> {
	leaves(deserializer)?
		.into_iter()
		.map(|(key, value)| {
			let value = match value {
				toml::Value::Integer(n) => StyleValue::Number(n as f32),
				toml::Value::Float(f) => StyleValue::Number(f as f32),
				toml::Value::String(s) => StyleValue::Text(s),
				other => {
					return Err(serde::de::Error::custom(format!(
						"style `{key}`: expected a number or a text, got {other}"
					)));
				}
			};
			Ok((key, value))
		})
		.collect()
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

	#[test]
	fn nested_tables_and_text_styles() -> Result<(), Box<dyn std::error::Error>> {
		let theme = Theme::parse(
			"Name = \"T\"\n[Colors.files]\ntile = \"#ffffff\"\n[Style.files.tile]\nfont = \"Mono\"\npadding = 4",
		)?;
		let theme = ResolvedTheme::new(&[theme])?;

		assert!(theme.color("files.tile").is_some(), "nested color");
		assert_eq!(theme.text("files.tile.font"), Some("Mono"), "text style");
		assert_eq!(
			theme.style("big.files.tile.padding"),
			Some(4.0),
			"falls back level by level"
		);
		Ok(())
	}
}
