//! Darwin extended ACLs are opaque, ordered objects, separate from xattrs.
//! Keep the native representation (including ACL-wide inheritance flags).
use std::ffi::{CString, OsStr, c_char, c_int, c_ulong, c_void};
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

unsafe extern "C" {
    fn acl_get_fd(fd: c_int) -> *mut c_void;
    fn acl_init(count: c_int) -> *mut c_void;
    fn acl_set_fd(fd: c_int, acl: *mut c_void) -> c_int;
    fn acl_free(acl: *mut c_void) -> c_int;
    fn acl_get_flagset_np(acl: *mut c_void, flags: *mut *mut c_void) -> c_int;
    fn acl_add_flag_np(flags: *mut c_void, flag: c_int) -> c_int;
    fn filesec_init() -> *mut c_void;
    fn filesec_free(sec: *mut c_void);
    fn filesec_set_property(sec: *mut c_void, property: c_int, value: *const c_void) -> c_int;
    fn mkdirx_np(path: *const c_char, sec: *mut c_void) -> c_int;
    fn fgetattrlist(
        fd: c_int,
        attrs: *mut AttrList,
        buffer: *mut c_void,
        size: usize,
        options: u32,
    ) -> c_int;
    fn getattrlistat(
        fd: c_int,
        name: *const c_char,
        attrs: *mut AttrList,
        buffer: *mut c_void,
        size: usize,
        options: c_ulong,
    ) -> c_int;
}

pub struct Acl(NonNull<c_void>);

impl Acl {
    pub fn read(fd: impl AsFd) -> io::Result<Option<Self>> {
        // The fd remains borrowed throughout the call. A successful call
        // transfers ownership of one ACL to us; ENOENT means no extended ACL.
        match NonNull::new(unsafe { acl_get_fd(fd.as_fd().as_raw_fd()) }) {
            Some(acl) => Ok(Some(Self(acl))),
            None => {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::NotFound {
                    Ok(None)
                } else {
                    Err(error)
                }
            }
        }
    }

    pub fn empty() -> io::Result<Self> {
        // acl_init creates an owned empty ACL.
        NonNull::new(unsafe { acl_init(0) })
            .map(Self)
            .ok_or_else(io::Error::last_os_error)
    }

    pub fn apply(&self, fd: impl AsFd) -> io::Result<()> {
        // acl_set_fd borrows both inputs and does not consume the ACL.
        if unsafe { acl_set_fd(fd.as_fd().as_raw_fd(), self.0.as_ptr()) } == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for Acl {
    fn drop(&mut self) {
        // This is the sole owner returned by acl_get_fd or acl_init.
        unsafe { acl_free(self.0.as_ptr()) };
    }
}

/// Unlike mkdir(0700), this prevents an inherited Darwin allow ACE from
/// granting access to the staging directory, even at the moment of creation.
pub fn mkdir_private(path: &Path) -> io::Result<()> {
    const ACL_FLAG_NO_INHERIT: c_int = 1 << 17;
    const FILESEC_MODE: c_int = 4;
    const FILESEC_ACL: c_int = 5;
    let path = CString::new(path.as_os_str().as_bytes())?;
    let acl = Acl::empty()?;
    let mode: u16 = 0o700;
    let mut flags = std::ptr::null_mut();
    // The flag set is borrowed from acl. filesec_set_property copies each
    // correctly typed value, and mkdirx_np consumes neither input.
    unsafe {
        let sec = NonNull::new(filesec_init()).ok_or_else(io::Error::last_os_error)?;
        let result = if acl_get_flagset_np(acl.0.as_ptr(), &mut flags) == -1
            || acl_add_flag_np(flags, ACL_FLAG_NO_INHERIT) == -1
            || filesec_set_property(sec.as_ptr(), FILESEC_MODE, (&raw const mode).cast()) == -1
            || filesec_set_property(sec.as_ptr(), FILESEC_ACL, (&raw const acl.0).cast()) == -1
            || mkdirx_np(path.as_ptr(), sec.as_ptr()) == -1
        {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        filesec_free(sec.as_ptr());
        result
    }
}

#[repr(C)]
struct AttrList {
    count: u16,
    reserved: u16,
    common: u32,
    volume: u32,
    directory: u32,
    file: u32,
    fork: u32,
}

/// Compare the filesystem IDs of a directory and an entry without opening the
/// entry or following a symlink. The kernel returns a length followed by fsid_t.
pub fn same_filesystem_at(dir: impl AsFd, name: &OsStr) -> io::Result<bool> {
    const ATTR_BIT_MAP_COUNT: u16 = 5;
    const ATTR_CMN_FSID: u32 = 0x0000_0004;
    const FSOPT_NOFOLLOW: c_ulong = 1;
    let name = CString::new(name.as_bytes())?;
    let fd = dir.as_fd();
    let mut attrs = AttrList {
        count: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        common: ATTR_CMN_FSID,
        volume: 0,
        directory: 0,
        file: 0,
        fork: 0,
    };
    let mut parent = [0u32; 3];
    let mut entry = [0u32; 3];
    let size = std::mem::size_of_val(&parent);
    // Both calls borrow the same open directory and write to separate
    // initialized buffers with space for the requested attribute.
    unsafe {
        if fgetattrlist(fd.as_raw_fd(), &mut attrs, parent.as_mut_ptr().cast(), size, 0) == -1
            || getattrlistat(
                fd.as_raw_fd(),
                name.as_ptr(),
                &mut attrs,
                entry.as_mut_ptr().cast(),
                size,
                FSOPT_NOFOLLOW,
            ) == -1
        {
            return Err(io::Error::last_os_error());
        }
    }
    if parent[0] as usize != size || entry[0] as usize != size {
        return Err(io::Error::other("Filesystem ID unavailable"));
    }
    Ok(parent == entry)
}
