use std::{os::windows::ffi::OsStrExt, path::Path, ptr};
use windows::{
    core::PCWSTR,
    Win32::Storage::FileSystem::{
        GetFileVersionInfoExW, GetFileVersionInfoSizeExW, VerQueryValueW,
        GET_FILE_VERSION_INFO_FLAGS,
    },
};

pub(super) fn verify_version_resource(path: &Path, expected_version: &str) -> Result<(), String> {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let filename = PCWSTR(path.as_ptr());
    // Read the installer's resource without requesting localized MUI strings.
    let flags = GET_FILE_VERSION_INFO_FLAGS(0);
    let size = unsafe { GetFileVersionInfoSizeExW(flags, filename, ptr::null_mut()) };
    if size == 0 || size > 16 * 1024 * 1024 {
        return Err("Missing or oversized installer version resource".into());
    }
    let mut resource = vec![0u32; (size as usize).div_ceil(4)];
    unsafe { GetFileVersionInfoExW(flags, filename, None, size, resource.as_mut_ptr().cast()) }
        .map_err(|error| format!("Cannot read installer version resource: {error}"))?;
    let (translations, length) = query(&resource, r"\VarFileInfo\Translation")?;
    if !(4..=256).contains(&length) || length % 4 != 0 {
        return Err("Invalid installer version resource translations".into());
    }
    for pair in units(&resource, translations, length / 2)?.chunks_exact(2) {
        let field = |name| {
            let key = format!(r"\StringFileInfo\{:04x}{:04x}\{name}", pair[0], pair[1]);
            let (start, length) = query(&resource, &key)?;
            let text = units(&resource, start, length)?;
            let text = text
                .strip_suffix(&[0])
                .ok_or("Unterminated version field")?;
            String::from_utf16(text).map_err(|_| "Invalid installer version field".to_string())
        };
        super::check_windows_identity(
            &field("ProductName")?,
            &field("ProductVersion")?,
            &field("FileVersion")?,
            expected_version,
        )?;
    }
    Ok(())
}

fn query(resource: &[u32], key: &str) -> Result<(*const u16, usize), String> {
    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let mut value = ptr::null_mut();
    let mut length = 0;
    let found = unsafe {
        VerQueryValueW(
            resource.as_ptr().cast(),
            PCWSTR(key.as_ptr()),
            &mut value,
            &mut length,
        )
    };
    if !found.as_bool() || value.is_null() || length == 0 {
        return Err("Missing installer version field".into());
    }
    Ok((value.cast(), length as usize))
}

fn units(resource: &[u32], start: *const u16, length: usize) -> Result<&[u16], String> {
    let bounds = resource.as_ptr_range();
    let offset = start as usize;
    if !start.is_aligned()
        || offset < bounds.start as usize
        || offset > bounds.end as usize
        || length > (bounds.end as usize - offset) / 2
    {
        return Err("Invalid installer version field bounds".into());
    }
    // VerQueryValueW returns a pointer into the owned, aligned resource buffer.
    Ok(unsafe { std::slice::from_raw_parts(start, length) })
}
