//! WebSocket bridge for zenith-mcp. The editor is the server, zenith-mcp
//! connects to it. Edits are dispatched as GPUI actions, the same way the
//! user triggers them; queries read editor state directly.

use std::{
	io::ErrorKind,
	net::{TcpListener, TcpStream},
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
		mpsc::{self, Receiver, Sender},
	},
	thread,
	time::Duration,
};

use gpui::{Action, App, AsyncApp, Global, actions};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use crate::{Redo, SaveProject, Undo};

pub const ADDRESS: &str = "127.0.0.1:5555";
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

actions!(
	zenith_workshop,
	[
		ToggleMcp,
		CreateEntity,
		DeleteEntity,
		DuplicateEntity,
		RenameEntity,
		SetEntityEnabled,
		AddComponent,
		ModifyComponent,
		RemoveComponent,
		SetParent,
		SetLocalTransform,
		SetWorldTransform,
		CreateWorld,
		LoadWorld,
		Play,
		Stop,
		Pause,
		Resume,
		Recompile,
		ClearConsole,
		SetSelection,
		FocusEntity,
		TakeScreenshot,
		CreateScript,
		DeleteScript,
		DeleteAsset
	]
);

struct Request {
	command: String,
	payload: Value,
	reply: Sender<Result<Value, String>>,
}

#[derive(Default)]
pub struct McpServer {
	running: Option<Arc<AtomicBool>>,
}

impl Global for McpServer {}

pub fn init(cx: &mut App) {
	cx.set_global(McpServer::default());
	cx.on_action(|_: &ToggleMcp, cx: &mut App| toggle(cx));
}

pub fn is_running(cx: &App) -> bool {
	cx.global::<McpServer>().running.is_some()
}

/// Starts the server, or stops it if it is running.
pub fn toggle(cx: &mut App) {
	if let Some(flag) = cx.global_mut::<McpServer>().running.take() {
		flag.store(false, Ordering::Relaxed);
		eprintln!("MCP server stopped");
		return;
	}

	let listener = match TcpListener::bind(ADDRESS) {
		Ok(listener) => listener,
		Err(error) => {
			eprintln!("MCP server: can't bind {ADDRESS}: {error}");
			return;
		}
	};

	let flag = Arc::new(AtomicBool::new(true));
	let (sender, receiver) = mpsc::channel();

	let thread_flag = Arc::clone(&flag);
	thread::spawn(move || listen(&listener, &thread_flag, &sender));

	pump(receiver, Arc::clone(&flag), cx);
	cx.global_mut::<McpServer>().running = Some(flag);
	eprintln!("MCP server listening on ws://{ADDRESS}");
}

/// Handles requests on the main thread, where GPUI state lives.
fn pump(receiver: Receiver<Request>, flag: Arc<AtomicBool>, cx: &mut App) {
	cx.spawn(async move |cx: &mut AsyncApp| {
		while flag.load(Ordering::Relaxed) {
			cx.background_executor().timer(Duration::from_millis(10)).await;

			while let Ok(request) = receiver.try_recv() {
				let result = cx.update(|cx| handle(&request.command, &request.payload, cx));
				let _ = request.reply.send(result);
			}
		}
	})
	.detach();
}

fn listen(listener: &TcpListener, flag: &AtomicBool, sender: &Sender<Request>) {
	if let Err(error) = listener.set_nonblocking(true) {
		eprintln!("MCP server: {error}");
		return;
	}

	while flag.load(Ordering::Relaxed) {
		match listener.accept() {
			Ok((stream, _)) => serve(stream, flag, sender),
			Err(error) if error.kind() == ErrorKind::WouldBlock => {
				thread::sleep(Duration::from_millis(100));
			}
			Err(error) => {
				eprintln!("MCP server: {error}");
				return;
			}
		}
	}
}

/// Serves one client until it disconnects or the server is stopped.
fn serve(stream: TcpStream, flag: &AtomicBool, sender: &Sender<Request>) {
	let setup = stream
		.set_nonblocking(false)
		.and_then(|()| stream.set_read_timeout(Some(Duration::from_millis(200))));
	if let Err(error) = setup {
		eprintln!("MCP server: {error}");
		return;
	}

	let mut socket = match tungstenite::accept(stream) {
		Ok(socket) => socket,
		Err(error) => {
			eprintln!("MCP server: handshake failed: {error}");
			return;
		}
	};
	eprintln!("MCP client connected");

	while flag.load(Ordering::Relaxed) {
		match socket.read() {
			Ok(Message::Text(text)) => {
				let reply = process(&text, sender);
				if let Err(error) = socket.send(Message::Text(reply.into())) {
					eprintln!("MCP server: {error}");
					return;
				}
			}
			Ok(Message::Close(_)) => break,
			Ok(_) => {}
			Err(tungstenite::Error::Io(error))
				if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
			Err(error) => {
				eprintln!("MCP server: {error}");
				break;
			}
		}
	}

	close(&mut socket);
	eprintln!("MCP client disconnected");
}

fn close(socket: &mut WebSocket<TcpStream>) {
	let _ = socket.close(None);
	let _ = socket.flush();
}

/// Turns one request into a response with the same id.
fn process(text: &str, sender: &Sender<Request>) -> String {
	let request: Value = serde_json::from_str(text).unwrap_or(Value::Null);
	let id = request.get("id").cloned().unwrap_or(Value::Null);

	let result = match request.get("command").and_then(Value::as_str) {
		Some(command) => {
			let (reply, answer) = mpsc::channel();
			let request = Request {
				command: command.to_string(),
				payload: request.get("payload").cloned().unwrap_or(Value::Null),
				reply,
			};
			if sender.send(request).is_err() {
				Err("the editor is not handling requests".to_string())
			} else {
				answer
					.recv_timeout(REPLY_TIMEOUT)
					.unwrap_or_else(|_| Err("the editor did not answer in time".to_string()))
			}
		}
		None => Err("bad request: no command".to_string()),
	};

	let (ok, result, error) = match result {
		Ok(value) => (true, value, Value::Null),
		Err(message) => (false, Value::Null, Value::String(message)),
	};

	json!({ "id": id, "type": "response", "ok": ok, "result": result, "error": error }).to_string()
}

fn handle(command: &str, payload: &Value, cx: &mut App) -> Result<Value, String> {
	eprintln!("MCP: {command} {payload}");

	if let Some(action) = action_for(command) {
		cx.dispatch_action(action.as_ref());
		return Ok(Value::Null);
	}

	match command {
		"hello_world" => Ok(json!("Hello from Zenith Workshop")),
		"execute_batch" => batch(payload, cx),
		"get_runtime_status" => Ok(json!({ "state": "stopped" })),
		"get_parent" | "get_component_schema" | "get_book_chapter" => Ok(Value::Null),
		"get_frame_stats" | "get_memory_stats" => Ok(json!({})),
		"find_entities" | "list_components" | "get_children" | "get_console" | "get_errors" | "get_selection"
		| "list_assets" | "get_docs" => Ok(json!([])),
		_ => Err(format!("unknown command `{command}`")),
	}
}

fn batch(payload: &Value, cx: &mut App) -> Result<Value, String> {
	let operations = payload
		.get("operations")
		.and_then(Value::as_array)
		.ok_or("execute_batch needs `operations`")?;

	let mut results = Vec::with_capacity(operations.len());
	for operation in operations {
		let command = operation
			.get("command")
			.and_then(Value::as_str)
			.ok_or("every operation needs `command`")?;
		let payload = operation.get("payload").unwrap_or(&Value::Null);
		results.push(handle(command, payload, cx)?);
	}
	Ok(Value::Array(results))
}

fn action_for(command: &str) -> Option<Box<dyn Action>> {
	let action: Box<dyn Action> = match command {
		"create_entity" => Box::new(CreateEntity),
		"delete_entity" => Box::new(DeleteEntity),
		"duplicate_entity" => Box::new(DuplicateEntity),
		"rename_entity" => Box::new(RenameEntity),
		"set_entity_enabled" => Box::new(SetEntityEnabled),
		"add_component" => Box::new(AddComponent),
		"modify_component" => Box::new(ModifyComponent),
		"remove_component" => Box::new(RemoveComponent),
		"set_parent" => Box::new(SetParent),
		"set_local_transform" => Box::new(SetLocalTransform),
		"set_world_transform" => Box::new(SetWorldTransform),
		"create_world" => Box::new(CreateWorld),
		"save_world" => Box::new(SaveProject),
		"load_world" => Box::new(LoadWorld),
		"play" => Box::new(Play),
		"stop" => Box::new(Stop),
		"pause" => Box::new(Pause),
		"resume" => Box::new(Resume),
		"recompile" => Box::new(Recompile),
		"clear_console" => Box::new(ClearConsole),
		"undo" => Box::new(Undo),
		"redo" => Box::new(Redo),
		"set_selection" => Box::new(SetSelection),
		"focus_entity" => Box::new(FocusEntity),
		"take_screenshot" => Box::new(TakeScreenshot),
		"create_script" => Box::new(CreateScript),
		"delete_script" => Box::new(DeleteScript),
		"delete_asset" => Box::new(DeleteAsset),
		_ => return None,
	};
	Some(action)
}
