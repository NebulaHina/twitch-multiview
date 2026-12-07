use crate::model::LayoutMode;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_GQL_HASH: &str =
    "0828119ded1c13477966434e15800ff57ddacf13ba1911c129dc2200705b0712";
pub const DEFAULT_MPV_PATH: &str = r"C:/mpv-lazy/mpv.exe";
pub const DEFAULT_YTDLP_PATH: &str =
    r"C:/Users/NebulaHina/AppData/Local/Programs/Python/Python315/Scripts/yt-dlp.exe";
pub const LEGACY_PROJECT_DIR: &str =
    r"C:\Users\NebulaHina\Documents\deepseek-harness\default-workspace\twitch-multiview";
pub const DEFAULT_OAUTH_SCOPES: &str =
    "user:read:email chat:read chat:edit channel:read:redemptions";

/// 主程式完整設定（對應 %APPDATA%\twitch-multiview-rs\config.json）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub lang: String,
    pub channels: Vec<String>,
    pub layout: LayoutConfig,
    pub playback: PlaybackConfig,
    pub audio: AudioConfig,
    pub chat: ChatConfig,
    pub notify: NotifyConfig,
    pub oauth: OAuthConfig,
    pub window: WindowConfig,
    pub bonus: BonusConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lang: "zh-TW".to_string(),
            channels: Vec::new(),
            layout: LayoutConfig::default(),
            playback: PlaybackConfig::default(),
            audio: AudioConfig::default(),
            chat: ChatConfig::default(),
            notify: NotifyConfig::default(),
            oauth: OAuthConfig::default(),
            window: WindowConfig::default(),
            bonus: BonusConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LayoutConfig {
    pub mode: LayoutMode,
    pub cols: u32,
    pub gap: i32,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            mode: LayoutMode::Grid,
            cols: 2,
            gap: 4,
        }
    }
}

/// 二合一播放引擎選擇：預設使用原版瀏覽器無 embed（保留點數／掉寶／聊天），亦可切換為 mpv 極速硬解
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackEngine {
    Browser,
    Mpv,
}

impl Default for PlaybackEngine {
    fn default() -> Self {
        Self::Browser
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackConfig {
    pub engine: PlaybackEngine,
    pub legacy_dir: String,
    pub mpv_path: String,
    pub yt_dlp_path: String,
    pub quality: String,
    pub hwdec: String,
    pub cache_mb: u32,
    pub gql_hash: String,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            engine: PlaybackEngine::Browser,
            legacy_dir: LEGACY_PROJECT_DIR.to_string(),
            mpv_path: DEFAULT_MPV_PATH.to_string(),
            yt_dlp_path: DEFAULT_YTDLP_PATH.to_string(),
            quality: "source".to_string(),
            hwdec: "auto-safe".to_string(),
            cache_mb: 64,
            gql_hash: DEFAULT_GQL_HASH.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    pub follow_focus: bool,
    pub volume: u8,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            follow_focus: true,
            volume: 100,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatConfig {
    pub enabled: bool,
    pub buffer: usize,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            buffer: 300,
        }
    }
}

/// 開台偵測與通知設定（M3）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct NotifyConfig {
    pub enabled: bool,
    pub toast: bool,
    pub poll_interval_secs: u64,
    pub discord_webhook: String,
    pub twitch_client_id: String,
    pub twitch_client_secret: String,
}

impl Default for NotifyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            toast: true,
            poll_interval_secs: 60,
            discord_webhook: String::new(),
            twitch_client_id: String::new(),
            twitch_client_secret: String::new(),
        }
    }
}

/// Twitch OAuth Device Code 與點數查詢設定（M4）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OAuthConfig {
    pub client_id: String,
    pub scopes: String,
    pub points_pq_hash: String,
}

impl Default for OAuthConfig {
    fn default() -> Self {
        Self {
            client_id: String::new(),
            scopes: DEFAULT_OAUTH_SCOPES.to_string(),
            points_pq_hash: String::new(),
        }
    }
}

/// 視窗與托盤行為設定（M5）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub close_to_tray: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            close_to_tray: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BonusConfig {
    pub auto_claim: bool,
}

impl Default for BonusConfig {
    fn default() -> Self {
        Self { auto_claim: false }
    }
}

/// 執行期狀態檔（%APPDATA%\twitch-multiview-rs\state.json）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppStateFile {
    pub window_pos: Option<[f32; 2]>,
    pub window_size: Option<[f32; 2]>,
    pub volumes: HashMap<String, u8>,
    pub current_page: usize,
    pub mpv_pids: Vec<u32>,
    /// 紀錄各頻道上次開台狀態，避免重開程式重複發開台通知
    pub last_live: HashMap<String, bool>,
}

#[derive(Debug, Clone)]
pub struct ConfigLoadOutcome {
    pub config: Config,
    pub config_path: PathBuf,
    pub migrated_from: Option<PathBuf>,
    pub warnings: Vec<String>,
}

/// 取得漫遊設定目錄（%APPDATA%\twitch-multiview-rs）
pub fn app_data_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata).join("twitch-multiview-rs");
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            return parent.join("data");
        }
    }
    PathBuf::from("twitch-multiview-rs-data")
}

/// 取得本機機密目錄（%LOCALAPPDATA%\twitch-multiview-rs，供 DPAPI token.bin 使用）
pub fn local_data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("twitch-multiview-rs");
        }
    }
    app_data_dir()
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn state_path() -> PathBuf {
    app_data_dir().join("state.json")
}

pub fn logs_dir() -> PathBuf {
    app_data_dir().join("logs")
}

/// 正規化語系代碼（舊版 "zh" 轉為 "zh-TW"）
pub fn normalize_lang(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ja" | "ja-jp" => "ja".to_string(),
        "en" | "en-us" | "en-gb" => "en".to_string(),
        _ => "zh-TW".to_string(),
    }
}

fn find_legacy_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("..").join("twitch-multiview"));
            candidates.push(parent.join("..").join("..").join("..").join("twitch-multiview"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("..").join("twitch-multiview"));
    }
    candidates.push(PathBuf::from(LEGACY_PROJECT_DIR));

    candidates
        .into_iter()
        .find(|p| p.join("channels.json").exists() || p.join("notify.json").exists())
}

pub fn load_or_migrate_config() -> Result<ConfigLoadOutcome> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("無法建立設定目錄: {}", dir.display()))?;

    let path = dir.join("config.json");
    let mut warnings = Vec::new();

    if path.exists() {
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("讀取設定檔失敗: {}", path.display()))?;
        let mut cfg: Config = serde_json::from_str(&raw)
            .with_context(|| format!("解析 config.json 失敗: {}", path.display()))?;
        if cfg.playback.gql_hash.trim().is_empty() {
            cfg.playback.gql_hash = DEFAULT_GQL_HASH.to_string();
        }
        if cfg.oauth.scopes.trim().is_empty() {
            cfg.oauth.scopes = DEFAULT_OAUTH_SCOPES.to_string();
        }
        if cfg.oauth.client_id.trim().is_empty() && !cfg.notify.twitch_client_id.trim().is_empty() {
            cfg.oauth.client_id = cfg.notify.twitch_client_id.clone();
        }
        cfg.lang = normalize_lang(&cfg.lang);
        cfg.notify.poll_interval_secs = cfg.notify.poll_interval_secs.clamp(30, 300);
        return Ok(ConfigLoadOutcome {
            config: cfg,
            config_path: path,
            migrated_from: None,
            warnings,
        });
    }

    let mut cfg = Config::default();
    let migrated_from = find_legacy_dir();

    if let Some(ref legacy) = migrated_from {
        let backup_dir = dir.join("legacy-backup");
        if let Err(e) = fs::create_dir_all(&backup_dir) {
            warnings.push(format!("建立舊設定備份目錄失敗: {e}"));
        }

        // 遷移 channels.json
        let ch_file = legacy.join("channels.json");
        if ch_file.exists() {
            let _ = fs::copy(&ch_file, backup_dir.join("channels.json"));
            match fs::read_to_string(&ch_file)
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).map_err(Into::into))
            {
                Ok(list) => cfg.channels = list,
                Err(e) => warnings.push(format!("遷移 channels.json 失敗: {e}")),
            }
        }

        // 遷移 lang.json
        let lang_file = legacy.join("lang.json");
        if lang_file.exists() {
            let _ = fs::copy(&lang_file, backup_dir.join("lang.json"));
            match fs::read_to_string(&lang_file) {
                Ok(raw) => {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                        if let Some(s) = val.as_str() {
                            cfg.lang = normalize_lang(s);
                        } else if let Some(s) = val.get("lang").and_then(|v| v.as_str()) {
                            cfg.lang = normalize_lang(s);
                        }
                    }
                }
                Err(e) => warnings.push(format!("遷移 lang.json 失敗: {e}")),
            }
        }

        // 遷移 notify.json
        let notify_file = legacy.join("notify.json");
        if notify_file.exists() {
            let _ = fs::copy(&notify_file, backup_dir.join("notify.json"));
            match fs::read_to_string(&notify_file) {
                Ok(raw) => {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                        if let Some(toast) = val.get("toast").and_then(|v| v.as_bool()) {
                            cfg.notify.toast = toast;
                        }
                        if let Some(dc) = val.get("discord") {
                            if let Some(url) = dc.as_str() {
                                cfg.notify.discord_webhook = url.to_string();
                            } else if let Some(url) = dc.get("webhook").and_then(|v| v.as_str()) {
                                cfg.notify.discord_webhook = url.to_string();
                            }
                        }
                    }
                }
                Err(e) => warnings.push(format!("遷移 notify.json 失敗: {e}")),
            }
        }

        // 遷移舊版 state.json 的版面偏好
        let st_file = legacy.join("state.json");
        if st_file.exists() {
            let _ = fs::copy(&st_file, backup_dir.join("state.json"));
            if let Ok(raw) = fs::read_to_string(&st_file) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(cols) = val.get("cols").and_then(|v| v.as_u64()) {
                        cfg.layout.cols = (cols as u32).clamp(1, 4);
                    }
                    if let Some(mode) = val.get("mode").and_then(|v| v.as_str()) {
                        cfg.layout.mode = if mode.eq_ignore_ascii_case("onewin") {
                            LayoutMode::OneWin
                        } else {
                            LayoutMode::Grid
                        };
                    }
                }
            }
        }
    }

    if let Err(e) = save_config(&cfg) {
        warnings.push(format!("初次寫入 config.json 失敗: {e}"));
    }

    Ok(ConfigLoadOutcome {
        config: cfg,
        config_path: path,
        migrated_from,
        warnings,
    })
}

pub fn save_config(cfg: &Config) -> Result<()> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("建立設定目錄失敗: {}", dir.display()))?;
    let path = dir.join("config.json");
    write_json_atomic(&path, cfg)
}

pub fn load_state() -> Result<AppStateFile> {
    let path = state_path();
    if !path.exists() {
        return Ok(AppStateFile::default());
    }
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("讀取 state.json 失敗: {}", path.display()))?;
    let state: AppStateFile = serde_json::from_str(&raw)
        .with_context(|| format!("解析 state.json 失敗: {}", path.display()))?;
    Ok(state)
}

pub fn save_state(state: &AppStateFile) -> Result<()> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("建立設定目錄失敗: {}", dir.display()))?;
    let path = dir.join("state.json");
    write_json_atomic(&path, state)
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let json = serde_json::to_string_pretty(value).context("序列化 JSON 失敗")?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &json)
        .with_context(|| format!("寫入暫存檔失敗: {}", tmp.display()))?;
    if fs::rename(&tmp, path).is_err() {
        fs::write(path, &json)
            .with_context(|| format!("寫入目標檔失敗: {}", path.display()))?;
        let _ = fs::remove_file(&tmp);
    }
    Ok(())
}
