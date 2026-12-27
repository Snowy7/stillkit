//! `IFileOpenDialog`, `IFileSaveDialog` and `MessageBoxW`, modal on the calling thread.
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileOpenDialog,
    IFileSaveDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
use windows::core::{HSTRING, PCWSTR};

use crate::dialog::{Kind, Request};

pub(crate) fn pick(title: &str, start: Option<&Path>, request: Request<'_>) -> Vec<PathBuf> {
    // SAFETY: COM calls on this thread with owned interface pointers; strings outlive the calls.
    unsafe { show(title, start, request) }.unwrap_or_else(|e| {
        // Cancelling is an error HRESULT too (ERROR_CANCELLED): nothing to report.
        log::debug!("file dialog: {e}");
        Vec::new()
    })
}

unsafe fn show(title: &str, start: Option<&Path>, request: Request<'_>) -> windows::core::Result<Vec<PathBuf>> {
    // SAFETY: (all below) the caller's contract; apartment init is idempotent per thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let owner = GetActiveWindow();
        let owner = (!owner.is_invalid()).then_some(owner);
        let folder = start.and_then(|p| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(p), None).ok());
        let path = |item: &IShellItem| -> windows::core::Result<PathBuf> {
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(name.to_string().unwrap_or_default());
            CoTaskMemFree(Some(name.0.cast()));
            Ok(path)
        };
        if let Request::Save { name } = request {
            let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetTitle(&HSTRING::from(title))?;
            dialog.SetFileName(&HSTRING::from(name))?;
            if let Some(folder) = &folder {
                dialog.SetFolder(folder)?;
            }
            dialog.Show(owner)?;
            return Ok(vec![path(&dialog.GetResult()?)?]);
        }
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        match request {
            Request::Folder => options |= FOS_PICKFOLDERS,
            Request::Files { multiple: true, .. } => options |= FOS_ALLOWMULTISELECT,
            _ => {}
        }
        dialog.SetOptions(options)?;
        if let Request::Files { kinds: kinds @ [_, ..], .. } = request {
            let kinds: Vec<_> = kinds.iter().map(filter).collect();
            let specs: Vec<_> = kinds
                .iter()
                .map(|(name, spec)| COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(spec.as_ptr()) })
                .collect();
            dialog.SetFileTypes(&specs)?;
        }
        dialog.SetTitle(&HSTRING::from(title))?;
        if let Some(folder) = &folder {
            dialog.SetFolder(folder)?;
        }
        dialog.Show(owner)?;
        let items = dialog.GetResults()?;
        (0..items.GetCount()?).map(|i| path(&items.GetItemAt(i)?)).collect()
    }
}

/// A kind's label, which says the patterns as Windows' own do, and its patterns.
fn filter(kind: &Kind<'_>) -> (HSTRING, HSTRING) {
    let patterns: Vec<String> = kind.endings.iter().map(|ending| format!("*.{ending}")).collect();
    let patterns = if patterns.is_empty() { "*.*".to_owned() } else { patterns.join(";") };
    (HSTRING::from(format!("{} ({patterns})", kind.name)), HSTRING::from(patterns))
}

pub(crate) fn alert(title: &str, message: &str) {
    // SAFETY: a message box with owned, nul-terminated strings that outlive the call.
    unsafe {
        let owner = GetActiveWindow();
        MessageBoxW(Some(owner), &HSTRING::from(message), &HSTRING::from(title), MB_OK | MB_ICONERROR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_say_their_patterns() {
        let read = |name, endings| {
            let (label, spec) = filter(&Kind { name, endings });
            (label.to_string(), spec.to_string())
        };
        assert_eq!(read("Pictures", &["png", "jpg"]), ("Pictures (*.png;*.jpg)".into(), "*.png;*.jpg".into()));
        assert_eq!(read("All files", &[]), ("All files (*.*)".into(), "*.*".into()));
    }
}
