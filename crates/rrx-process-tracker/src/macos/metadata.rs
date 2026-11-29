use super::{identity, process_path};
use crate::Identity;
use std::{ffi::c_void, io, path::PathBuf, ptr::NonNull};

pub fn process_ids() -> io::Result<Vec<u32>> {
    // SAFETY: libproc permits a null buffer to query capacity.
    let estimate = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if estimate <= 0 {
        return Err(io::Error::last_os_error());
    }
    let mut capacity = estimate as usize + 64;
    while capacity <= 131_072 {
        let mut pids = vec![0i32; capacity];
        // SAFETY: pids is initialized and writable for the specified byte size.
        let count = unsafe {
            libc::proc_listallpids(
                pids.as_mut_ptr().cast(),
                (capacity * size_of::<i32>()) as i32,
            )
        };
        if count <= 0 {
            return Err(io::Error::last_os_error());
        }
        if (count as usize) < capacity {
            pids.truncate(count as usize);
            return Ok(pids
                .into_iter()
                .filter(|pid| *pid > 0)
                .map(|pid| pid as u32)
                .collect());
        }
        capacity *= 2;
    }
    Err(io::Error::other("incomplete process list"))
}

pub fn executable(pid: u32) -> io::Result<PathBuf> {
    validate_pid(pid)?;
    process_path(pid)
}

pub fn live_identity(pid: u32) -> io::Result<Identity> {
    validate_pid(pid)?;
    let observation = identity(pid)?;
    // Darwin sys/proc_info.h. libc does not expose this proc_bsdinfo flag.
    const PROC_FLAG_INEXIT: u32 = 4;
    if observation.flags & PROC_FLAG_INEXIT != 0 {
        return Err(io::Error::new(io::ErrorKind::NotFound, "process exiting"));
    }
    Ok(observation.identity)
}

fn validate_pid(pid: u32) -> io::Result<()> {
    if pid == 0 || i32::try_from(pid).is_err() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(())
}

type CFRef = *const c_void;
const UTF8: u32 = 0x0800_0100;

#[repr(C)]
struct CFRange {
    location: isize,
    length: isize,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(allocator: CFRef, bytes: *const u8, length: isize) -> CFRef;
    fn CFPropertyListCreateWithData(
        allocator: CFRef,
        data: CFRef,
        options: usize,
        format: *mut isize,
        error: *mut CFRef,
    ) -> CFRef;
    fn CFStringCreateWithCString(
        allocator: CFRef,
        bytes: *const libc::c_char,
        encoding: u32,
    ) -> CFRef;
    fn CFGetTypeID(value: CFRef) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFDictionaryGetValue(dictionary: CFRef, key: CFRef) -> CFRef;
    fn CFStringGetLength(value: CFRef) -> isize;
    fn CFStringGetBytes(
        value: CFRef,
        range: CFRange,
        encoding: u32,
        loss_byte: u8,
        external_representation: u8,
        destination: *mut u8,
        capacity: isize,
        used: *mut isize,
    ) -> isize;
    fn CFRelease(value: CFRef);
}

struct OwnedCF(NonNull<c_void>);

impl OwnedCF {
    // Use only for a returned +1 reference from a CoreFoundation create call.
    fn created(value: CFRef) -> Option<Self> {
        NonNull::new(value.cast_mut()).map(Self)
    }

    fn get(&self) -> CFRef {
        self.0.as_ptr()
    }
}

impl Drop for OwnedCF {
    fn drop(&mut self) {
        // SAFETY: this is a non-null owned CoreFoundation reference.
        unsafe { CFRelease(self.get()) }
    }
}

/// Extract the two bundle identity fields from a binary or XML property list.
pub fn bundle_identity(bytes: &[u8]) -> Option<(String, String)> {
    let length = isize::try_from(bytes.len()).ok()?;
    // SAFETY: Default allocator and format/error out pointers may be null.
    // CFDataCreate copies the supplied readable slice. OwnedCF releases the
    // results; the dictionary owns the borrowed values while we copy them out.
    unsafe {
        let data = OwnedCF::created(CFDataCreate(std::ptr::null(), bytes.as_ptr(), length))?;
        let plist = OwnedCF::created(CFPropertyListCreateWithData(
            std::ptr::null(),
            data.get(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        ))?;
        if CFGetTypeID(plist.get()) != CFDictionaryGetTypeID() {
            return None;
        }
        let string = |key: &std::ffi::CStr| {
            let key = OwnedCF::created(CFStringCreateWithCString(
                std::ptr::null(),
                key.as_ptr(),
                UTF8,
            ))?;
            let value = CFDictionaryGetValue(plist.get(), key.get());
            if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
                return None;
            }
            let mut buffer = [0u8; 256];
            let length = CFStringGetLength(value);
            let mut used = 0;
            if CFStringGetBytes(
                value,
                CFRange {
                    location: 0,
                    length,
                },
                UTF8,
                0,
                0,
                buffer.as_mut_ptr(),
                buffer.len() as isize,
                &mut used,
            ) != length
            {
                return None;
            }
            let bytes = buffer.get(..usize::try_from(used).ok()?)?;
            if bytes.is_empty() || bytes.contains(&0) {
                return None;
            }
            let text = std::str::from_utf8(bytes).ok()?;
            Some(text.to_owned())
        };
        Some((
            string(c"CFBundleIdentifier")?,
            string(c"CFBundleShortVersionString")?,
        ))
    }
}
