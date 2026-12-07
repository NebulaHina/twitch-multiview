use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tracing::debug;

#[cfg(windows)]
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};

/// Asynchronous mpv JSON IPC client backed by Tokio Windows named pipes (`\\.\pipe\tm_{id}`).
pub struct MpvIpc {
    pipe_name: String,
}

impl MpvIpc {
    pub fn new(pipe_name: impl Into<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
        }
    }

    #[allow(dead_code)]
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    #[cfg(windows)]
    async fn open_with_retry(&self, wait_timeout: Duration) -> Result<NamedPipeClient> {
        let deadline = Instant::now() + wait_timeout;
        loop {
            match ClientOptions::new().open(&self.pipe_name) {
                Ok(client) => return Ok(client),
                Err(e) => {
                    let code = e.raw_os_error();
                    // ERROR_FILE_NOT_FOUND (2) while mpv is still booting,
                    // ERROR_PIPE_BUSY (231) when another IPC call holds the pipe briefly.
                    let retryable = matches!(code, Some(2) | Some(231));
                    if retryable && Instant::now() < deadline {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        continue;
                    }
                    return Err(anyhow!(
                        "無法連接 mpv IPC pipe ({}): {e}",
                        self.pipe_name
                    ));
                }
            }
        }
    }

    /// Send a single JSON command line to mpv and await its matching reply.
    #[cfg(windows)]
    pub async fn send_command(&self, payload: Value, timeout: Duration) -> Result<Value> {
        let client = self.open_with_retry(timeout).await?;
        let mut line = serde_json::to_string(&payload).context("序列化 mpv IPC 命令失敗")?;
        line.push('\n');

        let fut = async {
            let (read_half, mut write_half) = tokio::io::split(client);
            write_half
                .write_all(line.as_bytes())
                .await
                .with_context(|| format!("寫入 mpv IPC 失敗 ({})", self.pipe_name))?;
            write_half
                .flush()
                .await
                .with_context(|| format!("flush mpv IPC 失敗 ({})", self.pipe_name))?;

            let mut reader = BufReader::new(read_half);
            let mut resp_line = String::new();
            // Skip unrelated async mpv event lines until a command reply ("error" field) arrives
            for _ in 0..32 {
                resp_line.clear();
                let n = reader
                    .read_line(&mut resp_line)
                    .await
                    .with_context(|| format!("讀取 mpv IPC 回應失敗 ({})", self.pipe_name))?;
                if n == 0 {
                    return Ok::<Value, anyhow::Error>(json!({ "error": "eof" }));
                }
                if let Ok(val) = serde_json::from_str::<Value>(resp_line.trim()) {
                    if val.get("error").is_some() {
                        return Ok(val);
                    }
                }
            }
            Ok::<Value, anyhow::Error>(json!({ "error": "success" }))
        };

        let val = tokio::time::timeout(timeout, fut)
            .await
            .with_context(|| format!("mpv IPC 指令逾時 ({})", self.pipe_name))??;

        debug!("mpv IPC ({}) -> {}", self.pipe_name, val);
        if let Some(err_str) = val.get("error").and_then(|v| v.as_str()) {
            if err_str != "success" && err_str != "eof" {
                return Err(anyhow!("mpv IPC 回傳錯誤 ({}): {err_str}", self.pipe_name));
            }
        }
        Ok(val)
    }

    #[cfg(not(windows))]
    pub async fn send_command(&self, _payload: Value, _timeout: Duration) -> Result<Value> {
        Err(anyhow!("此版本僅支援 Windows Named Pipe IPC"))
    }

    pub async fn set_mute(&self, muted: bool) -> Result<()> {
        self.send_command(
            json!({ "command": ["set_property", "mute", muted] }),
            Duration::from_secs(3),
        )
        .await?;
        Ok(())
    }

    pub async fn set_volume(&self, volume: u8) -> Result<()> {
        let clamped = volume.min(100);
        self.send_command(
            json!({ "command": ["set_property", "volume", clamped] }),
            Duration::from_secs(3),
        )
        .await?;
        Ok(())
    }

    #[allow(dead_code)]
    pub async fn load_file(&self, url: &str) -> Result<()> {
        self.send_command(
            json!({ "command": ["loadfile", url, "replace"] }),
            Duration::from_secs(4),
        )
        .await?;
        Ok(())
    }

    pub async fn quit(&self) -> Result<()> {
        self.send_command(json!({ "command": ["quit"] }), Duration::from_millis(700))
            .await?;
        Ok(())
    }
}
