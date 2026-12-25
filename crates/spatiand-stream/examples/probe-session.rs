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
//!               [--links | --opens-links had|here|nothing] [--refresh 72000] [--pad] [--force-quit <app>] [--hold-key <evdev code>]
//!               [--stamps <file>] [--moves <file>] [--settings <file>]
//! ```
//!
//! `--stamps` writes down when each frame came, and `--moves` moves the pointer in the newest window every
//! 150 to 450 ms and writes down when: with what the application writes down itself, how long a picture takes to
//! be on the wire, and an input to be the application's (`tools/host-delays-e2e.py`). With `--settings` it keeps the
//! settings as a device does, has five files of them, and writes down which it is told of and sent, and when.
//!
//! `--links` says that this session opens links, as one built before `LinkHad` does: what it is sent
//! is written down like everything else, and it never says that it has one.
//!
//! `--opens-links` is the whole of a device's side of links: for each it listens at the link's ways
//! back on this machine's own loopback and carries what connects there to the host, as a device does
//! (so not on the host's own machine, where those ports are the application's), and then says that it
//! `had` it; or has it and, two seconds later, that it is to be opened `here` instead, as "Open link
//! on computer" is pressed; or `nothing`, as a device that is gone: the host opens it when this ends.
//!
//! **No link is written down whole**: its scheme, its host and how long it is.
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

use spatiand_stream::control::link_for_log;
use spatiand_stream::video::{Arrival, Packet, Reassembler};
use spatiand_stream::way_back;
use spatiand_stream::{ClientMessage, ConfigSync, Fingerprint, HostMessage, Identity};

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
    // When each frame came, a line each, in nanoseconds of the clock every program shares, with its window and the
    // host's own time of it in microseconds: for the time from something done to the frame that shows it.
    let mut stamps = value("--stamps").map(|p| std::fs::File::create(p).expect("a file for the stamps"));

    let mut moves = value("--moves").map(|p| std::fs::File::create(p).expect("a file for the moves"));
    let mut settings = value("--settings").map(|p| std::fs::File::create(p).expect("a file for what it is sent of the settings"));
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("after 1970").as_nanos();
    let (mut moved, mut next_move) = (0u64, Instant::now() + Duration::from_secs(1));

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
    let opens_links = value("--opens-links");
    if let Some(answer) = &opens_links {
        if !["had", "here", "nothing"].contains(&answer.as_str()) {
            eprintln!("--opens-links had, here or nothing");
            std::process::exit(2);
        }
        say(&connection, ClientMessage::Links { opens: true, says_had: true }).await;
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
    let mut newest_window: Option<spatiand_stream::WindowId> = None;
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
                        if let HostMessage::OpenLink { id, app, url, back } = &message {
                            println!("OpenLink {{ id: {id}, app: {app:?}, url: {} ({} bytes), back: {back:?} }}", link_for_log(url), url.len());
                            if let Some(answer) = &opens_links {
                                tokio::spawn(link_taken(connection.clone(), *id, back.clone(), answer.clone()));
                            }
                        } else {
                            println!("{message:?}");
                        }
                        // It keeps the settings, and has five files of them. What it is sent it writes down.
                        if let (HostMessage::Welcome { .. }, Some(_)) = (&message, &settings) {
                            say(&connection, ClientMessage::ConfigSync(ConfigSync::Manifest { files: Vec::new(), reads_changes: true })).await;
                            for n in 0..5 {
                                let (path, bytes) = (format!("from-the-session-{n}.json"), Some(b"{}".to_vec()));
                                say(&connection, ClientMessage::ConfigSync(ConfigSync::File { path, modified_ms: (now() / 1_000_000) as u64, bytes })).await;
                            }
                        }
                        if let (HostMessage::ConfigSync(ConfigSync::File { path, .. }), Some(to)) = (&message, &mut settings) {
                            let _ = writeln!(to, "{} sent {path}", now());
                        }
                        if let (HostMessage::ConfigSync(ConfigSync::Changes { files } | ConfigSync::Manifest { files, .. }), Some(to)) = (&message, &mut settings) {
                            for file in files {
                                let _ = writeln!(to, "{} told {}", now(), file.path);
                            }
                        }
                        if let HostMessage::Opened(info) = &message {
                            first_window.get_or_insert(info.window);
                            newest_window = Some(info.window);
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
                            writeln!(stamps, "{} {window} {}", now(), frame.captured_us).expect("writes");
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
            _ = tokio::time::sleep_until(next_move.into()), if moves.is_some() => {
                // At no regular time: what is measured may itself look at something so often.
                moved += 1;
                next_move = Instant::now() + Duration::from_micros(150_000 + moved.wrapping_mul(2_654_435_761) % 300_000);
                if let (Some(moves), Some(window)) = (moves.as_mut(), newest_window) {
                    let x = (moved % 1000) as f64;
                    say(&connection, ClientMessage::Input { window, input: spatiand_stream::Input::Motion { x, y: 20.0 } }).await;
                    writeln!(moves, "{} {} {x}", now(), window.0).expect("writes");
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

/// `--opens-links`: the link `id` with its ways back at the ports `back`, and `answer` to it. One whose
/// port cannot be listened at here is the host's to open, as a device has it.
async fn link_taken(connection: quinn::Connection, id: u32, back: Vec<u16>, answer: String) {
    let mut listeners = Vec::new();
    for port in &back {
        match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, *port)).await {
            Ok(listener) => listeners.push((*port, listener)),
            Err(e) => {
                println!("link {id}: port {port} cannot be listened at here ({e}); left to the host");
                return say(&connection, ClientMessage::LinkHere { id }).await;
            }
        }
    }
    let mut listening = Vec::new();
    for (port, listener) in listeners {
        println!("link {id}: its way back is listened for at port {port} here");
        let connection = connection.clone();
        listening.push(tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let Ok((mut send, recv)) = connection.open_bi().await else { return };
                if send.write_all(&way_back::header(port)).await.is_err() {
                    return;
                }
                tokio::spawn(async move {
                    match way_back::carry(send, recv, tcp).await {
                        Ok((back, there)) => println!("link {id}: its way back carried {there} bytes there and {back} back"),
                        Err(e) => println!("link {id}: its way back ended: {e}"),
                    }
                });
            }
        }));
    }
    if answer != "nothing" {
        say(&connection, ClientMessage::LinkHad { id }).await;
        println!("link {id}: said that it is had here");
    }
    if answer == "here" {
        tokio::time::sleep(Duration::from_secs(2)).await;
        for one in listening {
            one.abort();
        }
        say(&connection, ClientMessage::LinkHere { id }).await;
        println!("link {id}: asked for it to be opened there instead");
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
