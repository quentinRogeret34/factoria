use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::protocol::call_daemon_blocking;

/// Forward a Claude Code hook event (JSON on stdin) to the daemon socket.
/// Always succeeds gracefully (exits 0) even if the daemon is unreachable so hooks
/// never disrupt Claude Code sessions.
pub fn forward_hook(event: &str, socket_path: &Path) {
    forward_hook_for_run(event, None, socket_path);
}

/// Forward a Claude Code hook event bound to an explicit `run_id` when known.
pub fn forward_hook_for_run(event: &str, run_id: Option<&str>, socket_path: &Path) {
    let mut raw = String::new();
    let _ = io::stdin().read_to_string(&mut raw);

    let payload: Value = if raw.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(raw.trim()).unwrap_or_else(|_| json!({ "raw": raw }))
    };

    let mut params = json!({
        "event": event,
        "payload": payload,
    });
    if let Some(rid) = run_id.filter(|s| !s.trim().is_empty()) {
        params["run_id"] = Value::String(rid.to_string());
    }

    let _ = call_daemon_blocking(
        socket_path,
        "hook.event",
        params,
        Some(Duration::from_secs(2)),
    );
}
