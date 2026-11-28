//! Darwin extended ACLs are opaque, ordered objects, separate from xattrs.
//! Keep the native representation (including ACL-wide inheritance flags).
use std::ffi::{CString, c_char, c_int, c_void};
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
