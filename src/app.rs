use crate::browser::BrowserBridge;
use crate::chat::{ChatManager, ChatSegment};
use crate::config::{self, AppStateFile, Config, ConfigLoadOutcome, PlaybackEngine};
use crate::i18n::{I18n, SUPPORTED_LOCALES};
use crate::model::{Channel, ChannelPlatform, LayoutMode, Slot, StreamState};
use crate::notify::{self, NotificationPayload};
use crate::playback::geometry::{self, Grid, RectPx};
use crate::playback::ipc::MpvIpc;
use crate::playback::{detect_mpv_path, PlaybackController};
use crate::source::{self, find_ytdlp_binary, SourceError, StreamUrl};
use crate::twitch::drops::{self, DropsInventoryReport};
use crate::twitch::live::{self, LivePollerCmd, LivePollerEvent, LiveStreamInfo};
use crate::twitch::oauth::{self, DeviceCodeStart, DevicePollStatus, StoredToken};
use crate::twitch::points::{self, ChannelPointsInfo, ClaimOutcome};
use crate::ui_widgets::{
    self, app_icon_badge, avatar_circle, card_header, green_done_pill, live_status_pill,
    make_circle_avatar, mode_option_card, paint_ambient_backdrop, panel_card_frame, purple_button,
    purple_checkbox, purple_toggle_switch, segmented_pill, subtle_button, COL_AMBER, COL_BG,
    COL_CARD, COL_CARD_ITEM, COL_GREEN, COL_LINE, COL_LINE2, COL_PURPLE, COL_PURPLE_SOFT, COL_RED,
    COL_TX, COL_TX2, COL_TX3, COL_YT,
};
use anyhow::{anyhow, Error, Result};
use eframe::egui;
use reqwest::Client;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::{mpsc, oneshot};
use tracing::{error, info, warn};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{
    Icon as TrayIconImg, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
};

const MAX_EVENT_LOG: usize = 80;

/// 2×2 開啟方式模式（結合原版瀏覽器無 embed／多視窗直連 ＋ mpv 極速硬解）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchMode {
    BrowserOneWin,
    MpvGrid,
    MpvSingle,
    BrowserDirect,
}

/// 背景非同步任務回傳主 UI 的事件
enum AsyncEvent {
    Resolved {
        slot_id: String,
        result: Result<StreamUrl>,
    },
    IpcResult {
        slot_id: String,
        action: String,
        result: Result<()>,
    },
    NotifyDispatched {
        context: String,
        result: Result<Vec<String>>,
    },
    OAuthDeviceStarted(Result<DeviceCodeStart>),
    OAuthPollDone(Result<StoredToken>),
    OAuthRefreshed(Result<StoredToken>),
    PointsBatchUpdated(Vec<(String, Result<ChannelPointsInfo>)>),
    PointsClaimedAll(Vec<ClaimOutcome>),
    DropsQueried(Result<DropsInventoryReport>),
    DropClaimed {
        drop_id: String,
        result: Result<String>,
    },
    BrowserAction(Result<String>),
    GoogleStatusChecked(Result<(bool, String)>),
    AvatarLoaded {
        login: String,
        rgba: Vec<u8>,
        width: usize,
        height: usize,
    },
    AvatarFailed {
        login: String,
    },
}

struct PendingRetry {
    attempt: u32,
    due_at: Instant,
    reason: String,
}

/// Windows 系統托盤資源持有者
struct TrayState {
    _tray: TrayIcon,
    notify_item: CheckMenuItem,
}

pub struct App {
    cfg: Config,
    state_file: AppStateFile,
    i18n: I18n,
    slots: Vec<Slot>,
    selected_channels: HashSet<String>,
    playback: PlaybackController,
    browser: BrowserBridge,
    chat: ChatManager,
    rt: TokioHandle,
    http: Client,
    evt_tx: mpsc::UnboundedSender<AsyncEvent>,
    evt_rx: mpsc::UnboundedReceiver<AsyncEvent>,

    // 視覺與開啟模式狀態（一比一原版 panel.html）
    app_icon_tex: egui::TextureHandle,
    launch_mode: LaunchMode,
    scope_selected_only: bool,
    open_muted: bool,
    last_opened_channels: Vec<String>,
    avatar_textures: HashMap<String, egui::TextureHandle>,
    avatar_pending: HashSet<String>,
    avatar_failed: HashSet<String>,
    show_oauth_config: bool,
    google_status: Option<(bool, String)>,
    show_chat_panel: bool,
    active_chat_channel: Option<String>,
    chat_input: String,

    // 開台輪詢狀態（M3）
    live_cmd_tx: mpsc::UnboundedSender<LivePollerCmd>,
    live_evt_rx: mpsc::UnboundedReceiver<LivePollerEvent>,
    live_statuses: HashMap<String, LiveStreamInfo>,
    last_live_check_unix: Option<u64>,
    live_poll_error: Option<(String, u64)>,

    // OAuth / 頻道點數 / 掉寶（M4）
    oauth_token: Option<StoredToken>,
    oauth_device_pending: Option<DeviceCodeStart>,
    oauth_cancel_tx: Option<oneshot::Sender<()>>,
    oauth_refresh_in_flight: bool,
    points_map: HashMap<String, ChannelPointsInfo>,
    points_last_refresh: Instant,
    points_busy: bool,
    claim_reports: Vec<ClaimOutcome>,
    drops_report: Option<DropsInventoryReport>,
    drops_busy: bool,

    // 系統托盤與視窗記憶（M5）
    tray: Option<TrayState>,
    window_visible: bool,
    force_exit: bool,
    last_saved_bounds_at: Instant,

    // 工具狀態、底部狀態列與日誌
    mpv_detected: Result<PathBuf, String>,
    ytdlp_detected: Option<PathBuf>,
    status_line: String,
    status_is_error: bool,
    status_flash_at: Instant,
    event_log: VecDeque<String>,

    // 輸入與看門狗
    new_channel_input: String,
    pending_retries: HashMap<String, PendingRetry>,
    last_vol_ipc_at: HashMap<String, Instant>,
    last_minimized: bool,
    last_watchdog_tick: Instant,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        rt: TokioHandle,
        http: Client,
        outcome: Result<ConfigLoadOutcome>,
        state_res: Result<AppStateFile>,
    ) -> Self {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        install_cjk_fonts(&cc.egui_ctx);
        ui_widgets::apply_panel_theme(&cc.egui_ctx);

        let (evt_tx, evt_rx) = mpsc::unbounded_channel();
        let mut event_log = VecDeque::with_capacity(MAX_EVENT_LOG);
        let mut status_line = "—".to_string();
        let mut status_is_error = false;

        let cfg = match outcome {
            Ok(o) => {
                if let Some(src) = &o.migrated_from {
                    let msg = format!(
                        "已自動遷移舊設定（{} → {}）",
                        src.display(),
                        o.config_path.display()
                    );
                    info!("{msg}");
                    push_log(&mut event_log, &msg);
                    status_line = msg;
                }
                for w in o.warnings {
                    warn!("{w}");
                    push_log(&mut event_log, &format!("[WARN] {w}"));
                }
                o.config
            }
            Err(e) => {
                let msg = format!("載入設定失敗（已使用預設值）：{e:#}");
                error!("{msg}");
                push_log(&mut event_log, &format!("[ERR] {msg}"));
                status_line = msg;
                status_is_error = true;
                Config::default()
            }
        };

        let i18n = I18n::load(&cfg.lang);

        let state_file = match state_res {
            Ok(s) => s,
            Err(e) => {
                let msg = format!("讀取 state.json 失敗：{e:#}");
                warn!("{msg}");
                push_log(&mut event_log, &format!("[WARN] {msg}"));
                AppStateFile::default()
            }
        };

        let mpv_detected = match detect_mpv_path(&cfg.playback.mpv_path) {
            Ok(p) => {
                push_log(&mut event_log, &format!("已偵測 mpv: {}", p.display()));
                Ok(p)
            }
            Err(e) => {
                let msg = format!("{e:#}");
                warn!("{msg}");
                push_log(&mut event_log, &format!("[WARN] {msg}"));
                Err(msg)
            }
        };

        let ytdlp_detected = find_ytdlp_binary(&cfg.playback.yt_dlp_path);

        let mut slots = Vec::new();
        let mut selected_channels = HashSet::new();
        for raw in &cfg.channels {
            if let Some(ch) = Channel::parse(raw) {
                let vol = state_file
                    .volumes
                    .get(&ch.id)
                    .copied()
                    .unwrap_or(cfg.audio.volume);
                selected_channels.insert(ch.id.clone());
                slots.push(Slot::new(ch, vol));
            }
        }

        let browser = BrowserBridge::new(&cfg.playback.legacy_dir);
        let mut chat = ChatManager::new(rt.clone(), http.clone());

        let oauth_token = match oauth::load_token() {
            Ok(Some(tok)) => {
                push_log(
                    &mut event_log,
                    &format!("已還原 Twitch 登入狀態：{}", tok.display_name),
                );
                chat.set_auth(
                    Some((tok.login.clone(), tok.access_token.clone())),
                    &cc.egui_ctx,
                );
                Some(tok)
            }
            Ok(None) => None,
            Err(e) => {
                let msg = format!("讀取 DPAPI 憑證失敗：{e:#}");
                warn!("{msg}");
                push_log(&mut event_log, &format!("[WARN] {msg}"));
                None
            }
        };

        let twitch_logins: Vec<String> = slots
            .iter()
            .filter(|s| s.channel.platform == ChannelPlatform::Twitch)
            .map(|s| s.channel.target.clone())
            .collect();
        let (live_cmd_tx, live_evt_rx) = live::spawn_live_poller(
            &rt,
            http.clone(),
            twitch_logins,
            state_file.last_live.clone(),
            cfg.notify.poll_interval_secs,
            cc.egui_ctx.clone(),
        );

        let tray = create_system_tray(&i18n, cfg.notify.enabled);

        let launch_mode = match cfg.playback.engine {
            PlaybackEngine::Browser => LaunchMode::BrowserOneWin,
            PlaybackEngine::Mpv => {
                if cfg.layout.mode == LayoutMode::OneWin {
                    LaunchMode::MpvSingle
                } else {
                    LaunchMode::MpvGrid
                }
            }
        };

        let app_icon_tex = cc.egui_ctx.load_texture(
            "app_header_icon",
            egui::ColorImage::from_rgba_unmultiplied(
                [64, 64],
                include_bytes!("../assets/icon_64.rgba"),
            ),
            egui::TextureOptions::LINEAR,
        );

        let mut app = Self {
            cfg,
            state_file,
            i18n,
            slots,
            selected_channels,
            playback: PlaybackController::new(),
            browser,
            chat,
            rt,
            http,
            evt_tx,
            evt_rx,
            app_icon_tex,
            launch_mode,
            scope_selected_only: true,
            open_muted: true,
            last_opened_channels: Vec::new(),
            avatar_textures: HashMap::new(),
            avatar_pending: HashSet::new(),
            avatar_failed: HashSet::new(),
            show_oauth_config: false,
            google_status: None,
            show_chat_panel: false,
            active_chat_channel: None,
            chat_input: String::new(),
            live_cmd_tx,
            live_evt_rx,
            live_statuses: HashMap::new(),
            last_live_check_unix: None,
            live_poll_error: None,
            oauth_token,
            oauth_device_pending: None,
            oauth_cancel_tx: None,
            oauth_refresh_in_flight: false,
            points_map: HashMap::new(),
            points_last_refresh: Instant::now() - Duration::from_secs(55),
            points_busy: false,
            claim_reports: Vec::new(),
            drops_report: None,
            drops_busy: false,
            tray,
            window_visible: true,
            force_exit: false,
            last_saved_bounds_at: Instant::now(),
            mpv_detected,
            ytdlp_detected,
            status_line,
            status_is_error,
            status_flash_at: Instant::now() - Duration::from_secs(10),
            event_log,
            new_channel_input: String::new(),
            pending_retries: HashMap::new(),
            last_vol_ipc_at: HashMap::new(),
            last_minimized: false,
            last_watchdog_tick: Instant::now(),
        };

        app.maybe_refresh_oauth(&cc.egui_ctx);
        app
    }

    fn t(&self, key: &str) -> String {
        self.i18n.t(key)
    }

    fn record_error(&mut self, err: &Error) {
        let msg = format!("{err:#}");
        error!("{msg}");
        push_log(&mut self.event_log, &format!("[ERR] {msg}"));
        self.status_line = msg;
        self.status_is_error = true;
        self.status_flash_at = Instant::now();
    }

    fn record_info(&mut self, msg: impl Into<String>) {
        let s = msg.into();
        info!("{s}");
        push_log(&mut self.event_log, &s);
        self.status_line = s;
        self.status_is_error = false;
        self.status_flash_at = Instant::now();
    }

    fn twitch_channel_logins(&self) -> Vec<String> {
        self.slots
            .iter()
            .filter(|s| s.channel.platform == ChannelPlatform::Twitch)
            .map(|s| s.channel.target.clone())
            .collect()
    }

    fn sync_live_poller_channels(&self) {
        let _ = self
            .live_cmd_tx
            .send(LivePollerCmd::UpdateChannels(self.twitch_channel_logins()));
    }

    fn refresh_tool_detection(&mut self) {
        self.mpv_detected = match detect_mpv_path(&self.cfg.playback.mpv_path) {
            Ok(p) => {
                self.record_info(format!("已找到 mpv: {}", p.display()));
                Ok(p)
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.record_error(&e);
                Err(msg)
            }
        };
        self.ytdlp_detected = find_ytdlp_binary(&self.cfg.playback.yt_dlp_path);
    }

    fn persist_config(&mut self) {
        self.cfg.channels = self.slots.iter().map(|s| s.channel.raw.clone()).collect();
        self.cfg.lang = self.i18n.lang().to_string();
        self.cfg.playback.engine = match self.launch_mode {
            LaunchMode::BrowserOneWin | LaunchMode::BrowserDirect => PlaybackEngine::Browser,
            LaunchMode::MpvGrid | LaunchMode::MpvSingle => PlaybackEngine::Mpv,
        };
        self.cfg.layout.mode = if self.launch_mode == LaunchMode::MpvSingle {
            LayoutMode::OneWin
        } else {
            LayoutMode::Grid
        };
        if let Err(e) = config::save_config(&self.cfg) {
            self.record_error(&e);
        }
    }

    fn persist_state(&mut self) {
        self.state_file.mpv_pids = self.playback.active_pids();
        for s in &self.slots {
            self.state_file.volumes.insert(s.id.clone(), s.volume);
        }
        if let Err(e) = config::save_state(&self.state_file) {
            warn!("儲存 state.json 失敗: {e:#}");
        }
    }

    fn queue_avatar_download(&mut self, login: &str, url: &str, ctx: &egui::Context) {
        if url.trim().is_empty()
            || self.avatar_textures.contains_key(login)
            || self.avatar_pending.contains(login)
            || self.avatar_failed.contains(login)
        {
            return;
        }
        self.avatar_pending.insert(login.to_string());
        let l = login.to_string();
        let u = url.to_string();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            let resp = match client.get(&u).send().await {
                Ok(r) if r.status().is_success() => r,
                _ => {
                    let _ = tx.send(AsyncEvent::AvatarFailed { login: l });
                    return;
                }
            };
            let Ok(bytes) = resp.bytes().await else {
                let _ = tx.send(AsyncEvent::AvatarFailed { login: l });
                return;
            };
            let decoded = tokio::task::spawn_blocking(move || {
                let img = image::load_from_memory(&bytes).ok()?;
                let circle = make_circle_avatar(img.to_rgba8());
                let (w, h) = circle.dimensions();
                Some((circle.into_raw(), w as usize, h as usize))
            })
            .await
            .ok()
            .flatten();

            if let Some((rgba, width, height)) = decoded {
                let _ = tx.send(AsyncEvent::AvatarLoaded {
                    login: l,
                    rgba,
                    width,
                    height,
                });
                repaint_ctx.request_repaint();
            } else {
                let _ = tx.send(AsyncEvent::AvatarFailed { login: l });
            }
        });
    }

    fn add_channel(&mut self, input: &str) {
        let Some(ch) = Channel::parse(input) else {
            self.record_error(&anyhow!("頻道格式無效，請輸入 Twitch 名稱或 yt:@handle"));
            return;
        };
        if self.slots.iter().any(|s| s.id == ch.id) {
            self.record_info(format!("頻道 {} 已在清單中", ch.display_name));
            return;
        }
        let vol = self.cfg.audio.volume;
        let label = ch.display_name.clone();
        self.selected_channels.insert(ch.id.clone());
        self.slots.push(Slot::new(ch, vol));
        self.persist_config();
        self.sync_live_poller_channels();
        let _ = self.live_cmd_tx.send(LivePollerCmd::PollNow);
        self.record_info(format!("已新增頻道：{label}"));
    }

    fn remove_channel(&mut self, slot_id: &str) {
        if let Some(slot) = self.slots.iter().find(|s| s.id == slot_id) {
            if slot.channel.platform == ChannelPlatform::Twitch {
                self.close_chat_for(&slot.channel.target.clone());
            }
        }
        self.stop_slot_user(slot_id);
        self.selected_channels.remove(slot_id);
        self.slots.retain(|s| s.id != slot_id);
        self.persist_config();
        self.sync_live_poller_channels();
    }

    fn move_channel(&mut self, idx: usize, delta: i32) {
        let len = self.slots.len();
        if len < 2 {
            return;
        }
        let target = (idx as i32 + delta).clamp(0, (len - 1) as i32) as usize;
        if target != idx {
            self.slots.swap(idx, target);
            self.persist_config();
        }
    }

    fn compute_rect_for_slot(&self, slot_id: &str) -> RectPx {
        let work = geometry::primary_work_area();
        let mut active_ids = self.playback.active_ids();
        if !active_ids.iter().any(|id| id == slot_id) {
            active_ids.push(slot_id.to_string());
        }
        active_ids.sort();
        if active_ids.len() <= 1 || self.launch_mode == LaunchMode::MpvSingle {
            return Grid::default_single_rect(work);
        }
        let cols_override = if self.cfg.layout.cols > 0 {
            Some(self.cfg.layout.cols)
        } else {
            None
        };
        let rects = Grid::compute(work, active_ids.len(), cols_override, self.cfg.layout.gap);
        let idx = active_ids.iter().position(|id| id == slot_id).unwrap_or(0);
        rects
            .get(idx)
            .copied()
            .unwrap_or_else(|| Grid::default_single_rect(work))
    }

    fn relayout_active_slots(&mut self) {
        let mut active_ids = self.playback.active_ids();
        if active_ids.is_empty() {
            return;
        }
        active_ids.sort();
        let work = geometry::primary_work_area();
        let rects = if active_ids.len() == 1 || self.launch_mode == LaunchMode::MpvSingle {
            vec![Grid::default_single_rect(work); active_ids.len()]
        } else {
            let cols = if self.cfg.layout.cols > 0 {
                Some(self.cfg.layout.cols)
            } else {
                None
            };
            Grid::compute(work, active_ids.len(), cols, self.cfg.layout.gap)
        };
        for (id, rect) in active_ids.into_iter().zip(rects.into_iter()) {
            if let Err(e) = self.playback.reposition_slot(&id, rect) {
                self.record_error(&e);
            }
        }
    }

    fn open_chat_for(&mut self, login: &str, ctx: &egui::Context) {
        let key = login.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        self.chat.connect_channel(&key, ctx);
        self.active_chat_channel = Some(key);
        self.show_chat_panel = true;
    }

    fn close_chat_for(&mut self, login: &str) {
        let key = login.trim().to_ascii_lowercase();
        self.chat.disconnect_channel(&key);
        if self.active_chat_channel.as_deref() == Some(key.as_str()) {
            self.active_chat_channel = self.chat.open_channel_list().into_iter().next();
        }
    }

    // ---------- 播放啟動（二合一：原版瀏覽器 ＋ 外部 mpv） ----------

    fn launch_channels_with_mode(&mut self, slot_ids: Vec<String>, ctx: &egui::Context) {
        if slot_ids.is_empty() {
            self.record_error(&anyhow!("沒有勾選任何頻道"));
            return;
        }
        let raw_list: Vec<String> = self
            .slots
            .iter()
            .filter(|s| slot_ids.iter().any(|id| id == &s.id))
            .map(|s| s.channel.raw.clone())
            .collect();
        if raw_list.is_empty() {
            return;
        }
        self.last_opened_channels = slot_ids.clone();

        match self.launch_mode {
            LaunchMode::BrowserOneWin => {
                self.open_channels_in_browser_onewin(raw_list, ctx);
            }
            LaunchMode::BrowserDirect => {
                self.open_channels_in_browser_direct(raw_list, ctx);
            }
            LaunchMode::MpvGrid | LaunchMode::MpvSingle => {
                for id in slot_ids {
                    self.start_mpv_slot(&id, ctx);
                }
            }
        }
    }

    fn open_channels_in_browser_onewin(&mut self, raw_channels: Vec<String>, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let cols = self.cfg.layout.cols.clamp(1, 4);
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.record_info(format!(
            "正在以「無 embed」開啟 {} 台（{} 欄）…",
            raw_channels.len(),
            cols
        ));

        self.rt.spawn(async move {
            let res = bridge.open_onewin(&client, &raw_channels, cols).await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn open_channels_in_browser_direct(&mut self, raw_channels: Vec<String>, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let cols = self.cfg.layout.cols.clamp(1, 4);
        let muted = self.open_muted;
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.record_info(format!(
            "正在以「多視窗直連」開啟 {} 台…",
            raw_channels.len()
        ));

        self.rt.spawn(async move {
            let res = bridge
                .open_direct_windows(&client, &raw_channels, cols, muted)
                .await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn close_browser_windows(&mut self, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = bridge.close_all(&client).await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn start_mpv_slot(&mut self, slot_id: &str, ctx: &egui::Context) {
        if let Err(e) = detect_mpv_path(&self.cfg.playback.mpv_path) {
            self.mpv_detected = Err(format!("{e:#}"));
            if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                slot.state = StreamState::Error(format!("{e}"));
                slot.last_error = Some(format!("{e:#}"));
            }
            self.record_error(&e);
            return;
        }

        let (channel, is_twitch) = match self.slots.iter_mut().find(|s| s.id == slot_id) {
            Some(slot) => {
                slot.state = StreamState::Resolving;
                slot.last_error = None;
                (
                    slot.channel.clone(),
                    slot.channel.platform == ChannelPlatform::Twitch,
                )
            }
            None => return,
        };

        self.pending_retries.remove(slot_id);
        if is_twitch && self.cfg.chat.enabled && self.show_chat_panel {
            self.chat.connect_channel(&channel.target, ctx);
        }

        let playback_cfg = self.cfg.playback.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let sid = slot_id.to_string();
        let repaint_ctx = ctx.clone();

        push_log(
            &mut self.event_log,
            &format!("開始解析 mpv 串流: {}", channel.display_name),
        );

        self.rt.spawn(async move {
            let result = source::resolve_stream_url(&client, &channel, &playback_cfg).await;
            let _ = tx.send(AsyncEvent::Resolved {
                slot_id: sid,
                result,
            });
            repaint_ctx.request_repaint();
        });
    }

    fn stop_slot_user(&mut self, slot_id: &str) {
        self.pending_retries.remove(slot_id);
        if let Some(pipe) = self.playback.pipe_for(slot_id) {
            let ipc = MpvIpc::new(pipe);
            self.rt.spawn(async move {
                let _ = ipc.quit().await;
            });
        }
        self.playback.stop_slot(slot_id);
        let mut close_login = None;
        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
            slot.state = StreamState::Idle;
            slot.pid = None;
            slot.focused = false;
            slot.stream_url = None;
            if slot.channel.platform == ChannelPlatform::Twitch {
                close_login = Some(slot.channel.target.clone());
            }
        }
        if let Some(login) = close_login {
            self.close_chat_for(&login);
        }
        self.persist_state();
    }

    fn close_all_everything(&mut self, ctx: &egui::Context) {
        self.pending_retries.clear();
        self.playback.stop_all();
        self.chat.disconnect_all();
        self.active_chat_channel = None;
        for slot in &mut self.slots {
            slot.state = StreamState::Idle;
            slot.pid = None;
            slot.focused = false;
            slot.stream_url = None;
        }
        self.persist_state();
        self.close_browser_windows(ctx);
        self.record_info("已關閉全部瀏覽器與 mpv 視窗");
    }

    fn focus_or_toggle_mute(&mut self, slot_id: &str, ctx: &egui::Context) {
        let currently_muted = self
            .slots
            .iter()
            .find(|s| s.id == slot_id)
            .map(|s| s.muted)
            .unwrap_or(true);
        let want_mute = !currently_muted;

        if !want_mute && self.cfg.audio.follow_focus {
            let others: Vec<String> = self
                .slots
                .iter()
                .filter(|s| s.id != slot_id && (!s.muted || s.focused))
                .map(|s| s.id.clone())
                .collect();
            for other_id in others {
                self.apply_slot_mute(&other_id, true, false, ctx);
            }
            self.apply_slot_mute(slot_id, false, true, ctx);
        } else {
            self.apply_slot_mute(slot_id, want_mute, !want_mute, ctx);
        }
    }

    fn apply_slot_mute(&mut self, slot_id: &str, muted: bool, focused: bool, ctx: &egui::Context) {
        let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) else {
            return;
        };
        slot.muted = muted;
        slot.focused = focused;
        let vol = slot.volume;
        self.playback.set_local_audio_state(slot_id, muted, vol);

        if let Some(pipe) = self.playback.pipe_for(slot_id) {
            let tx = self.evt_tx.clone();
            let sid = slot_id.to_string();
            let repaint_ctx = ctx.clone();
            self.rt.spawn(async move {
                let ipc = MpvIpc::new(pipe);
                let result = ipc.set_mute(muted).await;
                let _ = tx.send(AsyncEvent::IpcResult {
                    slot_id: sid,
                    action: if muted { "mute" } else { "unmute" }.to_string(),
                    result,
                });
                repaint_ctx.request_repaint();
            });
        }
    }

    fn apply_slot_volume(&mut self, slot_id: &str, volume: u8, force: bool, ctx: &egui::Context) {
        let vol = volume.min(100);
        let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) else {
            return;
        };
        slot.volume = vol;
        let muted = slot.muted;
        self.playback.set_local_audio_state(slot_id, muted, vol);

        if !force {
            if let Some(prev) = self.last_vol_ipc_at.get(slot_id) {
                if prev.elapsed() < Duration::from_millis(80) {
                    return;
                }
            }
        }
        self.last_vol_ipc_at
            .insert(slot_id.to_string(), Instant::now());

        if let Some(pipe) = self.playback.pipe_for(slot_id) {
            let tx = self.evt_tx.clone();
            let sid = slot_id.to_string();
            let repaint_ctx = ctx.clone();
            self.rt.spawn(async move {
                let ipc = MpvIpc::new(pipe);
                let result = ipc.set_volume(vol).await;
                let _ = tx.send(AsyncEvent::IpcResult {
                    slot_id: sid,
                    action: format!("volume {vol}%"),
                    result,
                });
                repaint_ctx.request_repaint();
            });
        }
    }

    // ---------- 瀏覽器帳號／點數／掉寶快捷動作 ----------

    fn trigger_browser_claim(&mut self, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = bridge.claim_points(&client).await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn trigger_browser_drops(&mut self, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = bridge.open_drops(&client).await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn trigger_browser_login(&mut self, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = bridge.open_login(&client).await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn trigger_youtube_login(&mut self, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = bridge.open_youtube_login(&client).await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn trigger_youtube_manage(&mut self, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = bridge.open_youtube_manage(&client).await;
            let _ = tx.send(AsyncEvent::BrowserAction(res));
            repaint_ctx.request_repaint();
        });
    }

    fn trigger_google_check(&mut self, ctx: &egui::Context) {
        let bridge = self.browser.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let res = bridge.check_google_status(&client).await;
            let _ = tx.send(AsyncEvent::GoogleStatusChecked(res));
            repaint_ctx.request_repaint();
        });
    }

    // ---------- 通知派送（M3） ----------

    fn trigger_test_notification(&mut self, ctx: &egui::Context) {
        let payload = if let Some(live) = self.live_statuses.values().find(|st| st.is_live) {
            NotificationPayload::from_live_info(live)
        } else {
            let sample_login = self
                .slots
                .first()
                .map(|s| s.channel.target.clone())
                .unwrap_or_else(|| "twitch-multiview-rs".to_string());
            NotificationPayload {
                channel_name: sample_login.clone(),
                login: sample_login,
                title: "測試開台通知（Windows Toast + Discord Webhook）".to_string(),
                game: "Just Chatting".to_string(),
                viewers: 0,
            }
        };

        let cfg = self.cfg.notify.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();
        let ch = payload.channel_name.clone();

        self.rt.spawn(async move {
            let result = notify::dispatch_live_notification(&client, &cfg, &payload).await;
            let _ = tx.send(AsyncEvent::NotifyDispatched {
                context: format!("測試通知 ({ch})"),
                result,
            });
            repaint_ctx.request_repaint();
        });
    }

    fn drain_live_poller_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.live_evt_rx.try_recv() {
            match ev {
                LivePollerEvent::BatchChecked {
                    statuses,
                    went_live,
                    last_live,
                    checked_at_unix,
                } => {
                    // 非阻塞下載每個實況主圓形頭像
                    let avatar_jobs: Vec<(String, String)> = statuses
                        .iter()
                        .filter(|(_, info)| !info.avatar_url.is_empty())
                        .map(|(login, info)| (login.clone(), info.avatar_url.clone()))
                        .collect();
                    for (login, url) in avatar_jobs {
                        self.queue_avatar_download(&login, &url, ctx);
                    }

                    self.live_statuses = statuses;
                    self.last_live_check_unix = Some(checked_at_unix);
                    self.live_poll_error = None;

                    if self.state_file.last_live != last_live {
                        self.state_file.last_live = last_live;
                        self.persist_state();
                    }

                    if self.cfg.notify.enabled {
                        for info in went_live {
                            let payload = NotificationPayload::from_live_info(&info);
                            let cfg = self.cfg.notify.clone();
                            let client = self.http.clone();
                            let tx = self.evt_tx.clone();
                            let repaint_ctx = ctx.clone();
                            let ch = info.display_name.clone();
                            push_log(
                                &mut self.event_log,
                                &format!("偵測到開台: {} - {}", info.display_name, info.title),
                            );
                            self.rt.spawn(async move {
                                let result =
                                    notify::dispatch_live_notification(&client, &cfg, &payload)
                                        .await;
                                let _ = tx.send(AsyncEvent::NotifyDispatched {
                                    context: format!("開台通知 ({ch})"),
                                    result,
                                });
                                repaint_ctx.request_repaint();
                            });
                        }
                    }
                }
                LivePollerEvent::PollError {
                    message,
                    next_retry_secs,
                } => {
                    self.live_poll_error = Some((message.clone(), next_retry_secs));
                    self.status_line = format!("開台偵測退避中（{next_retry_secs}s）：{message}");
                    self.status_is_error = true;
                }
            }
        }
    }

    // ---------- OAuth / 頻道點數 / 掉寶（M4） ----------

    fn start_oauth_login(&mut self, ctx: &egui::Context) {
        let cid = self.cfg.oauth.client_id.trim().to_string();
        if cid.is_empty() {
            self.show_oauth_config = true;
            self.record_error(&anyhow!(self.t("account.no_client_id_help")));
            return;
        }
        self.cancel_oauth_login();

        let scopes = self.cfg.oauth.scopes.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            let result = oauth::start_device_flow(&client, &cid, &scopes).await;
            let _ = tx.send(AsyncEvent::OAuthDeviceStarted(result));
            repaint_ctx.request_repaint();
        });
    }

    fn cancel_oauth_login(&mut self) {
        if let Some(tx) = self.oauth_cancel_tx.take() {
            let _ = tx.send(());
        }
        self.oauth_device_pending = None;
    }

    fn spawn_oauth_poll_task(&mut self, start: DeviceCodeStart, ctx: &egui::Context) {
        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        self.oauth_cancel_tx = Some(cancel_tx);

        let cid = self.cfg.oauth.client_id.trim().to_string();
        let device_code = start.device_code.clone();
        let mut interval_secs = start.interval.max(3);
        let deadline = Instant::now() + Duration::from_secs(start.expires_in.min(1800));
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            loop {
                if Instant::now() >= deadline {
                    let _ = tx.send(AsyncEvent::OAuthPollDone(Err(anyhow!(
                        "Device Code 授權已過期，請重新登入"
                    ))));
                    repaint_ctx.request_repaint();
                    return;
                }

                tokio::select! {
                    _ = &mut cancel_rx => {
                        info!("使用者取消 OAuth Device Code 輪詢");
                        return;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(interval_secs)) => {}
                }

                match oauth::poll_device_token(&client, &cid, &device_code).await {
                    Ok(DevicePollStatus::Pending) => continue,
                    Ok(DevicePollStatus::SlowDown) => {
                        interval_secs = (interval_secs + 5).min(30);
                        continue;
                    }
                    Ok(DevicePollStatus::Expired) => {
                        let _ = tx.send(AsyncEvent::OAuthPollDone(Err(anyhow!(
                            "授權碼已逾時失效，請重新產生"
                        ))));
                        repaint_ctx.request_repaint();
                        return;
                    }
                    Ok(DevicePollStatus::Denied(reason)) => {
                        let _ = tx.send(AsyncEvent::OAuthPollDone(Err(anyhow!(
                            "Twitch 拒絕授權：{reason}"
                        ))));
                        repaint_ctx.request_repaint();
                        return;
                    }
                    Ok(DevicePollStatus::Authorized(tok)) => {
                        let _ = tx.send(AsyncEvent::OAuthPollDone(Ok(tok)));
                        repaint_ctx.request_repaint();
                        return;
                    }
                    Err(e) => {
                        let _ = tx.send(AsyncEvent::OAuthPollDone(Err(e)));
                        repaint_ctx.request_repaint();
                        return;
                    }
                }
            }
        });
    }

    fn maybe_refresh_oauth(&mut self, ctx: &egui::Context) {
        if self.oauth_refresh_in_flight {
            return;
        }
        let Some(ref tok) = self.oauth_token else {
            return;
        };
        if !oauth::needs_refresh(tok) {
            return;
        }
        let cid = self.cfg.oauth.client_id.trim().to_string();
        if cid.is_empty() {
            return;
        }
        self.oauth_refresh_in_flight = true;
        let existing = tok.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            let res = oauth::refresh_access_token(&client, &cid, &existing).await;
            let _ = tx.send(AsyncEvent::OAuthRefreshed(res));
            repaint_ctx.request_repaint();
        });
    }

    fn logout_oauth(&mut self, ctx: &egui::Context) {
        self.cancel_oauth_login();
        if let Err(e) = oauth::delete_token() {
            self.record_error(&e);
        }
        self.oauth_token = None;
        self.points_map.clear();
        self.claim_reports.clear();
        self.drops_report = None;
        self.chat.set_auth(None, ctx);
        self.record_info("已登出 Twitch 帳號並清除 DPAPI 憑證");
    }

    fn refresh_points_balances(&mut self, ctx: &egui::Context) {
        if self.points_busy {
            return;
        }
        let Some(ref tok) = self.oauth_token else {
            return;
        };
        let logins = self.twitch_channel_logins();
        if logins.is_empty() {
            return;
        }
        self.points_busy = true;
        self.points_last_refresh = Instant::now();
        let access_token = tok.access_token.clone();
        let pq_hash = self.cfg.oauth.points_pq_hash.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            let mut out = Vec::with_capacity(logins.len());
            let hash_opt = if pq_hash.trim().is_empty() {
                None
            } else {
                Some(pq_hash.as_str())
            };
            for login in logins {
                let res =
                    points::query_channel_points(&client, &access_token, &login, hash_opt).await;
                out.push((login, res));
            }
            let _ = tx.send(AsyncEvent::PointsBatchUpdated(out));
            repaint_ctx.request_repaint();
        });
    }

    fn claim_all_channel_points(&mut self, ctx: &egui::Context) {
        // 二合一領取：同時觸發瀏覽器點數領取＋已登入的 OAuth GQL 領取
        self.trigger_browser_claim(ctx);

        if self.points_busy {
            return;
        }
        let Some(ref tok) = self.oauth_token else {
            return;
        };
        let mut target_logins: Vec<String> = self
            .twitch_channel_logins()
            .into_iter()
            .filter(|l| {
                self.live_statuses
                    .get(l)
                    .map(|st| st.is_live)
                    .unwrap_or(false)
            })
            .collect();
        if target_logins.is_empty() {
            target_logins = self.twitch_channel_logins();
        }
        if target_logins.is_empty() {
            return;
        }

        self.points_busy = true;
        let access_token = tok.access_token.clone();
        let pq_hash = self.cfg.oauth.points_pq_hash.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            let hash_opt = if pq_hash.trim().is_empty() {
                None
            } else {
                Some(pq_hash.as_str())
            };
            let results =
                points::claim_all_channels(&client, &access_token, &target_logins, hash_opt).await;
            let _ = tx.send(AsyncEvent::PointsClaimedAll(results));
            repaint_ctx.request_repaint();
        });
    }

    fn query_drops(&mut self, ctx: &egui::Context) {
        if self.drops_busy {
            return;
        }
        let Some(ref tok) = self.oauth_token else {
            self.trigger_browser_drops(ctx);
            return;
        };
        self.drops_busy = true;
        let access_token = tok.access_token.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            let res = drops::query_drops_inventory(&client, &access_token).await;
            let _ = tx.send(AsyncEvent::DropsQueried(res));
            repaint_ctx.request_repaint();
        });
    }

    fn claim_available_drops(&mut self, ctx: &egui::Context) {
        let Some(ref tok) = self.oauth_token else {
            return;
        };
        let Some(ref report) = self.drops_report else {
            return;
        };
        let ids: Vec<String> = report
            .campaigns
            .iter()
            .flat_map(|c| c.claimable_instance_ids.iter().cloned())
            .collect();
        if ids.is_empty() {
            self.record_info("目前沒有可領取的掉寶獎勵");
            return;
        }
        let access_token = tok.access_token.clone();
        let client = self.http.clone();
        let tx = self.evt_tx.clone();
        let repaint_ctx = ctx.clone();

        self.rt.spawn(async move {
            for drop_id in ids {
                let res = drops::claim_drop_reward(&client, &access_token, &drop_id).await;
                let _ = tx.send(AsyncEvent::DropClaimed { drop_id, result: res });
            }
            repaint_ctx.request_repaint();
        });
    }

    // ---------- 系統托盤與視窗記憶（M5） ----------

    fn poll_tray_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                self.set_window_visible(ctx, !self.window_visible);
            }
        }

        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            match ev.id.0.as_str() {
                "show_hide" => self.set_window_visible(ctx, !self.window_visible),
                "toggle_notify" => {
                    self.cfg.notify.enabled = !self.cfg.notify.enabled;
                    if let Some(ref tray) = self.tray {
                        tray.notify_item.set_checked(self.cfg.notify.enabled);
                    }
                    self.persist_config();
                    self.record_info(if self.cfg.notify.enabled {
                        "已啟用開台通知"
                    } else {
                        "已暫停開台通知"
                    });
                }
                "quit" => {
                    self.force_exit = true;
                    self.window_visible = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                _ => {}
            }
        }
    }

    fn set_window_visible(&mut self, ctx: &egui::Context, visible: bool) {
        self.window_visible = visible;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(visible));
        if visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

    fn handle_close_to_tray_and_bounds(&mut self, ctx: &egui::Context) {
        let close_req = ctx.input(|i| i.viewport().close_requested());
        if close_req && self.cfg.window.close_to_tray && !self.force_exit && self.tray.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.set_window_visible(ctx, false);
            return;
        }

        if self.window_visible && self.last_saved_bounds_at.elapsed() >= Duration::from_secs(2) {
            let (outer, inner, minimized) = ctx.input(|i| {
                let vp = i.viewport();
                (vp.outer_rect, vp.inner_rect, vp.minimized.unwrap_or(false))
            });
            if !minimized {
                let mut changed = false;
                if let Some(r) = outer {
                    let pos = [r.min.x, r.min.y];
                    if self.state_file.window_pos != Some(pos) {
                        self.state_file.window_pos = Some(pos);
                        changed = true;
                    }
                }
                if let Some(r) = inner {
                    let sz = [r.width(), r.height()];
                    if sz[0] >= 400.0 && sz[1] >= 300.0 && self.state_file.window_size != Some(sz) {
                        self.state_file.window_size = Some(sz);
                        changed = true;
                    }
                }
                if changed {
                    self.last_saved_bounds_at = Instant::now();
                    self.persist_state();
                }
            }
        }
    }

    fn drain_async_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.evt_rx.try_recv() {
            match ev {
                AsyncEvent::Resolved { slot_id, result } => {
                    self.handle_resolved_event(slot_id, result, ctx);
                }
                AsyncEvent::IpcResult {
                    slot_id,
                    action,
                    result,
                } => {
                    if let Err(e) = result {
                        let wrapped = e.context(format!("slot {slot_id} IPC ({action}) 失敗"));
                        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                            slot.last_error = Some(format!("{wrapped:#}"));
                        }
                        self.record_error(&wrapped);
                    }
                }
                AsyncEvent::NotifyDispatched { context, result } => match result {
                    Ok(channels) => {
                        let desc = if channels.is_empty() {
                            format!("{context}：所有通知管道皆已停用")
                        } else {
                            format!("{context} 已送出（{}）", channels.join(" + "))
                        };
                        self.record_info(desc);
                    }
                    Err(e) => self.record_error(&e.context(format!("{context} 失敗"))),
                },
                AsyncEvent::OAuthDeviceStarted(res) => match res {
                    Ok(start) => {
                        let msg = format!(
                            "授權碼 {} — 請前往 {} 驗證",
                            start.user_code, start.verification_uri
                        );
                        self.oauth_device_pending = Some(start.clone());
                        self.spawn_oauth_poll_task(start, ctx);
                        self.record_info(msg);
                    }
                    Err(e) => self.record_error(&e),
                },
                AsyncEvent::OAuthPollDone(res) => {
                    self.oauth_device_pending = None;
                    self.oauth_cancel_tx = None;
                    match res {
                        Ok(tok) => {
                            let name = tok.display_name.clone();
                            self.chat.set_auth(
                                Some((tok.login.clone(), tok.access_token.clone())),
                                ctx,
                            );
                            self.oauth_token = Some(tok);
                            self.show_oauth_config = false;
                            self.record_info(format!("Twitch 登入成功：{name}"));
                            self.refresh_points_balances(ctx);
                        }
                        Err(e) => self.record_error(&e),
                    }
                }
                AsyncEvent::OAuthRefreshed(res) => {
                    self.oauth_refresh_in_flight = false;
                    match res {
                        Ok(tok) => {
                            self.chat.set_auth(
                                Some((tok.login.clone(), tok.access_token.clone())),
                                ctx,
                            );
                            self.oauth_token = Some(tok);
                            push_log(&mut self.event_log, "OAuth token 已自動更新");
                        }
                        Err(e) => {
                            self.record_error(&e);
                            let _ = oauth::delete_token();
                            self.oauth_token = None;
                            self.chat.set_auth(None, ctx);
                        }
                    }
                }
                AsyncEvent::PointsBatchUpdated(items) => {
                    self.points_busy = false;
                    for (login, res) in items {
                        match res {
                            Ok(info) => {
                                self.points_map.insert(login, info);
                            }
                            Err(e) => {
                                push_log(&mut self.event_log, &format!("[POINTS] {login}: {e}"));
                            }
                        }
                    }
                }
                AsyncEvent::PointsClaimedAll(results) => {
                    self.points_busy = false;
                    let claimed_cnt = results.iter().filter(|r| r.claimed).count();
                    for r in &results {
                        if let Some(bal) = r.balance {
                            if let Some(entry) = self.points_map.get_mut(&r.login) {
                                entry.balance = bal;
                                if r.claimed {
                                    entry.available_claim_id = None;
                                }
                            }
                        }
                        push_log(
                            &mut self.event_log,
                            &format!("[CLAIM] {}: {}", r.login, r.message),
                        );
                    }
                    self.claim_reports = results;
                    self.record_info(format!("OAuth 頻道點數檢查完成（領取 {claimed_cnt} 項）"));
                }
                AsyncEvent::DropsQueried(res) => {
                    self.drops_busy = false;
                    match res {
                        Ok(rep) => {
                            let msg = rep.message.clone();
                            self.drops_report = Some(rep);
                            self.record_info(msg);
                        }
                        Err(e) => self.record_error(&e),
                    }
                }
                AsyncEvent::DropClaimed { drop_id, result } => match result {
                    Ok(st) => self.record_info(format!("掉寶 {drop_id} 領取結果: {st}")),
                    Err(e) => self.record_error(&e.context(format!("掉寶 {drop_id}"))),
                },
                AsyncEvent::BrowserAction(res) => match res {
                    Ok(msg) => self.record_info(msg),
                    Err(e) => self.record_error(&e),
                },
                AsyncEvent::AvatarLoaded {
                    login,
                    rgba,
                    width,
                    height,
                } => {
                    self.avatar_pending.remove(&login);
                    if width > 0 && height > 0 && rgba.len() == width * height * 4 {
                        let img = egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                        let tex = ctx.load_texture(
                            format!("avatar_{login}"),
                            img,
                            egui::TextureOptions::LINEAR,
                        );
                        self.avatar_textures.insert(login, tex);
                    }
                }
                AsyncEvent::AvatarFailed { login } => {
                    self.avatar_pending.remove(&login);
                    self.avatar_failed.insert(login);
                }
                AsyncEvent::GoogleStatusChecked(res) => match res {
                    Ok((ok, summary)) => {
                        self.google_status = Some((ok, summary.clone()));
                        self.record_info(format!("Google：{summary}"));
                    }
                    Err(e) => self.record_error(&e),
                },
            }
        }
    }

    fn handle_resolved_event(
        &mut self,
        slot_id: String,
        result: Result<StreamUrl>,
        ctx: &egui::Context,
    ) {
        match result {
            Ok(stream) => {
                let any_focused = self
                    .slots
                    .iter()
                    .any(|s| s.id != slot_id && s.focused && self.playback.is_running(&s.id));
                let should_focus = !self.open_muted && !any_focused;
                let muted = !should_focus;

                let vol = self
                    .slots
                    .iter()
                    .find(|s| s.id == slot_id)
                    .map(|s| s.volume)
                    .unwrap_or(self.cfg.audio.volume);
                let rect = self.compute_rect_for_slot(&slot_id);

                match self.playback.start_slot(
                    &slot_id,
                    &stream.url,
                    rect,
                    muted,
                    vol,
                    &self.cfg.playback,
                ) {
                    Ok(pid) => {
                        self.pending_retries.remove(&slot_id);
                        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                            slot.state = StreamState::Live {
                                via: stream.via.clone(),
                            };
                            slot.pid = Some(pid);
                            slot.muted = muted;
                            slot.focused = should_focus;
                            slot.stream_url = Some(stream.url);
                            slot.last_error = None;
                        }
                        self.persist_state();
                        self.relayout_active_slots();
                        self.record_info(format!(
                            "已啟動 mpv：{}（pid={pid}，來源={}）",
                            slot_id, stream.via
                        ));
                    }
                    Err(e) => {
                        if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                            slot.state = StreamState::Error(format!("{e}"));
                            slot.last_error = Some(format!("{e:#}"));
                            slot.pid = None;
                        }
                        self.record_error(&e);
                    }
                }
            }
            Err(err) => {
                if let Some(SourceError::Offline(_)) = err.downcast_ref::<SourceError>() {
                    if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                        slot.state = StreamState::Offline;
                        slot.last_error = Some(format!("{err}"));
                        slot.pid = None;
                    }
                    self.record_info(format!("{err}"));
                    return;
                }
                if let Some(SourceError::GeoRestricted(_)) = err.downcast_ref::<SourceError>() {
                    if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                        slot.state = StreamState::GeoRestricted;
                        slot.last_error = Some(format!("{err}"));
                        slot.pid = None;
                    }
                    self.record_error(&err);
                    return;
                }

                let prev_attempt = self
                    .pending_retries
                    .get(&slot_id)
                    .map(|p| p.attempt)
                    .unwrap_or(0);
                let next_attempt = prev_attempt + 1;
                let delay_secs = match next_attempt {
                    1 => 5,
                    2 => 15,
                    _ => 45,
                };
                if next_attempt <= 3 {
                    let reason = format!("{err}");
                    self.pending_retries.insert(
                        slot_id.clone(),
                        PendingRetry {
                            attempt: next_attempt,
                            due_at: Instant::now() + Duration::from_secs(delay_secs),
                            reason: reason.clone(),
                        },
                    );
                    if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                        slot.state = StreamState::Reconnecting {
                            attempt: next_attempt,
                            retry_in_secs: delay_secs,
                            reason,
                        };
                        slot.last_error = Some(format!("{err:#}"));
                        slot.pid = None;
                    }
                } else {
                    self.pending_retries.remove(&slot_id);
                    if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                        slot.state = StreamState::Error(format!("{err}"));
                        slot.last_error = Some(format!("{err:#}"));
                        slot.pid = None;
                    }
                }
                self.record_error(&err);
                ctx.request_repaint();
            }
        }
    }

    fn run_watchdog(&mut self, ctx: &egui::Context) {
        if self.last_watchdog_tick.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.last_watchdog_tick = Instant::now();

        self.maybe_refresh_oauth(ctx);
        if self.oauth_token.is_some()
            && !self.points_busy
            && self.points_last_refresh.elapsed() >= Duration::from_secs(60)
        {
            self.refresh_points_balances(ctx);
        }

        for pe in self.playback.ensure_windows_positioned() {
            self.record_error(&anyhow!(pe));
        }

        let exited = self.playback.poll_exited();
        if !exited.is_empty() {
            for (slot_id, exit_code) in exited {
                let reason = format!("mpv 已關閉 (exit {:?})，自動重連中", exit_code);
                warn!("slot {slot_id}: {reason}");
                push_log(&mut self.event_log, &format!("[WATCHDOG] {slot_id}: {reason}"));
                let delay = 2u64;
                self.pending_retries.insert(
                    slot_id.clone(),
                    PendingRetry {
                        attempt: 1,
                        due_at: Instant::now() + Duration::from_secs(delay),
                        reason: reason.clone(),
                    },
                );
                if let Some(slot) = self.slots.iter_mut().find(|s| s.id == slot_id) {
                    slot.pid = None;
                    slot.state = StreamState::Reconnecting {
                        attempt: 1,
                        retry_in_secs: delay,
                        reason,
                    };
                }
            }
            self.persist_state();
        }

        let now = Instant::now();
        let mut due_ids = Vec::new();
        for (slot_id, retry) in &self.pending_retries {
            if now >= retry.due_at {
                due_ids.push(slot_id.clone());
            } else {
                let rem = retry.due_at.saturating_duration_since(now).as_secs() + 1;
                if let Some(slot) = self.slots.iter_mut().find(|s| s.id == *slot_id) {
                    slot.state = StreamState::Reconnecting {
                        attempt: retry.attempt,
                        retry_in_secs: rem,
                        reason: retry.reason.clone(),
                    };
                }
            }
        }
        for slot_id in due_ids {
            info!("執行 mpv 自動重連: {slot_id}");
            self.start_mpv_slot(&slot_id, ctx);
        }
    }

    fn sync_minimized_state(&mut self, ctx: &egui::Context) {
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if minimized != self.last_minimized {
            self.last_minimized = minimized;
            self.playback.set_all_visible(!minimized);
        }
    }

    // ==================== 右側可開關聊天面板 ====================

    fn render_chat_side_panel(&mut self, ctx: &egui::Context) {
        if !self.show_chat_panel {
            return;
        }

        egui::SidePanel::right("twitch_chat_panel")
            .resizable(true)
            .default_width(330.0)
            .min_width(260.0)
            .max_width(480.0)
            .frame(
                egui::Frame::none()
                    .fill(COL_CARD)
                    .inner_margin(egui::Margin::same(12.0))
                    .stroke(egui::Stroke::new(1.0_f32, COL_LINE)),
            )
            .show(ctx, |ui| {
                let open_channels = self.chat.open_channel_list();
                if self.active_chat_channel.is_none() && !open_channels.is_empty() {
                    self.active_chat_channel = open_channels.first().cloned();
                }

                ui.horizontal(|ui| {
                    ui.colored_label(COL_PURPLE_SOFT, format!("💬 {}", self.t("chat.title")));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").clicked() {
                            self.show_chat_panel = false;
                        }
                    });
                });
                ui.add_space(6.0);

                if open_channels.is_empty() {
                    ui.separator();
                    ui.add_space(12.0);
                    ui.colored_label(COL_TX2, self.t("chat.no_channel"));
                    ui.add_space(4.0);
                    ui.colored_label(COL_TX3, self.t("chat.open_hint"));
                    return;
                }

                ui.horizontal_wrapped(|ui| {
                    for ch in &open_channels {
                        let selected = self.active_chat_channel.as_deref() == Some(ch.as_str());
                        let btn = egui::Button::new(format!("#{ch}"))
                            .fill(if selected { COL_PURPLE } else { COL_CARD_ITEM });
                        if ui.add(btn).clicked() {
                            self.active_chat_channel = Some(ch.clone());
                        }
                    }
                });

                let Some(active_ch) = self.active_chat_channel.clone() else {
                    return;
                };

                let mut want_disconnect = false;
                let mut want_clear_local = false;
                if let Some(st) = self.chat.channels.get(&active_ch) {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let (dot_col, lbl) = if st.connected {
                            (COL_GREEN, self.t("chat.connected"))
                        } else if st.status_text == "connecting" {
                            (COL_AMBER, self.t("chat.connecting"))
                        } else {
                            (COL_RED, self.t("chat.disconnected"))
                        };
                        ui.colored_label(dot_col, format!("● {lbl}"));
                        ui.colored_label(
                            COL_TX3,
                            format!("{} {}", st.messages.len(), self.t("chat.msg_count")),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(self.t("chat.disconnect")).clicked() {
                                want_disconnect = true;
                            }
                            if ui.small_button(self.t("chat.clear_local")).clicked() {
                                want_clear_local = true;
                            }
                        });
                    });
                }
                if want_clear_local {
                    if let Some(st) = self.chat.channels.get_mut(&active_ch) {
                        st.messages.clear();
                    }
                }
                if want_disconnect {
                    self.close_chat_for(&active_ch);
                    return;
                }

                ui.separator();

                let avail_h = (ui.available_height() - 46.0).max(120.0);
                egui::ScrollArea::vertical()
                    .id_salt(("chat_msgs_scroll", &active_ch))
                    .max_height(avail_h)
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(st) = self.chat.channels.get(&active_ch) {
                            for msg in &st.messages {
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    let name_col = match msg.color {
                                        Some([r, g, b]) => egui::Color32::from_rgb(r, g, b),
                                        None => egui::Color32::WHITE,
                                    };
                                    ui.label(
                                        egui::RichText::new(format!("{}:", msg.display_name))
                                            .strong()
                                            .color(name_col),
                                    );
                                    for seg in &msg.segments {
                                        match seg {
                                            ChatSegment::Text(txt) => {
                                                ui.label(egui::RichText::new(txt).color(COL_TX));
                                            }
                                            ChatSegment::Emote { id, code } => {
                                                if let Some(tex) = self.chat.emote_textures.get(id) {
                                                    let sz = tex.size_vec2();
                                                    let h = 22.0f32;
                                                    let w = if sz.y > 0.0 {
                                                        (sz.x / sz.y * h).clamp(16.0, 56.0)
                                                    } else {
                                                        h
                                                    };
                                                    ui.add(
                                                        egui::Image::new((
                                                            tex.id(),
                                                            egui::vec2(w, h),
                                                        ))
                                                        .maintain_aspect_ratio(true),
                                                    )
                                                    .on_hover_text(code);
                                                } else {
                                                    ui.label(
                                                        egui::RichText::new(code)
                                                            .color(COL_PURPLE_SOFT),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                });
                                ui.add_space(2.0);
                            }
                        }
                    });

                ui.separator();

                let authed = self.chat.is_authenticated();
                ui.horizontal(|ui| {
                    let hint = if authed {
                        self.t("chat.input_hint")
                    } else {
                        self.t("chat.anon_hint")
                    };
                    let resp = ui.add_enabled(
                        authed,
                        egui::TextEdit::singleline(&mut self.chat_input)
                            .hint_text(hint)
                            .desired_width((ui.available_width() - 62.0).max(120.0)),
                    );
                    let enter = authed
                        && resp.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let clicked = ui
                        .add_enabled(authed, egui::Button::new(self.t("chat.send")))
                        .clicked();
                    if enter || clicked {
                        let txt = self.chat_input.trim().to_string();
                        if !txt.is_empty() && self.chat.send_message(&active_ch, &txt) {
                            self.chat_input.clear();
                        }
                    }
                });
            });
    }

    // ==================== 左欄：頻道卡片 ====================

    fn render_left_channels_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let live_cnt = self
            .slots
            .iter()
            .filter(|s| {
                s.channel.platform == ChannelPlatform::Twitch
                    && self
                        .live_statuses
                        .get(&s.channel.target)
                        .map(|st| st.is_live)
                        .unwrap_or(false)
            })
            .count();

        let meta = format!(
            "{} {}，{} {}",
            self.slots.len(),
            self.t("channels.summary"),
            live_cnt,
            self.t("channels.live_count")
        );

        let left_inner_w = (ui.available_width() - 32.0).max(320.0);
        panel_card_frame().show(ui, |ui| {
            ui.set_width(left_inner_w);
            card_header(ui, "≡", &self.t("channels.header"), Some(&meta));

            // 新增頻道輸入列（左輸入框＋右紫色「新增」）
            ui.horizontal(|ui| {
                let placeholder = self.t("channels.add_placeholder");
                let input_w = (ui.available_width() - 66.0).max(160.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.new_channel_input)
                        .hint_text(placeholder)
                        .desired_width(input_w)
                        .margin(egui::Margin::symmetric(10.0, 8.0)),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if purple_button(ui, &self.t("channels.add_btn"), 34.0).clicked() || enter {
                    let txt = self.new_channel_input.trim().to_string();
                    if !txt.is_empty() {
                        self.add_channel(&txt);
                        self.new_channel_input.clear();
                    }
                }
            });

            ui.add_space(10.0);

            // 全選 / 全不選 / 勾選開台中 + 右側排序提示
            ui.horizontal(|ui| {
                if subtle_button(ui, &self.t("channels.select_all"), 27.0).clicked() {
                    for s in &self.slots {
                        self.selected_channels.insert(s.id.clone());
                    }
                }
                if subtle_button(ui, &self.t("channels.select_none"), 27.0).clicked() {
                    self.selected_channels.clear();
                }
                if subtle_button(ui, &self.t("channels.select_live"), 27.0).clicked() {
                    self.selected_channels.clear();
                    for s in &self.slots {
                        if s.channel.platform == ChannelPlatform::Twitch
                            && self
                                .live_statuses
                                .get(&s.channel.target)
                                .map(|l| l.is_live)
                                .unwrap_or(false)
                        {
                            self.selected_channels.insert(s.id.clone());
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new("排序 ↑↓").size(11.5).color(COL_TX3));
                });
            });

            ui.add_space(8.0);

            // 頻道列表（俐落單行卡片＋僅在 mpv 播放時展開極簡音控列）
            let mut act_toggle_sel: Option<(String, bool)> = None;
            let mut act_open_single: Option<String> = None;
            let mut act_stop_mpv: Option<String> = None;
            let mut act_toggle_mute: Option<String> = None;
            let mut act_vol: Option<(String, u8, bool)> = None;
            let mut act_chat_toggle: Option<(String, bool)> = None;
            let mut act_remove: Option<String> = None;
            let mut act_move: Option<(usize, i32)> = None;

            let live_lbl = self.t("channels.live_badge");
            let off_lbl = self.t("channels.offline_badge");
            let empty_lbl = self.t("channels.empty");
            let slot_count = self.slots.len();

            egui::ScrollArea::vertical()
                .id_salt("left_channels_scroll")
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if self.slots.is_empty() {
                        ui.add_space(16.0);
                        ui.colored_label(COL_TX3, &empty_lbl);
                        return;
                    }

                    for (idx, slot) in self.slots.iter().enumerate() {
                        let is_tw = slot.channel.platform == ChannelPlatform::Twitch;
                        let is_yt = slot.channel.platform == ChannelPlatform::YouTube;
                        let live_info = if is_tw {
                            self.live_statuses.get(&slot.channel.target)
                        } else {
                            None
                        };
                        let is_live = live_info.map(|l| l.is_live).unwrap_or(false);
                        let mpv_running = self.playback.is_running(&slot.id);
                        let chat_on = is_tw && self.chat.is_channel_connected(&slot.channel.target);
                        let pts_info = if is_tw {
                            self.points_map.get(&slot.channel.target)
                        } else {
                            None
                        };

                        let disp_name = live_info
                            .map(|l| l.display_name.as_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&slot.channel.display_name);
                        let sub_handle = if disp_name.eq_ignore_ascii_case(&slot.channel.target) {
                            ""
                        } else {
                            slot.channel.target.as_str()
                        };
                        let initial = disp_name
                            .trim_start_matches('@')
                            .chars()
                            .next()
                            .unwrap_or('?')
                            .to_string();

                        let row_border = if is_live {
                            egui::Color32::from_rgba_unmultiplied(235, 4, 0, 95)
                        } else {
                            COL_LINE
                        };
                        let row_fill = if is_live {
                            egui::Color32::from_rgb(28, 17, 21)
                        } else {
                            COL_CARD_ITEM
                        };

                        egui::Frame::none()
                            .fill(row_fill)
                            .rounding(10.0)
                            .stroke(egui::Stroke::new(1.0_f32, row_border))
                            .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    // 排序小鈕
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        if idx > 0
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new("▲")
                                                            .size(8.0)
                                                            .color(COL_TX3),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                        {
                                            act_move = Some((idx, -1));
                                        }
                                        if idx + 1 < slot_count
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new("▼")
                                                            .size(8.0)
                                                            .color(COL_TX3),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                        {
                                            act_move = Some((idx, 1));
                                        }
                                    });

                                    // 自繪紫色勾選框
                                    let mut checked = self.selected_channels.contains(&slot.id);
                                    if purple_checkbox(ui, &mut checked).changed() {
                                        act_toggle_sel = Some((slot.id.clone(), checked));
                                    }

                                    // 36×36 圓形頭像
                                    let tex = if is_tw {
                                        self.avatar_textures.get(&slot.channel.target)
                                    } else {
                                        None
                                    };
                                    avatar_circle(ui, tex, &initial, is_yt, is_live);

                                    // 中間兩行資訊（暱稱 + login / 狀態或直播標題）
                                    let info_w = (ui.available_width() - 146.0).max(110.0);
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(info_w, 38.0),
                                        egui::Layout::top_down(egui::Align::LEFT),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.y = 2.0;
                                            ui.horizontal(|ui| {
                                                if is_yt {
                                                    egui::Frame::none()
                                                        .fill(COL_YT)
                                                        .rounding(3.0)
                                                        .inner_margin(egui::Margin::symmetric(
                                                            4.0, 0.5,
                                                        ))
                                                        .show(ui, |ui| {
                                                            ui.label(
                                                                egui::RichText::new("YT")
                                                                    .size(9.5)
                                                                    .strong()
                                                                    .color(egui::Color32::WHITE),
                                                            );
                                                        });
                                                }
                                                ui.label(
                                                    egui::RichText::new(disp_name)
                                                        .size(13.5)
                                                        .strong()
                                                        .color(COL_TX),
                                                );
                                                if !sub_handle.is_empty() {
                                                    ui.label(
                                                        egui::RichText::new(sub_handle)
                                                            .size(11.5)
                                                            .color(COL_TX3),
                                                    );
                                                }
                                            });

                                            // 第二行：直播分類與標題 / 離線 / 點數餘額
                                            ui.horizontal(|ui| {
                                                if let Some(li) = live_info.filter(|l| l.is_live) {
                                                    if !li.game.is_empty() {
                                                        ui.label(
                                                            egui::RichText::new(&li.game)
                                                                .size(11.5)
                                                                .color(COL_PURPLE_SOFT),
                                                        );
                                                    }
                                                    if !li.title.is_empty() {
                                                        let short_t: String =
                                                            li.title.chars().take(24).collect();
                                                        ui.label(
                                                            egui::RichText::new(short_t)
                                                                .size(11.5)
                                                                .color(COL_TX2),
                                                        );
                                                    }
                                                } else if !matches!(slot.state, StreamState::Idle) {
                                                    ui.label(
                                                        egui::RichText::new(
                                                            slot.state.label(self.i18n.lang()),
                                                        )
                                                        .size(11.5)
                                                        .color(COL_AMBER),
                                                    );
                                                } else {
                                                    ui.label(
                                                        egui::RichText::new(&off_lbl)
                                                            .size(11.5)
                                                            .color(COL_TX3),
                                                    );
                                                }

                                                if let Some(pinfo) = pts_info {
                                                    let gift = if pinfo.available_claim_id.is_some() {
                                                        "🎁"
                                                    } else {
                                                        ""
                                                    };
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{gift}{}",
                                                            pinfo.balance
                                                        ))
                                                        .size(11.0)
                                                        .color(COL_AMBER),
                                                    );
                                                }
                                            });
                                        },
                                    );

                                    // 右側精簡操作群（狀態膠囊 + 開 + 💬 + ×）
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 5.0;
                                            if subtle_button(ui, "×", 28.0).clicked() {
                                                act_remove = Some(slot.id.clone());
                                            }
                                            if is_tw {
                                                let c_btn = egui::Button::new(
                                                    egui::RichText::new("💬").size(12.0).color(
                                                        if chat_on {
                                                            egui::Color32::WHITE
                                                        } else {
                                                            COL_TX2
                                                        },
                                                    ),
                                                )
                                                .fill(if chat_on {
                                                    COL_PURPLE
                                                } else {
                                                    ui_widgets::COL_BTN
                                                })
                                                .stroke(egui::Stroke::new(1.0_f32, COL_LINE2))
                                                .rounding(7.0)
                                                .min_size(egui::vec2(28.0, 28.0));
                                                if ui.add(c_btn).clicked() {
                                                    act_chat_toggle =
                                                        Some((slot.channel.target.clone(), !chat_on));
                                                }
                                            }
                                            if subtle_button(ui, "開", 28.0).clicked() {
                                                act_open_single = Some(slot.id.clone());
                                            }

                                            let pill_txt = if let Some(li) =
                                                live_info.filter(|l| l.is_live)
                                            {
                                                format!("{} {}", live_lbl, li.viewers)
                                            } else {
                                                off_lbl.clone()
                                            };
                                            live_status_pill(ui, &pill_txt, is_live);
                                        },
                                    );
                                });

                                // 僅當該頻道正在以 mpv 播放時顯示極簡音控列
                                if mpv_running {
                                    ui.add_space(5.0);
                                    ui.horizontal(|ui| {
                                        ui.add_space(26.0);
                                        if subtle_button(ui, "■ 停止 mpv", 24.0).clicked() {
                                            act_stop_mpv = Some(slot.id.clone());
                                        }
                                        let m_lbl = if slot.muted { "🔇 靜音" } else { "🔊 出聲" };
                                        if subtle_button(ui, m_lbl, 24.0).clicked() {
                                            act_toggle_mute = Some(slot.id.clone());
                                        }
                                        let mut v = slot.volume;
                                        let sl = ui.add(
                                            egui::Slider::new(&mut v, 0..=100).suffix("%"),
                                        );
                                        if sl.changed() {
                                            act_vol = Some((slot.id.clone(), v, false));
                                        } else if sl.drag_stopped() {
                                            act_vol = Some((slot.id.clone(), v, true));
                                        }
                                    });
                                }
                            });
                        ui.add_space(6.0);
                    }
                });

            if let Some((idx, delta)) = act_move {
                self.move_channel(idx, delta);
            }
            if let Some((id, on)) = act_toggle_sel {
                if on {
                    self.selected_channels.insert(id);
                } else {
                    self.selected_channels.remove(&id);
                }
            }
            if let Some(id) = act_open_single {
                self.launch_channels_with_mode(vec![id], ctx);
            }
            if let Some(id) = act_stop_mpv {
                self.stop_slot_user(&id);
            }
            if let Some(id) = act_toggle_mute {
                self.focus_or_toggle_mute(&id, ctx);
            }
            if let Some((id, v, force)) = act_vol {
                self.apply_slot_volume(&id, v, force, ctx);
            }
            if let Some((login, open)) = act_chat_toggle {
                if open {
                    self.open_chat_for(&login, ctx);
                } else {
                    self.close_chat_for(&login);
                }
            }
            if let Some(id) = act_remove {
                self.remove_channel(&id);
            }
        });
    }

    // ==================== 右欄：開啟方式 / 帳號 / 通知 / 使用說明 ====================

    fn render_right_column_cards(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let right_col_w = ui.available_width();
        egui::ScrollArea::vertical()
            .id_salt("right_cards_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // 扣除卡片左右 padding (30px) 與右側捲軸預留空間 (10px)，確保 4 張卡片等寬對齊不溢出
                let inner_w = (right_col_w - 40.0).max(280.0);
                let sub_inner_w = (inner_w - 24.0).max(220.0);

                // ---------- 卡片 1：開啟方式 ----------
                panel_card_frame().show(ui, |ui| {
                    ui.set_width(inner_w);
                    card_header(ui, "▶", "開啟方式", None);

                    let gap = 8.0;
                    let half_w = ((inner_w - gap) * 0.5).floor().max(130.0);

                    // 第一列 2 格
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        if mode_option_card(
                            ui,
                            half_w,
                            self.launch_mode == LaunchMode::BrowserOneWin,
                            "無 embed",
                            Some("推薦"),
                            "一個視窗放全部，有聊天室、點數、YouTube，最完整。",
                        )
                        .clicked()
                        {
                            self.launch_mode = LaunchMode::BrowserOneWin;
                            self.persist_config();
                        }

                        if mode_option_card(
                            ui,
                            half_w,
                            self.launch_mode == LaunchMode::MpvGrid,
                            "mpv 極速多視窗",
                            None,
                            "外部 mpv 硬解排滿格線，無廣告、極省記憶體。",
                        )
                        .clicked()
                        {
                            self.launch_mode = LaunchMode::MpvGrid;
                            self.persist_config();
                        }
                    });
                    ui.add_space(gap);

                    // 第二列 2 格
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        if mode_option_card(
                            ui,
                            half_w,
                            self.launch_mode == LaunchMode::MpvSingle,
                            "mpv 單一視窗",
                            None,
                            "外部 mpv 單台播放，支援即時靜音、音量與自動重連。",
                        )
                        .clicked()
                        {
                            self.launch_mode = LaunchMode::MpvSingle;
                            self.persist_config();
                        }

                        if mode_option_card(
                            ui,
                            half_w,
                            self.launch_mode == LaunchMode::BrowserDirect,
                            "多視窗直連",
                            None,
                            "每台一個獨立瀏覽器視窗，沿用第一方 Cookie。",
                        )
                        .clicked()
                        {
                            self.launch_mode = LaunchMode::BrowserDirect;
                            self.persist_config();
                        }
                    });

                    ui.add_space(12.0);

                    // 範圍（勾選的 | 全部） + 欄數下拉
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("範圍").size(12.0).color(COL_TX3));
                        segmented_pill(ui, &mut self.scope_selected_only, "勾選的", "全部");
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new("欄數").size(12.0).color(COL_TX3));
                        let mut cols = self.cfg.layout.cols.clamp(1, 4);
                        egui::ComboBox::from_id_salt("cols_combo")
                            .width(56.0)
                            .selected_text(format!("{cols}"))
                            .show_ui(ui, |ui| {
                                for n in 1..=4 {
                                    ui.selectable_value(&mut cols, n, format!("{n}"));
                                }
                            });
                        if cols != self.cfg.layout.cols {
                            self.cfg.layout.cols = cols;
                            self.persist_config();
                        }
                    });

                    ui.add_space(8.0);

                    // 靜音滑動開關 + mpv 就緒狀態
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("啟動靜音").size(12.0).color(COL_TX3));
                        purple_toggle_switch(ui, &mut self.open_muted);
                        ui.label(egui::RichText::new("靜音").size(12.5).color(COL_TX));
                        ui.add_space(12.0);
                        match &self.mpv_detected {
                            Ok(_) => {
                                ui.label(
                                    egui::RichText::new("● mpv 就緒").size(11.5).color(COL_GREEN),
                                );
                            }
                            Err(_) => {
                                ui.label(
                                    egui::RichText::new("● 未找到 mpv").size(11.5).color(COL_RED),
                                );
                            }
                        }
                    });

                    ui.add_space(12.0);

                    // 大紫按鈕「開啟」 + 「還原上次視窗」 + 「關閉全部」
                    ui.horizontal(|ui| {
                        if purple_button(ui, "  開啟  ", 38.0).clicked() {
                            let ids: Vec<String> = if self.scope_selected_only {
                                self.slots
                                    .iter()
                                    .filter(|s| self.selected_channels.contains(&s.id))
                                    .map(|s| s.id.clone())
                                    .collect()
                            } else {
                                self.slots.iter().map(|s| s.id.clone()).collect()
                            };
                            self.launch_channels_with_mode(ids, ctx);
                        }
                        if subtle_button(ui, "還原上次視窗", 36.0).clicked() {
                            let ids = if !self.last_opened_channels.is_empty() {
                                self.last_opened_channels.clone()
                            } else {
                                self.slots
                                    .iter()
                                    .filter(|s| self.selected_channels.contains(&s.id))
                                    .map(|s| s.id.clone())
                                    .collect()
                            };
                            self.launch_channels_with_mode(ids, ctx);
                        }
                        if subtle_button(ui, "關閉全部", 36.0).clicked() {
                            self.close_all_everything(ctx);
                        }
                    });
                });

                ui.add_space(14.0);

                // ---------- 卡片 2：帳號（DPAPI OAuth + 瀏覽器第一方 Cookie） ----------
                panel_card_frame().show(ui, |ui| {
                    ui.set_width(inner_w);
                    card_header(ui, "●", "帳號", None);

                    // Sub-box 1：Twitch 帳號
                    egui::Frame::none()
                        .fill(COL_CARD_ITEM)
                        .rounding(10.0)
                        .stroke(egui::Stroke::new(1.0_f32, COL_LINE))
                        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                        .show(ui, |ui| {
                            ui.set_width(sub_inner_w);
                            if let Some(tok) = self.oauth_token.clone() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(COL_GREEN, "●");
                                    ui.label(egui::RichText::new("Twitch：已登入").color(COL_TX2));
                                    ui.label(
                                        egui::RichText::new(&tok.display_name)
                                            .strong()
                                            .color(COL_GREEN),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("(@{})", tok.login))
                                            .color(COL_TX3),
                                    );
                                });
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    let _ = green_done_pill(ui, "已登入");
                                    if subtle_button(ui, "登出", 28.0).clicked() {
                                        self.logout_oauth(ctx);
                                    }
                                    if subtle_button(ui, "登入（無 embed）", 28.0).clicked() {
                                        self.trigger_browser_login(ctx);
                                    }
                                    if subtle_button(ui, "↻", 28.0).clicked() {
                                        self.refresh_points_balances(ctx);
                                    }
                                });
                            } else if let Some(dev) = self.oauth_device_pending.clone() {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "請於瀏覽器輸入授權碼：{}",
                                        dev.user_code
                                    ))
                                    .strong()
                                    .color(COL_PURPLE_SOFT),
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    if purple_button(ui, "開啟 twitch.tv/activate", 28.0).clicked()
                                    {
                                        ctx.open_url(egui::OpenUrl::new_tab(&dev.verification_uri));
                                    }
                                    if subtle_button(ui, "取消", 28.0).clicked() {
                                        self.cancel_oauth_login();
                                    }
                                });
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    ui.colored_label(COL_AMBER, "●");
                                    ui.label(
                                        egui::RichText::new("Twitch：尚未登入 OAuth").color(COL_TX2),
                                    );
                                });
                                ui.add_space(6.0);
                                ui.horizontal_wrapped(|ui| {
                                    if purple_button(ui, "Device Code 登入", 28.0).clicked() {
                                        self.start_oauth_login(ctx);
                                    }
                                    if subtle_button(ui, "登入（無 embed）", 28.0).clicked() {
                                        self.trigger_browser_login(ctx);
                                    }
                                    if subtle_button(ui, "設定 Client ID", 28.0).clicked() {
                                        self.show_oauth_config = !self.show_oauth_config;
                                    }
                                });
                            }

                            if self.show_oauth_config {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new("Client ID").size(11.5).color(COL_TX3));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.cfg.oauth.client_id)
                                            .desired_width(210.0),
                                    );
                                    if purple_button(ui, "儲存", 26.0).clicked() {
                                        self.persist_config();
                                        self.record_info("已儲存 Twitch Client ID");
                                    }
                                });
                            }
                        });

                    ui.add_space(8.0);

                    // Sub-box 2：Google / YouTube
                    egui::Frame::none()
                        .fill(COL_CARD_ITEM)
                        .rounding(10.0)
                        .stroke(egui::Stroke::new(1.0_f32, COL_LINE))
                        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                        .show(ui, |ui| {
                            ui.set_width(sub_inner_w);
                            ui.horizontal_wrapped(|ui| {
                                match &self.google_status {
                                    Some((true, summary)) => {
                                        ui.colored_label(COL_GREEN, "●");
                                        ui.label(egui::RichText::new("Google：").color(COL_TX2));
                                        ui.label(
                                            egui::RichText::new(summary).strong().color(COL_GREEN),
                                        );
                                        ui.label(
                                            egui::RichText::new("YouTube 直播會用這個帳號")
                                                .color(COL_TX3),
                                        );
                                    }
                                    Some((false, summary)) => {
                                        ui.colored_label(COL_AMBER, "●");
                                        ui.label(egui::RichText::new("Google：").color(COL_TX2));
                                        ui.label(egui::RichText::new(summary).color(COL_TX3));
                                    }
                                    None => {
                                        ui.colored_label(COL_GREEN, "●");
                                        ui.label(egui::RichText::new("Google：").color(COL_TX2));
                                        ui.label(
                                            egui::RichText::new("瀏覽器沿用第一方 Cookie")
                                                .strong()
                                                .color(COL_GREEN),
                                        );
                                    }
                                }
                            });
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                if subtle_button(ui, "登入 Google (YouTube)", 28.0).clicked() {
                                    self.trigger_youtube_login(ctx);
                                }
                                if subtle_button(ui, "開 YouTube 頁（管登入）", 28.0).clicked() {
                                    self.trigger_youtube_manage(ctx);
                                }
                                if subtle_button(ui, "↻", 28.0).clicked() {
                                    self.trigger_google_check(ctx);
                                }
                            });
                        });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // 底部列：掉寶 / 點數
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new("掉寶 / 點數").size(12.0).color(COL_TX3));
                        if subtle_button(ui, "開掉寶頁", 28.0).clicked() {
                            self.trigger_browser_drops(ctx);
                        }
                        if subtle_button(ui, "立即領取", 28.0).clicked() {
                            self.claim_all_channel_points(ctx);
                        }
                        if subtle_button(ui, "查掉寶", 28.0).clicked() {
                            self.query_drops(ctx);
                        }
                        if let Some(ref dr) = self.drops_report.clone() {
                            let has_claimable = dr
                                .campaigns
                                .iter()
                                .any(|c| !c.claimable_instance_ids.is_empty());
                            if has_claimable && purple_button(ui, "領取掉寶", 28.0).clicked() {
                                self.claim_available_drops(ctx);
                            }
                        }
                    });

                    if !self.claim_reports.is_empty() {
                        ui.add_space(4.0);
                        for r in self.claim_reports.iter().take(4) {
                            let col = if r.claimed { COL_GREEN } else { COL_TX3 };
                            ui.label(
                                egui::RichText::new(format!("• {}：{}", r.login, r.message))
                                    .size(11.5)
                                    .color(col),
                            );
                        }
                    }
                });

                ui.add_space(14.0);

                // ---------- 卡片 3：通知與自動化 ----------
                panel_card_frame().show(ui, |ui| {
                    ui.set_width(inner_w);
                    card_header(ui, "🔔", "通知與自動化", None);

                    ui.horizontal(|ui| {
                        if purple_toggle_switch(ui, &mut self.cfg.notify.enabled).changed() {
                            if let Some(ref tray) = self.tray {
                                tray.notify_item.set_checked(self.cfg.notify.enabled);
                            }
                            self.persist_config();
                        }
                        ui.label(egui::RichText::new("主播開台自動刷新").color(COL_TX));
                        if subtle_button(ui, "立即檢查開台", 28.0).clicked() {
                            let _ = self.live_cmd_tx.send(LivePollerCmd::PollNow);
                        }
                    });

                    ui.add_space(4.0);

                    let live_names: Vec<String> = self
                        .live_statuses
                        .values()
                        .filter(|s| s.is_live)
                        .map(|s| s.display_name.clone())
                        .collect();
                    let live_summary = if live_names.is_empty() {
                        "無".to_string()
                    } else {
                        live_names.join("、")
                    };
                    let last_txt = match self.last_live_check_unix {
                        Some(ts) => format!(
                            "上次 {}・開台中：{}",
                            format_unix_ago(ts),
                            live_summary
                        ),
                        None => "尚未檢查開台狀態".to_string(),
                    };
                    ui.label(egui::RichText::new(last_txt).size(11.5).color(COL_TX3));

                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        if purple_toggle_switch(ui, &mut self.cfg.notify.toast).changed() {
                            self.persist_config();
                        }
                        ui.label(egui::RichText::new("開台桌面通知").color(COL_TX));
                        if subtle_button(ui, "測試通知", 28.0).clicked() {
                            self.trigger_test_notification(ctx);
                        }
                    });

                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 104.0).max(160.0);
                        ui.add(
                            egui::TextEdit::singleline(&mut self.cfg.notify.discord_webhook)
                                .hint_text("https://discord.com/api/webhooks/...")
                                .desired_width(w)
                                .margin(egui::Margin::symmetric(10.0, 7.0)),
                        );
                        if subtle_button(ui, "儲存通知設定", 32.0).clicked() {
                            self.persist_config();
                            let _ = self.live_cmd_tx.send(LivePollerCmd::UpdateInterval(
                                self.cfg.notify.poll_interval_secs,
                            ));
                            self.record_info("已儲存通知與 Discord Webhook 設定");
                        }
                    });

                    if let Some((ref err, retry_s)) = self.live_poll_error {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(format!("⚠ 退避 {retry_s}s：{err}"))
                                .size(11.5)
                                .color(COL_AMBER),
                        );
                    }
                });

                ui.add_space(14.0);

                // ---------- 卡片 4：使用說明與進階設定（預設收合） ----------
                panel_card_frame().show(ui, |ui| {
                    ui.set_width(inner_w);
                    egui::CollapsingHeader::new(
                        egui::RichText::new("使用說明・進階設定與日誌")
                            .size(12.5)
                            .strong()
                            .color(COL_TX2),
                    )
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(
                                "• 預設「無 embed」沿用原本登入瀏覽器，完整保留點數、掉寶與 YouTube。\n\
                                 • 切換「mpv 極速多視窗／單一視窗」可改用外部 mpv 硬解，無廣告且極省記憶體。\n\
                                 • 按右上角「💬 聊天室」或頻道列的「💬」即可展開原生 IRC 聊天面板（含 Emote 圖片）。",
                            )
                            .size(11.5)
                            .color(COL_TX2),
                        );

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);

                        egui::Grid::new("adv_settings_grid")
                            .num_columns(2)
                            .spacing([10.0, 6.0])
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new("mpv.exe").size(12.0).color(COL_TX3));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.cfg.playback.mpv_path)
                                        .desired_width(280.0),
                                );
                                ui.end_row();

                                ui.label(egui::RichText::new("yt-dlp.exe").size(12.0).color(COL_TX3));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.cfg.playback.yt_dlp_path)
                                        .desired_width(280.0),
                                );
                                ui.end_row();

                                ui.label(egui::RichText::new("hwdec").size(12.0).color(COL_TX3));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.cfg.playback.hwdec)
                                        .desired_width(140.0),
                                );
                                ui.end_row();

                                ui.label(egui::RichText::new("Client ID").size(12.0).color(COL_TX3));
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.cfg.oauth.client_id)
                                        .desired_width(280.0),
                                );
                                ui.end_row();

                                ui.label(egui::RichText::new("檢查間隔").size(12.0).color(COL_TX3));
                                let mut iv = self.cfg.notify.poll_interval_secs.clamp(30, 300);
                                if ui.add(egui::Slider::new(&mut iv, 30..=300).suffix("s")).changed()
                                {
                                    self.cfg.notify.poll_interval_secs = iv;
                                    let _ = self.live_cmd_tx.send(LivePollerCmd::UpdateInterval(iv));
                                }
                                ui.end_row();

                                ui.label(egui::RichText::new("關窗縮托盤").size(12.0).color(COL_TX3));
                                purple_toggle_switch(ui, &mut self.cfg.window.close_to_tray);
                                ui.end_row();
                            });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if purple_button(ui, "儲存進階設定並重新偵測", 28.0).clicked() {
                                self.persist_config();
                                self.refresh_tool_detection();
                            }
                            if subtle_button(ui, "mpv 重新排版", 28.0).clicked() {
                                self.relayout_active_slots();
                            }
                        });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(
                            egui::RichText::new(format!("執行日誌 ({})", self.event_log.len()))
                                .size(11.5)
                                .color(COL_TX3),
                        );
                        egui::ScrollArea::vertical()
                            .id_salt("adv_log_scroll")
                            .max_height(130.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for line in &self.event_log {
                                    ui.monospace(line);
                                }
                            });
                    });
                });
            });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_async_events(ctx);
        let chat_errs = self.chat.drain_events(ctx);
        for ce in chat_errs {
            self.record_error(&anyhow!(ce));
        }
        self.drain_live_poller_events(ctx);
        self.poll_tray_events(ctx);
        self.run_watchdog(ctx);
        self.sync_minimized_state(ctx);
        self.handle_close_to_tray_and_bounds(ctx);

        let has_work = !self.playback.active_ids().is_empty()
            || !self.pending_retries.is_empty()
            || !self.chat.open_channel_list().is_empty()
            || self.oauth_device_pending.is_some()
            || !self.avatar_pending.is_empty();
        ctx.request_repaint_after(if has_work {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(1)
        });

        // ---------- 頂部極簡 Header（一比一原版 panel.html） ----------
        egui::TopBottomPanel::top("header_bar")
            .frame(
                egui::Frame::none()
                    .fill(COL_BG)
                    .inner_margin(egui::Margin {
                        left: 20.0,
                        right: 20.0,
                        top: 14.0,
                        bottom: 6.0,
                    }),
            )
            .show(ctx, |ui| {
                paint_ambient_backdrop(ui);
                ui.horizontal(|ui| {
                    app_icon_badge(ui, &self.app_icon_tex);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(
                            egui::RichText::new(self.t("app.title"))
                                .size(18.0)
                                .strong()
                                .color(COL_TX),
                        );
                        ui.label(
                            egui::RichText::new(self.t("app.subtitle"))
                                .size(12.0)
                                .color(COL_TX3),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let cur_lang = self.i18n.lang().to_string();
                        let mut next_lang = cur_lang.clone();
                        egui::ComboBox::from_id_salt("lang_selector")
                            .width(96.0)
                            .selected_text(match cur_lang.as_str() {
                                "ja" => "日本語",
                                "en" => "English",
                                _ => "中文",
                            })
                            .show_ui(ui, |ui| {
                                for loc in SUPPORTED_LOCALES {
                                    ui.selectable_value(
                                        &mut next_lang,
                                        loc.to_string(),
                                        I18n::locale_display_name(loc),
                                    );
                                }
                            });
                        if next_lang != cur_lang {
                            self.i18n.set_lang(&next_lang);
                            self.persist_config();
                            ctx.request_repaint();
                        }

                        ui.label(
                            egui::RichText::new("語言 / 言語")
                                .size(12.0)
                                .color(COL_TX3),
                        );

                        ui.add_space(10.0);

                        // 精巧聊天室開關鈕
                        let chat_btn = egui::Button::new(
                            egui::RichText::new(format!("💬 {}", self.t("top.chat")))
                                .size(12.0)
                                .color(if self.show_chat_panel {
                                    egui::Color32::WHITE
                                } else {
                                    COL_TX2
                                }),
                        )
                        .fill(if self.show_chat_panel {
                            COL_PURPLE
                        } else {
                            ui_widgets::COL_BTN
                        })
                        .stroke(egui::Stroke::new(1.0_f32, COL_LINE2))
                        .rounding(8.0)
                        .min_size(egui::vec2(0.0, 30.0));
                        if ui.add(chat_btn).clicked() {
                            self.show_chat_panel = !self.show_chat_panel;
                        }
                    });
                });
            });

        // ---------- 底部圓角懸浮狀態列（一比一原版 `#status`） ----------
        egui::TopBottomPanel::bottom("floating_status_bar")
            .frame(
                egui::Frame::none()
                    .fill(COL_BG)
                    .inner_margin(egui::Margin {
                        left: 20.0,
                        right: 20.0,
                        top: 4.0,
                        bottom: 14.0,
                    }),
            )
            .show(ctx, |ui| {
                let flash = self.status_flash_at.elapsed() < Duration::from_secs(3);
                let border_col = if self.status_is_error {
                    COL_RED
                } else if flash {
                    COL_PURPLE_SOFT
                } else {
                    COL_LINE2
                };
                egui::Frame::none()
                    .fill(COL_CARD)
                    .rounding(10.0)
                    .stroke(egui::Stroke::new(1.0_f32, border_col))
                    .inner_margin(egui::Margin::symmetric(14.0, 9.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let txt_col = if self.status_is_error {
                            egui::Color32::from_rgb(254, 202, 202)
                        } else {
                            COL_TX2
                        };
                        ui.label(
                            egui::RichText::new(format!("狀態：{}", self.status_line))
                                .size(12.5)
                                .color(txt_col),
                        );
                    });
            });

        // ---------- 右側滑出式聊天面板（預設隱藏，按按鈕展開） ----------
        self.render_chat_side_panel(ctx);

        // ---------- 中央雙欄卡片版面（左 52% 頻道 / 右 48% 開啟方式・帳號・通知） ----------
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(COL_BG)
                    .inner_margin(egui::Margin {
                        left: 20.0,
                        right: 20.0,
                        top: 8.0,
                        bottom: 8.0,
                    }),
            )
            .show(ctx, |ui| {
                let avail_w = ui.available_width();
                let avail_h = ui.available_height();
                let gap = 16.0;
                let left_w = ((avail_w - gap) * 0.535).max(360.0);
                let right_w = (avail_w - gap - left_w).max(340.0);

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    ui.allocate_ui_with_layout(
                        egui::vec2(left_w, avail_h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            self.render_left_channels_card(ui, ctx);
                        },
                    );
                    ui.allocate_ui_with_layout(
                        egui::vec2(right_w, avail_h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            self.render_right_column_cards(ui, ctx);
                        },
                    );
                });
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        info!("主程式結束中，停止全部 mpv 進程、聊天連線與輪詢任務...");
        self.cancel_oauth_login();
        let _ = self.live_cmd_tx.send(LivePollerCmd::Stop);
        self.chat.disconnect_all();
        self.playback.stop_all();
        self.browser.shutdown_owned_server();
        self.state_file.mpv_pids.clear();
        self.persist_state();
    }
}

fn create_system_tray(i18n: &I18n, notify_enabled: bool) -> Option<TrayState> {
    let menu = Menu::new();
    let show_item = MenuItem::with_id("show_hide", i18n.t("tray.show_hide"), true, None);
    let notify_item = CheckMenuItem::with_id(
        "toggle_notify",
        i18n.t("tray.notify_toggle"),
        true,
        notify_enabled,
        None,
    );
    let quit_item = MenuItem::with_id("quit", i18n.t("tray.quit"), true, None);

    if let Err(e) = menu.append_items(&[
        &show_item,
        &notify_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ]) {
        warn!("建立系統托盤選單失敗: {e}");
        return None;
    }

    let rgba = include_bytes!("../assets/icon_64.rgba").to_vec();
    let icon = match TrayIconImg::from_rgba(rgba, 64, 64) {
        Ok(ic) => ic,
        Err(e) => {
            warn!("載入托盤圖示失敗: {e}");
            return None;
        }
    };

    match TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(i18n.t("app.title"))
        .with_icon(icon)
        .build()
    {
        Ok(tray) => {
            info!("已建立 Windows 系統托盤圖示");
            Some(TrayState {
                _tray: tray,
                notify_item,
            })
        }
        Err(e) => {
            warn!("初始化系統托盤失敗: {e}");
            None
        }
    }
}

fn push_log(log: &mut VecDeque<String>, msg: &str) {
    if log.len() >= MAX_EVENT_LOG {
        log.pop_front();
    }
    log.push_back(msg.to_string());
}

fn format_unix_ago(ts: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(ts);
    let ago = now.saturating_sub(ts);
    if ago < 5 {
        "剛剛".to_string()
    } else if ago < 60 {
        format!("{ago} 秒前")
    } else {
        format!("{} 分 {} 秒前", ago / 60, ago % 60)
    }
}

fn install_cjk_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\msjh.ttc",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\YuGothM.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("cjk".to_owned(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("cjk".to_owned());
            ctx.set_fonts(fonts);
            info!("Loaded CJK font from {path}");
            return;
        }
    }
    warn!("找不到 Windows CJK 系統字型，沿用 egui 預設字型");
}
