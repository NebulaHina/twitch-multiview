use eframe::egui;
use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tracing::{debug, info, warn};

const TWITCH_IRC_WS_URL: &str = "wss://irc-ws.chat.twitch.tv:443";
pub const MAX_CHAT_MESSAGES: usize = 300;

/// 聊天訊息中的文字或表情符號區段
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatSegment {
    Text(String),
    Emote { id: String, code: String },
}

/// 單則已解析的 Twitch PRIVMSG 聊天訊息
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub id: Option<String>,
    pub user_login: String,
    pub display_name: String,
    pub color: Option<[u8; 3]>,
    pub badges: Vec<String>,
    pub text: String,
    pub segments: Vec<ChatSegment>,
    pub timestamp_ms: u64,
}

/// 由純函式解析出的 IRC 事件
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrcParsedEvent {
    Ping(String),
    PrivMsg(ChatMessage),
    /// target_login 為 None 代表整頻道清空；Some(login) 代表清除該使用者訊息
    ClearChat { target_login: Option<String> },
    /// 刪除單則指定訊息 ID
    ClearMsg { target_msg_id: String },
    Notice(String),
}

/// 背景聊天任務傳回 UI 的事件
pub enum ChatEvent {
    Connected { channel: String },
    Disconnected { channel: String, reason: String },
    Message { channel: String, msg: ChatMessage },
    ClearChat { channel: String, target_login: Option<String> },
    ClearMsg { channel: String, target_msg_id: String },
    Notice { channel: String, text: String },
    Error { channel: String, error: String },
    EmoteLoaded {
        emote_id: String,
        rgba: Vec<u8>,
        width: usize,
        height: usize,
    },
    EmoteFailed { emote_id: String },
}

/// 產生 Twitch v2 表情符號圖片網址
pub fn build_emote_url(emote_id: &str) -> String {
    format!("https://static-cdn.jtvnw.net/emoticons/v2/{emote_id}/default/dark/1.0")
}

/// 解析 IRCv3 tag 跳脫字元（\s、\:、\\、\r、\n）
fn unescape_irc_tag_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('s') => out.push(' '),
                Some(':') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 解析 `#RRGGBB` 色彩字串，無效時回傳 None
pub fn parse_hex_rgb(hex: &str) -> Option<[u8; 3]> {
    let h = hex.trim().strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some([r, g, b])
}

/// 將 PRIVMSG 文字依 Twitch `emotes` tag（例如 `25:0-4,12-16/1902:6-10`）切成文字與表情區段
pub fn split_message_segments(text: &str, emotes_tag: &str) -> Vec<ChatSegment> {
    if emotes_tag.trim().is_empty() {
        return vec![ChatSegment::Text(text.to_string())];
    }

    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    let mut spans: Vec<(usize, usize, String)> = Vec::new();

    for entry in emotes_tag.split('/') {
        let Some((emote_id, positions)) = entry.split_once(':') else {
            continue;
        };
        if emote_id.trim().is_empty() {
            continue;
        }
        for range_str in positions.split(',') {
            let Some((s_str, e_str)) = range_str.split_once('-') else {
                continue;
            };
            let (Ok(start), Ok(end)) = (s_str.parse::<usize>(), e_str.parse::<usize>()) else {
                continue;
            };
            // Twitch 的區間是含頭含尾（inclusive）字元索引，必須檢查邊界避免 panic
            if start <= end && end < total {
                spans.push((start, end, emote_id.trim().to_string()));
            }
        }
    }

    if spans.is_empty() {
        return vec![ChatSegment::Text(text.to_string())];
    }

    spans.sort_by_key(|(start, _, _)| *start);

    let mut segments = Vec::new();
    let mut cursor = 0usize;
    for (start, end, emote_id) in spans {
        if start < cursor {
            continue;
        }
        if start > cursor {
            let slice: String = chars[cursor..start].iter().collect();
            if !slice.is_empty() {
                segments.push(ChatSegment::Text(slice));
            }
        }
        let code: String = chars[start..=end].iter().collect();
        segments.push(ChatSegment::Emote { id: emote_id, code });
        cursor = end + 1;
    }

    if cursor < total {
        let tail: String = chars[cursor..total].iter().collect();
        if !tail.is_empty() {
            segments.push(ChatSegment::Text(tail));
        }
    }

    if segments.is_empty() {
        vec![ChatSegment::Text(text.to_string())]
    } else {
        segments
    }
}

/// 純函式：解析單行 Twitch IRC 協定訊息（便於單元測試，零 panic）
pub fn parse_irc_line(raw_line: &str) -> Option<IrcParsedEvent> {
    let line = raw_line.trim_end_matches(['\r', '\n']);
    if line.is_empty() {
        return None;
    }

    let mut rest = line;
    let mut tags: HashMap<String, String> = HashMap::new();

    // 1. 解析選配的 IRCv3 @tags 區塊
    if let Some(after_at) = rest.strip_prefix('@') {
        let (tag_str, next) = after_at.split_once(' ')?;
        rest = next.trim_start();
        for pair in tag_str.split(';') {
            if let Some((k, v)) = pair.split_once('=') {
                tags.insert(k.to_string(), unescape_irc_tag_value(v));
            }
        }
    }

    // 2. 解析選配的 :prefix 區塊
    let mut prefix_login = String::new();
    if let Some(after_colon) = rest.strip_prefix(':') {
        let (prefix, next) = after_colon.split_once(' ')?;
        rest = next.trim_start();
        if let Some((nick, _)) = prefix.split_once('!') {
            prefix_login = nick.to_ascii_lowercase();
        }
    }

    // 3. 解析指令名稱與參數 / trailing
    let (cmd, params_and_trailing) = match rest.split_once(' ') {
        Some((c, r)) => (c, r),
        None => (rest, ""),
    };

    let trailing = if let Some(stripped) = params_and_trailing.strip_prefix(':') {
        Some(stripped)
    } else {
        params_and_trailing.split_once(" :").map(|(_, t)| t)
    };

    match cmd {
        "PING" => {
            let token = trailing.unwrap_or("tmi.twitch.tv").to_string();
            Some(IrcParsedEvent::Ping(token))
        }
        "PRIVMSG" => {
            let text = trailing.unwrap_or("").to_string();
            let display_name = tags
                .get("display-name")
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| {
                    if prefix_login.is_empty() {
                        "unknown".to_string()
                    } else {
                        prefix_login.clone()
                    }
                });
            let user_login = if prefix_login.is_empty() {
                display_name.to_ascii_lowercase()
            } else {
                prefix_login
            };
            let color = tags.get("color").and_then(|c| parse_hex_rgb(c));
            let emotes_raw = tags.get("emotes").map(String::as_str).unwrap_or("");
            let segments = split_message_segments(&text, emotes_raw);
            let badges = tags
                .get("badges")
                .map(|b| {
                    b.split(',')
                        .filter_map(|item| item.split('/').next())
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let timestamp_ms = tags
                .get("tmi-sent-ts")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let id = tags.get("id").filter(|s| !s.is_empty()).cloned();

            Some(IrcParsedEvent::PrivMsg(ChatMessage {
                id,
                user_login,
                display_name,
                color,
                badges,
                text,
                segments,
                timestamp_ms,
            }))
        }
        "CLEARCHAT" => {
            let target = trailing
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase());
            Some(IrcParsedEvent::ClearChat {
                target_login: target,
            })
        }
        "CLEARMSG" => {
            let msg_id = tags.get("target-msg-id").cloned().unwrap_or_default();
            if msg_id.is_empty() {
                None
            } else {
                Some(IrcParsedEvent::ClearMsg {
                    target_msg_id: msg_id,
                })
            }
        }
        "NOTICE" => {
            let text = trailing.unwrap_or("").to_string();
            if text.is_empty() {
                None
            } else {
                Some(IrcParsedEvent::Notice(text))
            }
        }
        _ => None,
    }
}

/// 單一頻道的聊天紀錄與連線狀態
pub struct ChannelChatState {
    pub connected: bool,
    pub messages: VecDeque<ChatMessage>,
    pub status_text: String,
    pub total_received: u64,
}

impl Default for ChannelChatState {
    fn default() -> Self {
        Self {
            connected: false,
            messages: VecDeque::with_capacity(MAX_CHAT_MESSAGES),
            status_text: String::new(),
            total_received: 0,
        }
    }
}

struct ActiveChannelConn {
    shutdown_tx: Option<oneshot::Sender<()>>,
    send_tx: mpsc::UnboundedSender<String>,
}

/// 管理所有開啟頻道的 Twitch IRC WebSocket 連線與 Emote 貼圖快取
pub struct ChatManager {
    rt: TokioHandle,
    http: Client,
    evt_tx: mpsc::UnboundedSender<ChatEvent>,
    evt_rx: mpsc::UnboundedReceiver<ChatEvent>,
    conns: HashMap<String, ActiveChannelConn>,
    pub channels: HashMap<String, ChannelChatState>,
    pub emote_textures: HashMap<String, egui::TextureHandle>,
    emote_pending: HashSet<String>,
    emote_failed: HashSet<String>,
    auth_creds: Option<(String, String)>,
}

impl ChatManager {
    pub fn new(rt: TokioHandle, http: Client) -> Self {
        let (evt_tx, evt_rx) = mpsc::unbounded_channel();
        Self {
            rt,
            http,
            evt_tx,
            evt_rx,
            conns: HashMap::new(),
            channels: HashMap::new(),
            emote_textures: HashMap::new(),
            emote_pending: HashSet::new(),
            emote_failed: HashSet::new(),
            auth_creds: None,
        }
    }

    /// 設定或清除已登入的 OAuth 憑證（變更時自動重連現有聊天連線）
    pub fn set_auth(&mut self, creds: Option<(String, String)>, ctx: &egui::Context) {
        if self.auth_creds == creds {
            return;
        }
        self.auth_creds = creds;
        let open_list: Vec<String> = self.conns.keys().cloned().collect();
        for ch in open_list {
            self.disconnect_channel(&ch);
            self.connect_channel(&ch, ctx);
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.auth_creds.is_some()
    }

    pub fn is_channel_connected(&self, login: &str) -> bool {
        let key = login.trim().to_ascii_lowercase();
        self.conns.contains_key(&key)
    }

    pub fn open_channel_list(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.conns.keys().cloned().collect();
        keys.sort();
        keys
    }

    /// 開啟指定 Twitch 頻道的獨立 WebSocket 連線（已連線則不重複建立）
    pub fn connect_channel(&mut self, login: &str, ctx: &egui::Context) {
        let key = login.trim().to_ascii_lowercase();
        if key.is_empty() || self.conns.contains_key(&key) {
            return;
        }

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let (send_tx, send_rx) = mpsc::unbounded_channel();
        let evt_tx = self.evt_tx.clone();
        let creds = self.auth_creds.clone();
        let repaint_ctx = ctx.clone();
        let ch_name = key.clone();

        self.conns.insert(
            key.clone(),
            ActiveChannelConn {
                shutdown_tx: Some(shutdown_tx),
                send_tx,
            },
        );
        let entry = self.channels.entry(key).or_default();
        entry.connected = false;
        entry.status_text = "connecting".to_string();

        self.rt.spawn(async move {
            run_channel_ws_loop(ch_name, creds, shutdown_rx, send_rx, evt_tx, repaint_ctx).await;
        });
    }

    /// 關閉指定頻道的 WebSocket 連線並釋放訊息緩衝
    pub fn disconnect_channel(&mut self, login: &str) {
        let key = login.trim().to_ascii_lowercase();
        if let Some(mut conn) = self.conns.remove(&key) {
            if let Some(tx) = conn.shutdown_tx.take() {
                let _ = tx.send(());
            }
            info!("請求關閉聊天連線並清理資源: #{key}");
        }
        self.channels.remove(&key);
    }

    /// 關閉全部聊天連線（程式退出時呼叫）
    pub fn disconnect_all(&mut self) {
        let keys: Vec<String> = self.conns.keys().cloned().collect();
        for k in keys {
            self.disconnect_channel(&k);
        }
    }

    /// 在已登入狀態下發送聊天訊息到指定頻道
    pub fn send_message(&self, login: &str, text: &str) -> bool {
        let key = login.trim().to_ascii_lowercase();
        let trimmed = text.trim();
        if trimmed.is_empty() || self.auth_creds.is_none() {
            return false;
        }
        if let Some(conn) = self.conns.get(&key) {
            return conn.send_tx.send(trimmed.to_string()).is_ok();
        }
        false
    }

    /// 非阻塞下載尚未快取的 Emote 圖片
    fn queue_emote_download(&mut self, emote_id: &str, ctx: &egui::Context) {
        if emote_id.is_empty()
            || self.emote_textures.contains_key(emote_id)
            || self.emote_pending.contains(emote_id)
            || self.emote_failed.contains(emote_id)
        {
            return;
        }
        self.emote_pending.insert(emote_id.to_string());
        let eid = emote_id.to_string();
        let url = build_emote_url(&eid);
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            let resp = match client.get(&url).send().await {
                Ok(r) if r.status().is_success() => r,
                _ => {
                    let _ = tx.send(ChatEvent::EmoteFailed { emote_id: eid });
                    return;
                }
            };
            let Ok(bytes) = resp.bytes().await else {
                let _ = tx.send(ChatEvent::EmoteFailed { emote_id: eid });
                return;
            };
            let decoded = tokio::task::spawn_blocking(move || {
                let img = image::load_from_memory(&bytes).ok()?;
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                Some((rgba.into_raw(), w as usize, h as usize))
            })
            .await
            .ok()
            .flatten();

            if let Some((rgba, width, height)) = decoded {
                let _ = tx.send(ChatEvent::EmoteLoaded {
                    emote_id: eid,
                    rgba,
                    width,
                    height,
                });
                repaint_ctx.request_repaint();
            } else {
                let _ = tx.send(ChatEvent::EmoteFailed { emote_id: eid });
            }
        });
    }

    /// 每幀從背景 channel 收取事件並更新 UI 狀態與貼圖快取
    pub fn drain_events(&mut self, ctx: &egui::Context) -> Vec<String> {
        let mut errors = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            match ev {
                ChatEvent::Connected { channel } => {
                    if let Some(st) = self.channels.get_mut(&channel) {
                        st.connected = true;
                        st.status_text = "connected".to_string();
                    }
                }
                ChatEvent::Disconnected { channel, reason } => {
                    if let Some(st) = self.channels.get_mut(&channel) {
                        st.connected = false;
                        st.status_text = reason;
                    }
                }
                ChatEvent::Message { channel, msg } => {
                    // 非阻塞預抓訊息中的每個 emote 圖片
                    let emote_ids: Vec<String> = msg
                        .segments
                        .iter()
                        .filter_map(|seg| match seg {
                            ChatSegment::Emote { id, .. } => Some(id.clone()),
                            ChatSegment::Text(_) => None,
                        })
                        .collect();
                    for eid in emote_ids {
                        self.queue_emote_download(&eid, ctx);
                    }
                    if let Some(st) = self.channels.get_mut(&channel) {
                        st.total_received = st.total_received.saturating_add(1);
                        if st.messages.len() >= MAX_CHAT_MESSAGES {
                            st.messages.pop_front();
                        }
                        st.messages.push_back(msg);
                    }
                }
                ChatEvent::ClearChat {
                    channel,
                    target_login,
                } => {
                    if let Some(st) = self.channels.get_mut(&channel) {
                        match target_login {
                            None => {
                                st.messages.clear();
                                info!("CLEARCHAT 清空頻道 #{channel} 全部訊息");
                            }
                            Some(user) => {
                                st.messages
                                    .retain(|m| !m.user_login.eq_ignore_ascii_case(&user));
                                debug!("CLEARCHAT 移除 #{channel} 使用者 {user} 的訊息");
                            }
                        }
                    }
                }
                ChatEvent::ClearMsg {
                    channel,
                    target_msg_id,
                } => {
                    if let Some(st) = self.channels.get_mut(&channel) {
                        st.messages
                            .retain(|m| m.id.as_deref() != Some(target_msg_id.as_str()));
                    }
                }
                ChatEvent::Notice { channel, text } => {
                    if let Some(st) = self.channels.get_mut(&channel) {
                        st.status_text = text;
                    }
                }
                ChatEvent::Error { channel, error } => {
                    if let Some(st) = self.channels.get_mut(&channel) {
                        st.connected = false;
                        st.status_text = error.clone();
                    }
                    errors.push(format!("聊天室 #{channel}: {error}"));
                }
                ChatEvent::EmoteLoaded {
                    emote_id,
                    rgba,
                    width,
                    height,
                } => {
                    self.emote_pending.remove(&emote_id);
                    if width > 0 && height > 0 && rgba.len() == width * height * 4 {
                        let color_img = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                        let handle = ctx.load_texture(
                            format!("emote_{emote_id}"),
                            color_img,
                            egui::TextureOptions::LINEAR,
                        );
                        self.emote_textures.insert(emote_id, handle);
                    }
                }
                ChatEvent::EmoteFailed { emote_id } => {
                    self.emote_pending.remove(&emote_id);
                    self.emote_failed.insert(emote_id);
                }
            }
        }
        errors
    }
}

impl Drop for ChatManager {
    fn drop(&mut self) {
        self.disconnect_all();
    }
}

fn random_justinfan_nick(seed_key: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = DefaultHasher::new();
    nanos.hash(&mut hasher);
    seed_key.hash(&mut hasher);
    let num = 10_000 + (hasher.finish() % 90_000) as u32;
    format!("justinfan{num}")
}

/// 單一頻道的 WebSocket 主迴圈（含自動重連、PING/PONG、優雅斷線）
async fn run_channel_ws_loop(
    channel: String,
    creds: Option<(String, String)>,
    mut shutdown_rx: oneshot::Receiver<()>,
    mut send_rx: mpsc::UnboundedReceiver<String>,
    evt_tx: mpsc::UnboundedSender<ChatEvent>,
    repaint_ctx: egui::Context,
) {
    let mut backoff_secs = 2u64;

    loop {
        if shutdown_rx.try_recv().is_ok() {
            break;
        }

        info!("正在連線 Twitch IRC WebSocket: #{channel}");
        let connect_fut = tokio::time::timeout(
            Duration::from_secs(15),
            tokio_tungstenite::connect_async(TWITCH_IRC_WS_URL),
        );

        let ws_stream = tokio::select! {
            _ = &mut shutdown_rx => {
                info!("Twitch IRC WebSocket 已在連線前取消並關閉: #{channel}");
                return;
            }
            res = connect_fut => match res {
                Ok(Ok((stream, _))) => stream,
                Ok(Err(e)) => {
                    let msg = format!("WebSocket 連線失敗: {e}");
                    warn!("#{channel} {msg}");
                    let _ = evt_tx.send(ChatEvent::Error { channel: channel.clone(), error: msg });
                    repaint_ctx.request_repaint();
                    if sleep_or_shutdown(&mut shutdown_rx, backoff_secs).await {
                        return;
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
                Err(_) => {
                    let msg = "WebSocket 連線逾時 (15s)".to_string();
                    warn!("#{channel} {msg}");
                    let _ = evt_tx.send(ChatEvent::Error { channel: channel.clone(), error: msg });
                    repaint_ctx.request_repaint();
                    if sleep_or_shutdown(&mut shutdown_rx, backoff_secs).await {
                        return;
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                    continue;
                }
            }
        };

        backoff_secs = 2;
        let (mut write, mut read) = ws_stream.split();

        // 依規格送出 IRC 握手序列（CAP REQ、PASS、NICK、JOIN）
        let (pass_line, nick_line) = match &creds {
            Some((login, token)) => (
                format!("PASS oauth:{token}\r\n"),
                format!("NICK {login}\r\n"),
            ),
            None => (
                "PASS SCHMOOZE\r\n".to_string(),
                format!("NICK {}\r\n", random_justinfan_nick(&channel)),
            ),
        };
        let handshake = [
            "CAP REQ :twitch.tv/tags twitch.tv/commands\r\n".to_string(),
            pass_line,
            nick_line,
            format!("JOIN #{channel}\r\n"),
        ];

        let mut handshake_ok = true;
        for frame in handshake {
            if let Err(e) = write.send(WsMessage::Text(frame)).await {
                let msg = format!("IRC 握手送出失敗: {e}");
                warn!("#{channel} {msg}");
                let _ = evt_tx.send(ChatEvent::Error {
                    channel: channel.clone(),
                    error: msg,
                });
                handshake_ok = false;
                break;
            }
        }
        if !handshake_ok {
            if sleep_or_shutdown(&mut shutdown_rx, backoff_secs).await {
                return;
            }
            continue;
        }

        info!("Twitch IRC 已加入頻道: #{channel}");
        let _ = evt_tx.send(ChatEvent::Connected {
            channel: channel.clone(),
        });
        repaint_ctx.request_repaint();

        let mut keepalive = tokio::time::interval(Duration::from_secs(30));
        keepalive.tick().await;

        let mut should_exit = false;
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    let _ = write.send(WsMessage::Text(format!("PART #{channel}\r\n"))).await;
                    let _ = write.send(WsMessage::Close(None)).await;
                    info!("Twitch IRC WebSocket 已主動斷開: #{channel}");
                    should_exit = true;
                    break;
                }
                _ = keepalive.tick() => {
                    if let Err(e) = write.send(WsMessage::Text("PING :tmi.twitch.tv\r\n".to_string())).await {
                        warn!("#{channel} keepalive PING 失敗: {e}");
                        break;
                    }
                }
                Some(outgoing) = send_rx.recv() => {
                    let line = format!("PRIVMSG #{channel} :{outgoing}\r\n");
                    if let Err(e) = write.send(WsMessage::Text(line)).await {
                        warn!("#{channel} 送出聊天訊息失敗: {e}");
                        let _ = evt_tx.send(ChatEvent::Error {
                            channel: channel.clone(),
                            error: format!("送出訊息失敗: {e}"),
                        });
                        break;
                    }
                }
                next_msg = read.next() => {
                    match next_msg {
                        Some(Ok(WsMessage::Text(payload))) => {
                            let mut dirty = false;
                            for raw_line in payload.split("\r\n") {
                                if raw_line.is_empty() {
                                    continue;
                                }
                                if let Some(parsed) = parse_irc_line(raw_line) {
                                    match parsed {
                                        IrcParsedEvent::Ping(token) => {
                                            let pong = format!("PONG :{token}\r\n");
                                            if let Err(e) = write.send(WsMessage::Text(pong)).await {
                                                warn!("#{channel} 回覆 PONG 失敗: {e}");
                                                break;
                                            }
                                            debug!("#{channel} 已回覆 PONG :{token}");
                                        }
                                        IrcParsedEvent::PrivMsg(msg) => {
                                            let _ = evt_tx.send(ChatEvent::Message {
                                                channel: channel.clone(),
                                                msg,
                                            });
                                            dirty = true;
                                        }
                                        IrcParsedEvent::ClearChat { target_login } => {
                                            let _ = evt_tx.send(ChatEvent::ClearChat {
                                                channel: channel.clone(),
                                                target_login,
                                            });
                                            dirty = true;
                                        }
                                        IrcParsedEvent::ClearMsg { target_msg_id } => {
                                            let _ = evt_tx.send(ChatEvent::ClearMsg {
                                                channel: channel.clone(),
                                                target_msg_id,
                                            });
                                            dirty = true;
                                        }
                                        IrcParsedEvent::Notice(text) => {
                                            let _ = evt_tx.send(ChatEvent::Notice {
                                                channel: channel.clone(),
                                                text,
                                            });
                                            dirty = true;
                                        }
                                    }
                                }
                            }
                            if dirty {
                                repaint_ctx.request_repaint();
                            }
                        }
                        Some(Ok(WsMessage::Ping(data))) => {
                            let _ = write.send(WsMessage::Pong(data)).await;
                        }
                        Some(Ok(WsMessage::Close(_))) => {
                            warn!("Twitch IRC 伺服器關閉連線: #{channel}");
                            break;
                        }
                        Some(Err(e)) => {
                            warn!("Twitch IRC 讀取錯誤 (#{channel}): {e}");
                            break;
                        }
                        None => {
                            warn!("Twitch IRC 串流結束: #{channel}");
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        if should_exit {
            break;
        }

        let _ = evt_tx.send(ChatEvent::Disconnected {
            channel: channel.clone(),
            reason: format!("reconnecting ({backoff_secs}s)"),
        });
        repaint_ctx.request_repaint();

        if sleep_or_shutdown(&mut shutdown_rx, backoff_secs).await {
            break;
        }
        backoff_secs = (backoff_secs * 2).min(30);
    }

    info!("Twitch IRC 背景工作已結束: #{channel}");
}

async fn sleep_or_shutdown(shutdown_rx: &mut oneshot::Receiver<()>, secs: u64) -> bool {
    tokio::select! {
        _ = shutdown_rx => true,
        _ = tokio::time::sleep(Duration::from_secs(secs)) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_privmsg_tags_and_emotes() {
        let line = "@badges=broadcaster/1,subscriber/12;color=#9146FF;display-name=Haruno;emotes=25:0-4,12-16/1902:6-10;id=abc-123;tmi-sent-ts=1730000000000 :haruno!haruno@haruno.tmi.twitch.tv PRIVMSG #harunoyayoich :Kappa Keepo Kappa hi\r\n";
        let ev = parse_irc_line(line);
        let Some(IrcParsedEvent::PrivMsg(msg)) = ev else {
            panic!("expected PrivMsg");
        };
        assert_eq!(msg.display_name, "Haruno");
        assert_eq!(msg.user_login, "haruno");
        assert_eq!(msg.color, Some([0x91, 0x46, 0xFF]));
        assert_eq!(msg.badges, vec!["broadcaster", "subscriber"]);
        assert_eq!(msg.id.as_deref(), Some("abc-123"));
        assert_eq!(msg.timestamp_ms, 1730000000000);
        assert_eq!(
            msg.segments,
            vec![
                ChatSegment::Emote {
                    id: "25".into(),
                    code: "Kappa".into()
                },
                ChatSegment::Text(" ".into()),
                ChatSegment::Emote {
                    id: "1902".into(),
                    code: "Keepo".into()
                },
                ChatSegment::Text(" ".into()),
                ChatSegment::Emote {
                    id: "25".into(),
                    code: "Kappa".into()
                },
                ChatSegment::Text(" hi".into()),
            ]
        );
    }

    #[test]
    fn parses_ping_and_clearchat_and_clearmsg() {
        assert_eq!(
            parse_irc_line("PING :tmi.twitch.tv\r\n"),
            Some(IrcParsedEvent::Ping("tmi.twitch.tv".into()))
        );
        assert_eq!(
            parse_irc_line(":tmi.twitch.tv CLEARCHAT #room\r\n"),
            Some(IrcParsedEvent::ClearChat { target_login: None })
        );
        assert_eq!(
            parse_irc_line(":tmi.twitch.tv CLEARCHAT #room :BadUser\r\n"),
            Some(IrcParsedEvent::ClearChat {
                target_login: Some("baduser".into())
            })
        );
        assert_eq!(
            parse_irc_line("@target-msg-id=msg-99 :tmi.twitch.tv CLEARMSG #room :oops\r\n"),
            Some(IrcParsedEvent::ClearMsg {
                target_msg_id: "msg-99".into()
            })
        );
    }
}
