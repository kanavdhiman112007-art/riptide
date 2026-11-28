use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::{PCWSTR, w};

#[derive(Clone, Copy)]
pub enum Picker {
    Executable,
    Config,
    Folder,
}

pub fn pick(
    frame: &eframe::Frame,
    kind: Picker,
    current: Option<&Path>,
) -> Result<Option<String>, String> {
    let owner = frame
        .window_handle()
        .ok()
        .and_then(|handle| match handle.as_raw() {
            RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
            _ => None,
        });
    pick_window(owner, kind, current).map_err(|e| format!("Couldn't open the file picker. {e}"))
}

fn pick_window(
    owner: Option<HWND>,
    kind: Picker,
    current: Option<&Path>,
) -> windows::core::Result<Option<String>> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: the same thread successfully initialized COM below.
            unsafe { CoUninitialize() }
        }
    }

    // SAFETY: this runs on the UI thread and releases its COM references before
    // balancing the successful initialization at the end of the call.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let _apartment = Apartment;
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        match kind {
            Picker::Folder => dialog.SetOptions(options | FOS_PICKFOLDERS)?,
            Picker::Config => {
                dialog.SetOptions(options)?;
                dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: w!("TOML configuration"),
                    pszSpec: w!("*.toml"),
                }])?;
            }
            Picker::Executable => {
                dialog.SetOptions(options)?;
                dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                    pszName: w!("Windows executable"),
                    pszSpec: w!("*.exe"),
                }])?;
            }
        }
        if let Some(directory) = current.and_then(|p| if p.is_dir() { Some(p) } else { p.parent() })
        {
            let wide: Vec<u16> = directory.as_os_str().encode_wide().chain([0]).collect();
            if let Ok(folder) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(wide.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&folder);
            }
        }
        match dialog.Show(owner) {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            Err(error) => return Err(error),
        }
        let selected = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let path = selected.to_string();
        CoTaskMemFree(Some(selected.0.cast()));
        Ok(Some(path?))
    }
}

pub fn open_log(path: &Path) -> Result<(), String> {
    std::process::Command::new("notepad.exe")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't open the run log. {e}"))
}

pub fn show_error(message: &str) {
    let message: Vec<u16> = message.encode_utf16().chain([0]).collect();
    // SAFETY: the message and title are null-terminated and live for the call.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            w!("VIctory Launcher"),
            MB_OK | MB_ICONERROR,
        );
    }
}
