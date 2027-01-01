//! A session that is told what to do, a line at a time: for a rig that uses a host's windows as a
//! person does, and looks at them (`tools/host-programs-e2e.py`).
//!
//! ```text
//! driven-session <host:port> <fingerprint>
//! ```
//!
//! What it reads, a line each:
//!
//! ```text
//! {"Launch":{"app":"editor"}}       any `ClientMessage`, as JSON: said to the host, on the one stream that
//!                                   a session says everything on, in this order
//! shot 3 /tmp/three.hevc            window 3's pictures from its newest key frame on, into that file: its
//!                                   last is the window as this session has it. Answered with `shot 3 <pictures>`
//! give /tmp/file image/png 7 8000000
//!                                   what is in the file, to whom asked for the clipboard as an `image/png`, in
//!                                   pieces under the number 7 -- or `-`: whole -- and no faster than so many bytes
//!                                   a second, as a link would: 0 is as fast as it goes
//! ```
//!
//! What it writes: `this probe is <fingerprint>`, `connected`, every `HostMessage` as a line of JSON (but for the
//! catalogue's icons, left out), and `picture <window> <bytes> <key>` for each.
//! It ends when there is nothing more to read, saying goodbye.

use std::collections::HashMap;
use std::time::Duration;

use spatiand_stream::link::hear;
use spatiand_stream::video::{Arrival, Packet, Reassembler};
use spatiand_stream::{ClientMessage, Codec, Fingerprint, HostMessage, Identity, WindowId};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let identity = Identity::load_or_create(&std::env::temp_dir().join("spatiand-probe-session")).expect("an identity");
    println!("this probe is {}", identity.fingerprint());
    let (Some(address), Some(host)) = (args.first().and_then(|a| a.parse().ok()), args.get(1).and_then(|f| f.parse::<Fingerprint>().ok())) else {
        eprintln!("driven-session <address:port> <fingerprint>");
        std::process::exit(2);
    };
    let endpoint = spatiand_stream::transport::client(&identity, host).expect("a client");
    let connection = endpoint.connect(address, "spatiand").expect("an attempt").await.expect("the host to accept this session");
    println!("connected");

    let mut says = connection.open_uni().await.expect("a stream");
    says.write_all(&spatiand_stream::CONTROL_MAGIC).await.expect("the host listens");
    let hello = ClientMessage::Hello {
        version: spatiand_stream::VERSION,
        codecs: vec![Codec::H265, Codec::Av1, Codec::H264],
        max_size: (3840, 2160),
        refresh_mhz: 72_000,
        session: "driven".into(),
    };
    say(&mut says, &hello).await;

    let (read, mut lines) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || std::io::stdin().lines().map_while(Result::ok).all(|line| read.send(line).is_ok()));
    let control = connection.accept_uni().await.expect("a control stream");
    let mut control = Box::pin(hear(control));
    let mut windows: HashMap<u16, (Reassembler, Vec<u8>, u32)> = HashMap::new();
    loop {
        tokio::select! {
            line = lines.recv() => {
                let Some(line) = line else { break };
                let mut words = line.split(' ');
                if let (Some("shot"), Some(window), Some(to)) = (words.next(), words.next().and_then(|w| w.parse().ok()), words.next()) {
                    let (bytes, pictures) = windows.get(&window).map_or((&[][..], 0), |(_, bytes, pictures)| (&bytes[..], *pictures));
                    std::fs::write(to, bytes).expect("writes");
                    println!("shot {window} {pictures}");
                } else if let Some([file, mime_type, pieces, rate]) = line.strip_prefix("give ").map(|rest| rest.split(' ').collect::<Vec<_>>()).as_deref() {
                    let (bytes, rate) = (std::fs::read(file).expect("reads"), rate.parse().unwrap_or(0.0));
                    let began = tokio::time::Instant::now();
                    let mut said = 0;
                    for piece in spatiand_stream::clipboard::answer(mime_type.to_string(), pieces.parse().ok(), bytes) {
                        for some in written(&ClientMessage::Clipboard(piece)).chunks(16 << 10) {
                            let _ = says.write_all(some).await;
                            said += some.len();
                            if rate > 0.0 {
                                tokio::time::sleep_until(began + Duration::from_secs_f64(said as f64 / rate)).await;
                            }
                        }
                    }
                } else {
                    match serde_json::from_str::<ClientMessage>(&line) {
                        Ok(message) => say(&mut says, &message).await,
                        Err(e) => println!("not understood: {e}"),
                    }
                }
            }
            message = &mut control => {
                let Some((message, rest)) = message else { break };
                control = Box::pin(hear(rest));
                let message = match message {
                    HostMessage::Catalog { mut apps } => {
                        apps.iter_mut().for_each(|app| app.icon_png = None);
                        HostMessage::Catalog { apps }
                    }
                    other => other,
                };
                println!("{}", serde_json::to_string(&message).expect("encodes"));
            }
            datagram = connection.read_datagram() => {
                let Ok(datagram) = datagram else { break };
                let Some(packet) = Packet::read(&datagram) else { continue };
                let window = packet.window;
                let (reassembler, bytes, pictures) = windows.entry(window).or_default();
                match reassembler.accept(&packet) {
                    Arrival::Frame(frame) => {
                        if frame.keyframe {
                            bytes.clear();
                            *pictures = 0;
                        }
                        bytes.extend_from_slice(&frame.bytes);
                        *pictures += 1;
                        println!("picture {window} {} {}", frame.bytes.len(), if frame.keyframe { "key" } else { "-" });
                    }
                    Arrival::Lost(_) => say(&mut says, &ClientMessage::WantKeyframe { window: WindowId(window.into()) }).await,
                    Arrival::Partial | Arrival::Stale => {}
                }
            }
        }
    }
    say(&mut says, &ClientMessage::Detach).await;
    let _ = says.finish();
    let _ = tokio::time::timeout(Duration::from_millis(500), says.stopped()).await;
    connection.close(0u32.into(), b"done");
    endpoint.wait_idle().await;
}

/// A message as it goes on the stream: how long it is, and itself.
fn written(message: &ClientMessage) -> Vec<u8> {
    let bytes = spatiand_stream::to_bytes(message).expect("encodes");
    [&(bytes.len() as u32).to_le_bytes()[..], &bytes].concat()
}

async fn say(stream: &mut quinn::SendStream, message: &ClientMessage) {
    let _ = stream.write_all(&written(message)).await;
}
