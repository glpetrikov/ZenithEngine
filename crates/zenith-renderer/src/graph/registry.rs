//! `GraphRegistry` and `GraphId`: the graphs of the renderer, and the built-in
//! one that stands in for a broken or missing graph.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use zenith_error::ZResult;

use super::{
	compile::{CompiledGraph, Diagnostic, Severity, compile},
	desc::{GraphDesc, NodeId},
	exec::ViewKey,
	pass::PassRegistry,
};
use crate::{
	assets::AssetId,
	debug_view::{self, DebugView},
};

/// A graph: the id of its asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GraphId(pub AssetId);

impl GraphId {
	/// The graph built into the engine (`builtin_graph.json`).
	pub const BUILTIN: Self = Self(AssetId::from_bytes([
		0xa8, 0x99, 0x40, 0x19, 0x68, 0xfe, 0x4b, 0x16, 0xa2, 0x2e, 0x92, 0xae, 0x91, 0x4b, 0xca, 0x9f,
	]));

	/// The graph the viewport of the editor runs: the built-in one with the
	/// grid, the gizmos and the outline (`editor_graph.json`).
	pub const EDITOR: Self = Self(AssetId::from_bytes([
		0xe7, 0xd1, 0xc3, 0xa2, 0x5b, 0x94, 0x4f, 0x0e, 0x8a, 0x16, 0x3c, 0x2d, 0x9b, 0x7f, 0x4e, 0x51,
	]));

	/// The graph that draws the views of a reflection probe
	/// (`probe_graph.json`).
	pub const PROBE: Self = Self(AssetId::from_bytes([
		0x5a, 0x1d, 0x02, 0x9e, 0x77, 0xc4, 0x4d, 0x31, 0x9f, 0x0b, 0x6e, 0x52, 0xd8, 0x13, 0xa6, 0xff,
	]));
}

/// The text of the built-in graph.
pub const BUILTIN_GRAPH: &str = include_str!("builtin_graph.json");

/// The text of the graph of the editor: the built-in one with its own passes
/// (`editor_graph.json`).
pub const EDITOR_GRAPH: &str = include_str!("editor_graph.json");

/// The text of the graph of the reflection probes.
pub const PROBE_GRAPH: &str = include_str!("probe_graph.json");

/// A graph of the registry: what it is, and what runs.
pub struct GraphEntry {
	pub desc: GraphDesc,
	/// The last version that compiled: it goes on running while an edit does
	/// not compile. `None`: no version ever compiled.
	pub compiled: Option<CompiledGraph>,
	/// What the last compiling found.
	pub diagnostics: Vec<Diagnostic>,
	/// Counts the times it was set.
	version: u64,
}

/// The graph of a view that shows something else than its picture.
struct DebugGraph {
	/// What it was made from.
	from: (GraphId, u64),
	view: DebugView,
	/// It, and its node `zenith.debug_view`. `None`: the graph has not what is
	/// asked for.
	made: Option<(CompiledGraph, NodeId)>,
}

/// The graphs of the renderer, compiled.
#[derive(Default)]
pub struct GraphRegistry {
	graphs: HashMap<GraphId, GraphEntry>,
	main: Option<GraphId>,
	debug: HashMap<ViewKey, DebugGraph>,
}

impl GraphRegistry {
	pub fn new() -> Self {
		Self::default()
	}

	/// Puts `desc` in (in place of the graph with its id) and compiles it. If
	/// it does not compile, the version that did before goes on running.
	/// Returns what compiling found.
	pub fn set(&mut self, desc: GraphDesc, passes: &PassRegistry) -> &[Diagnostic] {
		let id = GraphId(desc.uuid);
		let (compiled, diagnostics) = match compile(&desc, passes) {
			Ok(compiled) => {
				let diagnostics = compiled.diagnostics().to_vec();
				(Some(compiled), diagnostics)
			}
			Err(diagnostics) => (None, diagnostics),
		};
		for diagnostic in &diagnostics {
			match diagnostic.severity {
				Severity::Warning => zenith_log::warn!("The render graph {:?}: {diagnostic}", desc.name),
				Severity::Error => zenith_log::error!("The render graph {:?}: {diagnostic}", desc.name),
			}
		}
		let entry = self.graphs.entry(id).or_insert_with(|| GraphEntry {
			desc: desc.clone(),
			compiled: None,
			diagnostics: Vec::new(),
			version: 0,
		});
		entry.version += 1;
		entry.desc = desc;
		if compiled.is_some() {
			entry.compiled = compiled;
		}
		entry.diagnostics = diagnostics;
		&entry.diagnostics
	}

	/// Puts the built-in graph in.
	///
	/// # Errors
	/// The text of the built-in graph cannot be read (a bug of the engine).
	pub fn set_builtin(&mut self, passes: &PassRegistry) -> ZResult<&[Diagnostic]> {
		Ok(self.set(GraphDesc::parse(BUILTIN_GRAPH)?, passes))
	}

	/// Puts the graph of the editor in.
	///
	/// # Errors
	/// The text of the graph cannot be read (a bug of the engine).
	pub fn set_editor(&mut self, passes: &PassRegistry) -> ZResult<&[Diagnostic]> {
		Ok(self.set(GraphDesc::parse(EDITOR_GRAPH)?, passes))
	}

	/// Puts the graph of the reflection probes in.
	///
	/// # Errors
	/// The text of the graph cannot be read (a bug of the engine).
	pub fn set_probe(&mut self, passes: &PassRegistry) -> ZResult<&[Diagnostic]> {
		Ok(self.set(GraphDesc::parse(PROBE_GRAPH)?, passes))
	}

	/// Compiles every graph again (the passes changed: a plugin, a script).
	pub fn recompile(&mut self, passes: &PassRegistry) {
		let descs: Vec<GraphDesc> = self.graphs.values().map(|entry| entry.desc.clone()).collect();
		for desc in descs {
			self.set(desc, passes);
		}
	}

	pub fn remove(&mut self, id: GraphId) -> Option<GraphEntry> {
		if self.main == Some(id) {
			self.main = None;
		}
		self.graphs.remove(&id)
	}

	pub fn get(&self, id: GraphId) -> Option<&GraphEntry> {
		self.graphs.get(&id)
	}

	/// The graph of the cameras that do not name one. `None`: the built-in
	/// one.
	pub const fn main(&self) -> Option<GraphId> {
		self.main
	}

	pub const fn set_main(&mut self, main: Option<GraphId>) {
		self.main = main;
	}

	/// The graph a camera that asks for `wanted` runs: that one if it runs,
	/// else the main graph, else the built-in one.
	pub fn resolve(&mut self, wanted: Option<GraphId>) -> Option<(GraphId, &mut CompiledGraph)> {
		let id = [wanted, self.main, Some(GraphId::BUILTIN)]
			.into_iter()
			.flatten()
			.find(|id| self.graphs.get(id).is_some_and(|entry| entry.compiled.is_some()))?;
		let compiled = self.graphs.get_mut(&id)?.compiled.as_mut()?;
		Some((id, compiled))
	}

	/// Makes the graph for the view `key` ready that shows `view` in place of
	/// the picture of the graph [`resolve`](Self::resolve) gives for `wanted`:
	/// [`debug`](Self::debug) has it then, if that graph has what is asked for (the
	/// log says so once if it has not).
	pub(crate) fn prepare_debug(
		&mut self,
		wanted: Option<GraphId>,
		key: ViewKey,
		view: &DebugView,
		passes: &PassRegistry,
	) {
		let Some((id, _)) = self.resolve(wanted) else {
			return;
		};
		let Some(entry) = self.graphs.get(&id) else {
			return;
		};
		let from = (id, entry.version);
		if let Some(debug) = self.debug.get_mut(&key)
			&& debug.from == from
			&& debug.view.show == view.show
		{
			// Another palette or range is no other graph: nothing begins anew.
			if debug.view.params != view.params {
				debug.view = view.clone();
				if let (Some((compiled, node)), Ok((desc, _))) =
					(&mut debug.made, debug_view::graph_with(&entry.desc, passes, view))
					&& let Some(desc) = desc.node(*node)
				{
					compiled.set_params(*node, &desc.pass, &desc.params, passes);
				}
			}
		} else {
			let name = &entry.desc.name;
			let made = debug_view::graph_with(&entry.desc, passes, view)
				.map_err(|message| zenith_log::warn!("{name:?} cannot show {:?}: {message}", view.show))
				.ok()
				.and_then(|(desc, node)| {
					compile(&desc, passes)
						.map_err(|found| {
							for diagnostic in found {
								zenith_log::warn!("{name:?} cannot show {:?}: {diagnostic}", view.show);
							}
						})
						.ok()
						.map(|compiled| (compiled, node))
				});
			let view = view.clone();
			self.debug.insert(key, DebugGraph { from, view, made });
		}
	}

	/// The graph [`prepare_debug`](Self::prepare_debug) made for the view `key`.
	pub(crate) fn debug(&mut self, key: ViewKey) -> Option<&mut CompiledGraph> {
		self.debug.get_mut(&key)?.made.as_mut().map(|(compiled, _)| compiled)
	}

	/// Forgets the graphs of the views that show their picture again.
	pub(crate) fn retain_debug(&mut self, stays: impl Fn(ViewKey) -> bool) {
		self.debug.retain(|&key, _| stays(key));
	}

	/// The ids of the graphs, in a fixed order.
	pub fn ids(&self) -> Vec<GraphId> {
		let mut ids: Vec<GraphId> = self.graphs.keys().copied().collect();
		ids.sort();
		ids
	}

	pub fn len(&self) -> usize {
		self.graphs.len()
	}

	pub fn is_empty(&self) -> bool {
		self.graphs.is_empty()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_built_in_graph_has_its_own_id() -> ZResult<()> {
		assert_eq!(GraphId(GraphDesc::parse(BUILTIN_GRAPH)?.uuid), GraphId::BUILTIN);
		Ok(())
	}

	#[test]
	fn the_editor_graph_has_its_own_id_and_compiles() -> ZResult<()> {
		assert_eq!(GraphId(GraphDesc::parse(EDITOR_GRAPH)?.uuid), GraphId::EDITOR);
		let mut passes = PassRegistry::new();
		crate::passes::register(&mut passes);
		let mut graphs = GraphRegistry::new();
		assert_eq!(graphs.set_editor(&passes)?, []);
		assert!(
			graphs
				.get(GraphId::EDITOR)
				.is_some_and(|entry| entry.compiled.is_some())
		);
		Ok(())
	}
}
