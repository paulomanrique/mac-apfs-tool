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
const PROC_PIDLISTFILEPORTS: i32 = 14;
const PROC_PIDFILEPORTVNODEPATHINFO: i32 = 2;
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
struct VnodeFdInfoWithPath {
    info: VnodeFdInfo,
    path: [u8; libc::MAXPATHLEN as usize],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FileportInfo {
    port: u32,
    kind: u32,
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
    assert!(size_of::<VnodeFdInfoWithPath>() == 1200);
    assert!(size_of::<FileportInfo>() == 8);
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

// The descriptors of a process, or the ones it holds through Mach ports.
fn list<T: Copy>(pid: libc::pid_t, flavor: i32) -> io::Result<Vec<T>> {
    let mut buffers = vec![MaybeUninit::<T>::uninit(); 256];
    loop {
        let capacity = byte_size::<T>(buffers.len())?;
        // A live process can have none. libproc returns zero on failure too,
        // so clear errno before the call.
        // SAFETY: errno is thread-local and the buffer has capacity bytes.
        let bytes = unsafe {
            *libc::__error() = 0;
            libc::proc_pidinfo(pid, flavor, 0, buffers.as_mut_ptr().cast(), capacity)
        };
        if bytes <= 0 {
            let e = io::Error::last_os_error();
            if bytes != 0 || e.raw_os_error() != Some(0) {
                return Err(e);
            }
        }
        if bytes > capacity || !(bytes as usize).is_multiple_of(size_of::<T>()) {
            return Err(err(Msg::UnexpectedProcessInfo));
        }
        if bytes < capacity {
            buffers.truncate(bytes as usize / size_of::<T>());
            // SAFETY: the kernel initialized exactly this prefix with plain
            // integer structures.
            return Ok(buffers
                .into_iter()
                .map(|item| unsafe { item.assume_init() })
                .collect());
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

// Record the file behind one descriptor if it is open for writing. False if the
// descriptor was closed after being listed.
fn writer<T>(
    held: &mut HashSet<Identity>,
    query: impl FnOnce(*mut libc::c_void, i32) -> i32,
    vnode: impl FnOnce(&T) -> &VnodeFdInfo,
) -> io::Result<bool> {
    let mut info = MaybeUninit::<T>::uninit();
    let size = size_of::<T>() as i32;
    let bytes = query(info.as_mut_ptr().cast(), size);
    if bytes <= 0 {
        let e = io::Error::last_os_error();
        return match e.raw_os_error() {
            // A port that is gone reports EINVAL.
            Some(libc::EBADF | libc::EINVAL) => Ok(false),
            // One vnode can be denied, or already revoked, in an otherwise
            // inspectable process. Inspect the others.
            Some(libc::EPERM | libc::ENOENT) => Ok(true),
            _ => Err(e),
        };
    }
    if bytes != size {
        return Err(err(Msg::UnexpectedProcessInfo));
    }
    // SAFETY: libproc returned one complete structure.
    let info = unsafe { info.assume_init() };
    let info = vnode(&info);
    if info.file.open_flags & FWRITE != 0 {
        insert(held, &info.vnode);
    }
    Ok(true)
}

// Whether every descriptor could be read. One closed after being listed may
// have been duplicated to a number already passed.
fn writers(pid: libc::pid_t, held: &mut HashSet<Identity>) -> io::Result<bool> {
    let vnode = libc::PROX_FDTYPE_VNODE as u32;
    let mut complete = true;
    for fd in list::<libc::proc_fdinfo>(pid, libc::PROC_PIDLISTFDS)? {
        if fd.proc_fdtype == vnode {
            complete &= writer::<VnodeFdInfo>(
                held,
                // SAFETY: the buffer has the size and layout of vnode_fdinfo.
                |buffer, size| unsafe {
                    libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDVNODEINFO, buffer, size)
                },
                |info| info,
            )?;
        }
    }
    // After the descriptors: one can be closed once it has a port.
    for port in list::<FileportInfo>(pid, PROC_PIDLISTFILEPORTS)? {
        if port.kind == vnode {
            // A port that is gone may have become a descriptor.
            complete &= writer::<VnodeFdInfoWithPath>(
                held,
                // SAFETY: the buffer has the size and layout of
                // vnode_fdinfowithpath.
                |buffer, size| unsafe {
                    let flavor = PROC_PIDFILEPORTVNODEPATHINFO;
                    libc::proc_pidfileportinfo(pid, port.port, flavor, buffer, size)
                },
                |info| &info.info,
            )?;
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
    loop {
        // A file unmapped during the call ends the listing early as well: only
        // a second answer from the same address is the end of the map.
        let file = match region(pid, PROC_PIDREGIONPATHINFO2, address)? {
            Some(file) => file,
            None => match region(pid, PROC_PIDREGIONPATHINFO2, address)? {
                Some(file) => file,
                None => return Ok(()),
            },
        };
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
}

pub(crate) fn writable_files() -> io::Result<HashSet<Identity>> {
    let own_pid = std::process::id() as libc::pid_t;
    passes(|| {
        let mut pids = pids()?;
        pids.retain(|&pid| pid > 0 && pid != own_pid);
        Ok(pids)
    })
}

// One pass can miss a file that stays open: a descriptor can move to a number
// already read while its own is reused, or pass to a process started after the
// listing. Every pass lists the processes again, and one sighting is enough.
fn passes(mut list: impl FnMut() -> io::Result<Vec<libc::pid_t>>) -> io::Result<HashSet<Identity>> {
    let mut held = HashSet::new();
    for _ in 0..3 {
        held.extend(inspect(list()?)?);
    }
    Ok(held)
}

pub(crate) fn inspect(
    pids: impl IntoIterator<Item = libc::pid_t>,
) -> io::Result<HashSet<Identity>> {
    let mut held = HashSet::new();
    let mut mapped = Vec::new();
    // Check descriptors first, so a descriptor turned into a mapping
    // during the query can still be found in the second pass.
    for pid in pids {
        // Read a process that is closing files again until one reading is
        // complete. Without one the answer is unknown, never "no writer".
        let mut readings = 0;
        loop {
            match writers(pid, &mut held) {
                Ok(true) => break,
                Ok(false) if readings < 50 => readings += 1,
                Ok(false) => return Err(err(Msg::UnexpectedProcessInfo)),
                Err(e) if vanished_or_denied(&e) => break,
                Err(e) => return Err(e),
            }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::MetadataExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const FILE: &str = "MAC_APFS_TEST_MOVING_FILE";

    #[test]
    fn moving_descriptor_child() {
        let Some(path) = std::env::var_os(FILE) else {
            return;
        };
        let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
        println!("holder-ready");
        loop {
            // The copy exists before the old number goes.
            file = file.try_clone().unwrap();
        }
    }

    unsafe extern "C" {
        fn fileport_makeport(fd: libc::c_int, port: *mut u32) -> libc::c_int;
    }

    fn held_file(name: &str) -> (std::path::PathBuf, fs::File, Identity) {
        let path = std::env::temp_dir().join(format!("mac-apfs-{name}-{}", std::process::id()));
        let file = fs::File::create(&path).unwrap();
        let meta = file.metadata().unwrap();
        (path, file, (meta.dev(), meta.ino()))
    }

    #[test]
    fn a_process_started_during_the_query_is_found() {
        let (path, file, identity) = held_file("late");
        let mut listings = 0;
        let held = passes(|| {
            listings += 1;
            Ok(if listings == 1 {
                Vec::new()
            } else {
                vec![std::process::id() as libc::pid_t]
            })
        });
        drop(file);
        fs::remove_file(path).unwrap();
        assert!(held.unwrap().contains(&identity));
    }

    #[test]
    fn a_file_held_only_by_a_port_is_found() {
        let (path, file, identity) = held_file("port");
        let mut port = 0;
        // SAFETY: the descriptor is open and port is a valid destination.
        let made = unsafe { fileport_makeport(std::os::fd::AsRawFd::as_raw_fd(&file), &mut port) };
        drop(file);
        fs::remove_file(path).unwrap();
        assert_eq!(made, 0);
        assert!(
            inspect([std::process::id() as libc::pid_t])
                .unwrap()
                .contains(&identity)
        );
    }

    #[test]
    fn a_port_that_is_gone_asks_for_another_reading() {
        let pid = std::process::id() as libc::pid_t;
        let complete = writer::<VnodeFdInfoWithPath>(
            &mut HashSet::new(),
            // SAFETY: the buffer has the size and layout of
            // vnode_fdinfowithpath, and no port has this name.
            |buffer, size| unsafe {
                let flavor = PROC_PIDFILEPORTVNODEPATHINFO;
                libc::proc_pidfileportinfo(pid, u32::MAX - 1, flavor, buffer, size)
            },
            |info| &info.info,
        );
        assert!(!complete.unwrap());
    }

    // A descriptor that keeps changing its number may leave the answer unknown,
    // but never "no writer".
    #[test]
    fn a_descriptor_that_moves_is_never_missed() {
        let dir = std::env::temp_dir().join(format!("mac-apfs-moving-{}", std::process::id()));
        fs::write(&dir, b"held").unwrap();
        let meta = fs::metadata(&dir).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "holders::tests::moving_descriptor_child"])
            .arg("--nocapture")
            .env(FILE, &dir)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let ready = output
            .lines()
            .any(|line| line.unwrap().contains("holder-ready"));
        let stop = Instant::now() + Duration::from_secs(1);
        let (mut known, mut missed) = (0, 0);
        while Instant::now() < stop {
            if let Ok(held) = inspect([child.id() as libc::pid_t]) {
                known += 1;
                missed += usize::from(!held.contains(&(meta.dev(), meta.ino())));
            }
        }
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_file(&dir).unwrap();
        assert!(ready);
        assert!(known > 0);
        assert_eq!(missed, 0, "of {known}");
    }
}
