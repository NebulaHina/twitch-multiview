use crate::config::NotifyConfig;
use crate::twitch::live::LiveStreamInfo;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde_json::json;
use tracing::info;

/// 開台通知內容載體
#[derive(Debug, Clone)]
pub struct NotificationPayload {
    pub channel_name: String,
    pub login: String,
    pub title: String,
    pub game: String,
    pub viewers: u64,
}

impl NotificationPayload {
    pub fn from_live_info(info: &LiveStreamInfo) -> Self {
        Self {
            channel_name: info.login.clone(),
            login: info.login.clone(),
            title: if info.title.trim().is_empty() {
                "(無標題)".to_string()
            } else {
                info.title.clone()
            },
            game: if info.game.trim().is_empty() {
                "Just Chatting".to_string()
            } else {
                info.game.clone()
            },
            viewers: info.viewers,
        }
    }
}

/// 派送 Windows 原生桌面通知（winrt-notification）
#[cfg(windows)]
pub fn send_windows_toast(payload: &NotificationPayload) -> Result<()> {
    use winrt_notification::{Sound, Toast};

    let line2 = format!("{} · {} viewers", payload.game, payload.viewers);
    Toast::new(Toast::POWERSHELL_APP_ID)
        .title(&payload.channel_name)
        .text1(&payload.title)
        .text2(&line2)
        .sound(Some(Sound::Default))
        .show()
        .map_err(|e| anyhow!("發送 Windows 桌面通知失敗: {e}"))?;

    info!("已發送 Windows 桌面通知: {}", payload.channel_name);
    Ok(())
}

#[cfg(not(windows))]
pub fn send_windows_toast(_payload: &NotificationPayload) -> Result<()> {
    Ok(())
}

/// 派送 Discord Webhook 通知（URL 空白則停用）
pub async fn send_discord_webhook(
    client: &Client,
    webhook_url: &str,
    payload: &NotificationPayload,
) -> Result<()> {
    let url = webhook_url.trim();
    if url.is_empty() {
        return Ok(());
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(anyhow!("Discord Webhook 網址格式無效"));
    }

    let content = format!(
        "🔴 **{}** 開台了！\n標題：{}\n遊戲：{}\n觀看人數：{}\nhttps://www.twitch.tv/{}",
        payload.channel_name, payload.title, payload.game, payload.viewers, payload.login
    );

    let resp = client
        .post(url)
        .json(&json!({ "content": content }))
        .send()
        .await
        .context("傳送 Discord Webhook 請求失敗")?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "Discord Webhook 回應 HTTP {}: {}",
            status.as_u16(),
            body.chars().take(160).collect::<String>()
        ));
    }

    info!("已發送 Discord Webhook 通知: {}", payload.channel_name);
    Ok(())
}

/// 依設定同時派送所有啟用中的通知管道（桌面通知＋Discord Webhook）
pub async fn dispatch_live_notification(
    client: &Client,
    cfg: &NotifyConfig,
    payload: &NotificationPayload,
) -> Result<Vec<String>> {
    let mut delivered = Vec::new();
    let mut errors = Vec::new();

    if cfg.toast {
        let p = payload.clone();
        match tokio::task::spawn_blocking(move || send_windows_toast(&p)).await {
            Ok(Ok(())) => delivered.push("Windows Toast".to_string()),
            Ok(Err(e)) => errors.push(format!("Toast: {e}")),
            Err(e) => errors.push(format!("Toast task: {e}")),
        }
    }

    if !cfg.discord_webhook.trim().is_empty() {
        match send_discord_webhook(client, &cfg.discord_webhook, payload).await {
            Ok(()) => delivered.push("Discord Webhook".to_string()),
            Err(e) => errors.push(format!("Discord: {e}")),
        }
    }

    if errors.is_empty() {
        Ok(delivered)
    } else {
        Err(anyhow!("{}", errors.join(" | ")))
    }
}
