//! 资源管理器“空格预览”（类比 QuickLook）：
//! - 全局低级键盘钩子：在资源管理器窗口前台时监听空格键（只记录标志，回调内不做重活）；
//! - 通过 ShellWindows / IFolderView2 读取资源管理器当前选中的文件；
//! - 通过 inbox 文件 + 单实例互斥体，把“再次启动时传入的文件”转交给已运行的实例；
//! - 通过全局 `PENDING` 把待显示的路径交给 QuickView 的 UI 线程。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::core::BOOL;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, IServiceProvider,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VT_I4};
use windows::Win32::UI::Shell::{
    IFolderView2, IShellBrowser, IShellItemArray, IShellView, IShellWindows, SID_STopLevelBrowser,
    SIGDN_FILESYSPATH, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, EnumWindows, GA_ROOT, GetAncestor, GetClassNameW,
    GetForegroundWindow, GetWindowThreadProcessId, KBDLLHOOKSTRUCT, MSG, PeekMessageW,
    PostMessageW, SW_SHOWNORMAL, SetForegroundWindow, SetWindowsHookExW, ShowWindow,
    TranslateMessage, WH_KEYBOARD_LL, WM_KEYDOWN, WM_PAINT, WM_SYSKEYDOWN,
};
use windows::core::{Interface, w};

const VK_SPACE: u32 = 0x20;
/// 仅当“空格预览”由资源管理器触发时为 true；inbox 转交的请求为 false（总是打开并前置）
static PENDING: Mutex<Option<(PathBuf, bool)>> = Mutex::new(None);
static SPACE_HIT: AtomicBool = AtomicBool::new(false);
static FOREGROUND: AtomicIsize = AtomicIsize::new(0);

/// 取出待打开请求（路径, 是否切换语义）。由 UI 线程每帧调用。
pub fn take_pending() -> Option<(PathBuf, bool)> {
    PENDING.lock().ok().and_then(|mut g| g.take())
}

fn state_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("quickview"))
}

fn inbox_path() -> Option<PathBuf> {
    state_dir().map(|d| d.join("inbox.txt"))
}

/// 单实例互斥体：返回 true 表示已有 QuickView 在运行（当前进程应立即退出）。
pub fn already_running() -> bool {
    unsafe {
        match CreateMutexW(None, false, w!("Local\\QuickView.SingleInstance")) {
            Ok(h) => {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    let _ = CloseHandle(h);
                    true
                } else {
                    // 互斥体句柄保持到进程结束（不关闭；HANDLE 是 Copy 类型，丢弃值不会关闭句柄）
                    let _ = h;
                    false
                }
            }
            Err(_) => false,
        }
    }
}

/// 把路径写入 inbox 交给已运行的实例（原子替换写入）。
pub fn notify_existing(path: Option<&Path>) {
    let Some(path) = path else { return };
    let Some(inbox) = inbox_path() else { return };
    if let Some(dir) = inbox.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = inbox.with_file_name("inbox.tmp");
    if std::fs::write(&tmp, path.to_string_lossy().as_bytes()).is_ok() {
        let _ = std::fs::rename(&tmp, &inbox);
    }
}

/// 启动后台监听线程（全局空格钩子 + inbox 轮询）。
pub fn spawn() {
    let _ = std::thread::Builder::new()
        .name("qv-explorer-watch".into())
        .spawn(watch_thread);
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && (wparam.0 == WM_KEYDOWN as usize || wparam.0 == WM_SYSKEYDOWN as usize) {
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if kb.vkCode == VK_SPACE {
            FOREGROUND.store(unsafe { GetForegroundWindow() }.0 as isize, Ordering::SeqCst);
            SPACE_HIT.store(true, Ordering::SeqCst);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn dbg(msg: &str) {
    if std::env::var_os("QV_WATCH_LOG").is_none() {
        return;
    }
    if let Some(d) = state_dir() {
        let _ = std::fs::create_dir_all(&d);
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(d.join("watch.log"))
        {
            let _ = writeln!(f, "{msg}");
        }
    }
}

fn watch_thread() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hmod = GetModuleHandleW(None)
            .ok()
            .map(|h| windows::Win32::Foundation::HINSTANCE(h.0));
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), hmod, 0);
        match &hook {
            Ok(_) => dbg("hook installed"),
            Err(e) => dbg(&format!("hook install failed: {e:?}")),
        };
        let _hook = hook.ok();
        let pid = GetCurrentProcessId();
        let mut shell_windows: Option<IShellWindows> = None;
        let mut last_inbox_check = Instant::now() - Duration::from_secs(1);
        let mut last_inbox_stamp: Option<(u64, std::time::SystemTime)> = None;
        let mut msg = MSG::default();
        loop {
            // 抽干线程消息队列，低级键盘钩子回调才会被调用
            while PeekMessageW(&mut msg, None, 0, 0, windows::Win32::UI::WindowsAndMessaging::PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // 1) 资源管理器前台按空格
            if SPACE_HIT.swap(false, Ordering::SeqCst) {
                let fg = HWND(FOREGROUND.load(Ordering::SeqCst) as *mut core::ffi::c_void);
                let cls = window_class(fg);
                dbg(&format!("space hit, fg class={cls}"));
                if is_explorer_window(fg) {
                    match explorer_selected_file(&mut shell_windows, fg) {
                        Some(path) => {
                            dbg(&format!("selection: {}", path.display()));
                            deliver(pid, path, true);
                        }
                        None => dbg("no single file selection"),
                    }
                }
            }
            // 2) 单实例 inbox（右键菜单 / 再次启动 exe / --resident 里的路径转交）
            if last_inbox_check.elapsed() >= Duration::from_millis(120) {
                last_inbox_check = Instant::now();
                if let Some(path) = poll_inbox(&mut last_inbox_stamp) {
                    deliver(pid, path, false);
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn poll_inbox(stamp: &mut Option<(u64, std::time::SystemTime)>) -> Option<PathBuf> {
    let inbox = inbox_path()?;
    let meta = std::fs::metadata(&inbox).ok()?;
    let cur = Some((meta.len(), meta.modified().ok()?));
    if &cur == stamp {
        return None;
    }
    *stamp = cur;
    let text = std::fs::read_to_string(&inbox).ok()?;
    let _ = std::fs::remove_file(&inbox);
    let p = PathBuf::from(text.trim());
    if p.as_os_str().is_empty() {
        None
    } else {
        Some(p)
    }
}

fn deliver(pid: u32, path: PathBuf, toggle: bool) {
    if let Ok(mut g) = PENDING.lock() {
        *g = Some((path, toggle));
    }
    let found = find_our_window(pid);
    dbg(&format!("deliver toggle={toggle} hwnd={found:?}"));
    if let Some(hwnd) = found {
        unsafe {
            // 常驻模式下窗口此时可能是隐藏的：直接显示并前置，触发一次重绘让 UI 线程取走 pending
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
            let _ = PostMessageW(Some(hwnd), 0x8001, WPARAM(0), LPARAM(0));
            // 窗口已空闲时仅投递未知消息不会触发重绘，补一个 WM_PAINT 让 egui 立即跑一帧
            let _ = PostMessageW(Some(hwnd), WM_PAINT, WPARAM(0), LPARAM(0));
        }
    }
}

fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn is_explorer_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    matches!(window_class(hwnd).as_str(), "CabinetWClass" | "ExploreWClass")
}

struct FindState {
    pid: u32,
    hwnd: Option<HWND>,
}

unsafe extern "system" fn find_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let st = unsafe { &mut *(lparam.0 as *mut FindState) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == st.pid && window_class(hwnd) == "Window Class" {
        st.hwnd = Some(hwnd);
        return BOOL(0);
    }
    BOOL(1)
}

fn find_our_window(pid: u32) -> Option<HWND> {
    let mut st = FindState { pid, hwnd: None };
    unsafe {
        let _ = EnumWindows(Some(find_proc), LPARAM(&mut st as *mut FindState as isize));
    }
    st.hwnd
}

/// 构造一个 VT_I4 的 VARIANT（用于 FindWindowSW 指定目标资源管理器窗口的 HWND）
fn variant_i32(v: i32) -> VARIANT {
    let mut inner = VARIANT_0_0::default();
    inner.vt = VT_I4;
    inner.Anonymous.lVal = v;
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: core::mem::ManuallyDrop::new(inner),
        },
    }
}

/// 读取指定资源管理器窗口（fg）当前选中的文件（仅单选且为文件时返回）。
/// 遍历 IShellWindows 中的每个壳窗口，用 IOleWindow::GetWindow 匹配前台 HWND。
fn explorer_selected_file(cache: &mut Option<IShellWindows>, fg: HWND) -> Option<PathBuf> {
    unsafe {
        if cache.is_none() {
            *cache = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok();
        }
        let sw = cache.as_ref()?;
        let count = match sw.Count() {
            Ok(c) => c,
            Err(e) => {
                dbg(&format!("ShellWindows.Count fail: {e:?}"));
                *cache = None;
                return None;
            }
        };
        dbg(&format!("shell windows count={count} fg={:?}", fg.0));
        for i in 0..count {
            let var = variant_i32(i);
            let disp = match sw.Item(&var) {
                Ok(d) => d,
                Err(e) => {
                    dbg(&format!("item {i} fail {e:?}"));
                    continue;
                }
            };
            let sp = match disp.cast::<IServiceProvider>() {
                Ok(s) => s,
                Err(e) => {
                    dbg(&format!("item {i} cast sp fail {e:?}"));
                    continue;
                }
            };
            let sb = match sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) {
                Ok(b) => b,
                Err(e) => {
                    dbg(&format!("item {i} QS sb fail {e:?}"));
                    continue;
                }
            };
            let tab_hwnd = sb
                .cast::<windows::Win32::System::Ole::IOleWindow>()
                .ok()
                .and_then(|ow| ow.GetWindow().ok());
            // IShellBrowser::GetWindow 返回的是 ShellTabWindowClass 子窗口，需取顶层 CabinetWClass 窗口比较
            let top = match tab_hwnd {
                Some(h) if !h.0.is_null() => GetAncestor(h, GA_ROOT),
                _ => {
                    dbg(&format!("item {i} no tab hwnd"));
                    continue;
                }
            };
            dbg(&format!("item {i} top={top:?}"));
            if top != fg {
                continue;
            }
            let view: IShellView = match sb.QueryActiveShellView() {
                Ok(v) => v,
                Err(e) => {
                    dbg(&format!("QueryActiveShellView fail: {e:?}"));
                    return None;
                }
            };
            let fv: IFolderView2 = match view.cast() {
                Ok(v) => v,
                Err(e) => {
                    dbg(&format!("cast IFolderView2 fail: {e:?}"));
                    return None;
                }
            };
            let arr: IShellItemArray = match fv.GetSelection(false) {
                Ok(a) => a,
                Err(e) => {
                    dbg(&format!("GetSelection fail: {e:?}"));
                    return None;
                }
            };
            let cnt = arr.GetCount().ok()?;
            dbg(&format!("window {i}: selection count {cnt}"));
            if cnt != 1 {
                return None;
            }
            let item = arr.GetItemAt(0).ok()?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let s = name.to_string().ok();
            let _ = CoTaskMemFree(Some(name.0 as *const core::ffi::c_void));
            let p = PathBuf::from(s?);
            return match std::fs::metadata(&p) {
                Ok(m) if m.is_file() => Some(p),
                _ => None,
            };
        }
        None
    }
}
