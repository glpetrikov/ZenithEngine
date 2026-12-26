//! What a view shows in place of its picture: a buffer of its graph, or a count
//! ([`DebugViews`]).
//!
//! ```ignore
//! let mut views = world.resource_mut::<DebugViews>();
//! views.set(ViewSource::Host(1), DebugView::new(DebugShow::Depth).with("high", 20.0));
//! // The output `ao` of the node 25: a click on its pin in the graph editor.
//! views.set(ViewSource::Host(1), DebugView::new(DebugShow::Slot(SlotRef::new(NodeId(25), "ao"))));
//! views.clear(ViewSource::Host(1));
//! ```
//!
//! The graph of the view stays as it is. The view runs a copy with the node
//! `zenith.debug_view` in it, linked to what it needs ([`graph_with`]): only a
//! view that is looked at this way pays for it. A graph that has not what is
//! asked for says so in the log once, and the view shows its picture.

use std::collections::HashMap;

use bevy_ecs::resource::Resource;
use serde_json::{Map, Value};

use crate::{
	extract::ViewSource,
	graph::{FormatRule, GraphDesc, NodeId, OutputSource, PassRegistry, SizeRule, SlotKind, SlotRef},
	passes::{
		bounced_light::BOUNCED_FORMAT,
		depth_prepass::{ENTITY_FORMAT, NORMAL_FORMAT, VELOCITY_FORMAT},
	},
};

/// What to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugShow {
	/// How far a thing is.
	Depth,
	/// Which way a surface looks, in the world, with its normal map.
	Normal,
	Roughness,
	/// How far a pixel moved since the last frame.
	Velocity,
	/// A color for each entity.
	EntityId,
	/// How many surfaces are over each other.
	Overdraw,
	/// How many lights a pixel has to look at.
	Lights,
	/// Which cascade of the shadow of the sun a pixel reads.
	Cascades,
	/// Which mip level of its base color a surface shows.
	MipLevel,
	/// The triangles.
	Wireframe,
	/// A texture of the graph: an output of a node.
	Slot(SlotRef),
}

impl DebugShow {
	/// Every kind but [`DebugShow::Slot`], for a menu.
	pub const ALL: [Self; 10] = [
		Self::Depth,
		Self::Normal,
		Self::Roughness,
		Self::Velocity,
		Self::EntityId,
		Self::Overdraw,
		Self::Lights,
		Self::Cascades,
		Self::MipLevel,
		Self::Wireframe,
	];

	/// The mode of `zenith.debug_view` for it. That of a texture is chosen by
	/// its format, unless the parameters name one.
	pub const fn mode(&self) -> &'static str {
		match self {
			Self::Depth => "depth",
			Self::Normal => "normal",
			Self::Roughness => "roughness",
			Self::Velocity => "velocity",
			Self::EntityId => "entity_id",
			Self::Overdraw => "overdraw",
			Self::Lights => "lights",
			Self::Cascades => "cascades",
			Self::MipLevel => "mip_level",
			Self::Wireframe => "wireframe",
			Self::Slot(_) => "texture",
		}
	}
}

/// What to show, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DebugView {
	pub show: DebugShow,
	/// The parameters of `zenith.debug_view` (the palette, the range, ...), as
	/// a graph holds them. The editor finds them in the description of the
	/// pass.
	pub params: Map<String, Value>,
}

impl DebugView {
	pub fn new(show: DebugShow) -> Self {
		Self {
			show,
			params: Map::new(),
		}
	}

	/// Sets a parameter of `zenith.debug_view`.
	#[must_use]
	pub fn with(mut self, param: impl Into<String>, value: impl Into<Value>) -> Self {
		self.params.insert(param.into(), value.into());
		self
	}
}

impl From<DebugShow> for DebugView {
	fn from(show: DebugShow) -> Self {
		Self::new(show)
	}
}

/// The views that show something else than their picture. It belongs to the
/// host, like its views: it goes along to another world.
#[derive(Resource, Default, Debug)]
pub struct DebugViews(HashMap<ViewSource, DebugView>);

impl DebugViews {
	pub fn set(&mut self, view: ViewSource, show: impl Into<DebugView>) {
		self.0.insert(view, show.into());
	}

	/// The view shows its picture again.
	pub fn clear(&mut self, view: ViewSource) {
		self.0.remove(&view);
	}

	pub fn get(&self, view: ViewSource) -> Option<&DebugView> {
		self.0.get(&view)
	}
}

/// A copy of `desc` that shows `view` in place of the picture, and the node
/// that does.
///
/// # Errors
/// What `desc` lacks for it, to be shown to a person.
pub fn graph_with(desc: &GraphDesc, passes: &PassRegistry, view: &DebugView) -> Result<(GraphDesc, NodeId), String> {
	let mut graph = desc.clone();
	let node = graph.add_node("zenith.debug_view", [0.0, 0.0]);
	let mut mode = view.show.mode();
	// What the pass `from` is given, for the same input here.
	let of = |pass: &str, slot: &str| {
		let id = desc.nodes.iter().find(|node| node.pass == pass)?.id;
		source_of(desc, id, slot)
	};
	let gives = |pass: &str, slot: &str| {
		let id = desc.nodes.iter().find(|node| node.pass == pass)?.id;
		Some(SlotRef::new(id, slot))
	};
	let need = |found: Option<SlotRef>, what: &str| found.ok_or_else(|| format!("the graph has no {what}"));
	let prepass = |slot: &str| need(gives("zenith.depth_prepass", slot), "zenith.depth_prepass");
	match &view.show {
		DebugShow::Depth => tap(&mut graph, node, prepass("depth")?, true),
		// Those of the reflections: they have the normal map and the roughness
		// of the texture.
		DebugShow::Normal | DebugShow::Roughness => tap(&mut graph, node, prepass("gloss")?, false),
		DebugShow::Velocity => tap(&mut graph, node, prepass("velocity")?, false),
		DebugShow::EntityId => tap(&mut graph, node, prepass("entity_id")?, false),
		DebugShow::Lights => {
			tap(&mut graph, node, prepass("depth")?, true);
			let grid = need(gives("zenith.light_cull", "light_grid"), "zenith.light_cull")?;
			graph.connect(grid, SlotRef::new(node, "light_grid"));
		}
		DebugShow::Cascades => {
			tap(&mut graph, node, prepass("depth")?, true);
			let map = need(gives("zenith.shadow", "shadow_map"), "zenith.shadow")?;
			graph.connect(map, SlotRef::new(node, "shadow_map"));
		}
		DebugShow::Overdraw | DebugShow::MipLevel | DebugShow::Wireframe => {
			let meshes = of("zenith.opaque", "meshes").or_else(|| of("zenith.depth_prepass", "meshes"));
			graph.connect(need(meshes, "zenith.opaque")?, SlotRef::new(node, "meshes"));
			if let Some(transparent) = of("zenith.transparent", "meshes") {
				graph.connect(transparent, SlotRef::new(node, "transparent"));
			}
		}
		DebugShow::Slot(slot) => {
			let (depth, fitting) = texture_of(desc, passes, slot)?;
			mode = fitting;
			tap(&mut graph, node, slot.clone(), depth);
		}
	}

	// In front of the output of the graph; the frame around the selection stays
	// on top.
	let output = desc
		.nodes
		.iter()
		.find(|node| node.pass == "zenith.output")
		.ok_or("the graph has no zenith.output")?;
	let mut into = SlotRef::new(output.id, "color");
	let mut picture = source_of(desc, into.0, &into.1).ok_or("nothing is linked to zenith.output")?;
	while desc.node(picture.0).is_some_and(|node| node.pass == "zenith.outline") {
		into = SlotRef::new(picture.0, "color");
		picture = source_of(desc, into.0, &into.1).ok_or("nothing is linked to zenith.outline")?;
	}
	graph.connect(picture, SlotRef::new(node, "color"));
	graph.connect(SlotRef::new(node, "color"), into);

	if let Some(node) = graph.node_mut(node) {
		node.params.insert("mode".into(), mode.into());
		node.params.extend(view.params.clone());
	}
	Ok((graph, node))
}

/// What is linked to an input.
fn source_of(desc: &GraphDesc, node: NodeId, slot: &str) -> Option<SlotRef> {
	desc.links
		.iter()
		.find(|link| link.to.0 == node && link.to.1 == slot)
		.map(|link| link.from.clone())
}

/// Copies the texture `from` where it is made and gives the copy to `node`: it
/// may be drawn into again before the end of the graph.
fn tap(graph: &mut GraphDesc, node: NodeId, from: SlotRef, depth: bool) {
	let copy = graph.add_node("zenith.debug_tap", [0.0, 0.0]);
	graph.connect(from, SlotRef::new(copy, if depth { "depth" } else { "texture" }));
	graph.connect(SlotRef::new(copy, "copy"), SlotRef::new(node, "texture"));
}

/// Whether the output `slot` is a depth, and the mode that shows it best.
fn texture_of(desc: &GraphDesc, passes: &PassRegistry, slot: &SlotRef) -> Result<(bool, &'static str), String> {
	let mut at = slot.clone();
	// As many steps as there are nodes: a cycle ends, too.
	for _ in 0..=desc.nodes.len() {
		let node = desc
			.node(at.0)
			.ok_or_else(|| format!("the graph has no node {}", at.0))?;
		let pass = passes
			.get(&node.pass)
			.ok_or_else(|| format!("there is no pass {:?}", node.pass))?;
		let output = pass
			.output_named(&at.1)
			.ok_or_else(|| format!("{} has no output {:?}", node.pass, at.1))?;
		let depth = match output.kind {
			SlotKind::Color => false,
			SlotKind::Depth => true,
			_ => return Err(format!("{slot} is no texture")),
		};
		let (texture, through) = match &output.source {
			OutputSource::Create(texture) => (Some(texture), None),
			OutputSource::PassThrough(input) => (None, Some(input)),
			OutputSource::PassThroughOr(input, texture) => (Some(texture), Some(input)),
			OutputSource::CreateBuffer(_) | OutputSource::Data => return Err(format!("{slot} is no texture")),
		};
		if let Some(from) = through.and_then(|input| source_of(desc, at.0, input)) {
			at = from;
			continue;
		}
		let Some(texture) = texture else {
			return Err(format!("nothing is linked to what {slot} passes on"));
		};
		let mode = match texture.format {
			// A window cannot be read.
			FormatRule::ViewTarget => return Err(format!("{slot} is the finished picture itself")),
			// The depth of the camera. That of a light is no distance from the
			// eye.
			_ if depth && matches!(texture.size, SizeRule::View { .. }) => "depth",
			FormatRule::Fixed(NORMAL_FORMAT) => "normal",
			FormatRule::Fixed(VELOCITY_FORMAT) => "velocity",
			FormatRule::Fixed(ENTITY_FORMAT) => "entity_id",
			FormatRule::Fixed(BOUNCED_FORMAT) => "bounced_light",
			_ => "texture",
		};
		return Ok((depth, mode));
	}
	Err(format!("{slot} is in a cycle"))
}

#[cfg(test)]
#[allow(clippy::panic)] // a test that cannot go on fails
mod tests {
	use zenith_error::ZResult;

	use super::*;
	use crate::graph::{compile, registry};

	fn passes() -> PassRegistry {
		let mut passes = PassRegistry::new();
		crate::passes::register(&mut passes);
		passes
	}

	#[test]
	fn every_view_of_the_graphs_of_the_engine_compiles() -> ZResult<()> {
		let passes = passes();
		for text in [registry::BUILTIN_GRAPH, registry::EDITOR_GRAPH] {
			let desc = GraphDesc::parse(text)?;
			for show in DebugShow::ALL {
				let made = graph_with(&desc, &passes, &show.clone().into());
				let compiled = made.map(|(graph, node)| (compile(&graph, &passes), node));
				let Ok((Ok(compiled), node)) = &compiled else {
					panic!("{show:?} in {}: {compiled:?}", desc.name);
				};
				assert!(compiled.order().contains(node), "{show:?} is in the graph");
				assert_eq!(compiled.diagnostics(), [], "{show:?}");
			}
		}
		Ok(())
	}

	#[test]
	fn every_texture_of_the_graphs_of_the_engine_can_be_shown() -> ZResult<()> {
		let passes = passes();
		let mut shown = 0;
		for text in [registry::BUILTIN_GRAPH, registry::EDITOR_GRAPH] {
			let desc = GraphDesc::parse(text)?;
			for node in &desc.nodes {
				let Some(pass) = passes.get(&node.pass) else {
					panic!("no pass {}", node.pass);
				};
				for output in pass.outputs.iter().filter(|output| output.kind.is_texture()) {
					let slot = SlotRef::new(node.id, output.name.to_string());
					let made = graph_with(&desc, &passes, &DebugShow::Slot(slot.clone()).into());
					let (graph, _) = match made {
						Ok(made) => made,
						// The target of the view, and what the graph does not
						// make.
						Err(message) => {
							assert!(
								message.contains("the finished picture") || message.contains("nothing is linked"),
								"{} {slot}: {message}",
								node.pass
							);
							continue;
						}
					};
					let compiled = compile(&graph, &passes);
					assert!(compiled.is_ok(), "{} {slot}: {compiled:?}", node.pass);
					shown += 1;
				}
			}
		}
		assert!(shown > 40, "{shown} textures");
		Ok(())
	}

	#[test]
	fn a_graph_that_lacks_something_says_what() -> ZResult<()> {
		let passes = passes();
		let mut desc = GraphDesc::parse(registry::BUILTIN_GRAPH)?;
		let cull = desc.nodes.iter().find(|node| node.pass == "zenith.light_cull");
		let Some(cull) = cull.map(|node| node.id) else {
			panic!("the grid of lights is in the graph");
		};
		desc.remove_node(cull);
		let message = graph_with(&desc, &passes, &DebugShow::Lights.into());
		assert_eq!(message.err().as_deref(), Some("the graph has no zenith.light_cull"));
		let slot = DebugShow::Slot(SlotRef::new(cull, "light_grid"));
		assert!(graph_with(&desc, &passes, &slot.into()).is_err());
		Ok(())
	}

	#[test]
	fn a_texture_is_shown_by_what_it_holds() -> ZResult<()> {
		let passes = passes();
		let desc = GraphDesc::parse(registry::EDITOR_GRAPH)?;
		for (pass, slot, mode) in [
			("zenith.depth_prepass", "depth", "depth"),
			("zenith.sprites", "depth", "depth"),
			("zenith.shadow", "shadow_map", "texture"),
			("zenith.depth_prepass", "gloss", "normal"),
			("zenith.resolve", "resolved_velocity", "velocity"),
			("zenith.depth_prepass", "entity_id", "entity_id"),
			("zenith.bounced_light", "bounced_light", "bounced_light"),
			("zenith.ao", "ao", "texture"),
		] {
			let id = desc.nodes.iter().find(|node| node.pass == pass).map(|node| node.id);
			let found = id.map(|id| texture_of(&desc, &passes, &SlotRef::new(id, slot)).map(|(_, mode)| mode));
			assert_eq!(found, Some(Ok(mode)), "{pass}.{slot}");
		}
		Ok(())
	}
}
