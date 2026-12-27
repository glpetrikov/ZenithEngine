//! Takes the keys out of a clip that are not missed.
//!
//! What counts is how far the body is from where it was in the model, not how
//! far a joint has turned: a degree in the hips moves the feet by centimeters,
//! a degree in a finger nothing. So each joint has as much room as what hangs
//! on it leaves, and the result is measured, not trusted.

use std::collections::BTreeMap;

use glam::{Mat4, Quat, Vec3, Vec4};
use zenith_renderer::assets::import::rig::{Key, Rig, Trs, sample};

use crate::ozz::Keys;

/// How far a clip may be from what was made ([`RigCache::set_tolerance`]).
///
/// [`RigCache::set_tolerance`]: crate::RigCache::set_tolerance
#[derive(Clone, Debug, PartialEq)]
pub struct Tolerance {
	/// How far the skin may be off, in meters. 0: every key stays.
	pub error: f32,
	/// How far from its joint the skin is, in meters: a turn of a joint is seen
	/// there.
	pub distance: f32,
	/// Joints that have to be closer (a hand that holds something), or that may
	/// be further off, in meters. What is above them is as exact as they need.
	pub joints: BTreeMap<String, f32>,
}

impl Default for Tolerance {
	fn default() -> Self {
		Self {
			error: 0.001,
			distance: 0.1,
			joints: BTreeMap::new(),
		}
	}
}

/// What a joint of a skeleton leaves for the keys of a clip.
struct Room {
	/// How far it may be off itself, in meters.
	own: f32,
	/// The same with all that hangs on it.
	error: f32,
	/// How far away the furthest thing is that hangs on it, in meters.
	reach: f32,
	/// How long a unit of its place is, in meters.
	unit: f32,
}

fn rooms(rig: &Rig, tolerance: &Tolerance) -> Vec<Room> {
	let rest = rig.rest();
	let unit = |matrix: &Mat4| matrix.determinant().abs().cbrt();
	let mut rooms: Vec<Room> = rig
		.joints
		.iter()
		.map(|joint| {
			let own = tolerance.joints.get(&joint.name).copied().unwrap_or(tolerance.error);
			Room {
				own,
				error: own,
				reach: tolerance.distance,
				unit: unit(joint.parent.map_or(&rig.root, |parent| &rest[parent])),
			}
		})
		.collect();
	// The children come after their parents.
	for (at, joint) in rig.joints.iter().enumerate().rev() {
		if let Some(parent) = joint.parent {
			let away = (rest[at].w_axis - rest[parent].w_axis).truncate().length();
			let (error, reach) = (rooms[at].error, rooms[at].reach + away);
			rooms[parent].error = rooms[parent].error.min(error);
			rooms[parent].reach = rooms[parent].reach.max(reach);
		}
	}
	rooms
}

/// Those of `keys` between which the others are where they would be anyway:
/// `off` is how far a value is from another one, `room` how far it may be.
pub fn thinned<T: Copy>(
	keys: &[Key<T>],
	room: f32,
	between: impl Fn(T, T, f32) -> T,
	off: impl Fn(T, T) -> f32,
) -> Vec<Key<T>> {
	let Some(last) = keys.len().checked_sub(1) else {
		return Vec::new();
	};
	let mut stays = vec![false; keys.len()];
	stays[0] = true;
	stays[last] = true;
	let mut open = vec![(0, last)];
	while let Some((from, to)) = open.pop() {
		let ((start, a), (end, b)) = (keys[from], keys[to]);
		let furthest = (from + 1..to)
			.map(|at| {
				let (time, value) = keys[at];
				let part = (time - start) / (end - start).max(1e-9);
				(at, off(between(a, b, part), value))
			})
			.max_by(|(_, a), (_, b)| a.total_cmp(b));
		if let Some((at, off)) = furthest
			&& (off > room || off.is_nan())
		{
			stays[at] = true;
			open.push((from, at));
			open.push((at, to));
		}
	}
	let mut keys: Vec<Key<T>> = keys
		.iter()
		.zip(stays)
		.filter_map(|(key, stays)| stays.then_some(*key))
		.collect();
	// One that does not move.
	if let [(_, first), (_, last)] = keys[..]
		&& off(first, last) <= room * 0.01
	{
		keys.pop();
	}
	keys
}

/// Where a joint is, `time` seconds into its keys.
fn local(keys: &Keys, time: f32, rest: Option<&Trs>) -> Trs {
	let now = Trs {
		translation: sample(&keys.translation, time, Vec3::lerp).unwrap_or_default(),
		rotation: sample(&keys.rotation, time, |a, b, t| a.slerp(b, t)).unwrap_or_default(),
		scale: sample(&keys.scale, time, Vec3::lerp).unwrap_or(Vec3::ONE),
	};
	// The keys of an additive clip are how it differs.
	rest.map_or(now, |rest| Trs {
		translation: rest.translation + now.translation,
		rotation: rest.rotation * now.rotation,
		scale: rest.scale * now.scale,
	})
}

/// How much further than it may be the worst joint of `now` is from where
/// `before` has it: over 1 is too far.
fn worst(rig: &Rig, rooms: &[Room], distance: f32, additive: bool, before: &[Keys], now: &[Keys]) -> f32 {
	/// More moments than this are not looked at.
	const MOST: usize = 600;
	let mut times: Vec<f32> = before
		.iter()
		.flat_map(|keys| {
			let places = keys.translation.iter().chain(&keys.scale).map(|(time, _)| *time);
			places.chain(keys.rotation.iter().map(|(time, _)| *time))
		})
		.collect();
	times.sort_by(f32::total_cmp);
	times.dedup();
	let every = times.len().div_ceil(MOST).max(1);

	let place = |tracks: &[Keys], time: f32, out: &mut Vec<Mat4>| {
		out.clear();
		for (joint, keys) in rig.joints.iter().zip(tracks) {
			let above = joint.parent.map_or(rig.root, |parent| out[parent]);
			out.push(above * local(keys, time, additive.then_some(&joint.rest)).matrix());
		}
	};
	let (mut a, mut b) = (Vec::new(), Vec::new());
	let mut worst = 0.0_f32;
	for time in times.into_iter().step_by(every) {
		place(before, time, &mut a);
		place(now, time, &mut b);
		for ((a, b), room) in a.iter().zip(&b).zip(rooms) {
			let off = (a.w_axis - b.w_axis).truncate().length();
			// The skin around the joint, on three sides of it.
			let skin = [a.x_axis - b.x_axis, a.y_axis - b.y_axis, a.z_axis - b.z_axis]
				.into_iter()
				.map(|axis| axis.truncate().length())
				.fold(0.0, f32::max);
			let size = a.x_axis.truncate().length().max(1e-9);
			worst = worst.max((skin / size).mul_add(distance, off) / room.own.max(1e-9));
		}
	}
	worst
}

/// `tracks` of `rig` with fewer keys, no further from the old ones than
/// `tolerance`. `additive`: they are how a clip differs from a pose.
pub fn thin(rig: &Rig, tracks: &mut [Keys], additive: bool, tolerance: &Tolerance) {
	/// The errors of the joints of a chain add up. This is what a joint of a
	/// long one gets at first; if it is too much, it gets less.
	const PARTS: [f32; 6] = [0.6, 0.35, 0.2, 0.1, 0.05, 0.02];
	if tolerance.error <= 0.0 {
		return;
	}
	let rooms = rooms(rig, tolerance);
	for part in PARTS {
		let thinner: Vec<Keys> = tracks
			.iter()
			.zip(&rooms)
			.map(|(keys, room)| {
				let error = room.error * part;
				let turned = |a: Quat, b: Quat| {
					let (a, b) = (Vec4::from(a), Vec4::from(b));
					// Half of a small angle is the way between the two.
					(a - b).length().min((a + b).length()) * 2.0 * room.reach
				};
				Keys {
					translation: thinned(&keys.translation, error, Vec3::lerp, |a, b| {
						(a - b).length() * room.unit
					}),
					rotation: thinned(&keys.rotation, error, |a, b, t| a.slerp(b, t), turned),
					scale: thinned(&keys.scale, error, Vec3::lerp, |a, b| (a - b).length() * room.reach),
				}
			})
			.collect();
		if worst(rig, &rooms, tolerance.distance, additive, tracks, &thinner) <= 1.0 {
			for (keys, thinner) in tracks.iter_mut().zip(thinner) {
				*keys = thinner;
			}
			return;
		}
	}
}

/// How many keys `tracks` have.
pub fn count(tracks: &[Keys]) -> usize {
	tracks
		.iter()
		.map(|keys| keys.translation.len() + keys.rotation.len() + keys.scale.len())
		.sum()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::person;

	fn tracks(rig: &Rig, clip: &str) -> Vec<Keys> {
		let mut tracks: Vec<Keys> = rig
			.joints
			.iter()
			.map(|joint| Keys {
				translation: vec![(0.0, joint.rest.translation)],
				rotation: vec![(0.0, joint.rest.rotation)],
				scale: vec![(0.0, joint.rest.scale)],
			})
			.collect();
		for track in rig
			.clips
			.iter()
			.filter(|of| of.name == clip)
			.flat_map(|clip| &clip.tracks)
		{
			let keys = &mut tracks[track.joint];
			if !track.translation.is_empty() {
				keys.translation.clone_from(&track.translation);
			}
			if !track.rotation.is_empty() {
				keys.rotation.clone_from(&track.rotation);
			}
		}
		tracks
	}

	/// How far the furthest joint is off, in meters, and how many keys of 100
	/// stay.
	fn thinned_to(clip: &str, tolerance: &Tolerance) -> (f32, usize) {
		let rig = person::rig();
		let before = tracks(&rig, clip);
		let mut now = before.clone();
		thin(&rig, &mut now, false, tolerance);
		let rooms = rooms(
			&rig,
			&Tolerance {
				error: 1.0,
				..Tolerance::default()
			},
		);
		(
			worst(&rig, &rooms, tolerance.distance, false, &before, &now),
			count(&now) * 100 / count(&before),
		)
	}

	#[test]
	fn a_clip_gets_smaller_and_stays_as_exact_as_asked() {
		for clip in ["Walk", "Run", "TurnLeft"] {
			let mut before = 100;
			for error in [0.0005, 0.002, 0.01] {
				let (off, left) = thinned_to(
					clip,
					&Tolerance {
						error,
						..Tolerance::default()
					},
				);
				assert!(off <= error, "{clip}: {off} m, not {error}");
				assert!(left <= before, "{clip}: {left} of 100 with {error}");
				before = left;
			}
			assert!(before < 50, "{clip}: {before} of 100 keys");
		}
	}

	#[test]
	fn nothing_is_lost_without_a_tolerance() {
		let (off, left) = thinned_to(
			"Walk",
			&Tolerance {
				error: 0.0,
				..Tolerance::default()
			},
		);
		assert!(off < 1e-9 && left == 100, "{off} {left}");
	}

	#[test]
	fn what_a_hand_needs_all_above_it_does() {
		let rig = person::rig();
		let off = |tolerance: &Tolerance| {
			let before = tracks(&rig, "Walk");
			let mut now = before.clone();
			thin(&rig, &mut now, false, tolerance);
			let at = |tracks: &[Keys], name: &str| {
				let mut joints: Vec<Mat4> = Vec::new();
				for (joint, keys) in rig.joints.iter().zip(tracks) {
					let above = joint.parent.map_or(rig.root, |parent| joints[parent]);
					joints.push(above * local(keys, 0.37, None).matrix());
				}
				joints[person::number(name)].w_axis.truncate()
			};
			["LeftHand", "LeftFoot"].map(|name| (at(&before, name) - at(&now, name)).length())
		};
		let mut tolerance = Tolerance {
			error: 0.03,
			..Tolerance::default()
		};
		let [hand, _] = off(&tolerance);
		tolerance.joints.insert("LeftHand".into(), 0.0002);
		let [exact, _] = off(&tolerance);
		assert!(exact < 0.0002 && hand > exact * 5.0, "{hand} {exact}");
	}

	#[test]
	fn a_line_needs_its_ends_only() {
		let keys: Vec<Key<f32>> = (0..=10_u8).map(|at| (f32::from(at), f32::from(at) * 2.0)).collect();
		let off = |a: f32, b: f32| (a - b).abs();
		let between = |a: f32, b: f32, t: f32| (b - a).mul_add(t, a);
		assert_eq!(thinned(&keys, 0.01, between, off), [(0.0, 0.0), (10.0, 20.0)]);
		let still = vec![(0.0, 1.0); 5];
		assert_eq!(thinned(&still, 0.01, between, off), [(0.0, 1.0)]);
		assert_eq!(thinned::<f32>(&[], 0.01, between, off).len(), 0);
	}
}
