//! A remote application's sound, played where its window is.
//!
//! The host sends each application's sound on a stream of its own (see `spatiand_stream::audio`). Which window is
//! that application's is the compositor's to say, because the compositor is what gives a window its sink. It says
//! so in [`crate::heard`], which every sound that is handed to the room goes through, on every device: there a
//! sound that comes before its window has been seen waits for it, and one that has none, or with spatial sound
//! turned off, plays as it comes, which is still better than on a computer in another room.
//!
//! So a video playing in a remote browser sounds from the browser. How much of it is in hand, against what the
//! link brings late, and what is left out once there is too much of it, is `spatiand_audio::cushion`'s to say.

use std::sync::mpsc::{channel, Sender};

use spatiand_stream::audio::{frame_bytes, is_supported, AudioHeader, RATE};

use crate::heard::{Player, Sound};

/// Read one sound stream from the host until it ends, playing it as it comes.
pub async fn receive(mut stream: quinn::RecvStream, host: String) {
    let mut first = [0u8; 8];
    if stream.read_exact(&mut first).await.is_err() {
        return;
    }
    let Some(length) = AudioHeader::length(&first) else {
        log::warn!("remote {host}: a stream that is not sound; ignoring it");
        return;
    };
    let mut body = vec![0u8; length];
    if stream.read_exact(&mut body).await.is_err() {
        return;
    }
    let Some(header) = AudioHeader::decode(&body) else {
        log::warn!("remote {host}: a sound stream with an unreadable header");
        return;
    };
    if header.rate != RATE || !is_supported(header.channels) {
        log::warn!(
            "remote {host}: {} sends {} Hz × {}, which this cannot play yet",
            header.app,
            header.rate,
            header.channels
        );
        return;
    }
    let app_id = super::app_id(&host, &header.app);
    log::info!("remote {host}: sound from {}", header.app);
    let channels = header.channels;
    let frame = frame_bytes(channels);
    let Some(player) = player(app_id, channels) else { return };
    let mut buffer = vec![0u8; 8192];
    // Bytes of an incomplete frame, held until the rest arrives: dropping or queueing half a
    // frame would swap left and right from then on.
    let mut carry: Vec<u8> = Vec::new();
    loop {
        match stream.read(&mut buffer).await {
            Ok(Some(n)) => {
                carry.extend_from_slice(&buffer[..n]);
                let whole = carry.len() / frame * frame;
                if whole > 0 {
                    // It listens for as long as this is held.
                    let _ = player.send(carry.drain(..whole).as_slice().chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect());
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    log::info!("remote {host}: sound from {} ended", header.app);
}

/// What plays it, from a thread of its own: where the engine places a sound itself that is work, and the link does
/// not wait for it.
fn player(app_id: String, channels: u16) -> Option<Sender<Vec<i16>>> {
    let (sound, comes) = channel::<Vec<i16>>();
    let play = move || {
        let player = Sound::new(Player::from_afar());
        for piece in comes {
            player.feed(&app_id, &piece, channels.into());
        }
    };
    let spawned = std::thread::Builder::new().name("remote-sound".into()).spawn(play);
    spawned.map_err(|e| log::warn!("remote sound: could not start a player: {e}")).ok().map(|_| sound)
}
