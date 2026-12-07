pub mod geometry;
pub mod ipc;

use crate::config::{PlaybackConfig, DEFAULT_MPV_PATH};
use crate::playback::geometry::{find_window_for_mpv, position_window, set_window_visible, RectPx};
use crate::source::find_in_path;
use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tracing::{info, warn};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Detect a valid `mpv.exe` binary without panicking.
pub fn detect_mpv_path(configured: &str) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    let cfg_trim = configured.trim();
    if !cfg_trim.is_empty() {
        candidates.push(PathBuf::from(cfg_trim));
    }
    candidates.push(PathBuf::from(DEFAULT_MPV_PATH));
    candidates.push(PathBuf::from(r"C:\mpv-lazy\mpv.exe"));
    if let Ok(profile) = std::env::var("USERPROFILE") {
        candidates.push(PathBuf::from(&profile).join("Tools").join("mpv").join("mpv.exe"));
        candidates.push(PathBuf::from(&profile).join("scoop").join("shims").join("mpv.exe"));
    }
    if let Some(in_path) = find_in_path("mpv.exe").or_else(|| find_in_path("mpv")) {
        candidates.push(in_path);
    }

    for cand in candidates {
        if cand.is_file() {
            return Ok(cand);
        }
    }

    Err(anyhow!(
        "找不到 mpv.exe（設定路徑：{}）。請確認 mpv.exe 位置（例如 {}），或在設定欄修改 mpv 路徑。",
        if cfg_trim.is_empty() { DEFAULT_MPV_PATH } else { cfg_trim },
        DEFAULT_MPV_PATH
    ))
}

#[cfg(windows)]
struct MpvJobObject {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl MpvJobObject {
    fn new() -> Result<Self> {
        use windows::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        unsafe {
            let handle = CreateJobObjectW(None, None)
                .map_err(|e| anyhow!("CreateJobObjectW 失敗: {e}"))?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|e| anyhow!("SetInformationJobObject 失敗: {e}"))?;
            Ok(Self { handle })
        }
    }

    fn assign_child(&self, child: &Child) {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::JobObjects::AssignProcessToJobObject;

        let proc_handle = HANDLE(child.as_raw_handle());
        unsafe {
            if let Err(e) = AssignProcessToJobObject(self.handle, proc_handle) {
                warn!("AssignProcessToJobObject failed (pid={}): {e}", child.id());
            }
        }
    }
}

#[cfg(windows)]
impl Drop for MpvJobObject {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

#[cfg(not(windows))]
struct MpvJobObject;

#[cfg(not(windows))]
impl MpvJobObject {
    fn new() -> Result<Self> {
        Ok(Self)
    }
    fn assign_child(&self, _child: &Child) {}
}

/// Kill stale mpv processes recorded in previous `state.json` (only if image name is `mpv.exe`).
#[cfg(windows)]
pub fn cleanup_stale_mpv_pids(pids: &[u32]) {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };

    for &pid in pids {
        if pid == 0 {
            continue;
        }
        unsafe {
            let Ok(h) = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                false,
                pid,
            ) else {
                continue;
            };
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let is_mpv = QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
                && len > 0
                && OsString::from_wide(&buf[..len as usize])
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with("mpv.exe");

            if is_mpv {
                info!("Cleaning up stale orphan mpv process pid={pid}");
                let _ = TerminateProcess(h, 0);
            }
            let _ = CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
pub fn cleanup_stale_mpv_pids(_pids: &[u32]) {}

pub struct MpvHandle {
    pub id: String,
    pub pid: u32,
    pub pipe_name: String,
    pub window_title: String,
    #[allow(dead_code)]
    pub stream_url: String,
    pub rect: RectPx,
    pub muted: bool,
    pub volume: u8,
    pub hwnd: Option<isize>,
    pub positioned: bool,
    pub started_at: Instant,
    child: Child,
}

impl MpvHandle {
    fn spawn(
        mpv_bin: &PathBuf,
        id: &str,
        stream_url: &str,
        rect: RectPx,
        muted: bool,
        volume: u8,
        cfg: &PlaybackConfig,
        job: Option<&MpvJobObject>,
    ) -> Result<Self> {
        let pipe_name = format!(r"\\.\pipe\tm_{id}");
        let window_title = format!("tm_{id}");
        let cache_mb = cfg.cache_mb.clamp(16, 512);
        let back_mb = (cache_mb / 2).max(16);
        let hwdec = if cfg.hwdec.trim().is_empty() {
            "auto-safe"
        } else {
            cfg.hwdec.trim()
        };
        let vol = volume.min(100);

        let mut cmd = Command::new(mpv_bin);
        cmd.args([
            "--no-config",
            "--load-scripts=no",
            "--no-border",
            "--no-osc",
            "--no-osd-bar",
            "--really-quiet",
            &format!("--hwdec={hwdec}"),
            "--vo=gpu-next",
            "--gpu-api=d3d11",
            "--cache=yes",
            &format!("--demuxer-max-bytes={cache_mb}MiB"),
            &format!("--demuxer-max-back-bytes={back_mb}MiB"),
            "--no-resume-playback",
            "--keep-open=no",
            &format!("--title={window_title}"),
            &format!("--mute={}", if muted { "yes" } else { "no" }),
            &format!("--volume={vol}"),
            &format!("--input-ipc-server={pipe_name}"),
            &format!("--geometry={}", rect.mpv_geometry_arg()),
            stream_url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let child = cmd.spawn().with_context(|| {
            format!(
                "啟動 mpv 失敗（路徑：{}，slot：{}）",
                mpv_bin.display(),
                id
            )
        })?;

        if let Some(j) = job {
            j.assign_child(&child);
        }

        let pid = child.id();
        info!(
            "Spawned mpv pid={pid} slot={id} pipe={pipe_name} rect={}",
            rect.mpv_geometry_arg()
        );

        Ok(Self {
            id: id.to_string(),
            pid,
            pipe_name,
            window_title,
            stream_url: stream_url.to_string(),
            rect,
            muted,
            volume: vol,
            hwnd: None,
            positioned: false,
            started_at: Instant::now(),
            child,
        })
    }

    pub fn try_wait(&mut self) -> Result<Option<Option<i32>>> {
        match self.child.try_wait() {
            Ok(Some(status)) => Ok(Some(status.code())),
            Ok(None) => Ok(None),
            Err(e) => Err(anyhow!("檢查 mpv 進程狀態失敗 (pid={}): {e}", self.pid)),
        }
    }

    pub fn kill_and_wait(&mut self) {
        if let Ok(Some(_)) = self.child.try_wait() {
            return;
        }
        info!("Killing mpv pid={} slot={}", self.pid, self.id);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for MpvHandle {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

pub struct PlaybackController {
    handles: HashMap<String, MpvHandle>,
    job: Option<MpvJobObject>,
}

impl PlaybackController {
    pub fn new() -> Self {
        let job = match MpvJobObject::new() {
            Ok(j) => Some(j),
            Err(e) => {
                warn!("Could not create Windows Job Object for mpv lifecycle: {e:#}");
                None
            }
        };
        Self {
            handles: HashMap::new(),
            job,
        }
    }

    pub fn start_slot(
        &mut self,
        id: &str,
        stream_url: &str,
        rect: RectPx,
        muted: bool,
        volume: u8,
        cfg: &PlaybackConfig,
    ) -> Result<u32> {
        let mpv_bin = detect_mpv_path(&cfg.mpv_path)?;
        self.stop_slot(id);
        let handle = MpvHandle::spawn(
            &mpv_bin,
            id,
            stream_url,
            rect,
            muted,
            volume,
            cfg,
            self.job.as_ref(),
        )?;
        let pid = handle.pid;
        self.handles.insert(id.to_string(), handle);
        Ok(pid)
    }

    pub fn stop_slot(&mut self, id: &str) {
        if let Some(mut handle) = self.handles.remove(id) {
            handle.kill_and_wait();
        }
    }

    pub fn stop_all(&mut self) {
        let keys: Vec<String> = self.handles.keys().cloned().collect();
        for k in keys {
            self.stop_slot(&k);
        }
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.handles.contains_key(id)
    }

    pub fn pipe_for(&self, id: &str) -> Option<String> {
        self.handles.get(id).map(|h| h.pipe_name.clone())
    }

    pub fn active_ids(&self) -> Vec<String> {
        self.handles.keys().cloned().collect()
    }

    pub fn active_pids(&self) -> Vec<u32> {
        self.handles.values().map(|h| h.pid).collect()
    }

    pub fn set_local_audio_state(&mut self, id: &str, muted: bool, volume: u8) {
        if let Some(h) = self.handles.get_mut(id) {
            h.muted = muted;
            h.volume = volume.min(100);
        }
    }

    /// Poll all running mpv children; returns `(slot_id, exit_code)` for any that exited.
    pub fn poll_exited(&mut self) -> Vec<(String, Option<i32>)> {
        let mut exited = Vec::new();
        let ids: Vec<String> = self.handles.keys().cloned().collect();
        for id in ids {
            let status = self.handles.get_mut(&id).and_then(|h| h.try_wait().ok());
            if let Some(Some(code)) = status {
                self.handles.remove(&id);
                exited.push((id, code));
            }
        }
        exited
    }

    /// Ensure newly spawned mpv windows are corrected with `SetWindowPos` once their HWND exists.
    pub fn ensure_windows_positioned(&mut self) -> Vec<String> {
        let mut errs = Vec::new();
        for handle in self.handles.values_mut() {
            if handle.positioned {
                continue;
            }
            if handle.started_at.elapsed() > Duration::from_secs(12) {
                handle.positioned = true;
                continue;
            }
            if handle.hwnd.is_none() {
                handle.hwnd = find_window_for_mpv(handle.pid, &handle.window_title);
            }
            if let Some(hwnd) = handle.hwnd {
                if let Err(e) = position_window(hwnd, handle.rect) {
                    errs.push(format!("slot {} 定位失敗: {e}", handle.id));
                }
                handle.positioned = true;
            }
        }
        errs
    }

    pub fn reposition_slot(&mut self, id: &str, rect: RectPx) -> Result<()> {
        let Some(handle) = self.handles.get_mut(id) else {
            return Ok(());
        };
        handle.rect = rect;
        if handle.hwnd.is_none() {
            handle.hwnd = find_window_for_mpv(handle.pid, &handle.window_title);
        }
        if let Some(hwnd) = handle.hwnd {
            position_window(hwnd, rect)?;
            handle.positioned = true;
        } else {
            handle.positioned = false;
        }
        Ok(())
    }

    pub fn set_all_visible(&mut self, visible: bool) {
        for handle in self.handles.values_mut() {
            if handle.hwnd.is_none() {
                handle.hwnd = find_window_for_mpv(handle.pid, &handle.window_title);
            }
            if let Some(hwnd) = handle.hwnd {
                set_window_visible(hwnd, visible);
            }
        }
    }
}

impl Drop for PlaybackController {
    fn drop(&mut self) {
        self.stop_all();
    }
}
