//! Runs a world through a film.
//!
//! The clock is the recorder's: a frame of the film moves the world on by
//! `1 / fps` seconds, however long it takes to draw. The world only goes
//! forward; a shot that begins before the one in front of it has ended starts
//! the world anew and lets it run up to there.

use std::{collections::HashMap, ops::Range, sync::Arc, time::Duration};

use bevy_ecs::{entity::Entity, schedule::Schedule};
use half::f16;
use zenith_components::{IsActive, Name};
use zenith_error::{ZResult, ZenithError};
use zenith_filesystem::{Project, ZPath};
use zenith_renderer::{
	GpuCache, RenderSettings, Renderer,
	assets::{AssetId, AssetRegistry},
	clock::FrameClock,
	components::{Camera, CameraTarget},
	extract::ViewSource,
	graph::{GraphId, Severity},
	passes::film::{FilmNegatives, FilmTakes, Take},
	targets::RenderTargets,
	wgpu,
};
use zenith_world::{Time, World};

use crate::{
	graph,
	script::{Film, Moment},
};

/// How fast the clock of the exposure goes while the world stands and waits
/// for it, in seconds a picture.
const SETTLING: f32 = 0.1;
/// The time between two tiles of one picture. Nothing moves in it, but the
/// time does not stand still either, or what is in the middle of a change (a
/// level of detail that fades) would jump to its end.
const NO_TIME: f32 = 1.0e-9;
/// How many pictures more than the warm-up are drawn while assets are loading.
const PATIENCE: u32 = 1000;

/// A frame of a film.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
	/// Its number in the film, from 0.
	pub number: usize,
	pub size: (u32, u32),
	/// What is seen (sRGB), row by row.
	pub picture: Vec<[u8; 4]>,
	/// The light, linear and exposed but not tone mapped, if it was asked for
	/// ([`Recorder::with_light`]).
	pub light: Option<Vec<[f16; 4]>>,
}

/// A camera of the film.
struct Eye {
	name: String,
	entity: Entity,
	/// The texture it draws into.
	target: AssetId,
	/// How many pictures it has drawn in a row.
	drawn: u32,
}

/// Films a world.
pub struct Recorder {
	world: World,
	render: Schedule,
	film: Film,
	/// The world as it was given.
	start: Vec<u8>,
	eyes: Vec<Eye>,
	/// The number of the eye of each shot.
	seen_by: Vec<usize>,
	moments: Vec<Moment>,
	/// Tiles a side.
	tiles: u32,
	/// The size of one.
	size: (u32, u32),
	light: bool,
	/// How many frames the world is old.
	step: u64,
}

const fn wrong<T>(what: String) -> ZResult<T> {
	Err(ZenithError::Other(what))
}

impl Recorder {
	/// Films a world of `project` with the GPU of `renderer`
	/// ([`Renderer::without_window`]). `prepare` can add to the world what the
	/// game has besides the engine: components and systems.
	///
	/// # Errors
	/// If the world cannot be read, and as [`Recorder::new`].
	pub fn open(
		renderer: Renderer,
		project: &Arc<Project>,
		film: &Film,
		prepare: impl FnOnce(&mut World),
	) -> ZResult<Self> {
		let mut world = World::new("film");
		zenith_renderer::register_components(world.registry_mut());
		zenith_animation::register_components(world.registry_mut());
		zenith_renderer::install(&mut world, renderer, RenderSettings::default());
		zenith_renderer::install_project(&mut world, Arc::clone(project))?;
		zenith_animation::install(&mut world);
		let mut render = zenith_renderer::schedule();
		zenith_animation::add_systems(&mut render);
		prepare(&mut world);
		let path = ZPath::new(&film.world)?;
		if !project.exists(&path)? {
			return wrong(format!("there is no world {path}"));
		}
		world.restore_bytes(&project.read_bytes(&path)?)?;
		Self::new(world, render, film)
	}

	/// Films `world` as it is now, drawn by `render`. The world needs a
	/// renderer and the systems of the game, if there are any.
	///
	/// # Errors
	/// If the film cannot be filmed, a camera of it is not there, or its graph
	/// does not work.
	pub fn new(mut world: World, render: Schedule, film: &Film) -> ZResult<Self> {
		film.check()?;
		let start = world.snapshot_bytes()?;
		let Some(limit) = world
			.world()
			.get_resource::<Renderer>()
			.map(|renderer| renderer.device().limits().max_texture_dimension_2d)
		else {
			return wrong("a world without a renderer cannot be filmed".into());
		};
		let [width, height] = film.size;
		let needed = width.max(height).div_ceil(limit);
		let tiles = if film.tiles == 0 { needed } else { film.tiles };
		if tiles < needed {
			return wrong(format!(
				"{width} x {height} needs {needed} tiles a side: a texture of this GPU has {limit} pixels at most"
			));
		}
		if width % tiles != 0 || height % tiles != 0 {
			return wrong(format!(
				"{width} x {height} cannot be divided into {tiles} tiles a side"
			));
		}
		let mut eyes: Vec<Eye> = Vec::new();
		let mut seen_by = Vec::new();
		for shot in &film.shots {
			let known = eyes.iter().position(|eye| eye.name == shot.camera);
			seen_by.push(known.unwrap_or(eyes.len()));
			if known.is_none() {
				let mut id = *b"zenith-film-eye\0";
				id[15] = u8::try_from(eyes.len())
					.map_err(|_| ZenithError::Other("a film with more than 256 cameras".into()))?;
				eyes.push(Eye {
					name: shot.camera.clone(),
					entity: Entity::PLACEHOLDER,
					target: AssetId::from_bytes(id),
					drawn: 0,
				});
			}
		}
		let ecs = world.world_mut();
		if let Some(mut settings) = ecs.get_resource_mut::<RenderSettings>() {
			settings.render_scale = 100;
		}
		// What a frame needs is loaded before it is drawn, or how many frames
		// go by until then would be another number each time.
		if let Some(mut cache) = ecs.get_resource_mut::<GpuCache>() {
			cache.settings_mut().load_budget = Duration::MAX;
		}
		for resource in [
			World::keep_resource::<FrameClock>,
			World::keep_resource::<FilmTakes>,
			World::keep_resource::<FilmNegatives>,
		] {
			resource(&mut world);
		}
		let ecs = world.world_mut();
		ecs.insert_resource(FrameClock::default());
		ecs.insert_resource(FilmTakes::default());
		ecs.insert_resource(FilmNegatives::default());
		let mut recorder = Self {
			moments: film.moments(),
			world,
			render,
			film: film.clone(),
			start,
			eyes,
			seen_by,
			tiles,
			size: (width / tiles, height / tiles),
			light: false,
			step: 0,
		};
		recorder.begin()?;
		Ok(recorder)
	}

	/// The frames have their light too ([`Frame::light`]).
	#[must_use]
	pub fn with_light(mut self, light: bool) -> Self {
		self.light = light;
		if let Some(mut negatives) = self.world.world_mut().get_resource_mut::<FilmNegatives>() {
			negatives.wanted = light;
		}
		self
	}

	/// How many frames the film has.
	pub const fn len(&self) -> usize {
		self.moments.len()
	}

	pub const fn is_empty(&self) -> bool {
		self.moments.is_empty()
	}

	/// Films the frames of `range` (all: `0..recorder.len()`) and gives them to
	/// `out` one by one. What is before the range is not drawn, but the world
	/// runs through it.
	///
	/// # Errors
	/// The first error of `out`, or if something the film needs is missing: an
	/// asset that cannot be loaded, a camera that is gone.
	pub fn record(&mut self, range: Range<usize>, mut out: impl FnMut(Frame) -> ZResult<()>) -> ZResult<()> {
		if range.end > self.moments.len() || range.start >= range.end {
			return wrong(format!(
				"the film has the frames 0 to {}, not {} to {}",
				self.moments.len().saturating_sub(1),
				range.start,
				range.end.saturating_sub(1)
			));
		}
		for number in range.clone() {
			let coming = self.moments[number..range.end].to_vec();
			let now = coming[0];
			if now.step < self.step {
				self.world.restore_bytes(&self.start)?;
				self.begin()?;
			}
			while self.step < now.step {
				let next = self.coming(&coming, u64::from(self.film.warm_up));
				self.draw(&next, Take::rehearsal(self.film.samples, self.tiles), None);
				self.go_on(self.step + 1);
			}
			let frame = self.film_one(number, &coming)?;
			out(frame)?;
		}
		Ok(())
	}

	/// The world at its start, with the cameras of the film in it.
	fn begin(&mut self) -> ZResult<()> {
		self.step = 0;
		let pictures = self.film.samples.saturating_mul(self.tiles * self.tiles);
		let ecs = self.world.world_mut();
		ecs.insert_resource(Time::default());
		// No other camera draws into the window. Those that draw into a
		// texture of the world go on.
		let mut cameras = ecs.query::<(Entity, Option<&Name>, &Camera)>();
		let mut found: HashMap<String, Vec<(Entity, Option<GraphId>)>> = HashMap::new();
		let mut idle = Vec::new();
		for (entity, name, camera) in cameras.iter(ecs) {
			if let Some(name) = name.filter(|name| self.eyes.iter().any(|eye| eye.name == name.name)) {
				found.entry(name.name.clone()).or_default().push((entity, camera.graph));
			} else if matches!(camera.target, CameraTarget::Window) {
				idle.push(entity);
			}
		}
		for entity in idle {
			ecs.entity_mut(entity).insert(IsActive::new(false));
		}
		for eye in &mut self.eyes {
			let (entity, own) = match found.get(&eye.name).map(Vec::as_slice) {
				Some([one]) => *one,
				Some(_) => return wrong(format!("there is more than one camera {:?}", eye.name)),
				None => return wrong(format!("there is no camera {:?} in {}", eye.name, self.film.world)),
			};
			eye.entity = entity;
			eye.drawn = 0;
			let graph = {
				let mut renderer = ecs.resource_mut::<Renderer>();
				film_graph(&mut renderer, own, pictures)
					.map_err(|why| ZenithError::Other(format!("the camera {:?} cannot film: {why}", eye.name)))?
			};
			if let Some(mut camera) = ecs.get_mut::<Camera>(entity) {
				camera.graph = Some(graph);
				camera.viewport = None;
				camera.target = CameraTarget::Texture {
					id: eye.target,
					size: self.size.into(),
				};
			}
			ecs.entity_mut(entity).insert(IsActive::new(false));
		}
		self.world.update_systems(0.0);
		Ok(())
	}

	/// The eyes that are needed within `window` frames from now, without those
	/// after the world has to start anew.
	fn coming(&self, moments: &[Moment], window: u64) -> Vec<usize> {
		let mut eyes = Vec::new();
		let mut last = self.step;
		for moment in moments {
			if moment.step < last || moment.step > self.step + window {
				break;
			}
			last = moment.step;
			let eye = self.seen_by[moment.shot];
			if !eyes.contains(&eye) {
				eyes.push(eye);
			}
		}
		eyes
	}

	/// The time goes on to `frames` frames after the start.
	fn go_on(&mut self, frames: u64) {
		self.step = frames;
		self.run_to(frames as f64 * self.film.step());
	}

	/// The time goes on to `at` seconds after the start.
	fn run_to(&mut self, at: f64) {
		let ecs = self.world.world_mut();
		// Out of the time that is there, so what is lost in rounding does not
		// add up.
		let step = (at - ecs.resource::<Time>().elapsed) as f32;
		ecs.resource_mut::<FrameClock>().step = Some(step);
		self.world.update_systems(step);
	}

	/// Draws the world as it is with the `eyes`, all of them with `take`. The
	/// one that `films` is meant, the others only settle.
	fn draw(&mut self, eyes: &[usize], take: Take, films: Option<usize>) {
		let mut takes = FilmTakes::default();
		for (number, eye) in self.eyes.iter_mut().enumerate() {
			let draws = eyes.contains(&number);
			if draws {
				let rehearsal = films != Some(number);
				let sample = if rehearsal {
					eye.drawn % self.film.samples
				} else {
					take.sample
				};
				let take = Take {
					sample,
					rehearsal,
					..take
				};
				takes.0.insert(ViewSource::Entity(eye.entity), take);
				eye.drawn = eye.drawn.saturating_add(1);
			} else {
				eye.drawn = 0;
			}
			if let Some(mut active) = self.world.world_mut().get_mut::<IsActive>(eye.entity)
				&& active.active != draws
			{
				active.active = draws;
			}
		}
		let ecs = self.world.world_mut();
		ecs.insert_resource(takes);
		self.render.run(ecs);
	}

	/// The time stands still (`delta` seconds go by for what goes by the
	/// length of a frame), while the exposure has `settling` seconds.
	fn hold(&mut self, delta: f32, settling: f32) {
		let ecs = self.world.world_mut();
		ecs.resource_mut::<Time>().delta = delta;
		ecs.resource_mut::<FrameClock>().step = Some(settling);
	}

	/// Draws until the eye is used to what it sees and everything is loaded.
	fn settle(&mut self, eye: usize, others: &[usize]) -> ZResult<()> {
		let rehearsal = Take::rehearsal(self.film.samples, self.tiles);
		let loading = |world: &World| {
			let cache = world.world().get_resource::<GpuCache>();
			cache.is_some_and(|cache| cache.pending() > 0)
		};
		// The first picture asks for what is in it, and the second for what
		// the models of the first are made of.
		let least = self.film.warm_up.max(2);
		while self.eyes[eye].drawn < least || loading(&self.world) {
			if self.eyes[eye].drawn > least + PATIENCE {
				return wrong("the assets do not come: has the world a project?".into());
			}
			self.hold(0.0, SETTLING);
			self.draw(others, rehearsal, None);
		}
		let ecs = self.world.world();
		let failed = ecs.get_resource::<GpuCache>().map_or_default(GpuCache::failed);
		if failed.is_empty() {
			return Ok(());
		}
		let registry = ecs.get_resource::<AssetRegistry>();
		let names: Vec<String> = failed
			.iter()
			.map(|id| {
				let path = registry.and_then(|registry| registry.path(*id));
				path.map_or_else(|| id.to_string(), ToString::to_string)
			})
			.collect();
		wrong(format!("these assets cannot be loaded: {}", names.join(", ")))
	}

	/// Films the frame the world stands at.
	fn film_one(&mut self, number: usize, coming: &[Moment]) -> ZResult<Frame> {
		let eye = self.seen_by[coming[0].shot];
		let pictures = u64::from(self.film.samples * self.tiles * self.tiles);
		let eyes = self.coming(coming, u64::from(self.film.warm_up).div_ceil(pictures));
		self.settle(eye, &eyes)?;

		let (samples, tiles) = (self.film.samples, self.tiles);
		let (width, height) = (self.size.0 * tiles, self.size.1 * tiles);
		let pixels = width as usize * height as usize;
		let mut frame = Frame {
			number,
			size: (width, height),
			picture: vec![[0; 4]; pixels],
			light: self.light.then(|| vec![[f16::ZERO; 4]; pixels]),
		};
		let opens = self.step as f64 * self.film.step();
		let open = self.film.step() * self.film.shutter;
		for sample in 0..samples {
			if sample > 0 {
				self.run_to((f64::from(sample) / f64::from(samples)).mul_add(open, opens));
			}
			for tile in 0..tiles * tiles {
				if tile > 0 {
					self.hold(NO_TIME, 0.0);
				}
				let tile = (tile % tiles, tile / tiles);
				let take = Take {
					sample,
					samples,
					tiles,
					tile,
					rehearsal: false,
				};
				self.draw(&eyes, take, Some(eye));
				if sample + 1 == samples {
					self.develop(eye, tile, &mut frame)?;
				}
			}
		}
		self.go_on(self.step + 1);
		Ok(frame)
	}

	/// Puts what the eye has drawn into its place in `frame`.
	fn develop(&self, eye: usize, tile: (u32, u32), frame: &mut Frame) -> ZResult<()> {
		let eye = &self.eyes[eye];
		let ecs = self.world.world();
		let nothing = || ZenithError::Other(format!("the camera {:?} drew nothing", eye.name));
		let renderer = ecs.get_resource::<Renderer>().ok_or_else(nothing)?;
		let targets = ecs.get_resource::<RenderTargets>().ok_or_else(nothing)?;
		let target = targets.texture_target(eye.target).and_then(|id| targets.get(id));
		let texture = &target.ok_or_else(nothing)?.texture;
		let size = (texture.width(), texture.height());
		if size != self.size {
			return Err(nothing());
		}
		let place = |at: usize| {
			let (x, y) = (at as u32 % size.0, at as u32 / size.0);
			let (x, y) = (x * self.tiles + tile.0, y * self.tiles + tile.1);
			y as usize * frame.size.0 as usize + x as usize
		};
		let swapped = matches!(
			texture.format(),
			wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
		);
		for (at, pixel) in read::<4>(renderer, texture)?.into_iter().enumerate() {
			let [r, g, b, a] = pixel;
			frame.picture[place(at)] = if swapped { [b, g, r, a] } else { pixel };
		}
		if let Some(light) = &mut frame.light {
			let negatives = ecs.get_resource::<FilmNegatives>().ok_or_else(nothing)?;
			let texture = negatives.get(ViewSource::Entity(eye.entity)).ok_or_else(nothing)?;
			let width = frame.size.0 as usize;
			for (at, p) in read::<8>(renderer, &texture)?.into_iter().enumerate() {
				let (x, y) = (at as u32 % size.0, at as u32 / size.0);
				let (x, y) = (x * self.tiles + tile.0, y * self.tiles + tile.1);
				light[y as usize * width + x as usize] =
					[[p[0], p[1]], [p[2], p[3]], [p[4], p[5]], [p[6], p[7]]].map(f16::from_le_bytes);
			}
		}
		Ok(())
	}
}

/// The graph that films in place of the one a camera names. It is made once for
/// each graph.
fn film_graph(renderer: &mut Renderer, own: Option<GraphId>, pictures: u32) -> ZResult<GraphId> {
	let graphs = renderer.graphs();
	let id = [own, graphs.main(), Some(GraphId::BUILTIN)]
		.into_iter()
		.flatten()
		.find(|id| graphs.get(*id).is_some_and(|entry| entry.compiled.is_some()));
	if let Some(own) = own
		&& id != Some(own)
	{
		return wrong(format!("its render graph {own:?} is missing or does not work"));
	}
	let Some(entry) = id.and_then(|id| graphs.get(id)) else {
		return wrong("there is no render graph".into());
	};
	let mut desc = entry.desc.clone();
	let mut bytes = *desc.uuid.as_bytes();
	for (byte, mark) in bytes.iter_mut().zip(b"zenith-film") {
		*byte ^= mark;
	}
	desc.uuid = AssetId::from_bytes(bytes);
	desc.name = format!("{} (film)", desc.name);
	let id = GraphId(desc.uuid);
	if renderer.graphs().get(id).is_some() {
		return Ok(id);
	}
	if !graph::prepare(&mut desc, pictures) {
		return wrong("its render graph has no end".into());
	}
	let errors: Vec<String> = renderer
		.set_graph(desc)
		.iter()
		.filter(|found| found.severity == Severity::Error)
		.map(ToString::to_string)
		.collect();
	if errors.is_empty() {
		Ok(id)
	} else {
		wrong(errors.join("; "))
	}
}

/// The pixels of `texture`, `N` bytes each, once the GPU has drawn them.
fn read<const N: usize>(renderer: &Renderer, texture: &wgpu::Texture) -> ZResult<Vec<[u8; N]>> {
	let failed = |why: &dyn std::fmt::Display| ZenithError::Other(format!("a picture cannot be read: {why}"));
	let device = renderer.device();
	let (width, height) = (texture.width(), texture.height());
	let row = width * N as u32;
	let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
	let buffer = device.create_buffer(&wgpu::BufferDescriptor {
		label: Some("Zenith Film"),
		size: u64::from(padded) * u64::from(height),
		usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
		mapped_at_creation: false,
	});
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
	encoder.copy_texture_to_buffer(
		texture.as_image_copy(),
		wgpu::TexelCopyBufferInfo {
			buffer: &buffer,
			layout: wgpu::TexelCopyBufferLayout {
				offset: 0,
				bytes_per_row: Some(padded),
				rows_per_image: Some(height),
			},
		},
		texture.size(),
	);
	renderer.queue().submit([encoder.finish()]);
	let (told, heard) = std::sync::mpsc::channel();
	buffer.map_async(wgpu::MapMode::Read, .., move |result| drop(told.send(result)));
	device
		.poll(wgpu::PollType::wait_indefinitely())
		.map_err(|e| failed(&e))?;
	heard.recv().map_err(|e| failed(&e))?.map_err(|e| failed(&e))?;
	let bytes = buffer.get_mapped_range(..).map_err(|e| failed(&e))?;
	let mut pixels = Vec::with_capacity(width as usize * height as usize);
	for line in bytes.chunks_exact(padded as usize) {
		pixels.extend_from_slice(line[..row as usize].as_chunks::<N>().0);
	}
	Ok(pixels)
}
