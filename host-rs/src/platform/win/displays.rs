//! The screens that are part of the desktop. A screen's id is the number in
//! its device name (\\.\DISPLAY2 is 2), which is also the number Windows shows
//! for it under Settings > Display > Identify. Positions and sizes are in
//! physical pixels, which is also what the pointer uses (the process is
//! per-monitor DPI aware).

use std::collections::HashMap;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CDS_NORESET, CDS_SET_PRIMARY, CDS_UPDATEREGISTRY, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
    DM_POSITION, ENUM_CURRENT_SETTINGS, EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW,
};
use windows::core::{BOOL, PCWSTR};

use crate::display::Display;
use crate::logf;

const MONITORINFOF_PRIMARY: u32 = 1;

fn wide(s: &[u16]) -> String {
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn add_monitor(hmon: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let out = unsafe { &mut *(data.0 as *mut Vec<Display>) };
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hmon, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO) }.as_bool() {
        let r = mi.monitorInfo.rcMonitor;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        out.push(Display {
            w,
            h,
            main: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            x: r.left as f64,
            y: r.top as f64,
            pw: w as f64,
            ph: h as f64,
            dev: wide(&mi.szDevice),
            ..Default::default()
        });
    }
    true.into()
}

/// The monitors' own names ("DELL U2723QE"), by GDI device name.
fn friendly_names() -> HashMap<String, String> {
    let mut names = HashMap::new();
    let (mut np, mut nm) = (0u32, 0u32);
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) } != ERROR_SUCCESS {
        return names;
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
    if unsafe { QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) }
        != ERROR_SUCCESS
    {
        return names;
    }
    for p in &paths[..np as usize] {
        let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        src.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        src.header.adapterId = p.sourceInfo.adapterId;
        src.header.id = p.sourceInfo.id;
        let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        tgt.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        tgt.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        tgt.header.adapterId = p.targetInfo.adapterId;
        tgt.header.id = p.targetInfo.id;
        unsafe {
            if DisplayConfigGetDeviceInfo(&mut src.header) == 0 && DisplayConfigGetDeviceInfo(&mut tgt.header) == 0 {
                let name = wide(&tgt.monitorFriendlyDeviceName);
                if !name.is_empty() {
                    names.insert(wide(&src.viewGdiDeviceName), name);
                }
            }
        }
    }
    names
}

pub fn displays() -> Vec<Display> {
    let mut out: Vec<Display> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add_monitor), LPARAM(&mut out as *mut Vec<Display> as isize));
    }
    let names = friendly_names();
    for (i, d) in out.iter_mut().enumerate() {
        d.id = d.dev.trim_start_matches(r"\\.\DISPLAY").parse().unwrap_or(100 + i as u32);
        d.name = names.get(&d.dev).cloned().unwrap_or_else(|| format!("Display {}", d.id));
    }
    out.sort_by_key(|d| d.id);
    // Two monitors of the same model would look alike in the list.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for d in &out {
        *seen.entry(d.name.clone()).or_default() += 1;
    }
    for d in &mut out {
        if seen[&d.name] > 1 {
            d.name = format!("{} ({})", d.name, d.id);
        }
    }
    out
}

/// Windows has no virtual screens without installing a display driver.
pub fn add_virtual_display(_w: i32, _h: i32) -> u32 {
    logf!("virtual screens are not supported on Windows yet");
    0
}

pub fn remove_virtual_display(_id: u32) -> bool {
    false
}

pub fn gather_on(_id: u32) -> bool {
    false
}

/// Makes a display the primary one. The primary display is the one at (0, 0),
/// so every display moves by the same amount to keep the arrangement, and the
/// change is applied in one go at the end.
pub fn set_main_display(id: u32) -> bool {
    let all = displays();
    let Some(target) = all.iter().find(|d| d.id == id) else { return false };
    if target.main {
        return true;
    }
    let (dx, dy) = (target.x as i32, target.y as i32);
    for d in &all {
        let name = to_wide(&d.dev);
        let mut dm = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        unsafe {
            if !EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut dm).as_bool() {
                return false;
            }
            dm.dmFields = DM_POSITION;
            dm.Anonymous1.Anonymous2.dmPosition.x = d.x as i32 - dx;
            dm.Anonymous1.Anonymous2.dmPosition.y = d.y as i32 - dy;
            let mut flags = CDS_UPDATEREGISTRY | CDS_NORESET;
            if d.id == id {
                flags |= CDS_SET_PRIMARY;
            }
            let r = ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), Some(&dm), None, flags, None);
            if r != DISP_CHANGE_SUCCESSFUL {
                logf!("ChangeDisplaySettingsEx {}: {}", d.dev, r.0);
                return false;
            }
        }
    }
    unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, Default::default(), None) == DISP_CHANGE_SUCCESSFUL }
}
