use std::net::{IpAddr, SocketAddr};

const COOKIE: u32 = 0x2112_A442;

pub fn binding_response(packet: &[u8], addr: SocketAddr, output: &mut [u8; 44]) -> Option<usize> {
    if packet.len() < 20
        || packet.len() > 512
        || packet[..2] != [0, 1]
        || packet[4..8] != COOKIE.to_be_bytes()
        || usize::from(u16::from_be_bytes([packet[2], packet[3]])) + 20 != packet.len()
        || packet.len() % 4 != 0
    {
        return None;
    }
    let (family, size) = match addr.ip() {
        IpAddr::V4(_) => (1, 8u16),
        IpAddr::V6(_) => (2, 20u16),
    };
    output[..2].copy_from_slice(&[1, 1]);
    output[2..4].copy_from_slice(&(size + 4).to_be_bytes());
    output[4..20].copy_from_slice(&packet[4..20]);
    output[20..22].copy_from_slice(&[0, 0x20]);
    output[22..24].copy_from_slice(&size.to_be_bytes());
    output[24] = 0;
    output[25] = family;
    output[26..28].copy_from_slice(&(addr.port() ^ (COOKIE >> 16) as u16).to_be_bytes());
    match addr.ip() {
        IpAddr::V4(ip) => {
            for (out, (addr, mask)) in output[28..32]
                .iter_mut()
                .zip(ip.octets().into_iter().zip(packet[4..8].iter()))
            {
                *out = addr ^ mask;
            }
        }
        IpAddr::V6(ip) => {
            for (out, (addr, mask)) in output[28..44]
                .iter_mut()
                .zip(ip.octets().into_iter().zip(packet[4..20].iter()))
            {
                *out = addr ^ mask;
            }
        }
    }
    Some(24 + usize::from(size))
}
