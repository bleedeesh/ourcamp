//! A STUN responder on the camp's own port, UDP (ADR-0081): it tells a client the address its
//! packets come from, so streams can go straight from the streamer to each viewer through
//! home routers. Binding requests only (RFC 5389, section 7): no relaying, no credentials.
//!
//! ```text
//! client ──UDP 7780: Binding request──► camp
//! client ◄──Binding success: XOR-MAPPED-ADDRESS = where the request came from── camp
//! ```

use std::net::{IpAddr, SocketAddr};

use tokio::net::UdpSocket;
use tokio::sync::watch;

/// Every STUN message since RFC 5389 carries it; older ones (RFC 3489) are not answered.
const MAGIC_COOKIE: u32 = 0x2112_A442;
const HEADER: usize = 20;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const XOR_MAPPED_ADDRESS: u16 = 0x0020;
/// A request is a header and a few attributes; more is not a client of ours.
const LARGEST_REQUEST: usize = 548;

/// The answer to a binding request from `from`, or `None` for anything else.
pub(crate) fn answer(request: &[u8], from: SocketAddr) -> Option<Vec<u8>> {
    if request.len() < HEADER || request.len() > LARGEST_REQUEST {
        return None;
    }
    let kind = u16::from_be_bytes([request[0], request[1]]);
    let length = usize::from(u16::from_be_bytes([request[2], request[3]]));
    let cookie = u32::from_be_bytes([request[4], request[5], request[6], request[7]]);
    // The two top bits of a STUN message are zero; attributes are padded to 4 bytes.
    if kind != BINDING_REQUEST
        || cookie != MAGIC_COOKIE
        || length % 4 != 0
        || HEADER + length != request.len()
    {
        return None;
    }
    let transaction = &request[8..HEADER];

    let port = from.port() ^ (MAGIC_COOKIE >> 16) as u16;
    let (family, address) = match from.ip().to_canonical() {
        IpAddr::V4(ip) => (1u8, (u32::from(ip) ^ MAGIC_COOKIE).to_be_bytes().to_vec()),
        IpAddr::V6(ip) => {
            let mut mask = [0u8; 16];
            mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
            mask[4..].copy_from_slice(transaction);
            let bytes: Vec<u8> = ip.octets().iter().zip(mask).map(|(b, m)| b ^ m).collect();
            (2u8, bytes)
        }
    };
    let value_length = 4 + address.len();

    let mut reply = Vec::with_capacity(HEADER + 4 + value_length);
    reply.extend_from_slice(&BINDING_SUCCESS.to_be_bytes());
    reply.extend_from_slice(&((4 + value_length) as u16).to_be_bytes());
    reply.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    reply.extend_from_slice(transaction);
    reply.extend_from_slice(&XOR_MAPPED_ADDRESS.to_be_bytes());
    reply.extend_from_slice(&(value_length as u16).to_be_bytes());
    reply.extend_from_slice(&[0, family]);
    reply.extend_from_slice(&port.to_be_bytes());
    reply.extend_from_slice(&address);
    Some(reply)
}

/// Answers on the camp's own `address`, its number over UDP, until `shutdown`. Without it
/// streams still go straight inside one network or VPN, so a port taken by something else is
/// only said.
pub(crate) async fn spawn(address: SocketAddr, shutdown: &watch::Receiver<bool>) {
    match UdpSocket::bind(address).await {
        Ok(socket) => drop(tokio::spawn(serve(socket, shutdown.clone()))),
        Err(e) => eprintln!("[oc-server] stun on {address}/udp unavailable: {e}"),
    }
}

/// Answers on `socket` until `shutdown`.
pub(crate) async fn serve(socket: UdpSocket, mut shutdown: watch::Receiver<bool>) {
    let mut buffer = [0u8; LARGEST_REQUEST + 1];
    loop {
        tokio::select! {
            received = socket.recv_from(&mut buffer) => match received {
                Ok((size, from)) => {
                    if let Some(reply) = answer(&buffer[..size], from) {
                        // A lost answer is asked again by the client; nothing to do here.
                        let _ = socket.send_to(&reply, from).await;
                    }
                }
                // Windows reports an earlier answer that found no one (ICMP port
                // unreachable) on the next receive: not a reason to stop.
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
                Err(e) => {
                    eprintln!("[oc-server] stun: {e}");
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            },
            // The guard `wait_for` returns is not `Send`: dropped here, not held across the
            // other arm's `send_to(..).await`.
            () = async { let _ = shutdown.wait_for(|stop| *stop).await; } => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    fn request(transaction: [u8; 12]) -> Vec<u8> {
        let mut message = Vec::new();
        message.extend_from_slice(&BINDING_REQUEST.to_be_bytes());
        message.extend_from_slice(&0u16.to_be_bytes());
        message.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        message.extend_from_slice(&transaction);
        message
    }

    /// The address in an answer, decoded the way a client does.
    fn mapped(reply: &[u8]) -> SocketAddr {
        assert_eq!(&reply[0..2], &BINDING_SUCCESS.to_be_bytes());
        assert_eq!(
            usize::from(u16::from_be_bytes([reply[2], reply[3]])),
            reply.len() - HEADER
        );
        assert_eq!(&reply[20..22], &XOR_MAPPED_ADDRESS.to_be_bytes());
        let port = u16::from_be_bytes([reply[26], reply[27]]) ^ (MAGIC_COOKIE >> 16) as u16;
        match reply[25] {
            1 => {
                let x = u32::from_be_bytes([reply[28], reply[29], reply[30], reply[31]]);
                SocketAddr::from((Ipv4Addr::from(x ^ MAGIC_COOKIE), port))
            }
            2 => {
                let mut mask = [0u8; 16];
                mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
                mask[4..].copy_from_slice(&reply[8..20]);
                let mut octets = [0u8; 16];
                for (i, octet) in octets.iter_mut().enumerate() {
                    *octet = reply[28 + i] ^ mask[i];
                }
                SocketAddr::from((Ipv6Addr::from(octets), port))
            }
            other => panic!("family {other}"),
        }
    }

    #[test]
    fn a_binding_request_learns_where_it_came_from() {
        let from: SocketAddr = "203.0.113.7:54321".parse().unwrap();
        let transaction = *b"abcdefghijkl";
        let reply = answer(&request(transaction), from).expect("an answer");
        assert_eq!(&reply[8..20], &transaction, "the same transaction");
        assert_eq!(mapped(&reply), from);
    }

    #[test]
    fn an_ipv6_client_gets_its_ipv6_address() {
        let from: SocketAddr = "[2001:db8::1:2]:40000".parse().unwrap();
        let reply = answer(&request(*b"012345678901"), from).expect("an answer");
        assert_eq!(mapped(&reply), from);
    }

    #[test]
    fn an_ipv4_client_on_a_dual_stack_socket_is_said_as_ipv4() {
        let from: SocketAddr = "[::ffff:198.51.100.4]:5000".parse().unwrap();
        let reply = answer(&request(*b"012345678901"), from).expect("an answer");
        assert_eq!(mapped(&reply), "198.51.100.4:5000".parse().unwrap());
    }

    #[test]
    fn anything_but_a_binding_request_goes_unanswered() {
        let from: SocketAddr = "203.0.113.7:1".parse().unwrap();
        let good = request(*b"abcdefghijkl");
        assert!(answer(&good[..19], from).is_none(), "short");
        let mut old = good.clone();
        old[4..8].copy_from_slice(&[0; 4]);
        assert!(answer(&old, from).is_none(), "RFC 3489, no cookie");
        let mut success = good.clone();
        success[0..2].copy_from_slice(&BINDING_SUCCESS.to_be_bytes());
        assert!(answer(&success, from).is_none(), "not a request");
        let mut lying = good.clone();
        lying[2..4].copy_from_slice(&8u16.to_be_bytes());
        assert!(answer(&lying, from).is_none(), "length past the end");
        assert!(answer(b"GET / HTTP/1.1\r\n\r\n..", from).is_none());
    }

    #[test]
    fn attributes_in_a_request_are_fine() {
        let from: SocketAddr = "203.0.113.7:9".parse().unwrap();
        let mut message = request(*b"abcdefghijkl");
        // SOFTWARE, 4 bytes.
        message.extend_from_slice(&[0x80, 0x22, 0, 4, b'o', b'c', b'!', b'!']);
        message[2..4].copy_from_slice(&8u16.to_be_bytes());
        assert_eq!(mapped(&answer(&message, from).unwrap()), from);
    }

    #[tokio::test]
    async fn the_responder_answers_over_the_network() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let (stop, shutdown) = watch::channel(false);
        let task = tokio::spawn(serve(server, shutdown));

        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client
            .send_to(&request(*b"abcdefghijkl"), address)
            .await
            .unwrap();
        let mut buffer = [0u8; 64];
        let (size, _) = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.recv_from(&mut buffer),
        )
        .await
        .expect("an answer in time")
        .unwrap();
        assert_eq!(mapped(&buffer[..size]), client.local_addr().unwrap());

        stop.send(true).unwrap();
        task.await.unwrap();
    }
}
