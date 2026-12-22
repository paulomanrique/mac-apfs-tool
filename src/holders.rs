use crate::msg::{Msg, err};
use std::collections::HashSet;
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::ptr;

// libproc.h and sys/proc_info.h. Use libc's declarations where available.
const PROC_PIDFDVNODEINFO: i32 = 1;
const PROC_PIDREGIONPATHINFO: i32 = 8;
// Absent from the public header: visits only regions backed by a file, but
// leaves the share mode empty.
const PROC_PIDREGIONPATHINFO2: i32 = 22;
const FWRITE: u32 = 2; // sys/fcntl.h, kernel flags rather than O_ACCMODE
const SM_COW: u32 = 1;

#[repr(C)]
struct ProcFileInfo {
    open_flags: u32,
    status: u32,
    offset: libc::off_t,
    kind: i32,
    guard_flags: u32,
}

#[repr(C)]
struct VnodeFdInfo {
    file: ProcFileInfo,
    vnode: libc::vnode_info,
}

#[repr(C)]
struct ProcRegionInfo {
    protection: u32,
    max_protection: u32,
    inheritance: u32,
    flags: u32,
    offset: u64,
    behavior: u32,
    user_wired_count: u32,
    user_tag: u32,
    pages_resident: u32,
    pages_shared_now_private: u32,
    pages_swapped_out: u32,
    pages_dirtied: u32,
    ref_count: u32,
    shadow_depth: u32,
    share_mode: u32,
    private_pages_resident: u32,
    shared_pages_resident: u32,
    obj_id: u32,
    depth: u32,
    address: u64,
    size: u64,
}

#[repr(C)]
struct RegionWithPathInfo {
    region: ProcRegionInfo,
    vnode: libc::vnode_info_path,
}

const _: () = {
    assert!(size_of::<libc::proc_fdinfo>() == 8);
    assert!(size_of::<VnodeFdInfo>() == 176);
    assert!(size_of::<ProcRegionInfo>() == 96);
    assert!(size_of::<RegionWithPathInfo>() == 1272);
};

fn vanished_or_denied(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ESRCH | libc::EPERM))
}

fn byte_size<T>(len: usize) -> io::Result<i32> {
    len.checked_mul(size_of::<T>())
        .and_then(|bytes| i32::try_from(bytes).ok())
        .ok_or_else(|| err(Msg::UnexpectedProcessInfo))
}

fn pids() -> io::Result<Vec<libc::pid_t>> {
    // SAFETY: a null buffer requests the capacity estimate.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    if count <= 0 {
        return Err(io::Error::last_os_error());
    }
    let mut pids = vec![0; count as usize + 64];
    loop {
        // SAFETY: the buffer holds the specified number of bytes.
        let count = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                byte_size::<libc::pid_t>(pids.len())?,
            )
        };
        if count <= 0 {
            return Err(io::Error::last_os_error());
        }
        let count = count as usize;
        if count < pids.len() {
            pids.truncate(count);
            return Ok(pids);
        }
        if count > pids.len() {
            return Err(err(Msg::UnexpectedProcessInfo));
        }
        pids.resize(count * 2, 0);
    }
}

fn descriptors(pid: libc::pid_t) -> io::Result<Vec<MaybeUninit<libc::proc_fdinfo>>> {
    let mut buffers = vec![MaybeUninit::<libc::proc_fdinfo>::uninit(); 256];
    loop {
        let capacity = byte_size::<libc::proc_fdinfo>(buffers.len())?;
        // A live process can have zero descriptors. libproc returns zero
        // on failure too, so clear errno before the call.
        // SAFETY: errno is thread-local and the buffer has capacity bytes.
        let bytes = unsafe {
            *libc::__error() = 0;
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                buffers.as_mut_ptr().cast(),
                capacity,
            )
        };
        if bytes <= 0 {
            let e = io::Error::last_os_error();
            if bytes != 0 || e.raw_os_error() != Some(0) {
                return Err(e);
            }
        }
        if bytes > capacity || !(bytes as usize).is_multiple_of(size_of::<libc::proc_fdinfo>()) {
            return Err(err(Msg::UnexpectedProcessInfo));
        }
        if bytes < capacity {
            buffers.truncate(bytes as usize / size_of::<libc::proc_fdinfo>());
            return Ok(buffers);
        }
        buffers.resize(buffers.len() * 2, MaybeUninit::uninit());
    }
}

type Identity = (u64, u64);

fn insert(held: &mut HashSet<Identity>, vnode: &libc::vnode_info) {
    let stat = &vnode.vi_stat;
    if stat.vst_mode & libc::S_IFMT == libc::S_IFREG {
        // Darwin's Rust MetadataExt sign-extends the underlying dev_t.
        held.insert((stat.vst_dev as libc::dev_t as u64, stat.vst_ino));
    }
}

// Whether every descriptor could be read. One closed after being listed may
// have been duplicated to a number already passed.
fn writers(pid: libc::pid_t, held: &mut HashSet<Identity>) -> io::Result<bool> {
    let mut complete = true;
    for fd in descriptors(pid)? {
        // SAFETY: descriptors returned exactly the initialized prefix.
        let fd = unsafe { fd.assume_init() };
        if fd.proc_fdtype != libc::PROX_FDTYPE_VNODE as u32 {
            continue;
        }
        let mut info = MaybeUninit::<VnodeFdInfo>::uninit();
        let size = size_of::<VnodeFdInfo>() as i32;
        // SAFETY: the buffer has the size and layout of vnode_fdinfo.
        let bytes = unsafe {
            libc::proc_pidfdinfo(
                pid,
                fd.proc_fd,
                PROC_PIDFDVNODEINFO,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if bytes <= 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EBADF) => complete = false,
                // One vnode can be denied, or already revoked, in an
                // otherwise inspectable process. Inspect the others.
                Some(libc::EPERM | libc::ENOENT) => {}
                _ => return Err(e),
            }
            continue;
        }
        if bytes != size {
            return Err(err(Msg::UnexpectedProcessInfo));
        }
        // SAFETY: libproc returned one complete vnode_fdinfo.
        let info = unsafe { info.assume_init() };
        if info.file.open_flags & FWRITE != 0 {
            insert(held, &info.vnode);
        }
    }
    Ok(complete)
}

// The region at `address` or the next one, None past the last.
fn region(pid: libc::pid_t, flavor: i32, address: u64) -> io::Result<Option<RegionWithPathInfo>> {
    let mut info = MaybeUninit::<RegionWithPathInfo>::uninit();
    let size = size_of::<RegionWithPathInfo>() as i32;
    // SAFETY: the buffer has the size and layout of proc_regionwithpathinfo.
    let bytes = unsafe { libc::proc_pidinfo(pid, flavor, address, info.as_mut_ptr().cast(), size) };
    if bytes <= 0 {
        let e = io::Error::last_os_error();
        // With a valid buffer these flavors report EINVAL at the end of the map.
        return if e.raw_os_error() == Some(libc::EINVAL) {
            Ok(None)
        } else {
            Err(e)
        };
    }
    if bytes != size {
        return Err(err(Msg::UnexpectedProcessInfo));
    }
    // SAFETY: libproc returned one complete proc_regionwithpathinfo.
    Ok(Some(unsafe { info.assume_init() }))
}

fn mappings(pid: libc::pid_t, held: &mut HashSet<Identity>) -> io::Result<()> {
    let mut address = 0;
    while let Some(file) = region(pid, PROC_PIDREGIONPATHINFO2, address)? {
        // Max protection also covers a mapping that can later be made
        // writable with mprotect. An exclusive reference can report
        // SM_PRIVATE even for a file-backed shared mapping.
        if file.region.max_protection & libc::VM_PROT_WRITE as u32 != 0
            && let Some(full) = region(pid, PROC_PIDREGIONPATHINFO, file.region.address)?
            && full.region.share_mode != SM_COW
        {
            insert(held, &file.vnode.vip_vi);
        }
        address = file
            .region
            .address
            .checked_add(file.region.size)
            .filter(|&next| next > address)
            .ok_or_else(|| err(Msg::UnexpectedProcessInfo))?;
    }
    Ok(())
}

pub(crate) fn writable_files() -> io::Result<HashSet<Identity>> {
    let own_pid = std::process::id() as libc::pid_t;
    inspect(pids()?.into_iter().filter(|&pid| pid > 0 && pid != own_pid))
}

pub(crate) fn inspect(
    pids: impl IntoIterator<Item = libc::pid_t>,
) -> io::Result<HashSet<Identity>> {
    let mut held = HashSet::new();
    let mut mapped = Vec::new();
    // Check descriptors first, so a descriptor turned into a mapping
    // during the query can still be found in the second pass.
    for pid in pids {
        // A few more readings settle a process that was closing files.
        for _ in 0..4 {
            match writers(pid, &mut held) {
                Ok(false) => continue,
                Ok(true) => {}
                Err(e) if vanished_or_denied(&e) => break,
                Err(e) => return Err(e),
            }
            break;
        }
        mapped.push(pid);
    }
    for pid in mapped {
        if let Err(e) = mappings(pid, &mut held)
            && !vanished_or_denied(&e)
        {
            return Err(e);
        }
    }
    Ok(held)
}
