//! The reflection probes of the world, and the camera that takes their
//! pictures.
//!
//! A picture is six views of the world, drawn by a graph of its own
//! (`probe_graph.json`), one a frame, before the cameras. The node
//! `zenith.reflections` of the next camera then makes them into one picture,
//! blurred for each roughness, and asks for more: without the node no picture
//! is taken.
//!
//! A probe is photographed when it is new, was moved or is asked to
//! ([`ReflectionProbe::refresh`]), and when assets were loaded: once soon, and
//! once more a while later, when the bounced light in the room has come to
//! rest. What shines in the second picture mirrors the first one.

use std::sync::{
	Mutex, MutexGuard, PoisonError,
	atomic::{AtomicU64, Ordering},
};

use bevy_ecs::{
	entity::Entity,
	resource::Resource,
	system::{Query, Res, ResMut},
};
use glam::{DVec3, Mat3, Quat, Vec3};
use zenith_components::IsActive;

use crate::{
	assets::AssetId,
	cache::GpuCache,
	components::{ClearMode, Projection, ReflectionProbe},
	extract::{ExtractedView, ExtractedViews, ViewSource, ViewTarget},
	graph::GraphId,
	passes::{
		atmosphere::{AirUniform, AtmosphereData, same_day},
		shared_light_field::SharedField,
	},
	places::{Placed, Places},
};

/// The most probes that are used at a time: those nearest to the camera.
pub const MOST: usize = 16;
/// The side of one of the six views, in pixels.
const FACE: u32 = 256;
/// How long nothing may have changed before a picture is taken, in frames.
const SETTLE: u64 = 10;
/// And how long after the first picture the second one is taken.
const LATER: u64 = 120;
/// The pictures that are taken after a change.
const ROUNDS: u8 = 2;
/// After so many frames without a node that asks no pictures are taken.
const FORGOTTEN: u64 = 4;

/// The render textures of the six views.
pub const FACES: [AssetId; 6] = {
	let mut faces = [AssetId::from_bytes([0; 16]); 6];
	let mut at = 0;
	while at < 6 {
		#[allow(clippy::cast_possible_truncation)] // six
		let last = at as u8;
		faces[at] = AssetId::from_bytes([
			0x5a, 0x1d, 0x02, 0x9e, 0x77, 0xc4, 0x4d, 0x31, 0x9f, 0x0b, 0x6e, 0x52, 0xd8, 0x13, 0xa6, last,
		]);
		at += 1;
	}
	faces
};

/// How the camera is turned for each of the six views.
pub fn face_turn(face: usize) -> Quat {
	use std::f32::consts::{FRAC_PI_2, PI};
	match face {
		0 => Quat::IDENTITY,
		1 => Quat::from_rotation_y(-FRAC_PI_2),
		2 => Quat::from_rotation_y(PI),
		3 => Quat::from_rotation_y(FRAC_PI_2),
		4 => Quat::from_rotation_x(FRAC_PI_2),
		_ => Quat::from_rotation_x(-FRAC_PI_2),
	}
}

/// A probe of the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundProbe {
	pub entity: Entity,
	pub position: DVec3,
	pub turn: Quat,
	pub probe: ReflectionProbe,
}

impl FoundProbe {
	/// What the picture depends on.
	const fn made_of(&self) -> (DVec3, u32) {
		(self.position, self.probe.refresh)
	}

	fn volume(&self) -> f32 {
		self.probe.size.iter().map(|side| side.max(0.0)).product()
	}
}

struct Slot {
	found: FoundProbe,
	/// When the next picture is taken.
	due: Option<u64>,
	rounds: u8,
}

/// What the passes and the systems both write.
#[derive(Default)]
struct Shared {
	/// The probe whose six views are drawn, for the node to put together.
	finished: Option<usize>,
	/// The probes that have a picture.
	ready: [bool; MOST],
	/// The pictures: a layer for each probe.
	pictures: Option<wgpu::Texture>,
	field: Option<SharedField>,
	/// With the frame it was given in.
	atmosphere: Option<(u64, AtmosphereData)>,
}

/// The reflection probes of the renderer.
#[derive(Resource, Default)]
pub struct ReflectionProbes {
	tick: u64,
	/// The frame in which a node asked for the probes last.
	asked: AtomicU64,
	slots: [Option<Slot>; MOST],
	/// The probe that is photographed, and the view that comes next.
	running: Option<(usize, usize)>,
	/// The sun and the air of the pictures.
	air: Option<AirUniform>,
	shared: Mutex<Shared>,
}

impl ReflectionProbes {
	fn lock(&self) -> MutexGuard<'_, Shared> {
		self.shared.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// Says that a node wants the probes.
	pub(crate) fn ask(&self) {
		self.asked.store(self.tick.max(1), Ordering::Relaxed);
	}

	/// The probe whose views are ready to be put together, given once.
	pub(crate) fn take_finished(&self) -> Option<usize> {
		self.lock().finished.take()
	}

	/// The picture of the probe in the slot `at` is there from now on.
	pub(crate) fn set_ready(&self, at: usize) {
		let mut shared = self.lock();
		if let Some(ready) = shared.ready.get_mut(at) {
			*ready = true;
		}
		drop(shared);
	}

	/// The texture of the pictures, made by `make` the first time.
	pub(crate) fn pictures(&self, make: impl FnOnce() -> wgpu::Texture) -> wgpu::Texture {
		self.lock().pictures.get_or_insert_with(make).clone()
	}

	/// Gives the light field of a camera to the pictures of the probes.
	pub(crate) fn share(&self, field: SharedField) {
		self.lock().field = Some(field);
	}

	pub(crate) fn shared_field(&self) -> Option<SharedField> {
		self.lock().field.clone()
	}

	/// Gives the atmosphere of a camera to the pictures of the probes.
	pub(crate) fn share_atmosphere(&self, atmosphere: AtmosphereData) {
		self.lock().atmosphere = Some((self.tick, atmosphere));
	}

	/// The atmosphere, if a camera still has one.
	pub(crate) fn shared_atmosphere(&self) -> Option<AtmosphereData> {
		let shared = self.lock().atmosphere.clone();
		let (given, atmosphere) = shared?;
		(self.tick <= given + FORGOTTEN).then_some(atmosphere)
	}

	/// The probes that have a picture and its layer, the smallest box first:
	/// it is the one that knows a place best.
	pub fn ready(&self) -> Vec<(usize, FoundProbe)> {
		let ready = self.lock().ready;
		let mut probes: Vec<_> = self
			.slots
			.iter()
			.enumerate()
			.filter(|(at, _)| ready[*at])
			.filter_map(|(at, slot)| Some((at, slot.as_ref()?.found.clone())))
			.collect();
		probes.sort_by(|(_, a), (_, b)| a.volume().total_cmp(&b.volume()));
		probes
	}

	/// Whether every probe has its picture, and none is to be taken again.
	pub fn is_settled(&self) -> bool {
		self.running.is_none()
			&& self.lock().finished.is_none()
			&& self.slots.iter().flatten().all(|slot| slot.due.is_none())
	}

	/// Goes on by a frame with the probes that are there. Returns the slot of
	/// the probe that is photographed in it, and the view.
	fn advance(&mut self, found: Vec<FoundProbe>, loading: bool) -> Option<(usize, usize)> {
		self.tick += 1;
		let tick = self.tick;
		let asked = *self.asked.get_mut();
		let shared = self.shared.get_mut().unwrap_or_else(PoisonError::into_inner);

		for (at, slot) in self.slots.iter_mut().enumerate() {
			let gone = slot
				.as_ref()
				.is_some_and(|slot| !found.iter().any(|found| found.entity == slot.found.entity));
			if gone {
				*slot = None;
				shared.ready[at] = false;
				if shared.finished == Some(at) {
					shared.finished = None;
				}
				if self.running.is_some_and(|(running, _)| running == at) {
					self.running = None;
				}
			}
		}
		for found in found {
			let same = self
				.slots
				.iter_mut()
				.flatten()
				.find(|slot| slot.found.entity == found.entity);
			if let Some(slot) = same {
				if slot.found.made_of() != found.made_of() {
					slot.due = Some(tick + SETTLE);
					slot.rounds = ROUNDS;
				}
				slot.found = found;
			} else if let Some(free) = self.slots.iter_mut().find(|slot| slot.is_none()) {
				*free = Some(Slot {
					found,
					due: Some(tick + SETTLE),
					rounds: ROUNDS,
				});
			}
		}
		// Another sun: the pictures are taken again one after the other, and
		// the old ones are used until then.
		let air = shared
			.atmosphere
			.as_ref()
			.filter(|(given, _)| tick <= given + FORGOTTEN)
			.map(|(_, atmosphere)| atmosphere.air);
		let same = match (&self.air, &air) {
			(Some(before), Some(now)) => same_day(before, now),
			(before, now) => before.is_none() && now.is_none(),
		};
		if !same {
			self.air = air;
			for slot in self.slots.iter_mut().flatten().filter(|slot| slot.due.is_none()) {
				slot.due = Some(tick + SETTLE);
				slot.rounds = 1;
			}
		}
		if loading {
			self.running = None;
			for slot in self.slots.iter_mut().flatten() {
				slot.due = Some(tick + SETTLE);
				slot.rounds = ROUNDS;
			}
		}

		if asked == 0 || tick > asked + FORGOTTEN {
			self.running = None;
			return None;
		}
		// The six views are one set of textures: the node has to take them
		// first.
		if shared.finished.is_some() {
			return None;
		}
		if self.running.is_none() {
			self.running = (0..)
				.zip(&self.slots)
				.filter_map(|(at, slot)| Some((slot.as_ref()?.due?, at)))
				.min()
				.filter(|(due, _)| *due <= tick)
				.map(|(_, at)| (at, 0));
		}
		let (at, face) = self.running?;
		self.running = (face + 1 < FACES.len()).then_some((at, face + 1));
		if self.running.is_none() {
			shared.finished = Some(at);
			if let Some(slot) = &mut self.slots[at] {
				slot.rounds = slot.rounds.saturating_sub(1);
				slot.due = (slot.rounds > 0).then_some(tick + LATER);
			}
		}
		Some((at, face))
	}
}

/// The probes of the world, and the view of the one that is photographed in
/// this frame. Runs after the cameras are extracted.
#[allow(clippy::needless_pass_by_value)] // a system takes its parameters by value
pub fn extract_reflection_probes(
	probes: Query<(Entity, &ReflectionProbe, Placed, Option<&IsActive>)>,
	places: Places,
	cache: Option<Res<GpuCache>>,
	mut views: ResMut<ExtractedViews>,
	mut kept: ResMut<ReflectionProbes>,
) {
	let eye = views.0.first().map(|view| (view.position, view.environment));
	let mut found: Vec<FoundProbe> = probes
		.iter()
		.filter(|(_, _, _, is_active)| is_active.is_none_or(IsActive::is_active))
		.map(|(entity, probe, placed, _)| {
			let place = places.of(placed);
			FoundProbe {
				entity,
				position: place.position,
				turn: place.turn(),
				probe: probe.clone(),
			}
		})
		.collect();
	if let Some((eye, _)) = eye {
		let far = |found: &FoundProbe| found.position.distance_squared(eye);
		found.sort_by(|a, b| far(a).total_cmp(&far(b)).then(a.entity.cmp(&b.entity)));
	}
	found.truncate(MOST);
	let loading = cache.is_some_and(|cache| cache.pending() > 0);
	let Some((at, face)) = kept.advance(found, loading) else {
		return;
	};
	let (Some(slot), Some((_, environment))) = (&kept.slots[at], eye) else {
		return;
	};
	views.0.insert(
		0,
		ExtractedView {
			source: ViewSource::Probe,
			position: slot.found.position,
			rotation: face_turn(face),
			projection: Projection::Perspective {
				fov_y: std::f32::consts::FRAC_PI_2,
				near: 0.05,
				far: 1000.0,
			},
			target: ViewTarget::Texture {
				id: FACES[face],
				size: (FACE, FACE),
			},
			viewport: None,
			order: i32::MIN,
			clear: ClearMode::Color([0.0; 4]),
			graph: Some(GraphId::PROBE),
			environment,
		},
	);
}

/// The way the box of a probe is turned: its columns are the axes of the box.
pub(crate) fn axes(found: &FoundProbe) -> [Vec3; 3] {
	let turn = Mat3::from_quat(found.turn);
	[turn.x_axis, turn.y_axis, turn.z_axis]
}

#[cfg(test)]
mod tests {
	use super::*;

	fn probe(number: u32, refresh: u32) -> FoundProbe {
		FoundProbe {
			entity: Entity::from_raw_u32(number).unwrap_or(Entity::PLACEHOLDER),
			position: DVec3::ZERO,
			turn: Quat::IDENTITY,
			probe: ReflectionProbe {
				refresh,
				..ReflectionProbe::default()
			},
		}
	}

	/// Runs `frames` frames, with a node that asks and takes, and counts the
	/// views that were drawn.
	fn run(probes: &mut ReflectionProbes, found: &[FoundProbe], loading: bool, frames: usize) -> usize {
		(0..frames)
			.filter(|_| {
				let view = probes.advance(found.to_vec(), loading);
				probes.ask();
				if let Some(at) = probes.take_finished() {
					probes.set_ready(at);
				}
				view.is_some()
			})
			.count()
	}

	#[test]
	fn a_probe_is_photographed_twice_and_then_left_alone() {
		let mut probes = ReflectionProbes::default();
		let found = [probe(1, 0)];
		assert_eq!(run(&mut probes, &found, true, 50), 0, "the assets are loading");
		assert_eq!(run(&mut probes, &found, false, 30), 6);
		assert_eq!(probes.ready().len(), 1);
		assert_eq!(
			run(&mut probes, &found, false, 200),
			6,
			"once more when the light is calm"
		);
		assert!(probes.is_settled());
		assert_eq!(run(&mut probes, &found, false, 500), 0);
		assert_eq!(run(&mut probes, &[probe(1, 1)], false, 500), 12, "it was asked to");
	}

	#[test]
	fn no_picture_is_taken_that_nobody_wants() {
		let mut probes = ReflectionProbes::default();
		let drawn = (0..100)
			.filter(|_| probes.advance(vec![probe(1, 0)], false).is_some())
			.count();
		assert_eq!(drawn, 0);
	}

	#[test]
	fn a_probe_that_is_gone_gives_its_place_to_another() {
		let mut probes = ReflectionProbes::default();
		run(&mut probes, &[probe(1, 0)], false, 400);
		assert_eq!(probes.ready().len(), 1);
		run(&mut probes, &[], false, 1);
		assert_eq!(probes.ready(), []);
		run(&mut probes, &[probe(2, 0)], false, 400);
		assert_eq!(probes.ready()[0].0, 0, "the first place is free again");
	}

	#[test]
	fn the_views_look_to_all_sides() {
		let sum: Vec3 = (0..6).map(|face| face_turn(face) * Vec3::NEG_Z).sum();
		assert!(sum.length() < 1e-5);
		assert!((face_turn(4) * Vec3::NEG_Z).abs_diff_eq(Vec3::Y, 1e-5));
	}
}
