use crate::config::LEGACY_PROJECT_DIR;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tracing::{info, warn};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const LEGACY_BASE_URL: &str = "http://127.0.0.1:8799";

/// 橋接原版 twitch-multiview 瀏覽器「無 embed (onewin)」視窗與擴充功能（點數／掉寶／YouTube 登入態）
#[derive(Clone)]
pub struct BrowserBridge {
    legacy_dir: PathBuf,
    owned_node: Arc<Mutex<Option<Child>>>,
}

impl BrowserBridge {
    pub fn new(configured_dir: &str) -> Self {
        let dir = resolve_legacy_project_dir(configured_dir);
        Self {
            legacy_dir: dir,
            owned_node: Arc::new(Mutex::new(None)),
        }
    }

    pub fn legacy_dir(&self) -> &PathBuf {
        &self.legacy_dir
    }

    /// 檢查原版 server.js (127.0.0.1:8799) 是否存活；若未開啟則自動背景啟動
    pub async fn ensure_server_ready(&self, client: &Client) -> Result<()> {
        if self.ping_server(client).await {
            return Ok(());
        }

        let server_js = self.legacy_dir.join("server.js");
        if !server_js.is_file() {
            return Err(anyhow!(
                "找不到原版瀏覽器後端 {}，請確認 twitch-multiview 目錄是否存在",
                server_js.display()
            ));
        }

        info!(
            "原版 127.0.0.1:8799 未啟動，背景啟動 node server.js（目錄：{}）",
            self.legacy_dir.display()
        );

        let mut cmd = Command::new("node");
        cmd.arg(&server_js)
            .current_dir(&self.legacy_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let child = cmd
            .spawn()
            .with_context(|| format!("啟動 node server.js 失敗（{}）", server_js.display()))?;

        if let Ok(mut guard) = self.owned_node.lock() {
            *guard = Some(child);
        }

        // 等待最多 5 秒讓 server.js 綁定 8799 port
        for _ in 0..25 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if self.ping_server(client).await {
                info!("原版瀏覽器後端 127.0.0.1:8799 已就緒");
                return Ok(());
            }
        }

        Err(anyhow!(
            "啟動原版 server.js 後 5 秒內仍無法連線 127.0.0.1:8799，請確認本機 node.exe 可正常執行"
        ))
    }

    async fn ping_server(&self, client: &Client) -> bool {
        let req = client
            .get(format!("{LEGACY_BASE_URL}/api/channels"))
            .timeout(Duration::from_millis(900));
        match req.send().await {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }

    /// 以原版「無 embed (onewin)」單一瀏覽器視窗開啟指定頻道清單（支援 Twitch + YouTube、點數、掉寶）
    pub async fn open_onewin(&self, client: &Client, channels: &[String], cols: u32) -> Result<String> {
        if channels.is_empty() {
            return Err(anyhow!("請至少勾選一個要開啟的頻道"));
        }
        self.ensure_server_ready(client).await?;

        let cols_clamped = cols.clamp(1, 4);
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/openone"))
            .json(&json!({
                "channels": channels,
                "cols": cols_clamped
            }))
            .send()
            .await
            .context("呼叫 /api/openone 開啟瀏覽器無 embed 視窗失敗")?;

        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!(
                "開啟瀏覽器無 embed 失敗 (HTTP {}): {}",
                status.as_u16(),
                text
            ));
        }

        let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let reused = val.get("reused").and_then(Value::as_bool).unwrap_or(false);
        Ok(if reused {
            format!(
                "已更新現有瀏覽器無 embed 視窗（{} 台，{} 欄）",
                channels.len(),
                cols_clamped
            )
        } else {
            format!(
                "已啟動瀏覽器無 embed 視窗（{} 台，{} 欄）",
                channels.len(),
                cols_clamped
            )
        })
    }

    /// 開啟原版瀏覽器的 Twitch 登入視窗（沿用 profile-onewin2 第一方 cookie）
    pub async fn open_login(&self, client: &Client) -> Result<String> {
        self.ensure_server_ready(client).await?;
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/openonelogin"))
            .send()
            .await
            .context("呼叫 /api/openonelogin 失敗")?;
        if !resp.status().is_success() {
            return Err(anyhow!("開啟瀏覽器登入視窗失敗 (HTTP {})", resp.status().as_u16()));
        }
        Ok("已在原版瀏覽器開啟 Twitch 登入頁".to_string())
    }

    /// 開啟原版瀏覽器的 Twitch 掉寶庫存頁
    pub async fn open_drops(&self, client: &Client) -> Result<String> {
        self.ensure_server_ready(client).await?;
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/drops"))
            .send()
            .await
            .context("呼叫 /api/drops 失敗")?;
        if !resp.status().is_success() {
            return Err(anyhow!("開啟掉寶庫存頁失敗 (HTTP {})", resp.status().as_u16()));
        }
        Ok("已在原版瀏覽器開啟 Twitch 掉寶庫存".to_string())
    }

    /// 觸發原版瀏覽器視窗立即領取頻道點數紅利寶箱
    pub async fn claim_points(&self, client: &Client) -> Result<String> {
        self.ensure_server_ready(client).await?;
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/claim"))
            .send()
            .await
            .context("呼叫 /api/claim 領取瀏覽器點數失敗")?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!("瀏覽器領取點數失敗 (HTTP {}): {text}", status.as_u16()));
        }
        Ok(format!("瀏覽器領取點數完成：{text}"))
    }

    /// 以原版「多視窗直連」為每台開啟獨立瀏覽器視窗
    pub async fn open_direct_windows(
        &self,
        client: &Client,
        channels: &[String],
        cols: u32,
        muted: bool,
    ) -> Result<String> {
        if channels.is_empty() {
            return Err(anyhow!("請至少勾選一個要開啟的頻道"));
        }
        self.ensure_server_ready(client).await?;
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/open"))
            .json(&json!({
                "channels": channels,
                "cols": cols.clamp(1, 8),
                "w": 520,
                "h": 320,
                "muted": muted
            }))
            .send()
            .await
            .context("呼叫 /api/open 開啟瀏覽器多視窗失敗")?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("開啟瀏覽器多視窗失敗 (HTTP {status}): {text}"));
        }
        Ok(format!("已開啟 {} 個瀏覽器獨立視窗", channels.len()))
    }

    /// 開啟原版瀏覽器的 Google / YouTube 登入視窗（POST /api/googlelogin）
    pub async fn open_youtube_login(&self, client: &Client) -> Result<String> {
        self.ensure_server_ready(client).await?;
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/googlelogin"))
            .send()
            .await
            .context("呼叫 /api/googlelogin 失敗")?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!(
                "開啟 Google (YouTube) 登入頁失敗 (HTTP {}): {text}",
                status.as_u16()
            ));
        }
        let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if val.get("ok").and_then(Value::as_bool) == Some(false) {
            return Err(anyhow!("開啟 Google (YouTube) 登入視窗失敗"));
        }
        Ok("已開 Google 登入視窗（跟播放器同一個瀏覽器 profile），登入完關閉該視窗即可".to_string())
    }

    /// 以同一個瀏覽器 profile 開啟 YouTube 頁面管理帳號登入／登出（POST /api/ytopen）
    pub async fn open_youtube_manage(&self, client: &Client) -> Result<String> {
        self.ensure_server_ready(client).await?;
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/ytopen"))
            .send()
            .await
            .context("呼叫 /api/ytopen 失敗")?;
        if !resp.status().is_success() {
            return Err(anyhow!(
                "開啟 YouTube 管理頁失敗 (HTTP {})",
                resp.status().as_u16()
            ));
        }
        Ok("已開啟 YouTube 視窗（同一個瀏覽器 profile）——可在該視窗切換帳號或登出".to_string())
    }

    /// 檢查原版瀏覽器 profile 的 Google / YouTube 登入狀態（GET /api/ytme）
    pub async fn check_google_status(&self, client: &Client) -> Result<(bool, String)> {
        self.ensure_server_ready(client).await?;
        let resp = client
            .get(format!("{LEGACY_BASE_URL}/api/ytme"))
            .send()
            .await
            .context("呼叫 /api/ytme 失敗")?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(anyhow!(
                "檢查 Google 登入狀態失敗 (HTTP {}): {text}",
                status.as_u16()
            ));
        }
        let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if val.get("needBrowser").and_then(Value::as_bool) == Some(true) {
            return Ok((
                false,
                "還沒開播放視窗，按「登入 Google」或開一個播放視窗就會更新".to_string(),
            ));
        }
        let logged_in = val.get("loggedIn").and_then(Value::as_bool).unwrap_or(false);
        let name = val
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("帳號（名稱讀不到）");
        if logged_in {
            Ok((true, format!("已登入 {name}")))
        } else if let Some(err) = val.get("error").and_then(Value::as_str) {
            Ok((false, format!("無法檢查（{err}）")))
        } else {
            Ok((false, "未登入（YouTube 直播與聊天室會是未登入狀態）".to_string()))
        }
    }

    /// 關閉原版瀏覽器開啟的無 embed / 播放視窗
    pub async fn close_all(&self, client: &Client) -> Result<String> {
        if !self.ping_server(client).await {
            return Ok("原版瀏覽器未開啟".to_string());
        }
        let resp = client
            .post(format!("{LEGACY_BASE_URL}/api/close"))
            .send()
            .await
            .context("呼叫 /api/close 關閉瀏覽器視窗失敗")?;
        if !resp.status().is_success() {
            return Err(anyhow!("關閉瀏覽器視窗失敗 (HTTP {})", resp.status().as_u16()));
        }
        Ok("已關閉原版瀏覽器播放視窗".to_string())
    }

    /// 若本次是由我們自行啟動的背景 node server.js，退出時一併清理
    pub fn shutdown_owned_server(&self) {
        if let Ok(mut guard) = self.owned_node.lock() {
            if let Some(mut child) = guard.take() {
                info!("結束由本程式啟動的背景 node server.js (pid={})", child.id());
                if let Err(e) = child.kill() {
                    warn!("關閉背景 node server.js 失敗: {e}");
                }
                let _ = child.wait();
            }
        }
    }
}

fn resolve_legacy_project_dir(configured: &str) -> PathBuf {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.join("server.js").is_file() {
            return p;
        }
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("..").join("twitch-multiview"));
            candidates.push(parent.join("..").join("..").join("..").join("twitch-multiview"));
        }
    }
    candidates.push(PathBuf::from(LEGACY_PROJECT_DIR));
    candidates
        .into_iter()
        .find(|p| p.join("server.js").is_file())
        .unwrap_or_else(|| PathBuf::from(LEGACY_PROJECT_DIR))
}
