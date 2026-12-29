//! The two ends of the link, reduced to what its TLS library does, so that a build of one library's
//! can be held against another's -- a device not yet updated against a host that is -- and what each
//! costs be measured.
//!
//! ```text
//! tls-ends server <identity folder> <address> <the client's fingerprint | any> [connections]
//! tls-ends client <identity folder> <address> <the server's fingerprint> [MiB each way] [datagrams]
//! tls-ends name <identity folder>
//! ```
//!
//! The client says what it did: the handshake's time, a message there and back, bulk by a stream
//! each way with a change of keys in the middle, datagrams of the size pictures go in, and a second
//! connection from the same endpoint (which TLS may resume). Any wrong byte ends it with an error.
//! It uses only what the crate has had since 2026-12, so that the same file builds in an older
//! tree: tools/old-and-new.py does that.

use std::net::SocketAddr;
use std::time::Instant;

use spatiand_stream::transport::{self, Trust};
use spatiand_stream::{Fingerprint, Identity};

const DATAGRAM: usize = 1200;

fn byte(at: usize) -> u8 {
    (at.wrapping_mul(131) >> 3) as u8
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = std::path::PathBuf::from(&args[1]);
    let identity = Identity::load_or_create(&folder).expect("an identity");
    let number = |i: usize, or: usize| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(or);
    match args[0].as_str() {
        "name" => println!("{}", identity.fingerprint()),
        "server" => serve(&identity, args[2].parse().unwrap(), &args[3], number(4, 2)).await,
        "client" => call(&identity, args[2].parse().unwrap(), args[3].parse().unwrap(), number(4, 256), number(5, 100_000)).await,
        other => panic!("server, client or name, not {other}"),
    }
}

async fn serve(identity: &Identity, at: SocketAddr, whom: &str, connections: usize) {
    let trust = match whom {
        "any" => Trust::Anyone,
        one => Trust::Paired(vec![one.parse().expect("a fingerprint")]),
    };
    let endpoint = transport::server(at, identity, trust).expect("a server");
    println!("server listens");
    for _ in 0..connections {
        let connection = match endpoint.accept().await.expect("an incoming connection").await {
            Ok(connection) => connection,
            Err(e) => {
                println!("server refused: {e}");
                continue;
            }
        };
        println!("server met {}", transport::peer_fingerprint(&connection).expect("a certificate"));
        // Datagrams are counted, and the count sent when asked for.
        let heard = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (count, on) = (heard.clone(), connection.clone());
        tokio::spawn(async move {
            while let Ok(datagram) = on.read_datagram().await {
                assert!(datagram.iter().enumerate().all(|(i, b)| *b == byte(i)), "a datagram came out wrong");
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        });
        while let Ok((mut send, mut recv)) = connection.accept_bi().await {
            let mut kind = [0u8; 9];
            recv.read_exact(&mut kind).await.expect("what is asked");
            let size = u64::from_be_bytes(kind[1..].try_into().unwrap()) as usize;
            match kind[0] {
                b'e' => {
                    let all = recv.read_to_end(1 << 20).await.expect("the message");
                    send.write_all(&all).await.unwrap();
                }
                b'u' => {
                    let wrong = read_checked(&mut recv).await;
                    assert_eq!(wrong, Ok(size), "what came up");
                    send.write_all(&[1]).await.unwrap();
                }
                b'd' => write_all(&connection, &mut send, size).await,
                b'c' => send.write_all(&(heard.load(std::sync::atomic::Ordering::Relaxed) as u64).to_be_bytes()).await.unwrap(),
                other => panic!("asked for {other}"),
            }
            send.finish().unwrap();
        }
        println!("server: that one left");
    }
}

/// `size` bytes, the keys changed in the middle.
async fn write_all(connection: &quinn::Connection, send: &mut quinn::SendStream, size: usize) {
    let block: Vec<u8> = (0..1 << 16).map(byte).collect();
    let mut left = size;
    while left > 0 {
        let n = left.min(block.len());
        send.write_all(&block[..n]).await.unwrap();
        if left > size / 2 && left - n <= size / 2 {
            connection.force_key_update();
        }
        left -= n;
    }
}

async fn read_checked(recv: &mut quinn::RecvStream) -> Result<usize, String> {
    let mut at = 0usize;
    let block: Vec<u8> = (0..1 << 16).map(byte).collect();
    while let Some(chunk) = recv.read_chunk(1 << 20, true).await.map_err(|e| e.to_string())? {
        let mut rest = &chunk.bytes[..];
        while !rest.is_empty() {
            let from = at % block.len();
            let n = rest.len().min(block.len() - from);
            if rest[..n] != block[from..from + n] {
                return Err(format!("wrong by byte {at}"));
            }
            at += n;
            rest = &rest[n..];
        }
    }
    Ok(at)
}

async fn ask(connection: &quinn::Connection, kind: u8, size: usize) -> (quinn::SendStream, quinn::RecvStream) {
    let (mut send, recv) = connection.open_bi().await.expect("a stream");
    let mut head = vec![kind];
    head.extend((size as u64).to_be_bytes());
    send.write_all(&head).await.unwrap();
    (send, recv)
}

async fn call(identity: &Identity, at: SocketAddr, whom: Fingerprint, mib: usize, datagrams: usize) {
    let endpoint = transport::client(identity, whom).expect("a client");
    for round in 1..=2 {
        let began = Instant::now();
        let connection = match endpoint.connect(at, "spatiand").expect("a connection").await {
            Ok(connection) => connection,
            Err(e) => {
                println!("client could not connect: {e}");
                std::process::exit(1);
            }
        };
        println!("client: handshake {round} in {:.2} ms", began.elapsed().as_secs_f64() * 1e3);
        assert_eq!(transport::peer_fingerprint(&connection), Some(whom));

        let (mut send, mut recv) = ask(&connection, b'e', 0).await;
        let message: Vec<u8> = (0..70_000).map(byte).collect();
        send.write_all(&message).await.unwrap();
        send.finish().unwrap();
        assert_eq!(recv.read_to_end(1 << 20).await.unwrap(), message, "the message there and back");

        if round == 1 {
            let size = mib << 20;
            let began = Instant::now();
            let (mut send, mut recv) = ask(&connection, b'u', size).await;
            write_all(&connection, &mut send, size).await;
            send.finish().unwrap();
            assert_eq!(recv.read_to_end(8).await.unwrap(), [1]);
            println!("client: {mib} MiB up, {:.0} MiB/s", mib as f64 / began.elapsed().as_secs_f64());
            let began = Instant::now();
            let (mut send, mut recv) = ask(&connection, b'd', size).await;
            send.finish().unwrap();
            assert_eq!(read_checked(&mut recv).await, Ok(size), "what came down");
            println!("client: {mib} MiB down, {:.0} MiB/s", mib as f64 / began.elapsed().as_secs_f64());

            let one: Vec<u8> = (0..DATAGRAM.min(connection.max_datagram_size().unwrap_or(DATAGRAM))).map(byte).collect();
            for _ in 0..datagrams {
                connection.send_datagram_wait(one.clone().into()).await.expect("a datagram");
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let (mut send, mut recv) = ask(&connection, b'c', 0).await;
            send.finish().unwrap();
            let had = u64::from_be_bytes(recv.read_to_end(8).await.unwrap().try_into().unwrap());
            println!("client: {had} of {datagrams} datagrams of {} bytes arrived", one.len());
        }
        connection.close(0u32.into(), b"done");
        endpoint.wait_idle().await;
    }
    println!("client: all as it should be");
}
