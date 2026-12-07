use anyhow::{anyhow, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectPx {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectPx {
    pub fn mpv_geometry_arg(&self) -> String {
        let sx = if self.x >= 0 {
            format!("+{}", self.x)
        } else {
            format!("{}", self.x)
        };
        let sy = if self.y >= 0 {
            format!("+{}", self.y)
        } else {
            format!("{}", self.y)
        };
        format!("{}x{}{}{}", self.w.max(160), self.h.max(90), sx, sy)
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MonitorWorkArea {
    pub name: String,
    pub work_area: RectPx,
    pub primary: bool,
}

/// Grid layout calculator (SPEC 4.3).
pub struct Grid;

impl Grid {
    /// Partition `area` into `count` cells with optional fixed column count and pixel `gap`.
    pub fn compute(area: RectPx, count: usize, cols_override: Option<u32>, gap: i32) -> Vec<RectPx> {
        if count == 0 {
            return Vec::new();
        }
        let g = gap.max(0);
        let auto_cols = (count as f64).sqrt().ceil() as i32;
        let cols = match cols_override {
            Some(c) if c > 0 => (c as i32).min(count as i32).max(1),
            _ => auto_cols.max(1),
        };
        let rows = ((count as f64) / (cols as f64)).ceil() as i32;
        let rows = rows.max(1);

        let total_gap_x = g * (cols - 1).max(0);
        let total_gap_y = g * (rows - 1).max(0);
        let cw = ((area.w - total_gap_x) / cols).max(160);
        let ch = ((area.h - total_gap_y) / rows).max(90);

        let mut rects = Vec::with_capacity(count);
        for idx in 0..count {
            let r = (idx as i32) / cols;
            let c = (idx as i32) % cols;
            let x = area.x + c * (cw + g);
            let y = area.y + r * (ch + g);
            rects.push(RectPx { x, y, w: cw, h: ch });
        }
        rects
    }

    /// Single-slot centered or upper-right playback rect used in M1 single-stream mode.
    pub fn default_single_rect(area: RectPx) -> RectPx {
        let w = ((area.w as f32 * 0.55) as i32).clamp(640, 1280).min(area.w);
        let h = ((w as f32) * 9.0 / 16.0) as i32;
        let h = h.clamp(360, area.h);
        let x = area.x + (area.w - w).max(0) / 2;
        let y = area.y + (area.h - h).max(0) / 2;
        RectPx { x, y, w, h }
    }
}

#[cfg(windows)]
mod win_imp {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible, SetWindowPos, ShowWindow, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW,
        SW_HIDE, SW_SHOWNOACTIVATE,
    };

    unsafe extern "system" fn mon_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _lprc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<MonitorWorkArea>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
            let len = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let name = OsString::from_wide(&info.szDevice[..len])
                .to_string_lossy()
                .to_string();
            let rc = info.monitorInfo.rcWork;
            list.push(MonitorWorkArea {
                name,
                work_area: RectPx {
                    x: rc.left,
                    y: rc.top,
                    w: (rc.right - rc.left).max(320),
                    h: (rc.bottom - rc.top).max(240),
                },
                primary: (info.monitorInfo.dwFlags & 1) != 0,
            });
        }
        BOOL(1)
    }

    pub fn list_monitors() -> Vec<MonitorWorkArea> {
        let mut list = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(mon_cb),
                LPARAM(&mut list as *mut Vec<MonitorWorkArea> as isize),
            );
        }
        list
    }

    struct FindPidCtx {
        pid: u32,
        title_prefix: Option<String>,
        found: Option<isize>,
    }

    unsafe extern "system" fn find_pid_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut FindPidCtx);
        let mut wpid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid != ctx.pid {
            return BOOL(1);
        }
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        if let Some(ref prefix) = ctx.title_prefix {
            let tlen = GetWindowTextLengthW(hwnd);
            if tlen > 0 {
                let mut buf = vec![0u16; (tlen + 1) as usize];
                let got = GetWindowTextW(hwnd, &mut buf);
                let title = OsString::from_wide(&buf[..got as usize])
                    .to_string_lossy()
                    .to_string();
                if title.contains(prefix) {
                    ctx.found = Some(hwnd.0 as isize);
                    return BOOL(0);
                }
            }
        }
        if ctx.found.is_none() {
            ctx.found = Some(hwnd.0 as isize);
        }
        BOOL(1)
    }

    pub fn find_window_for_mpv(pid: u32, title: &str) -> Option<isize> {
        let mut ctx = FindPidCtx {
            pid,
            title_prefix: Some(title.to_string()),
            found: None,
        };
        unsafe {
            let _ = EnumWindows(
                Some(find_pid_cb),
                LPARAM(&mut ctx as *mut FindPidCtx as isize),
            );
        }
        ctx.found
    }

    pub fn position_window(hwnd_raw: isize, rect: RectPx) -> Result<()> {
        let hwnd = HWND(hwnd_raw as *mut _);
        let _dpi_scale = get_window_dpi_scale(hwnd_raw);
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOP,
                rect.x,
                rect.y,
                rect.w.max(160),
                rect.h.max(90),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|e| anyhow!("SetWindowPos 失敗: {e}"))?;
        }
        Ok(())
    }

    pub fn set_window_visible(hwnd_raw: isize, visible: bool) {
        let hwnd = HWND(hwnd_raw as *mut _);
        unsafe {
            let cmd = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
            let _ = ShowWindow(hwnd, cmd);
        }
    }

    pub fn get_window_dpi_scale(hwnd_raw: isize) -> f32 {
        let hwnd = HWND(hwnd_raw as *mut _);
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 {
            1.0
        } else {
            (dpi as f32) / 96.0
        }
    }
}

#[cfg(not(windows))]
mod win_imp {
    use super::*;

    pub fn list_monitors() -> Vec<MonitorWorkArea> {
        Vec::new()
    }

    pub fn find_window_for_mpv(_pid: u32, _title: &str) -> Option<isize> {
        None
    }

    pub fn position_window(_hwnd_raw: isize, _rect: RectPx) -> Result<()> {
        Ok(())
    }

    pub fn set_window_visible(_hwnd_raw: isize, _visible: bool) {}

    pub fn get_window_dpi_scale(_hwnd_raw: isize) -> f32 {
        1.0
    }
}

#[allow(unused_imports)]
pub use win_imp::{
    find_window_for_mpv, get_window_dpi_scale, list_monitors, position_window, set_window_visible,
};

pub fn primary_work_area() -> RectPx {
    let mons = list_monitors();
    if let Some(p) = mons.iter().find(|m| m.primary) {
        return p.work_area;
    }
    if let Some(first) = mons.first() {
        return first.work_area;
    }
    RectPx {
        x: 0,
        y: 0,
        w: 1920,
        h: 1040,
    }
}
