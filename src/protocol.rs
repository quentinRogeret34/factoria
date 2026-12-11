use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcRequest {
    pub method: String,
    #[serde(default = "default_params")]
    pub params: Value,
}

fn default_params() -> Value {
    Value::Object(serde_json::Map::new())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl RpcResponse {
    pub fn ok(result: Value) -> Self {
        Self {
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            result: None,
            error: Some(message.into()),
        }
    }
}

/// Synchronously call the daemon over its Unix domain socket (newline-delimited JSON).
pub fn call_daemon_blocking(
    socket_path: &Path,
    method: &str,
    params: Value,
    read_timeout: Option<Duration>,
) -> Result<RpcResponse> {
    let mut stream = StdUnixStream::connect(socket_path).with_context(|| {
        format!(
            "failed to connect to lfactory daemon at {}",
            socket_path.display()
        )
    })?;
    stream.set_read_timeout(read_timeout)?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let req = RpcRequest {
        method: method.to_string(),
        params,
    };
    let mut line = serde_json::to_string(&req)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    let n = reader.read_line(&mut resp_line)?;
    if n == 0 {
        return Err(anyhow!("daemon closed connection without responding"));
    }
    let resp: RpcResponse =
        serde_json::from_str(resp_line.trim()).context("invalid JSON response from daemon")?;
    Ok(resp)
}
