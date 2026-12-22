//! A session, with no headset attached: connect to a host, ask for an application, and write
//! down what arrives.
//!
//! This is the other end of the link reduced to the part that can be checked without a
//! compositor, a GPU or a person wearing anything. It proves the things that are hard to see
//! from the host's side: that the pairing holds, that control messages arrive in order, that
//! frames reassemble from their pieces, and that what comes out is a video file that plays.
//!
//! ```text
//! probe-session <host:port> <fingerprint> [--launch chrome] [--out /tmp/seen.hevc] [--seconds 20] [--menu [--menu-window n]]
//!               [--links] [--refresh 72000] [--pad] [--force-quit <app>] [--hold-key <evdev code>]
//! ```
//!
//! `--links` says that this session opens links, as one built before `LinkHad` does: what it is sent
//! is written down like everything else, and it never says that it has one.
//!
//! The last four are what a host does besides windows, said as a session says them and to be
//! read in the host's log: `--refresh` is the display's rate in the `Hello`, in millihertz;
//! `--pad` holds a button and a stick three seconds in and lets go a second later;
//! `--force-quit` asks for that application to be killed five seconds in; `--hold-key` presses
//! a key in the first window shown, five seconds in, and leaves without letting go of it --
//! which the host has to do.
//!
//! The fingerprint is the host's, from `spatiand-host --fingerprint`. This probe's own
//! fingerprint is printed when it starts, which is what a host pairs with.

use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

use spatiand_stream::video::{Arrival, Packet, Reassembler};
use spatiand_stream::{ClientMessage, Fingerprint, HostMessage, Identity};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let (Some(address), Some(fingerprint)) = (args.first(), args.get(1)) else {
        eprintln!("probe-session <host:port> <fingerprint> [--launch <app>] [--out <file>] [--seconds n]");
        std::process::exit(2);
    };
    let host: Fingerprint = match fingerprint.parse() {
        Ok(fingerprint) => fingerprint,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let seconds: u64 = value("--seconds").and_then(|v| v.parse().ok()).unwrap_or(20);
    let out = value("--out");
    // When each frame came, a line each, in nanoseconds of the clock every program shares: for the
    // time from something done to the frame that shows it.
    let mut stamps = value("--stamps").map(|p| std::fs::File::create(p).expect("a file for the stamps"));

    // Kept between runs, in the same place a session would keep it, so a host only has to pair
    // with this probe once.
    let dir = std::env::temp_dir().join("spatiand-probe-session");
    let identity = Identity::load_or_create(&dir).expect("an identity");
    println!("this probe is {}", identity.fingerprint());

    let endpoint = spatiand_stream::transport::client(&identity, host).expect("a client");
    let address: std::net::SocketAddr = match tokio::net::lookup_host(address.as_str())
        .await
        .ok()
        .and_then(|mut a| a.next())
    {
        Some(address) => address,
        None => {
            eprintln!("cannot resolve {address}");
            std::process::exit(2);
        }
    };
    let connection = endpoint
        .connect(address, "spatiand")
        .expect("a connection attempt")
        .await
        .expect("the host to accept this session");
    println!("connected to {address}");

    say(
        &connection,
        ClientMessage::Hello {
            version: spatiand_stream::VERSION,
            codecs: vec![spatiand_stream::Codec::H265],
            max_size: (3840, 2160),
            refresh_mhz: value("--refresh").and_then(|v| v.parse().ok()).unwrap_or(72_000),
            session: "probe".into(),
        },
    )
    .await;
    if args.iter().any(|a| a == "--links") {
        say(&connection, ClientMessage::Links { opens: true, says_had: false }).await;
    }
    // (`--launch` may be said more than once: each application's windows are then sent.)
    for (i, arg) in args.iter().enumerate() {
        if let ("--launch", Some(app)) = (arg.as_str(), args.get(i + 1)) {
            say(&connection, ClientMessage::Launch { app: app.clone() }).await;
        }
    }

    let mut file = out.as_ref().map(|path| {
        std::fs::File::create(path).unwrap_or_else(|e| panic!("cannot write {path}: {e}"))
    });
    let mut windows: HashMap<u16, Reassembler> = HashMap::new();
    let mut frames = 0u64;
    let mut bytes = 0u64;
    let mut lost = 0u64;
    let started = Instant::now();
    // `--resize 1024x768` asks for that size three seconds in, to prove a window really is
    // resized on the host rather than the picture being stretched.
    let resize: Option<(u32, u32)> = value("--resize").and_then(|v| {
        let (w, h) = v.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    });
    let mut asked_resize = false;
    let flag = |name: &str| args.iter().any(|a| a == name);
    let mut pad_step = if flag("--pad") { 0 } else { 2 };
    let mut force_quit = value("--force-quit");
    let mut hold_key: Option<u32> = value("--hold-key").and_then(|v| v.parse().ok());
    let mut first_window: Option<spatiand_stream::WindowId> = None;
    let mut menu_step = 0;
    let mut said = Instant::now();
    // Sound, counted per application as it arrives on its own streams.
    let sound: std::sync::Arc<std::sync::Mutex<HashMap<String, u64>>> = Default::default();

    let control = connection.accept_uni().await.expect("a control stream");
    let mut control = Box::pin(read_control(control));

    while started.elapsed() < Duration::from_secs(seconds) {
        tokio::select! {
            message = &mut control => {
                match message {
                    Some((message, rest)) => {
                        println!("{message:?}");
                        if let HostMessage::Opened(info) = &message {
                            first_window.get_or_insert(info.window);
                        }
                        // `--show-screens` asks for every screen the host offers, to prove one
                        // can be had: its pictures are then counted with the rest.
                        if let (HostMessage::OfferedScreen { window, .. }, true) = (&message, args.iter().any(|a| a == "--show-screens")) {
                            say(&connection, ClientMessage::Show { window: *window }).await;
                        }
                        // `--menu` walks the first offered window's application menus as the
                        // room's list does -- open, into the first, back, back out -- and
                        // presses nothing.
                        if args.iter().any(|a| a == "--menu") {
                            use spatiand_stream::{MenuAsk, MenuSaid};
                            let next = match (&message, menu_step) {
                                (HostMessage::Menu(MenuSaid::Offered { window }), 0) => Some(MenuAsk::Open { window: *window }),
                                // `--menu-window n`: asked of window n straight away, offered or not.
                                (HostMessage::Welcome { .. }, 0) => value("--menu-window")
                                    .and_then(|n| n.parse().ok())
                                    .map(|n| MenuAsk::Open { window: spatiand_stream::WindowId(n) }),
                                (HostMessage::Menu(MenuSaid::Level { .. }), 1) => Some(MenuAsk::Choose { row: 0, level: None }),
                                (HostMessage::Menu(MenuSaid::Level { .. }), 2 | 3) => Some(MenuAsk::Back),
                                (HostMessage::Menu(MenuSaid::Done), step) => {
                                    println!("menu: done after {step} step(s)");
                                    None
                                }
                                _ => None,
                            };
                            if let Some(ask) = next {
                                menu_step += 1;
                                println!("menu: {ask:?}");
                                say(&connection, ClientMessage::Menu(ask)).await;
                            }
                        }
                        control = Box::pin(read_control(rest));
                    }
                    None => break,
                }
            }
            incoming = connection.accept_uni() => {
                let Ok(mut stream) = incoming else { break };
                let sound = sound.clone();
                tokio::spawn(async move {
                    let mut first = [0u8; 8];
                    if stream.read_exact(&mut first).await.is_err() {
                        return;
                    }
                    let Some(length) = spatiand_stream::audio::AudioHeader::length(&first) else {
                        eprintln!("a stream that is not sound");
                        return;
                    };
                    let mut body = vec![0u8; length];
                    if stream.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    let Some(header) = spatiand_stream::audio::AudioHeader::decode(&body) else {
                        return;
                    };
                    println!("sound from {} at {} Hz x {}", header.app, header.rate, header.channels);
                    let mut buffer = vec![0u8; 8192];
                    while let Ok(Some(n)) = stream.read(&mut buffer).await {
                        *sound.lock().unwrap().entry(header.app.clone()).or_default() += n as u64;
                    }
                });
            }
            datagram = connection.read_datagram() => {
                let Ok(datagram) = datagram else { break };
                let Some(packet) = Packet::read(&datagram) else {
                    eprintln!("a packet made no sense");
                    continue;
                };
                let window = packet.window;
                match windows.entry(window).or_default().accept(&packet) {
                    Arrival::Frame(frame) => {
                        frames += 1;
                        bytes += frame.bytes.len() as u64;
                        if let Some(stamps) = stamps.as_mut() {
                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("after 1970");
                            writeln!(stamps, "{}", now.as_nanos()).expect("writes");
                        }
                        if let Some(file) = file.as_mut() {
                            file.write_all(&frame.bytes).expect("writes");
                        }
                    }
                    Arrival::Lost(frame) => {
                        lost += 1;
                        say(&connection, ClientMessage::WantKeyframe {
                            window: spatiand_stream::WindowId(window as u32),
                        })
                        .await;
                        eprintln!("window {window}: frame {frame} lost, asked for a keyframe");
                    }
                    Arrival::Partial | Arrival::Stale => {}
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }

        if let Some((width, height)) = resize {
            if !asked_resize && started.elapsed() > Duration::from_secs(3) {
                asked_resize = true;
                println!("asking for {width}x{height}");
                say(&connection, ClientMessage::Configure {
                    window: spatiand_stream::WindowId(1),
                    width,
                    height,
                })
                .await;
            }
        }

        let at = started.elapsed();
        if pad_step == 0 && at > Duration::from_secs(3) {
            pad_step = 1;
            println!("pad: A held, the left stick pushed right");
            let held = spatiand_stream::Pad { buttons: 1, left: (1.0, 0.0), ..Default::default() };
            say(&connection, ClientMessage::Pad(held)).await;
        } else if pad_step == 1 && at > Duration::from_secs(4) {
            pad_step = 2;
            println!("pad: at rest");
            say(&connection, ClientMessage::Pad(spatiand_stream::Pad::default())).await;
        }
        if at > Duration::from_secs(5) {
            if let Some(app) = force_quit.take() {
                println!("asking for {app} to be force-quit");
                say(&connection, ClientMessage::ForceQuit { app }).await;
            }
            if let (Some(code), Some(window)) = (hold_key, first_window) {
                hold_key = None;
                println!("pressing key {code} in window {}, and not letting go", window.0);
                let input = spatiand_stream::Input::Key { code, pressed: true };
                say(&connection, ClientMessage::Input { window, input }).await;
            }
        }

        if said.elapsed() >= Duration::from_secs(2) {
            let secs = said.elapsed().as_secs_f64();
            // The round trip is what a head will feel, and it is the one number this probe can
            // measure honestly: the two machines' clocks are not the same, so comparing a
            // host's capture time against a local one would measure their disagreement rather
            // than the network.
            let stats = connection.stats();
            println!(
                "{frames} frames, {:.1} Mbit/s, {lost} lost, rtt {:.1} ms, {} datagrams lost \
                 in flight, cwnd {} KiB",
                bytes as f64 * 8.0 / secs / 1_000_000.0,
                connection.rtt().as_secs_f64() * 1000.0,
                stats.path.lost_packets,
                stats.path.cwnd / 1024,
            );
            for (app, heard) in sound.lock().unwrap().drain() {
                println!(
                    "  sound from {app}: {:.0} ms of stereo",
                    heard as f64 / spatiand_stream::audio::FRAME_BYTES as f64
                        / spatiand_stream::audio::RATE as f64
                        * 1000.0
                );
            }
            bytes = 0;
            said = Instant::now();
        }
    }

    say(&connection, ClientMessage::Detach).await;
    connection.close(0u32.into(), b"done");
    endpoint.wait_idle().await;
    println!("{frames} frames in {seconds}s, {lost} lost");
    if let Some(path) = out {
        println!("wrote {path}");
    }
}

/// One message, one stream. Cheap in QUIC, and impossible to desynchronise.
async fn say(connection: &quinn::Connection, message: ClientMessage) {
    let bytes = spatiand_stream::to_bytes(&message).expect("encodes");
    match connection.open_uni().await {
        Ok(mut stream) => {
            let _ = stream.write_all(&bytes).await;
            let _ = stream.finish();
        }
        Err(e) => eprintln!("could not say anything: {e}"),
    }
}

/// Read one length-prefixed control message, and hand back the stream for the next.
async fn read_control(mut stream: quinn::RecvStream) -> Option<(HostMessage, quinn::RecvStream)> {
    let mut length = [0u8; 4];
    stream.read_exact(&mut length).await.ok()?;
    let length = u32::from_le_bytes(length) as usize;
    if length > 8 * 1024 * 1024 {
        eprintln!("a control message claiming {length} bytes is not one");
        return None;
    }
    let mut bytes = vec![0u8; length];
    stream.read_exact(&mut bytes).await.ok()?;
    match spatiand_stream::from_bytes::<HostMessage>(&bytes) {
        Ok(message) => Some((message, stream)),
        Err(e) => {
            eprintln!("unreadable control message: {e}");
            None
        }
    }
}
