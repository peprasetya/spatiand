//! For the tests: a stand-in for a phone's adbd on this machine's loopback, which answers as adbd does
//! or as nothing that is adbd would. (tools/stand-in-adbd.c is one on BoringSSL's own libssl, which
//! tools/old-and-new.py sets the crate against.)

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::pki_types::PrivateKeyDer;

use crate::connection::{read, write, Message, CLSE, CNXN, MAX_DATA, OKAY, OPEN, STLS, WRTE};
use crate::pair::{receive, send, Cipher, CLIENT_NAME, EXPORTED_LABEL, PEER_INFO, PEER_INFO_SIZE, SERVER_NAME, SPAKE2_MSG};
use crate::spake2::{Role, Spake2};
use crate::{pair, AdbKey, Connection};

type Tls = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;

fn key() -> AdbKey {
    AdbKey::from_pem(include_str!("../tests/data/test-adbkey.pem")).unwrap()
}

/// One caller, answered by `phone` on a thread of its own.
fn listening(phone: impl FnOnce(TcpStream) + Send + 'static) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || phone(listener.accept().unwrap().0));
    at
}

fn tls(socket: TcpStream) -> Tls {
    let (certificate, private) = spatiand_tls::cert::new_self_signed("phone").unwrap();
    let config = rustls::ServerConfig::builder_with_provider(spatiand_tls::provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], PrivateKeyDer::Pkcs8(private.into()))
        .unwrap();
    rustls::StreamOwned::new(rustls::ServerConnection::new(Arc::new(config)).unwrap(), socket)
}

/// adbd's side of a pairing with `code`, and what it says at the end in the place of its GUID.
fn pairing(socket: TcpStream, code: &str, guid: &[u8]) -> Result<Vec<u8>, String> {
    let mut tls = tls(socket);
    tls.flush().map_err(|e| e.to_string())?;
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock).map_err(|e| e.to_string())?;
    }
    let mut password = code.as_bytes().to_vec();
    let mut exported = [0u8; 64];
    tls.conn.export_keying_material(&mut exported, EXPORTED_LABEL, None).unwrap();
    password.extend_from_slice(&exported);
    let mut spake = Spake2::new(Role::Bob, SERVER_NAME, CLIENT_NAME, &password);
    let theirs = receive(&mut tls, SPAKE2_MSG)?;
    send(&mut tls, SPAKE2_MSG, &spake.message())?;
    let mut cipher = Cipher::new(&spake.finish(&theirs).ok_or("no point")?);
    let info = cipher.open(receive(&mut tls, PEER_INFO)?).ok_or("another code")?;
    let mut mine = vec![0u8; PEER_INFO_SIZE];
    mine[..guid.len()].copy_from_slice(guid);
    send(&mut tls, PEER_INFO, &cipher.seal(mine))?;
    Ok(info)
}

/// adbd's side of a connection, up to where a service is opened: that and the number it is opened by.
fn connected(mut socket: TcpStream) -> (Tls, Message) {
    assert_eq!(read(&mut socket).unwrap().command, CNXN);
    write(&mut socket, STLS, 0x0100_0000, 0, &[]).unwrap();
    assert_eq!(read(&mut socket).unwrap().command, STLS);
    let mut tls = tls(socket);
    write(&mut tls, CNXN, 0x0100_0001, MAX_DATA, b"device::ro.product.name=made-up;features=cmd").unwrap();
    let open = read(&mut tls).unwrap();
    assert_eq!(open.command, OPEN);
    (tls, open)
}

#[test]
fn a_phone_is_paired_with_by_its_code_and_by_no_other() {
    let (heard, info) = std::sync::mpsc::channel();
    let at = listening(move |socket| heard.send(pairing(socket, "482915", b"\x01made-up-guid")).unwrap());
    assert_eq!(pair(at, "482915", &key(), "spatiand@test").unwrap(), "made-up-guid");
    let info = info.recv().unwrap().unwrap();
    assert!(info.starts_with(b"\0QAAAADFWe90vvQlA"), "the key as adb writes it");

    let at = listening(|socket| drop(pairing(socket, "482915", b"\x01guid")));
    let said = pair(at, "482916", &key(), "spatiand@test").unwrap_err();
    assert!(!said.contains("48291"), "{said}");

    // Not a GUID, though sealed by the right code.
    let at = listening(|socket| drop(pairing(socket, "482915", b"\x07what")));
    assert!(pair(at, "482915", &key(), "spatiand@test").unwrap_err().contains("other than its GUID"));
}

/// A command's output, and the messages that are not of it passed over: of a stream never opened, of
/// none, of one said to be ready twice.
#[test]
fn a_command_is_given_its_own_output_alone() {
    let at = listening(|socket| {
        let (mut tls, open) = connected(socket);
        assert_eq!(open.data, b"exec:echo hello\0");
        for (command, from, to, data) in [
            (WRTE, 9, open.arg0 + 7, &b"another's"[..]),
            (CLSE, 9, 0, b""),
            (OKAY, 0, open.arg0, b""),
            (OKAY, 5, open.arg0, b""),
            (OPEN, 6, open.arg0, b"what no phone asks"),
            (WRTE, 5, open.arg0, b"hel"),
            (CLSE, 9, open.arg0 + 7, b""),
            (WRTE, 5, open.arg0, b""),
            (WRTE, 5, open.arg0, b"lo"),
            (CLSE, 5, open.arg0, b""),
            (CLSE, 5, open.arg0, b""),
        ] {
            write(&mut tls, command, from, to, data).unwrap();
        }
        // The next command after it, on a stream of its own.
        let again = loop {
            let m = read(&mut tls).unwrap();
            if m.command == OPEN {
                break m;
            }
        };
        assert_eq!(again.arg0, open.arg0 + 1);
        write(&mut tls, WRTE, 6, again.arg0, b"two").unwrap();
        write(&mut tls, CLSE, 6, again.arg0, b"").unwrap();
        let _ = tls.read(&mut [0; 64]);
    });
    let mut adb = Connection::connect(at, &key()).unwrap();
    assert!(adb.banner.starts_with("device::"));
    assert_eq!(adb.exec("echo hello").unwrap(), b"hello");
    assert_eq!(adb.exec("echo two").unwrap(), b"two");
}

/// What answers at the port and is no adbd that can be spoken to.
#[test]
fn an_answer_that_is_not_adbs_is_an_error_at_once() {
    let refused = |phone: fn(TcpStream)| {
        let began = Instant::now();
        let said = Connection::connect(listening(phone), &key()).err().expect("connected");
        assert!(began.elapsed() < Duration::from_secs(3), "{:?}: {said}", began.elapsed());
        said
    };
    refused(|_| {});
    refused(|mut socket| write(&mut socket, 0x4854_5541, 1, 0, b"token").unwrap());
    refused(|mut socket| write(&mut socket, CLSE, 0, 0, b"").unwrap());
    refused(|mut socket| socket.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").unwrap());
    refused(|mut socket| write(&mut socket, STLS, 0, 0, b"").unwrap());
    refused(|mut socket| {
        write(&mut socket, STLS, 0, 0, b"").unwrap();
        write(&mut socket, STLS, 0, 0, b"").unwrap();
        write(&mut socket, CNXN, 0, 0, b"in the clear").unwrap();
        let _ = socket.read(&mut [0; 4096]);
    });
    refused(|mut socket| {
        // A length it will not send, and one past what was agreed.
        let mut message = Vec::new();
        for word in [STLS, 0, 0, u32::MAX, 0, !STLS] {
            message.extend_from_slice(&word.to_le_bytes());
        }
        socket.write_all(&message).unwrap();
    });
}

/// **Whoever answers a byte now and then does not hold the caller for good** (hunt 27): each byte was
/// waited for twenty seconds anew, and a port on the phone is any application's to listen at.
#[test]
fn an_answer_a_byte_at_a_time_ends_in_time() {
    fn dripping(mut socket: TcpStream) {
        let mut message = Vec::new();
        write(&mut message, STLS, 0, 1000, &[0; 1000]).unwrap();
        for byte in message {
            if socket.write_all(&[byte]).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    let within = Duration::from_secs(1);
    let began = Instant::now();
    assert!(Connection::connect_within(listening(dripping), &key(), within).is_err());
    assert!(crate::pair::pair_within(listening(dripping), "482915", &key(), "spatiand@test", within).is_err());
    assert!(began.elapsed() < within * 3, "{:?}", began.elapsed());
}

/// **What a command writes without end is not kept without end.**
#[test]
fn a_command_that_goes_on_writing_is_given_up_on() {
    let at = listening(|socket| {
        let (mut tls, open) = connected(socket);
        let much = vec![b'y'; MAX_DATA as usize];
        while write(&mut tls, WRTE, 5, open.arg0, &much).is_ok() {}
    });
    let said = Connection::connect(at, &key()).unwrap().exec("yes").unwrap_err();
    assert!(said.contains("more than"), "{said}");
}

/// Both protocols' messages, changed by chance: an error or a message, and no memory by a length that
/// was not sent. (`ANY_BYTES` of each, `ANY_SEED` for others.)
#[test]
fn whatever_comes_for_a_message() {
    let number = |name: &str, otherwise| std::env::var(name).ok().and_then(|n| n.parse::<u64>().ok()).unwrap_or(otherwise);
    let mut state = number("ANY_SEED", 1);
    let mut chance = move |n: usize| {
        state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        (state >> 33) as usize % n
    };
    let (mut of_adb, mut of_pairing) = (Vec::new(), Vec::new());
    for (command, data) in [(CNXN, &b"device::"[..]), (OKAY, b""), (WRTE, b"what it wrote"), (CLSE, b"")] {
        write(&mut of_adb, command, 1, 2, data).unwrap();
    }
    for size in [0, 32, 200] {
        send(&mut of_pairing, SPAKE2_MSG, &vec![7; size]).unwrap();
    }
    let mut cipher = Cipher::new(&[3; 64]);
    let (mut read_well, mut most) = (0, 0);
    for case in 0..number("ANY_BYTES", 4000) {
        let mut bytes = if case % 2 == 0 { of_adb.clone() } else { of_pairing.clone() };
        for _ in 0..1 + chance(4) {
            let at = chance(bytes.len());
            match chance(5) {
                0 => bytes[at] ^= 1 << chance(8),
                1 => bytes[at] = [0, 1, 0x7f, 0x80, 0xff][chance(5)],
                2 => bytes.truncate(at.max(1)),
                3 => bytes.insert(at, chance(256) as u8),
                _ => drop(bytes.drain(at..(at + chance(30)).min(bytes.len()).max(at + 1).min(bytes.len()))),
            }
            if bytes.is_empty() {
                bytes.push(0);
            }
        }
        let mut from = &bytes[..];
        if case % 2 == 0 {
            while let Ok(m) = read(&mut from) {
                assert!(m.data.len() <= bytes.len());
                read_well += 1;
            }
        } else {
            while let Ok(payload) = receive(&mut from, SPAKE2_MSG) {
                assert!(payload.len() <= bytes.len());
                assert!(cipher.open(payload.clone()).is_none());
                Spake2::new(Role::Alice, CLIENT_NAME, SERVER_NAME, b"x").finish(&payload);
                read_well += 1;
            }
        }
        most = most.max(bytes.len());
        let _ = AdbKey::from_pkcs8(&bytes);
    }
    println!("adb: {read_well} messages read of what was changed, {most} bytes the longest");
}

/// A key's file changed or cut off: no key, or one that can be presented.
#[test]
fn whatever_is_in_a_keys_file() {
    let body: String = include_str!("../tests/data/test-adbkey.pem").lines().filter(|l| !l.starts_with("-----")).collect();
    let der = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).unwrap();
    for cut in [0, 1, 26, der.len() / 2, der.len() - 1] {
        assert!(AdbKey::from_pkcs8(&der[..cut]).is_err());
    }
    let mut taken = 0;
    for at in 0..der.len() {
        let mut changed = der.clone();
        changed[at] ^= 0x41;
        if let Ok(key) = AdbKey::from_pkcs8(&changed) {
            key.public_key("spatiand@test");
            let _ = key.certificate();
            taken += 1;
        }
    }
    println!("{taken} of {} changed keys were taken", der.len());
}
