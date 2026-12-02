//! Wire format between `forza-web` (writer) and the app's overlay thread (reader): one shared
//! memory file plus a byte pipe. Dependency-free on purpose: the main crate includes this file
//! with `#[path]`, so it never has to depend on the `cef` crate, and the two sides cannot drift.
//!
//! Layout of the shared file (little endian, all fields naturally aligned):
//!
//! ```text
//! 0      Header   (4096 bytes): magic, latest slot, frame counter, helper pid
//! 4096   Slot 0   (SLOT_META bytes of metadata, then SLOT_CAP bytes of BGRA pixels)
//! ...    Slot 1   (same size, right behind slot 0)
//! ```
//!
//! Why two slots + a per-slot seqlock: the helper copies a 33 MB frame at 4K (a few ms) while the
//! overlay may still be uploading the previous one. The writer always fills the slot that is not
//! `latest`; a reader that sees the slot's `seq` change during its upload drops that frame.
//! The file is sparse: the capacity is the 8K worst case, only the touched pages cost memory.
//!
//! Notification: the helper writes one byte to its stdout (a pipe the app polls) per published
//! frame. App to helper: text lines on the helper's stdin (`size W H`, `quit`).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub const MAGIC: u32 = 0x4657_4231; // "FWB1"
pub const HEADER: usize = 4096;
pub const SLOT_META: usize = 64;
pub const MAX_W: usize = 7680;
pub const MAX_H: usize = 4320;
/// Pixel capacity of one slot (BGRA).
pub const SLOT_CAP: usize = MAX_W * MAX_H * 4;
pub const SLOT_SIZE: usize = SLOT_META + SLOT_CAP;
pub const FILE_SIZE: usize = HEADER + 2 * SLOT_SIZE;

/// Header field offsets.
const O_MAGIC: usize = 0; // u32
const O_LATEST: usize = 4; // u32: index of the newest complete slot
const O_FRAMES: usize = 8; // u64: frames published so far (0 = none yet)
const O_PID: usize = 16; // u32: helper pid

/// Slot metadata offsets (relative to the slot start).
const S_SEQ: usize = 0; // u32: odd while the writer is inside the slot
const S_W: usize = 4; // u32
const S_H: usize = 8; // u32
const S_FRAME: usize = 16; // u64: frame number
const S_PAINT_NS: usize = 24; // u64: CLOCK_MONOTONIC when CEF's paint callback fired
const S_COPIED_NS: usize = 32; // u64: CLOCK_MONOTONIC when the copy into the slot was done

/// A monotonic clock in ns; the same clock in both processes (`CLOCK_MONOTONIC` on Linux, the
/// performance counter on Windows, which is one clock for the whole machine).
#[cfg(unix)]
pub fn now_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: plain syscall into a valid timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[cfg(windows)]
pub fn now_ns() -> u64 {
    use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    let (mut f, mut c) = (0i64, 0i64);
    // SAFETY: plain calls into valid i64s; neither can fail on Windows XP and later.
    unsafe {
        QueryPerformanceFrequency(&mut f);
        QueryPerformanceCounter(&mut c);
    }
    // 128 bits so `c * 1e9` cannot overflow after a long uptime.
    let (f, c) = (f.max(1) as u128, c.max(0) as u128);
    (c * 1_000_000_000 / f) as u64
}

/// The shared memory on Windows: a **named file mapping backed by the page file** (no file on disk,
/// so the 60 frames a second never reach the disk; `/dev/shm` is the Linux equivalent). The app
/// creates it ([`win::Mapping::create`]: refuses a name that already exists, like `O_EXCL`), the
/// helper opens it by name ([`win::Mapping::open`]). Windows removes it when the last handle and
/// view are gone, so a crash of either side leaves nothing behind.
#[cfg(windows)]
pub mod win {
    use super::FILE_SIZE;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
    use windows_sys::Win32::System::Memory::{
        CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
    };

    /// One mapped view of the shared memory (and the handle that keeps the mapping alive).
    pub struct Mapping {
        handle: HANDLE,
        base: *mut u8,
    }

    // SAFETY: the view is only touched through `Shm`'s atomics and seqlock; the handle is an id.
    unsafe impl Send for Mapping {}

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    impl Mapping {
        /// Create the mapping `name` (`Local\forza-web-<pid>-<n>`, per login session) of
        /// [`FILE_SIZE`] bytes and map it. Fails when the name is already taken.
        pub fn create(name: &str) -> Result<Self, String> {
            let n = wide(name);
            let size = FILE_SIZE as u64;
            // SAFETY: `n` is NUL terminated and outlives the call; INVALID_HANDLE_VALUE (-1) = page file.
            let handle = unsafe { CreateFileMappingW(-1isize as HANDLE, std::ptr::null(), PAGE_READWRITE, (size >> 32) as u32, size as u32, n.as_ptr()) };
            if handle.is_null() {
                return Err(format!("CreateFileMapping: error {}", unsafe { GetLastError() }));
            }
            // A mapping of that name existed already (somebody else's, or a leftover): not ours.
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe { CloseHandle(handle) };
                return Err("a shared memory of that name already exists".into());
            }
            Self::map(handle)
        }

        /// Open the mapping the app created.
        pub fn open(name: &str) -> Result<Self, String> {
            let n = wide(name);
            // SAFETY: as above.
            let handle = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, n.as_ptr()) };
            if handle.is_null() {
                return Err(format!("OpenFileMapping: error {}", unsafe { GetLastError() }));
            }
            Self::map(handle)
        }

        fn map(handle: HANDLE) -> Result<Self, String> {
            // SAFETY: a valid mapping handle of at least FILE_SIZE bytes.
            let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, FILE_SIZE) };
            if view.Value.is_null() {
                let e = unsafe { GetLastError() };
                unsafe { CloseHandle(handle) };
                return Err(format!("MapViewOfFile: error {e}"));
            }
            Ok(Self { handle, base: view.Value.cast() })
        }

        pub fn as_mut_ptr(&mut self) -> *mut u8 {
            self.base
        }
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: each is released once.
            unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.base.cast() });
                CloseHandle(self.handle);
            }
        }
    }
}

/// A mapped shared file (either side). `base` points at its first byte.
pub struct Shm {
    base: *mut u8,
}

// SAFETY: the memory is only touched through atomics and the seqlock protocol below.
unsafe impl Send for Shm {}

/// One frame as the reader sees it.
#[derive(Clone, Copy, Debug)]
pub struct FrameMeta {
    pub slot: usize,
    pub seq: u32,
    pub w: u32,
    pub h: u32,
    pub frame: u64,
    pub paint_ns: u64,
    pub copied_ns: u64,
}

impl Shm {
    /// # Safety
    /// `base` must point at a mapping of at least [`FILE_SIZE`] bytes that outlives `self`.
    pub unsafe fn from_ptr(base: *mut u8) -> Self {
        Self { base }
    }

    fn u32_at(&self, off: usize) -> &AtomicU32 {
        // SAFETY: in range, 4-aligned (the mapping is page aligned and every offset is a multiple of 4).
        unsafe { &*(self.base.add(off) as *const AtomicU32) }
    }

    fn u64_at(&self, off: usize) -> &AtomicU64 {
        // SAFETY: as above, 8-aligned.
        unsafe { &*(self.base.add(off) as *const AtomicU64) }
    }

    fn slot_off(slot: usize) -> usize {
        HEADER + slot * SLOT_SIZE
    }

    /// Writer: mark the file initialised.
    pub fn init(&self, pid: u32) {
        self.u32_at(O_PID).store(pid, Ordering::Relaxed);
        self.u64_at(O_FRAMES).store(0, Ordering::Relaxed);
        self.u32_at(O_MAGIC).store(MAGIC, Ordering::Release);
    }

    pub fn is_ready(&self) -> bool {
        self.u32_at(O_MAGIC).load(Ordering::Acquire) == MAGIC
    }

    /// Writer: copy one BGRA frame into the slot that is not `latest` and publish it.
    /// `paint_ns` is when the paint callback fired. Returns false if the frame does not fit.
    pub fn publish(&self, bgra: &[u8], w: u32, h: u32, paint_ns: u64) -> bool {
        let len = w as usize * h as usize * 4;
        if len == 0 || len > SLOT_CAP || bgra.len() < len {
            return false;
        }
        let slot = (self.u32_at(O_LATEST).load(Ordering::Relaxed) as usize + 1) & 1;
        let off = Self::slot_off(slot);
        // Seqlock writer (single writer, so `seq` is only ever modified here):
        //  1. odd store (Relaxed), then `fence(Release)`: no data store below can become visible
        //     before the odd value. A Release *store* would not do it (it only orders what comes
        //     before it), and on a weakly ordered CPU the pixels could otherwise reach the reader
        //     while it still sees the old even `seq`.
        //  2. the data stores (Relaxed / memcpy).
        //  3. even store with `Release`: every data store above is visible before the even value.
        let seq = self.u32_at(off + S_SEQ);
        let seq0 = seq.load(Ordering::Relaxed);
        seq.store(seq0.wrapping_add(1), Ordering::Relaxed); // odd: writing
        std::sync::atomic::fence(Ordering::Release);
        // SAFETY: the slot has room for `len` bytes (checked above); readers only read it
        // under the seqlock and drop the result if `seq` moved.
        unsafe { std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.base.add(off + SLOT_META), len) };
        let copied = now_ns();
        let frame = self.u64_at(O_FRAMES).load(Ordering::Relaxed) + 1;
        self.u32_at(off + S_W).store(w, Ordering::Relaxed);
        self.u32_at(off + S_H).store(h, Ordering::Relaxed);
        self.u64_at(off + S_FRAME).store(frame, Ordering::Relaxed);
        self.u64_at(off + S_PAINT_NS).store(paint_ns, Ordering::Relaxed);
        self.u64_at(off + S_COPIED_NS).store(copied, Ordering::Relaxed);
        seq.store(seq0.wrapping_add(2), Ordering::Release); // even: done (rule 3)
        self.u32_at(O_LATEST).store(slot as u32, Ordering::Release);
        self.u64_at(O_FRAMES).store(frame, Ordering::Release);
        true
    }

    /// Reader: the newest complete frame, if any. Check [`Self::still_valid`] after using the pixels.
    pub fn latest(&self) -> Option<FrameMeta> {
        if !self.is_ready() || self.u64_at(O_FRAMES).load(Ordering::Acquire) == 0 {
            return None;
        }
        let slot = self.u32_at(O_LATEST).load(Ordering::Acquire) as usize & 1;
        let off = Self::slot_off(slot);
        // Seqlock reader, first read: `Acquire`, so the data loads below cannot be moved before it
        // and they see everything the writer stored before the even value it matches.
        let seq = self.u32_at(off + S_SEQ).load(Ordering::Acquire);
        if seq & 1 == 1 {
            return None; // the writer is in it (it was `latest` a moment ago): try again next frame
        }
        Some(FrameMeta {
            slot,
            seq,
            w: self.u32_at(off + S_W).load(Ordering::Relaxed),
            h: self.u32_at(off + S_H).load(Ordering::Relaxed),
            frame: self.u64_at(off + S_FRAME).load(Ordering::Relaxed),
            paint_ns: self.u64_at(off + S_PAINT_NS).load(Ordering::Relaxed),
            copied_ns: self.u64_at(off + S_COPIED_NS).load(Ordering::Relaxed),
        })
    }

    /// Reader: the slot's pixels (BGRA, `w * h * 4` bytes). Only valid while [`Self::still_valid`].
    pub fn pixels(&self, m: &FrameMeta) -> &[u8] {
        let len = (m.w as usize * m.h as usize * 4).min(SLOT_CAP);
        // SAFETY: in range; torn contents are possible while the writer reuses the slot, which
        // `still_valid` reports. u8 has no invalid bit patterns.
        unsafe { std::slice::from_raw_parts(self.base.add(Self::slot_off(m.slot) + SLOT_META), len) }
    }

    /// Reader: the writer did not touch the slot since `latest` returned `m`.
    pub fn still_valid(&self, m: &FrameMeta) -> bool {
        // Seqlock reader, re-read: `fence(Acquire)` keeps the data loads (the upload) before the
        // second `seq` load, which can then be Relaxed. If `seq` is unchanged the writer did not
        // start on this slot in between (it would have stored an odd value first, rule 1).
        std::sync::atomic::fence(Ordering::Acquire);
        self.u32_at(Self::slot_off(m.slot) + S_SEQ).load(Ordering::Relaxed) == m.seq
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that took `latest()` and then sees the writer come back to its slot (two more
    /// frames: the other slot, then this one again) must get `still_valid == false`.
    #[test]
    fn torn_read_is_detected() {
        let mut buf = vec![0u64; FILE_SIZE / 8]; // 8-aligned, zero pages are lazy
        // SAFETY: `buf` is FILE_SIZE bytes and outlives `shm`.
        let shm = unsafe { Shm::from_ptr(buf.as_mut_ptr().cast()) };
        shm.init(1);
        let px = [7u8; 16];
        assert!(shm.latest().is_none());
        assert!(shm.publish(&px, 2, 2, 0));
        let m = shm.latest().expect("a frame");
        assert!(shm.still_valid(&m));
        assert!(shm.publish(&px, 2, 2, 0)); // fills the other slot: m's slot is untouched
        assert!(shm.still_valid(&m));
        assert!(shm.publish(&px, 2, 2, 0)); // reuses m's slot: the read of m is torn
        assert!(!shm.still_valid(&m));
        let m2 = shm.latest().expect("newest frame");
        assert_eq!(m2.frame, 3);
        assert!(shm.still_valid(&m2));
    }
}
