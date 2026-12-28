//! What the editor (and the command line) does with assets: importing them,
//! copying, moving, replacing a source, giving a file an id of its own. Each
//! keeps the registry up to date.
//!
//! The sources come from the computer (`std::path::Path`); the assets go into
//! the project (`ZPath`).

use std::{collections::HashMap, path::Path};

use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::{EntryKind, Project, ZPath};

use super::{
	AssetId, AssetKind, AssetRegistry, container,
	import::{
		gltf,
		image::{self, Channel, Filter, TextureImport, TextureUsage, Wrap},
		mesh::{self, ModelImport},
		obj, split,
	},
	json::{self, Anisotropy, BlendMode, ClearCoat, Cloth, MaterialData, Transmission, UvTransform, VertexColors},
	refuse_lfs_pointer,
	registry::read_id,
};

/// An asset an operation made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
	pub id: AssetId,
	pub kind: AssetKind,
	pub path: ZPath,
}

/// The nits of a glTF material that glows with a strength of 1. The format says
/// it is one nit, but the programs that write it mean "as bright as a screen".
const GLOW_OF_ONE: f32 = 1000.0;

fn file_name(source: &Path) -> ZResult<&str> {
	source
		.file_name()
		.and_then(|name| name.to_str())
		.ok_or_else(|| ZenithError::InvalidAsset(format!("{} has no usable file name", source.display())))
}

/// The name of a file without its extension, and its extension.
fn split_name(name: &str) -> (&str, &str) {
	name.rsplit_once('.').unwrap_or((name, ""))
}

fn read_source(source: &Path) -> ZResult<Vec<u8>> {
	let bytes = std::fs::read(source).map_err(|e| ZenithError::Other(format!("{}: {e}", source.display())))?;
	refuse_lfs_pointer(&bytes, &source.display())?;
	Ok(bytes)
}

/// `folder/<stem>.<extension of kind>`.
fn destination(folder: &ZPath, stem: &str, kind: AssetKind) -> ZResult<ZPath> {
	folder.join(&format!("{stem}.{}", kind.extension()))
}

fn already_exists(path: &ZPath) -> ZenithError {
	ZenithError::ProjectAlreadyExists(format!("{path}: replace its source, or remove it first"))
}

/// Imports a picture into `folder` as `<name>.zenithtexture`. `usage` is
/// guessed from the name when it is `None` (`normal` in it, an `.hdr`).
///
/// # Errors
/// `ProjectAlreadyExists` if the texture is already there, `ImageDecodeFailed`
/// for a file that is not a picture, or an error of reading or writing.
pub fn import_texture(
	project: &Project,
	registry: &mut AssetRegistry,
	source: &Path,
	folder: &ZPath,
	usage: Option<TextureUsage>,
) -> ZResult<Imported> {
	let name = file_name(source)?;
	let (stem, extension) = split_name(name);
	let path = destination(folder, stem, AssetKind::Texture)?;
	if project.exists(&path)? {
		return Err(already_exists(&path));
	}
	let bytes = read_source(source)?;
	let settings = TextureImport::for_usage(usage.unwrap_or_else(|| TextureUsage::guess(name)), extension);
	Writes::new(project).texture(registry, path, &bytes, &settings)
}

/// The pictures of an ORM texture, each on its own: gray, or with what it says
/// in its red.
#[derive(Clone, Copy, Debug, Default)]
pub struct OrmSources<'a> {
	pub occlusion: Option<&'a Path>,
	pub roughness: Option<&'a Path>,
	pub metallic: Option<&'a Path>,
}

/// Packs up to three pictures into one texture for
/// [`MaterialData::orm_texture`]: `<folder>/<name>.zenithtexture`.
///
/// The occlusion goes into red, the roughness into green, the metallic into
/// blue. What is missing is white, so the number of the material counts alone
/// there.
///
/// # Errors
/// As [`import_texture`]; `ImageDecodeFailed` if there is no picture at all.
pub fn import_orm(
	project: &Project,
	registry: &mut AssetRegistry,
	sources: OrmSources<'_>,
	folder: &ZPath,
	name: &str,
) -> ZResult<Imported> {
	let path = destination(folder, name, AssetKind::Texture)?;
	if project.exists(&path)? {
		return Err(already_exists(&path));
	}
	let read = |source: Option<&Path>| source.map(read_source).transpose();
	let bytes = [
		read(sources.occlusion)?,
		read(sources.roughness)?,
		read(sources.metallic)?,
	];
	let packed = image::pack(
		bytes
			.each_ref()
			.map(|bytes| bytes.as_deref().map(|source| Channel { source, channel: 0 })),
	)?;
	let settings = TextureImport::for_usage(TextureUsage::Data, "png");
	Writes::new(project).texture(registry, path, &packed, &settings)
}

/// How the texture at `path` is read.
///
/// # Errors
/// `InvalidAsset` if it is not a texture, or an error of the project.
pub fn texture_settings(project: &Project, path: &ZPath) -> ZResult<TextureImport> {
	Ok(container::read(&project.read_bytes(path)?, AssetKind::Texture)?.settings)
}

/// Changes how the texture at `path` is read; its id and its picture stay. (Its
/// `source_format` is that of the picture, whatever `settings` says.)
///
/// # Errors
/// As [`texture_settings`].
pub fn set_texture_settings(project: &Project, path: &ZPath, settings: &TextureImport) -> ZResult<()> {
	let texture: container::Container<TextureImport> = container::read(&project.read_bytes(path)?, AssetKind::Texture)?;
	let settings = TextureImport {
		source_format: texture.settings.source_format,
		..settings.clone()
	};
	project.write(
		path,
		&container::write(AssetKind::Texture, texture.id, &settings, &texture.source)?,
	)
}

/// The asset of `kind` at `path`, if one is already there. A file that is
/// there but cannot be used is an error: it is not written over.
fn existing(project: &Project, path: &ZPath, kind: AssetKind) -> ZResult<Option<Imported>> {
	if !project.exists(path)? {
		return Ok(None);
	}
	let id = read_id(project, path, kind).map_err(|e| {
		ZenithError::InvalidAsset(format!(
			"{path} is there but cannot be used ({e}): fix it or remove it first"
		))
	})?;
	Ok(Some(Imported {
		id,
		kind,
		path: path.clone(),
	}))
}

/// The files one import writes, so that a failed import takes them back: a
/// model that comes in half (some textures, no model) is worse than none.
struct Writes<'a> {
	project: &'a Project,
	written: Vec<ZPath>,
}

impl<'a> Writes<'a> {
	const fn new(project: &'a Project) -> Self {
		Self {
			project,
			written: Vec::new(),
		}
	}

	fn write(
		&mut self,
		registry: &mut AssetRegistry,
		path: ZPath,
		kind: AssetKind,
		id: AssetId,
		bytes: &[u8],
	) -> ZResult<Imported> {
		self.project.write(&path, bytes)?;
		self.written.push(path.clone());
		registry.insert(path.clone(), kind, id);
		Ok(Imported { id, kind, path })
	}

	/// A texture asset of the picture `bytes` at `path`.
	fn texture(
		&mut self,
		registry: &mut AssetRegistry,
		path: ZPath,
		bytes: &[u8],
		settings: &TextureImport,
	) -> ZResult<Imported> {
		image::check(bytes)?;
		let id = AssetId::generate()?;
		let file = container::write(AssetKind::Texture, id, settings, bytes)?;
		self.write(registry, path, AssetKind::Texture, id, &file)
	}

	/// The material named `name` in `folder` if it is already there, otherwise
	/// a new one: `make` fills it in.
	fn material(
		&mut self,
		registry: &mut AssetRegistry,
		folder: &ZPath,
		name: &str,
		fallback: &str,
		make: impl FnOnce(MaterialData) -> MaterialData,
	) -> ZResult<Imported> {
		let path = destination(folder, name, AssetKind::Material)
			.or_else(|_| destination(folder, fallback, AssetKind::Material))?;
		if let Some(imported) = existing(self.project, &path, AssetKind::Material)? {
			return Ok(imported);
		}
		let data = make(MaterialData::new(AssetId::generate()?));
		self.write(
			registry,
			path,
			AssetKind::Material,
			data.uuid,
			data.to_text()?.as_bytes(),
		)
	}

	/// The model asset at `path`.
	fn model(
		&mut self,
		registry: &mut AssetRegistry,
		path: ZPath,
		settings: &ModelImport,
		source: &[u8],
	) -> ZResult<Imported> {
		let id = AssetId::generate()?;
		let file = container::write(AssetKind::Model, id, settings, source)?;
		self.write(registry, path, AssetKind::Model, id, &file)
	}

	/// Takes back what was written: the files go to the trash of the project
	/// (nothing of a project is deleted for good), and out of the registry.
	fn undo(self, registry: &mut AssetRegistry) {
		for path in self.written.iter().rev() {
			if let Err(e) = self.project.remove(path) {
				zenith_log::warn!("{path} was made by an import that failed, and cannot be taken back: {e}");
			}
			registry.forget(path);
		}
	}
}

/// Imports a model into `folder`, with its materials and textures: an `.obj`
/// (and its `.mtl`), a `.gltf` or a `.glb`.
///
/// The pictures it names become `.zenithtexture`s, its materials
/// `.zenithmaterial`s, and the model a `.zenithmodel` whose meshes refer to
/// them. A texture or a material that is already in `folder` (another model of
/// the same set) is used as it is. A `.gltf` is kept as a `.glb`, so the model
/// is one file.
///
/// The model is read before anything is written, and if a texture or a
/// material fails, what was written for it goes to the trash: an import makes
/// all of it or nothing.
///
/// Returns what was made or used: the textures, the materials, the model last.
///
/// # Errors
/// `ProjectAlreadyExists` if the model is already there, `InvalidAsset` for a
/// model that cannot be read or a file in the way that is not an asset,
/// `ImageDecodeFailed` for a texture that is not a picture, or an error of
/// reading or writing.
pub fn import_model(
	project: &Project,
	registry: &mut AssetRegistry,
	source: &Path,
	folder: &ZPath,
) -> ZResult<Vec<Imported>> {
	let (stem, extension) = split_name(file_name(source)?);
	let model_path = destination(folder, stem, AssetKind::Model)?;
	if project.exists(&model_path)? {
		return Err(already_exists(&model_path));
	}
	let beside = source.parent().map_or_default(Path::to_path_buf);
	let mut writes = Writes::new(project);
	let result = match extension.to_ascii_lowercase().as_str() {
		"obj" => import_obj(&mut writes, registry, source, &beside, folder, model_path),
		"gltf" | "glb" => import_gltf(&mut writes, registry, source, &beside, folder, model_path),
		_ => Err(ZenithError::InvalidAsset(format!(
			"{}: a model is an .obj, a .gltf or a .glb",
			source.display()
		))),
	};
	if result.is_err() {
		writes.undo(registry);
	}
	result
}

fn tell_if_large(source: &Path, positions: impl Iterator<Item = [f32; 3]>) {
	if let Some(reach) = split::too_far(positions) {
		zenith_log::info!(
			"{}: a part of it is {reach:.0} m from its origin; it is cut into parts with origins of their own when it \
			 is loaded, so it does not shake up close",
			source.display()
		);
	}
}

fn import_obj(
	writes: &mut Writes<'_>,
	registry: &mut AssetRegistry,
	source: &Path,
	beside: &Path,
	folder: &ZPath,
	model_path: ZPath,
) -> ZResult<Vec<Imported>> {
	let (stem, _) = split_name(file_name(source)?);
	let bytes = read_source(source)?;
	let (models, materials) = obj::read_obj(&bytes, |mtl| tobj::load_mtl(beside.join(mtl)))?;
	let materials = materials.unwrap_or_else(|e| {
		zenith_log::warn!("{}: its materials are not imported: {e}", source.display());
		Vec::new()
	});

	let mut made = Vec::new();
	let mut textures = Textures {
		folder,
		beside,
		ids: HashMap::new(),
		claimed: HashMap::new(),
	};

	let mut material_ids = Vec::new();
	for (at, material) in materials.iter().enumerate() {
		let base_color_texture = textures.get(
			writes,
			registry,
			material.diffuse_texture.as_deref(),
			TextureUsage::Color,
			&mut made,
		)?;
		let normal_texture = textures.get(
			writes,
			registry,
			material.normal_texture.as_deref(),
			TextureUsage::Normal,
			&mut made,
		)?;
		let fallback = format!("{stem}-{at}");
		let name = if material.name.is_empty() {
			&fallback
		} else {
			&material.name
		};
		// The PBR lines that exporters add to an `.mtl`.
		let beside = textures.beside;
		let line = |key: &str| {
			let file = mtl_file(material.unknown_param.get(key)?);
			let found = beside.join(file).is_file();
			if !found {
				zenith_log::warn!("{stem}: the {key} of the material {name} is not there and is left out: {file}");
			}
			found.then_some(file)
		};
		let orm_texture = textures.orm(writes, registry, line("map_Pr"), line("map_Pm"), name, &mut made)?;
		let emissive_texture = textures.get(writes, registry, line("map_Ke"), TextureUsage::Color, &mut made)?;
		let number = |key: &str| {
			let value = material.unknown_param.get(key)?;
			value.trim().parse::<f32>().ok()
		};
		// Next to a map some exporters write a 0, which would put it out.
		let of_map = |map: Option<AssetId>, value: f32| {
			if map.is_some() && value <= 0.0 { 1.0 } else { value }
		};
		let (rough_map, metal_map) = (line("map_Pr").and(orm_texture), line("map_Pm").and(orm_texture));
		let emissive = material.emissive.unwrap_or_default();
		let dark = emissive.iter().all(|value| *value <= 0.0);
		let painted = models
			.iter()
			.any(|model| model.mesh.material_id == Some(at) && !model.mesh.vertex_color.is_empty());
		let imported = writes.material(registry, folder, name, &fallback, |data| {
			let [r, g, b] = material.diffuse.unwrap_or([1.0; 3]);
			MaterialData {
				base_color: [r, g, b, material.dissolve.unwrap_or(1.0)],
				base_color_texture,
				normal_texture,
				roughness: of_map(
					rough_map,
					number("Pr").unwrap_or_else(|| if rough_map.is_some() { 1.0 } else { data.roughness }),
				),
				metallic: of_map(metal_map, number("Pm").unwrap_or(0.0)),
				orm_texture,
				emissive: if dark && emissive_texture.is_some() {
					[1.0; 3]
				} else {
					emissive
				},
				emissive_texture,
				vertex_colors: if painted {
					VertexColors::Multiply
				} else {
					VertexColors::Unused
				},
				..data
			}
		})?;
		material_ids.push(imported.id);
		made.push(imported);
	}

	let settings = ModelImport {
		mesh_materials: models
			.iter()
			.map(|model| model.mesh.material_id.and_then(|at| material_ids.get(at).copied()))
			.collect(),
		..ModelImport::for_format("obj")
	};
	tell_if_large(
		source,
		models
			.iter()
			.flat_map(|model| model.mesh.positions.as_chunks::<3>().0.iter().copied()),
	);
	made.push(writes.model(registry, model_path, &settings, &bytes)?);
	Ok(made)
}

fn import_gltf(
	writes: &mut Writes<'_>,
	registry: &mut AssetRegistry,
	source: &Path,
	beside: &Path,
	folder: &ZPath,
	model_path: ZPath,
) -> ZResult<Vec<Imported>> {
	let (stem, _) = split_name(file_name(source)?);
	let model = gltf::read(&read_source(source)?, beside)?;
	// The meshes are read first: a model that cannot be drawn makes nothing.
	let glb = gltf::to_glb(&model)?;
	let settings = ModelImport::for_format("glb");
	let (meshes, mesh_materials) = gltf::submeshes(&glb, &settings)?;

	let mut made = Vec::new();
	let mut textures = GltfTextures {
		folder,
		stem,
		beside,
		model: &model,
		ids: HashMap::new(),
		packed: HashMap::new(),
		claimed: HashMap::new(),
	};
	let mut material_ids = Vec::new();
	for material in model.document.materials() {
		let pbr = material.pbr_metallic_roughness();
		let base_color_texture = textures.get(
			writes,
			registry,
			pbr.base_color_texture().map(|info| info.texture()),
			TextureUsage::Color,
			&mut made,
		)?;
		let normal_texture = textures.get(
			writes,
			registry,
			material.normal_texture().map(|info| info.texture()),
			TextureUsage::Normal,
			&mut made,
		)?;
		let (orm_texture, occlusion_strength) = textures.orm(writes, registry, &material, &mut made)?;
		let emissive_texture = textures.get(
			writes,
			registry,
			material.emissive_texture().map(|info| info.texture()),
			TextureUsage::Color,
			&mut made,
		)?;
		let painted = model.document.meshes().any(|mesh| {
			mesh.primitives().any(|primitive| {
				primitive.material().index() == material.index()
					&& primitive.get(&::gltf::Semantic::Colors(0)).is_some()
			})
		});
		let fallback = format!("{stem}-{}", material.index().unwrap_or_default());
		let uv = gltf_uv(stem, &material);
		let imported = writes.material(
			registry,
			folder,
			material.name().unwrap_or(&fallback),
			&fallback,
			|data| MaterialData {
				base_color: pbr.base_color_factor(),
				base_color_texture,
				normal_texture,
				normal_scale: material.normal_texture().map_or(1.0, |info| info.scale()),
				metallic: pbr.metallic_factor(),
				roughness: pbr.roughness_factor(),
				orm_texture,
				occlusion_strength,
				emissive: material.emissive_factor(),
				emissive_intensity: material.emissive_strength().unwrap_or(1.0) * GLOW_OF_ONE,
				emissive_texture,
				ior: material.ior().unwrap_or(1.5),
				specular: material.specular().map_or(1.0, |specular| specular.specular_factor()),
				clear_coat: gltf_coat(stem, &material),
				anisotropy: gltf_anisotropy(stem, &material, uv),
				cloth: gltf_cloth(stem, &material),
				transmission: gltf_transmission(stem, &material),
				uv,
				vertex_colors: if painted {
					VertexColors::Multiply
				} else {
					VertexColors::Unused
				},
				blend: match material.alpha_mode() {
					::gltf::material::AlphaMode::Opaque => BlendMode::Opaque,
					::gltf::material::AlphaMode::Mask => BlendMode::Mask,
					::gltf::material::AlphaMode::Blend => BlendMode::Blend,
				},
				alpha_cutoff: material.alpha_cutoff().unwrap_or(data.alpha_cutoff),
				double_sided: material.double_sided(),
				..data
			},
		)?;
		material_ids.push(imported.id);
		made.push(imported);
	}

	let settings = ModelImport {
		mesh_materials: mesh_materials
			.iter()
			.map(|material| material.and_then(|at| material_ids.get(at).copied()))
			.collect(),
		..settings
	};
	tell_if_large(
		source,
		meshes
			.submeshes
			.iter()
			.flat_map(|mesh| mesh.vertices.iter().map(|vertex| vertex.position)),
	);
	made.push(writes.model(registry, model_path, &settings, &glb)?);
	Ok(made)
}

/// The file a line of an `.mtl` names, after its options (`-bm 1 wall.png`).
fn mtl_file(value: &str) -> &str {
	let value = value.trim();
	if value.starts_with('-') {
		value.split_whitespace().next_back().unwrap_or(value)
	} else {
		value
	}
}

/// How the textures of a glTF material lie on the mesh. A glTF can say it for
/// each of them, a material of the engine once: that of the first texture that
/// says something counts.
fn gltf_uv(stem: &str, material: &::gltf::Material<'_>) -> UvTransform {
	// The library reads it for every texture but the normal map.
	let key = "KHR_texture_transform";
	let of_value = |value: &serde_json::Value| {
		let pair = |key: &str, default: f32| {
			let list = value.get(key);
			[0, 1].map(|at| {
				list.and_then(|list| list.get(at)?.as_f64())
					.map_or(default, |n| n as f32)
			})
		};
		UvTransform {
			scale: pair("scale", 1.0),
			offset: pair("offset", 0.0),
			rotation: (value.get("rotation").and_then(serde_json::Value::as_f64).unwrap_or(0.0) as f32).to_degrees(),
		}
	};

	let of_info = |info: ::gltf::texture::Info<'_>| {
		info.texture_transform().map_or_default(|given| UvTransform {
			scale: given.scale(),
			offset: given.offset(),
			rotation: given.rotation().to_degrees(),
		})
	};
	let pbr = material.pbr_metallic_roughness();
	let all = [
		pbr.base_color_texture().map(of_info),
		material
			.normal_texture()
			.map(|info| info.extension_value(key).map_or_default(of_value)),
		pbr.metallic_roughness_texture().map(of_info),
		material.emissive_texture().map(of_info),
	];
	let mut all = all.into_iter().flatten();
	let Some(first) = all.next() else {
		return UvTransform::default();
	};
	if all.any(|other| other != first) {
		zenith_log::warn!(
			"{stem}: the textures of the material {} are laid on in different ways; all get that of the first",
			material.name().unwrap_or_default()
		);
	}
	first
}

/// The numbers of a part of a glTF material that the library does not know, 0
/// where it says nothing. Its textures are left out, with a warning.
struct GltfPart<'a>(&'a serde_json::Map<String, serde_json::Value>);

impl<'a> GltfPart<'a> {
	fn of(stem: &str, material: &'a ::gltf::Material<'_>, name: &str) -> Option<Self> {
		let part = material.extension_value(name)?.as_object()?;
		if let Some(texture) = part.keys().find(|key| key.ends_with("Texture")) {
			zenith_log::warn!(
				"{stem}: the {texture} of the material {} ({name}) is not read and is left out",
				material.name().unwrap_or_default()
			);
		}
		Some(Self(part))
	}

	fn number(&self, key: &str) -> f32 {
		self.0.get(key).and_then(serde_json::Value::as_f64).unwrap_or(0.0) as f32
	}
}

fn gltf_coat(stem: &str, material: &::gltf::Material<'_>) -> Option<ClearCoat> {
	let part = GltfPart::of(stem, material, "KHR_materials_clearcoat")?;
	let coat = ClearCoat {
		strength: part.number("clearcoatFactor"),
		roughness: part.number("clearcoatRoughnessFactor"),
	};
	(coat.strength > 0.0).then_some(coat)
}

/// A glTF has the direction from the mesh, the engine from the textures, which
/// `uv` may have turned.
fn gltf_anisotropy(stem: &str, material: &::gltf::Material<'_>, uv: UvTransform) -> Option<Anisotropy> {
	let part = GltfPart::of(stem, material, "KHR_materials_anisotropy")?;
	let given = Anisotropy {
		strength: part.number("anisotropyStrength"),
		rotation: part.number("anisotropyRotation").to_degrees() + uv.rotation,
	};
	(given.strength > 0.0).then_some(given)
}

fn gltf_cloth(stem: &str, material: &::gltf::Material<'_>) -> Option<Cloth> {
	let part = GltfPart::of(stem, material, "KHR_materials_sheen")?;
	let color = part.0.get("sheenColorFactor");
	let channel = |at: usize| color.and_then(|color| color.get(at)?.as_f64()).unwrap_or(0.0) as f32;
	let cloth = Cloth {
		color: [0, 1, 2].map(channel),
		roughness: part.number("sheenRoughnessFactor"),
	};
	cloth.color.iter().any(|channel| *channel > 0.0).then_some(cloth)
}

fn gltf_transmission(stem: &str, material: &::gltf::Material<'_>) -> Option<Transmission> {
	let given = material.transmission()?;
	let volume = material.volume();
	if given.transmission_texture().is_some()
		|| volume
			.as_ref()
			.is_some_and(|volume| volume.thickness_texture().is_some())
	{
		zenith_log::warn!(
			"{stem}: the textures of the transmission of the material {} are not read and are left out",
			material.name().unwrap_or_default()
		);
	}
	let glass = Transmission {
		strength: given.transmission_factor(),
		..volume.map_or_default(|volume| {
			let distance = volume.attenuation_distance();
			Transmission {
				thickness: volume.thickness_factor(),
				attenuation_color: volume.attenuation_color(),
				// It is endless if the file does not say.
				attenuation_distance: if distance < f32::MAX { distance } else { 0.0 },
				..Transmission::default()
			}
		})
	};
	(glass.strength > 0.0).then_some(glass)
}

/// How a picture of a glTF is read: as its sampler says.
fn gltf_settings(texture: &::gltf::Texture<'_>, usage: TextureUsage, extension: &str) -> TextureImport {
	use ::gltf::texture::{MagFilter, WrappingMode};
	let sampler = texture.sampler();
	TextureImport {
		filter: match sampler.mag_filter() {
			Some(MagFilter::Nearest) => Filter::Nearest,
			_ => Filter::Linear,
		},
		wrap: match sampler.wrap_s() {
			WrappingMode::Repeat => Wrap::Repeat,
			WrappingMode::ClampToEdge => Wrap::Clamp,
			WrappingMode::MirroredRepeat => Wrap::Mirror,
		},
		..TextureImport::for_usage(usage, extension)
	}
}

/// The texture at `wanted`, or at `fallback` when another picture of this
/// import took `wanted` already: two pictures that share a name (`color.png`
/// in two folders) stay two textures.
fn free_path(
	claimed: &HashMap<ZPath, String>,
	key: &str,
	wanted: ZPath,
	fallback: impl FnOnce() -> ZResult<ZPath>,
) -> ZResult<ZPath> {
	match claimed.get(&wanted) {
		Some(owner) if owner != key => fallback(),
		_ => Ok(wanted),
	}
}

/// The pictures of a glTF being imported, each imported once.
struct GltfTextures<'a> {
	folder: &'a ZPath,
	/// The name of the model, for pictures that have none.
	stem: &'a str,
	/// The folder of the `.gltf`, where the files it names are.
	beside: &'a Path,
	model: &'a gltf::Source,
	/// By the index of the picture.
	ids: HashMap<usize, AssetId>,
	/// The ORM textures put together, by the pictures of the occlusion and of
	/// the roughness and metallic.
	packed: HashMap<(usize, Option<usize>), AssetId>,
	/// The texture paths this import gave out, and the picture each is of.
	claimed: HashMap<ZPath, String>,
}

impl GltfTextures<'_> {
	fn get(
		&mut self,
		writes: &mut Writes<'_>,
		registry: &mut AssetRegistry,
		texture: Option<::gltf::Texture<'_>>,
		usage: TextureUsage,
		made: &mut Vec<Imported>,
	) -> ZResult<Option<AssetId>> {
		let Some(texture) = texture else {
			return Ok(None);
		};
		let image = texture.source();
		if let Some(id) = self.ids.get(&image.index()) {
			return Ok(Some(*id));
		}
		let fallback = || {
			destination(
				self.folder,
				&format!("{}-image{}", self.stem, image.index()),
				AssetKind::Texture,
			)
		};
		let named = image.name().map(str::to_string).or_else(|| match image.source() {
			::gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:") => Path::new(uri)
				.file_stem()
				.and_then(|stem| stem.to_str())
				.map(str::to_string),
			_ => None,
		});
		let key = image.index().to_string();
		let path = match named.and_then(|name| destination(self.folder, &name, AssetKind::Texture).ok()) {
			Some(wanted) => free_path(&self.claimed, &key, wanted, fallback)?,
			None => fallback()?,
		};
		let imported = if let Some(imported) = existing(writes.project, &path, AssetKind::Texture)? {
			imported
		} else {
			let (bytes, extension) = gltf::image_bytes(self.model, &image, self.beside)?;
			let settings = gltf_settings(&texture, usage, &extension);
			writes.texture(registry, path.clone(), &bytes, &settings)?
		};
		self.claimed.insert(path, key);
		self.ids.insert(image.index(), imported.id);
		let id = imported.id;
		made.push(imported);
		Ok(Some(id))
	}

	/// The ORM texture of `material`, and how much of its occlusion counts. A
	/// glTF may have the occlusion in a picture of its own: the two are packed
	/// into one then.
	fn orm(
		&mut self,
		writes: &mut Writes<'_>,
		registry: &mut AssetRegistry,
		material: &::gltf::Material<'_>,
		made: &mut Vec<Imported>,
	) -> ZResult<(Option<AssetId>, f32)> {
		let rough = material
			.pbr_metallic_roughness()
			.metallic_roughness_texture()
			.map(|info| info.texture());
		let occlusion = material.occlusion_texture().filter(|info| {
			let usable = info.tex_coord() == 0;
			if !usable {
				zenith_log::warn!(
					"{}: the occlusion map of the material {} is for a second set of uv, which is not read: it is left \
					 out",
					self.stem,
					material.name().unwrap_or_default()
				);
			}
			usable
		});
		let Some(occlusion) = occlusion else {
			// The red of the picture says nothing.
			let strength = if rough.is_some() { 0.0 } else { 1.0 };
			return Ok((self.get(writes, registry, rough, TextureUsage::Data, made)?, strength));
		};
		let (strength, occlusion) = (occlusion.strength(), occlusion.texture());
		let pictures = (
			occlusion.source().index(),
			rough.as_ref().map(|rough| rough.source().index()),
		);
		if pictures.1 == Some(pictures.0) {
			return Ok((self.get(writes, registry, rough, TextureUsage::Data, made)?, strength));
		}
		if let Some(id) = self.packed.get(&pictures) {
			return Ok((Some(*id), strength));
		}
		let name = pictures.1.map_or_else(
			|| format!("{}-orm{}", self.stem, pictures.0),
			|rough| format!("{}-orm{}-{rough}", self.stem, pictures.0),
		);
		let path = destination(self.folder, &name, AssetKind::Texture)?;
		let imported = if let Some(imported) = existing(writes.project, &path, AssetKind::Texture)? {
			imported
		} else {
			let bytes = |texture: &::gltf::Texture<'_>| {
				gltf::image_bytes(self.model, &texture.source(), self.beside).map(|(bytes, _)| bytes)
			};
			let red = bytes(&occlusion)?;
			let rest = rough.as_ref().map(bytes).transpose()?;
			let of_rest = |channel| rest.as_deref().map(|source| Channel { source, channel });
			let red = Channel {
				source: &red,
				channel: 0,
			};
			let packed = image::pack([Some(red), of_rest(1), of_rest(2)])?;
			let settings = gltf_settings(rough.as_ref().unwrap_or(&occlusion), TextureUsage::Data, "png");
			writes.texture(registry, path, &packed, &settings)?
		};
		self.packed.insert(pictures, imported.id);
		let id = imported.id;
		made.push(imported);
		Ok((Some(id), strength))
	}
}

/// The textures of an `.obj` being imported, each imported once.
struct Textures<'a> {
	folder: &'a ZPath,
	/// The folder of the `.obj`, where the `.mtl` names its textures.
	beside: &'a Path,
	/// By the name the `.mtl` gives.
	ids: HashMap<String, AssetId>,
	/// The texture paths this import gave out, and the name each is of.
	claimed: HashMap<ZPath, String>,
}

impl Textures<'_> {
	/// The texture a material names, imported (or found in the folder) the
	/// first time it is named.
	fn get(
		&mut self,
		writes: &mut Writes<'_>,
		registry: &mut AssetRegistry,
		name: Option<&str>,
		usage: TextureUsage,
		made: &mut Vec<Imported>,
	) -> ZResult<Option<AssetId>> {
		let Some(name) = name else {
			return Ok(None);
		};
		if let Some(id) = self.ids.get(name) {
			return Ok(Some(*id));
		}
		let file = self.beside.join(name);
		let (stem, extension) = split_name(file_name(&file)?);
		let count = self.claimed.len();
		let path = free_path(
			&self.claimed,
			name,
			destination(self.folder, stem, AssetKind::Texture)?,
			|| destination(self.folder, &format!("{stem}-{count}"), AssetKind::Texture),
		)?;
		let imported = if let Some(imported) = existing(writes.project, &path, AssetKind::Texture)? {
			imported
		} else {
			let settings = TextureImport::for_usage(usage, extension);
			writes.texture(registry, path.clone(), &read_source(&file)?, &settings)?
		};
		self.claimed.insert(path, name.to_string());
		self.ids.insert(name.to_string(), imported.id);
		let id = imported.id;
		made.push(imported);
		Ok(Some(id))
	}

	/// The pictures of the roughness and the metallic of `material` in one.
	fn orm(
		&mut self,
		writes: &mut Writes<'_>,
		registry: &mut AssetRegistry,
		roughness: Option<&str>,
		metallic: Option<&str>,
		material: &str,
		made: &mut Vec<Imported>,
	) -> ZResult<Option<AssetId>> {
		let key = format!("{}|{}", roughness.unwrap_or_default(), metallic.unwrap_or_default());
		if key == "|" {
			return Ok(None);
		}
		if let Some(id) = self.ids.get(&key) {
			return Ok(Some(*id));
		}
		let path = destination(self.folder, &format!("{material}-orm"), AssetKind::Texture)?;
		let imported = if let Some(imported) = existing(writes.project, &path, AssetKind::Texture)? {
			imported
		} else {
			let read = |name: Option<&str>| name.map(|name| read_source(&self.beside.join(name))).transpose();
			let pictures = [None, read(roughness)?, read(metallic)?];
			let packed = image::pack(
				pictures
					.each_ref()
					.map(|bytes| bytes.as_deref().map(|source| Channel { source, channel: 0 })),
			)?;
			let settings = TextureImport::for_usage(TextureUsage::Data, "png");
			writes.texture(registry, path, &packed, &settings)?
		};
		self.ids.insert(key, imported.id);
		let id = imported.id;
		made.push(imported);
		Ok(Some(id))
	}
}

fn same_kind(from: &ZPath, to: &ZPath) -> ZResult<AssetKind> {
	let kind = AssetKind::of_path(from).ok_or_else(|| ZenithError::InvalidAsset(format!("{from} is not an asset")))?;
	if AssetKind::of_path(to) != Some(kind) {
		return Err(ZenithError::InvalidAsset(format!(
			"{to} must keep the extension .{}",
			kind.extension()
		)));
	}
	Ok(kind)
}

/// The bytes of the asset file `bytes` with the id `id`.
fn with_id(bytes: &[u8], kind: AssetKind, id: AssetId) -> ZResult<Vec<u8>> {
	if kind.is_binary() {
		let mut bytes = bytes.to_vec();
		container::set_id(&mut bytes, id)?;
		Ok(bytes)
	} else {
		let text = std::str::from_utf8(bytes).map_err(|e| ZenithError::InvalidAsset(format!("not UTF-8 JSON: {e}")))?;
		Ok(json::set_id(text, id)?.into_bytes())
	}
}

/// Copies an asset. The copy gets an id of its own: what referred to the
/// original still does.
///
/// # Errors
/// `InvalidAsset` if `from` is not an asset or `to` has another extension,
/// `ProjectAlreadyExists` if `to` is there, or an error of the project.
pub fn copy_asset(project: &Project, registry: &mut AssetRegistry, from: &ZPath, to: &ZPath) -> ZResult<Imported> {
	let kind = same_kind(from, to)?;
	if project.exists(to)? {
		return Err(ZenithError::ProjectAlreadyExists(to.to_string()));
	}
	let id = AssetId::generate()?;
	project.write(to, &with_id(&project.read_bytes(from)?, kind, id)?)?;
	registry.insert(to.clone(), kind, id);
	Ok(Imported {
		id,
		kind,
		path: to.clone(),
	})
}

/// Moves or renames an asset. It keeps its id: nothing that refers to it
/// breaks.
///
/// # Errors
/// As [`copy_asset`].
pub fn move_asset(project: &Project, registry: &mut AssetRegistry, from: &ZPath, to: &ZPath) -> ZResult<()> {
	same_kind(from, to)?;
	project.move_to(from, to)?;
	registry.rename(from, to);
	Ok(())
}

/// Gives the asset file at `path` an id of its own: for a copy made outside
/// the editor, which has the id of its original (see
/// [`AssetProblem::Duplicate`](super::AssetProblem::Duplicate)).
///
/// # Errors
/// `InvalidAsset` if it is not an asset, or an error of the project.
pub fn give_new_id(project: &Project, registry: &mut AssetRegistry, path: &ZPath) -> ZResult<AssetId> {
	let kind = AssetKind::of_path(path).ok_or_else(|| ZenithError::InvalidAsset(format!("{path} is not an asset")))?;
	let id = AssetId::generate()?;
	project.write(path, &with_id(&project.read_bytes(path)?, kind, id)?)?;
	registry.forget(path);
	registry.insert(path.clone(), kind, id);
	Ok(id)
}

/// Puts another source into a model or a texture. Its id and its import
/// settings stay, so everything that uses it gets the new one.
///
/// # Errors
/// `InvalidAsset` if it is not a model or a texture, or the new source cannot
/// be read as one; `ImageDecodeFailed` for a texture that is not a picture; or
/// an error of the project.
pub fn replace_source(project: &Project, path: &ZPath, source: &Path) -> ZResult<()> {
	let kind = AssetKind::of_path(path).ok_or_else(|| ZenithError::InvalidAsset(format!("{path} is not an asset")))?;
	let bytes = read_source(source)?;
	let (_, extension) = split_name(file_name(source)?);
	let extension = extension.to_ascii_lowercase();
	let old = project.read_bytes(path)?;
	let new = match kind {
		AssetKind::Model => {
			let model: container::Container<ModelImport> = container::read(&old, kind)?;
			// A glTF is kept as one `.glb`, as when it was imported.
			let (bytes, format) = match extension.as_str() {
				"gltf" | "glb" => {
					let beside = source.parent().map_or_default(Path::to_path_buf);
					(gltf::to_glb(&gltf::read(&bytes, &beside)?)?, "glb")
				}
				_ => (bytes, extension.as_str()),
			};
			let settings = ModelImport {
				source_format: format.to_string(),
				flip_v: if format == model.settings.source_format {
					model.settings.flip_v
				} else {
					ModelImport::for_format(format).flip_v
				},
				..model.settings
			};
			let meshes = mesh::parse_whole(&bytes, &settings)?.submeshes.len();
			if meshes != settings.mesh_materials.len() {
				zenith_log::warn!(
					"{path}: the new source has {meshes} meshes, the old one had materials for {}",
					settings.mesh_materials.len()
				);
			}
			container::write(kind, model.id, &settings, &bytes)?
		}
		AssetKind::Texture => {
			let texture: container::Container<TextureImport> = container::read(&old, kind)?;
			image::check(&bytes)?;
			let settings = TextureImport {
				source_format: extension,
				..texture.settings
			};
			container::write(kind, texture.id, &settings, &bytes)?
		}
		AssetKind::Material | AssetKind::RenderGraph | AssetKind::Animator | AssetKind::Retarget => {
			return Err(ZenithError::InvalidAsset(format!(
				"{path} has no source: it is edited as it is"
			)));
		}
	};
	project.write(path, &new)
}

/// What an asset gives back out of the project: the source of a model or a
/// texture (a model from a glTF comes out as `.glb`), or the file of a
/// material or another JSON asset as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
	pub bytes: Vec<u8>,
	/// Without the dot: `glb`, `png`, `zenithmaterial`.
	pub extension: String,
}

/// The file [`export_asset`] would write for the asset at `path`.
///
/// # Errors
/// `InvalidAsset` if it is not an asset or cannot be read as one, or an error
/// of the project.
pub fn exported(project: &Project, path: &ZPath) -> ZResult<Exported> {
	let kind = AssetKind::of_path(path).ok_or_else(|| ZenithError::InvalidAsset(format!("{path} is not an asset")))?;
	let bytes = project.read_bytes(path)?;
	Ok(match kind {
		AssetKind::Model => {
			let model: container::Container<ModelImport> = container::read(&bytes, kind)?;
			Exported {
				bytes: model.source,
				extension: model.settings.source_format,
			}
		}
		AssetKind::Texture => {
			let texture: container::Container<TextureImport> = container::read(&bytes, kind)?;
			Exported {
				bytes: texture.source,
				extension: texture.settings.source_format,
			}
		}
		AssetKind::Material | AssetKind::RenderGraph | AssetKind::Animator | AssetKind::Retarget => Exported {
			bytes: bytes.to_vec(),
			extension: kind.extension().to_string(),
		},
	})
}

/// Writes what the asset at `path` was made from into `to`, a file on the
/// computer (see [`exported`]). An existing file is replaced.
///
/// # Errors
/// As [`exported`], or an error of writing `to`.
pub fn export_asset(project: &Project, path: &ZPath, to: &Path) -> ZResult<()> {
	let out = exported(project, path)?;
	std::fs::write(to, out.bytes).map_err(|e| ZenithError::Other(format!("{}: {e}", to.display())))
}

/// `<name of the asset>.<extension of what it exports>`: the name to offer
/// when it is exported.
///
/// # Errors
/// As [`exported`].
pub fn export_file_name(project: &Project, path: &ZPath) -> ZResult<String> {
	let extension = exported(project, path)?.extension;
	let (stem, _) = split_name(path.file_name().unwrap_or_default());
	Ok(format!("{stem}.{extension}"))
}

/// The files a model is imported from.
pub const MODEL_SOURCES: [&str; 3] = ["obj", "gltf", "glb"];

/// `name` is the file of a model to import (`.obj`, `.gltf`, `.glb`, in any
/// case).
#[must_use]
pub fn is_model_source(name: &str) -> bool {
	let (_, extension) = split_name(name);
	MODEL_SOURCES
		.iter()
		.any(|source| extension.eq_ignore_ascii_case(source))
}

/// A model file put into `Assets://` by hand that is not an asset yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LooseModel {
	pub path: ZPath,
	/// The `.zenithmodel` it would become is there already, so it is left
	/// alone.
	pub taken_by: Option<ZPath>,
}

/// Every `.obj`, `.gltf` and `.glb` in `Assets://`, by path.
///
/// # Errors
/// An error of the project while listing a folder.
pub fn loose_models(project: &Project) -> ZResult<Vec<LooseModel>> {
	let root = ZPath::new("Assets://")?;
	let mut found = Vec::new();
	if project.exists(&root)? {
		walk_loose(project, &root, &mut found)?;
	}
	found.sort_by(|a, b| a.path.cmp(&b.path));
	Ok(found)
}

fn walk_loose(project: &Project, folder: &ZPath, found: &mut Vec<LooseModel>) -> ZResult<()> {
	for entry in project.list(folder)? {
		let path = folder.join(&entry.name)?;
		match entry.kind {
			EntryKind::Dir => walk_loose(project, &path, found)?,
			EntryKind::File if is_model_source(&entry.name) => {
				let model = destination(folder, split_name(&entry.name).0, AssetKind::Model)?;
				let taken_by = project.exists(&model)?.then_some(model);
				found.push(LooseModel { path, taken_by });
			}
			EntryKind::File | EntryKind::Symlink => {}
		}
	}
	Ok(())
}

/// Turns a model file in `Assets://` into an asset next to it, and moves the
/// file to the trash of the project.
///
/// The asset comes with its materials and textures, as [`import_model`]; the
/// file can be restored from the trash. The files it names (an `.mtl`, a
/// `.bin`, pictures) stay: something else may use them.
///
/// # Errors
/// As [`import_model`]; `Unsupported` for a build; or the error of moving the
/// file to the trash, after the asset is made.
pub fn import_loose_model(project: &Project, registry: &mut AssetRegistry, path: &ZPath) -> ZResult<Vec<Imported>> {
	let source = project
		.disk_path(path)
		.ok_or_else(|| ZenithError::Unsupported(format!("{path} is not in a project folder")))?;
	let folder = path
		.parent()
		.ok_or_else(|| ZenithError::InvalidAsset(format!("{path} is not in a folder")))?;
	let made = import_model(project, registry, &source, &folder)?;
	project
		.remove(path)
		.map_err(|e| ZenithError::Other(format!("{path} is imported, but it is not moved to the trash: {e}")))?;
	Ok(made)
}

#[cfg(test)]
mod tests {
	use std::path::PathBuf;

	use super::*;
	use crate::assets::{AssetProblem, import::image::tests::png, load};

	const NO_PROBLEMS: &[AssetProblem] = &[];

	#[allow(clippy::expect_used)] // the paths of the tests are written by hand
	fn path(text: &str) -> ZPath {
		ZPath::new(text).expect("a valid path")
	}

	/// A project, and a folder of sources outside it: a square with a red
	/// material that has a texture and a normal map.
	fn setup() -> ZResult<(tempfile::TempDir, Project, PathBuf)> {
		let dir = tempfile::tempdir()?;
		let project = Project::create(dir.path().join("Game"))?;
		let sources = dir.path().join("Sources");
		std::fs::create_dir_all(&sources)?;
		std::fs::write(
			sources.join("square.obj"),
			format!("mtllib square.mtl\n{}", obj::tests::SQUARE),
		)?;
		std::fs::write(
			sources.join("square.mtl"),
			"newmtl red\nKd 1 0 0\nmap_Kd red.png\nmap_Bump flat-normal.png\n",
		)?;
		std::fs::write(sources.join("red.png"), png(2, 2))?;
		std::fs::write(sources.join("flat-normal.png"), png(1, 1))?;
		Ok((dir, project, sources))
	}

	#[test]
	fn a_model_comes_in_with_its_materials_and_textures() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://Square"),
		)?;

		let kinds: Vec<_> = made.iter().map(|m| (m.kind, m.path.to_string())).collect();
		assert_eq!(
			kinds,
			[
				(AssetKind::Texture, "Assets://Square/red.zenithtexture".to_string()),
				(
					AssetKind::Texture,
					"Assets://Square/flat-normal.zenithtexture".to_string()
				),
				(AssetKind::Material, "Assets://Square/red.zenithmaterial".to_string()),
				(AssetKind::Model, "Assets://Square/square.zenithmodel".to_string()),
			]
		);
		let [red, normal, material, model] = [0, 1, 2, 3].map(|at| made.get(at).map(|m| m.id));

		// What the import made is what a fresh scan finds.
		let scanned = AssetRegistry::scan(&project)?;
		assert_eq!(scanned.len(), 4);
		for imported in &made {
			assert_eq!(scanned.path(imported.id), Some(&imported.path));
		}

		let material_data = load::material(&project, &scanned, material.unwrap_or(AssetId::from_bytes([0; 16])))?;
		assert_eq!(material_data.base_color, [1.0, 0.0, 0.0, 1.0]);
		assert_eq!(material_data.base_color_texture, red);
		assert_eq!(material_data.normal_texture, normal);

		let mesh = load::mesh(&project, &scanned, model.unwrap_or(AssetId::from_bytes([0; 16])))?;
		assert_eq!(mesh.submeshes.first().and_then(|m| m.material), material);

		let picture = load::image(&project, &scanned, red.unwrap_or(AssetId::from_bytes([0; 16])))?;
		assert_eq!(
			(picture.width, picture.height, picture.usage),
			(2, 2, TextureUsage::Color)
		);
		let normal_map = load::image(&project, &scanned, normal.unwrap_or(AssetId::from_bytes([0; 16])))?;
		assert_eq!(normal_map.usage, TextureUsage::Normal);

		assert!(
			import_model(
				&project,
				&mut registry,
				&sources.join("square.obj"),
				&path("Assets://Square")
			)
			.is_err(),
			"the model is already there"
		);
		Ok(())
	}

	#[test]
	fn a_failed_import_leaves_nothing_behind() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		std::fs::write(sources.join("flat-normal.png"), b"not a picture")?;
		let mut registry = AssetRegistry::scan(&project)?;
		let result = import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://Square"),
		);
		assert!(result.is_err(), "the normal map is not a picture");
		assert!(
			!project.exists(&path("Assets://Square/red.zenithtexture"))?,
			"the texture made before it is taken back"
		);
		assert_eq!(
			project.trash_find(&path("Assets://Square/red.zenithtexture"))?.len(),
			1,
			"to the trash"
		);
		assert!(registry.is_empty(), "and out of the registry");
		Ok(())
	}

	#[test]
	fn a_file_in_the_way_is_not_written_over() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		project.write(&path("Assets://Square/red.zenithtexture"), b"something of the user")?;
		let mut registry = AssetRegistry::scan(&project)?;
		let error = import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://Square"),
		)
		.err()
		.map(|e| e.to_string());
		assert!(error.is_some_and(|e| e.contains("remove it first")), "it says why");
		assert_eq!(
			project.read_bytes(&path("Assets://Square/red.zenithtexture"))?.as_ref(),
			b"something of the user"
		);
		assert!(!project.exists(&path("Assets://Square/square.zenithmodel"))?);
		Ok(())
	}

	#[test]
	fn two_pictures_with_one_name_stay_two_textures() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		for folder in ["a", "b"] {
			std::fs::create_dir_all(sources.join(folder))?;
			std::fs::write(sources.join(folder).join("color.png"), png(1, 1))?;
		}
		std::fs::write(
			sources.join("square.mtl"),
			"newmtl red\nmap_Kd a/color.png\nmap_Bump b/color.png\n",
		)?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://Square"),
		)?;
		let textures: Vec<_> = made
			.iter()
			.filter(|m| m.kind == AssetKind::Texture)
			.map(|m| m.path.to_string())
			.collect();
		assert_eq!(
			textures,
			[
				"Assets://Square/color.zenithtexture",
				"Assets://Square/color-1.zenithtexture"
			]
		);
		Ok(())
	}

	#[test]
	fn a_model_put_into_assets_by_hand_becomes_an_asset_and_its_file_goes_to_the_trash() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let models = project
			.disk_path(&path("Assets://Models"))
			.ok_or_else(|| ZenithError::Other("no disk".into()))?;
		std::fs::create_dir_all(models.join("Old"))?;
		for name in ["square.obj", "square.mtl", "red.png", "flat-normal.png"] {
			std::fs::copy(sources.join(name), models.join(name))?;
		}
		std::fs::copy(sources.join("square.obj"), models.join("Old/SQUARE.OBJ"))?;
		std::fs::write(models.join("Old/SQUARE.zenithmodel"), b"in the way")?;

		assert_eq!(
			loose_models(&project)?,
			[
				LooseModel {
					path: path("Assets://Models/Old/SQUARE.OBJ"),
					taken_by: Some(path("Assets://Models/Old/SQUARE.zenithmodel")),
				},
				LooseModel {
					path: path("Assets://Models/square.obj"),
					taken_by: None,
				},
			]
		);

		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_loose_model(&project, &mut registry, &path("Assets://Models/square.obj"))?;
		assert_eq!(made.len(), 4, "the model, its material and its two textures");
		assert!(project.exists(&path("Assets://Models/square.zenithmodel"))?);
		assert!(
			!project.exists(&path("Assets://Models/square.obj"))?,
			"the file is gone"
		);
		assert!(
			project.exists(&path("Assets://Models/square.mtl"))?,
			"what it names stays"
		);
		let trashed = project.trash_find(&path("Assets://Models/square.obj"))?;
		assert_eq!(trashed.len(), 1, "it is in the trash");

		assert!(
			import_loose_model(&project, &mut registry, &path("Assets://Models/Old/SQUARE.OBJ")).is_err(),
			"a model that is there already is not replaced"
		);
		assert!(
			project.exists(&path("Assets://Models/Old/SQUARE.OBJ"))?,
			"and its file stays"
		);
		assert_eq!(
			project
				.read_bytes(&path("Assets://Models/Old/SQUARE.zenithmodel"))?
				.as_ref(),
			b"in the way"
		);

		assert_eq!(loose_models(&project)?.len(), 1, "only the one in the way is left");
		Ok(())
	}

	#[test]
	fn an_asset_exports_what_it_was_made_from() -> ZResult<()> {
		let (dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://Square"),
		)?;
		let out = dir.path().join("Out");
		std::fs::create_dir_all(&out)?;
		for (asset, name, source) in [
			("Assets://Square/square.zenithmodel", "square.obj", Some("square.obj")),
			("Assets://Square/red.zenithtexture", "red.png", Some("red.png")),
			("Assets://Square/red.zenithmaterial", "red.zenithmaterial", None),
		] {
			let asset = path(asset);
			assert_eq!(export_file_name(&project, &asset)?, name);
			export_asset(&project, &asset, &out.join(name))?;
			let expected = match source {
				Some(source) => std::fs::read(sources.join(source))?,
				None => project.read_bytes(&asset)?.to_vec(),
			};
			assert_eq!(std::fs::read(out.join(name))?, expected, "{name}");
		}
		assert!(
			exported(&project, &path("Assets://Square/notes.txt")).is_err(),
			"not an asset"
		);
		Ok(())
	}

	#[test]
	fn a_second_model_of_the_set_shares_the_textures_and_materials() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		let first = import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://Set"),
		)?;
		std::fs::copy(sources.join("square.obj"), sources.join("other.obj"))?;
		let second = import_model(
			&project,
			&mut registry,
			&sources.join("other.obj"),
			&path("Assets://Set"),
		)?;
		let ids = |made: &[Imported]| {
			made.iter()
				.filter(|m| m.kind != AssetKind::Model)
				.map(|m| m.id)
				.collect::<Vec<_>>()
		};
		assert_eq!(ids(&first), ids(&second), "the same textures and material");
		assert_eq!(AssetRegistry::scan(&project)?.len(), 5, "and one more model");
		Ok(())
	}

	#[test]
	fn a_copy_gets_its_own_id_and_a_move_keeps_it() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		let texture = import_texture(
			&project,
			&mut registry,
			&sources.join("red.png"),
			&path("Assets://T"),
			None,
		)?;
		let material = path("Assets://T/m.zenithmaterial");
		project.write(&material, MaterialData::new(AssetId::generate()?).to_text()?.as_bytes())?;
		registry.refresh(&project, &material)?;

		for from in [&texture.path, &material] {
			let to = path(&from.to_string().replace("/T/", "/Copies/"));
			let copy = copy_asset(&project, &mut registry, from, &to)?;
			assert_ne!(Some(copy.id), registry.id_of(from), "{from}: a new id");
			assert_eq!(registry.path(copy.id), Some(&to));
		}

		let moved = path("Assets://Moved/red.zenithtexture");
		move_asset(&project, &mut registry, &texture.path, &moved)?;
		assert_eq!(registry.path(texture.id), Some(&moved));
		assert!(project.exists(&moved)?);
		assert!(
			move_asset(&project, &mut registry, &moved, &path("Assets://Moved/red.png")).is_err(),
			"an asset keeps its extension"
		);

		let fresh = AssetRegistry::scan(&project)?;
		assert_eq!(fresh.len(), 4);
		assert_eq!(fresh.problems(), NO_PROBLEMS);
		Ok(())
	}

	#[test]
	fn a_copy_made_outside_the_editor_gets_an_id_of_its_own_on_request() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		let texture = import_texture(
			&project,
			&mut registry,
			&sources.join("red.png"),
			&path("Assets://T"),
			None,
		)?;
		let copy = path("Assets://T/red-copy.zenithtexture");
		project.copy(&texture.path, &copy)?;
		registry.rescan(&project)?;
		assert_eq!(registry.problems().len(), 1, "a duplicate");

		let id = give_new_id(&project, &mut registry, &copy)?;
		assert_ne!(id, texture.id);
		assert_eq!(registry.problems(), NO_PROBLEMS);
		assert_eq!(registry.path(id), Some(&copy));
		assert_eq!(registry.path(texture.id), Some(&texture.path));
		Ok(())
	}

	#[test]
	fn a_new_source_keeps_the_id_and_the_settings() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		let normal = import_texture(
			&project,
			&mut registry,
			&sources.join("flat-normal.png"),
			&path("Assets://T"),
			None,
		)?;
		std::fs::write(sources.join("bigger.png"), png(4, 4))?;
		replace_source(&project, &normal.path, &sources.join("bigger.png"))?;

		let picture = load::image(&project, &registry, normal.id)?;
		assert_eq!(
			(picture.width, picture.usage),
			(4, TextureUsage::Normal),
			"the same id and usage"
		);

		std::fs::write(sources.join("not.png"), b"not a picture")?;
		assert!(replace_source(&project, &normal.path, &sources.join("not.png")).is_err());
		assert_eq!(load::image(&project, &registry, normal.id)?.width, 4, "left as it was");
		Ok(())
	}

	use crate::assets::import::gltf::tests::{RED_MATERIAL, square_buffer, square_gltf};

	/// What `import_model` made, by kind, and the model read back.
	fn check_square(project: &Project, made: &[Imported]) -> ZResult<()> {
		let kinds: Vec<_> = made.iter().map(|m| m.kind).collect();
		assert_eq!(
			kinds,
			[AssetKind::Texture, AssetKind::Material, AssetKind::Model],
			"one picture, used twice: {made:?}"
		);
		let registry = AssetRegistry::scan(project)?;
		let [texture, material, model] =
			[0, 1, 2].map(|at| made.get(at).map_or(AssetId::from_bytes([0; 16]), |m| m.id));

		let data = load::material(project, &registry, material)?;
		assert_eq!(data.base_color, [1.0, 0.0, 0.0, 1.0]);
		assert_eq!(data.base_color_texture, Some(texture));
		assert_eq!(data.normal_texture, Some(texture));
		assert!((data.metallic - 0.25).abs() < f32::EPSILON && (data.roughness - 0.75).abs() < f32::EPSILON);
		assert_eq!(data.blend, BlendMode::Mask);
		assert!((data.alpha_cutoff - 0.3).abs() < f32::EPSILON);
		assert!(data.double_sided);

		let mesh = load::mesh(project, &registry, model)?;
		assert_eq!(mesh.submeshes.first().and_then(|m| m.material), Some(material));
		assert_eq!(load::image(project, &registry, texture)?.width, 2);
		Ok(())
	}

	/// Imports the square with this material, whose pictures are `red.png` (0),
	/// `orm.png` (1) and `ao.png` (2). The textures made, and the material.
	fn import_surface(material: &str) -> ZResult<(Vec<String>, Vec<[u8; 4]>, MaterialData)> {
		let (_dir, project, sources) = setup()?;
		std::fs::write(sources.join("square.bin"), square_buffer(&[]))?;
		for (name, color) in [("orm.png", [9, 100, 200, 255]), ("ao.png", [50, 60, 70, 255])] {
			let picture = ::image::RgbaImage::from_pixel(1, 1, ::image::Rgba(color));
			let saved = picture.save(sources.join(name));
			assert!(saved.is_ok(), "{saved:?}");
		}
		let images = r#"{ "uri": "red.png" }, { "uri": "orm.png" }, { "uri": "ao.png" }"#;
		let text = square_gltf("square.bin", 0, images, material).replace(
			r#""textures": [{ "source": 0 }]"#,
			r#""samplers": [{ "magFilter": 9728, "wrapS": 33071, "wrapT": 33071 }],
			"textures": [{ "source": 0 }, { "source": 1, "sampler": 0 }, { "source": 2 }]"#,
		);
		std::fs::write(sources.join("square.gltf"), text)?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("square.gltf"),
			&path("Assets://G"),
		)?;
		let (mut names, mut colors) = (Vec::new(), Vec::new());
		for texture in made.iter().filter(|m| m.kind == AssetKind::Texture) {
			names.push(texture.path.to_string());
			let image = load::image(&project, &registry, texture.id)?;
			let image::Pixels::Rgba8(pixels) = image.pixels else {
				continue;
			};
			colors.extend(pixels.first_chunk::<4>().copied());
			let settings = texture_settings(&project, &texture.path)?;
			if texture.path.to_string().contains("orm") {
				assert_eq!(settings.usage, TextureUsage::Data);
				if pixels.first() != Some(&50) || pixels.get(1) != Some(&255) {
					assert_eq!(
						(settings.filter, settings.wrap),
						(Filter::Nearest, Wrap::Clamp),
						"its sampler"
					);
				}
			}
		}
		let material = made.iter().find(|m| m.kind == AssetKind::Material).map(|m| m.id);
		let data = load::material(&project, &registry, material.unwrap_or(AssetId::from_bytes([0; 16])))?;
		assert_eq!(
			data.orm_texture,
			made.iter().find(|m| m.path.to_string().contains("orm")).map(|m| m.id)
		);
		Ok((names, colors, data))
	}

	#[test]
	fn the_occlusion_of_a_gltf_is_packed_with_the_roughness() -> ZResult<()> {
		let rough = r#""pbrMetallicRoughness": { "metallicRoughnessTexture": { "index": 1 } }"#;
		let one = format!(r#"{{ {rough}, "occlusionTexture": {{ "index": 1, "strength": 0.5 }} }}"#);
		let (names, colors, data) = import_surface(&one)?;
		assert_eq!(names, ["Assets://G/orm.zenithtexture"], "they are one already");
		assert_eq!(colors, [[9, 100, 200, 255]]);
		assert!((data.occlusion_strength - 0.5).abs() < f32::EPSILON);

		let two = format!(r#"{{ {rough}, "occlusionTexture": {{ "index": 2 }} }}"#);
		let (names, colors, data) = import_surface(&two)?;
		assert_eq!(names, ["Assets://G/square-orm2-1.zenithtexture"]);
		assert_eq!(colors, [[50, 100, 200, 255]]);
		assert!((data.occlusion_strength - 1.0).abs() < f32::EPSILON);

		let (_, _, data) = import_surface(&format!("{{ {rough} }}"))?;
		assert!(data.occlusion_strength.abs() < f32::EPSILON, "the red says nothing");

		let (_, colors, _) = import_surface(r#"{ "occlusionTexture": { "index": 2 } }"#)?;
		assert_eq!(colors, [[50, 255, 255, 255]], "nor do the green and the blue here");
		Ok(())
	}

	#[test]
	fn a_gltf_can_glow_and_have_an_index_of_refraction() -> ZResult<()> {
		let (_, _, data) = import_surface(
			r#"{ "emissiveFactor": [1, 0.5, 0], "emissiveTexture": { "index": 0 }, "extensions": {
			"KHR_materials_emissive_strength": { "emissiveStrength": 5 },
			"KHR_materials_ior": { "ior": 1.33 },
			"KHR_materials_specular": { "specularFactor": 0.25 } } }"#,
		)?;
		assert_eq!(data.emissive, [1.0, 0.5, 0.0]);
		assert!(data.emissive_texture.is_some());
		assert_eq!([data.emissive_intensity, data.ior, data.specular], [5000.0, 1.33, 0.25]);
		Ok(())
	}

	#[test]
	fn a_gltf_can_be_varnished_brushed_and_woolly() -> ZResult<()> {
		let (_, _, data) = import_surface(
			r#"{ "emissiveTexture": { "index": 0, "extensions": { "KHR_texture_transform": { "rotation": 1.5707963 } } },
			"extensions": {
			"KHR_materials_clearcoat": { "clearcoatFactor": 0.75, "clearcoatRoughnessFactor": 0.25,
				"clearcoatTexture": { "index": 0 } },
			"KHR_materials_anisotropy": { "anisotropyStrength": 0.5, "anisotropyRotation": 0.7853982 },
			"KHR_materials_sheen": { "sheenColorFactor": [0.5, 0.25, 0], "sheenRoughnessFactor": 0.5 } } }"#,
		)?;
		assert_eq!(
			data.clear_coat,
			Some(ClearCoat {
				strength: 0.75,
				roughness: 0.25
			})
		);
		assert_eq!(
			data.cloth,
			Some(Cloth {
				color: [0.5, 0.25, 0.0],
				roughness: 0.5
			})
		);
		let turned = data.anisotropy.unwrap_or_default();
		assert!((turned.strength - 0.5).abs() < f32::EPSILON, "{turned:?}");
		assert!(
			(turned.rotation - 135.0).abs() < 1e-3,
			"45 on the mesh, and the texture is turned by 90: {turned:?}"
		);
		let (_, _, plain) = import_surface(
			r#"{ "emissiveTexture": { "index": 0 }, "extensions": { "KHR_materials_clearcoat": { },
			"KHR_materials_anisotropy": { "anisotropyRotation": 1 }, "KHR_materials_sheen": { } } }"#,
		)?;
		assert_eq!(
			(plain.clear_coat, plain.anisotropy, plain.cloth),
			(None, None, None),
			"a part of nothing"
		);
		Ok(())
	}

	#[test]
	fn a_gltf_can_be_of_glass() -> ZResult<()> {
		let (_, _, bottle) = import_surface(
			r#"{ "emissiveTexture": { "index": 0 }, "extensions": {
			"KHR_materials_transmission": { "transmissionFactor": 0.75 },
			"KHR_materials_volume": { "thicknessFactor": 0.5, "attenuationDistance": 2,
				"attenuationColor": [0.25, 1, 0.5] } } }"#,
		)?;
		assert_eq!(
			bottle.transmission,
			Some(Transmission {
				strength: 0.75,
				thickness: 0.5,
				attenuation_color: [0.25, 1.0, 0.5],
				attenuation_distance: 2.0,
				shadow: 0.0
			})
		);
		let (_, _, pane) = import_surface(
			r#"{ "emissiveTexture": { "index": 0 }, "extensions": {
			"KHR_materials_transmission": { "transmissionFactor": 1 }, "KHR_materials_volume": { } } }"#,
		)?;
		assert_eq!(pane.transmission, Some(Transmission::default()), "thin and clear");
		assert_eq!(pane.blend, BlendMode::Opaque);
		Ok(())
	}

	#[test]
	fn a_gltf_says_how_its_textures_lie() -> ZResult<()> {
		let (_, _, data) = import_surface(
			r#"{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0, "extensions": {
			"KHR_texture_transform": { "scale": [2, 3], "offset": [0.5, 0], "rotation": 1.5707963 } } } } }"#,
		)?;
		let (_, _, bumps) = import_surface(
			r#"{ "normalTexture": { "index": 0, "extensions": {
			"KHR_texture_transform": { "scale": [4, 4] } } } }"#,
		)?;
		assert_eq!((bumps.uv.scale, bumps.uv.offset), ([4.0; 2], [0.0; 2]));
		assert_eq!((data.uv.scale, data.uv.offset), ([2.0, 3.0], [0.5, 0.0]));
		assert!((data.uv.rotation - 90.0).abs() < 1e-4, "{:?}", data.uv);
		assert_eq!(data.vertex_colors, VertexColors::Unused, "the mesh has none");
		Ok(())
	}

	#[test]
	fn the_colors_of_the_vertices_come_in() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let obj = "mtllib square.mtl\nv 0 0 0 1 0 0\nv 1 0 0 0 0.5 0\nv 1 1 0 0 0 1\nusemtl red\nf 1 2 3\n";
		std::fs::write(sources.join("painted.obj"), obj)?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("painted.obj"),
			&path("Assets://S"),
		)?;
		let id = |kind| {
			made.iter()
				.find(|m| m.kind == kind)
				.map_or(AssetId::from_bytes([0; 16]), |m| m.id)
		};
		let data = load::material(&project, &registry, id(AssetKind::Material))?;
		assert_eq!(data.vertex_colors, VertexColors::Multiply);
		let mesh = load::mesh(&project, &registry, id(AssetKind::Model))?;
		let colors: Vec<_> = mesh.submeshes[0].vertices.iter().map(|vertex| vertex.color).collect();
		assert_eq!(colors, [[255, 0, 0, 255], [0, 128, 0, 255], [0, 0, 255, 255]]);
		Ok(())
	}

	#[test]
	fn the_pbr_lines_of_an_mtl_are_read() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		std::fs::write(
			sources.join("square.mtl"),
			"newmtl red\nKd 1 0 0\nmap_Pr -bm 1 red.png\nmap_Pm flat-normal.png\nPr 0.5\nPm 0\nKe 0 2 0\n\
			 map_Ke lost.png\n",
		)?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://S"),
		)?;
		let names: Vec<_> = made.iter().map(|m| m.path.to_string()).collect();
		assert_eq!(names[0], "Assets://S/red-orm.zenithtexture");
		let data = load::material(&project, &registry, made[1].id)?;
		assert_eq!(data.orm_texture, Some(made[0].id));
		assert_eq!([data.roughness, data.metallic], [0.5, 1.0]);
		assert_eq!(data.emissive, [0.0, 2.0, 0.0]);
		assert_eq!(data.emissive_texture, None, "a lost map does not stop the import");
		Ok(())
	}

	#[test]
	fn three_pictures_become_an_orm_texture_and_its_settings_can_be_changed() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		let red = sources.join("red.png");
		let only_roughness = OrmSources {
			roughness: Some(&red),
			..OrmSources::default()
		};
		let folder = path("Assets://T");
		let made = import_orm(&project, &mut registry, only_roughness, &folder, "wall")?;
		assert_eq!(made.path, path("Assets://T/wall.zenithtexture"));
		assert!(import_orm(&project, &mut registry, only_roughness, &folder, "wall").is_err());
		assert!(import_orm(&project, &mut registry, OrmSources::default(), &folder, "none").is_err());

		let mut settings = texture_settings(&project, &made.path)?;
		assert_eq!(settings.usage, TextureUsage::Data);
		settings.wrap = Wrap::Mirror;
		settings.source_format = "nonsense".into();
		set_texture_settings(&project, &made.path, &settings)?;
		let changed = texture_settings(&project, &made.path)?;
		assert_eq!((changed.wrap, changed.source_format.as_str()), (Wrap::Mirror, "png"));
		assert_eq!(read_id(&project, &made.path, AssetKind::Texture)?, made.id);
		assert_eq!(load::image(&project, &registry, made.id)?.width, 2);
		Ok(())
	}

	#[test]
	fn a_gltf_comes_in_with_the_files_it_names() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		std::fs::write(sources.join("square.bin"), square_buffer(&[]))?;
		std::fs::write(
			sources.join("square.gltf"),
			square_gltf("square.bin", 0, r#"{ "uri": "red.png" }"#, RED_MATERIAL),
		)?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("square.gltf"),
			&path("Assets://G"),
		)?;
		check_square(&project, &made)?;
		assert_eq!(
			made.iter().map(|m| m.path.to_string()).collect::<Vec<_>>(),
			[
				"Assets://G/red.zenithtexture",
				"Assets://G/red.zenithmaterial",
				"Assets://G/square.zenithmodel"
			],
			"named after the file of the picture and the material"
		);
		Ok(())
	}

	#[test]
	fn a_gltf_with_everything_inside_and_a_glb_come_in() -> ZResult<()> {
		use base64::Engine;

		let (_dir, project, sources) = setup()?;
		let picture = png(2, 2);
		let buffer = base64::engine::general_purpose::STANDARD.encode(square_buffer(&picture));
		let text = square_gltf(
			&format!("data:application/octet-stream;base64,{buffer}"),
			picture.len(),
			r#"{ "bufferView": 3, "mimeType": "image/png" }"#,
			RED_MATERIAL,
		);
		std::fs::write(sources.join("inside.gltf"), &text)?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("inside.gltf"),
			&path("Assets://In"),
		)?;
		check_square(&project, &made)?;
		assert_eq!(
			made.first().map(|m| m.path.to_string()),
			Some("Assets://In/inside-image0.zenithtexture".to_string()),
			"a picture without a name is named after the model"
		);

		let glb = gltf::to_glb(&gltf::read(text.as_bytes(), &sources)?)?;
		std::fs::write(sources.join("binary.glb"), glb)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("binary.glb"),
			&path("Assets://Glb"),
		)?;
		check_square(&project, &made)?;
		Ok(())
	}

	#[test]
	fn a_model_gets_a_gltf_source_in_place_of_an_obj() -> ZResult<()> {
		let (_dir, project, sources) = setup()?;
		let mut registry = AssetRegistry::scan(&project)?;
		let made = import_model(
			&project,
			&mut registry,
			&sources.join("square.obj"),
			&path("Assets://S"),
		)?;
		let model = made.last().map_or(AssetId::from_bytes([0; 16]), |m| m.id);
		let model_path = path("Assets://S/square.zenithmodel");

		std::fs::write(sources.join("square.bin"), square_buffer(&[]))?;
		std::fs::write(
			sources.join("new.gltf"),
			square_gltf("square.bin", 0, r#"{ "uri": "red.png" }"#, RED_MATERIAL),
		)?;
		replace_source(&project, &model_path, &sources.join("new.gltf"))?;
		let bytes = project.read_bytes(&model_path)?;
		let container: container::Container<ModelImport> = container::read(&bytes, AssetKind::Model)?;
		assert_eq!(container.id, model, "the same id");
		assert_eq!(container.settings.source_format, "glb");
		assert!(!container.settings.flip_v, "glTF counts v from the top");
		let mesh = load::mesh(&project, &registry, model)?;
		assert!(
			mesh.submeshes
				.iter()
				.flat_map(|m| &m.vertices)
				.any(|v| v.position[0] > 10.0),
			"the new source, moved by its node"
		);
		Ok(())
	}
}
