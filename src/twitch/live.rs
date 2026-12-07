use crate::twitch::gql::TWITCH_WEB_CLIENT_ID;
use anyhow::{anyhow, Context, Result};
use eframe::egui;
use reqwest::Client;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc;
use tracing::{info, warn};

const TWITCH_GQL_URL: &str = "https://gql.twitch.tv/gql";
const MAX_BACKOFF_SECS: u64 = 300;

/// 單一頻道的即時開台狀態與實況主資訊
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct LiveStreamInfo {
    pub login: String,
    pub user_id: String,
    pub display_name: String,
    pub avatar_url: String,
    pub is_live: bool,
    pub stream_id: Option<String>,
    pub title: String,
    pub game: String,
    pub viewers: u64,
    pub created_at: Option<String>,
}

/// 開台輪詢背景任務控制指令
#[allow(dead_code)]
pub enum LivePollerCmd {
    UpdateChannels(Vec<String>),
    UpdateInterval(u64),
    SetLastLive(HashMap<String, bool>),
    PollNow,
    Stop,
}

/// 開台輪詢回傳 UI 的事件
pub enum LivePollerEvent {
    BatchChecked {
        statuses: HashMap<String, LiveStreamInfo>,
        went_live: Vec<LiveStreamInfo>,
        last_live: HashMap<String, bool>,
        checked_at_unix: u64,
    },
    PollError {
        message: String,
        next_retry_secs: u64,
    },
}

/// 透過公開 GQL（不需 persistedQuery、不需 OAuth）一次查詢多個 Twitch 頻道開台狀態
pub async fn fetch_live_status_batch(
    client: &Client,
    logins: &[String],
) -> Result<HashMap<String, LiveStreamInfo>> {
    let mut cleaned: Vec<String> = logins
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    cleaned.sort();
    cleaned.dedup();

    let mut out = HashMap::new();
    if cleaned.is_empty() {
        return Ok(out);
    }

    // 每次最多查詢 20 個 alias，避免單次 GQL 查詢過長
    for chunk in cleaned.chunks(20) {
        let mut var_decls = Vec::with_capacity(chunk.len());
        let mut alias_fields = Vec::with_capacity(chunk.len());
        let mut vars = Map::new();

        for (idx, login) in chunk.iter().enumerate() {
            let var_name = format!("u{idx}");
            var_decls.push(format!("${var_name}:String!"));
            alias_fields.push(format!(
                "{var_name}:user(login:${var_name}){{ id displayName profileImageURL(width: 70) stream {{ id title viewersCount createdAt game {{ name }} }} }}"
            ));
            vars.insert(var_name, Value::String(login.clone()));
        }

        let query = format!(
            "query({}){{ {} }}",
            var_decls.join(","),
            alias_fields.join(" ")
        );

        let body = serde_json::to_string(&json!({
            "query": query,
            "variables": Value::Object(vars),
        }))
        .context("序列化開台查詢 GQL 失敗")?;

        let resp = client
            .post(TWITCH_GQL_URL)
            .header("Client-Id", TWITCH_WEB_CLIENT_ID)
            .header("Content-Type", "text/plain; charset=UTF-8")
            .body(body)
            .send()
            .await
            .context("連線 Twitch GQL 查詢開台狀態失敗")?;

        let status = resp.status();
        let text = resp.text().await.context("讀取開台查詢回應失敗")?;
        if !status.is_success() {
            return Err(anyhow!(
                "開台查詢 GQL 回應 HTTP {}: {}",
                status.as_u16(),
                text.chars().take(180).collect::<String>()
            ));
        }

        let root: Value = serde_json::from_str(&text).context("解析開台查詢 JSON 失敗")?;
        let data = root
            .get("data")
            .and_then(Value::as_object)
            .ok_or_else(|| anyhow!("開台查詢 GQL 未回傳 data 物件"))?;

        for (idx, login) in chunk.iter().enumerate() {
            let key = format!("u{idx}");
            let user_val = data.get(&key).unwrap_or(&Value::Null);
            let user_id = user_val
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let display_name = user_val
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(login)
                .to_string();
            let avatar_url = user_val
                .get("profileImageURL")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let stream = user_val.get("stream").filter(|v| !v.is_null());

            let info = if let Some(st) = stream {
                LiveStreamInfo {
                    login: login.clone(),
                    user_id,
                    display_name,
                    avatar_url,
                    is_live: true,
                    stream_id: st.get("id").and_then(Value::as_str).map(String::from),
                    title: st
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    game: st
                        .get("game")
                        .and_then(|g| g.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    viewers: st
                        .get("viewersCount")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    created_at: st
                        .get("createdAt")
                        .and_then(Value::as_str)
                        .map(String::from),
                }
            } else {
                LiveStreamInfo {
                    login: login.clone(),
                    user_id,
                    display_name,
                    avatar_url,
                    is_live: false,
                    stream_id: None,
                    title: String::new(),
                    game: String::new(),
                    viewers: 0,
                    created_at: None,
                }
            };
            out.insert(login.clone(), info);
        }
    }

    Ok(out)
}

/// 啟動定時開台輪詢背景工作（支援失敗指數退避上限 5 分鐘、首輪不重複通知）
pub fn spawn_live_poller(
    rt: &TokioHandle,
    http: Client,
    initial_channels: Vec<String>,
    initial_last_live: HashMap<String, bool>,
    initial_interval_secs: u64,
    repaint_ctx: egui::Context,
) -> (
    mpsc::UnboundedSender<LivePollerCmd>,
    mpsc::UnboundedReceiver<LivePollerEvent>,
) {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let (evt_tx, evt_rx) = mpsc::unbounded_channel();

    rt.spawn(async move {
        let mut channels = initial_channels;
        let mut last_live = initial_last_live;
        let mut base_interval = initial_interval_secs.clamp(30, 300);
        let mut consecutive_failures: u32 = 0;
        let mut seeded_from_empty = last_live.is_empty();

        // 啟動後稍候 1.5 秒即執行第一次輪詢
        let mut next_delay = Duration::from_millis(1500);

        loop {
            let sleep_fut = tokio::time::sleep(next_delay);
            tokio::pin!(sleep_fut);

            let run_now;
            loop {
                tokio::select! {
                    _ = &mut sleep_fut => {
                        run_now = true;
                        break;
                    }
                    maybe_cmd = cmd_rx.recv() => {
                        match maybe_cmd {
                            Some(LivePollerCmd::UpdateChannels(list)) => {
                                channels = list;
                            }
                            Some(LivePollerCmd::UpdateInterval(secs)) => {
                                base_interval = secs.clamp(30, 300);
                            }
                            Some(LivePollerCmd::SetLastLive(map)) => {
                                last_live = map;
                                seeded_from_empty = false;
                            }
                            Some(LivePollerCmd::PollNow) => {
                                run_now = true;
                                break;
                            }
                            Some(LivePollerCmd::Stop) | None => {
                                info!("開台偵測輪詢任務已停止");
                                return;
                            }
                        }
                    }
                }
            }

            if !run_now {
                continue;
            }

            if channels.is_empty() {
                next_delay = Duration::from_secs(base_interval);
                continue;
            }

            match fetch_live_status_batch(&http, &channels).await {
                Ok(statuses) => {
                    if consecutive_failures > 0 {
                        info!("開台偵測已從網路異常恢復（連續失敗 {consecutive_failures} 次）");
                        consecutive_failures = 0;
                    }

                    let mut went_live = Vec::new();
                    for (login, st) in &statuses {
                        let prev = last_live.get(login).copied();
                        // 首次啟動（無既有紀錄）不把本來就在播的頻道當成剛開台；
                        // 僅在先前明確為 false 且現在變成 true 時觸發通知。
                        if !seeded_from_empty && prev == Some(false) && st.is_live {
                            went_live.push(st.clone());
                        }
                        last_live.insert(login.clone(), st.is_live);
                    }
                    seeded_from_empty = false;

                    let now_unix = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);

                    let _ = evt_tx.send(LivePollerEvent::BatchChecked {
                        statuses,
                        went_live,
                        last_live: last_live.clone(),
                        checked_at_unix: now_unix,
                    });
                    repaint_ctx.request_repaint();
                    next_delay = Duration::from_secs(base_interval);
                }
                Err(e) => {
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    let shift = consecutive_failures.saturating_sub(1).min(4);
                    let backoff = base_interval
                        .saturating_mul(1u64 << shift)
                        .min(MAX_BACKOFF_SECS);
                    // 僅於首次失敗或退避進入上限時寫入 warning，避免洗 log
                    if consecutive_failures == 1 || backoff == MAX_BACKOFF_SECS && consecutive_failures <= 4 {
                        warn!(
                            "開台偵測查詢失敗（第 {} 次），退避 {} 秒後重試：{:#}",
                            consecutive_failures, backoff, e
                        );
                    }
                    let _ = evt_tx.send(LivePollerEvent::PollError {
                        message: format!("{e}"),
                        next_retry_secs: backoff,
                    });
                    repaint_ctx.request_repaint();
                    next_delay = Duration::from_secs(backoff);
                }
            }
        }
    });

    (cmd_tx, evt_rx)
}
