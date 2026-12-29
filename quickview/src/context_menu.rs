//! Windows 右键菜单集成：写入当前用户（HKCU）的 `*\shell`，无需管理员权限。

use std::io;

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};

const SHELL_KEY: &str = r"Software\Classes\*\shell\QuickView";
pub const MENU_LABEL: &str = "用 QuickView 快速查看";

/// 在 `HKCU\Software\Classes\*\shell\QuickView` 下注册所有文件的右键菜单项。
///
/// Windows 11 中位于“显示更多选项”里；Windows 10 直接出现在一级菜单。
pub fn install() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let exe_s = exe.to_string_lossy().to_string();
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(SHELL_KEY)?;
    key.set_value("", &MENU_LABEL)?;
    key.set_value("MUIVerb", &MENU_LABEL)?;
    key.set_value("Icon", &format!("\"{exe_s}\",0"))?;
    key.set_value("MultiSelectModel", &"Document")?;
    let (cmd, _) = key.create_subkey("command")?;
    cmd.set_value("", &format!("\"{exe_s}\" \"%1\""))?;
    Ok(())
}

/// 删除注册的右键菜单项；未安装时视为成功。
pub fn uninstall() -> io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.delete_subkey_all(SHELL_KEY) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// 返回已注册的启动命令；未安装时返回 `None`。
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTOSTART_NAME: &str = "QuickView";

/// 开机常驻：把 `"exe" --resident` 写入当前用户的 Run 键（无需管理员）
pub fn install_autostart() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey(RUN_KEY)?;
    key.set_value(
        AUTOSTART_NAME,
        &format!("\"{}\" --resident", exe.to_string_lossy()),
    )
}

pub fn uninstall_autostart() -> io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE) {
        Ok(key) => match key.delete_value(AUTOSTART_NAME) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

pub fn status() -> io::Result<Option<String>> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    match hkcu.open_subkey(SHELL_KEY) {
        Ok(key) => {
            let cmd: String = key.open_subkey("command")?.get_value("")?;
            Ok(Some(cmd))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
