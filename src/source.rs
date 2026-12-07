use crate::config::PlaybackConfig;
use crate::model::{Channel, ChannelPlatform};
use crate::twitch::gql::{self, GqlError};
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;
use tokio::process::Command;
use tracing::{info, warn};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
pub struct StreamUrl {
    pub url: String,
    pub via: String,
}

#[derive(Debug, Error)]
pub enum SourceError {
    #[error("頻道 {0} 目前未開台")]
    Offline(String),
    #[error("頻道 {0} 受地區或權限限制 (403)")]
    GeoRestricted(String),
}

/// Resolve a channel into a playable HLS / media stream URL.
///
/// Twitch fallback order (SPEC 4.1):
/// 1. Twitch GQL `PlaybackAccessToken` -> Usher HLS
/// 2. `yt-dlp -f "best[protocol^=m3u8]" --get-url`
/// 3. `streamlink --stream-url ... best` (if installed)
pub async fn resolve_stream_url(
    client: &Client,
    channel: &Channel,
    playback: &PlaybackConfig,
) -> Result<StreamUrl> {
    match channel.platform {
        ChannelPlatform::Direct => Ok(StreamUrl {
            url: channel.target.clone(),
            via: "direct".to_string(),
        }),
        ChannelPlatform::Twitch => resolve_twitch(client, &channel.target, playback).await,
        ChannelPlatform::YouTube => resolve_youtube(&channel.target, playback).await,
    }
}

async fn resolve_twitch(
    client: &Client,
    login: &str,
    playback: &PlaybackConfig,
) -> Result<StreamUrl> {
    let mut errors = Vec::new();

    // Step 1: Twitch GQL -> Usher HLS
    match gql::resolve_twitch_hls(client, login, &playback.gql_hash).await {
        Ok(url) => {
            info!("Resolved twitch:{login} via GQL");
            return Ok(StreamUrl {
                url,
                via: "GQL".to_string(),
            });
        }
        Err(err) => {
            if err.downcast_ref::<GqlError>().is_some() {
                if let Some(GqlError::ChannelOffline(name)) = err.downcast_ref::<GqlError>() {
                    return Err(SourceError::Offline(name.clone()).into());
                }
                if let Some(GqlError::GeoRestricted(name)) = err.downcast_ref::<GqlError>() {
                    return Err(SourceError::GeoRestricted(name.clone()).into());
                }
            }
            warn!("Twitch GQL failed for {login}: {err:#}; trying yt-dlp fallback");
            errors.push(format!("GQL: {err}"));
        }
    }

    let twitch_url = format!("https://www.twitch.tv/{login}");

    // Step 2: yt-dlp fallback
    match resolve_via_ytdlp(&twitch_url, "best[protocol^=m3u8]", playback).await {
        Ok(url) => {
            info!("Resolved twitch:{login} via yt-dlp");
            return Ok(StreamUrl {
                url,
                via: "yt-dlp".to_string(),
            });
        }
        Err(err) => {
            let msg_lc = err.to_string().to_ascii_lowercase();
            if msg_lc.contains("is offline") || msg_lc.contains("not live") {
                return Err(SourceError::Offline(login.to_string()).into());
            }
            if msg_lc.contains("403") || msg_lc.contains("geo") || msg_lc.contains("subscriber-only")
            {
                return Err(SourceError::GeoRestricted(login.to_string()).into());
            }
            warn!("yt-dlp fallback failed for {login}: {err:#}; trying streamlink");
            errors.push(format!("yt-dlp: {err}"));
        }
    }

    // Step 3: streamlink fallback (if installed)
    match resolve_via_streamlink(&twitch_url).await {
        Ok(url) => {
            info!("Resolved twitch:{login} via streamlink");
            return Ok(StreamUrl {
                url,
                via: "streamlink".to_string(),
            });
        }
        Err(err) => {
            errors.push(format!("streamlink: {err}"));
        }
    }

    Err(anyhow!(
        "取流失敗 ({login}) — {}",
        errors.join(" | ")
    ))
}

async fn resolve_youtube(target: &str, playback: &PlaybackConfig) -> Result<StreamUrl> {
    let url = if target.starts_with("http://") || target.starts_with("https://") {
        target.to_string()
    } else if target.starts_with('@') {
        format!("https://www.youtube.com/{target}/live")
    } else if target.starts_with("UC") && target.len() >= 20 {
        format!("https://www.youtube.com/channel/{target}/live")
    } else {
        format!("https://www.youtube.com/watch?v={target}")
    };

    match resolve_via_ytdlp(&url, "best[protocol^=m3u8]/best", playback).await {
        Ok(resolved) => {
            info!("Resolved yt:{target} via yt-dlp");
            Ok(StreamUrl {
                url: resolved,
                via: "yt-dlp".to_string(),
            })
        }
        Err(err) => {
            let lc = err.to_string().to_ascii_lowercase();
            if lc.contains("not live")
                || lc.contains("offline")
                || lc.contains("live event will begin")
                || lc.contains("not currently live")
            {
                Err(SourceError::Offline(target.to_string()).into())
            } else {
                Err(err.context(format!("YouTube 取流失敗 ({target})")))
            }
        }
    }
}

pub fn find_ytdlp_binary(configured: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if !configured.trim().is_empty() {
        candidates.push(PathBuf::from(configured.trim()));
    }
    candidates.push(PathBuf::from(r"C:\mpv-lazy\yt-dlp.exe"));
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let py_base = PathBuf::from(local).join("Programs").join("Python");
        for ver in ["Python315", "Python314", "Python313", "Python312", "Python311"] {
            candidates.push(py_base.join(ver).join("Scripts").join("yt-dlp.exe"));
        }
    }
    if let Some(in_path) = find_in_path("yt-dlp.exe").or_else(|| find_in_path("yt-dlp")) {
        candidates.push(in_path);
    }
    candidates.into_iter().find(|p| p.is_file())
}

async fn resolve_via_ytdlp(
    page_url: &str,
    format_expr: &str,
    playback: &PlaybackConfig,
) -> Result<String> {
    let bin = find_ytdlp_binary(&playback.yt_dlp_path)
        .ok_or_else(|| anyhow!("找不到 yt-dlp.exe（設定路徑：{}）", playback.yt_dlp_path))?;

    let mut cmd = Command::new(&bin);
    cmd.args(["-f", format_expr, "--no-warnings", "--get-url", page_url]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .context("yt-dlp 執行逾時 (20s)")?
        .with_context(|| format!("無法啟動 yt-dlp: {}", bin.display()))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!(
            "yt-dlp 失敗 (exit {:?}): {}",
            out.status.code(),
            if stderr.is_empty() {
                "無錯誤訊息".to_string()
            } else {
                stderr
            }
        ));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let url = stdout
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("http://") || l.starts_with("https://"))
        .ok_or_else(|| anyhow!("yt-dlp 未輸出有效的串流 URL"))?;

    Ok(url.to_string())
}

async fn resolve_via_streamlink(page_url: &str) -> Result<String> {
    let bin = find_in_path("streamlink.exe")
        .or_else(|| find_in_path("streamlink"))
        .ok_or_else(|| anyhow!("未安裝 streamlink"))?;

    let mut cmd = Command::new(&bin);
    cmd.args(["--stream-url", page_url, "best"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .context("streamlink 執行逾時 (20s)")?
        .with_context(|| format!("無法啟動 streamlink: {}", bin.display()))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(anyhow!(
            "streamlink 失敗 (exit {:?}): {}",
            out.status.code(),
            stderr
        ));
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    let url = stdout
        .lines()
        .map(str::trim)
        .find(|l| l.starts_with("http://") || l.starts_with("https://"))
        .ok_or_else(|| anyhow!("streamlink 未輸出有效的串流 URL"))?;

    Ok(url.to_string())
}

pub fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(exe_name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}
