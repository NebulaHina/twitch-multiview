use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutMode {
    Grid,
    OneWin,
}

impl Default for LayoutMode {
    fn default() -> Self {
        Self::Grid
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelPlatform {
    Twitch,
    YouTube,
    Direct,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// Original entry string from config (e.g. "harunoyayoich", "yt:@kyockchoV")
    pub raw: String,
    /// Safe ASCII identifier used in window title (`tm_{id}`) and pipe (`\\.\pipe\tm_{id}`)
    pub id: String,
    /// Login name / handle / URL target used by stream resolver
    pub target: String,
    /// Human-readable label shown in UI
    pub display_name: String,
    pub platform: ChannelPlatform,
}

impl Channel {
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return None;
        }

        let lower = trimmed.to_ascii_lowercase();

        if let Some(rest) = trimmed
            .strip_prefix("yt:")
            .or_else(|| trimmed.strip_prefix("YT:"))
        {
            let target = rest.trim().to_string();
            if target.is_empty() {
                return None;
            }
            let id = sanitize_id(&format!("yt_{target}"));
            return Some(Self {
                raw: format!("yt:{target}"),
                id,
                display_name: target.clone(),
                target,
                platform: ChannelPlatform::YouTube,
            });
        }

        if lower.contains("youtube.com/") || lower.contains("youtu.be/") {
            let display = trimmed
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(trimmed)
                .to_string();
            let id = sanitize_id(&format!("yt_{display}"));
            return Some(Self {
                raw: trimmed.to_string(),
                id,
                display_name: display,
                target: trimmed.to_string(),
                platform: ChannelPlatform::YouTube,
            });
        }

        if let Some(rest) = trimmed
            .strip_prefix("twitch:")
            .or_else(|| trimmed.strip_prefix("TWITCH:"))
        {
            let login = rest.trim().trim_matches('/').to_ascii_lowercase();
            if login.is_empty() {
                return None;
            }
            let id = sanitize_id(&login);
            return Some(Self {
                raw: login.clone(),
                id,
                display_name: login.clone(),
                target: login,
                platform: ChannelPlatform::Twitch,
            });
        }

        if lower.starts_with("https://www.twitch.tv/")
            || lower.starts_with("https://twitch.tv/")
            || lower.starts_with("http://www.twitch.tv/")
            || lower.starts_with("http://twitch.tv/")
        {
            let login = trimmed
                .split("twitch.tv/")
                .nth(1)
                .unwrap_or("")
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if login.is_empty() {
                return None;
            }
            let id = sanitize_id(&login);
            return Some(Self {
                raw: login.clone(),
                id,
                display_name: login.clone(),
                target: login,
                platform: ChannelPlatform::Twitch,
            });
        }

        if lower.starts_with("http://") || lower.starts_with("https://") {
            let id = sanitize_id(trimmed);
            let display = trimmed
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(trimmed)
                .to_string();
            return Some(Self {
                raw: trimmed.to_string(),
                id,
                display_name: display,
                target: trimmed.to_string(),
                platform: ChannelPlatform::Direct,
            });
        }

        let login = trimmed.trim_start_matches('@').to_ascii_lowercase();
        let id = sanitize_id(&login);
        Some(Self {
            raw: login.clone(),
            id,
            display_name: login.clone(),
            target: login,
            platform: ChannelPlatform::Twitch,
        })
    }
}

pub fn sanitize_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(48));
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "stream".to_string()
    } else {
        trimmed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamState {
    Idle,
    Resolving,
    Live { via: String },
    Offline,
    GeoRestricted,
    Reconnecting {
        attempt: u32,
        retry_in_secs: u64,
        reason: String,
    },
    Error(String),
}

impl StreamState {
    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Resolving | Self::Live { .. } | Self::Reconnecting { .. }
        )
    }

    pub fn label(&self, lang: &str) -> String {
        let ja = lang.eq_ignore_ascii_case("ja");
        match self {
            Self::Idle => if ja { "待機中" } else { "待機中" }.to_string(),
            Self::Resolving => if ja { "ストリーム取得中…" } else { "取流中…" }.to_string(),
            Self::Live { via } => {
                if ja {
                    format!("再生中 ({via})")
                } else {
                    format!("播放中 ({via})")
                }
            }
            Self::Offline => if ja { "オフライン" } else { "未開台" }.to_string(),
            Self::GeoRestricted => {
                if ja {
                    "地域制限 (403)"
                } else {
                    "地區限制 (403)"
                }
                .to_string()
            }
            Self::Reconnecting {
                attempt,
                retry_in_secs,
                ..
            } => {
                if ja {
                    format!("再接続中 #{attempt} ({retry_in_secs}s)")
                } else {
                    format!("重連中 #{attempt} ({retry_in_secs}s)")
                }
            }
            Self::Error(msg) => {
                if ja {
                    format!("エラー: {msg}")
                } else {
                    format!("錯誤: {msg}")
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Slot {
    pub id: String,
    pub channel: Channel,
    pub state: StreamState,
    pub muted: bool,
    pub volume: u8,
    pub focused: bool,
    pub pid: Option<u32>,
    pub pipe_name: String,
    pub stream_url: Option<String>,
    pub last_error: Option<String>,
}

impl Slot {
    pub fn new(channel: Channel, default_volume: u8) -> Self {
        let id = channel.id.clone();
        let pipe_name = format!(r"\\.\pipe\tm_{id}");
        Self {
            id,
            channel,
            state: StreamState::Idle,
            muted: true,
            volume: default_volume.min(100),
            focused: false,
            pid: None,
            pipe_name,
            stream_url: None,
            last_error: None,
        }
    }
}
