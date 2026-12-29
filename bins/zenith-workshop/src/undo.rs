use gpui::{App, Global};

use crate::history::History;

/// A reversible editor action.
pub trait Command: 'static {
	#[allow(dead_code)]
	fn name(&self) -> String;
	fn apply(&mut self, cx: &mut App);
	fn revert(&mut self, cx: &mut App);
}

pub struct UndoStack {
	undo: History<Box<dyn Command>>,
	redo: History<Box<dyn Command>>,
}

impl Global for UndoStack {}

impl UndoStack {
	pub fn new(cap: usize) -> Self {
		Self {
			undo: History::new(cap),
			redo: History::new(cap),
		}
	}

	/// How many actions can be undone.
	pub fn undo_count(&self) -> usize {
		self.undo.len()
	}

	/// How many undone actions can be redone.
	pub fn redo_count(&self) -> usize {
		self.redo.len()
	}

	// undo.rs, in impl UndoStack
	/// What the next undo reverts.
	pub fn undo_name(&self) -> Option<String> {
		self.undo.last().map(|cmd| cmd.name())
	}

	/// What the next redo applies.
	pub fn redo_name(&self) -> Option<String> {
		self.redo.last().map(|cmd| cmd.name())
	}
}

/// Apply a command and remember it. A new action drops the redo branch.
pub fn execute(mut cmd: Box<dyn Command>, cx: &mut App) {
	cmd.apply(cx);
	record(cmd, cx);
}

/// Remember a command that is already applied (e.g. at the end of a drag).
pub fn record(cmd: Box<dyn Command>, cx: &mut App) {
	let stack = cx.global_mut::<UndoStack>();
	stack.undo.push(cmd);
	stack.redo.clear();
}

pub fn undo(cx: &mut App) {
	let Some(mut cmd) = cx.global_mut::<UndoStack>().undo.pop() else {
		return;
	};
	cmd.revert(cx);
	cx.global_mut::<UndoStack>().redo.push(cmd);
}

pub fn redo(cx: &mut App) {
	let Some(mut cmd) = cx.global_mut::<UndoStack>().redo.pop() else {
		return;
	};
	cmd.apply(cx);
	cx.global_mut::<UndoStack>().undo.push(cmd);
}
