use rustix::fs::{mkdirat, openat, renameat, unlinkat, AtFlags, Dir, Mode, OFlags};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Seek, SeekFrom};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

use super::{invalid, Access};

pub(super) struct Directory(File);

impl Directory {
    pub(super) fn at(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(invalid("relative cache directory"));
        }
        let mut parent = File::open("/")?;
        for component in path.components() {
            match component {
                Component::RootDir => continue,
                Component::Normal(name) => {
                    let flags =
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
                    let directory = match openat(&parent, name, flags, Mode::empty()) {
                        Err(Errno::NOENT) => {
                            match mkdirat(&parent, name, Mode::RWXU) {
                                Ok(_) | Err(Errno::EXIST) => (),
                                Err(error) => return Err(error.into()),
                            }
                            openat(&parent, name, flags, Mode::empty())?
                        }
                        result => result?,
                    };
                    parent = directory.into();
                }
                _ => return Err(invalid("invalid cache directory component")),
            }
        }
        Ok(Self(parent))
    }

    pub(super) fn file(&self, name: &OsStr, access: Access) -> io::Result<File> {
        let flags = match access {
            Access::Read | Access::Inspect => OFlags::RDONLY,
            Access::New => OFlags::RDWR | OFlags::CREATE | OFlags::EXCL,
            Access::Append | Access::Replace => OFlags::RDWR | OFlags::CREATE,
        };
        let mut file: File = openat(
            &self.0,
            name,
            flags | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?
        .into();
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(invalid("expected a regular file with one link"));
        }
        // Inspect the opened object before any destructive operation.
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
        let stat = rustix::fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(rustix::fs::FileType::from_raw_mode(stat.st_mode) == rustix::fs::FileType::Directory)
    }

    // Only updater-owned descendants must stay on the trusted app cache device.
    pub(super) fn ensure_child(&self, name: &OsStr) -> io::Result<Self> {
        match self.child(name) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match mkdirat(&self.0, name, Mode::RWXU) {
                    Ok(()) | Err(Errno::EXIST) => (),
                    Err(error) => return Err(error.into()),
                }
                self.child(name)
            }
            result => result,
        }
    }

    pub(super) fn child(&self, name: &OsStr) -> io::Result<Self> {
        let child: File = openat(
            &self.0,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
        if child.metadata()?.dev() != self.0.metadata()?.dev() {
            return Err(invalid("blocked mount point in updater cache"));
        }
        Ok(Self(child))
    }

    pub(super) fn remove_directory(&self, name: &OsStr) -> io::Result<()> {
        Ok(unlinkat(&self.0, name, AtFlags::REMOVEDIR)?)
    }

    pub(super) fn names(&self) -> io::Result<Vec<OsString>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(&self.0)? {
            let entry = entry?;
            let bytes = entry.file_name().to_bytes();
            if bytes != b"." && bytes != b".." {
                names.push(OsString::from_vec(bytes.to_vec()));
            }
        }
        Ok(names)
    }

    pub(super) fn rename(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        Ok(renameat(&self.0, from, &self.0, to)?)
    }

    pub(super) fn remove(&self, name: &OsStr) -> io::Result<()> {
        // unlinkat never follows the leaf (including dangling directory links).
        match unlinkat(&self.0, name, AtFlags::empty()) {
            Ok(_) | Err(Errno::NOENT) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}
