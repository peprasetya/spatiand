//! Minimal hidraw access — enumeration by sysfs, blocking reads with a timeout.
//!
//! Deliberately not using libudev or hidapi. Everything needed is three lines of
//! `/sys/class/hidraw/*/device/uevent`, and on the Steam Deck the glasses' nodes already
//! carry an ACL granting the desktop user read/write, so there is no udev rule to install
//! and no root to acquire. Fewer C dependencies also means the crate cross-builds anywhere.
//!
//! The one non-obvious part is the report-id byte. Linux `write(2)` on a hidraw node treats
//! the first byte as the report number; devices that do not use numbered reports — these
//! glasses included — need a leading `0x00` which the kernel strips before it hits the wire.
//! Omitting it silently sends a packet shifted by one byte.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::{HmdError, Result};

/// One hidraw node belonging to a USB HID device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidNode {
    pub path: PathBuf,
    pub vid: u16,
    pub pid: u16,
    /// USB interface number, recovered from the `HID_PHYS` suffix (`…/inputN`).
    ///
    /// This is the only field that discriminates the glasses' interfaces: IMU, MCU and the
    /// unidentified third interface all report the same HID usage page (`0x0041`), so usage
    /// cannot be used to tell them apart.
    pub interface: u8,
    /// Which device it is an interface of: where that one is plugged in, `HID_PHYS` without its
    /// suffix. The same for every interface of one device, and another for another of its kind.
    pub device: String,
}

/// Enumerate every hidraw node on the system.
pub fn enumerate() -> Vec<HidNode> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/hidraw") else {
        return out;
    };
    for entry in entries.flatten() {
        let uevent = entry.path().join("device/uevent");
        let Ok(text) = std::fs::read_to_string(&uevent) else {
            continue;
        };
        if let Some(node) = parse_uevent(&text, entry.file_name().to_string_lossy().as_ref()) {
            out.push(node);
        }
    }
    out.sort_by_key(|node| number(&node.path));
    out
}

/// A node's number: `hidraw9` comes before `hidraw10`, which by their letters it does not.
fn number(path: &Path) -> (usize, PathBuf) {
    let digits = path.to_string_lossy().chars().rev().take_while(char::is_ascii_digit).count();
    (digits, path.into())
}

/// Two interfaces **of one and the same device** of a kind, the first of it that has both. With two
/// identical ones plugged in, each interface looked for by itself was found on either of them.
pub fn find_both(nodes: &[HidNode], vid: u16, pid: u16, interfaces: [u8; 2]) -> std::result::Result<[&HidNode; 2], u8> {
    let ours = || nodes.iter().filter(move |n| n.vid == vid && n.pid == pid);
    crate::both(|interface| ours().filter(move |n| n.interface == interface), |n| &n.device, interfaces)
}

/// Split out from [`enumerate`] so the parsing can be tested without sysfs.
fn parse_uevent(text: &str, node_name: &str) -> Option<HidNode> {
    let mut vid_pid = None;
    let mut interface = None;
    let mut device = "";
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("HID_ID=") {
            // "bus:VVVVVVVV:PPPPPPPP", all hex, vendor and product zero-padded to 8.
            let mut parts = v.split(':');
            let _bus = parts.next()?;
            let vid = u32::from_str_radix(parts.next()?.trim(), 16).ok()? as u16;
            let pid = u32::from_str_radix(parts.next()?.trim(), 16).ok()? as u16;
            vid_pid = Some((vid, pid));
        } else if let Some(v) = line.strip_prefix("HID_PHYS=") {
            // e.g. "usb-0000:04:00.3-1/input3"
            if let Some((of, n)) = v.rsplit_once("/input") {
                device = of;
                interface = n.trim().parse::<u8>().ok();
            }
        }
    }
    let (vid, pid) = vid_pid?;
    Some(HidNode {
        path: Path::new("/dev").join(node_name),
        vid,
        pid,
        // A device with a single interface may omit the suffix; treat that as interface 0.
        interface: interface.unwrap_or(0),
        device: device.into(),
    })
}

/// Find the node for a specific device and interface.
pub fn find(vid: u16, pid: u16, interface: u8) -> Option<HidNode> {
    enumerate()
        .into_iter()
        .find(|n| n.vid == vid && n.pid == pid && n.interface == interface)
}

/// An open hidraw node.
pub struct HidDevice {
    file: File,
    path: PathBuf,
}

impl HidDevice {
    pub fn open(node: &HidNode) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&node.path)
            .map_err(|source| HmdError::Io {
                path: node.path.display().to_string(),
                source,
            })?;
        Ok(Self {
            file,
            path: node.path.clone(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Write one output report, prefixing the report-id byte these devices require.
    pub fn write_report(&mut self, payload: &[u8]) -> Result<()> {
        let mut buf = Vec::with_capacity(payload.len() + 1);
        buf.push(0x00);
        buf.extend_from_slice(payload);
        self.file.write_all(&buf).map_err(|source| HmdError::Io {
            path: self.path.display().to_string(),
            source,
        })
    }

    /// Read one input report, waiting at most `timeout`.
    ///
    /// `Ok(None)` means the timeout expired — a normal, non-error outcome that callers use
    /// to stay responsive to shutdown.
    pub fn read_report(&mut self, buf: &mut [u8], timeout: Duration) -> Result<Option<usize>> {
        if !self.wait_readable(timeout)? {
            return Ok(None);
        }
        match self.file.read(buf) {
            // No report is nothing long: the end of it.
            Ok(0) if !buf.is_empty() => Err(self.gone()),
            Ok(n) => Ok(Some(n)),
            // A device unplugged mid-read surfaces here; the caller turns it into
            // HmdEvent::Disconnected rather than a hard failure.
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(source) => Err(HmdError::Io {
                path: self.path.display().to_string(),
                source,
            }),
        }
    }

    fn gone(&self) -> HmdError {
        HmdError::Io {
            path: self.path.display().to_string(),
            source: std::io::Error::new(std::io::ErrorKind::NotConnected, "it is gone"),
        }
    }

    fn wait_readable(&self, timeout: Duration) -> Result<bool> {
        let mut fds = [libc::pollfd {
            fd: self.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        // poll(2) takes milliseconds; clamp so a very long Duration cannot overflow into a
        // negative (which would mean "block forever" and hang shutdown).
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 1, ms) };
        if rc < 0 {
            let source = std::io::Error::last_os_error();
            // A signal during poll is not a failure; report "nothing ready" and let the
            // caller come round again.
            if source.kind() == std::io::ErrorKind::Interrupted {
                return Ok(false);
            }
            return Err(HmdError::Io {
                path: self.path.display().to_string(),
                source,
            });
        }
        // The device is gone, and there is nothing of it left to read. Said, or whoever reads it
        // hears "nothing yet" for ever.
        if fds[0].revents & libc::POLLIN == 0 && fds[0].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return Err(self.gone());
        }
        Ok(rc > 0 && fds[0].revents & libc::POLLIN != 0)
    }
}

/// CRC-32/ISO-HDLC — the ordinary zlib/PNG CRC32.
///
/// Both glasses protocols check every packet with this. Getting it wrong yields one constant
/// 12-byte rejection reply, which is easy to mistake for "the device ignored me".
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_has_gone_is_not_one_with_nothing_to_say() {
        // A pipe in the node's place: its other end closed, it hangs up as a node does whose device
        // was unplugged.
        let (reader, mut writer) = std::io::pipe().unwrap();
        let file = File::from(std::os::fd::OwnedFd::from(reader));
        let mut device = HidDevice { file, path: "a pipe".into() };
        let mut buf = [0u8; 8];
        assert!(matches!(device.read_report(&mut buf, Duration::ZERO), Ok(None)), "there, and silent");
        writer.write_all(&[1, 2, 3]).unwrap();
        drop(writer);
        assert!(matches!(device.read_report(&mut buf, Duration::ZERO), Ok(Some(3))), "what it said first");
        assert!(device.read_report(&mut buf, Duration::ZERO).is_err(), "and then that it is gone");
    }

    #[test]
    fn crc_matches_the_documented_capture() {
        // docs/xreal-air.md §5: `aa c5 d1 21 42 04 00 19 01` is a real capture the device
        // acted on. If this fails, nothing else in the protocol will work.
        let body = [0x04u8, 0x00, 0x19, 0x01];
        assert_eq!(crc32(&body).to_le_bytes(), [0xc5, 0xd1, 0x21, 0x42]);
    }

    #[test]
    fn parses_a_real_deck_uevent() {
        // Captured verbatim from the Steam Deck with the glasses attached.
        let text = "DRIVER=hid-generic\n\
                    HID_ID=0003:00003318:00000424\n\
                    HID_NAME=Vendor Air\n\
                    HID_PHYS=usb-0000:04:00.3-1/input3\n\
                    HID_UNIQ=A00011:32:00\n\
                    MODALIAS=hid:b0003g0001v00003318p00000424\n";
        let node = parse_uevent(text, "hidraw4").expect("should parse");
        assert_eq!(node.vid, 0x3318);
        assert_eq!(node.pid, 0x0424);
        assert_eq!(node.interface, 3);
        assert_eq!(node.path, Path::new("/dev/hidraw4"));
        assert_eq!(node.device, "usb-0000:04:00.3-1");
    }

    /// Two identical pairs, one on hidraw7 to 10 and one on 11 to 14, or with the numbers a replug
    /// leaves: what reads the head and what drives the screen are always of one pair.
    #[test]
    fn of_two_identical_pairs_both_interfaces_are_of_one() {
        let node = |number: u32, port: u32, interface: u8| {
            let text = format!("HID_ID=0003:00003318:00000424\nHID_PHYS=usb-0000:04:00.3-{port}/input{interface}\n");
            parse_uevent(&text, &format!("hidraw{number}")).unwrap()
        };
        let found = |mut nodes: Vec<HidNode>| {
            nodes.sort_by_key(|n| self::number(&n.path));
            find_both(&nodes, 0x3318, 0x0424, [3, 4])
                .map(|[imu, mcu]| (imu.path.to_str().unwrap().to_owned(), mcu.path.to_str().unwrap().to_owned()))
        };
        let pair = |a: &str, b: &str| Ok((format!("/dev/hidraw{a}"), format!("/dev/hidraw{b}")));
        let other = || [node(11, 2, 3), node(12, 2, 4)];
        assert_eq!(found([vec![node(9, 1, 3), node(10, 1, 4)], other().into()].concat()), pair("9", "10"));
        // The first one's other interface came back to a lower number, or later than all.
        assert_eq!(found([vec![node(13, 1, 3), node(2, 1, 4)], other().into()].concat()), pair("11", "12"));
        // One of which only half is there yet is passed over for one that is whole.
        assert_eq!(found([vec![node(9, 1, 3)], other().into()].concat()), pair("11", "12"));
        // And with no whole one, it is said which is missing.
        assert_eq!(found(vec![node(9, 1, 3), node(12, 2, 4)]), Err(4));
        assert_eq!(found(vec![node(12, 2, 4)]), Err(3));
    }

    #[test]
    fn nodes_are_taken_in_the_order_of_their_numbers() {
        let mut paths = ["hidraw10", "hidraw9", "hidraw11", "hidraw2"].map(|n| Path::new("/dev").join(n));
        paths.sort_by_key(|p| number(p));
        assert_eq!(paths, ["hidraw2", "hidraw9", "hidraw10", "hidraw11"].map(|n| Path::new("/dev").join(n)));
    }

    #[test]
    fn parses_the_steam_controller_uevent() {
        let text = "DRIVER=hid-steam\n\
                    HID_ID=0003:000028DE:00001205\n\
                    HID_NAME=Valve Software Steam Controller\n\
                    HID_PHYS=usb-0000:04:00.4-3/input2\n";
        let node = parse_uevent(text, "hidraw3").expect("should parse");
        assert_eq!((node.vid, node.pid, node.interface), (0x28DE, 0x1205, 2));
    }

    #[test]
    fn missing_phys_defaults_to_interface_zero() {
        let text = "HID_ID=0003:00001234:00005678\nHID_PHYS=\n";
        let node = parse_uevent(text, "hidraw9").expect("should parse");
        assert_eq!(node.interface, 0);
    }
}
