//! The `RenderPass` trait, `PassDesc` with its slots and parameters, and the
//! `PassRegistry`.
//!
//! Names are `Cow<'static, str>`: the passes of the engine give `&'static`
//! ones, a pass written in a script (plan, section 20) gives its own.

use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

use serde_json::Value;
use zenith_error::ZResult;

use super::exec::{ExecContext, InitContext, PrepareContext};

/// A name in a description: a slot, a parameter, a type of pass.
pub type Name = Cow<'static, str>;

/// What a slot carries.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SlotKind {
	/// A color texture.
	Color,
	/// A depth texture.
	Depth,
	/// Data that prepare made for the view (see [`data`]), by the name of its
	/// kind. The graph only hands it on.
	Data(Name),
	/// A buffer on the GPU (a storage buffer a compute pass fills and the
	/// passes after it read): a resource of the graph, so its place in the
	/// order is known and it comes from the pool.
	Buffer,
}

impl SlotKind {
	pub const fn data(kind: &'static str) -> Self {
		Self::Data(Cow::Borrowed(kind))
	}

	pub const fn is_texture(&self) -> bool {
		matches!(self, Self::Color | Self::Depth)
	}
}

/// The kinds of data the input nodes of the engine give.
pub mod data {
	pub const CAMERA: &str = "camera";
	pub const LIGHTS: &str = "lights";
	pub const ENVIRONMENT: &str = "environment";
	/// The light of the environment, ready for shading.
	pub const ENVIRONMENT_LIGHT: &str = "environment_light";
	pub const MESHES: &str = "meshes";
	pub const SPRITES: &str = "sprites";
	/// The pyramid of the depth of the last frame, for occlusion culling.
	pub const HIZ: &str = "hiz";
	/// The exposure measured from the picture.
	pub const EXPOSURE: &str = "exposure";
	/// The picture so far, sharp and blurred, for what light goes through.
	pub const SCENE_COLOR: &str = "scene_color";
	/// The picture of the last frame, for what looks at it before this one is
	/// drawn.
	pub const LAST_FRAME: &str = "last_frame";
	/// The voxels and the probes with the bounced light.
	pub const LIGHT_FIELD: &str = "light_field";
	/// The decals on the surfaces of the view.
	pub const DECALS: &str = "decals";
	/// The tables of the air around the planet.
	pub const ATMOSPHERE: &str = "atmosphere";
}

/// What a pass does with an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
	Read,
	/// It draws into the texture: a new version of it, which the readers of
	/// the old one must come before.
	Write,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDesc {
	pub name: Name,
	pub kind: SlotKind,
	pub access: Access,
	/// Not linked: the pass gets nothing there and has to do without (a
	/// neutral default). A required input that is not linked drops the pass.
	pub optional: bool,
}

impl InputDesc {
	pub fn read(name: impl Into<Name>, kind: SlotKind) -> Self {
		Self {
			name: name.into(),
			kind,
			access: Access::Read,
			optional: false,
		}
	}

	pub fn write(name: impl Into<Name>, kind: SlotKind) -> Self {
		Self {
			access: Access::Write,
			..Self::read(name, kind)
		}
	}

	#[must_use]
	pub fn optional(self) -> Self {
		Self { optional: true, ..self }
	}
}

/// The format of a texture a pass creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FormatRule {
	Fixed(wgpu::TextureFormat),
	/// Light brighter than white: `Rgba16Float`.
	Hdr,
	/// `Depth32Float`.
	Depth,
	/// The target of the camera itself (a window, a texture), not a texture of
	/// the graph. What the output node takes.
	ViewTarget,
}

impl FormatRule {
	/// The format, given that of the target of the view.
	pub const fn resolve(self, target: wgpu::TextureFormat) -> wgpu::TextureFormat {
		match self {
			Self::Fixed(format) => format,
			Self::Hdr => wgpu::TextureFormat::Rgba16Float,
			Self::Depth => wgpu::TextureFormat::Depth32Float,
			Self::ViewTarget => target,
		}
	}
}

/// The size of a texture a pass creates.
#[derive(Clone, Debug, PartialEq)]
pub enum SizeRule {
	/// A share of the size of the view (1 is the same size).
	///
	/// The setting `render_scale` makes these smaller or bigger, up to the node
	/// that brings the picture to the full size: what a node makes out of a
	/// texture of the [`Full`](Self::Full) size has the full size too.
	View {
		scale: f32,
	},
	/// The size of the view, whatever `render_scale` says.
	Full,
	Absolute(u32, u32),
	/// From a parameter of the pass: an `Int` (a square) or a `Vec2`.
	FromParam(Name),
}

/// A texture a pass creates.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureDesc {
	pub format: FormatRule,
	pub size: SizeRule,
	/// The texture of the last frame stays: the pass reads it with
	/// `history_texture` and writes the new one, and the two swap every frame,
	/// per view. It is not shared with other textures.
	pub history: bool,
	/// Made with the sample count of the MSAA setting, so every pass that draws
	/// into it knows how to set its pipeline up.
	pub msaa: bool,
	/// Made only if a node reads it: what a pass offers on the side (a part of
	/// the thin G-buffer) costs nothing in a graph that does not use it.
	pub lazy: bool,
}

impl TextureDesc {
	/// The target of the camera.
	pub const VIEW_TARGET: Self = Self {
		format: FormatRule::ViewTarget,
		size: SizeRule::View { scale: 1.0 },
		history: false,
		msaa: false,
		lazy: false,
	};
	/// HDR color the size of the view.
	pub const HDR: Self = Self {
		format: FormatRule::Hdr,
		size: SizeRule::View { scale: 1.0 },
		history: false,
		msaa: false,
		lazy: false,
	};
	/// Depth the size of the view.
	pub const DEPTH: Self = Self {
		format: FormatRule::Depth,
		size: SizeRule::View { scale: 1.0 },
		history: false,
		msaa: false,
		lazy: false,
	};

	/// A texture of `format` the size of the view.
	pub const fn view(format: wgpu::TextureFormat) -> Self {
		Self {
			format: FormatRule::Fixed(format),
			size: SizeRule::View { scale: 1.0 },
			history: false,
			msaa: false,
			lazy: false,
		}
	}

	/// The size of the view, whatever the setting `render_scale` says.
	#[must_use]
	pub fn full_size(mut self) -> Self {
		self.size = SizeRule::Full;
		self
	}

	/// Kept for the next frame (see [`history`](Self::history)).
	#[must_use]
	pub const fn with_history(mut self) -> Self {
		self.history = true;
		self
	}

	/// Made with the sample count of the MSAA setting.
	#[must_use]
	pub const fn with_msaa(mut self) -> Self {
		self.msaa = true;
		self
	}

	/// Made only if a node reads it.
	#[must_use]
	pub const fn with_lazy(mut self) -> Self {
		self.lazy = true;
		self
	}
}

/// The size of a buffer a pass creates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BufferSize {
	Bytes(u64),
	/// An `Int` parameter of the pass times `stride` bytes (a count of lights
	/// times the size of a light).
	FromParam {
		name: Name,
		stride: u64,
	},
}

/// A buffer a pass creates: a storage buffer that can also be copied and used
/// for indirect draws and dispatches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BufferDesc {
	pub size: BufferSize,
}

impl BufferDesc {
	/// What every buffer of a graph can be used for.
	pub const USAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
		.union(wgpu::BufferUsages::COPY_SRC)
		.union(wgpu::BufferUsages::COPY_DST)
		.union(wgpu::BufferUsages::INDIRECT);

	pub const fn bytes(bytes: u64) -> Self {
		Self {
			size: BufferSize::Bytes(bytes),
		}
	}
}

/// Where an output comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum OutputSource {
	/// A texture the pass creates (and the graph clears for it).
	Create(TextureDesc),
	/// A buffer the pass creates. Its contents are not cleared: the pass that
	/// creates it writes what the others read.
	CreateBuffer(BufferDesc),
	/// The texture of an input, as the pass left it.
	PassThrough(Name),
	/// The texture of an input if it is linked, as the pass left it; else a new
	/// one (cleared by the graph). The pass can tell which by
	/// [`PrepareContext::is_loaded`].
	PassThroughOr(Name, TextureDesc),
	/// Data the pass publishes in `prepare` ([`PrepareContext::set_data`]).
	Data,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputDesc {
	pub name: Name,
	pub kind: SlotKind,
	pub source: OutputSource,
}

impl OutputDesc {
	pub fn create(name: impl Into<Name>, kind: SlotKind, texture: TextureDesc) -> Self {
		Self {
			name: name.into(),
			kind,
			source: OutputSource::Create(texture),
		}
	}

	pub fn create_buffer(name: impl Into<Name>, buffer: BufferDesc) -> Self {
		Self {
			name: name.into(),
			kind: SlotKind::Buffer,
			source: OutputSource::CreateBuffer(buffer),
		}
	}

	pub fn pass_through(name: impl Into<Name>, kind: SlotKind, input: impl Into<Name>) -> Self {
		Self {
			name: name.into(),
			kind,
			source: OutputSource::PassThrough(input.into()),
		}
	}

	pub fn pass_through_or_create(
		name: impl Into<Name>,
		kind: SlotKind,
		input: impl Into<Name>,
		texture: TextureDesc,
	) -> Self {
		Self {
			name: name.into(),
			kind,
			source: OutputSource::PassThroughOr(input.into(), texture),
		}
	}

	pub fn data(name: impl Into<Name>, kind: &'static str) -> Self {
		Self {
			name: name.into(),
			kind: SlotKind::data(kind),
			source: OutputSource::Data,
		}
	}
}

/// What a pass is, for the color of its node and the menus of the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PassCategory {
	Input,
	Geometry,
	Lighting,
	/// A compute pass: it fills buffers (the light grid, the culling lists) for
	/// the passes that draw.
	Compute,
	Post,
	/// Ends the graph: what it reads is the target of the view. The passes it
	/// does not depend on are dropped.
	Output,
	Debug,
}

/// The type of a parameter: what the editor shows a widget for.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamType {
	Bool,
	Int,
	Float,
	Vec2,
	Vec3,
	Vec4,
	/// Linear RGBA.
	Color,
	Enum(Vec<Name>),
	String,
	/// A list of things that each have these parameters: in the file an array
	/// of objects.
	List(Vec<ParamDesc>),
}

/// An `f32` as the `f64` with the same shortest decimal form, so that
/// `0.097` is written as `0.097` and not as `0.09700000286102295`.
fn short_f64(value: f32) -> f64 {
	value.to_string().parse().unwrap_or_else(|_| f64::from(value))
}

/// The value of a parameter.
#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
	Bool(bool),
	Int(i64),
	Float(f32),
	Vec2([f32; 2]),
	Vec3([f32; 3]),
	Vec4([f32; 4]),
	Color([f32; 4]),
	Enum(String),
	String(String),
	List(Vec<ParamMap>),
}

impl ParamValue {
	/// The value of `json` as a parameter of `ty`; `None` if it is not one.
	pub fn from_json(ty: &ParamType, json: &Value) -> Option<Self> {
		let floats = |n: usize| -> Option<Vec<f32>> {
			let items = json.as_array()?;
			(items.len() == n)
				.then(|| items.iter().map(|item| item.as_f64().map(|v| v as f32)).collect())
				.flatten()
		};
		Some(match ty {
			ParamType::Bool => Self::Bool(json.as_bool()?),
			ParamType::Int => Self::Int(json.as_i64()?),
			ParamType::Float => Self::Float(json.as_f64()? as f32),
			ParamType::Vec2 => Self::Vec2(floats(2)?.try_into().ok()?),
			ParamType::Vec3 => Self::Vec3(floats(3)?.try_into().ok()?),
			ParamType::Vec4 => Self::Vec4(floats(4)?.try_into().ok()?),
			ParamType::Color => Self::Color(floats(4)?.try_into().ok()?),
			ParamType::Enum(variants) => {
				let value = json.as_str()?;
				variants
					.iter()
					.any(|v| v == value)
					.then(|| Self::Enum(value.to_owned()))?
			}
			ParamType::String => Self::String(json.as_str()?.to_owned()),
			ParamType::List(fields) => list_from_json(fields, json, "", &mut Vec::new())?,
		})
	}

	/// The value as the file of a graph holds it.
	pub fn to_json(&self) -> Value {
		match self {
			Self::Bool(value) => Value::Bool(*value),
			Self::Int(value) => Value::from(*value),
			Self::Float(value) => Value::from(short_f64(*value)),
			Self::Vec2(values) => values.iter().map(|&v| short_f64(v)).collect(),
			Self::Vec3(values) => values.iter().map(|&v| short_f64(v)).collect(),
			Self::Vec4(values) | Self::Color(values) => values.iter().map(|&v| short_f64(v)).collect(),
			Self::Enum(value) | Self::String(value) => Value::String(value.clone()),
			Self::List(items) => {
				let object = |item: &ParamMap| {
					let fields = item.values.iter();
					Value::Object(fields.map(|(name, value)| (name.clone(), value.to_json())).collect())
				};
				items.iter().map(object).collect()
			}
		}
	}
}

/// The items of a list; what is wrong in one is put into `warnings`, and is its
/// default. `None`: `json` is not an array of objects.
fn list_from_json(fields: &[ParamDesc], json: &Value, name: &str, warnings: &mut Vec<String>) -> Option<ParamValue> {
	let items = json.as_array()?.iter().enumerate();
	let items = items.map(|(i, item)| {
		Some(ParamMap::of(
			fields,
			item.as_object()?,
			&format!("{name}[{i}]"),
			warnings,
		))
	});
	Some(ParamValue::List(items.collect::<Option<_>>()?))
}

/// A parameter of a pass.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamDesc {
	pub name: Name,
	pub ty: ParamType,
	pub default: ParamValue,
	/// For `Int` and `Float`: a value outside is clamped.
	pub min: Option<f64>,
	pub max: Option<f64>,
	/// For `Int`: only powers of two (a size of a map): a value in between is
	/// moved to the nearest one, and the editor steps through them.
	pub power_of_two: bool,
	pub tooltip: Name,
}

impl ParamDesc {
	fn new(name: impl Into<Name>, ty: ParamType, default: ParamValue) -> Self {
		Self {
			name: name.into(),
			ty,
			default,
			min: None,
			max: None,
			power_of_two: false,
			tooltip: Cow::Borrowed(""),
		}
	}

	pub fn bool(name: impl Into<Name>, default: bool) -> Self {
		Self::new(name, ParamType::Bool, ParamValue::Bool(default))
	}

	pub fn int(name: impl Into<Name>, default: i64) -> Self {
		Self::new(name, ParamType::Int, ParamValue::Int(default))
	}

	pub fn float(name: impl Into<Name>, default: f32) -> Self {
		Self::new(name, ParamType::Float, ParamValue::Float(default))
	}

	pub fn vec2(name: impl Into<Name>, default: [f32; 2]) -> Self {
		Self::new(name, ParamType::Vec2, ParamValue::Vec2(default))
	}

	pub fn vec3(name: impl Into<Name>, default: [f32; 3]) -> Self {
		Self::new(name, ParamType::Vec3, ParamValue::Vec3(default))
	}

	pub fn vec4(name: impl Into<Name>, default: [f32; 4]) -> Self {
		Self::new(name, ParamType::Vec4, ParamValue::Vec4(default))
	}

	pub fn color(name: impl Into<Name>, default: [f32; 4]) -> Self {
		Self::new(name, ParamType::Color, ParamValue::Color(default))
	}

	pub fn string(name: impl Into<Name>, default: impl Into<String>) -> Self {
		Self::new(name, ParamType::String, ParamValue::String(default.into()))
	}

	/// A list of things with the parameters `fields`; `default` is written as
	/// in the file of a graph.
	pub fn list(name: impl Into<Name>, fields: Vec<Self>, default: &Value) -> Self {
		let ty = ParamType::List(fields);
		let default = ParamValue::from_json(&ty, default).unwrap_or_else(|| ParamValue::List(Vec::new()));
		Self::new(name, ty, default)
	}

	/// One of `variants`; `default` must be one of them.
	pub fn enumeration(name: impl Into<Name>, variants: &[&'static str], default: &str) -> Self {
		Self::new(
			name,
			ParamType::Enum(variants.iter().map(|&v| Cow::Borrowed(v)).collect()),
			ParamValue::Enum(default.to_owned()),
		)
	}

	#[must_use]
	#[allow(clippy::missing_const_for_fn)] // its destructor cannot run at compile time
	pub fn range(self, min: f64, max: f64) -> Self {
		Self {
			min: Some(min),
			max: Some(max),
			..self
		}
	}

	#[must_use]
	pub fn tooltip(self, tooltip: impl Into<Name>) -> Self {
		Self {
			tooltip: tooltip.into(),
			..self
		}
	}

	/// An `Int` that is a power of two (512, 1024, 2048): the editor steps
	/// through them, and any other value is moved to the nearest one.
	#[must_use]
	pub const fn power_of_two(mut self) -> Self {
		self.power_of_two = true;
		self
	}

	/// `value` moved into the range (and, for a power of two, to the nearest
	/// one).
	pub fn clamp(&self, value: ParamValue) -> ParamValue {
		let (min, max) = (self.min.unwrap_or(f64::MIN), self.max.unwrap_or(f64::MAX));
		match value {
			ParamValue::Int(v) if self.power_of_two => {
				let v = v.clamp(min.max(1.0) as i64, max.min(i64::MAX as f64) as i64);
				ParamValue::Int(nearest_power_of_two(v))
			}
			ParamValue::Int(v) => ParamValue::Int((v as f64).clamp(min, max) as i64),
			ParamValue::Float(v) => ParamValue::Float(f64::from(v).clamp(min, max) as f32),
			other => other,
		}
	}
}

/// The power of two nearest to `value` (at least 1); the smaller one when
/// both are as near.
const fn nearest_power_of_two(value: i64) -> i64 {
	let value = if value < 1 { 1 } else { value };
	let Some(above) = value.cast_unsigned().checked_next_power_of_two() else {
		return 1 << 62;
	};
	let above = above.cast_signed();
	let below = if above == value { above } else { above / 2 };
	if value - below <= above - value { below } else { above }
}

/// The parameters of a node: every parameter of its pass, with a value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParamMap {
	values: BTreeMap<String, ParamValue>,
}

impl ParamMap {
	/// The values of `json` for the parameters of `desc`; a parameter that is
	/// not there is its default. What is wrong (a value of another type, a
	/// parameter the pass does not have) is said in the returned warnings.
	pub fn resolve(desc: &PassDesc, json: &serde_json::Map<String, Value>) -> (Self, Vec<String>) {
		let mut warnings = Vec::new();
		let values = Self::of(&desc.params, json, &desc.type_name, &mut warnings);
		(values, warnings)
	}

	/// The values of `json` for `params`; `owner` is who has them, for the
	/// warnings.
	fn of(
		params: &[ParamDesc],
		json: &serde_json::Map<String, Value>,
		owner: &str,
		warnings: &mut Vec<String>,
	) -> Self {
		let mut values = BTreeMap::new();
		for param in params {
			let value = json.get(param.name.as_ref()).map_or_else(
				|| param.default.clone(),
				|json| {
					let value = if let ParamType::List(fields) = &param.ty {
						list_from_json(fields, json, &param.name, warnings)
					} else {
						ParamValue::from_json(&param.ty, json).map(|value| param.clamp(value))
					};
					value.unwrap_or_else(|| {
						let wanted = match &param.ty {
							ParamType::List(_) => "list of objects".to_owned(),
							ty => format!("{ty:?}"),
						};
						warnings.push(format!(
							"{owner}: the parameter {:?} is {json}, not a {wanted}: the default is used",
							param.name
						));
						param.default.clone()
					})
				},
			);
			values.insert(param.name.to_string(), value);
		}
		for name in json.keys() {
			if !params.iter().any(|param| param.name == *name) {
				warnings.push(format!("{owner} has no parameter {name:?}"));
			}
		}
		Self { values }
	}

	pub fn get(&self, name: &str) -> Option<&ParamValue> {
		self.values.get(name)
	}

	pub fn bool(&self, name: &str) -> Option<bool> {
		match self.get(name)? {
			ParamValue::Bool(value) => Some(*value),
			_ => None,
		}
	}

	pub fn int(&self, name: &str) -> Option<i64> {
		match self.get(name)? {
			ParamValue::Int(value) => Some(*value),
			_ => None,
		}
	}

	pub fn float(&self, name: &str) -> Option<f32> {
		match self.get(name)? {
			ParamValue::Float(value) => Some(*value),
			_ => None,
		}
	}

	pub fn vec2(&self, name: &str) -> Option<[f32; 2]> {
		match self.get(name)? {
			ParamValue::Vec2(value) => Some(*value),
			_ => None,
		}
	}

	/// A `Vec4` or a `Color`.
	pub fn vec4(&self, name: &str) -> Option<[f32; 4]> {
		match self.get(name)? {
			ParamValue::Vec4(value) | ParamValue::Color(value) => Some(*value),
			_ => None,
		}
	}

	/// An `Enum` or a `String`.
	/// The things in a list.
	pub fn list(&self, name: &str) -> Option<&[Self]> {
		match self.get(name)? {
			ParamValue::List(items) => Some(items),
			_ => None,
		}
	}

	pub fn str(&self, name: &str) -> Option<&str> {
		match self.get(name)? {
			ParamValue::Enum(value) | ParamValue::String(value) => Some(value),
			_ => None,
		}
	}

	/// Sets a value (the editor, a script). It is not checked against the
	/// description.
	pub fn set(&mut self, name: impl Into<String>, value: ParamValue) {
		self.values.insert(name.into(), value);
	}
}

/// What a type of pass is: kept in the [`PassRegistry`], so the editor needs
/// no instance of it.
#[derive(Clone, Debug, PartialEq)]
pub struct PassDesc {
	/// The key in the file of a graph (`zenith.opaque`): never renamed.
	pub type_name: Name,
	pub display_name: Name,
	pub category: PassCategory,
	pub inputs: Vec<InputDesc>,
	pub outputs: Vec<OutputDesc>,
	pub params: Vec<ParamDesc>,
	pub tooltip: Name,
	/// Its outputs are the frame context: every pass of the graph reads them by
	/// the name of the slot without a link (see [`PassDesc::frame_provider`]).
	pub frame_provider: bool,
}

impl PassDesc {
	/// Makes the outputs of this pass the frame context: the camera, the lights
	/// and the environment of the view. Every pass of the graph reads them by
	/// the name of the slot (`ctx.data("camera")`) with no link, so the graph
	/// shows only what really flows between passes. A graph that has no node of
	/// this type gets one with the default parameters; a node of the graph
	/// takes the place of that one, with its parameters.
	#[must_use]
	pub const fn frame_provider(mut self) -> Self {
		self.frame_provider = true;
		self
	}

	/// A pass with no slots and no parameters yet.
	pub fn new(type_name: impl Into<Name>, display_name: impl Into<Name>, category: PassCategory) -> Self {
		Self {
			type_name: type_name.into(),
			display_name: display_name.into(),
			category,
			inputs: Vec::new(),
			outputs: Vec::new(),
			params: Vec::new(),
			tooltip: Cow::Borrowed(""),
			frame_provider: false,
		}
	}

	#[must_use]
	pub fn input(mut self, input: InputDesc) -> Self {
		self.inputs.push(input);
		self
	}

	#[must_use]
	pub fn output(mut self, output: OutputDesc) -> Self {
		self.outputs.push(output);
		self
	}

	#[must_use]
	pub fn param(mut self, param: ParamDesc) -> Self {
		self.params.push(param);
		self
	}

	pub fn input_named(&self, name: &str) -> Option<&InputDesc> {
		self.inputs.iter().find(|input| input.name == name)
	}

	pub fn output_named(&self, name: &str) -> Option<&OutputDesc> {
		self.outputs.iter().find(|output| output.name == name)
	}

	pub fn param_named(&self, name: &str) -> Option<&ParamDesc> {
		self.params.iter().find(|param| param.name == name)
	}
}

/// What `prepare` decides for this view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PassAction {
	Run,
	/// Nothing to do (an empty list). A texture the pass creates is cleared
	/// by the graph, so what comes after reads a clean one.
	Skip,
}

/// A pass of the render graph.
///
/// One instance serves every view of its graph in a frame: what belongs to a
/// view goes in [`PrepareContext::view_state`], not in the fields.
pub trait RenderPass: Send + Sync + 'static {
	/// What the type is.
	fn describe() -> PassDesc
	where
		Self: Sized;

	/// The parameters, on creation and on every edit in the editor.
	///
	/// # Errors
	/// Values the pass cannot work with: the graph does not compile.
	fn set_params(&mut self, params: &ParamMap) -> ZResult<()> {
		let _ = params;
		Ok(())
	}

	/// Once, before the first frame of a compiled graph: layouts, shaders.
	///
	/// # Errors
	/// The pass cannot work: it is left out of every frame, with an error in
	/// the log.
	fn init(&mut self, ctx: &mut InitContext<'_>) -> ZResult<()> {
		let _ = ctx;
		Ok(())
	}

	/// Every frame for every view, before `exec`: ask for pipelines, update
	/// buffers of its own, publish data.
	fn prepare(&mut self, ctx: &mut PrepareContext<'_>) -> PassAction {
		let _ = ctx;
		PassAction::Run
	}

	/// Records commands, and nothing else: no resource is made here.
	///
	/// # Errors
	/// The pass could not draw: the error is logged once and the frame goes
	/// on.
	fn exec(&self, ctx: &mut ExecContext<'_>) -> ZResult<()>;
}

/// Makes a new instance of a pass.
pub type PassFactory = Arc<dyn Fn() -> Box<dyn RenderPass> + Send + Sync>;

/// The types of passes a graph can use, by `type_name`. The engine registers
/// its own; the editor and the scripts add theirs.
#[derive(Clone, Default)]
pub struct PassRegistry {
	passes: BTreeMap<Name, (Arc<PassDesc>, PassFactory)>,
}

impl PassRegistry {
	pub fn new() -> Self {
		Self::default()
	}

	/// Registers `P`. A type of the same name is replaced.
	pub fn register<P: RenderPass + Default>(&mut self) {
		self.register_with(P::describe(), Arc::new(|| Box::new(P::default())));
	}

	/// Registers a pass described at run time (a script). A type of the same
	/// name is replaced.
	pub fn register_with(&mut self, desc: PassDesc, factory: PassFactory) {
		if self.passes.contains_key(&desc.type_name) {
			zenith_log::info!("The pass {} is registered again: the new one is used", desc.type_name);
		}
		self.passes.insert(desc.type_name.clone(), (Arc::new(desc), factory));
	}

	pub fn get(&self, type_name: &str) -> Option<&Arc<PassDesc>> {
		self.passes.get(type_name).map(|(desc, _)| desc)
	}

	/// A new instance of `type_name`.
	pub fn make(&self, type_name: &str) -> Option<Box<dyn RenderPass>> {
		self.passes.get(type_name).map(|(_, factory)| factory())
	}

	/// Every type, by name.
	pub fn iter(&self) -> impl Iterator<Item = &PassDesc> {
		self.passes.values().map(|(desc, _)| desc.as_ref())
	}

	pub fn len(&self) -> usize {
		self.passes.len()
	}

	pub fn is_empty(&self) -> bool {
		self.passes.is_empty()
	}
}

impl std::fmt::Debug for PassRegistry {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_list().entries(self.passes.keys()).finish()
	}
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	fn desc() -> PassDesc {
		PassDesc::new("test.tonemap", "Tonemap", PassCategory::Post)
			.param(ParamDesc::float("exposure", 1.0).range(0.0, 10.0))
			.param(ParamDesc::enumeration("operator", &["aces", "reinhard"], "aces"))
			.param(ParamDesc::color("tint", [1.0; 4]))
	}

	fn object(json: &Value) -> serde_json::Map<String, Value> {
		json.as_object().cloned().unwrap_or_default()
	}

	#[test]
	fn parameters_come_from_json_with_defaults_and_ranges() {
		let json = json!({ "exposure": 40, "operator": "reinhard" });
		let (params, warnings) = ParamMap::resolve(&desc(), &object(&json));
		assert_eq!(warnings, Vec::<String>::new());
		assert_eq!(params.float("exposure"), Some(10.0), "clamped");
		assert_eq!(params.str("operator"), Some("reinhard"));
		assert_eq!(params.vec4("tint"), Some([1.0; 4]), "the default");
	}

	#[test]
	fn a_wrong_parameter_is_its_default_and_a_warning() {
		let json = json!({ "operator": "filmic", "tint": [1, 0], "shiny": true });
		let (params, warnings) = ParamMap::resolve(&desc(), &object(&json));
		assert_eq!(params.str("operator"), Some("aces"));
		assert_eq!(params.vec4("tint"), Some([1.0; 4]));
		assert_eq!(warnings.len(), 3, "{warnings:?}");
	}

	#[test]
	fn a_list_has_things_with_parameters_of_their_own() {
		let fields = vec![
			ParamDesc::float("size", 1.0).range(0.0, 2.0),
			ParamDesc::enumeration("type", &["circle", "ring"], "circle"),
		];
		let desc = PassDesc::new("test.shapes", "Shapes", PassCategory::Post).param(ParamDesc::list(
			"shapes",
			fields,
			&json!([{ "type": "ring" }]),
		));
		let read = |json: Value| ParamMap::resolve(&desc, &object(&json));
		let (params, warnings) = read(json!({}));
		assert_eq!(warnings, Vec::<String>::new());
		let shapes = params.list("shapes").unwrap_or_default();
		assert_eq!(shapes.len(), 1);
		assert_eq!(shapes[0].str("type"), Some("ring"));

		let (params, warnings) = read(json!({ "shapes": [{ "size": 5 }, { "type": "star", "far": 1 }] }));
		let shapes = params.list("shapes").unwrap_or_default();
		assert_eq!(shapes.len(), 2);
		assert_eq!(shapes[0].float("size"), Some(2.0), "clamped");
		assert_eq!(shapes[1].str("type"), Some("circle"), "the default");
		assert_eq!(warnings.len(), 2, "{warnings:?}");
		assert!(warnings.iter().all(|text| text.contains("shapes[1]")), "{warnings:?}");
		// As the file has it, and back.
		let value = params.get("shapes").cloned().unwrap_or(ParamValue::Bool(false));
		let ty = &desc.params[0].ty;
		assert_eq!(ParamValue::from_json(ty, &value.to_json()), Some(value));

		let (params, warnings) = read(json!({ "shapes": 3 }));
		assert_eq!(params.list("shapes").map(<[_]>::len), Some(1), "the default");
		assert_eq!(warnings.len(), 1);
	}

	#[test]
	fn a_power_of_two_is_moved_to_the_nearest_one() {
		let size = ParamDesc::int("size", 2048).range(256.0, 8192.0).power_of_two();
		for (given, kept) in [
			(1618, 2048),
			(1500, 1024),
			(1536, 1024),
			(2048, 2048),
			(10, 256),
			(100_000, 8192),
			(-5, 256),
		] {
			assert_eq!(size.clamp(ParamValue::Int(given)), ParamValue::Int(kept), "{given}");
		}
	}

	#[test]
	fn a_float_is_written_the_short_way() {
		assert_eq!(ParamValue::Float(0.097).to_json().to_string(), "0.097");
		assert_eq!(ParamValue::Float(75.59).to_json().to_string(), "75.59");
		assert_eq!(ParamValue::Vec2([0.1, 2.5]).to_json().to_string(), "[0.1,2.5]");
	}

	#[test]
	fn a_value_goes_to_json_and_back() {
		for (ty, value) in [
			(ParamType::Bool, ParamValue::Bool(true)),
			(ParamType::Int, ParamValue::Int(-3)),
			(ParamType::Float, ParamValue::Float(0.5)),
			(ParamType::Vec3, ParamValue::Vec3([1.0, 2.0, 3.0])),
			(ParamType::Color, ParamValue::Color([0.25; 4])),
			(ParamType::String, ParamValue::String("x".into())),
		] {
			assert_eq!(ParamValue::from_json(&ty, &value.to_json()), Some(value));
		}
	}
}
