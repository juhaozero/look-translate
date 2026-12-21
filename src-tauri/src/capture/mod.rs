//! Clipboard selection capture for the translate hotkey.
//!
//! OCR is intentionally **not** used as a fallback here — it has its own
//! hotkey and module (`crate::ocr`).

use std::sync::RwLock;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

pub const MAX_CAPTURE_CHARS: usize = 8_000;
/// Apps often deliver clipboard text asynchronously after Ctrl+C / Ctrl+Insert.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_millis(1_500);
/// Poll sequence number without opening the clipboard (avoids lock races).
pub const CAPTURE_POLL: Duration = Duration::from_millis(15);
/// Wait for Shift/Alt/Win to lift — leftover Shift turns Ctrl+C into Chrome DevTools.
pub const CONFLICTING_MODIFIER_WAIT: Duration = Duration::from_millis(1_500);
pub const MARKER_PREFIX: &str = "__look_translate_marker__";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapturePayload {
    pub text: String,
    pub empty: bool,
    pub error: Option<String>,
    /// Non-fatal warning, e.g. original clipboard could not be restored.
    pub warning: Option<String>,
    /// `clipboard` | `ocr`
    pub source: String,
    pub captured_at_ms: u128,
}

impl CapturePayload {
    pub fn ok(text: String, source: &str) -> Self {
        Self {
            text,
            empty: false,
            error: None,
            warning: None,
            source: source.to_string(),
            captured_at_ms: now_ms(),
        }
    }

    pub fn fail(message: impl Into<String>, source: &str) -> Self {
        Self {
            text: String::new(),
            empty: true,
            error: Some(message.into()),
            warning: None,
            source: source.to_string(),
            captured_at_ms: now_ms(),
        }
    }

    pub fn with_warning(mut self, warning: Option<String>) -> Self {
        self.warning = warning;
        self
    }
}

#[derive(Debug, Default)]
pub struct CaptureState {
    pub last: RwLock<Option<CapturePayload>>,
}

impl CaptureState {
    pub fn store(&self, payload: CapturePayload) {
        if let Ok(mut guard) = self.last.write() {
            *guard = Some(payload);
        }
    }

    pub fn latest(&self) -> Option<CapturePayload> {
        self.last.read().ok().and_then(|g| g.clone())
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Trim and validate captured text.
pub fn normalize_captured_text(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("未获取到选中文本（请先选中文字再按热键）".into());
    }
    if text.chars().count() > MAX_CAPTURE_CHARS {
        return Err(format!(
            "选中文本过长（最多 {MAX_CAPTURE_CHARS} 字）"
        ));
    }
    Ok(text.to_string())
}

/// Prefer UI Automation (Chrome/Edge/VS Code); fall back to clipboard Ctrl+Insert/Ctrl+C.
/// Never falls back to OCR.
pub fn capture_selection() -> Result<(String, Option<String>), String> {
    #[cfg(windows)]
    {
        capture_selection_windows()
    }
    #[cfg(not(windows))]
    {
        Err("当前仅支持 Windows 剪贴板取词".into())
    }
}

#[cfg(windows)]
fn capture_selection_windows() -> Result<(String, Option<String>), String> {
    // UIA reads the selection without synthesizing keys — avoids Chrome treating
    // leftover Shift+Ctrl+C as DevTools when the hotkey is Ctrl+Shift+*.
    if let Some(text) = capture_selection_uia() {
        return normalize_captured_text(&text).map(|text| (text, None));
    }

    capture_selection_clipboard()
}

/// Read selected text via UI Automation TextPattern (focused element + ancestors).
#[cfg(windows)]
fn capture_selection_uia() -> Option<String> {
    use uiautomation::UIAutomation;

    let automation = UIAutomation::new().ok()?;
    let focused = automation.get_focused_element().ok()?;

    if let Some(text) = try_uia_selection(&focused) {
        return Some(text);
    }

    // Web pages often focus a wrapper; selection lives on an ancestor Document.
    let walker = automation.create_tree_walker().ok()?;
    let mut current = focused;
    for _ in 0..8 {
        current = walker.get_parent(&current).ok()?;
        if let Some(text) = try_uia_selection(&current) {
            return Some(text);
        }
    }
    None
}

#[cfg(windows)]
fn try_uia_selection(element: &uiautomation::UIElement) -> Option<String> {
    use uiautomation::patterns::UITextPattern;

    let pattern: UITextPattern = element.get_pattern().ok()?;
    let ranges = pattern.get_selection().ok()?;
    let mut combined = String::new();
    for range in &ranges {
        if let Ok(text) = range.get_text(-1) {
            combined.push_str(&text);
        }
    }
    let trimmed = combined.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(windows)]
fn open_clipboard_retry() -> Result<(), String> {
    use windows::Win32::System::DataExchange::OpenClipboard;

    let mut last_err = String::new();
    for attempt in 0..8 {
        match unsafe { OpenClipboard(None) } {
            Ok(()) => return Ok(()),
            Err(err) => {
                last_err = err.to_string();
                if attempt < 7 {
                    thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }
    Err(format!("打开剪贴板失败: {last_err}"))
}

const CF_BITMAP: u32 = 2;
const CF_DIB: u32 = 8;

/// Convert a legacy CF_BITMAP HBITMAP into CF_DIB bytes so it can be restored.
#[cfg(windows)]
fn bitmap_handle_to_dib(handle: windows::Win32::Foundation::HANDLE) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{
        BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, GetDC, GetDIBits,
        GetObjectW, HGDIOBJ, HBITMAP, ReleaseDC,
    };

    unsafe {
        let hbitmap = HBITMAP(handle.0);
        let mut bitmap = BITMAP::default();
        let copied = GetObjectW(
            HGDIOBJ(hbitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bitmap as *mut BITMAP).cast()),
        );
        if copied == 0 || bitmap.bmWidth <= 0 || bitmap.bmHeight <= 0 {
            return None;
        }
        let hdc = GetDC(Some(HWND::default()));
        if hdc.0.is_null() {
            return None;
        }
        let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let pixel_size = (bitmap.bmWidth as usize)
            .checked_mul(bitmap.bmHeight as usize)?
            .checked_mul(4)?;
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: header_size as u32,
                biWidth: bitmap.bmWidth,
                biHeight: bitmap.bmHeight,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0 as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut out = vec![0u8; header_size.checked_add(pixel_size)?];
        let lines = GetDIBits(
            hdc,
            hbitmap,
            0,
            bitmap.bmHeight as u32,
            Some(out.as_mut_ptr().add(header_size).cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(Some(HWND::default()), hdc);
        if lines == 0 || lines != bitmap.bmHeight {
            return None;
        }
        let header = std::slice::from_raw_parts(
            (&info.bmiHeader as *const BITMAPINFOHEADER).cast::<u8>(),
            header_size,
        );
        out[..header_size].copy_from_slice(header);
        Some(out)
    }
}

const MAX_CLIPBOARD_BACKUP_BYTES: usize = 256 * 1024 * 1024;

/// Raw backup of all HGLOBAL clipboard formats (text, images, files, HTML, ...).
#[cfg(windows)]
struct ClipboardBackup {
    formats: Vec<(u32, Vec<u8>)>,
    had_content: bool,
    fallback: Option<ClipboardFallback>,
}

#[cfg(windows)]
struct ClipboardFallback {
    image: Option<arboard::ImageData<'static>>,
    files: Option<Vec<std::path::PathBuf>>,
    text: Option<String>,
}

#[cfg(windows)]
impl ClipboardFallback {
    fn capture() -> Option<Self> {
        let mut clipboard = arboard::Clipboard::new().ok()?;
        if let Ok(image) = clipboard.get_image() {
            if image.bytes.len() <= MAX_CLIPBOARD_BACKUP_BYTES {
                return Some(Self {
                    image: Some(image),
                    files: None,
                    text: None,
                });
            }
        }
        if let Ok(files) = clipboard.get().file_list() {
            if !files.is_empty() {
                return Some(Self {
                    image: None,
                    files: Some(files),
                    text: None,
                });
            }
        }
        if let Ok(text) = clipboard.get_text() {
            if !text.is_empty() {
                return Some(Self {
                    image: None,
                    files: None,
                    text: Some(text),
                });
            }
        }
        None
    }

    fn restore(&self) -> Result<(), String> {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("打开剪贴板失败: {e}"))?;
        // arboard's file_list setter does not clear existing formats.
        clipboard
            .clear()
            .map_err(|e| format!("清空剪贴板失败: {e}"))?;
        if let Some(files) = &self.files {
            return clipboard
                .set()
                .file_list(files.as_slice())
                .map_err(|e| format!("恢复文件列表失败: {e}"));
        }
        if let Some(image) = &self.image {
            return clipboard
                .set_image(image.clone())
                .map_err(|e| format!("恢复图片失败: {e}"));
        }
        if let Some(text) = &self.text {
            return clipboard
                .set_text(text.clone())
                .map_err(|e| format!("恢复文本失败: {e}"));
        }
        Ok(())
    }
}

#[cfg(windows)]
impl ClipboardBackup {
    fn capture() -> Result<Self, String> {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EnumClipboardFormats, GetClipboardData,
        };
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

        open_clipboard_retry()?;
        let mut formats: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut had_content = false;
        let mut total_bytes = 0usize;
        let mut size_error: Option<String> = None;
        unsafe {
            let mut format = 0u32;
            loop {
                format = EnumClipboardFormats(format);
                if format == 0 {
                    break;
                }
                had_content = true;
                let Ok(handle) = GetClipboardData(format) else {
                    continue;
                };
                if format == CF_BITMAP {
                    if formats.iter().any(|(f, _)| *f == CF_DIB) {
                        continue;
                    }
                    if let Some(dib) = bitmap_handle_to_dib(handle) {
                        if dib.len() > MAX_CLIPBOARD_BACKUP_BYTES
                            || total_bytes.saturating_add(dib.len())
                                > MAX_CLIPBOARD_BACKUP_BYTES
                        {
                            size_error = Some(
                                "剪贴板内容过大，无法安全备份（已保留原剪贴板）"
                                    .to_string(),
                            );
                            break;
                        }
                        total_bytes = total_bytes.saturating_add(dib.len());
                        formats.push((CF_DIB, dib));
                    }
                    continue;
                }
                let hglobal = HGLOBAL(handle.0);
                let size = GlobalSize(hglobal);
                if size == 0 {
                    continue;
                }
                if size > MAX_CLIPBOARD_BACKUP_BYTES
                    || total_bytes.saturating_add(size) > MAX_CLIPBOARD_BACKUP_BYTES
                {
                    size_error =
                        Some("剪贴板内容过大，无法安全备份（已保留原剪贴板）".to_string());
                    break;
                }
                let ptr = GlobalLock(hglobal);
                if ptr.is_null() {
                    continue;
                }
                let bytes = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
                let _ = GlobalUnlock(hglobal);
                if format == CF_DIB {
                    // Prefer a real CF_DIB over a converted CF_BITMAP copy.
                    formats.retain(|(f, _)| *f != CF_DIB);
                }
                total_bytes = total_bytes.saturating_add(bytes.len());
                formats.push((format, bytes));
            }
            let _ = CloseClipboard();
        }
        if let Some(err) = size_error {
            return Err(err);
        }
        let fallback = if formats.is_empty() && had_content {
            ClipboardFallback::capture()
        } else {
            None
        };
        if formats.is_empty() && had_content && fallback.is_none() {
            eprintln!(
                "[look-translate] clipboard contains only unsupported formats; they cannot be restored"
            );
        }
        Ok(Self {
            formats,
            had_content,
            fallback,
        })
    }

    fn restore(&self) -> Result<(), String> {
        use windows::Win32::Foundation::{HANDLE, GlobalFree};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };

        if self.formats.is_empty() && self.had_content {
            if let Some(fallback) = &self.fallback {
                return fallback.restore();
            }
        }

        open_clipboard_retry()?;
        let mut errors: Vec<String> = Vec::new();
        unsafe {
            if let Err(err) = EmptyClipboard() {
                let _ = CloseClipboard();
                return Err(format!("清空剪贴板失败: {err}"));
            }
            for (format, bytes) in &self.formats {
                let hglobal = match GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
                    Ok(hglobal) => hglobal,
                    Err(err) => {
                        errors.push(format!("格式 {format} 分配内存失败: {err}"));
                        continue;
                    }
                };
                let ptr = GlobalLock(hglobal);
                if ptr.is_null() {
                    let _ = GlobalFree(Some(hglobal));
                    errors.push(format!("格式 {format} 锁定内存失败"));
                    continue;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
                let _ = GlobalUnlock(hglobal);
                if let Err(err) = SetClipboardData(*format, Some(HANDLE(hglobal.0))) {
                    let _ = GlobalFree(Some(hglobal));
                    errors.push(format!("格式 {format} 写入剪贴板失败: {err}"));
                }
            }
            let _ = CloseClipboard();
        }
        if errors.is_empty() {
            if self.formats.is_empty() && self.had_content {
                Err("原剪贴板仅包含不支持的格式，内容无法恢复".into())
            } else {
                Ok(())
            }
        } else {
            Err(errors.join("; "))
        }
    }
}

#[cfg(windows)]
fn capture_selection_clipboard() -> Result<(String, Option<String>), String> {
    use arboard::Clipboard;
    use enigo::{Enigo, Settings};

    // Back up every format before replacing the clipboard with our marker; if
    // the backup cannot be taken, abort without touching the user's clipboard.
    let backup = ClipboardBackup::capture()?;
    let mut clipboard =
        Clipboard::new().map_err(|e| format!("打开剪贴板失败: {e}"))?;

    let marker = format!("{MARKER_PREFIX}{}", now_ms());
    if let Err(err) = clipboard.set_text(marker.clone()) {
        let restore_suffix = match backup.restore() {
            Ok(()) => String::new(),
            Err(restore_err) => {
                eprintln!("[look-translate] restore clipboard failed: {restore_err}");
                format!("；原剪贴板内容恢复失败：{restore_err}")
            }
        };
        return Err(format!("写入剪贴板标记失败: {err}{restore_suffix}"));
    }

    // Settle so the marker is committed before we send copy shortcuts.
    thread::sleep(Duration::from_millis(40));
    let baseline_seq = clipboard_sequence_number();

    let result = (|| -> Result<String, String> {
        let mut enigo = Enigo::new(&Settings::default())
            .map_err(|e| format!("初始化按键模拟失败: {e}"))?;

        // Detach from any console so synthesized Ctrl+C is not delivered as
        // CTRL_C_EVENT to this process (debug `cargo run` / `tauri:dev` console flash).
        let _console_guard = DetachConsole::detach();
        let _suppress_ctrl_c = SuppressConsoleCtrlC::install();

        // Default hotkey is Ctrl+Shift+D. Released often fires while Shift is still
        // held; Ctrl+Shift+C in Chrome/Edge opens DevTools instead of copying.
        // Control may stay held — that is fine for a subsequent Ctrl+C chord.
        release_conflicting_modifiers(&mut enigo);
        let modifiers_clear = wait_for_conflicting_modifiers_up(CONFLICTING_MODIFIER_WAIT);
        release_conflicting_modifiers(&mut enigo);
        thread::sleep(Duration::from_millis(30));

        if !modifiers_clear && conflicting_modifiers_down() {
            eprintln!(
                "[look-translate] Shift/Alt/Win still down after wait; copy may fail in browsers"
            );
        }

        // Prefer Ctrl+Insert (less likely to collide with browser chords), then Ctrl+C.
        send_ctrl_insert(&mut enigo)?;
        let mut changed = wait_for_clipboard_seq_change(baseline_seq, CAPTURE_TIMEOUT / 2);

        if !changed {
            release_conflicting_modifiers(&mut enigo);
            if conflicting_modifiers_down() {
                // One more short wait — critical for Chrome DevTools collision.
                let _ = wait_for_conflicting_modifiers_up(Duration::from_millis(500));
                release_conflicting_modifiers(&mut enigo);
            }
            thread::sleep(Duration::from_millis(40));
            let retry_baseline = clipboard_sequence_number();
            send_ctrl_c(&mut enigo)?;
            changed = wait_for_clipboard_seq_change(retry_baseline, CAPTURE_TIMEOUT / 2);
        }

        read_clipboard_after_copy(&mut clipboard, &marker, changed)
    })();
    let restore_result = backup.restore();
    if let Err(err) = &restore_result {
        eprintln!("[look-translate] restore clipboard failed: {err}");
    }
    match result {
        Ok(raw) => match normalize_captured_text(&raw) {
            Ok(text) => match restore_result {
                Ok(()) => Ok((text, None)),
                Err(err) => Ok((
                    text,
                    Some(format!("原剪贴板内容恢复失败：{err}")),
                )),
            },
            Err(norm_err) => match restore_result {
                Ok(()) => Err(norm_err),
                Err(err) => Err(format!(
                    "{norm_err}；原剪贴板内容恢复失败：{err}"
                )),
            },
        },
        Err(err) => match restore_result {
            Ok(()) => Err(err),
            Err(restore_err) => Err(format!(
                "{err}；原剪贴板内容恢复失败：{restore_err}"
            )),
        },
    }
}

#[cfg(windows)]
fn release_conflicting_modifiers(enigo: &mut enigo::Enigo) {
    use enigo::{Direction::Release, Key, Keyboard};

    // Do NOT release Control here: user may still hold it from the hotkey, and
    // a synthetic Control-up while physically held confuses later Ctrl+C.
    for key in [Key::LShift, Key::RShift, Key::Alt, Key::Meta] {
        let _ = enigo.key(key, Release);
    }
}

#[cfg(windows)]
fn conflicting_modifiers_down() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RMENU, VK_RSHIFT, VK_RWIN,
        VK_SHIFT,
    };

    [
        VK_SHIFT, VK_LSHIFT, VK_RSHIFT, VK_MENU, VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN,
    ]
    .iter()
    .any(|vk| unsafe { GetAsyncKeyState(vk.0 as i32) } < 0)
}

/// Wait until Shift/Alt/Win are physically up (Control may remain held).
#[cfg(windows)]
fn wait_for_conflicting_modifiers_up(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !conflicting_modifiers_down() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    !conflicting_modifiers_down()
}

#[cfg(windows)]
fn send_ctrl_key(
    enigo: &mut enigo::Enigo,
    key: enigo::Key,
    key_name: &str,
) -> Result<(), String> {
    use enigo::{
        Direction::{Click, Press, Release},
        Key, Keyboard,
    };

    enigo
        .key(Key::LControl, Press)
        .or_else(|_| enigo.key(Key::Control, Press))
        .map_err(|e| format!("模拟 Ctrl 按下失败: {e}"))?;
    thread::sleep(Duration::from_millis(10));
    let click_result = enigo.key(key, Click);
    thread::sleep(Duration::from_millis(10));
    // Release Ctrl even if the main key failed, so it cannot stay stuck.
    let release_result = enigo
        .key(Key::LControl, Release)
        .or_else(|_| enigo.key(Key::Control, Release));
    click_result.map_err(|e| format!("模拟 {key_name} 失败: {e}"))?;
    release_result.map_err(|e| format!("模拟 Ctrl 松开失败: {e}"))?;
    Ok(())
}

#[cfg(windows)]
fn send_ctrl_insert(enigo: &mut enigo::Enigo) -> Result<(), String> {
    send_ctrl_key(enigo, enigo::Key::Insert, "Insert")
}

#[cfg(windows)]
fn send_ctrl_c(enigo: &mut enigo::Enigo) -> Result<(), String> {
    // IMPORTANT: do NOT use Key::Unicode('c') — on Windows that becomes
    // KEYEVENTF_UNICODE / VK_PACKET and does not trigger Ctrl+C copy.
    send_ctrl_key(enigo, enigo::Key::C, "C")
}

#[cfg(windows)]
fn clipboard_sequence_number() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// Poll `GetClipboardSequenceNumber` only — never opens the clipboard.
#[cfg(windows)]
fn wait_for_clipboard_seq_change(baseline: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    thread::sleep(Duration::from_millis(50));
    while Instant::now() < deadline {
        let seq = clipboard_sequence_number();
        if seq != 0 && seq != baseline {
            thread::sleep(Duration::from_millis(20));
            return true;
        }
        thread::sleep(CAPTURE_POLL);
    }
    false
}

#[cfg(windows)]
fn read_clipboard_after_copy(
    clipboard: &mut arboard::Clipboard,
    marker: &str,
    seq_changed: bool,
) -> Result<String, String> {
    if !seq_changed {
        return Err(
            "取词超时：未检测到新的剪贴板内容（请确认已选中文本，且目标窗口支持 Ctrl+C；浏览器请先松开 Shift）"
                .into(),
        );
    }

    let deadline = Instant::now() + Duration::from_millis(400);
    let mut saw_marker = false;
    while Instant::now() < deadline {
        match clipboard.get_text() {
            Ok(text) if text != marker => {
                if text.trim().is_empty() {
                    thread::sleep(CAPTURE_POLL);
                    continue;
                }
                return Ok(text);
            }
            Ok(_) => {
                saw_marker = true;
            }
            Err(_) => {}
        }
        thread::sleep(CAPTURE_POLL);
    }

    if saw_marker {
        Err(
            "取词超时：未检测到新的剪贴板内容（请确认已选中文本，且目标窗口支持 Ctrl+C；浏览器请先松开 Shift）"
                .into(),
        )
    } else {
        Err("取词超时：剪贴板无响应".into())
    }
}

/// Ignore CTRL_C / CTRL_BREAK delivered to *this* process while we synthesize Ctrl+C.
#[cfg(windows)]
struct SuppressConsoleCtrlC;

#[cfg(windows)]
impl SuppressConsoleCtrlC {
    fn install() -> Self {
        unsafe {
            let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(
                Some(ignore_console_ctrl),
                true,
            );
        }
        Self
    }
}

#[cfg(windows)]
impl Drop for SuppressConsoleCtrlC {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(
                Some(ignore_console_ctrl),
                false,
            );
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn ignore_console_ctrl(ctrl_type: u32) -> windows::core::BOOL {
    use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};

    if ctrl_type == CTRL_C_EVENT || ctrl_type == CTRL_BREAK_EVENT {
        true.into()
    } else {
        false.into()
    }
}

/// Temporarily detach from the parent/debug console so Ctrl+C does not flash CMD.
#[cfg(windows)]
struct DetachConsole {
    had_console: bool,
    reattach_pid: Option<u32>,
}

#[cfg(windows)]
impl DetachConsole {
    fn detach() -> Self {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Console::{
            FreeConsole, GetConsoleProcessList, GetConsoleWindow,
        };

        let had_console = unsafe { GetConsoleWindow() != HWND::default() };
        let mut reattach_pid = None;
        if had_console {
            let mut pids = [0u32; 16];
            let count = unsafe { GetConsoleProcessList(&mut pids) } as usize;
            let own = std::process::id();
            reattach_pid = pids[..count.min(pids.len())]
                .iter()
                .copied()
                .find(|pid| *pid != own && *pid != 0);
            let _ = unsafe { FreeConsole() };
        }
        Self {
            had_console,
            reattach_pid,
        }
    }
}

#[cfg(windows)]
impl Drop for DetachConsole {
    fn drop(&mut self) {
        use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};

        if !self.had_console {
            return;
        }
        let attached = self
            .reattach_pid
            .map(|pid| unsafe { AttachConsole(pid).is_ok() })
            .unwrap_or(false);
        if !attached {
            let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
    }
}

/// Clipboard capture path used by the translate hotkey.
pub fn capture_payload() -> CapturePayload {
    match capture_selection() {
        Ok((text, warning)) => {
            CapturePayload::ok(text, "clipboard").with_warning(warning)
        }
        Err(err) => CapturePayload::fail(err, "clipboard"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_rejects_empty() {
        assert!(normalize_captured_text("").is_err());
        assert!(normalize_captured_text("   \n\t").is_err());
    }

    #[test]
    fn normalize_trims() {
        assert_eq!(normalize_captured_text("  hello  ").unwrap(), "hello");
    }

    #[test]
    fn normalize_rejects_too_long() {
        let long = "字".repeat(MAX_CAPTURE_CHARS + 1);
        assert!(normalize_captured_text(&long).is_err());
    }

    #[test]
    fn clipboard_payload_never_reports_ocr_source() {
        let ok = CapturePayload::ok("hi".into(), "clipboard");
        let fail = CapturePayload::fail("x", "clipboard");
        assert_eq!(ok.source, "clipboard");
        assert_eq!(fail.source, "clipboard");
        assert_ne!(ok.source, "ocr");
        let warning = ok.with_warning(Some("restore failed".into()));
        assert_eq!(warning.warning.as_deref(), Some("restore failed"));
    }
}
