//! The layers of an animator while it plays: what is in them, and how their
//! poses become one.

use glam::{Quat, Vec4};
use zenith_error::ZResult;
use zenith_renderer::assets::import::rig::sample;

use crate::{
	clip::{Motion as Moved, Variant},
	curves::PartCurve,
	mask::{self, MaskJoint},
	motion::ClipRef,
	ozz::{self, Pose},
	playing::{Part, Passed, Playing},
	rigs::LoadedRig,
	spring::Spring,
};

/// The most motions of one layer that are mixed. More of them is a game that
/// starts one every frame; the oldest are hardly seen by then.
const MAX_PLAYING: usize = 6;

/// How a layer is put over the ones under it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cover {
	pub weight: f32,
	pub weight_fade: f32,
	pub additive: bool,
	pub model_space: bool,
	pub mask: Vec<MaskJoint>,
}

#[derive(Default)]
pub struct LayerState {
	/// The newest is the last.
	pub playing: Vec<Playing>,
	pub cover: Cover,
	/// The weight the mask gives each joint; nothing for all of them.
	pub joints: Vec<f32>,
	/// `None` until the layer is first seen: it starts with all of its weight.
	weight: Option<Spring>,
}

impl LayerState {
	/// It is put over the others as `cover` says from now on.
	pub fn cover_as(&mut self, rig: &LoadedRig, cover: &Cover) {
		if self.cover.mask != cover.mask || self.joints.is_empty() {
			self.joints = mask::weights(&rig.rig, &cover.mask);
		}
		if self.cover != *cover {
			self.cover = cover.clone();
		}
		self.weight.get_or_insert_with(|| Spring::at(cover.weight));
	}

	/// The mask is for another skeleton now.
	pub fn remask(&mut self, rig: &LoadedRig) {
		self.joints = mask::weights(&rig.rig, &self.cover.mask);
	}

	/// How much it covers, 0 to 1.
	pub fn weight(&self) -> f32 {
		self.weight.map_or(0.0, |weight| weight.value).clamp(0.0, 1.0)
	}

	pub fn newest(&self) -> Option<&Playing> {
		self.playing.last()
	}

	/// `playing` fades in over what is played, in `fade` seconds.
	pub fn start(&mut self, mut playing: Playing, fade: f32) {
		// The first one is there at once.
		playing.fade = if self.playing.is_empty() { 0.0 } else { fade };
		playing.age = 0.0;
		self.playing.push(playing);
		if self.playing.len() > MAX_PLAYING {
			self.playing.remove(0);
		}
	}

	/// How much each of its motions has in the layer; the sum is 1.
	pub fn shares(&self) -> Vec<f32> {
		let mut left = 1.0;
		let mut shares: Vec<f32> = self
			.playing
			.iter()
			.rev()
			.map(|playing| {
				let share = left * playing.presence();
				left -= share;
				share
			})
			.collect();
		// Nothing is under the oldest.
		if let Some(oldest) = shares.last_mut() {
			*oldest += left;
		}
		shares.reverse();
		shares
	}

	/// Each clip that is there, and how much it has in the layer.
	fn parts(&self) -> Vec<(&Part, f32)> {
		self.playing
			.iter()
			.zip(self.shares())
			.flat_map(|(playing, share)| playing.parts.iter().map(move |part| (part, share * part.weight)))
			.filter(|(part, share)| part.baked.is_some() && *share > 0.0)
			.collect()
	}

	/// How much of each motion is played in a second. Those that go over into
	/// one another in step have one tempo, between their own.
	fn tempos(&self, shares: &[f32]) -> Vec<f64> {
		let mut tempos: Vec<f64> = self.playing.iter().map(Playing::tempo).collect();
		let mut from = 0;
		for at in 1..=self.playing.len() {
			if self.playing.get(at).is_some_and(|playing| playing.in_step) {
				continue;
			}
			let share: f64 = shares[from..at].iter().map(|share| f64::from(*share)).sum();
			if at - from > 1 && share > 0.0 {
				let sum: f64 = (from..at).map(|at| f64::from(shares[at]) * tempos[at]).sum();
				tempos[from..at].fill(sum / share);
			}
			from = at;
		}
		tempos
	}

	/// `step` seconds go by. `parameter` gives the values its motions follow,
	/// `passed` is told what the leading clip of the newest motion went over.
	pub fn go_on(
		&mut self,
		step: f32,
		parameter: impl Fn(&str) -> f32,
		mut passed: impl FnMut(&ClipRef, &Part, Passed, bool),
	) -> Moved {
		if let Some(weight) = &mut self.weight {
			weight.follow(self.cover.weight, self.cover.weight_fade, step.abs());
		}
		for playing in &mut self.playing {
			playing.age += step.abs();
			let values = playing
				.motion
				.parameters()
				.map(|name| if name.is_empty() { 0.0 } else { parameter(name) });
			playing.follow(values, step.abs());
			if let Some(speed) = playing.match_speed.as_deref().map(&parameter) {
				playing.keep_up(speed);
			}
			if let Some(turn) = playing.match_turn.as_deref().map(&parameter) {
				playing.turn_by(turn.to_radians());
			}
		}
		// What is covered fully is gone.
		if let Some(top) = self.playing.iter().rposition(|playing| playing.presence() >= 1.0) {
			self.playing.drain(..top);
		}
		let shares = self.shares();
		let newest = self.playing.len().saturating_sub(1);
		let tempos = self.tempos(&shares);
		let mut steps = Vec::with_capacity(shares.len());
		for (at, (playing, share)) in self.playing.iter_mut().zip(shares).enumerate() {
			let went = playing.go_on(f64::from(step) * tempos[at]);
			if playing.variant == Variant::InPlace {
				steps.push((share, went.moved));
			}
			if at == newest
				&& let Some((clip, went)) = went.leading
			{
				let motion = std::sync::Arc::clone(&playing.motion);
				if let (Some(of), Some(part)) = (motion.clips().get(clip), playing.parts.get(clip)) {
					passed(of, part, went, playing.is_finished());
				}
			}
		}
		Moved::mix(&steps)
	}

	/// Whether its steps carry the whole body.
	pub fn carries(&self) -> bool {
		!self.cover.additive && self.joints.is_empty() && self.playing.iter().any(|playing| !playing.is_empty())
	}

	/// Reads the poses of its clips.
	pub fn sample(&mut self) -> ZResult<()> {
		if self.weight() > 0.0 {
			for playing in &mut self.playing {
				playing.sample()?;
			}
		}
		Ok(())
	}

	/// How much the morph target `target` is on with this layer over `below`.
	pub fn morph(&self, target: usize, below: f32, rest: f32) -> f32 {
		let parts = self.parts();
		let track = |part: &Part| {
			let baked = part.baked.as_ref()?;
			let keys = baked.morphs.get(&target)?;
			let now = sample(keys, part.time, |a: f32, b, t| (b - a).mul_add(t, a))?;
			Some((now, keys.first().map_or(0.0, |(_, first)| *first)))
		};
		if parts.iter().all(|(part, _)| track(part).is_none()) {
			return below;
		}
		// What does not know the target leaves it at rest.
		let mut value = 0.0;
		let mut left = 1.0;
		for (part, share) in parts {
			let now = match (track(part), self.cover.additive) {
				(Some((now, first)), true) => now - first,
				(Some((now, _)), false) => now,
				(None, true) => 0.0,
				(None, false) => rest,
			};
			value = share.mul_add(now, value);
			left -= share;
		}
		if self.cover.additive {
			value.mul_add(self.weight(), below)
		} else {
			(left.max(0.0).mul_add(rest, value) - below).mul_add(self.weight(), below)
		}
	}
}

/// The value of the user track `name` in `layers`. A clip that does not have it
/// has zeros.
pub fn track(layers: &[LayerState], name: &str) -> Vec4 {
	let mut value = Vec4::ZERO;
	let mut last: Option<&PartCurve> = None;
	for layer in layers {
		let parts = layer.parts();
		let covered: f32 = parts.iter().map(|(_, share)| share).sum();
		let mut found = false;
		let mut sum = Vec4::ZERO;
		for (part, share) in &parts {
			if let Some(curve) = part.curves.iter().find(|curve| curve.name == name) {
				sum = curve.add(sum, curve.at(part.ratio()), *share);
				last = Some(curve);
				found = true;
			}
		}
		// A layer that covers the arms does not say how the feet are.
		if found || layer.joints.is_empty() && !layer.cover.additive {
			let weight = layer.weight();
			let under = value * covered.min(1.0).mul_add(-weight, 1.0);
			value = last.map_or(under, |curve| curve.add(under, sum, weight));
		}
	}
	last.map_or(value, |curve| curve.whole(value))
}

/// The poses of `layers` as one, from the first up.
pub fn mix(rig: &LoadedRig, layers: &[LayerState], out: &mut Pose) -> ZResult<()> {
	let mut below: Option<Pose> = None;
	let mut from = 0;
	for (at, layer) in layers.iter().enumerate() {
		if !layer.cover.model_space || layer.cover.additive || layer.weight() <= 0.0 {
			continue;
		}
		let parts = layer.parts();
		let covered: f32 = parts.iter().map(|(_, share)| share).sum();
		if covered <= 0.0 {
			continue;
		}
		let (mut base, mut over) = (Pose::default(), Pose::default());
		blend(rig, &layers[from..at], below.as_ref(), &mut base)?;
		let own: Vec<_> = parts
			.iter()
			.map(|(part, share)| ozz::Layer {
				pose: &part.pose,
				weight: share / covered,
				joints: None,
			})
			.collect();
		rig.skeleton.blend(&own, &[], &mut over)?;
		cover_in_model_space(rig, &mut base, &over, layer.weight() * covered.min(1.0), &layer.joints);
		below = Some(base);
		from = at + 1;
	}
	blend(rig, &layers[from..], below.as_ref(), out)
}

/// The mix of `layers` over `below`, each joint relative to its parent.
fn blend(rig: &LoadedRig, layers: &[LayerState], below: Option<&Pose>, out: &mut Pose) -> ZResult<()> {
	let joints = rig.rig.joints.len();
	// All joints have the same weights: the library has a faster way.
	let even = layers.iter().all(|layer| layer.joints.is_empty());
	// How much of each joint the layers above leave over.
	let mut left = vec![1.0_f32; if even { 1 } else { joints }];
	let mut covering: Vec<ozz::Layer<'_>> = Vec::new();
	let mut added: Vec<ozz::Layer<'_>> = Vec::new();
	for layer in layers.iter().rev() {
		let weight = layer.weight();
		if weight <= 0.0 {
			continue;
		}
		let of_joint = |at: usize| layer.joints.get(at).copied().unwrap_or(1.0);
		let mut covered = 0.0;
		// Those of one layer stay in their order, here from the last.
		for (part, share) in layer.parts().into_iter().rev() {
			covered += share;
			let mixed = if even {
				ozz::Layer {
					pose: &part.pose,
					weight: share * weight * left[0],
					joints: None,
				}
			} else {
				ozz::Layer {
					pose: &part.pose,
					weight: share * weight,
					joints: Some(left.iter().enumerate().map(|(at, left)| left * of_joint(at)).collect()),
				}
			};
			if layer.cover.additive {
				added.push(mixed);
			} else {
				covering.push(mixed);
			}
		}
		if !layer.cover.additive {
			for (at, left) in left.iter_mut().enumerate() {
				*left *= (covered * weight).mul_add(-of_joint(at), 1.0).max(0.0);
			}
		}
	}
	if let Some(below) = below {
		covering.push(if even {
			ozz::Layer {
				pose: below,
				weight: left[0],
				joints: None,
			}
		} else {
			ozz::Layer {
				pose: below,
				weight: 1.0,
				joints: Some(left),
			}
		});
	}
	// What is added is added from the first layer up.
	added.reverse();
	rig.skeleton.blend(&covering, &added, out)
}

/// Puts `over` over `base`: the turns of the joints are mixed as they are in
/// the model, so what the joints under them do does not add to them. `joints`
/// is how much of `weight` each has; empty: all.
fn cover_in_model_space(rig: &LoadedRig, base: &mut Pose, over: &Pose, weight: f32, joints: &[f32]) {
	/// The turns of a joint in the model: under the layer, of the layer, mixed.
	#[derive(Clone, Copy)]
	struct Turns {
		base: Quat,
		over: Quat,
		mixed: Quat,
	}

	let mut turns: Vec<Turns> = Vec::with_capacity(rig.rig.joints.len());
	for (at, joint) in rig.rig.joints.iter().enumerate() {
		let parent = joint
			.parent
			.and_then(|parent| turns.get(parent))
			.copied()
			.unwrap_or(Turns {
				base: Quat::IDENTITY,
				over: Quat::IDENTITY,
				mixed: Quat::IDENTITY,
			});
		let (own, of_layer) = (base.local(at), over.local(at));
		let weight = weight * joints.get(at).copied().unwrap_or(1.0);
		let (own_turn, of_layer_turn) = (parent.base * own.rotation, parent.over * of_layer.rotation);
		let mixed = if weight <= 0.0 {
			own_turn
		} else {
			own_turn.slerp(of_layer_turn, weight)
		};
		turns.push(Turns {
			base: own_turn,
			over: of_layer_turn,
			mixed,
		});
		if weight > 0.0 || parent.mixed != parent.base {
			let mut trs = own;
			trs.translation = own.translation.lerp(of_layer.translation, weight);
			trs.scale = own.scale.lerp(of_layer.scale, weight);
			trs.rotation = (parent.mixed.inverse() * mixed).normalize();
			base.set_local(at, &trs);
		}
	}
}
