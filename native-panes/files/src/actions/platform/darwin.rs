use super::super::{Identity, NAME_ERROR, changed, same_entry};
use super::{copy_access, fd_metadata, open_dir_nofollow, remove_error};
use rustix::{
    fd::AsFd,
    fs::{Access, AtFlags, Mode, OFlags},
};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

pub(in crate::actions) fn pin(path: &Path) -> Result<File, String> {
    rustix::fs::open(
        path,
        OFlags::from_bits_retain(libc::O_EVTONLY as _)
            | OFlags::SYMLINK
            | OFlags::NONBLOCK
            | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(Into::into)
    .map_err(|e| e.to_string())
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
