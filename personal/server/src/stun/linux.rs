use nix::{
    cmsg_space,
    sys::socket::{
        recvmsg, sendmsg, setsockopt, sockopt, ControlMessage, ControlMessageOwned, MsgFlags,
        SockaddrStorage,
    },
};
use std::{
    io::{self, IoSlice, IoSliceMut},
    net::{Ipv6Addr, SocketAddr},
    os::fd::AsRawFd,
};
use tokio::{io::Interest, net::UdpSocket};

pub struct Socket {
    socket: UdpSocket,
    ancillary: Vec<u8>,
}

pub struct Route {
    peer: SocketAddr,
    sockaddr: SockaddrStorage,
    source: Source,
}

enum Source {
    V4(libc::in_pktinfo),
    V6(libc::in6_pktinfo),
}

impl Route {
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }
}

impl Socket {
    pub fn new(socket: socket2::Socket, ipv6: bool) -> io::Result<Self> {
        let ancillary = if ipv6 {
            setsockopt(&socket, sockopt::Ipv6RecvPacketInfo, &true)?;
            cmsg_space!(libc::in6_pktinfo)
        } else {
            setsockopt(&socket, sockopt::Ipv4PacketInfo, &true)?;
            cmsg_space!(libc::in_pktinfo)
        };
        Ok(Self {
            socket: UdpSocket::from_std(socket.into())?,
            ancillary,
        })
    }

    pub async fn recv(&mut self, buffer: &mut [u8]) -> io::Result<(usize, Route)> {
        let fd = self.socket.as_raw_fd();
        loop {
            let received = self
                .socket
                .async_io(Interest::READABLE, || {
                    let mut data = [IoSliceMut::new(buffer)];
                    let msg = recvmsg::<SockaddrStorage>(
                        fd,
                        &mut data,
                        Some(&mut self.ancillary),
                        MsgFlags::empty(),
                    )?;
                    let Some(sockaddr) = msg.address else {
                        return Ok(None);
                    };
                    // Keep the request's destination as the source of the response.
                    let route = msg.cmsgs()?.find_map(|message| match message {
                        ControlMessageOwned::Ipv4PacketInfo(mut info) => {
                            info.ipi_spec_dst = info.ipi_addr;
                            info.ipi_ifindex = 0;
                            Some((
                                SocketAddr::V4((*sockaddr.as_sockaddr_in()?).into()),
                                Source::V4(info),
                            ))
                        }
                        ControlMessageOwned::Ipv6PacketInfo(mut info) => {
                            if !Ipv6Addr::from(info.ipi6_addr.s6_addr).is_unicast_link_local() {
                                info.ipi6_ifindex = 0;
                            }
                            Some((
                                SocketAddr::V6((*sockaddr.as_sockaddr_in6()?).into()),
                                Source::V6(info),
                            ))
                        }
                        _ => None,
                    });
                    Ok(route.map(|(peer, source)| {
                        (
                            msg.bytes,
                            Route {
                                peer,
                                sockaddr,
                                source,
                            },
                        )
                    }))
                })
                .await?;
            if let Some(received) = received {
                return Ok(received);
            }
            log::trace!("STUN packet missing destination address");
        }
    }

    pub async fn respond(&self, data: &[u8], route: Route) -> io::Result<()> {
        self.socket
            .async_io(Interest::WRITABLE, || {
                let info = match &route.source {
                    Source::V4(info) => ControlMessage::Ipv4PacketInfo(info),
                    Source::V6(info) => ControlMessage::Ipv6PacketInfo(info),
                };
                sendmsg(
                    self.socket.as_raw_fd(),
                    &[IoSlice::new(data)],
                    &[info],
                    MsgFlags::empty(),
                    Some(&route.sockaddr),
                )?;
                Ok(())
            })
            .await
    }
}
