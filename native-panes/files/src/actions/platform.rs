//! Filesystem primitives shared by the copy, move and delete sequences.

#[cfg(target_os = "macos")]
#[path = "platform/darwin.rs"]
mod imp;
#[cfg(target_os = "linux")]
#[path = "platform/linux.rs"]
mod imp;

#[cfg(test)]
pub(super) use imp::visible_path;
pub(super) use imp::{
    ConfirmedPin, MountId, authorize_directory_removal, check_copy_volume, check_unpinned_mount,
    confirm_pin, copy_symlink_access, create_staging, dir_path, mount_id, pin, pin_for_removal,
    verify_confirmation, verify_unpinned_at,
};
use imp::{copy_acl, is_acl_xattr};

use super::{NAME_ERROR, already_exists, display_name};
use rustix::{
    fs::{Access, Mode, OFlags},
    io::Errno,
};
use std::{
    fs::{File, Metadata},
    os::unix::fs::MetadataExt as _,
    path::Path,
};

pub(super) fn fd_metadata(fd: &File) -> Result<Metadata, String> {
    fd.metadata().map_err(|e| e.to_string())
}

const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) fn open_dir_nofollow(path: &Path) -> Result<rustix::fd::OwnedFd, String> {
    rustix::fs::open(path, DIRECTORY_FLAGS, Mode::empty()).map_err(|e| e.to_string())
}

/// Best-effort xattrs, excluding anything handled by the platform ACL code.
fn copy_xattrs_fd(source: impl rustix::fd::AsFd, target: impl rustix::fd::AsFd) {
    let list_len = match rustix::fs::flistxattr_query(&source) {
        Ok(len) => len,
        Err(_) => return,
    };
    if list_len == 0 {
        return;
    }
    let mut list = Vec::with_capacity(list_len.saturating_add(1));
    if rustix::fs::flistxattr(&source, rustix::buffer::spare_capacity(&mut list)).is_err() {
        return;
    }
    for name in list.split(|byte| *byte == 0) {
        if name.is_empty() || is_acl_xattr(name) {
            continue;
        }
        let value_len = match rustix::fs::fgetxattr_query(&source, name) {
            Ok(len) => len,
            Err(_) => continue,
        };
        let mut value = Vec::with_capacity(value_len.saturating_add(1));
        if rustix::fs::fgetxattr(&source, name, rustix::buffer::spare_capacity(&mut value)).is_err()
        {
            continue;
        }
        let _ = rustix::fs::fsetxattr(&target, name, &value, rustix::fs::XattrFlags::empty());
    }
}

#[cfg(test)]
thread_local! {pub(crate) static TEST_SOURCE_GROUP:std::cell::Cell<Option<u32>>=const {std::cell::Cell::new(None)};}

pub(super) fn copy_access(
    meta: &Metadata,
    source: impl rustix::fd::AsFd,
    target: impl rustix::fd::AsFd,
) -> Result<Mode, String> {
    check_copy_volume(&source)?;
    let group = meta.gid();
    #[cfg(test)]
    let group = TEST_SOURCE_GROUP.get().unwrap_or(group);
    let keep_group = rustix::fs::fstat(&target)
        .map_err(|e| e.to_string())?
        .st_gid
        == group
        || rustix::fs::fchown(&target, None, Some(rustix::fs::Gid::from_raw(group))).is_ok();
    let common = (meta.mode() >> 3) & meta.mode() & 7;
    copy_xattrs_fd(&source, &target);
    let common = copy_acl(meta, &source, &target, keep_group, common)?;
    Ok(Mode::from_bits_truncate(
        (if keep_group {
            meta.mode() & 0o1777
        } else {
            (meta.mode() & 0o1700) | (common << 3) | common
        }) as _,
    ))
}

pub(super) fn remove_error(path: &Path, error: impl std::fmt::Display) -> String {
    format!("Cannot remove {}: {error}", crate::data::single_line(path))
}

pub(super) fn authorize_removal(
    parent: &File,
    path: &Path,
    expected: &Metadata,
) -> Result<(), String> {
    // Descending first could empty a directory whose own name cannot be removed.
    rustix::fs::accessat(
        parent,
        ".",
        Access::WRITE_OK | Access::EXEC_OK,
        rustix::fs::AtFlags::EACCESS,
    )
    .map_err(|e| remove_error(path, e))?;
    let parent_meta = fd_metadata(parent)?;
    if Mode::from_bits_retain(parent_meta.mode() as _).contains(Mode::SVTX) {
        let uid = rustix::process::geteuid().as_raw();
        if uid != expected.uid() && uid != parent_meta.uid() {
            return Err(remove_error(path, "sticky directory"));
        }
    }
    Ok(())
}

pub(super) fn create_private_dir_at(parent: &File, target: &Path) -> Result<File, String> {
    let name = target.file_name().ok_or(NAME_ERROR)?;
    rustix::fs::mkdirat(parent, name, Mode::RWXU).map_err(|e| creation_error(target, e))?;
    rustix::fs::openat(parent, name, DIRECTORY_FLAGS, Mode::empty())
        .map(Into::into)
        .map_err(|e| e.to_string())
}

pub(crate) fn create_private_file(target: &Path) -> Result<File, String> {
    rustix::fs::open(
        target,
        OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY,
        Mode::from_bits_truncate(0o600),
    )
    .map(Into::into)
    .map_err(|e| creation_error(target, e))
}

fn creation_error(target: &Path, error: Errno) -> String {
    if error == Errno::EXIST {
        already_exists(&display_name(target))
    } else {
        error.to_string()
    }
}
