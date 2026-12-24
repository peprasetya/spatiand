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

use std::sync::{Arc, Condvar, Mutex, PoisonError};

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
                    player.0.comes(carry.drain(..whole).as_slice().chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    log::info!("remote {host}: sound from {} ended", header.app);
}

/// What has come and is not handed on yet: no more than is worth keeping of a sound, and that is the newest of it, as
/// everywhere ([`spatiand_audio::cushion`]). Whatever holds its player up, it is not late by that afterwards.
struct Coming {
    channels: usize,
    /// Interleaved, and whether no more of it comes.
    sound: Mutex<(Vec<i16>, bool)>,
    news: Condvar,
}

impl Coming {
    fn of(channels: usize) -> Coming {
        Coming { channels, sound: Mutex::default(), news: Condvar::new() }
    }

    /// The next of it, in whole frames.
    fn comes(&self, more: impl Iterator<Item = i16>) {
        let mut now = self.sound.lock().unwrap_or_else(PoisonError::into_inner);
        now.0.extend(more);
        let too_old = now.0.len().saturating_sub(Player::WAITS * self.channels);
        now.0.drain(..too_old);
        self.news.notify_one();
    }

    fn ends(&self) {
        self.sound.lock().unwrap_or_else(PoisonError::into_inner).1 = true;
        self.news.notify_one();
    }

    /// Waits for it, and puts it into `next`, which is empty; false once it has ended and all of it was handed on.
    fn next(&self, next: &mut Vec<i16>) -> bool {
        let now = self.sound.lock().unwrap_or_else(PoisonError::into_inner);
        let mut now = self.news.wait_while(now, |(sound, ended)| sound.is_empty() && !*ended).unwrap_or_else(PoisonError::into_inner);
        std::mem::swap(&mut now.0, next);
        !next.is_empty()
    }
}

/// It listens for as long as this is held.
struct Listens(Arc<Coming>);

impl Drop for Listens {
    fn drop(&mut self) {
        self.0.ends();
    }
}

/// What plays it, from a thread of its own: where the engine places a sound itself that is work, and the link does
/// not wait for it.
fn player(app_id: String, channels: u16) -> Option<Listens> {
    let listens = Listens(Arc::new(Coming::of(channels.into())));
    let sound = listens.0.clone();
    let play = move || {
        let player = Sound::new(Player::from_afar());
        let mut next = Vec::new();
        while sound.next(&mut next) {
            player.feed(&app_id, &next, channels.into());
            next.clear();
        }
    };
    let spawned = std::thread::Builder::new().name("remote-sound".into()).spawn(play);
    spawned.map_err(|e| log::warn!("remote sound: could not start a player: {e}")).ok().map(|_| listens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_gathers_while_its_player_is_held_up_is_the_newest_of_it_in_whole_frames() {
        for channels in [2, 6, 12] {
            let coming = Coming::of(channels);
            // Two seconds, five milliseconds at a time; each sample says which channel's it is, and of which piece.
            for piece in 0..400i16 {
                coming.comes((0..240 * channels).map(|at| piece * 16 + (at % channels) as i16));
            }
            let mut next = Vec::new();
            assert!(coming.next(&mut next));
            assert_eq!(next.len(), Player::WAITS * channels, "{channels} channels");
            assert!(next.chunks(channels).all(|frame| frame.iter().enumerate().all(|(channel, sample)| *sample == frame[0] + channel as i16 && frame[0] % 16 == 0)));
            assert_eq!(next.last().map(|last| last / 16), Some(399));
            // What comes after it, and then its end.
            next.clear();
            coming.comes(std::iter::repeat_n(7, channels));
            coming.ends();
            assert!(coming.next(&mut next));
            assert_eq!(next, vec![7; channels]);
            next.clear();
            assert!(!coming.next(&mut next));
        }
    }
}
