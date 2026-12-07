#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod browser;
mod chat;
mod config;
mod i18n;
mod model;
mod notify;
mod playback;
mod source;
mod twitch;
mod ui_widgets;

use anyhow::{anyhow, Context, Result};
use eframe::egui;
use playback::geometry::{list_monitors, primary_work_area};
use single_instance::SingleInstance;
use std::time::Duration;
use tracing::{error, info, warn};
use tracing_appender::non_blocking::WorkerGuard;

fn init_logging() -> Option<WorkerGuard> {
    let dir = config::logs_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        let _ = tracing_subscriber::fmt().with_ansi(false).try_init();
        return None;
    }
    let file_appender = tracing_appender::rolling::daily(&dir, "twitch-multiview-rs.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let _ = tracing_subscriber::fmt()
        .with_writer(non_blocking)
        .with_ansi(false)
        .try_init();
    Some(guard)
}

/// 驗證 state.json 儲存的視窗位置與大小是否仍在目前連接的螢幕範圍內；若副螢幕已拔除則回退至主螢幕
fn resolve_safe_window_bounds(state: Option<&config::AppStateFile>) -> (Option<[f32; 2]>, [f32; 2]) {
    let default_size = [1160.0f32, 720.0f32];
    let Some(st) = state else {
        return (None, default_size);
    };

    let monitors = list_monitors();
    let primary = primary_work_area();

    let raw_size = st.window_size.unwrap_or(default_size);
    let max_w = (primary.w as f32).max(680.0);
    let max_h = (primary.h as f32).max(460.0);
    let safe_size = [
        raw_size[0].clamp(680.0, max_w),
        raw_size[1].clamp(460.0, max_h),
    ];

    let Some(pos) = st.window_pos else {
        return (None, safe_size);
    };

    // 確認視窗左上角附近至少有 100x60 落在任一現有螢幕工作區內
    let on_any_monitor = monitors.iter().any(|m| {
        let wa = m.work_area;
        let left = wa.x as f32;
        let top = wa.y as f32;
        let right = (wa.x + wa.w) as f32;
        let bottom = (wa.y + wa.h) as f32;
        pos[0] + 100.0 > left
            && pos[0] + 40.0 < right
            && pos[1] + 40.0 > top
            && pos[1] + 40.0 < bottom
    });

    if on_any_monitor {
        (Some(pos), safe_size)
    } else {
        warn!(
            "儲存的視窗位置 ({:.0}, {:.0}) 已超出目前螢幕範圍（可能副螢幕已拔除），回退主螢幕",
            pos[0], pos[1]
        );
        let fallback_x = primary.x as f32 + ((primary.w as f32 - safe_size[0]).max(0.0) * 0.5);
        let fallback_y = primary.y as f32 + ((primary.h as f32 - safe_size[1]).max(0.0) * 0.5);
        (Some([fallback_x, fallback_y]), safe_size)
    }
}

fn run() -> Result<()> {
    let _log_guard = init_logging();
    info!("twitch-multiview-rs starting...");

    // 1. 單一實例鎖
    let instance = SingleInstance::new("twitch-multiview-rs-singleton")
        .context("建立單一實例鎖失敗")?;
    if !instance.is_single() {
        warn!("已有另一個 twitch-multiview-rs 實例正在執行，安全結束。");
        return Ok(());
    }

    // 2. 載入或遷移設定與狀態（錯誤一律傳給 UI 顯示而不 panic）
    let config_outcome = config::load_or_migrate_config();
    let state_outcome = config::load_state();

    // 3. 啟動時清理先前異常殘留的孤兒 mpv 進程
    if let Ok(ref st) = state_outcome {
        if !st.mpv_pids.is_empty() {
            playback::cleanup_stale_mpv_pids(&st.mpv_pids);
        }
    }

    // 4. 建立 Tokio multi-thread runtime 與 rustls HTTP 客戶端
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("tm-tokio")
        .build()
        .context("建立 Tokio Runtime 失敗")?;

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) twitch-multiview-rs/0.1")
        .build()
        .context("建立 HTTP Client 失敗")?;

    let rt_handle = runtime.handle().clone();

    let icon_rgba = include_bytes!("../assets/icon_64.rgba").to_vec();
    let app_icon = egui::IconData {
        rgba: icon_rgba,
        width: 64,
        height: 64,
    };

    let (init_pos, init_size) = resolve_safe_window_bounds(state_outcome.as_ref().ok());
    let mut vp = egui::ViewportBuilder::default()
        .with_inner_size(init_size)
        .with_min_inner_size([680.0, 460.0])
        .with_title("掛台神器 (twitch-multiview-rs)")
        .with_icon(app_icon);
    if let Some(p) = init_pos {
        vp = vp.with_position(p);
    }

    let native_options = eframe::NativeOptions {
        viewport: vp,
        ..Default::default()
    };

    eframe::run_native(
        "掛台神器 (twitch-multiview-rs)",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(app::App::new(
                cc,
                rt_handle,
                http,
                config_outcome,
                state_outcome,
            )))
        }),
    )
    .map_err(|e| anyhow!("啟動 eframe 視窗失敗: {e}"))?;

    drop(instance);
    info!("twitch-multiview-rs exited cleanly.");
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        error!("Fatal startup error: {err:#}");
        eprintln!("twitch-multiview-rs 啟動失敗: {err:#}");
    }
}
