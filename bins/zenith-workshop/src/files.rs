use std::{
	collections::HashSet,
	path::{Path, PathBuf},
};

use gpui::{
	ClickEvent, Context, Div, Entity, MouseButton, NavigationDirection, Stateful, Window, div, prelude::*, px, svg,
};

use crate::{
	assets,
	text_input::{TextInput, TextInputEvent},
	theme,
};

struct Item {
	path: PathBuf,
	name: String,
	depth: usize,
	is_dir: bool,
	has_folders: bool,
}

pub struct Files {
	root: PathBuf,
	/// The folder shown in the grid.
	current: PathBuf,

	back: Vec<PathBuf>,
	forward: Vec<PathBuf>,
	selected: Option<PathBuf>,
	expanded: HashSet<PathBuf>,
	folders: Vec<Item>,
	entries: Vec<Item>,
	query: String,
	search: Entity<TextInput>,
}

/// Until "Open Project" exists: a path from the command line or the sandbox.
pub fn default_root() -> PathBuf {
	std::env::args_os().nth(1).map_or_else(
		|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Sandbox/Test/Assets"),
		PathBuf::from,
	)
}

fn name_of(path: &Path) -> String {
	path.file_name()
		.map(|name| name.to_string_lossy().into_owned())
		.unwrap_or_default()
}

/// Folders first, then by name.
fn read(dir: &Path, depth: usize) -> Vec<Item> {
	let Ok(read) = std::fs::read_dir(dir) else {
		return Vec::new();
	};
	let mut items: Vec<Item> = read
		.flatten()
		.map(|entry| Item {
			is_dir: entry.path().is_dir(),
			name: entry.file_name().to_string_lossy().into_owned(),
			path: entry.path(),
			depth,
			has_folders: false,
		})
		.collect();
	items.sort_by_key(|item| (!item.is_dir, item.name.to_lowercase()));
	items
}

/// Everything under `dir` whose name contains `query`.
fn search(dir: &Path, query: &str, depth: usize, found: &mut Vec<Item>) {
	for item in read(dir, 0) {
		// The limit protects from symlink loops.
		if item.is_dir && depth < 16 {
			search(&item.path, query, depth + 1, found);
		}
		if item.name.to_lowercase().contains(query) {
			found.push(item);
		}
	}
}

impl Files {
	pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
		let search = cx.new(|cx| TextInput::new(cx).placeholder("Search..."));
		cx.subscribe(&search, Self::on_search).detach();

		let mut files = Self {
			current: root.clone(),
			expanded: HashSet::from([root.clone()]),
			root,
			back: Vec::new(),
			forward: Vec::new(),
			selected: None,
			folders: Vec::new(),
			entries: Vec::new(),
			query: String::new(),
			search,
		};
		files.refresh();
		files
	}

	fn on_search(&mut self, search: Entity<TextInput>, event: &TextInputEvent, cx: &mut Context<Self>) {
		match event {
			TextInputEvent::Changed => self.query = search.read(cx).text().to_string(),
			TextInputEvent::Cancelled => {
				search.update(cx, |search, cx| search.set_text("", cx));
				self.query.clear();
			}
			TextInputEvent::Submitted => return,
		}
		self.refresh();
		cx.notify();
	}

	pub fn refresh(&mut self) {
		let root = Item {
			path: self.root.clone(),
			name: name_of(&self.root),
			depth: 0,
			is_dir: true,
			has_folders: false,
		};
		let mut folders = Vec::new();
		self.push_folder(root, &mut folders);
		self.folders = folders;

		self.entries = if self.query.is_empty() {
			read(&self.current, 0)
		} else {
			let mut found = Vec::new();
			search(&self.current, &self.query.to_lowercase(), 0, &mut found);
			found
		};
	}

	fn push_folder(&self, mut item: Item, folders: &mut Vec<Item>) {
		let (path, depth) = (item.path.clone(), item.depth);
		item.has_folders = std::fs::read_dir(&path).is_ok_and(|read| read.flatten().any(|entry| entry.path().is_dir()));
		folders.push(item);

		if self.expanded.contains(&path) {
			for child in read(&path, depth + 1).into_iter().filter(|child| child.is_dir) {
				self.push_folder(child, folders);
			}
		}
	}

	/// Shows a folder without touching the history.
	fn show(&mut self, path: PathBuf, cx: &mut Context<Self>) {
		let parents = path
			.ancestors()
			.skip(1)
			.take_while(|parent| parent.starts_with(&self.root));
		self.expanded.extend(parents.map(Path::to_path_buf));
		self.current = path;
		self.selected = None;
		self.query.clear();
		self.search.update(cx, |search, cx| search.set_text("", cx));
		self.refresh();
		cx.notify();
	}

	fn open(&mut self, path: PathBuf, cx: &mut Context<Self>) {
		if path != self.current {
			self.back.push(self.current.clone());
			self.forward.clear();
		}
		self.show(path, cx);
	}

	fn go_back(&mut self, cx: &mut Context<Self>) {
		if let Some(path) = self.back.pop() {
			self.forward.push(self.current.clone());
			self.show(path, cx);
		}
	}

	fn go_forward(&mut self, cx: &mut Context<Self>) {
		if let Some(path) = self.forward.pop() {
			self.back.push(self.current.clone());
			self.show(path, cx);
		}
	}

	fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
		let Some(path) = self.folders.get(index).map(|item| item.path.clone()) else {
			return;
		};
		if !self.expanded.remove(&path) {
			self.expanded.insert(path);
		}
		self.refresh();
		cx.notify();
	}

	fn click_entry(&mut self, index: usize, clicks: usize, cx: &mut Context<Self>) {
		let Some(item) = self.entries.get(index) else {
			return;
		};
		let (path, is_dir) = (item.path.clone(), item.is_dir);

		if is_dir && clicks == 2 {
			self.open(path, cx);
		} else {
			self.selected = Some(path);
			cx.notify();
		}
	}

	fn tree_row(&self, index: usize, item: &Item, cx: &mut Context<Self>) -> Stateful<Div> {
		let hover = theme::color(cx, "files.hover");
		let selected = theme::color(cx, "files.selected");
		let text = theme::color(cx, "files.text");
		let folder = theme::color(cx, "files.folder");
		let path = item.path.clone();
		let arrow = if self.expanded.contains(&item.path) {
			assets::ARROW_DOWN
		} else {
			assets::ARROW_RIGHT
		};

		// Keeps its width when empty, so names stay aligned.
		let toggle = div()
			.id(("arrow", index))
			.flex_none()
			.size(px(14.0))
			.flex()
			.items_center()
			.justify_center()
			.when(item.has_folders, |toggle| {
				toggle
					.child(svg().path(arrow).size(px(10.0)).text_color(text))
					.on_click(cx.listener(move |this, _, _, cx| {
						// Otherwise the row would also get the click.
						cx.stop_propagation();
						this.toggle(index, cx);
					}))
			});

		div()
			.id(("folder", index))
			.flex()
			.items_center()
			.gap_1()
			.py_0p5()
			.pl(px(6.0 + 14.0 * item.depth as f32))
			.hover(move |style| style.bg(hover))
			.when(self.current == item.path, |row| row.bg(selected))
			.child(toggle)
			.child(svg().path(assets::FOLDER).flex_none().size(px(14.0)).text_color(folder))
			.child(item.name.clone())
			.on_click(cx.listener(move |this, _, _, cx| this.open(path.clone(), cx)))
	}

	fn tile(&self, index: usize, item: &Item, cx: &mut Context<Self>) -> Stateful<Div> {
		let hover = theme::color(cx, "files.hover");
		let selected = theme::color(cx, "files.selected");
		let (icon, color) = if item.is_dir {
			(assets::FOLDER, theme::color(cx, "files.folder"))
		} else {
			(assets::FILE, theme::color(cx, "files.text"))
		};

		div()
			.id(("entry", index))
			.flex()
			.flex_col()
			.w(px(96.0))
			.rounded(theme::length(cx, "files.rounding"))
			.hover(move |style| style.bg(hover))
			.when(self.selected.as_ref() == Some(&item.path), |tile| tile.bg(selected))
			.child(
				div()
					.h(px(68.0))
					.flex()
					.items_center()
					.justify_center()
					.child(svg().path(icon).size(px(52.0)).text_color(color)),
			)
			.child(
				div()
					.w_full()
					.px_1()
					.pb_1()
					.text_center()
					.truncate()
					.child(item.name.clone()),
			)
			.on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
				this.click_entry(index, event.click_count(), cx);
			}))
	}

	fn nav_button(&self, id: &'static str, icon: &'static str, enabled: bool, cx: &Context<Self>) -> Stateful<Div> {
		let hover = theme::color(cx, "files.hover");

		div()
			.id(id)
			.flex_none()
			.size(px(20.0))
			.flex()
			.items_center()
			.justify_center()
			.rounded(theme::length(cx, "files.rounding"))
			.hover(move |style| style.bg(hover))
			.when(!enabled, |button| button.opacity(0.35))
			.child(
				svg()
					.path(icon)
					.size(px(10.0))
					.text_color(theme::color(cx, "files.text")),
			)
	}

	/// The clickable path: "Assets / Models / Cube".
	fn crumbs(&self, cx: &mut Context<Self>) -> Vec<Div> {
		let hover = theme::color(cx, "files.hover");
		let mut paths: Vec<PathBuf> = self
			.current
			.ancestors()
			.take_while(|path| path.starts_with(&self.root))
			.map(Path::to_path_buf)
			.collect();
		paths.reverse();

		paths
			.into_iter()
			.enumerate()
			.map(|(index, path)| {
				let crumb = div()
					.id(("crumb", index))
					.px_1()
					.hover(move |style| style.bg(hover))
					.child(name_of(&path))
					.on_click(cx.listener(move |this, _, _, cx| this.open(path.clone(), cx)));
				div().flex().when(index > 0, |part| part.child("/")).child(crumb)
			})
			.collect()
	}
}

impl Render for Files {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let border = theme::color(cx, "border");
		let rows: Vec<_> = self
			.folders
			.iter()
			.enumerate()
			.map(|(index, item)| self.tree_row(index, item, cx))
			.collect();
		let tiles: Vec<_> = self
			.entries
			.iter()
			.enumerate()
			.map(|(index, item)| self.tile(index, item, cx))
			.collect();

		let tree = div()
			.id("tree")
			.flex_none()
			.h_full()
			.w(theme::length(cx, "files.tree_width"))
			.overflow_y_scroll()
			.py_1()
			.border_r_1()
			.border_color(border)
			.children(rows);

		let header = div()
			.flex()
			.items_center()
			.gap_1()
			.px_2()
			.py_1()
			.border_b_1()
			.border_color(border)
			.child(
				self.nav_button("back", assets::ARROW_LEFT, !self.back.is_empty(), cx)
					.on_click(cx.listener(|this, _, _, cx| this.go_back(cx))),
			)
			.child(
				self.nav_button("forward", assets::ARROW_RIGHT, !self.forward.is_empty(), cx)
					.on_click(cx.listener(|this, _, _, cx| this.go_forward(cx))),
			)
			.child(
				div()
					.flex_1()
					.min_w_0()
					.flex()
					.overflow_hidden()
					.children(self.crumbs(cx)),
			)
			.child(div().flex_none().w(px(180.0)).child(self.search.clone()));

		let grid = div()
			.id("grid")
			.flex_1()
			.min_h_0()
			.overflow_y_scroll()
			.child(div().flex().flex_wrap().gap_2().p_2().children(tiles));

		div()
			.flex_none()
			.h(theme::length(cx, "files.height"))
			.flex()
			.border_t_1()
			.border_color(border)
			.bg(theme::color(cx, "files.background"))
			.text_size(theme::length(cx, "files.font_size"))
			.on_mouse_down(
				MouseButton::Navigate(NavigationDirection::Back),
				cx.listener(|this, _, _, cx| this.go_back(cx)),
			)
			.on_mouse_down(
				MouseButton::Navigate(NavigationDirection::Forward),
				cx.listener(|this, _, _, cx| this.go_forward(cx)),
			)
			.child(tree)
			.child(
				div()
					.flex_1()
					.min_w_0()
					.h_full()
					.flex()
					.flex_col()
					.child(header)
					.child(grid),
			)
	}
}
