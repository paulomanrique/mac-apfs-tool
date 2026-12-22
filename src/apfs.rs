use crate::msg::{Msg, err};
use std::ffi::CString;
use std::fmt;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::macos::fs::MetadataExt as MacMetadataExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) dev: u64,
    pub(crate) ino: u64,
    pub(crate) size: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}

impl Stamp {
    // A swap updates the change time and nothing else.
    pub(crate) fn same_but_renamed(&self, other: &Self) -> bool {
        Self {
            changed: other.changed,
            ..*self
        } == *other
    }
}

impl From<&Metadata> for Stamp {
    fn from(m: &Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            changed: (m.ctime(), m.ctime_nsec()),
            modified: (m.mtime(), m.mtime_nsec()),
        }
    }
}

pub fn dataless(meta: &Metadata) -> bool {
    const SF_DATALESS: u32 = 0x40000000;
    meta.st_flags() & SF_DATALESS != 0
}

/// The path no longer names a local regular file. Callers recognize it by
/// downcasting the `io::Error`, so a read-only scan can tell it apart from
/// other failures.
#[derive(Debug)]
pub struct NotLocalFile(pub PathBuf);

impl fmt::Display for NotLocalFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = Msg::NotLocalFile {
            path: self.0.clone(),
        };
        write!(f, "{message}")
    }
}

impl std::error::Error for NotLocalFile {}

pub fn open(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || dataless(&meta) {
        return Err(io::Error::other(NotLocalFile(path.to_owned())));
    }
    Ok(file)
}

pub fn stream(file: &File) -> io::Result<u64> {
    let mut attrs = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: libc::ATTR_CMNEXT_CLONEID,
    };
    // getattrlist(2) packs a 4-byte result length followed by the unaligned ID.
    let mut out = [0u8; 12];
    // SAFETY: both buffers are live and sized for the specified attribute.
    let rc = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&raw mut attrs).cast(),
            out.as_mut_ptr().cast(),
            out.len(),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let id = u64::from_ne_bytes(out[4..].try_into().unwrap());
    if u32::from_ne_bytes(out[..4].try_into().unwrap()) != 12 || id == 0 {
        return Err(err(Msg::CloneIdsUnavailable));
    }
    Ok(id)
}

// macOS tags files with the provenance of the application that wrote them, and
// tags a clone with the application that runs this tool, whatever its source
// carries. The value says nothing about the file, so callers must not compare
// it. Any other extended attribute makes the file ineligible (None).
pub fn safe_attrs(file: &File) -> io::Result<Option<Vec<u8>>> {
    let name = c"com.apple.provenance";
    let mut names = [0u8; 64];
    // SAFETY: flistxattr writes at most names.len() bytes to the supplied buffer.
    let n =
        unsafe { libc::flistxattr(file.as_raw_fd(), names.as_mut_ptr().cast(), names.len(), 0) };
    if n == 0 {
        return Ok(Some(Vec::new()));
    }
    if n < 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::ERANGE) {
            Ok(None)
        } else {
            Err(e)
        };
    }
    if &names[..n as usize] != name.to_bytes_with_nul() {
        return Ok(None);
    }
    let mut value = [0u8; 128];
    // SAFETY: name is NUL terminated and the output buffer matches its size.
    let n = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            value.len(),
            0,
            0,
        )
    };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((n > 0).then(|| value[..n as usize].to_vec()))
}

pub fn clone_to(src: &File, dst: &Path) -> io::Result<()> {
    let name = CString::new(dst.as_os_str().as_bytes())?;
    const CLONE_NOOWNERCOPY: u32 = 2;
    // SAFETY: the source is held open, and the destination is a live C string.
    // The syscall requires a new name. No source ACL or ownership is requested.
    let rc = unsafe {
        libc::fclonefileat(
            src.as_raw_fd(),
            libc::AT_FDCWD,
            name.as_ptr(),
            CLONE_NOOWNERCOPY,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn publish(src: &Path, dst: &Path) -> io::Result<()> {
    let from = CString::new(src.as_os_str().as_bytes())?;
    let to = CString::new(dst.as_os_str().as_bytes())?;
    // SAFETY: both NUL-terminated path buffers live across the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// The hash of the content of both files, None if they differ.
pub fn equal(mut a: &File, mut b: &File) -> io::Result<Option<blake3::Hash>> {
    let mut hasher = blake3::Hasher::new();
    let mut left = [0u8; 32768];
    let mut right = [0u8; 32768];
    loop {
        let n = a.read(&mut left)?;
        if n == 0 {
            return Ok((b.read(&mut right[..1])? == 0).then(|| hasher.finalize()));
        }
        b.read_exact(&mut right[..n])?;
        if left[..n] != right[..n] {
            return Ok(None);
        }
        hasher.update(&left[..n]);
    }
}

pub fn has_acl(file: &File) -> io::Result<bool> {
    use std::ffi::c_void;
    const ACL_TYPE_EXTENDED: i32 = 0x100;
    unsafe extern "C" {
        fn acl_get_fd_np(fd: i32, kind: i32) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> i32;
    }
    // SAFETY: fd is borrowed. Release the returned owned ACL exactly once.
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
    if acl.is_null() {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(libc::ENOENT) {
            return Ok(false);
        }
        return Err(e);
    }
    // SAFETY: the ACL was allocated by acl_get_fd_np above.
    unsafe {
        acl_free(acl);
    }
    Ok(true)
}

// Order this descriptor's writes before any later write. An exchange needs
// the clone, its marker and the staging directory entries on disk before the
// swap that follows, not a flush of the drive cache for every file:
// F_FULLFSYNC (what `sync_all` issues on macOS) made consolidation about eight
// times slower. A device that rejects barriers gets the full flush instead.
pub fn barrier(file: &File) -> io::Result<()> {
    // SAFETY: the descriptor is borrowed and valid for the call.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_BARRIERFSYNC) } != -1 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    if !matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) {
        return Err(e);
    }
    // SAFETY: as above.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// The same ordering for a directory's entries (names created or removed in it).
pub fn barrier_dir(dir: &Path) -> io::Result<()> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(dir)?;
    barrier(&file)
}

const RENAME_NOFOLLOW_ANY: u32 = 0x10;

pub fn replace(src: &Path, dst: &Path) -> io::Result<()> {
    let from = CString::new(src.as_os_str().as_bytes())?;
    let to = CString::new(dst.as_os_str().as_bytes())?;
    // SAFETY: both paths are live C strings. A parent swapped to a symlink
    // after validation must not redirect this rename.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), RENAME_NOFOLLOW_ANY) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn swap(src: &Path, dst: &Path) -> io::Result<()> {
    let from = CString::new(src.as_os_str().as_bytes())?;
    let to = CString::new(dst.as_os_str().as_bytes())?;
    // SAFETY: both paths are live C strings. Preserve the old file under
    // the private staging name for post-swap verification and settlement.
    if unsafe {
        libc::renamex_np(
            from.as_ptr(),
            to.as_ptr(),
            libc::RENAME_SWAP | RENAME_NOFOLLOW_ANY,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
