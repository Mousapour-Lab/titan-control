use super::*;
use anyhow::{Context, Result, anyhow};
use std::{
    ffi::c_void,
    fmt,
    io,
    mem::{size_of, zeroed},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{null, null_mut},
    sync::Arc,
    thread,
    time::{Duration, Instant, SystemTime},
};

type Hwnd = *mut c_void;
type Hmonitor = *mut c_void;
type Hdc = *mut c_void;
type Hinstance = *mut c_void;
type Hmenu = *mut c_void;
type Hgdiobj = *mut c_void;
type Hbrush = *mut c_void;

const GWLP_USERDATA: i32 = -21;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;

const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_LAYERED: u32 = 0x0008_0000;
const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

const CS_VREDRAW: u32 = 0x0001;
const CS_HREDRAW: u32 = 0x0002;

const WM_CLOSE: u32 = 0x0010;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_DESTROY: u32 = 0x0002;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;
const WM_PAINT: u32 = 0x000F;
const WM_DISPLAYCHANGE: u32 = 0x007E;
const WM_DEVICECHANGE: u32 = 0x0219;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_QUIT: u32 = 0x0012;

const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;

const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_NOOWNERZORDER: u32 = 0x0200;

const PM_REMOVE: u32 = 0x0001;
const HTTRANSPARENT: isize = -1;

const LWA_COLORKEY: u32 = 0x0001;
const LWA_ALPHA: u32 = 0x0002;

const MONITORINFOF_PRIMARY: u32 = 0x0001;
const MDT_EFFECTIVE_DPI: u32 = 0;

const TRANSPARENT: i32 = 1;
const DEFAULT_GUI_FONT: i32 = 17;
const DT_LEFT: u32 = 0x0000;
const DT_VCENTER: u32 = 0x0004;
const DT_SINGLELINE: u32 = 0x0020;
const DT_NOPREFIX: u32 = 0x0800;

const FW_SEMIBOLD: i32 = 600;
const DEFAULT_CHARSET: u32 = 1;
const CLEARTYPE_QUALITY: u32 = 5;

const COLOR_KEY: u32 = 0x0001_0101;
const PANEL_COLOR: u32 = rgb(20, 20, 30);
const BORDER_COLOR: u32 = rgb(60, 60, 95);

const CONTROL_POLL: Duration = Duration::from_millis(50);
const VISIBLE_REFRESH: Duration = Duration::from_millis(250);
const MONITOR_RESCAN: Duration = Duration::from_secs(5);
const CREATE_RETRY: Duration = Duration::from_secs(3);

const CLASS_NAME: [u16; 18] = [
    84, 73, 84, 65, 78, 95, 79, 86, 69, 82, 76, 65, 89, 95, 87, 73, 78, 0,
];
const EMPTY_NAME: [u16; 1] = [0];
const FONT_NAME: [u16; 9] = [83, 101, 103, 111, 101, 32, 85, 73, 0];

const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE: isize = -3;
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;

const MAX_LINE_UNITS: usize = 160;
const GIB: f64 = 1_073_741_824.0;

const fn rgb(red: u8, green: u8, blue: u8) -> u32 {
    red as u32 | ((green as u32) << 8) | ((blue as u32) << 16)
}

#[repr(C)]
struct WindowClassExW {
    cb_size: u32,
    style: u32,
    wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    instance: Hinstance,
    icon: *mut c_void,
    cursor: *mut c_void,
    background: Hbrush,
    menu_name: *const u16,
    class_name: *const u16,
    icon_sm: *mut c_void,
}

#[repr(C)]
struct CreateStructW {
    create_params: *mut c_void,
    instance: Hinstance,
    menu: Hmenu,
    parent: Hwnd,
    cy: i32,
    cx: i32,
    y: i32,
    x: i32,
    style: i32,
    name: *const u16,
    class_name: *const u16,
    ex_style: u32,
}

#[repr(C)]
#[derive(Default)]
struct NativeMonitorInfo {
    cb_size: u32,
    monitor: RectI,
    work: RectI,
    flags: u32,
}

#[repr(C)]
struct NativeMonitorInfoExW {
    base: NativeMonitorInfo,
    device: [u16; 32],
}

#[repr(C)]
#[derive(Default)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point_x: i32,
    point_y: i32,
    private: u32,
}

#[repr(C)]
struct PaintStruct {
    hdc: Hdc,
    erase: i32,
    paint: RectI,
    restore: i32,
    inc_update: i32,
    reserved: [u8; 32],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(module_name: *const u16) -> Hinstance;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: Hmenu,
        instance: Hinstance,
        parameter: *mut c_void,
    ) -> Hwnd;

    fn RegisterClassExW(class: *const WindowClassExW) -> u16;
    fn DefWindowProcW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
    fn SetLayeredWindowAttributes(hwnd: Hwnd, color_key: u32, alpha: u8, flags: u32) -> i32;
    fn GetLayeredWindowAttributes(
        hwnd: Hwnd,
        color_key: *mut u32,
        alpha: *mut u8,
        flags: *mut u32,
    ) -> i32;
    fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
    fn IsWindowVisible(hwnd: Hwnd) -> i32;
    fn SetWindowPos(
        hwnd: Hwnd,
        insert_after: Hwnd,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
    fn GetWindowRect(hwnd: Hwnd, rect: *mut RectI) -> i32;
    fn GetClientRect(hwnd: Hwnd, rect: *mut RectI) -> i32;
    fn DestroyWindow(hwnd: Hwnd) -> i32;
    fn InvalidateRect(hwnd: Hwnd, rect: *const RectI, erase: i32) -> i32;
    fn BeginPaint(hwnd: Hwnd, paint: *mut PaintStruct) -> Hdc;
    fn EndPaint(hwnd: Hwnd, paint: *const PaintStruct) -> i32;
    fn PeekMessageW(message: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(message: *const Msg) -> i32;
    fn DispatchMessageW(message: *const Msg) -> isize;
    fn PostQuitMessage(exit_code: i32);
    fn EnumDisplayMonitors(
        dc: Hdc,
        clip: *const RectI,
        callback: Option<unsafe extern "system" fn(Hmonitor, Hdc, *mut RectI, isize) -> i32>,
        data: isize,
    ) -> i32;
    fn GetMonitorInfoW(monitor: Hmonitor, info: *mut NativeMonitorInfo) -> i32;
    fn SetThreadDpiAwarenessContext(context: *mut c_void) -> *mut c_void;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> Hbrush;
    fn DeleteObject(object: Hgdiobj) -> i32;
    fn FillRect(dc: Hdc, rect: *const RectI, brush: Hbrush) -> i32;
    fn FrameRect(dc: Hdc, rect: *const RectI, brush: Hbrush) -> i32;
    fn SetBkMode(dc: Hdc, mode: i32) -> i32;
    fn SetTextColor(dc: Hdc, color: u32) -> u32;
    fn GetStockObject(index: i32) -> Hgdiobj;
    fn SelectObject(dc: Hdc, object: Hgdiobj) -> Hgdiobj;
    fn DrawTextW(dc: Hdc, text: *const u16, length: i32, rect: *mut RectI, flags: u32) -> i32;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        output_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face_name: *const u16,
    ) -> Hgdiobj;
}

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(
        monitor: Hmonitor,
        dpi_type: u32,
        dpi_x: *mut u32,
        dpi_y: *mut u32,
    ) -> i32;
}

#[cfg(target_pointer_width = "64")]
#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
}

#[cfg(target_pointer_width = "32")]
#[link(name = "user32")]
unsafe extern "system" {
    fn GetWindowLongW(hwnd: Hwnd, index: i32) -> i32;
    fn SetWindowLongW(hwnd: Hwnd, index: i32, value: i32) -> i32;
}

unsafe fn get_window_long_ptr(hwnd: Hwnd, index: i32) -> isize {
    #[cfg(target_pointer_width = "64")]
    {
        unsafe { GetWindowLongPtrW(hwnd, index) }
    }
    #[cfg(target_pointer_width = "32")]
    {
        unsafe { GetWindowLongW(hwnd, index) as isize }
    }
}

unsafe fn set_window_long_ptr(hwnd: Hwnd, index: i32, value: isize) -> isize {
    #[cfg(target_pointer_width = "64")]
    {
        unsafe { SetWindowLongPtrW(hwnd, index, value) }
    }
    #[cfg(target_pointer_width = "32")]
    {
        unsafe { SetWindowLongW(hwnd, index, value as i32) as isize }
    }
}

struct DpiContextGuard {
    previous: *mut c_void,
}

impl DpiContextGuard {
    fn enter() -> Self {
        let per_monitor_v2 =
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 as *mut c_void;
        let per_monitor =
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE as *mut c_void;

        let mut previous =
            unsafe { SetThreadDpiAwarenessContext(per_monitor_v2) };
        if previous.is_null() {
            previous = unsafe { SetThreadDpiAwarenessContext(per_monitor) };
        }

        Self { previous }
    }
}

impl Drop for DpiContextGuard {
    fn drop(&mut self) {
        if !self.previous.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(self.previous);
            }
        }
    }
}

struct MonitorEnumContext {
    monitors: Vec<MonitorInfo>,
    failed: bool,
}

unsafe extern "system" fn monitor_enum_proc(
    monitor: Hmonitor,
    _dc: Hdc,
    _clip: *mut RectI,
    data: isize,
) -> i32 {
    if data == 0 {
        return 0;
    }

    let context = unsafe { &mut *(data as *mut MonitorEnumContext) };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut info = NativeMonitorInfoExW {
            base: NativeMonitorInfo {
                cb_size: size_of::<NativeMonitorInfoExW>() as u32,
                ..NativeMonitorInfo::default()
            },
            device: [0; 32],
        };

        let got_info = unsafe {
            GetMonitorInfoW(monitor, &mut info.base as *mut NativeMonitorInfo)
        };
        if got_info == 0 {
            return;
        }

        let device_end = info
            .device
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(info.device.len());
        let id = String::from_utf16_lossy(&info.device[..device_end]);

        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let dpi_result = unsafe {
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y)
        };
        if dpi_result != 0 || dpi_x == 0 || dpi_y == 0 {
            dpi_x = 96;
            dpi_y = 96;
        }

        context.monitors.push(MonitorInfo {
            id,
            bounds: info.base.monitor,
            work_area: info.base.work,
            dpi_x,
            dpi_y,
            primary: info.base.flags & MONITORINFOF_PRIMARY != 0,
        });
    }));

    if result.is_err() {
        context.failed = true;
        0
    } else {
        1
    }
}

pub(super) fn enumerate_monitors() -> Result<Vec<MonitorInfo>> {
    let _dpi_context = DpiContextGuard::enter();
    let mut context = MonitorEnumContext {
        monitors: Vec::new(),
        failed: false,
    };

    let enumerated = unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(monitor_enum_proc),
            &mut context as *mut MonitorEnumContext as isize,
        )
    };

    if enumerated == 0 {
        return Err(io::Error::last_os_error())
            .context("EnumDisplayMonitors failed");
    }
    if context.failed {
        return Err(anyhow!("monitor enumeration callback failed"));
    }

    Ok(context.monitors)
}

#[derive(Clone, Copy)]
struct FrameLine {
    text: [u16; MAX_LINE_UNITS],
    length: usize,
    color: u32,
}

impl Default for FrameLine {
    fn default() -> Self {
        Self {
            text: [0; MAX_LINE_UNITS],
            length: 0,
            color: rgb(245, 245, 250),
        }
    }
}

impl FrameLine {
    fn push_char(&mut self, character: char) {
        let mut encoded = [0u16; 2];
        for unit in character.encode_utf16(&mut encoded).iter().copied() {
            if self.length < self.text.len() {
                self.text[self.length] = unit;
                self.length += 1;
            }
        }
    }
}

impl fmt::Write for FrameLine {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        for character in value.chars() {
            self.push_char(character);
        }
        Ok(())
    }
}

struct RenderState {
    lines: [FrameLine; MetricId::COUNT],
    line_count: usize,
    topology_changed: bool,
    dpi_x: u32,
    dpi_y: u32,
    key_brush: Hbrush,
    panel_brush: Hbrush,
    border_brush: Hbrush,
    font: Hgdiobj,
    owns_font: bool,
}

impl RenderState {
    fn new() -> Result<Self> {
        let key_brush = unsafe { CreateSolidBrush(COLOR_KEY) };
        let panel_brush = unsafe { CreateSolidBrush(PANEL_COLOR) };
        let border_brush = unsafe { CreateSolidBrush(BORDER_COLOR) };

        if key_brush.is_null() || panel_brush.is_null() || border_brush.is_null() {
            unsafe {
                if !key_brush.is_null() {
                    DeleteObject(key_brush);
                }
                if !panel_brush.is_null() {
                    DeleteObject(panel_brush);
                }
                if !border_brush.is_null() {
                    DeleteObject(border_brush);
                }
            }
            return Err(io::Error::last_os_error()).context("could not create overlay brushes");
        }

        let mut state = Self {
            lines: [FrameLine::default(); MetricId::COUNT],
            line_count: 0,
            topology_changed: false,
            dpi_x: 96,
            dpi_y: 96,
            key_brush,
            panel_brush,
            border_brush,
            font: null_mut(),
            owns_font: false,
        };
        state.set_dpi(96, 96);
        Ok(state)
    }

    fn set_dpi(&mut self, dpi_x: u32, dpi_y: u32) {
        let dpi_x = dpi_x.max(1);
        let dpi_y = dpi_y.max(1);

        if self.dpi_x == dpi_x && self.dpi_y == dpi_y && !self.font.is_null() {
            return;
        }

        self.dpi_x = dpi_x;
        self.dpi_y = dpi_y;

        let font_height = -dip_to_px(14, dpi_y).max(10);
        let new_font = unsafe {
            CreateFontW(
                font_height,
                0,
                0,
                0,
                FW_SEMIBOLD,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                0,
                0,
                CLEARTYPE_QUALITY,
                0,
                FONT_NAME.as_ptr(),
            )
        };

        if !new_font.is_null() {
            if self.owns_font && !self.font.is_null() {
                unsafe {
                    DeleteObject(self.font);
                }
            }
            self.font = new_font;
            self.owns_font = true;
        } else if self.font.is_null() {
            self.font = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
            self.owns_font = false;
        }
    }

    fn set_frame(&mut self, frame: &OverlayFrame, selected: &[MetricId]) {
        self.line_count = 0;

        if selected.is_empty() {
            let mut line = FrameLine::default();
            line.color = rgb(180, 180, 195);
            let _ = fmt::Write::write_str(&mut line, "No metrics selected");
            self.lines[0] = line;
            self.line_count = 1;
            return;
        }

        for metric in selected.iter().copied().take(MetricId::COUNT) {
            let value = frame.metric(metric);
            self.lines[self.line_count] = format_metric_line(metric, value);
            self.line_count += 1;
        }
    }
}

impl Drop for RenderState {
    fn drop(&mut self) {
        unsafe {
            if self.owns_font && !self.font.is_null() {
                DeleteObject(self.font);
            }
            if !self.key_brush.is_null() {
                DeleteObject(self.key_brush);
            }
            if !self.panel_brush.is_null() {
                DeleteObject(self.panel_brush);
            }
            if !self.border_brush.is_null() {
                DeleteObject(self.border_brush);
            }
        }
    }
}

fn format_metric_line(metric: MetricId, value: MetricValue) -> FrameLine {
    use fmt::Write as _;

    let mut line = FrameLine::default();
    line.color = match value.status {
        MetricStatus::Live => rgb(245, 245, 250),
        MetricStatus::Stale => rgb(255, 200, 87),
        MetricStatus::Unsupported | MetricStatus::Unavailable => rgb(180, 180, 195),
        MetricStatus::Error => rgb(255, 84, 112),
    };

    let _ = write!(line, "{}: ", metric.label());

    if !value.status.carries_numeric_value() {
        let _ = write!(line, "— · {}", value.status.label());
        return line;
    }

    let Some(number) = value.value else {
        let _ = line.write_str("— · error");
        return line;
    };

    match metric {
        MetricId::RamUsage | MetricId::VramUsage => {
            if let Some(total) = value.total {
                let _ = write!(line, "{:.1}/{:.1} GiB", number / GIB, total / GIB);
            } else {
                let _ = line.write_str("— · unavailable");
            }
        }
        MetricId::CpuTemperature | MetricId::GpuTemperature => {
            let _ = write!(line, "{number:.0} °C");
        }
        MetricId::Fps => {
            let _ = write!(line, "{number:.0} FPS");
        }
        MetricId::CpuUtilization | MetricId::GpuUtilization => {
            let _ = write!(line, "{number:.0}%");
        }
    }

    if value.status == MetricStatus::Stale {
        let _ = line.write_str(" · stale");
    }

    line
}

struct Win32Window {
    hwnd: Hwnd,
    render: Box<RenderState>,
    visible: bool,
    opacity: u8,
    layout: Option<OverlayWindowLayout>,
}

impl Win32Window {
    fn create() -> Result<Self> {
        register_window_class()?;

        let mut render = Box::new(RenderState::new()?);
        let render_pointer = &mut *render as *mut RenderState;

        let instance = unsafe { GetModuleHandleW(null()) };
        if instance.is_null() {
            return Err(io::Error::last_os_error()).context("GetModuleHandleW failed");
        }

        let extended_style = WS_EX_LAYERED
            | WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | WS_EX_TRANSPARENT;

        let hwnd = unsafe {
            CreateWindowExW(
                extended_style,
                CLASS_NAME.as_ptr(),
                EMPTY_NAME.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                instance,
                render_pointer.cast(),
            )
        };

        if hwnd.is_null() {
            return Err(io::Error::last_os_error()).context("CreateWindowExW failed");
        }

        Ok(Self {
            hwnd,
            render,
            visible: false,
            opacity: 255,
            layout: None,
        })
    }

    fn native_rect(&self) -> Result<RectI> {
        let mut rect = RectI::default();
        let success = unsafe { GetWindowRect(self.hwnd, &mut rect) };
        if success == 0 {
            return Err(io::Error::last_os_error()).context("GetWindowRect failed");
        }
        Ok(rect)
    }

    fn is_visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd) != 0 }
    }

    fn has_required_styles(&self) -> bool {
        let extended = unsafe { get_window_long_ptr(self.hwnd, GWL_EXSTYLE) as u32 };
        let style = unsafe { get_window_long_ptr(self.hwnd, GWL_STYLE) as u32 };

        style & WS_POPUP != 0
            && extended & WS_EX_LAYERED != 0
            && extended & WS_EX_TOPMOST != 0
            && extended & WS_EX_TOOLWINDOW != 0
            && extended & WS_EX_NOACTIVATE != 0
            && extended & WS_EX_TRANSPARENT != 0
    }

    fn layered_attributes(&self) -> Result<(u32, u8, u32)> {
        let mut color_key = 0;
        let mut alpha = 0;
        let mut flags = 0;
        let success = unsafe {
            GetLayeredWindowAttributes(
                self.hwnd,
                &mut color_key,
                &mut alpha,
                &mut flags,
            )
        };

        if success == 0 {
            return Err(io::Error::last_os_error())
                .context("GetLayeredWindowAttributes failed");
        }

        Ok((color_key, alpha, flags))
    }

    fn shutdown(&mut self) {
        if !self.hwnd.is_null() {
            unsafe {
                DestroyWindow(self.hwnd);
            }
            self.hwnd = null_mut();
            self.visible = false;
        }
    }
}

impl OverlayWindowBackend for Win32Window {
    fn set_visible(&mut self, visible: bool) -> Result<()> {
        if self.visible == visible {
            return Ok(());
        }

        if visible {
            self.set_always_on_top()?;
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        } else {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }

        self.visible = visible;
        Ok(())
    }

    fn set_always_on_top(&mut self) -> Result<()> {
        let topmost = (-1isize) as Hwnd;
        let success = unsafe {
            SetWindowPos(
                self.hwnd,
                topmost,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        };

        if success == 0 {
            return Err(io::Error::last_os_error()).context("could not set overlay topmost");
        }

        Ok(())
    }

    fn set_opacity(&mut self, opacity: u8) -> Result<()> {
        let success = unsafe {
            SetLayeredWindowAttributes(
                self.hwnd,
                COLOR_KEY,
                opacity,
                LWA_COLORKEY | LWA_ALPHA,
            )
        };

        if success == 0 {
            return Err(io::Error::last_os_error())
                .context("SetLayeredWindowAttributes failed");
        }

        self.opacity = opacity;
        Ok(())
    }

    fn set_layout(&mut self, layout: OverlayWindowLayout) -> Result<()> {
        self.render.set_dpi(layout.dpi_x, layout.dpi_y);

        let rect = layout.rect;
        let success = unsafe {
            SetWindowPos(
                self.hwnd,
                (-1isize) as Hwnd,
                rect.left,
                rect.top,
                rect.width().max(1),
                rect.height().max(1),
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        };

        if success == 0 {
            return Err(io::Error::last_os_error()).context("SetWindowPos failed");
        }

        self.layout = Some(layout);
        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
        Ok(())
    }

    fn set_frame(&mut self, frame: &OverlayFrame, selected: &[MetricId]) -> Result<()> {
        self.render.set_frame(frame, selected);
        let success = unsafe { InvalidateRect(self.hwnd, null(), 0) };
        if success == 0 {
            return Err(io::Error::last_os_error()).context("InvalidateRect failed");
        }
        Ok(())
    }

    fn poll_messages(&mut self) -> WindowEvents {
        let mut events = WindowEvents::default();
        let mut message = Msg::default();

        loop {
            let has_message = unsafe {
                PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE)
            };
            if has_message == 0 {
                break;
            }

            if message.message == WM_QUIT {
                events.quit = true;
                continue;
            }

            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }

        events.display_changed = std::mem::take(&mut self.render.topology_changed);
        events
    }

    fn close(&mut self) {
        self.shutdown();
    }
}

impl Drop for Win32Window {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn register_window_class() -> Result<()> {
    let instance = unsafe { GetModuleHandleW(null()) };
    if instance.is_null() {
        return Err(io::Error::last_os_error()).context("GetModuleHandleW failed");
    }

    let class = WindowClassExW {
        cb_size: size_of::<WindowClassExW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        wnd_proc: Some(window_proc),
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        instance,
        icon: null_mut(),
        cursor: null_mut(),
        background: null_mut(),
        menu_name: null(),
        class_name: CLASS_NAME.as_ptr(),
        icon_sm: null_mut(),
    };

    let atom = unsafe { RegisterClassExW(&class) };
    if atom == 0 {
        // ERROR_CLASS_ALREADY_EXISTS: multiple runtime instances can share
        // the same class and still have independent HWND userdata.
        const ERROR_CLASS_ALREADY_EXISTS: i32 = 1410;
        if io::Error::last_os_error().raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS) {
            return Err(io::Error::last_os_error())
                .context("RegisterClassExW failed");
        }
    }

    Ok(())
}

unsafe extern "system" fn window_proc(
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match message {
        WM_NCCREATE => {
            if lparam == 0 {
                return 0;
            }

            let create = unsafe { &*(lparam as *const CreateStructW) };
            if create.create_params.is_null() {
                return 0;
            }

            unsafe {
                set_window_long_ptr(
                    hwnd,
                    GWLP_USERDATA,
                    create.create_params as isize,
                );
            }
            1
        }
        WM_PAINT => {
            unsafe { paint_window(hwnd) };
            0
        }
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT,
        WM_CLOSE => 0,
        WM_DISPLAYCHANGE | WM_DEVICECHANGE => {
            let state =
                unsafe { get_window_long_ptr(hwnd, GWLP_USERDATA) as *mut RenderState };
            if !state.is_null() {
                unsafe {
                    (*state).topology_changed = true;
                }
            }
            0
        }
        WM_DPICHANGED => {
            let state =
                unsafe { get_window_long_ptr(hwnd, GWLP_USERDATA) as *mut RenderState };
            if !state.is_null() {
                let dpi_x = (wparam & 0xFFFF) as u32;
                let dpi_y = ((wparam >> 16) & 0xFFFF) as u32;
                unsafe {
                    (*state).set_dpi(dpi_x.max(1), dpi_y.max(1));
                    (*state).topology_changed = true;
                }
            }

            if lparam != 0 {
                let suggested = unsafe { *(lparam as *const RectI) };
                unsafe {
                    SetWindowPos(
                        hwnd,
                        (-1isize) as Hwnd,
                        suggested.left,
                        suggested.top,
                        suggested.width().max(1),
                        suggested.height().max(1),
                        SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                    );
                }
            }
            0
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            0
        }
        WM_NCDESTROY => {
            unsafe {
                set_window_long_ptr(hwnd, GWLP_USERDATA, 0);
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

unsafe fn paint_window(hwnd: Hwnd) {
    let mut paint: PaintStruct = unsafe { zeroed() };
    let dc = unsafe { BeginPaint(hwnd, &mut paint) };
    if dc.is_null() {
        return;
    }

    let state =
        unsafe { get_window_long_ptr(hwnd, GWLP_USERDATA) as *mut RenderState };
    if !state.is_null() {
        let state = unsafe { &mut *state };
        let mut client = RectI::default();

        if unsafe { GetClientRect(hwnd, &mut client) } != 0 {
            unsafe {
                FillRect(dc, &client, state.key_brush);
            }

            let panel = RectI {
                left: 1,
                top: 1,
                right: client.right.saturating_sub(1).max(1),
                bottom: client.bottom.saturating_sub(1).max(1),
            };
            unsafe {
                FillRect(dc, &panel, state.panel_brush);
                FrameRect(dc, &panel, state.border_brush);
                SetBkMode(dc, TRANSPARENT);
            }

            let font = if !state.font.is_null() {
                state.font
            } else {
                unsafe { GetStockObject(DEFAULT_GUI_FONT) }
            };
            let old_font = unsafe { SelectObject(dc, font) };

            let margin_x = dip_to_px(12, state.dpi_x).max(4);
            let margin_y = dip_to_px(8, state.dpi_y).max(3);
            let line_height = dip_to_px(22, state.dpi_y).max(16);

            for (index, line) in state.lines.iter().take(state.line_count).enumerate() {
                let top = margin_y.saturating_add(index as i32 * line_height);
                let mut text_rect = RectI {
                    left: margin_x,
                    top,
                    right: client.right.saturating_sub(margin_x),
                    bottom: top.saturating_add(line_height),
                };

                unsafe {
                    SetTextColor(dc, line.color);
                    DrawTextW(
                        dc,
                        line.text.as_ptr(),
                        line.length as i32,
                        &mut text_rect,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                    );
                }
            }

            if !old_font.is_null() {
                unsafe {
                    SelectObject(dc, old_font);
                }
            }
        }
    }

    unsafe {
        EndPaint(hwnd, &paint);
    }
}

pub(super) fn run(
    telemetry: LatestSnapshot,
    performance: Option<Arc<dyn PerformanceProvider>>,
    shared: Arc<Shared>,
) {
    let _dpi_context = DpiContextGuard::enter();

    let (mut preferences, mut revision) = match shared.control.lock() {
        Ok(state) => (state.preferences.clone(), state.revision),
        Err(_) => {
            store_runtime_error(
                &shared,
                Some("overlay control state lock was poisoned".to_owned()),
            );
            return;
        }
    };

    let mut window: Option<Win32Window> = None;
    let mut monitors = Vec::new();
    let mut next_create_attempt = Instant::now();
    let mut next_monitor_scan = Instant::now();
    let mut next_sample = Instant::now();
    let mut last_frame: Option<OverlayFrame> = None;

    loop {
        let events = window
            .as_mut()
            .map(OverlayWindowBackend::poll_messages)
            .unwrap_or_default();
        if events.quit {
            break;
        }

        let (shutdown, updated_preferences) = match shared.control.lock() {
            Ok(state) => {
                let updated = if state.revision != revision {
                    Some((state.revision, state.preferences.clone()))
                } else {
                    None
                };
                (state.shutdown, updated)
            }
            Err(_) => {
                store_runtime_error(
                    &shared,
                    Some("overlay control state lock was poisoned".to_owned()),
                );
                break;
            }
        };

        if shutdown {
            break;
        }

        let now = Instant::now();
        let mut preferences_changed = false;

        if let Some((new_revision, new_preferences)) = updated_preferences {
            revision = new_revision;
            preferences = new_preferences;
            preferences_changed = true;
            last_frame = None;
            next_sample = now;
        }

        if preferences.enabled && window.is_none() && now >= next_create_attempt {
            match Win32Window::create() {
                Ok(mut created) => {
                    match enumerate_monitors() {
                        Ok(found) => monitors = found,
                        Err(error) => {
                            store_runtime_error(&shared, Some(error.to_string()));
                        }
                    }

                    if let Err(error) =
                        apply_window_preferences(&mut created, &preferences, &monitors)
                    {
                        store_runtime_error(&shared, Some(error.to_string()));
                    }

                    let initial_frame = OverlayFrame::default();
                    if let Err(error) =
                        created.set_frame(&initial_frame, &preferences.selected_metrics)
                    {
                        store_runtime_error(&shared, Some(error.to_string()));
                    }

                    window = Some(created);
                    last_frame = None;
                    next_monitor_scan = now + MONITOR_RESCAN;
                    store_runtime_error(&shared, None);
                }
                Err(error) => {
                    tracing::warn!(%error, "could not create native overlay window");
                    store_runtime_error(&shared, Some(error.to_string()));
                    next_create_attempt = now + CREATE_RETRY;
                }
            }
        }

        if preferences_changed {
            if let Some(window) = window.as_mut() {
                if let Err(error) =
                    apply_window_preferences(window, &preferences, &monitors)
                {
                    store_runtime_error(&shared, Some(error.to_string()));
                }
            }
        }

        let should_rescan = window.is_some()
            && (events.display_changed || now >= next_monitor_scan);
        if should_rescan {
            match enumerate_monitors() {
                Ok(found) => {
                    monitors = found;
                    if let Some(window) = window.as_mut()
                        && let Err(error) =
                            apply_window_preferences(window, &preferences, &monitors)
                    {
                        store_runtime_error(&shared, Some(error.to_string()));
                    }
                    next_monitor_scan = now + MONITOR_RESCAN;
                }
                Err(error) => {
                    tracing::warn!(%error, "could not refresh overlay monitor list");
                    store_runtime_error(&shared, Some(error.to_string()));
                    next_monitor_scan = now + MONITOR_RESCAN;
                }
            }
        }

        let should_sample = preferences.enabled
            && preferences.visible
            && window.is_some()
            && now >= next_sample;

        if should_sample {
            let snapshot = match telemetry.lock() {
                Ok(mailbox) => mailbox.as_ref().cloned(),
                Err(_) => {
                    store_runtime_error(
                        &shared,
                        Some("telemetry mailbox lock was poisoned".to_owned()),
                    );
                    None
                }
            };

            let frame = project_overlay_frame(
                snapshot.as_deref(),
                performance.as_deref(),
                SystemTime::now(),
            );

            if last_frame.as_ref() != Some(&frame) || preferences_changed {
                if let Some(window) = window.as_mut() {
                    match window.set_frame(&frame, &preferences.selected_metrics) {
                        Ok(()) => last_frame = Some(frame),
                        Err(error) => {
                            store_runtime_error(&shared, Some(error.to_string()));
                        }
                    }
                }
            }

            next_sample = now + VISIBLE_REFRESH;
        }

        thread::sleep(CONTROL_POLL);
    }

    if let Some(mut window) = window {
        let _ = window.set_visible(false);
        window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_window_creation_is_layered_borderless_topmost_and_click_through() {
        let _dpi_context = DpiContextGuard::enter();
        let mut window = Win32Window::create().expect("native window should be created");

        assert!(window.has_required_styles());
        assert!(!window.is_visible());

        window.set_opacity(123).unwrap();
        let (color_key, alpha, flags) = window.layered_attributes().unwrap();
        assert_eq!(color_key, COLOR_KEY);
        assert_eq!(alpha, 123);
        assert_eq!(flags & (LWA_COLORKEY | LWA_ALPHA), LWA_COLORKEY | LWA_ALPHA);

        if let Some(monitor) = enumerate_monitors().unwrap().first() {
            let layout = compute_window_layout(
                &OverlayPosition::default(),
                3,
                monitor,
            );
            window.set_layout(layout).unwrap();
            assert_eq!(window.native_rect().unwrap(), layout.rect);
        }

        window.set_visible(true).unwrap();
        assert!(window.is_visible());
        window.set_visible(false).unwrap();
        assert!(!window.is_visible());

        window.shutdown();
    }
}
