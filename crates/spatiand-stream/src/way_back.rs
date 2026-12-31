//! **A sign-in's way back to the computer that asked.**
//!
//! A desktop application's sign-in usually ends by loading `http://localhost:PORT/...`, where the
//! application is listening, on the host. With the link opened in SpatiMesh on the device, that
//! address is the device's own loopback, where nothing listens. So for a link whose sign-in comes
//! back that way ([`crate::control::HostMessage::OpenLink`]'s `back`), the session listens on its
//! own loopback at each such port for a while ([`OPEN_FOR`]), and carries every connection made
//! there to the same port on the host's loopback: the sign-in runs in SpatiMesh, with the device's
//! profile and its passwords, and the application on the host still gets its answer.
//!
//! The owner, 2026-12-22, of the options for the sign-ins a host kept: "okay opt 2 and 4".
//!
//! **One connection is one two-way stream** of the session's own QUIC connection, opened by the
//! session: [`header`] first -- [`MAGIC`] and the port -- and then the connection's bytes both ways
//! ([`carry`]) until either end closes. The host takes such a stream only from the session it has
//! let in, only for a port it offered that session for this, and only while that lasts; anything
//! else is closed unanswered. Nothing of it is ever written into a log: what crosses is a sign-in.

use std::time::Duration;

use crate::links::WaysBack;

/// What a way-back stream begins with, as [`crate::CONTROL_MAGIC`] does the control stream.
pub const MAGIC: [u8; 4] = *b"SPwb";

/// How long a link's ways back are open after it crossed: a sign-in is done in a minute or two,
/// and one left half-way should not leave a port open for good.
pub const OPEN_FOR: Duration = Duration::from_secs(600);

/// The most ports one link's sign-in may come back to; a link naming more is kept on the host. A
/// session holds a host to this and to [`LOWEST_PORT`]: asked for more, it leaves the link to it.
pub const MOST_PORTS: usize = 2;

/// The lowest port a way back is offered for: below it, ports are the system's, and a session
/// could not listen there anyway.
pub const LOWEST_PORT: u16 = 1024;

/// The most links whose ways back a session keeps open at once.
pub const LINKS_AT_ONCE: usize = 4;

/// The most connections a session carries at once for one link.
pub const CONNECTIONS_PER_LINK: usize = 16;

/// The most way-back streams a host carries at once.
pub const STREAMS_AT_ONCE: usize = 32;

/// What a way-back stream begins with: [`MAGIC`] and the port, little-endian.
pub fn header(port: u16) -> [u8; 6] {
    let mut head = [0u8; 6];
    head[..4].copy_from_slice(&MAGIC);
    head[4..].copy_from_slice(&port.to_le_bytes());
    head
}

/// The port a way-back stream's first six bytes name, or `None` if they are not one's.
pub fn port_of(head: &[u8; 6]) -> Option<u16> {
    (head[..4] == MAGIC).then(|| u16::from_le_bytes([head[4], head[5]]))
}

/// Carry one connection over one stream, both ways, until both have ended: what the other end
/// finishes is shut here, and the other way round. The bytes each way, or what stopped it.
pub async fn carry(
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    mut tcp: tokio::net::TcpStream,
) -> std::io::Result<(u64, u64)> {
    let mut stream = tokio::io::join(recv, send);
    tokio::io::copy_bidirectional(&mut stream, &mut tcp).await
}

/// **One connection of a sign-in's way back, as a host carries it**: a two-way stream that the connection numbered
/// `session` opened, to the port it names on this computer's loopback -- 127.0.0.1, else `::1` -- both ways until
/// either end closes. Only while that connection `is_in`, the session; only to a port offered to that same one and
/// not yet closed or past its time ([`WaysBack`]); a few at once. Anything else is closed unanswered. What it
/// carries is a sign-in, and is never logged.
pub async fn answer(send: quinn::SendStream, mut recv: quinn::RecvStream, session: u64, is_in: impl Fn() -> bool, ways: WaysBack) {
    let refuse = |mut send: quinn::SendStream, mut recv: quinn::RecvStream| {
        let _ = send.reset(1u32.into());
        let _ = recv.stop(1u32.into());
    };
    let mut head = [0u8; 6];
    let port = match tokio::time::timeout(Duration::from_secs(5), recv.read_exact(&mut head)).await {
        Ok(Ok(())) => port_of(&head),
        _ => None,
    };
    let Some(port) = port else {
        log::warn!("a two-way stream that is not a way back; closed");
        return refuse(send, recv);
    };
    if !is_in() || !ways.allows(session, port, std::time::Instant::now()) {
        log::warn!("a way back to port {port} that this host did not offer this session; closed");
        return refuse(send, recv);
    }
    let Some(_carrying) = ways.carry() else {
        log::warn!("a way back to port {port} past the most carried at once; closed");
        return refuse(send, recv);
    };
    let tcp = match tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await {
        Ok(tcp) => tcp,
        Err(_) => match tokio::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port)).await {
            Ok(tcp) => tcp,
            Err(e) => {
                log::info!("a way back to port {port}: nothing answers there ({e})");
                return refuse(send, recv);
            }
        },
    };
    if let Err(e) = carry(send, recv, tcp).await {
        log::debug!("a way back to port {port} ended: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_back_stream_names_its_port_after_a_magic_of_its_own() {
        assert_eq!(port_of(&header(8123)), Some(8123));
        assert_eq!(port_of(&header(u16::MAX)), Some(u16::MAX));
        let mut other = header(8123);
        other[..4].copy_from_slice(&crate::CONTROL_MAGIC);
        assert_eq!(port_of(&other), None, "the control stream's magic is not this");
        assert_ne!(MAGIC, crate::CONTROL_MAGIC);
    }
}
