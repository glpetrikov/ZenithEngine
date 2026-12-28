//! `GpuCache`: every GPU resource that is kept between frames, one for all
//! the graphs and cameras.
//!
//! * Shaders, bind group layouts, samplers and pipelines ([`pipelines`]) are
//!   made once and found again by what they are.
//! * Meshes, textures and materials are found by their [`AssetId`]. Each is
//!   `Loading` (not drawn), `Ready`, or `Failed` (drawn with a stand-in, see
//!   [`fallback`]). Asking for one ([`GpuCache::request_mesh`], ...) marks it
//!   used; [`GpuCache::load`] reads what was asked for, within a time budget;
//!   what was not used for long goes when the cache is over its memory budget
//!   ([`evict`]).
//!
//! A failed asset is warned about once and not tried again until its file
//! changes ([`GpuCache::invalidate`]) or [`GpuCache::reload_failed`].

pub mod compress;
pub mod evict;
pub mod fallback;
pub mod materials;
pub mod meshes;
pub mod pipelines;
pub mod skins;
pub mod textures;

use std::collections::{HashMap, HashSet, VecDeque};

use bevy_ecs::{entity::Entity, resource::Resource};
pub use fallback::Fallbacks;
pub use materials::{GpuMaterial, MATERIAL_GROUP, MaterialUniform, TextureSlot};
pub use meshes::{Bounds, GpuMesh, GpuPart, GpuSubMesh};
pub use pipelines::{
	ComputeKey, ComputePipelineId, LayoutId, PipelineId, PipelineKey, Pipelines, SamplerKey, ShaderId,
};
pub use skins::{GpuSkin, PosedMesh};
pub use textures::GpuTexture;
use web_time::{Duration, Instant};
use zenith_error::ZResult;
use zenith_filesystem::Project;

use crate::{
	assets::{AssetId, AssetKind, AssetRegistry, load},
	shaders::ShaderSources,
};

/// Where an asset is in the cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetState {
	/// Asked for, not loaded yet: not drawn.
	Loading,
	Ready,
	/// It could not be loaded: drawn with a stand-in.
	Failed,
}

/// How the cache keeps and loads assets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheSettings {
	/// An asset not used for this long may be evicted (the editor keeps them
	/// longer than a game).
	pub keep_unused: Duration,
	/// Assets are evicted only while the cache takes more of the GPU than
	/// this, in bytes. A soft limit: what is used stays.
	pub memory_budget: u64,
	/// How long a frame may spend loading. At least one asset is loaded a
	/// frame, whatever it takes.
	pub load_budget: Duration,
}

impl Default for CacheSettings {
	fn default() -> Self {
		Self {
			keep_unused: Duration::from_secs(30),
			memory_budget: 512 * 1024 * 1024,
			load_budget: Duration::from_millis(4),
		}
	}
}

/// What a cached asset has in common.
trait GpuAsset {
	/// What it is called in the log.
	const WHAT: &'static str;
	fn bytes(&self) -> u64;
}

impl GpuAsset for GpuMesh {
	const WHAT: &'static str = "model";

	fn bytes(&self) -> u64 {
		Self::bytes(self)
	}
}

impl GpuAsset for GpuTexture {
	const WHAT: &'static str = "texture";

	fn bytes(&self) -> u64 {
		Self::bytes(self)
	}
}

impl GpuAsset for GpuMaterial {
	const WHAT: &'static str = "material";

	fn bytes(&self) -> u64 {
		Self::bytes(self)
	}
}

enum Slot<T> {
	Loading,
	Ready(T),
	Failed,
}

struct Entry<T> {
	slot: Slot<T>,
	last_used: Instant,
}

impl<T> Entry<T> {
	const fn state(&self) -> AssetState {
		match self.slot {
			Slot::Loading => AssetState::Loading,
			Slot::Ready(_) => AssetState::Ready,
			Slot::Failed => AssetState::Failed,
		}
	}
}

type Table<T> = HashMap<AssetId, Entry<T>>;

/// The GPU resources kept between frames. A resource of the world.
#[derive(Resource)]
pub struct GpuCache {
	device: wgpu::Device,
	queue: wgpu::Queue,
	pipelines: Pipelines,
	material_layout_id: LayoutId,
	material_layout: wgpu::BindGroupLayout,
	fallback: Fallbacks,
	meshes: Table<GpuMesh>,
	textures: Table<GpuTexture>,
	materials: Table<GpuMaterial>,
	/// The models in the pose of an entity.
	posed: HashMap<Entity, PosedMesh>,
	/// How many of them were written in the last frame.
	poses_written: usize,
	/// What was asked for and is not loaded yet, in the order it was asked.
	pending: VecDeque<(AssetKind, AssetId)>,
	/// The materials that use a texture: they go when it does.
	users: HashMap<AssetId, HashSet<AssetId>>,
	pinned: HashSet<AssetId>,
	settings: CacheSettings,
	/// The anisotropic filtering the textures are read with, 1 to 16.
	anisotropy: u16,
	/// Whether the textures that can be are compressed.
	compression: bool,
	/// The time of the frame ([`GpuCache::begin_frame`]).
	now: Instant,
	/// What the ready assets take of the GPU, in bytes.
	memory: u64,
	/// Where the shaders by name come from.
	sources: ShaderSources,
	/// The shaders compiled so far, by name and conditions.
	compiled: HashMap<ShaderKey, CompiledShader>,
	/// Failures already reported, so a broken file is one message.
	reported: HashSet<(ShaderKey, u64)>,
}

/// A shader by name and the conditions it is compiled with.
type ShaderKey = (String, Vec<(String, bool)>);

/// A shader that was made, and the version of the sources it came from.
struct CompiledShader {
	id: ShaderId,
	version: u64,
}

impl GpuCache {
	/// A cache on `device`, with its stand-ins made.
	pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, settings: CacheSettings) -> Self {
		let mut pipelines = Pipelines::new(device.clone());
		let material_layout_id = pipelines.layout(&materials::layout_entries());
		let material_layout = pipelines.get_layout(material_layout_id).cloned().unwrap_or_else(|| {
			device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
				label: Some("Zenith Material"),
				entries: &materials::layout_entries(),
			})
		});
		let fallback = Fallbacks::new(device, queue, &mut pipelines, &material_layout);
		Self {
			device: device.clone(),
			queue: queue.clone(),
			pipelines,
			material_layout_id,
			material_layout,
			fallback,
			meshes: HashMap::new(),
			textures: HashMap::new(),
			materials: HashMap::new(),
			posed: HashMap::new(),
			poses_written: 0,
			pending: VecDeque::new(),
			users: HashMap::new(),
			pinned: HashSet::new(),
			settings,
			anisotropy: 1,
			compression: true,
			now: Instant::now(),
			memory: 0,
			sources: ShaderSources::default(),
			compiled: HashMap::new(),
			reported: HashSet::new(),
		}
	}

	pub const fn settings(&self) -> &CacheSettings {
		&self.settings
	}

	pub const fn settings_mut(&mut self) -> &mut CacheSettings {
		&mut self.settings
	}

	pub const fn device(&self) -> &wgpu::Device {
		&self.device
	}

	pub const fn queue(&self) -> &wgpu::Queue {
		&self.queue
	}

	/// The stand-ins of lost assets.
	pub const fn fallback(&self) -> &Fallbacks {
		&self.fallback
	}

	/// A new frame begins at `now`: what is asked for from here on is used in
	/// it.
	pub const fn begin_frame(&mut self, now: Instant) {
		self.now = now;
	}

	/// What the ready assets take of the GPU, in bytes (the stand-ins are not
	/// counted).
	pub const fn memory(&self) -> u64 {
		self.memory
	}

	/// The anisotropic filtering the textures are read with, 1 (off) to 16.
	pub const fn anisotropy(&self) -> u16 {
		self.anisotropy
	}

	/// Reads the textures with anisotropic filtering of `level` from now on, 1
	/// (off) to 16 (see [`RenderSettings::anisotropic_filtering`]). Nothing is
	/// loaded again: the textures get other samplers, and the materials are
	/// bound to them anew.
	///
	/// [`RenderSettings::anisotropic_filtering`]: crate::RenderSettings::anisotropic_filtering
	pub fn set_anisotropy(&mut self, level: u16) {
		let level = level.clamp(1, 16);
		if self.anisotropy == level {
			return;
		}
		self.anisotropy = level;
		for entry in self.textures.values_mut() {
			if let Slot::Ready(texture) = &mut entry.slot {
				texture.set_anisotropy(&mut self.pipelines, level);
			}
		}
		for entry in self.materials.values_mut() {
			if let Slot::Ready(material) = &mut entry.slot {
				let textures = textures_of(&self.textures, &self.fallback, &material.textures);
				material.bind_again(&self.device, &self.material_layout, textures);
			}
		}
	}

	/// Compresses the textures that are loaded from now on, or not (see
	/// [`RenderSettings::texture_compression`]). The ones that are here are let
	/// go, with the materials that use them: they are loaded again when they
	/// are next asked for.
	///
	/// [`RenderSettings::texture_compression`]: crate::RenderSettings::texture_compression
	pub fn set_compression(&mut self, on: bool) {
		if self.compression == on {
			return;
		}
		self.compression = on;
		// Nothing changes on a GPU that has them as they are either way.
		if !compress::is_supported(&self.device) {
			return;
		}
		let ready: Vec<AssetId> = self
			.textures
			.iter()
			.filter(|(_, entry)| matches!(entry.slot, Slot::Ready(_)))
			.map(|(&id, _)| id)
			.collect();
		for id in ready {
			self.invalidate(id);
		}
	}

	// --- Assets -----------------------------------------------------------

	/// The model `id` is needed this frame.
	pub fn request_mesh(&mut self, id: AssetId) {
		if Self::mark(&mut self.meshes, id, self.now) {
			self.pending.push_back((AssetKind::Model, id));
		}
	}

	/// The texture `id` is needed this frame.
	pub fn request_texture(&mut self, id: AssetId) {
		if Self::mark(&mut self.textures, id, self.now) {
			self.pending.push_back((AssetKind::Texture, id));
		}
	}

	/// The material `id` is needed this frame, and so are its textures.
	pub fn request_material(&mut self, id: AssetId) {
		if Self::mark(&mut self.materials, id, self.now) {
			self.pending.push_back((AssetKind::Material, id));
		} else if let Some(Entry {
			slot: Slot::Ready(material),
			..
		}) = self.materials.get(&id)
		{
			for texture in material.textures.iter().flatten() {
				if let Some(entry) = self.textures.get_mut(texture) {
					entry.last_used = self.now;
				}
			}
		}
	}

	/// Marks `id` used at `now`. `true`: it was not there, and is `Loading`
	/// now.
	fn mark<T>(table: &mut Table<T>, id: AssetId, now: Instant) -> bool {
		if let Some(entry) = table.get_mut(&id) {
			entry.last_used = now;
			return false;
		}
		table.insert(
			id,
			Entry {
				slot: Slot::Loading,
				last_used: now,
			},
		);
		true
	}

	/// How many assets wait to be loaded.
	pub fn pending(&self) -> usize {
		self.pending.len()
	}

	/// Loads what was asked for, in the order it was asked, until `budget`
	/// is spent (`None`: all of it). Returns how many were loaded. What did
	/// not fit stays `Loading` for the next call.
	pub fn load(&mut self, project: &Project, registry: &AssetRegistry, budget: Option<Duration>) -> usize {
		let start = Instant::now();
		let mut loaded = 0;
		while let Some((kind, id)) = self.pending.pop_front() {
			if loaded > 0 && budget.is_some_and(|budget| start.elapsed() >= budget) {
				self.pending.push_front((kind, id));
				break;
			}
			let waiting = match kind {
				AssetKind::Model => self.meshes.get(&id).map(Entry::state),
				AssetKind::Texture => self.textures.get(&id).map(Entry::state),
				AssetKind::Material => self.materials.get(&id).map(Entry::state),
				AssetKind::RenderGraph | AssetKind::Animator | AssetKind::Retarget => None,
			};
			// Loaded on the way (a texture of a material), or let go since.
			if waiting != Some(AssetState::Loading) {
				continue;
			}
			match kind {
				AssetKind::Model => {
					let mesh = self.make_mesh(project, registry, id);
					settle(&mut self.meshes, &mut self.memory, id, mesh);
				}
				AssetKind::Texture => self.load_texture(project, registry, id),
				AssetKind::Material => {
					let material = self.make_material(project, registry, id);
					settle(&mut self.materials, &mut self.memory, id, material);
				}
				AssetKind::RenderGraph | AssetKind::Animator | AssetKind::Retarget => {}
			}
			loaded += 1;
		}
		loaded
	}

	fn make_mesh(&self, project: &Project, registry: &AssetRegistry, id: AssetId) -> ZResult<GpuMesh> {
		let data = load::mesh(project, registry, id)?;
		GpuMesh::upload(&self.device, &label(registry, id), &data)
	}

	fn load_texture(&mut self, project: &Project, registry: &AssetRegistry, id: AssetId) {
		let texture = load::texture(project, registry, id).and_then(|(image, mut settings)| {
			settings.compress &= self.compression;
			GpuTexture::upload(
				&self.device,
				&self.queue,
				&mut self.pipelines,
				&label(registry, id),
				&image,
				&settings,
			)
		});
		let texture = texture.map(|mut texture| {
			texture.set_anisotropy(&mut self.pipelines, self.anisotropy);
			texture
		});
		settle(&mut self.textures, &mut self.memory, id, texture);
	}

	fn make_material(&mut self, project: &Project, registry: &AssetRegistry, id: AssetId) -> ZResult<GpuMaterial> {
		let data = load::material(project, registry, id)?;
		if data.layer.is_some() && data.detail.is_some() {
			zenith_log::warn!(
				"{}: a material with a layer has no detail (they use the same textures)",
				label(registry, id)
			);
		}
		if data.triplanar.is_some() && data.parallax.is_some() {
			zenith_log::warn!(
				"{}: a material that is laid on from three sides has no depth from a height map",
				label(registry, id)
			);
		}
		for texture in TextureSlot::ALL.into_iter().filter_map(|slot| slot.of(&data)) {
			self.users.entry(texture).or_default().insert(id);
			Self::mark(&mut self.textures, texture, self.now);
			if self.textures.get(&texture).map(Entry::state) == Some(AssetState::Loading) {
				self.load_texture(project, registry, texture);
			}
		}
		let asked = TextureSlot::ALL.map(|slot| slot.of(&data));
		let textures = textures_of(&self.textures, &self.fallback, &asked);
		Ok(GpuMaterial::create(
			&self.device,
			&self.material_layout,
			&label(registry, id),
			&data,
			textures,
		))
	}

	/// Where `id` is in the cache, if it was asked for.
	pub fn state(&self, id: AssetId) -> Option<AssetState> {
		self.meshes
			.get(&id)
			.map(Entry::state)
			.or_else(|| self.textures.get(&id).map(Entry::state))
			.or_else(|| self.materials.get(&id).map(Entry::state))
	}

	/// The assets that could not be loaded, in a fixed order.
	pub fn failed(&self) -> Vec<AssetId> {
		fn of<T>(table: &Table<T>) -> impl Iterator<Item = AssetId> + '_ {
			let failed = table.iter().filter(|(_, entry)| matches!(entry.slot, Slot::Failed));
			failed.map(|(id, _)| *id)
		}
		let mut failed: Vec<AssetId> = of(&self.meshes)
			.chain(of(&self.textures))
			.chain(of(&self.materials))
			.collect();
		failed.sort_unstable();
		failed
	}

	/// The model `id` to draw: the cube if it failed, `None` while it loads
	/// or if it was never asked for.
	pub fn mesh(&self, id: AssetId) -> Option<&GpuMesh> {
		match self.meshes.get(&id)?.slot {
			Slot::Ready(ref mesh) => Some(mesh),
			Slot::Failed => Some(&self.fallback.cube),
			Slot::Loading => None,
		}
	}

	/// The texture `id`: the checker if it failed, `None` while it loads or
	/// if it was never asked for.
	pub fn texture(&self, id: AssetId) -> Option<&GpuTexture> {
		match self.textures.get(&id)?.slot {
			Slot::Ready(ref texture) => Some(texture),
			Slot::Failed => Some(&self.fallback.checker),
			Slot::Loading => None,
		}
	}

	/// The material `id`: the standard one if it failed, `None` while it
	/// loads or if it was never asked for.
	pub fn material(&self, id: AssetId) -> Option<&GpuMaterial> {
		match self.materials.get(&id)?.slot {
			Slot::Ready(ref material) => Some(material),
			Slot::Failed => Some(&self.fallback.material),
			Slot::Loading => None,
		}
	}

	/// The file of `id` changed: it is dropped, with the materials that use
	/// it, and loaded again when it is next asked for.
	pub fn invalidate(&mut self, id: AssetId) {
		self.remove(id);
		for material in self.users.remove(&id).unwrap_or_default() {
			self.remove(material);
		}
	}

	fn remove(&mut self, id: AssetId) {
		let freed = take(&mut self.meshes, id) + take(&mut self.textures, id) + take(&mut self.materials, id);
		self.memory = self.memory.saturating_sub(freed);
	}

	/// The assets that failed are tried again (a manual reload).
	pub fn reload_failed(&mut self) {
		retry(&mut self.meshes, AssetKind::Model, &mut self.pending);
		retry(&mut self.textures, AssetKind::Texture, &mut self.pending);
		retry(&mut self.materials, AssetKind::Material, &mut self.pending);
	}

	/// `id` is never evicted (preloading). It still has to be asked for to be
	/// loaded.
	pub fn pin(&mut self, id: AssetId) {
		self.pinned.insert(id);
	}

	pub fn unpin(&mut self, id: AssetId) {
		self.pinned.remove(&id);
	}

	// --- Pipelines --------------------------------------------------------

	/// The shaders, layouts, samplers and pipelines.
	pub const fn pipelines(&self) -> &Pipelines {
		&self.pipelines
	}

	pub const fn pipelines_mut(&mut self) -> &mut Pipelines {
		&mut self.pipelines
	}

	/// The shaders by name.
	pub const fn sources(&self) -> &ShaderSources {
		&self.sources
	}

	pub const fn sources_mut(&mut self) -> &mut ShaderSources {
		&mut self.sources
	}

	/// The shader `name` from [`GpuCache::sources`], made the first time it
	/// is asked for (and again if its text changed). `None`: no such shader.
	pub fn named_shader(&mut self, name: &str) -> Option<ShaderId> {
		self.named_shader_with(name, &[])
	}

	/// The shader `name` compiled with the WESL `conditions` (`@if(name)`).
	///
	/// Made the first time, and again when the sources change. One that is
	/// missing or does not compile is not an error of the device: the last
	/// version that compiled stays, else the engine's copy stands in, else
	/// (a shader of the project) the magenta one, with a message once.
	/// `None` only if even those fail.
	pub fn named_shader_with(&mut self, name: &str, conditions: &[(&str, bool)]) -> Option<ShaderId> {
		let mut conditions: Vec<(String, bool)> = conditions
			.iter()
			.map(|&(condition, on)| (condition.to_owned(), on))
			.collect();
		conditions.sort();
		let key = (name.to_owned(), conditions);
		let version = self.sources.version();
		if let Some(done) = self.compiled.get(&key)
			&& done.version == version
		{
			return Some(done.id);
		}
		let label = shader_label(&key);
		let id = match crate::shaders::compile::compile(name, &self.sources, &key.1) {
			Ok(wgsl) => self.pipelines.shader(&label, &wgsl),
			Err(e) => {
				if self.reported.insert((key.clone(), version)) {
					zenith_log::warn!("{e}");
				}
				if let Some(last) = self.compiled.get(&key) {
					last.id
				} else {
					self.stand_in(name, &key, &label)?
				}
			}
		};
		self.compiled.insert(key, CompiledShader { id, version });
		Some(id)
	}

	/// The engine's copy of `name`, or the magenta shader.
	fn stand_in(&mut self, name: &str, key: &ShaderKey, label: &str) -> Option<ShaderId> {
		let engine = ShaderSources::engine();
		if crate::shaders::is_engine(name) {
			let wgsl = crate::shaders::compile::compile(name, &engine, &key.1).ok()?;
			return Some(self.pipelines.shader(label, &wgsl));
		}
		let wgsl = crate::shaders::compile::compile(crate::shaders::MAGENTA, &engine, &[]).ok()?;
		Some(self.pipelines.shader(label, &wgsl))
	}

	/// See [`Pipelines::shader`].
	pub fn shader(&mut self, name: &str, source: &str) -> ShaderId {
		self.pipelines.shader(name, source)
	}

	/// See [`Pipelines::layout`].
	pub fn layout(&mut self, entries: &[wgpu::BindGroupLayoutEntry]) -> LayoutId {
		self.pipelines.layout(entries)
	}

	pub fn get_layout(&self, id: LayoutId) -> Option<&wgpu::BindGroupLayout> {
		self.pipelines.get_layout(id)
	}

	/// The layout of bind group 1, the material ([`materials`]).
	pub const fn material_layout(&self) -> LayoutId {
		self.material_layout_id
	}

	/// See [`Pipelines::sampler`].
	pub fn sampler(&mut self, key: &SamplerKey) -> wgpu::Sampler {
		self.pipelines.sampler(key)
	}

	/// See [`Pipelines::pipeline`].
	pub fn pipeline(&mut self, key: &PipelineKey) -> PipelineId {
		self.pipelines.pipeline(key)
	}

	/// See [`Pipelines::compute_pipeline`].
	pub fn compute_pipeline(&mut self, key: &ComputeKey) -> ComputePipelineId {
		self.pipelines.compute_pipeline(key)
	}

	pub fn get_compute_pipeline(&self, id: ComputePipelineId) -> Option<&wgpu::ComputePipeline> {
		self.pipelines.get_compute_pipeline(id)
	}

	pub fn get_pipeline(&self, id: PipelineId) -> Option<&wgpu::RenderPipeline> {
		self.pipelines.get_pipeline(id)
	}
}

/// The name of `id` in labels and the log: its path.
fn label(registry: &AssetRegistry, id: AssetId) -> String {
	registry
		.get(id)
		.map_or_else(|| id.to_string(), |entry| entry.path.to_string())
}

/// The textures `asked` for by a material, in the order of
/// [`TextureSlot::ALL`]: a stand-in for the ones it has not, or that are not
/// ready.
fn textures_of<'a>(
	table: &'a Table<GpuTexture>,
	fallback: &'a Fallbacks,
	asked: &[Option<AssetId>; TextureSlot::ALL.len()],
) -> [&'a GpuTexture; TextureSlot::ALL.len()] {
	TextureSlot::ALL.map(|slot| {
		let asked = asked[slot as usize];
		match asked.and_then(|id| table.get(&id)).map(|entry| &entry.slot) {
			Some(Slot::Ready(texture)) => texture,
			_ => fallback.texture(slot, asked.is_some()),
		}
	})
}

/// Puts what loading `id` gave into its entry (if it is still there).
fn settle<T: GpuAsset>(table: &mut Table<T>, memory: &mut u64, id: AssetId, result: ZResult<T>) {
	let Some(entry) = table.get_mut(&id) else {
		return;
	};
	entry.slot = match result {
		Ok(asset) => {
			*memory += asset.bytes();
			Slot::Ready(asset)
		}
		Err(e) => {
			zenith_log::warn!("The {} {id} cannot be used, a stand-in is drawn instead: {e}", T::WHAT);
			Slot::Failed
		}
	};
}

/// Takes `id` out of `table`; what it took of the GPU.
fn take<T: GpuAsset>(table: &mut Table<T>, id: AssetId) -> u64 {
	match table.remove(&id) {
		Some(Entry {
			slot: Slot::Ready(asset),
			..
		}) => asset.bytes(),
		_ => 0,
	}
}

fn retry<T>(table: &mut Table<T>, kind: AssetKind, pending: &mut VecDeque<(AssetKind, AssetId)>) {
	for (&id, entry) in table.iter_mut() {
		if matches!(entry.slot, Slot::Failed) {
			entry.slot = Slot::Loading;
			pending.push_back((kind, id));
		}
	}
}

/// The name a shader is known by to the device: the conditions are in it.
fn shader_label(key: &ShaderKey) -> String {
	if key.1.is_empty() {
		return key.0.clone();
	}
	let on: Vec<&str> = key
		.1
		.iter()
		.filter(|(_, on)| *on)
		.map(|(name, _)| name.as_str())
		.collect();
	format!("{}#{}", key.0, on.join("+"))
}
