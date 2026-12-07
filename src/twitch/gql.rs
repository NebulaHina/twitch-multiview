use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tracing::{debug, warn};

pub const TWITCH_WEB_CLIENT_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const TWITCH_GQL_URL: &str = "https://gql.twitch.tv/gql";

#[derive(Debug, Error)]
pub enum GqlError {
    #[error("頻道 {0} 目前未開台 (404)")]
    ChannelOffline(String),
    #[error("頻道 {0} 受地區或訂閱限制無法播放 (403)")]
    GeoRestricted(String),
}

#[derive(Debug, Clone)]
pub struct PlaybackToken {
    pub value: String,
    pub signature: String,
}

#[derive(Debug, Deserialize)]
struct GqlResponse {
    data: Option<GqlData>,
    errors: Option<Vec<GqlErrorItem>>,
}

#[derive(Debug, Deserialize)]
struct GqlErrorItem {
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GqlData {
    #[serde(rename = "streamPlaybackAccessToken")]
    stream_playback_access_token: Option<RawToken>,
}

#[derive(Debug, Deserialize)]
struct RawToken {
    value: Option<String>,
    signature: Option<String>,
}

/// Fetch Twitch `PlaybackAccessToken` via PersistedQuery GQL (SPEC 4.1).
pub async fn fetch_playback_token(
    client: &Client,
    login: &str,
    persisted_hash: &str,
) -> Result<PlaybackToken> {
    let login_lc = login.trim().to_ascii_lowercase();
    if login_lc.is_empty() {
        return Err(anyhow!("Twitch 頻道名稱不可為空"));
    }

    let body = json!({
        "operationName": "PlaybackAccessToken",
        "variables": {
            "isLive": true,
            "login": login_lc,
            "isVod": false,
            "vodID": "",
            "playerType": "site"
        },
        "extensions": {
            "persistedQuery": {
                "version": 1,
                "sha256Hash": persisted_hash
            }
        }
    });

    let body_str = serde_json::to_string(&body).context("序列化 GQL 請求失敗")?;

    let resp = client
        .post(TWITCH_GQL_URL)
        .header("Client-Id", TWITCH_WEB_CLIENT_ID)
        .header("Content-Type", "text/plain; charset=UTF-8")
        .body(body_str)
        .send()
        .await
        .with_context(|| format!("連線 Twitch GQL 失敗 ({login_lc})"))?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .with_context(|| format!("讀取 Twitch GQL 回應失敗 ({login_lc})"))?;

    if !status.is_success() {
        return Err(anyhow!(
            "Twitch GQL 回應 HTTP {}: {}",
            status.as_u16(),
            truncate_for_log(&text, 200)
        ));
    }

    let parsed: GqlResponse = serde_json::from_str(&text)
        .with_context(|| format!("解析 Twitch GQL JSON 失敗: {}", truncate_for_log(&text, 200)))?;

    if let Some(errs) = parsed.errors {
        let joined = errs
            .into_iter()
            .filter_map(|e| e.message)
            .collect::<Vec<_>>()
            .join("; ");
        if !joined.is_empty() {
            warn!("Twitch GQL returned errors for {login_lc}: {joined}");
            return Err(anyhow!("Twitch GQL 錯誤: {joined}"));
        }
    }

    let raw_tok = parsed
        .data
        .and_then(|d| d.stream_playback_access_token)
        .ok_or_else(|| anyhow!("Twitch GQL 未回傳 streamPlaybackAccessToken（頻道可能不存在或 PQ hash 過期）"))?;

    let value = raw_tok
        .value
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Twitch GQL token.value 為空"))?;
    let signature = raw_tok
        .signature
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Twitch GQL token.signature 為空"))?;

    Ok(PlaybackToken { value, signature })
}

/// Build the Usher master HLS playlist URL with percent-encoded token (SPEC 4.1).
pub fn build_usher_hls_url(login: &str, token: &PlaybackToken) -> String {
    let login_lc = login.trim().to_ascii_lowercase();
    let p = random_six_digits(&login_lc);
    let encoded_token = urlencoding::encode(&token.value);
    let encoded_sig = urlencoding::encode(&token.signature);
    format!(
        "https://usher.ttvnw.net/api/channel/hls/{login_lc}.m3u8\
        ?allow_source=true&allow_audio_only=true&fast_bread=true\
        &player=twitchweb&playlist_include_framerate=true\
        &supported_codecs=av1,h264&p={p}\
        &sig={encoded_sig}&token={encoded_token}"
    )
}

/// Fetch token, assemble Usher HLS URL, and probe Usher to distinguish live / offline / 403.
pub async fn resolve_twitch_hls(
    client: &Client,
    login: &str,
    persisted_hash: &str,
) -> Result<String> {
    let token = fetch_playback_token(client, login, persisted_hash).await?;
    let hls_url = build_usher_hls_url(login, &token);

    debug!("Probing Usher HLS for {login}");
    let probe = client
        .get(&hls_url)
        .send()
        .await
        .with_context(|| format!("驗證 Usher HLS 播放清單失敗 ({login})"))?;

    let code = probe.status().as_u16();
    match code {
        200 => {
            let body = probe.text().await.unwrap_or_default();
            if body.contains("#EXTM3U") {
                Ok(hls_url)
            } else {
                Err(anyhow!(
                    "Usher 回應不是有效的 m3u8 播放清單: {}",
                    truncate_for_log(&body, 160)
                ))
            }
        }
        404 => Err(GqlError::ChannelOffline(login.to_string()).into()),
        403 => Err(GqlError::GeoRestricted(login.to_string()).into()),
        _ => {
            let body = probe.text().await.unwrap_or_default();
            Err(anyhow!(
                "Usher 回應 HTTP {code}: {}",
                truncate_for_log(&body, 180)
            ))
        }
    }
}

fn random_six_digits(seed_str: &str) -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = DefaultHasher::new();
    nanos.hash(&mut hasher);
    seed_str.hash(&mut hasher);
    100_000 + (hasher.finish() % 900_000) as u32
}

fn truncate_for_log(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}
