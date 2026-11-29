use super::super::{Identity, NAME_ERROR, changed, mount, parent_dir, same_entry};
use super::{copy_access, fd_metadata, open_dir_nofollow, remove_error};
use rustix::{
    fd::AsFd,
    fs::{Access, AtFlags, Mode, OFlags},
    io::Errno,
};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    os::{
        macos::fs::MetadataExt as _,
        unix::fs::{FileTypeExt as _, MetadataExt as _},
    },
    path::{Path, PathBuf},
};

pub(in crate::actions) fn pin(path: &Path) -> Result<File, String> {
    open_pin(path).map_err(|e| e.to_string())
}

fn open_pin(path: &Path) -> Result<File, Errno> {
    rustix::fs::open(
        path,
        OFlags::from_bits_retain(libc::O_EVTONLY as _)
            | OFlags::SYMLINK
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(Into::into)
}

pub(in crate::actions) enum ConfirmedPin {
    Inode(File),
    Parent(File),
}

pub(in crate::actions) fn confirm_pin(path: &Path) -> Result<(ConfirmedPin, Metadata), String> {
    match open_pin(path) {
        Ok(held) => {
            let metadata = fd_metadata(&held)?;
            Ok((ConfirmedPin::Inode(held), metadata))
        }
        Err(error) => {
            let parent = parent_dir(path)?;
            let name = path.file_name().ok_or(NAME_ERROR)?;
            let metadata = std::fs::symlink_metadata(dir_path(&parent)?.join(name))
                .map_err(|e| e.to_string())?;
            if !can_remove_without_pin(error, &metadata) {
                return Err(error.to_string());
            }
            check_unpinned_mount(&parent, path)?;
            verify_unpinned_at(&parent, name, &metadata, metadata.nlink(), false, path)?;
            Ok((ConfirmedPin::Parent(parent), metadata))
        }
    }
}

pub(in crate::actions) fn verify_confirmation(
    held: &ConfirmedPin,
    parent: &File,
    expected: &Metadata,
    path: &Path,
) -> Result<(), String> {
    let same = match held {
        ConfirmedPin::Inode(held) => same_entry(&fd_metadata(held)?, expected),
        ConfirmedPin::Parent(held) => {
            Identity::from(&fd_metadata(held)?) == Identity::from(&fd_metadata(parent)?)
                && mount(held)? == mount(parent)?
        }
    };
    if same { Ok(()) } else { Err(changed(path)) }
}

fn can_remove_without_pin(error: Errno, metadata: &Metadata) -> bool {
    (error == Errno::ACCESS && metadata.is_file())
        || (matches!(error, Errno::OPNOTSUPP | Errno::NOTSUP) && metadata.file_type().is_socket())
}

pub(in crate::actions) fn pin_for_removal(
    path: &Path,
    metadata: &Metadata,
) -> Result<Option<File>, String> {
    match open_pin(path) {
        Ok(held) => Ok(Some(held)),
        Err(error) if can_remove_without_pin(error, metadata) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

pub(in crate::actions) fn check_unpinned_mount(parent: &File, path: &Path) -> Result<(), String> {
    let name = path.file_name().ok_or(NAME_ERROR)?;
    if tdnext_darwin_acl::same_filesystem_at(parent, name)
        .map_err(|e| format!("Cannot verify mount ID: {e}"))?
    {
        Ok(())
    } else {
        Err(super::super::mount_point(path))
    }
}

// See native-panes/files/darwin-copy-metadata.adr.md for the vnode and race limits.
pub(in crate::actions) fn verify_unpinned_at(
    parent: &File,
    name: &OsStr,
    expected: &Metadata,
    expected_links: u64,
    ctime_changed: bool,
    path: &Path,
) -> Result<(), String> {
    let st =
        rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|e| e.to_string())?;
    if st.st_dev as u64 != expected.dev()
        || st.st_ino != expected.ino()
        || u32::from(st.st_mode) != expected.mode()
        || st.st_size as u64 != expected.len()
        || u64::from(st.st_nlink) != expected_links
        || (st.st_birthtime, st.st_birthtime_nsec)
            != (expected.st_birthtime(), expected.st_birthtime_nsec())
        || (st.st_mtime, st.st_mtime_nsec) != (expected.mtime(), expected.mtime_nsec())
        || (!ctime_changed
            && (st.st_ctime, st.st_ctime_nsec) != (expected.ctime(), expected.ctime_nsec()))
    {
        return Err(changed(path));
    }
    Ok(())
}

pub(in crate::actions) fn dir_path(dir: &File) -> Result<PathBuf, String> {
    // volfs addresses the live inode, even after a parent is renamed. Never
    // substitute F_GETPATH: reopening that pathname can select a replacement.
    let m = fd_metadata(dir)?;
    let path = PathBuf::from(format!("/.vol/{}/{}", m.dev() as u32, m.ino()));
    let resolved: File = open_dir_nofollow(&path)
        .map_err(|e| format!("Cannot address pinned directory by volume and inode: {e}"))?
        .into();
    if Identity::from(&fd_metadata(&resolved)?) != Identity::from(&m)
        || mount_id(&resolved)? != mount_id(dir)?
    {
        return Err("Volume and inode do not resolve to the pinned directory".into());
    }
    Ok(path)
}

pub(crate) type MountId = libc::fsid_t;

pub(in crate::actions) fn mount_id(dir: &File) -> Result<MountId, String> {
    rustix::fs::fstatfs(dir)
        .map(|st| st.f_fsid)
        .map_err(|e| format!("Cannot verify mount ID: {e}"))
}

pub(in crate::actions::platform) fn is_acl_xattr(_: &[u8]) -> bool {
    false
}

pub(in crate::actions) fn check_copy_volume(fd: impl AsFd) -> Result<(), String> {
    let fs = rustix::fs::fstatfs(fd).map_err(|e| e.to_string())?;
    if fs.f_flags & libc::MNT_IGNORE_OWNERSHIP as u32 != 0 {
        return Err("Cannot preserve permissions on a volume that ignores ownership".into());
    }
    Ok(())
}

pub(in crate::actions::platform) fn copy_acl(
    _: &Metadata,
    source: impl AsFd,
    target: impl AsFd,
    keep_group: bool,
    common: u32,
) -> Result<u32, String> {
    use tdnext_darwin_acl::Acl;
    let acl = Acl::read(source).map_err(|e| format!("Cannot read source ACL: {e}"))?;
    let acl = match acl {
        Some(_) if !keep_group => {
            return Err("Cannot preserve ACL with a different owning group".into());
        }
        Some(acl) => acl,
        None => Acl::empty().map_err(|e| e.to_string())?,
    };
    acl.apply(target)
        .map_err(|e| format!("Cannot preserve ACL: {e}"))?;
    Ok(common)
}

pub(in crate::actions) fn copy_symlink_access(
    source: &Path,
    parent: &File,
    name: &OsStr,
    metadata: &Metadata,
    created: Identity,
) -> Result<(), String> {
    let incoming = pin(source)?;
    let outgoing = pin(&dir_path(parent)?.join(name))?;
    if !same_entry(metadata, &fd_metadata(&incoming)?) {
        return Err(changed(source));
    }
    if created.2 != libc::S_IFLNK || Identity::from(&fd_metadata(&outgoing)?) != created {
        return Err("Staging symlink replaced".into());
    }
    let mode = copy_access(metadata, incoming, &outgoing)?;
    rustix::fs::fchmod(outgoing, mode).map_err(|e| e.to_string())
}

pub(in crate::actions) fn create_staging(parent: &File) -> Result<PathBuf, String> {
    tempfile::Builder::new()
        .prefix(".tdnext-files-")
        .disable_cleanup(true)
        .make_in(dir_path(parent)?, tdnext_darwin_acl::mkdir_private)
        .map(|dir| dir.path().to_owned())
        .map_err(|e| format!("Cannot create private staging directory: {e}"))
}

pub(in crate::actions) fn authorize_directory_removal(
    parent: &File,
    path: &Path,
) -> Result<(), String> {
    // ACLs can deny deleting this directory even when its parent is writable.
    rustix::fs::accessat(
        parent,
        path.file_name().ok_or(NAME_ERROR)?,
        Access::from_bits_retain(1 << 12), // _DELETE_OK, sys/unistd.h
        AtFlags::EACCESS,
    )
    .map_err(|e| remove_error(path, e))
}

#[cfg(test)]
pub(in crate::actions) fn visible_path(target: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    PathBuf::from(OsStr::from_bytes(
        rustix::fs::getpath(pin(target).expect("staged creation"))
            .expect("visible path of staged creation")
            .as_bytes(),
    ))
}
