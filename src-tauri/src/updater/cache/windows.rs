use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

use super::{invalid, Access};

pub(super) struct Directory {
    pub(super) path: PathBuf,
    // Prevent renaming/replacing ancestors or modifying reparse data while using a child path.
    _ancestors: Vec<File>,
}

impl Directory {
    pub(super) fn at(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() || path.components().any(|v| matches!(v, Component::ParentDir)) {
            return Err(invalid("invalid cache directory"));
        }
        let mut ancestors = Vec::new();
        for component in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            let mut options = OpenOptions::new();
            // Query attributes only, permitting an open of the volume root as ordinary user.
            options
                .access_mode(0x80)
                .share_mode(FILE_SHARE_READ.0)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0);
            let file = match options.open(component) {
                Err(e) if e.kind() == io::ErrorKind::NotFound && !ancestors.is_empty() => {
                    match fs::create_dir(component) {
                        Ok(()) => (),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                        Err(e) => return Err(e),
                    }
                    options.open(component)?
                }
                result => result?,
            };
            let metadata = file.metadata()?;
            if !metadata.is_dir()
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            {
                return Err(invalid("blocked reparse point in updater cache directory"));
            }
            ancestors.push(file);
        }
        Ok(Self {
            path: path.to_path_buf(),
            _ancestors: ancestors,
        })
    }

    pub(super) fn file(&self, name: &OsStr, access: Access) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        match access {
            Access::Read => (),
            // Query metadata while a download writer is active. A metadata-only handle
            // cannot accidentally read bytes from a reparse target or another hard link.
            Access::Inspect => {
                options
                    .access_mode(0x80)
                    .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);
            }
            Access::New => {
                options.write(true).create_new(true);
            }
            Access::Replace | Access::Append => {
                options.write(true).create(true);
            }
        }
        let mut file = options.open(self.path.join(name))?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the borrowed file handle and initialized output buffer are valid for the call.
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
            .map_err(io::Error::other)?;
        if !file.metadata()?.is_file()
            || info.nNumberOfLinks != 1
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            return Err(invalid("expected a regular file with one link"));
        }
        match access {
            Access::Append => {
                file.seek(SeekFrom::End(0))?;
            }
            Access::Replace => file.set_len(0)?,
            _ => (),
        }
        Ok(file)
    }

    pub(super) fn is_directory(&self, name: &OsStr) -> io::Result<bool> {
        let meta = fs::symlink_metadata(self.path.join(name))?;
        Ok(meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0)
    }

    pub(super) fn child(&self, name: &OsStr) -> io::Result<Self> {
        Self::at(&self.path.join(name))
    }

    pub(super) fn remove_directory(&self, name: &OsStr) -> io::Result<()> {
        fs::remove_dir(self.path.join(name))
    }

    pub(super) fn names(&self) -> io::Result<Vec<OsString>> {
        fs::read_dir(&self.path)?
            .map(|entry| {
                let name = entry?.file_name();
                let text = name
                    .to_str()
                    .ok_or_else(|| invalid("invalid updater cache name"))?;
                let stem = text
                    .split('.')
                    .next()
                    .unwrap_or_default()
                    .trim_end_matches(' ')
                    .to_ascii_uppercase();
                if text.ends_with(['.', ' '])
                    || text.contains([':', '/', '\\'])
                    || matches!(
                        stem.as_str(),
                        "CON" | "AUX" | "NUL" | "PRN" | "CONIN$" | "CONOUT$"
                    )
                    || stem
                        .strip_prefix("COM")
                        .or_else(|| stem.strip_prefix("LPT"))
                        .is_some_and(|suffix| {
                            matches!(
                                suffix,
                                "0" | "1"
                                    | "2"
                                    | "3"
                                    | "4"
                                    | "5"
                                    | "6"
                                    | "7"
                                    | "8"
                                    | "9"
                                    | "¹"
                                    | "²"
                                    | "³"
                            )
                        })
                {
                    return Err(invalid("ambiguous updater cache entry"));
                }
                Ok(name)
            })
            .collect()
    }

    pub(super) fn rename(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        fs::rename(self.path.join(from), self.path.join(to))
    }

    pub(super) fn remove(&self, name: &OsStr) -> io::Result<()> {
        let path = self.path.join(name);
        // RemoveFile only unlinks its leaf. Directory junctions are left in place.
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(metadata) if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => {
                Err(invalid("blocked reparse point in updater cache"))
            }
            Ok(_) => fs::remove_file(path),
        }
    }
}
