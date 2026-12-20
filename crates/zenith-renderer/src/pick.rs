//! Picking: which entity is under a pixel of a view.
//!
//! The host (the editor) puts a [`PickRequest`] in the world and reads the
//! answer from [`PickResult`] a few frames later. The work is done by the
//! `zenith.pick` node of the graph of the view: it copies the one texel of
//! `entity_id` (after `zenith.resolve`, so one sample a pixel) under the pixel
//! into a small buffer, and the buffer is mapped without waiting for the GPU.
//! While there is no request the node copies nothing.
//!
//! The steps of a frame, in the render schedule:
//! 1. `collect` (start of the frame): an answer that came from the GPU becomes
//!    the [`PickResult`].
//! 2. the node reads the request, and if its view is the one asked for and the
//!    last query is done, records the copy.
//! 3. `finish` (end of the frame, the copy is submitted): the request is taken
//!    (`PickRequest` is `None` again, `PickResult` is `None`: the answer is not
//!    there yet), and the buffer is mapped.

use std::sync::{
	Arc, Mutex,
	atomic::{AtomicBool, AtomicU64, Ordering},
};

use bevy_ecs::{
	entity::{Entity, EntityIndex},
	resource::Resource,
	world::World,
};

/// Which pixel of which view to look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickQuery {
	/// The number of the view, as in `ViewSource::Host`.
	pub host: u32,
	/// The pixel in the pixels of the target of the view.
	pub pixel: (u32, u32),
}

/// The question the host asks. The renderer takes it (puts `None` back) when a
/// view starts to answer it.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PickRequest(pub Option<PickQuery>);

/// The answer: `None` while there is none, `Some(None)` for a click on
/// nothing, `Some(Some(entity))` for a hit. It is `None` again from the moment
/// a request is taken, until its answer comes.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PickResult(pub Option<Option<Entity>>);

/// No answer from the GPU yet.
const NONE: u64 = u64::MAX;

/// What the node and the callback of the GPU share.
pub(crate) struct Inner {
	/// A buffer for the one texel (a row of the alignment of copies).
	buffer: Mutex<Option<wgpu::Buffer>>,
	/// The node recorded a copy, or answered by itself, this frame.
	taken: AtomicBool,
	/// A copy was recorded and not yet mapped.
	copied: AtomicBool,
	/// The buffer is being mapped: it cannot be copied into.
	mapping: AtomicBool,
	/// What the GPU answered: the number of the entity plus 1, 0 for none.
	answer: AtomicU64,
}

/// The shared state of picking, a resource of the world.
#[derive(Resource, Clone)]
pub struct PickInbox(pub(crate) Arc<Inner>);

impl Default for PickInbox {
	fn default() -> Self {
		Self(Arc::new(Inner {
			buffer: Mutex::new(None),
			taken: AtomicBool::new(false),
			copied: AtomicBool::new(false),
			mapping: AtomicBool::new(false),
			answer: AtomicU64::new(NONE),
		}))
	}
}

impl PickInbox {
	/// A query is on its way: no new one can start.
	pub(crate) fn busy(&self) -> bool {
		self.0.copied.load(Ordering::Acquire)
			|| self.0.mapping.load(Ordering::Acquire)
			|| self.0.answer.load(Ordering::Acquire) != NONE
	}

	/// The buffer for the texel, made when first needed.
	pub(crate) fn buffer(&self, device: &wgpu::Device) -> Option<wgpu::Buffer> {
		let mut slot = self.0.buffer.lock().ok()?;
		Some(
			slot.get_or_insert_with(|| {
				device.create_buffer(&wgpu::BufferDescriptor {
					label: Some("Zenith Pick"),
					size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
					usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
					mapped_at_creation: false,
				})
			})
			.clone(),
		)
	}

	/// The node recorded the copy of the texel into [`buffer`](Self::buffer).
	pub(crate) fn copy_recorded(&self) {
		self.0.copied.store(true, Ordering::Release);
		self.0.taken.store(true, Ordering::Release);
	}

	/// The node knows the answer without the GPU (the pixel is not in the
	/// view).
	pub(crate) fn answer_now(&self, id: u32) {
		self.0.answer.store(u64::from(id), Ordering::Release);
		self.0.taken.store(true, Ordering::Release);
	}
}

/// The entity of an id the picture holds (its index plus 1), if it is still
/// there.
fn entity_of(world: &World, id: u32) -> Option<Entity> {
	let index = EntityIndex::from_raw_u32(id.checked_sub(1)?)?;
	world
		.entities()
		.is_index_spawned(index)
		.then(|| world.entities().resolve_from_index(index))
}

/// Start of the frame: an answer that came becomes the result.
pub fn collect(world: &mut World) {
	let Some(inbox) = world.get_resource::<PickInbox>().cloned() else {
		return;
	};
	let answer = inbox.0.answer.swap(NONE, Ordering::AcqRel);
	if answer == NONE {
		return;
	}
	let id = u32::try_from(answer).unwrap_or(0);
	let entity = entity_of(world, id);
	world.insert_resource(PickResult(Some(entity)));
}

/// End of the frame: the copy of the node is submitted, so the request is
/// taken and the buffer can be mapped.
pub fn finish(world: &mut World) {
	let Some(inbox) = world.get_resource::<PickInbox>().cloned() else {
		return;
	};
	if !inbox.0.taken.swap(false, Ordering::AcqRel) {
		return;
	}
	world.insert_resource(PickRequest(None));
	world.insert_resource(PickResult(None));
	if !inbox.0.copied.swap(false, Ordering::AcqRel) {
		return;
	}
	let Some(buffer) = inbox.0.buffer.lock().ok().and_then(|slot| slot.clone()) else {
		return;
	};
	inbox.0.mapping.store(true, Ordering::Release);
	let shared = Arc::clone(&inbox.0);
	let mapped = buffer.clone();
	buffer.map_async(wgpu::MapMode::Read, ..4, move |result| {
		let id = if result.is_ok() {
			let id = mapped.slice(..4).get_mapped_range().map_or(0, |range| {
				let bytes: [u8; 4] = range[..4].try_into().unwrap_or([0; 4]);
				u32::from_le_bytes(bytes)
			});
			mapped.unmap();
			id
		} else {
			0
		};
		shared.answer.store(u64::from(id), Ordering::Release);
		shared.mapping.store(false, Ordering::Release);
	});
}

/// The entities that get a frame around them (`zenith.outline`). The editor
/// writes it every frame; with nothing in it the node draws nothing.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct Outlined(pub Vec<Entity>);
