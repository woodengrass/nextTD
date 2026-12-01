use super::super::{Identity, changed, same_entry};
use super::fd_metadata;
use rustix::{
    fd::AsFd,
    fs::{AtFlags, Mode, OFlags, StatxFlags, statx},
    io::Errno,
};
use std::{
    ffi::OsStr,
    fs::{File, Metadata, Permissions},
    os::{fd::AsRawFd as _, unix::fs::PermissionsExt as _},
    path::{Path, PathBuf},
};

pub(in crate::actions) fn pin(path: &Path) -> Result<File, String> {
    rustix::fs::open(
        path,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(Into::into)
    .map_err(|e| e.to_string())
}

pub(in crate::actions) type ConfirmedPin = File;

pub(in crate::actions) fn confirm_pin(path: &Path) -> Result<(ConfirmedPin, Metadata), String> {
    let held = pin(path)?;
    let metadata = fd_metadata(&held)?;
    Ok((held, metadata))
}

pub(in crate::actions) fn verify_confirmation(
    held: &ConfirmedPin,
    _: &File,
    expected: &Metadata,
    path: &Path,
) -> Result<(), String> {
    if same_entry(&fd_metadata(held)?, expected) {
        Ok(())
    } else {
        Err(changed(path))
    }
}

pub(in crate::actions) fn pin_for_removal(
    path: &Path,
    _: &Metadata,
) -> Result<Option<File>, String> {
    pin(path).map(Some)
}

pub(in crate::actions) fn check_unpinned_mount(_: &File, path: &Path) -> Result<(), String> {
    Err(changed(path))
}

pub(in crate::actions) fn verify_unpinned_at(
    _: &File,
    _: &OsStr,
    _: &Metadata,
    _: u64,
    _: bool,
    path: &Path,
) -> Result<(), String> {
    Err(changed(path))
}

pub(in crate::actions) fn dir_path(dir: &File) -> Result<PathBuf, String> {
    Ok(PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())))
}

pub(crate) type MountId = u64;

pub(in crate::actions) fn mount_id(dir: &File) -> Result<MountId, String> {
    let st = statx(dir, "", AtFlags::EMPTY_PATH, StatxFlags::MNT_ID).map_err(|e| e.to_string())?;
    if st.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
        return Err("Cannot verify mount ID".into());
    }
    Ok(st.stx_mnt_id)
}

pub(in crate::actions::platform) fn is_acl_xattr(name: &[u8]) -> bool {
    name == b"system.posix_acl_access" || name == b"system.posix_acl_default"
}

pub(in crate::actions) fn check_copy_volume(_: impl AsFd) -> Result<(), String> {
    Ok(())
}

pub(in crate::actions::platform) fn copy_acl(
    meta: &Metadata,
    source: impl AsFd,
    target: impl AsFd,
    keep_group: bool,
    mut common: u32,
) -> Result<u32, String> {
    for attr in ["system.posix_acl_access", "system.posix_acl_default"] {
        if attr.ends_with("default") && !meta.is_dir() {
            continue;
        }
        match rustix::fs::fgetxattr_query(&source, attr) {
            Ok(len) => {
                let mut acl = vec![0; len];
                let n = rustix::fs::fgetxattr(&source, attr, &mut acl[..])
                    .map_err(|e| e.to_string())?;
                if !keep_group {
                    // Linux POSIX ACL xattr: version followed by (tag,perm,id) records.
                    let mut shared = 7;
                    for entry in acl[4..n].as_chunks::<8>().0 {
                        if matches!(u16::from_le_bytes([entry[0], entry[1]]), 4 | 8 | 16 | 32) {
                            shared &= entry[2];
                        }
                    }
                    if attr == "system.posix_acl_access" {
                        common &= u32::from(shared);
                    }
                    for entry in acl[4..n].as_chunks_mut::<8>().0 {
                        if matches!(u16::from_le_bytes([entry[0], entry[1]]), 4 | 8 | 16 | 32) {
                            entry[2] &= shared;
                        }
                    }
                }
                rustix::fs::fsetxattr(&target, attr, &acl[..n], rustix::fs::XattrFlags::empty())
                    .map_err(|e| e.to_string())?;
            }
            Err(Errno::NOTSUP | Errno::NODATA) => match rustix::fs::fremovexattr(&target, attr) {
                Ok(()) | Err(Errno::NOTSUP | Errno::NODATA) => (),
                Err(e) => return Err(e.to_string()),
            },
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(common)
}

pub(in crate::actions) fn copy_symlink_access(
    _: &Path,
    _: &File,
    _: &OsStr,
    _: &Metadata,
    _: Identity,
) -> Result<(), String> {
    Ok(())
}

pub(in crate::actions) fn create_staging(parent: &File) -> Result<PathBuf, String> {
    tempfile::Builder::new()
        .prefix(".tdnext-files-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in(dir_path(parent)?)
        .map(|dir| dir.keep())
        .map_err(|e| e.to_string())
}

pub(in crate::actions) fn authorize_directory_removal(_: &File, _: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
pub(in crate::actions) fn visible_path(target: &Path) -> PathBuf {
    target.canonicalize().expect("staged creation")
}
