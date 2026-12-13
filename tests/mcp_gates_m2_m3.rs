use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use lfactory::daemon::{serve_until, DaemonConfig};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::sync::oneshot;

fn lfactory_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_lfactory"))
}

fn fixture_lamy() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lamy")
}

// Ten seconds: a loaded CI runner can take more than two to bind the socket.
async fn wait_for_socket(socket: &Path) {
    for _ in 0..500 {
        if socket.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("daemon socket {} did not appear", socket.display());
}

fn run_api(socket: &Path, method: &str, params: Value) -> Value {
    let output = Command::new(lfactory_bin())
        .env("LFACTORY_SOCKET", socket)
        .args(["api", method, &params.to_string()])
        .output()
        .expect("failed to run lfactory api");
    assert!(
        output.status.success(),
        "lfactory api {method} failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).expect("valid JSON");
    assert_eq!(parsed["ok"], Value::Bool(true), "rpc error: {parsed}");
    parsed["result"].clone()
}

fn send_mcp(
    stdin: &mut impl Write,
    stdout: &mut BufReader<impl std::io::Read>,
    msg: Value,
) -> Value {
    writeln!(stdin, "{}", serde_json::to_string(&msg).unwrap()).unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    let n = stdout.read_line(&mut line).unwrap();
    assert!(n > 0, "MCP process closed stdout unexpectedly");
    serde_json::from_str(line.trim()).expect("valid JSON-RPC response")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_stage_transitions_blocking_gates_and_hooks() {
    let tmp = TempDir::new().unwrap();
    let socket = tmp.path().join("lfactory.sock");
    let data_dir = tmp.path().join("data");
    let ui_dir = tmp.path().join("ui");

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let cfg = DaemonConfig {
        socket_path: socket.clone(),
        data_dir: data_dir.clone(),
        ui_dir: ui_dir.clone(),
    };
    let daemon_handle = tokio::spawn(async move { serve_until(cfg, shutdown_rx).await.unwrap() });
    wait_for_socket(&socket).await;

    // Register Lamy & create a run
    run_api(
        &socket,
        "factory.register",
        json!({ "path": fixture_lamy().to_str().unwrap() }),
    );
    let run = run_api(
        &socket,
        "run.create",
        json!({
            "factory": "lamy",
            "task": "Migrate InvoiceRepository",
            "session_id": "sess-test-123"
        }),
    );
    let run_id = run["id"].as_str().unwrap().to_string();

    // Spawn `lfactory mcp --run <run_id>`
    let mut child = Command::new(lfactory_bin())
        .env("LFACTORY_SOCKET", &socket)
        .args(["mcp", "--run", &run_id])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn lfactory mcp");

    let mut mcp_in = child.stdin.take().unwrap();
    let mut mcp_out = BufReader::new(child.stdout.take().unwrap());

    // 1. initialize + notifications/initialized + ping + tools/list
    let init_resp = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
    );
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "lfactory");

    // Notification (no response expected)
    writeln!(
        mcp_in,
        "{}",
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
    )
    .unwrap();
    mcp_in.flush().unwrap();

    let ping_resp = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    );
    assert!(ping_resp["result"].is_object());

    let list_resp = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    );
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 6);

    // 2. factory_get_blueprint
    let bp_resp = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "factory_get_blueprint", "arguments": {} }
        }),
    );
    assert_eq!(bp_resp["result"]["isError"], Value::Bool(false));
    let bp_text = bp_resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(bp_text.contains("characterize"));

    // 3. Invalid transition -> returns isError: true with allowed next stages
    let bad_enter = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "factory_enter_stage", "arguments": { "stage": "verify" } }
        }),
    );
    assert_eq!(bad_enter["result"]["isError"], Value::Bool(true));
    let err_msg = bad_enter["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        err_msg.contains("characterize"),
        "expected allowed stage 'characterize' in error, got: {err_msg}"
    );

    // 4. Valid transition -> characterize -> report_output -> migrate
    let ok_enter = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "factory_enter_stage", "arguments": { "stage": "characterize" } }
        }),
    );
    assert_eq!(ok_enter["result"]["isError"], Value::Bool(false));

    let out_resp = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "factory_report_output",
                "arguments": {
                    "stage": "characterize",
                    "outputs": "Added InvoiceRepositoryTest.php (green)",
                    "artifacts": ["tests/InvoiceRepositoryTest.php"]
                }
            }
        }),
    );
    assert_eq!(out_resp["result"]["isError"], Value::Bool(false));

    let enter_migrate = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": "factory_enter_stage", "arguments": { "stage": "migrate" } }
        }),
    );
    assert_eq!(enter_migrate["result"]["isError"], Value::Bool(false));

    // 5. Blocking gate request unblocked concurrently by `lfactory gate <id> revise --feedback ...`
    let ui_dir_clone = ui_dir.clone();
    let socket_clone = socket.clone();
    let resolver = std::thread::spawn(move || {
        // Wait for pending gate to appear in gates.json
        let mut gate_id = None;
        for _ in 0..100 {
            if let Ok(text) = fs::read_to_string(ui_dir_clone.join("gates.json")) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if let Some(g) = v["gates"]
                        .as_array()
                        .and_then(|arr| arr.iter().find(|g| g["decision"].is_null()))
                    {
                        gate_id = g["id"].as_str().map(ToString::to_string);
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let gid = gate_id.expect("pending gate should appear in gates.json");

        // Confirm run is marked blocked in runs.json
        let runs_v: Value =
            serde_json::from_str(&fs::read_to_string(ui_dir_clone.join("runs.json")).unwrap())
                .unwrap();
        assert_eq!(runs_v["runs"][0]["status"], "blocked");

        let out = Command::new(lfactory_bin())
            .env("LFACTORY_SOCKET", &socket_clone)
            .args([
                "gate",
                &gid,
                "revise",
                "--feedback",
                "Add index on invoice_id",
            ])
            .output()
            .expect("failed to execute lfactory gate");
        assert!(
            out.status.success(),
            "lfactory gate failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    });

    let gate_resp = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "factory_request_gate",
                "arguments": {
                    "gate": "schema_signoff",
                    "summary": "Generated Doctrine migration for invoices"
                }
            }
        }),
    );
    resolver.join().unwrap();
    assert_eq!(gate_resp["result"]["isError"], Value::Bool(false));
    let gate_payload: Value =
        serde_json::from_str(gate_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(gate_payload["decision"], "revise");
    assert_eq!(gate_payload["feedback"], "Add index on invoice_id");

    // 6. Hook forwarding (PostToolUse)
    let mut hook_child = Command::new(lfactory_bin())
        .env("LFACTORY_SOCKET", &socket)
        .args(["hook", "PostToolUse"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut hin = hook_child.stdin.take().unwrap();
        writeln!(
            hin,
            "{}",
            json!({
                "session_id": "sess-test-123",
                "transcript_path": "/tmp/transcript-123.jsonl",
                "tool_name": "Edit",
                "hook_event_name": "PostToolUse"
            })
        )
        .unwrap();
    }
    let hook_status = hook_child.wait().unwrap();
    assert!(hook_status.success());

    let run_detail: Value = serde_json::from_str(
        &fs::read_to_string(ui_dir.join(format!("run-{run_id}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(
        run_detail["run"]["transcript_path"],
        "/tmp/transcript-123.jsonl"
    );
    assert!(run_detail["stage_events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "hook"));

    // Hook must also exit 0 when daemon is unreachable
    let offline_hook = Command::new(lfactory_bin())
        .env("LFACTORY_SOCKET", tmp.path().join("does-not-exist.sock"))
        .args(["hook", "Stop"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(offline_hook.status.success());

    // 7. factory_complete
    let comp_resp = send_mcp(
        &mut mcp_in,
        &mut mcp_out,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "factory_complete",
                "arguments": { "summary": "Migration complete and verified." }
            }
        }),
    );
    assert_eq!(comp_resp["result"]["isError"], Value::Bool(false));

    let runs_final: Value =
        serde_json::from_str(&fs::read_to_string(ui_dir.join("runs.json")).unwrap()).unwrap();
    assert_eq!(runs_final["runs"][0]["status"], "done");

    drop(mcp_in);
    let _ = child.wait();
    let _ = shutdown_tx.send(());
    daemon_handle.await.unwrap();
}
