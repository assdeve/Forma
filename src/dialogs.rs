use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows::{
    core::*,
    Win32::{Foundation::HWND, System::Com::*, UI::Shell::*},
};
unsafe fn path(item: IShellItem) -> Result<PathBuf> {
    let s = item.GetDisplayName(SIGDN_FILESYSPATH)?;
    let p = PathBuf::from(OsString::from_wide(s.as_wide()));
    CoTaskMemFree(Some(s.0 as _));
    Ok(p)
}
pub unsafe fn pick(h: HWND, folder: bool, multi: bool) -> Result<Vec<PathBuf>> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    let mut flags = d.GetOptions()? | FOS_FORCEFILESYSTEM;
    if folder {
        flags |= FOS_PICKFOLDERS
    }
    if multi {
        flags |= FOS_ALLOWMULTISELECT
    }
    d.SetOptions(flags)?;
    d.SetTitle(if folder {
        w!("Выберите папки")
    } else if multi {
        w!("Выберите файлы")
    } else {
        w!("Открыть архив")
    })?;
    d.Show(h)?;
    let items = d.GetResults()?;
    (0..items.GetCount()?)
        .map(|i| path(items.GetItemAt(i)?))
        .collect()
}
pub unsafe fn save(h: HWND) -> Result<PathBuf> {
    let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
    let filters = [
        (w!("7-Zip"), w!("*.7z")),
        (w!("ZIP"), w!("*.zip")),
        (w!("RAR"), w!("*.rar")),
        (w!("TAR"), w!("*.tar")),
    ]
    .map(|(name, spec)| Common::COMDLG_FILTERSPEC {
        pszName: name,
        pszSpec: spec,
    });
    d.SetFileTypes(&filters)?;
    d.SetFileName(w!("Архив"))?;
    d.SetDefaultExtension(w!("7z"))?;
    d.SetTitle(w!("Создать архив"))?;
    d.Show(h)?;
    let index = d.GetFileTypeIndex()? as usize;
    Ok(path(d.GetResult()?)?.with_extension(
        ["7z", "zip", "rar", "tar"]
            .get(index.wrapping_sub(1))
            .unwrap_or(&"7z"),
    ))
}
