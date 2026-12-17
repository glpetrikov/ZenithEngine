//! Persistent WebSocket connection to the Zenith Workshop editor.

use std::{sync::LazyLock, time::Duration};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::Mutex, time::timeout};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
use uuid::Uuid;

const EDITOR_URL: &str = "ws://127.0.0.1:5555";
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// One connection shared by all tool calls; requests go one at a time.
static CONNECTION: LazyLock<Mutex<Option<Socket>>> = LazyLock::new(|| Mutex::new(None));

/// Why a request failed: the link broke (worth one retry) or the editor said
/// no.
enum Failure {
	Link(String),
	Editor(String),
}

pub async fn send_command(command: &str, payload: Value) -> Result<Value, String> {
	let mut connection = CONNECTION.lock().await;
	let id = Uuid::new_v4().to_string();
	let request = json!({ "id": id, "type": "command", "command": command, "payload": payload }).to_string();

	// The first try may hit a connection the editor already closed.
	let mut last_error = String::new();
	for _ in 0..2 {
		match request_once(&mut connection, &id, &request).await {
			Ok(value) => return Ok(value),
			Err(Failure::Editor(error)) => return Err(error),
			Err(Failure::Link(error)) => {
				*connection = None;
				last_error = error;
			}
		}
	}
	Err(format!("can't reach the editor at {EDITOR_URL}: {last_error}"))
}

async fn request_once(connection: &mut Option<Socket>, id: &str, request: &str) -> Result<Value, Failure> {
	if connection.is_none() {
		let (socket, _) = connect_async(EDITOR_URL)
			.await
			.map_err(|error| Failure::Link(error.to_string()))?;
		*connection = Some(socket);
	}
	let socket = connection
		.as_mut()
		.ok_or_else(|| Failure::Link("not connected".to_string()))?;

	socket
		.send(Message::Text(request.to_string().into()))
		.await
		.map_err(|error| Failure::Link(error.to_string()))?;

	match timeout(RESPONSE_TIMEOUT, wait_for_response(socket, id)).await {
		Ok(result) => result,
		Err(_) => Err(Failure::Link("the editor did not answer in time".to_string())),
	}
}

/// Reads until the response with our id arrives; other messages are skipped.
async fn wait_for_response(socket: &mut Socket, id: &str) -> Result<Value, Failure> {
	while let Some(message) = socket.next().await {
		let message = message.map_err(|error| Failure::Link(error.to_string()))?;
		let Message::Text(text) = message else { continue };
		let Ok(response) = serde_json::from_str::<Value>(&text) else {
			continue;
		};
		if response.get("id").and_then(Value::as_str) != Some(id) {
			continue;
		}

		if response.get("ok").and_then(Value::as_bool) == Some(true) {
			return Ok(response.get("result").cloned().unwrap_or(Value::Null));
		}
		let error = response
			.get("error")
			.and_then(Value::as_str)
			.unwrap_or("the editor returned an error");
		return Err(Failure::Editor(error.to_string()));
	}
	Err(Failure::Link("the editor closed the connection".to_string()))
}
