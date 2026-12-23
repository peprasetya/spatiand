//! Spatiand's own Wayland protocols.
//!
//! One protocol, `spatiand_xr_v1`, in `protocol/spatiand-xr-v1.xml`. The XML is the
//! specification and this crate is only the generated bindings for it — read the XML, not
//! this file.
//!
//! Kept in its own crate for the same reason the HAL crates are: a protocol is a promise to
//! other people's programs, and a promise is easier to keep when it is not tangled with the
//! code that happens to implement it this month. It also means an application author can
//! depend on this crate for the client side without pulling in a compositor.

#![allow(clippy::all)]

/// Server-side bindings, for the compositor.
#[allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
#[allow(non_upper_case_globals, non_snake_case, unused_imports)]
#[allow(missing_docs, clippy::all)]
pub mod server {
    //! Server-side API, generated from the XML. Structured exactly as
    //! `wayland-protocols` structures its own: the generated code refers to `wayland_server`
    //! and `wayland_backend` by those names, so both have to be in scope here.
    use wayland_server;
    use wayland_server::protocol::*;

    pub mod __interfaces {
        use wayland_server::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/spatiand-xr-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_server_code!("protocol/spatiand-xr-v1.xml");
}

/// Client-side bindings, for a program that asks for these things.
///
/// Behind the `client` feature so a compositor that only answers does not also carry a Wayland
/// client. The first user is spatiand itself: a remote window is drawn by spatiand's own
/// in-process client, and when the application behind it becomes the room, that client claims
/// the layer through this protocol exactly as a local application would — so a remote world and
/// a local one are the same thing to everything downstream, refusals and exclusivity included.
#[cfg(feature = "client")]
#[allow(dead_code, non_camel_case_types, unused_unsafe, unused_variables)]
#[allow(non_upper_case_globals, non_snake_case, unused_imports)]
#[allow(missing_docs, clippy::all)]
pub mod client {
    //! Client-side API, generated from the XML the same way as `server`.
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocol/spatiand-xr-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocol/spatiand-xr-v1.xml");
}

/// The layout of the shared memory the pose channel hands over.
///
/// Here rather than only in the XML because both sides need it to agree exactly, and a
/// comment in a protocol file is not something a compiler checks. A client in another
/// language should read the XML; a client in Rust can use these.
///
/// `repr(C)` and nothing clever: this is a memory format, and the point of it is that it can
/// be mapped and read without a library.
pub mod pose {
    /// Bumped if the layout below ever changes. A client must check it.
    pub const VERSION: u32 = 1;

    /// How many samples of history the ring holds. A power of two so the index wraps with a
    /// mask; enough to interpolate across a few frames, which is all anyone needs.
    pub const SLOTS: usize = 16;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Header {
        pub version: u32,
        pub slot_count: u32,
        pub slot_stride: u32,
        pub slots_offset: u32,
        /// Total slots ever written. The newest is `(write_index - 1) & (slot_count - 1)`.
        pub write_index: u64,
        pub reserved: u64,
    }

    /// One eye, in OpenXR's frame and field order — see the XML's coordinates note.
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Eye {
        /// x, y, z, w.
        pub orientation: [f32; 4],
        /// Metres.
        pub position: [f32; 3],
        pub _pad: f32,
        /// angleLeft, angleRight, angleUp, angleDown, radians, signed. `XrFovf` exactly.
        pub fov: [f32; 4],
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct Slot {
        /// Odd while being written. An ordinary seqlock.
        pub seq: u64,
        /// CLOCK_MONOTONIC nanoseconds when the pose was measured.
        pub sample_ns: i64,
        /// CLOCK_MONOTONIC nanoseconds a frame submitted now is expected to be shown.
        pub predicted_ns: i64,
        pub reserved: i64,
        /// x, y, z, w.
        pub head_orientation: [f32; 4],
        /// Metres.
        pub head_position: [f32; 3],
        pub _pad: f32,
        /// Index 0 is the left eye.
        pub eye: [Eye; 2],
    }

    /// Bytes to map: the header followed by the ring.
    pub const fn channel_size() -> usize {
        std::mem::size_of::<Header>() + SLOTS * std::mem::size_of::<Slot>()
    }

    /// The writing end: the shared memory, and the seqlock that lets it be read while it is
    /// being written.
    ///
    /// One writer, any number of readers, nothing that blocks. Both the session, filling it
    /// from the glasses, and a host, filling it from what the session sends, write through
    /// this — so there is one seqlock in the tree, not two that nearly agree. What goes *in*
    /// a slot is the caller's business; this only guarantees a reader never sees half of one.
    #[cfg(unix)]
    pub struct Ring {
        memory: *mut u8,
        fd: std::os::fd::OwnedFd,
        written: u64,
        /// macOS: the name the memory is shared under, kept so it can be opened again read-only.
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        name: std::ffi::CString,
    }

    // The pointer is to a mapping this type owns alone; it is written from one thread at a time
    // and never shared as a reference.
    #[cfg(unix)]
    unsafe impl Send for Ring {}

    #[cfg(unix)]
    impl Ring {
        /// Make the memory and map it.
        ///
        /// Sealed against growing and shrinking: a reader that could shrink this file could
        /// make the writer fault on its own mapping, which would be a client crashing the
        /// compositor by return of post.
        pub fn new(name: &std::ffi::CStr) -> Result<Ring, String> {
            use std::os::fd::FromRawFd;
            let size = channel_size();
            // SAFETY: a libc call with a valid C string and no borrowed state.
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let raw = unsafe {
                libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING)
            };
            // macOS has no memfd: shared memory with a name, which is kept for the ring's life
            // (`read_only` opens it again by it) and taken away when the ring is dropped. It
            // cannot be sealed; nothing local maps it there.
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let (raw, unique) = unsafe {
                static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                // Short: macOS allows a shared memory name 31 bytes.
                let unique = std::ffi::CString::new(format!(
                    "/spd-{}-{}",
                    libc::getpid(),
                    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                ))
                .unwrap();
                let _ = name;
                let mut raw = libc::shm_open(unique.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600);
                // A name outlives its process there. One left by a room that was killed, whose
                // pid this one has been given, is nobody's: taken away and made again, where it
                // used to fail every pose channel of this run with "File exists".
                if raw < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST) {
                    libc::shm_unlink(unique.as_ptr());
                    raw = libc::shm_open(unique.as_ptr(), libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600);
                }
                (raw, unique)
            };
            if raw < 0 {
                return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
            }
            // SAFETY: memfd_create returned a fresh descriptor that is now ours.
            let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
            // SAFETY: the descriptor is ours, sized to what is about to be mapped.
            if unsafe { libc::ftruncate(raw, size as libc::off_t) } < 0 {
                let error = std::io::Error::last_os_error();
                // SAFETY: a libc call with a valid C string. The name is not left behind.
                #[cfg(not(any(target_os = "linux", target_os = "android")))]
                unsafe {
                    libc::shm_unlink(unique.as_ptr());
                }
                return Err(format!("ftruncate: {error}"));
            }
            // SAFETY: a libc call on a descriptor we own.
            #[cfg(any(target_os = "linux", target_os = "android"))]
            unsafe { libc::fcntl(raw, libc::F_ADD_SEALS, libc::F_SEAL_SHRINK | libc::F_SEAL_GROW) };
            // SAFETY: mapping a descriptor we own at the length it has just been given.
            let memory = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    raw,
                    0,
                )
            };
            if memory == libc::MAP_FAILED {
                let error = std::io::Error::last_os_error();
                // SAFETY: as above.
                #[cfg(not(any(target_os = "linux", target_os = "android")))]
                unsafe {
                    libc::shm_unlink(unique.as_ptr());
                }
                return Err(format!("mmap: {error}"));
            }
            let memory = memory as *mut u8;
            let header = Header {
                version: VERSION,
                slot_count: SLOTS as u32,
                slot_stride: std::mem::size_of::<Slot>() as u32,
                slots_offset: std::mem::size_of::<Header>() as u32,
                write_index: 0,
                reserved: 0,
            };
            // SAFETY: a fresh mapping of at least `channel_size()` bytes; Header is repr(C).
            unsafe { std::ptr::write(memory as *mut Header, header) };
            Ok(Ring {
                memory,
                fd,
                written: 0,
                #[cfg(not(any(target_os = "linux", target_os = "android")))]
                name: unique,
            })
        }

        /// The descriptor the ring lives in. Writable: for handing over a Wayland connection
        /// to a client that maps it read-only, as the protocol asks.
        pub fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
            use std::os::fd::AsFd;
            self.fd.as_fd()
        }

        /// A second descriptor onto the same memory that **cannot** be written through.
        ///
        /// For handing to a process started by the writer rather than one that asked over
        /// Wayland: a program given the writable one could scribble over the poses every other
        /// program is reading. Reopening through `/proc` gives a read-only descriptor onto a
        /// memfd that is still mapped writable here; where that is refused -- an Android app's
        /// own memfd, by SELinux -- the memfd is sealed against writing instead ([`Ring::sealed`]).
        pub fn read_only(&self) -> Result<std::os::fd::OwnedFd, String> {
            use std::os::fd::{AsRawFd, FromRawFd};
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let raw = {
                let path = std::ffi::CString::new(format!("/proc/self/fd/{}", self.fd.as_raw_fd()))
                    .map_err(|e| e.to_string())?;
                // SAFETY: a libc call with a valid C string.
                unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) }
            };
            // SAFETY: a libc call with a valid C string.
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let raw = unsafe {
                let _ = self.fd.as_raw_fd();
                libc::shm_open(self.name.as_ptr(), libc::O_RDONLY, 0)
            };
            if raw < 0 {
                let reopening = std::io::Error::last_os_error();
                #[cfg(any(target_os = "linux", target_os = "android"))]
                return self
                    .sealed()
                    .map_err(|e| format!("reopening the pose channel read-only: {reopening}; sealing it: {e}"));
                #[cfg(not(any(target_os = "linux", target_os = "android")))]
                return Err(format!("reopening the pose channel read-only: {reopening}"));
            }
            // SAFETY: open returned a fresh descriptor that is now ours.
            Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) })
        }

        /// The memfd sealed against writing, and a descriptor onto it to hand out.
        ///
        /// `F_SEAL_FUTURE_WRITE`: from now on nobody maps it for writing or writes to it, through
        /// any descriptor -- this one included -- while the mapping the ring made before the seal
        /// stays writable, which is all the writer needs. A reader cannot widen its mapping to
        /// writing either. Linux 5.1 and later: the Beam Pro has 5.10, the Deck 6.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        pub fn sealed(&self) -> Result<std::os::fd::OwnedFd, String> {
            use std::os::fd::AsRawFd;
            // SAFETY: a libc call on a descriptor we own.
            if unsafe { libc::fcntl(self.fd.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_FUTURE_WRITE) } < 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            self.fd.try_clone().map_err(|e| e.to_string())
        }

        pub fn size(&self) -> u32 {
            channel_size() as u32
        }

        /// Write one sample. `slot.seq` is ignored and set here.
        ///
        /// An ordinary seqlock: the sequence is made odd, the body written, the sequence made
        /// even again, and only then does the write index move. A reader that catches a slot
        /// mid-write sees an odd sequence, or two different ones either side of its read, and
        /// looks again.
        pub fn write(&mut self, mut slot: Slot) {
            use std::sync::atomic::{fence, Ordering};
            let index = (self.written as usize) & (SLOTS - 1);
            // SAFETY: `index` is masked into the ring, which follows the header.
            let at = unsafe { (self.memory.add(std::mem::size_of::<Header>()) as *mut Slot).add(index) };
            let seq = self.written * 2 + 1;
            // SAFETY: `at` is inside our own mapping, and only this thread writes it.
            unsafe { std::ptr::addr_of_mut!((*at).seq).write_volatile(seq) };
            // The odd sequence has to be visible before the body it guards is disturbed.
            fence(Ordering::Release);
            slot.seq = seq;
            // SAFETY: as above. `seq` is overwritten straight after, so writing all of it is fine.
            unsafe {
                std::ptr::write(at, slot);
                fence(Ordering::Release);
                std::ptr::addr_of_mut!((*at).seq).write_volatile(seq + 1);
            }
            self.written += 1;
            fence(Ordering::Release);
            // SAFETY: the header is at offset zero of our mapping.
            unsafe {
                std::ptr::addr_of_mut!((*(self.memory as *mut Header)).write_index).write_volatile(self.written)
            };
        }

        /// The newest complete sample, read the way a client reads it. For tests, and for a
        /// writer that wants to know what it last said.
        pub fn newest(&self) -> Option<Slot> {
            // SAFETY: reading our own mapping exactly as a client reads theirs.
            unsafe { read_newest(self.memory) }
        }
    }

    #[cfg(unix)]
    impl Drop for Ring {
        fn drop(&mut self) {
            // SAFETY: unmapping exactly what `new` mapped.
            unsafe { libc::munmap(self.memory as *mut libc::c_void, channel_size()) };
            // SAFETY: a libc call with a valid C string.
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            unsafe {
                libc::shm_unlink(self.name.as_ptr());
            }
        }
    }

    /// The reader's half of the seqlock, over a mapping of the channel.
    ///
    /// `None` when nothing has been written yet, or when the writer was in every slot tried —
    /// both of which a client treats the same way: use the pose it already had.
    ///
    /// # Safety
    /// `memory` must point at a mapping of at least [`channel_size`] bytes laid out as above.
    pub unsafe fn read_newest(memory: *const u8) -> Option<Slot> {
        use std::sync::atomic::{fence, Ordering};
        let header = memory as *const Header;
        let written = std::ptr::addr_of!((*header).write_index).read_volatile();
        if written == 0 {
            return None;
        }
        let slots = memory.add((*header).slots_offset as usize) as *const Slot;
        // Newest first; stepping back one is enough if the writer is mid-way through it.
        for back in 1..=2u64 {
            if written < back {
                break;
            }
            let at = slots.add(((written - back) as usize) & (SLOTS - 1));
            let before = std::ptr::addr_of!((*at).seq).read_volatile();
            fence(Ordering::Acquire);
            let body = std::ptr::read_volatile(at);
            fence(Ordering::Acquire);
            let after = std::ptr::addr_of!((*at).seq).read_volatile();
            if before % 2 == 0 && before == after {
                return Some(body);
            }
        }
        None
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_layout_is_what_the_protocol_says_it_is() {
            // The XML documents these offsets to clients written in other languages, and a
            // client reading at the wrong offset gets plausible-looking rubbish rather than an
            // error. So the numbers are checked rather than described.
            // 16 bytes of u32, then two u64 which the compiler aligns to 8.
            assert_eq!(std::mem::size_of::<Header>(), 32);
            assert_eq!(std::mem::size_of::<Slot>(), 160);
            assert_eq!(std::mem::size_of::<Eye>(), 48);
            assert_eq!(std::mem::align_of::<Slot>(), 8);
        }

        #[test]
        fn a_slot_is_field_compatible_with_openxr() {
            // The reason the wire uses OpenXR's frame and field order: an adapter should be a
            // memcpy. XrQuaternionf is four floats x,y,z,w; XrVector3f is three floats;
            // XrFovf is four floats angleLeft, angleRight, angleUp, angleDown. If these ever
            // stop being contiguous in that order, the adapter stops being free.
            let eye = Eye::default();
            let base = &eye as *const Eye as usize;
            assert_eq!(&eye.orientation as *const _ as usize - base, 0);
            assert_eq!(&eye.position as *const _ as usize - base, 16);
            assert_eq!(&eye.fov as *const _ as usize - base, 32);
        }

        #[test]
        fn the_ring_wraps_with_a_mask() {
            assert!(SLOTS.is_power_of_two());
        }

        #[cfg(unix)]
        fn sample(n: i64) -> Slot {
            Slot {
                sample_ns: n,
                predicted_ns: n + 1,
                head_orientation: [0.0, 0.0, 0.0, 1.0],
                ..Slot::default()
            }
        }

        #[cfg(unix)]
        #[test]
        fn a_written_slot_reads_back_whole() {
            let mut ring = Ring::new(c"test-poses").expect("ring");
            assert!(ring.newest().is_none(), "nothing written yet");
            ring.write(sample(111));
            let newest = ring.newest().expect("written");
            assert_eq!(newest.seq % 2, 0, "a reader would have seen a torn slot");
            assert_eq!(newest.sample_ns, 111);
            assert_eq!(newest.predicted_ns, 112);
        }

        #[cfg(unix)]
        #[test]
        fn the_ring_wraps_without_losing_the_newest() {
            let mut ring = Ring::new(c"test-poses").expect("ring");
            for n in 0..(SLOTS as i64 * 3) {
                ring.write(sample(n));
            }
            assert_eq!(ring.newest().expect("written").sample_ns, SLOTS as i64 * 3 - 1);
        }

        #[cfg(unix)]
        #[test]
        fn the_read_only_descriptor_sees_the_poses_and_cannot_change_them() {
            use std::os::fd::AsRawFd;
            let mut ring = Ring::new(c"test-poses").expect("ring");
            ring.write(sample(7));
            let ro = ring.read_only().expect("read-only descriptor");
            let size = channel_size();
            // SAFETY: mapping a descriptor we own; checked against MAP_FAILED below.
            let writable = unsafe {
                libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE,
                           libc::MAP_SHARED, ro.as_raw_fd(), 0)
            };
            assert_eq!(writable, libc::MAP_FAILED, "a launched program could overwrite the poses");
            // SAFETY: as above.
            let readable = unsafe {
                libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ, libc::MAP_SHARED, ro.as_raw_fd(), 0)
            };
            assert_ne!(readable, libc::MAP_FAILED);
            // SAFETY: a mapping of `size` bytes of this channel.
            let seen = unsafe { read_newest(readable as *const u8) }.expect("the same memory");
            assert_eq!(seen.sample_ns, 7);
            ring.write(sample(8));
            // SAFETY: as above -- and it is live, not a copy.
            let seen = unsafe { read_newest(readable as *const u8) }.expect("still the same memory");
            assert_eq!(seen.sample_ns, 8);
            // SAFETY: unmapping what was mapped above.
            unsafe { libc::munmap(readable, size) };
        }

        // Where the room may not reopen its memfd read-only (an Android app: SELinux), the
        // descriptor handed out is the sealed one: the same guarantees, and the writer goes on.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        #[test]
        fn the_sealed_descriptor_sees_the_poses_and_cannot_change_them() {
            use std::os::fd::AsRawFd;
            let mut ring = Ring::new(c"test-poses").expect("ring");
            ring.write(sample(7));
            let sealed = ring.sealed().expect("sealed descriptor");
            let size = channel_size();
            // SAFETY: mapping a descriptor we own; checked against MAP_FAILED below.
            let writable = unsafe {
                libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE,
                           libc::MAP_SHARED, sealed.as_raw_fd(), 0)
            };
            assert_eq!(writable, libc::MAP_FAILED, "a client could overwrite the poses");
            // SAFETY: a write of one byte from a local, on a descriptor we own.
            let wrote = unsafe { libc::pwrite(sealed.as_raw_fd(), [0u8].as_ptr() as *const libc::c_void, 1, 0) };
            assert!(wrote < 0, "a client could write over the poses");
            // SAFETY: as above.
            let readable = unsafe {
                libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ, libc::MAP_SHARED, sealed.as_raw_fd(), 0)
            };
            assert_ne!(readable, libc::MAP_FAILED);
            // SAFETY: changing the protection of the mapping made above.
            let widened = unsafe { libc::mprotect(readable, size, libc::PROT_READ | libc::PROT_WRITE) };
            assert!(widened < 0, "a client could make its reading mapping writable");
            // SAFETY: a mapping of `size` bytes of this channel.
            assert_eq!(unsafe { read_newest(readable as *const u8) }.expect("the same memory").sample_ns, 7);
            ring.write(sample(8));
            // SAFETY: as above -- the writer's own mapping, made before the seal, still writes.
            assert_eq!(unsafe { read_newest(readable as *const u8) }.expect("still the same memory").sample_ns, 8);
            // SAFETY: unmapping what was mapped above.
            unsafe { libc::munmap(readable, size) };
        }
    }
}

/// How a picture that is not in shared memory is named to the compositor.
///
/// Not Wayland, and here because both ends must agree on it exactly. A window whose picture
/// lives where `wl_shm` cannot carry it is given an ordinary shared-memory buffer of the
/// picture's size -- so that it is a window of the right shape like any other -- whose first
/// bytes say where the picture really is, and the compositor draws that instead.
pub mod handover {
    /// A Mac's: the buffer begins with this, then the number of a *global* `IOSurface`
    /// (four bytes), then eight bytes that are the same for every picture of one window and
    /// different for every window. All little-endian. The application rewrites the number for
    /// each picture and commits; the compositor reads it every frame, holds the surface it
    /// names -- raising its use count, which is how the application knows not to draw into it
    /// -- and lets go of the one before. "SPSF".
    pub const MAC_SURFACE_MAGIC: u32 = 0x4653_5053;
}

/// A client's connection, as the room (or the host) holds its end.
pub mod connection {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    /// What the room asks the system to hold for a client that is not reading: 4 MiB.
    pub const HELD: libc::c_int = 4 << 20;

    /// Makes the room's end of a client's connection hold far more unread events, and returns
    /// what the system granted. To be called on every stream before `insert_client`.
    ///
    /// wayland-backend keeps 4096 bytes of events for a client and no more; past that it relies
    /// on the socket, and when the socket is full too the client is disconnected (reported as
    /// "its connection closed", the client's side as "Broken pipe"). A socket holds little: on
    /// macOS 8192 bytes, so a program busy for two or three seconds under a moving pointer was
    /// dropped (SpatiMesh, 2026-11-30); on Linux 208 KiB by the kernel's count, which charges
    /// some 768 bytes for every separate write however small, so about 280 flushes -- five
    /// seconds at one a frame. Asking for more is granted in full on macOS (up to
    /// kern.ipc.maxsockbuf, 8 MiB) and up to net.core.wmem_max on Linux and Android (twice
    /// 208 KiB by default: some ten thousand flushes, minutes).
    ///
    /// The stream is also made non-blocking. A client that connects to the room's socket is
    /// already (the listener makes it so), but one end of a socket pair is not, and on macOS
    /// wayland-backend's write then waits for room where on Linux it never does (there it asks
    /// each write not to wait): the room would have stood still for a part of itself that had
    /// stopped reading -- the Mac's windows, the link to a host -- where on Linux that part is
    /// dropped. Found 2026-12-01 by this module's test hanging on littleotter.
    ///
    /// Still a limit, not its end: a client that never reads again is dropped later, as with
    /// libwayland. The other way is a buffer of the library's own that grows, which wayland-rs
    /// does not have.
    pub fn roomy(stream: &UnixStream) -> libc::c_int {
        let size = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        let mut granted: libc::c_int = 0;
        let mut len = size;
        let _ = stream.set_nonblocking(true);
        // SAFETY: the descriptor is the stream's and open; the values are c_ints of the size given.
        unsafe {
            libc::setsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF, &HELD as *const _ as *const libc::c_void, size);
            libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_SNDBUF, &mut granted as *mut _ as *mut libc::c_void, &mut len);
        }
        granted
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::Write;

        /// How many small writes (an event or two each, as a flush a frame is) fit before the
        /// socket refuses, with nobody reading.
        fn fits(roomy_first: bool) -> usize {
            let (ours, _theirs) = UnixStream::pair().unwrap();
            if roomy_first {
                roomy(&ours);
            }
            ours.set_nonblocking(true).unwrap();
            let mut ours = &ours;
            let mut writes = 0;
            while writes < 1_000_000 && ours.write(&[0u8; 32]).is_ok() {
                writes += 1;
            }
            writes
        }

        #[test]
        fn a_client_not_reading_is_held_far_longer() {
            let before = fits(false);
            let after = fits(true);
            // Before: 278 on Linux -- seconds of a moving pointer.
            assert!(before < 2_000, "a plain socket held {before} writes");
            assert!(after >= 10_000, "a roomy socket held only {after} writes");
        }

        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use wayland_server::protocol::wl_output::WlOutput;
        use wayland_server::{backend::ClientData, Display, GlobalDispatch, Dispatch};

        struct Room {
            output: Option<WlOutput>,
        }
        impl GlobalDispatch<WlOutput, ()> for Room {
            fn bind(room: &mut Self, _: &wayland_server::DisplayHandle, _: &wayland_server::Client, new: wayland_server::New<WlOutput>, _: &(), init: &mut wayland_server::DataInit<'_, Self>) {
                room.output = Some(init.init(new, ()));
            }
        }
        impl Dispatch<WlOutput, ()> for Room {
            fn request(_: &mut Self, _: &wayland_server::Client, _: &WlOutput, _: wayland_server::protocol::wl_output::Request, _: &(), _: &wayland_server::DisplayHandle, _: &mut wayland_server::DataInit<'_, Self>) {}
        }
        struct Gone(Arc<AtomicBool>);
        impl ClientData for Gone {
            fn initialized(&self, _: wayland_server::backend::ClientId) {}
            fn disconnected(&self, _: wayland_server::backend::ClientId, _: wayland_server::backend::DisconnectReason) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        /// The library itself, with a client that binds an output and then reads nothing: how
        /// many frames, each one small event and a flush, until the client is disconnected.
        fn frames_until_dropped(roomy_first: bool, most: usize) -> Option<usize> {
            let mut display = Display::<Room>::new().unwrap();
            let mut handle = display.handle();
            handle.create_global::<Room, WlOutput, ()>(4, ());
            let (server, client) = UnixStream::pair().unwrap();
            if roomy_first {
                roomy(&server);
            } else {
                // As the room's listener makes a client's connection.
                server.set_nonblocking(true).unwrap();
            }
            let gone = Arc::new(AtomicBool::new(false));
            handle.insert_client(server, Arc::new(Gone(gone.clone()))).unwrap();
            // The client, by hand: wl_display.get_registry(2), wl_registry.bind(1, "wl_output", 4, 3).
            let word = |w: u32| w.to_ne_bytes();
            let mut wire = Vec::new();
            for w in [1, (12 << 16) | 1, 2] {
                wire.extend(word(w));
            }
            for w in [2, (36 << 16), 1, 10] {
                wire.extend(word(w));
            }
            wire.extend(b"wl_output\0\0\0");
            for w in [4, 3] {
                wire.extend(word(w));
            }
            (&client).write_all(&wire).unwrap();
            let mut room = Room { output: None };
            display.dispatch_clients(&mut room).unwrap();
            let output = room.output.take().expect("the client's output was not bound");
            for frame in 0..most {
                output.done();
                let _ = display.flush_clients();
                if gone.load(Ordering::SeqCst) {
                    return Some(frame);
                }
            }
            None
        }

        #[test]
        fn the_library_drops_a_client_that_does_not_read_and_later_when_roomy() {
            // A plain socket: gone within seconds of frames (790 on Linux).
            let plain = frames_until_dropped(false, 20_000).expect("a plain socket never dropped the client");
            assert!(plain < 5_000, "dropped only at frame {plain}");
            // Ten minutes of frames at 72 a second is 43,200.
            let roomy = frames_until_dropped(true, 43_200);
            assert!(roomy.map_or(true, |at| at > plain * 10), "a roomy socket: dropped at frame {roomy:?}, a plain one at {plain}");
            eprintln!("plain: dropped at frame {plain}; roomy: {roomy:?}");
        }
    }
}
