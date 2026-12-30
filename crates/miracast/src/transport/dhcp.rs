//! Addresses on a Wi-Fi Direct group interface.
//!
//! A group forms without addresses. Its owner takes one and hands the
//! others out over DHCP, so until that has happened neither side can
//! reach the other's RTSP port. [`GroupLink`] does whichever side the
//! group negotiation left this host with, on the group's own interface
//! (`SO_BINDTODEVICE`) and without a system DHCP daemon: nothing
//! manages an interface the supplicant created a moment ago.

use std::io::{self, Read as _};
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::os::fd::AsRawFd as _;
use std::time::Duration;

use dhcproto::v4::{DhcpOption, Flags, Message, MessageType, Opcode, OptionCode};
use dhcproto::{Decodable, Decoder, Encodable, Encoder};
use ferricast_core::Ipv4Subnet;
use futures_util::TryStreamExt;
use socket2::{Domain, Protocol, Socket, Type};
use thiserror::Error;
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::net::UdpSocket;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::linux_p2p::GroupRole;

const SERVER_PORT: u16 = 67;
const CLIENT_PORT: u16 = 68;
/// The address a group owner takes. Android and Windows owners use the
/// same network, so a peer that falls back to a static guess still
/// lands on it.
const OWNER_ADDR: Ipv4Addr = Ipv4Addr::new(192, 168, 49, 1);
const GROUP_MASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 0);
const GROUP_PREFIX: u8 = 24;
const FIRST_CLIENT_HOST: u8 = 2;
const LAST_CLIENT_HOST: u8 = 254;
const LEASE_SECS: u32 = 3600;
/// A request sent before the owner's server is up goes unanswered, so
/// each one is repeated.
const CLIENT_ATTEMPTS: usize = 5;
const CLIENT_RETRY: Duration = Duration::from_secs(2);
/// How long a group interface that went down mid-exchange gets to come
/// back by itself, as after a hardware address change, before it is
/// raised again here. The supplicant ending a group takes the
/// interface down first and removes it well within this.
const LINK_COMEBACK: Duration = Duration::from_secs(2);
const LINK_POLL: Duration = Duration::from_millis(100);
const MAX_MESSAGE_BYTES: usize = 1500;

#[derive(Debug, Error)]
pub enum DhcpError {
    #[error("{step} on {iface}: {source}")]
    Io {
        step: &'static str,
        iface: String,
        #[source]
        source: io::Error,
    },
    #[error("{step} on {iface}: {source}")]
    Netlink {
        step: &'static str,
        iface: String,
        #[source]
        source: Box<rtnetlink::Error>,
    },
    #[error("no interface named {iface}")]
    NoInterface { iface: String },
    #[error("encoding a DHCP message: {0}")]
    Encode(#[from] dhcproto::error::EncodeError),
    #[error("no DHCP {phase} on {iface}")]
    Timeout { phase: &'static str, iface: String },
    #[error("{iface} disappeared while waiting for the DHCP {phase}: the Wi-Fi Direct group ended")]
    GroupGone { phase: &'static str, iface: String },
    #[error(
        "no DHCP {phase} on {iface}: the interface went down {drops} time(s) while waiting \
         for it, so another program on this host is taking it down"
    )]
    LinkUnstable {
        phase: &'static str,
        iface: String,
        drops: usize,
    },
    #[error("the DHCP server on {iface} refused the address it offered")]
    Nak { iface: String },
    #[error("the lease on {iface} does not say who the group owner is")]
    NoOwner { iface: String },
    #[error("no device asked for an address on {iface} within {after:?}")]
    NoClient { iface: String, after: Duration },
}

impl DhcpError {
    /// Whether the interface stopped carrying frames: taken down, or
    /// removed with its group.
    fn is_link_loss(&self) -> bool {
        let Self::Io { source, .. } = self else {
            return false;
        };
        matches!(
            source.raw_os_error().map(nix::errno::Errno::from_i32),
            Some(
                nix::errno::Errno::ENETDOWN | nix::errno::Errno::ENODEV | nix::errno::Errno::ENXIO
            )
        )
    }
}

/// Where an interface stands, as the kernel lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkState {
    Up,
    Down,
    Gone,
}

impl LinkState {
    fn of(iface: &str) -> io::Result<Self> {
        let flags = nix::ifaddrs::getifaddrs()?
            .find(|address| address.interface_name == iface)
            .map(|address| address.flags);
        Ok(match flags {
            None => Self::Gone,
            Some(flags) if flags.contains(nix::net::if_::InterfaceFlags::IFF_UP) => Self::Up,
            Some(_) => Self::Down,
        })
    }
}

/// What a group owner's DHCP server granted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    pub addr: Ipv4Addr,
    pub mask: Ipv4Addr,
    /// The server that granted it: the group owner.
    pub server: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
}

impl Lease {
    fn prefix(&self) -> u8 {
        // A mask has at most 32 bits set.
        u8::try_from(u32::from(self.mask).count_ones()).unwrap_or(GROUP_PREFIX)
    }

    fn from_ack(ack: &Message) -> Self {
        let options = ack.opts();
        let mask = match options.get(OptionCode::SubnetMask) {
            Some(DhcpOption::SubnetMask(mask)) => *mask,
            _ => GROUP_MASK,
        };
        let server = match options.get(OptionCode::ServerIdentifier) {
            Some(DhcpOption::ServerIdentifier(server)) if !server.is_unspecified() => Some(*server),
            _ => None,
        };
        let router = match options.get(OptionCode::Router) {
            Some(DhcpOption::Router(routers)) => routers.first().copied(),
            _ => None,
        };
        Self {
            addr: ack.yiaddr(),
            mask,
            server,
            router,
        }
    }
}

/// A network interface, by the index netlink knows it under.
pub(super) struct Link {
    handle: rtnetlink::Handle,
    index: u32,
    iface: String,
}

impl Link {
    /// Brings `iface` up.
    pub(super) async fn raise(iface: &str) -> Result<(), DhcpError> {
        Self::open(iface).await?.up().await
    }

    async fn open(iface: &str) -> Result<Self, DhcpError> {
        let (connection, handle, _) =
            rtnetlink::new_connection().map_err(|source| DhcpError::Io {
                step: "opening netlink",
                iface: iface.to_owned(),
                source,
            })?;
        tokio::spawn(connection);
        let found = handle
            .link()
            .get()
            .match_name(iface.to_owned())
            .execute()
            .try_next()
            .await;
        let index = match found {
            Ok(Some(link)) => link.header.index,
            // The kernel answers a name it does not know with ENODEV.
            Ok(None) | Err(rtnetlink::Error::NetlinkError(_)) => {
                return Err(DhcpError::NoInterface {
                    iface: iface.to_owned(),
                });
            }
            Err(source) => {
                return Err(DhcpError::Netlink {
                    step: "looking the interface up",
                    iface: iface.to_owned(),
                    source: Box::new(source),
                });
            }
        };
        Ok(Self {
            handle,
            index,
            iface: iface.to_owned(),
        })
    }

    fn failed(&self, step: &'static str) -> impl FnOnce(rtnetlink::Error) -> DhcpError {
        let iface = self.iface.clone();
        move |source| DhcpError::Netlink {
            step,
            iface,
            source: Box::new(source),
        }
    }

    async fn up(&self) -> Result<(), DhcpError> {
        self.handle
            .link()
            .set(self.index)
            .up()
            .execute()
            .await
            .map_err(self.failed("bringing the interface up"))
    }

    /// Adds `addr`; having it already is fine.
    async fn add(&self, addr: Ipv4Addr, prefix: u8) -> Result<(), DhcpError> {
        self.handle
            .address()
            .add(self.index, IpAddr::V4(addr), prefix)
            .replace()
            .execute()
            .await
            .map_err(self.failed("adding the address"))
    }

    async fn remove(&self, addr: Ipv4Addr) -> Result<(), DhcpError> {
        let mut present = self
            .handle
            .address()
            .get()
            .set_link_index_filter(self.index)
            .set_address_filter(IpAddr::V4(addr))
            .execute();
        while let Some(message) = present
            .try_next()
            .await
            .map_err(self.failed("listing the addresses"))?
        {
            self.handle
                .address()
                .del(message)
                .execute()
                .await
                .map_err(self.failed("removing the address"))?;
        }
        Ok(())
    }
}

/// A UDP socket that only sees `iface`, for the broadcasts DHCP runs
/// on before either side has an address.
fn bind_on(iface: &str, port: u16) -> Result<UdpSocket, DhcpError> {
    let bound = || -> io::Result<UdpSocket> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        socket.set_broadcast(true)?;
        socket.bind_device(Some(iface.as_bytes()))?;
        socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
        socket.set_nonblocking(true)?;
        UdpSocket::from_std(socket.into())
    };
    bound().map_err(|source| DhcpError::Io {
        step: "binding the DHCP socket",
        iface: iface.to_owned(),
        source,
    })
}

fn encode(message: &Message) -> Result<Vec<u8>, DhcpError> {
    let mut bytes = Vec::with_capacity(576);
    message.encode(&mut Encoder::new(&mut bytes))?;
    Ok(bytes)
}

/// A UDP datagram as the Ethernet frame that carries it, for a host
/// that has no address to give a socket yet.
struct Frame;

impl Frame {
    const ETHERNET_HEADER: usize = 14;
    const IPV4_HEADER: usize = 20;
    const UDP_HEADER: usize = 8;
    const ETHERTYPE_IPV4: [u8; 2] = [0x08, 0x00];
    const UDP: u8 = 17;
    const BROADCAST_MAC: [u8; 6] = [0xff; 6];
    /// Room for the largest frame an Ethernet-sized link delivers.
    const MAX_BYTES: usize = Self::ETHERNET_HEADER + MAX_MESSAGE_BYTES;

    /// The Internet checksum over `parts` laid end to end. Only the
    /// last one may have an odd length.
    fn checksum(parts: &[&[u8]]) -> u16 {
        let mut sum = 0u16;
        for pair in parts.iter().flat_map(|part| part.chunks(2)) {
            let word = u16::from_be_bytes([
                pair.first().copied().unwrap_or(0),
                pair.get(1).copied().unwrap_or(0),
            ]);
            let (added, carry) = sum.overflowing_add(word);
            sum = added + u16::from(carry);
        }
        !sum
    }

    /// `payload` as a datagram between the two ends, each a hardware
    /// address and a socket address. `None` when it does not fit one.
    fn udp(
        from: ([u8; 6], SocketAddrV4),
        to: ([u8; 6], SocketAddrV4),
        payload: &[u8],
    ) -> Option<Vec<u8>> {
        let udp_len = u16::try_from(Self::UDP_HEADER + payload.len()).ok()?;
        let ip_len = u16::try_from(Self::IPV4_HEADER + Self::UDP_HEADER + payload.len()).ok()?;
        let addresses = [from.1.ip().octets(), to.1.ip().octets()].concat();

        let mut ip = vec![0x45, 0];
        ip.extend_from_slice(&ip_len.to_be_bytes());
        // No identification, never fragmented, 64 hops.
        ip.extend_from_slice(&[0, 0, 0x40, 0, 64, Self::UDP]);
        let ip_sum = Self::checksum(&[&ip, &addresses]);

        let mut udp = Vec::with_capacity(Self::UDP_HEADER);
        udp.extend_from_slice(&from.1.port().to_be_bytes());
        udp.extend_from_slice(&to.1.port().to_be_bytes());
        udp.extend_from_slice(&udp_len.to_be_bytes());
        let udp_sum = match Self::checksum(&[
            &addresses,
            &[0, Self::UDP],
            &udp_len.to_be_bytes(),
            &udp,
            payload,
        ]) {
            // Zero on the wire means "not computed".
            0 => u16::MAX,
            sum => sum,
        };

        let mut frame = Vec::with_capacity(Self::ETHERNET_HEADER + usize::from(ip_len));
        frame.extend_from_slice(&to.0);
        frame.extend_from_slice(&from.0);
        frame.extend_from_slice(&Self::ETHERTYPE_IPV4);
        frame.extend_from_slice(&ip);
        frame.extend_from_slice(&ip_sum.to_be_bytes());
        frame.extend_from_slice(&addresses);
        frame.extend_from_slice(&udp);
        frame.extend_from_slice(&udp_sum.to_be_bytes());
        frame.extend_from_slice(payload);
        Some(frame)
    }

    /// What the datagram in `frame` carries, when it is one from port
    /// `from` to port `to`.
    fn payload(frame: &[u8], from: u16, to: u16) -> Option<&[u8]> {
        let (ethernet, packet) = frame.split_at_checked(Self::ETHERNET_HEADER)?;
        if ethernet.get(12..)? != Self::ETHERTYPE_IPV4 {
            return None;
        }
        let first = *packet.first()?;
        let header = usize::from(first & 0x0f) * 4;
        let total = usize::from(u16::from_be_bytes([*packet.get(2)?, *packet.get(3)?]));
        let fragment = u16::from_be_bytes([*packet.get(6)?, *packet.get(7)?]) & 0x1fff;
        // Only a first fragment starts with the UDP header.
        if first >> 4 != 4 || *packet.get(9)? != Self::UDP || fragment != 0 {
            return None;
        }
        // Up to the length the header gives: short frames are padded.
        let (udp, payload) = packet
            .get(header..total)?
            .split_at_checked(Self::UDP_HEADER)?;
        let ports = [from.to_be_bytes(), to.to_be_bytes()].concat();
        (udp.get(..4)? == ports).then_some(payload)
    }
}

/// The interface below the IP stack: whole IPv4 frames in and out.
///
/// A DHCP answer reaches a host that has no address yet either as a
/// broadcast or sent to the address on offer. The IP stack drops the
/// second, and a stateful firewall the first, since a broadcast never
/// looks like the reply to anything. Here both are seen before either
/// gets a say. Needs `CAP_NET_RAW`.
struct Wire {
    socket: AsyncFd<Socket>,
    mac: [u8; 6],
}

impl Wire {
    fn open(iface: &str) -> io::Result<Self> {
        // Network byte order, as the packet family wants its protocol.
        let ipv4 = i32::from(u16::from_be_bytes(Frame::ETHERTYPE_IPV4).to_be());
        let socket = Socket::new(Domain::PACKET, Type::RAW, Some(Protocol::from(ipv4)))?;
        let link = nix::ifaddrs::getifaddrs()?
            .filter(|address| address.interface_name == iface)
            .find_map(|address| address.address?.as_link_addr().copied())
            .ok_or(io::ErrorKind::NotFound)?;
        let mac = link.addr().ok_or(io::ErrorKind::AddrNotAvailable)?;
        nix::sys::socket::bind(socket.as_raw_fd(), &link)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket: AsyncFd::new(socket)?,
            mac,
        })
    }

    async fn send(&self, frame: &[u8]) -> io::Result<()> {
        self.socket
            .async_io(Interest::WRITABLE, |socket| socket.send(frame))
            .await
            .map(drop)
    }

    async fn recv(&self, buffer: &mut [u8]) -> io::Result<usize> {
        self.socket
            .async_io(Interest::READABLE, |mut socket: &Socket| {
                socket.read(buffer)
            })
            .await
    }
}

/// The client side: asks the group owner for an address.
struct Client<'a> {
    iface: &'a str,
    wire: Wire,
    xid: u32,
}

impl<'a> Client<'a> {
    fn new(iface: &'a str) -> Result<Self, DhcpError> {
        Ok(Self {
            iface,
            wire: Self::wire(iface)?,
            xid: rand::random(),
        })
    }

    fn wire(iface: &str) -> Result<Wire, DhcpError> {
        Wire::open(iface).map_err(|source| DhcpError::Io {
            step: "opening the DHCP socket",
            iface: iface.to_owned(),
            source,
        })
    }

    fn message(&self, kind: MessageType) -> Message {
        let mut message = Message::default();
        message
            .set_chaddr(&self.wire.mac)
            .set_opcode(Opcode::BootRequest)
            .set_xid(self.xid);
        let mut client_id = vec![1]; // hardware type: Ethernet
        client_id.extend_from_slice(&self.wire.mac);
        let options = message.opts_mut();
        options.insert(DhcpOption::MessageType(kind));
        options.insert(DhcpOption::ClientIdentifier(client_id));
        options.insert(DhcpOption::ParameterRequestList(vec![
            OptionCode::SubnetMask,
            OptionCode::Router,
        ]));
        message
    }

    /// Sends the request `build` makes until the server answers it
    /// with a `want`. The request is made again for every attempt: a
    /// link that went down in between may be back with another
    /// hardware address.
    async fn exchange(
        &mut self,
        build: impl Fn(&Self) -> Message,
        want: MessageType,
        phase: &'static str,
    ) -> Result<Message, DhcpError> {
        let mut drops = 0usize;
        for attempt in 0..CLIENT_ATTEMPTS {
            let mut request = build(self);
            // Asked to answer directly and by broadcast in turn: an
            // owner may only get one of the two through to a client
            // that has no address yet.
            request.set_flags(if attempt % 2 == 0 {
                Flags::default()
            } else {
                Flags::default().set_broadcast()
            });
            match self.attempt(&request, want, phase, attempt).await {
                Ok(Some(answer)) => return Ok(answer),
                Ok(None) => {}
                Err(error) if error.is_link_loss() => {
                    drops += 1;
                    tracing::warn!(
                        iface = self.iface,
                        phase,
                        %error,
                        "miracast dhcp: the group interface went down mid-exchange"
                    );
                    self.recover(phase).await?;
                }
                Err(error) => return Err(error),
            }
        }
        let iface = self.iface.to_owned();
        Err(if drops == 0 {
            DhcpError::Timeout { phase, iface }
        } else {
            DhcpError::LinkUnstable {
                phase,
                iface,
                drops,
            }
        })
    }

    /// One request and the wait for its answer. `None` when none came.
    async fn attempt(
        &self,
        request: &Message,
        want: MessageType,
        phase: &'static str,
        attempt: usize,
    ) -> Result<Option<Message>, DhcpError> {
        let io = |source| DhcpError::Io {
            step: "talking to the DHCP server",
            iface: self.iface.to_owned(),
            source,
        };
        let here = (
            self.wire.mac,
            SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, CLIENT_PORT),
        );
        let everyone = (
            Frame::BROADCAST_MAC,
            SocketAddrV4::new(Ipv4Addr::BROADCAST, SERVER_PORT),
        );
        let frame = Frame::udp(here, everyone, &encode(request)?)
            .ok_or_else(|| io(io::ErrorKind::InvalidInput.into()))?;
        self.wire.send(&frame).await.map_err(io)?;
        let mut buffer = vec![0u8; Frame::MAX_BYTES];
        let mut heard = 0usize;
        let answer = async {
            loop {
                let len = self.wire.recv(&mut buffer).await.map_err(io)?;
                heard += 1;
                let Some(message) = buffer
                    .get(..len)
                    .and_then(|frame| Frame::payload(frame, SERVER_PORT, CLIENT_PORT))
                    .and_then(|datagram| Message::decode(&mut Decoder::new(datagram)).ok())
                else {
                    continue;
                };
                if message.xid() != self.xid {
                    continue;
                }
                match message.opts().msg_type() {
                    Some(kind) if kind == want => return Ok(message),
                    Some(MessageType::Nak) => {
                        return Err(DhcpError::Nak {
                            iface: self.iface.to_owned(),
                        });
                    }
                    _ => {}
                }
            }
        };
        if let Ok(answer) = tokio::time::timeout(CLIENT_RETRY, answer).await {
            return answer.map(Some);
        }
        tracing::debug!(
            iface = self.iface,
            phase,
            attempt,
            heard,
            "miracast dhcp: no answer among the frames heard"
        );
        Ok(None)
    }

    /// Gets the interface carrying frames again after it went down
    /// under an exchange: it is given a moment to come back by itself
    /// and raised again here when it does not.
    async fn recover(&mut self, phase: &'static str) -> Result<(), DhcpError> {
        let deadline = tokio::time::Instant::now() + LINK_COMEBACK;
        loop {
            let state = LinkState::of(self.iface).map_err(|source| DhcpError::Io {
                step: "reading the interface state",
                iface: self.iface.to_owned(),
                source,
            })?;
            match state {
                LinkState::Gone => {
                    return Err(DhcpError::GroupGone {
                        phase,
                        iface: self.iface.to_owned(),
                    });
                }
                LinkState::Up => break,
                LinkState::Down if tokio::time::Instant::now() >= deadline => {
                    Link::raise(self.iface).await?;
                    break;
                }
                LinkState::Down => tokio::time::sleep(LINK_POLL).await,
            }
        }
        // Taken down to change its hardware address, as a manager that
        // scans from a random one does, the link is back with another.
        self.wire = Self::wire(self.iface)?;
        Ok(())
    }

    async fn lease(&mut self) -> Result<Lease, DhcpError> {
        let offer = self
            .exchange(
                |client| client.message(MessageType::Discover),
                MessageType::Offer,
                "offer",
            )
            .await?;

        let request = |client: &Self| {
            let mut request = client.message(MessageType::Request);
            let options = request.opts_mut();
            options.insert(DhcpOption::RequestedIpAddress(offer.yiaddr()));
            if let Some(server) = offer.opts().get(OptionCode::ServerIdentifier) {
                options.insert(server.clone());
            }
            request
        };
        let ack = self
            .exchange(request, MessageType::Ack, "acknowledgement")
            .await?;
        Ok(Lease::from_ack(&ack))
    }
}

/// What the server makes of one message from a client.
#[derive(Debug)]
struct Answer {
    message: Message,
    /// The address the client now holds, when this confirms one.
    leased: Option<Ipv4Addr>,
}

/// The addresses a group owner has handed out, by hardware address.
#[derive(Debug, Default)]
struct Pool {
    leases: Vec<(Vec<u8>, Ipv4Addr)>,
}

impl Pool {
    /// The address of `client`: the one it had, or the next free one.
    fn address_of(&mut self, client: &[u8]) -> Option<Ipv4Addr> {
        if let Some((_, addr)) = self.leases.iter().find(|(known, _)| known == client) {
            return Some(*addr);
        }
        let [a, b, c, _] = OWNER_ADDR.octets();
        let addr = (FIRST_CLIENT_HOST..=LAST_CLIENT_HOST)
            .map(|host| Ipv4Addr::new(a, b, c, host))
            .find(|candidate| self.leases.iter().all(|(_, taken)| taken != candidate))?;
        self.leases.push((client.to_vec(), addr));
        Some(addr)
    }

    fn answer(&mut self, request: &Message) -> Option<Answer> {
        if request.opcode() != Opcode::BootRequest {
            return None;
        }
        let options = request.opts();
        match options.msg_type()? {
            MessageType::Discover => {
                let addr = self.address_of(request.chaddr())?;
                Some(Answer {
                    message: Self::reply(request, MessageType::Offer, Some(addr)),
                    leased: None,
                })
            }
            MessageType::Request => {
                if let Some(DhcpOption::ServerIdentifier(server)) =
                    options.get(OptionCode::ServerIdentifier)
                    && *server != OWNER_ADDR
                {
                    // The client took another server's offer.
                    return None;
                }
                let wanted = match options.get(OptionCode::RequestedIpAddress) {
                    Some(DhcpOption::RequestedIpAddress(addr)) => *addr,
                    _ => request.ciaddr(),
                };
                let addr = self.address_of(request.chaddr())?;
                Some(if wanted == addr {
                    Answer {
                        message: Self::reply(request, MessageType::Ack, Some(addr)),
                        leased: Some(addr),
                    }
                } else {
                    // An address from a group long gone: the client
                    // starts over and gets the current one.
                    Answer {
                        message: Self::reply(request, MessageType::Nak, None),
                        leased: None,
                    }
                })
            }
            _ => None,
        }
    }

    fn reply(request: &Message, kind: MessageType, addr: Option<Ipv4Addr>) -> Message {
        let mut message = Message::default();
        message
            .set_opcode(Opcode::BootReply)
            .set_xid(request.xid())
            .set_flags(request.flags())
            .set_chaddr(request.chaddr())
            .set_giaddr(request.giaddr())
            .set_siaddr(OWNER_ADDR);
        let options = message.opts_mut();
        options.insert(DhcpOption::MessageType(kind));
        options.insert(DhcpOption::ServerIdentifier(OWNER_ADDR));
        if let Some(addr) = addr {
            options.insert(DhcpOption::AddressLeaseTime(LEASE_SECS));
            options.insert(DhcpOption::SubnetMask(GROUP_MASK));
            options.insert(DhcpOption::Router(vec![OWNER_ADDR]));
            message.set_yiaddr(addr);
        }
        message
    }
}

/// The owner side: hands addresses out for as long as it lives.
#[derive(Debug)]
struct Server {
    task: JoinHandle<()>,
    leased: watch::Receiver<Option<Ipv4Addr>>,
}

impl Server {
    fn start(iface: &str) -> Result<Self, DhcpError> {
        let socket = bind_on(iface, SERVER_PORT)?;
        let (granted, leased) = watch::channel(None);
        let iface = iface.to_owned();
        let task = tokio::spawn(async move {
            let mut pool = Pool::default();
            let mut buffer = vec![0u8; MAX_MESSAGE_BYTES];
            // A client without an address only hears broadcasts.
            let clients = SocketAddrV4::new(Ipv4Addr::BROADCAST, CLIENT_PORT);
            loop {
                let len = match socket.recv_from(&mut buffer).await {
                    Ok((len, _)) => len,
                    Err(error) => {
                        tracing::warn!(%error, %iface, "miracast dhcp: server socket failed");
                        return;
                    }
                };
                let Some(answer) = buffer
                    .get(..len)
                    .and_then(|datagram| Message::decode(&mut Decoder::new(datagram)).ok())
                    .and_then(|request| pool.answer(&request))
                else {
                    continue;
                };
                let sent = match encode(&answer.message) {
                    Ok(bytes) => socket.send_to(&bytes, clients).await.map(drop),
                    Err(error) => {
                        tracing::warn!(%error, %iface, "miracast dhcp: answer not encoded");
                        continue;
                    }
                };
                if let Err(error) = sent {
                    tracing::warn!(%error, %iface, "miracast dhcp: answer not sent");
                    continue;
                }
                if let Some(addr) = answer.leased {
                    tracing::info!(%addr, %iface, "miracast dhcp: address handed out");
                    // Nobody waits for the peer once the link is dropped.
                    let _ = granted.send(Some(addr));
                }
            }
        });
        Ok(Self { task, leased })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Debug)]
enum Side {
    Client { owner: Ipv4Addr },
    Owner(Server),
}

/// The IP link over a Wi-Fi Direct group. Dropping it takes this
/// host's address off the interface again, which matters when the
/// group ran on the station interface.
#[derive(Debug)]
pub struct GroupLink {
    iface: String,
    local: Ipv4Addr,
    prefix: u8,
    side: Side,
}

impl GroupLink {
    /// Gives the group interface its address: as owner a fixed one,
    /// with a DHCP server for the peer, as client the one the owner
    /// hands out.
    ///
    /// # Errors
    ///
    /// When the interface cannot be configured (it needs
    /// `CAP_NET_ADMIN`, and `CAP_NET_RAW` as client or the privileged
    /// DHCP port as owner) or, as client,
    /// when the owner grants no address.
    pub async fn bring_up(iface: &str, role: GroupRole) -> Result<Self, DhcpError> {
        let link = Link::open(iface).await?;
        link.up().await?;
        match role {
            GroupRole::Owner => {
                link.add(OWNER_ADDR, GROUP_PREFIX).await?;
                let server = Server::start(iface)?;
                tracing::info!(iface, addr = %OWNER_ADDR, "miracast: group link up as owner");
                Ok(Self {
                    iface: iface.to_owned(),
                    local: OWNER_ADDR,
                    prefix: GROUP_PREFIX,
                    side: Side::Owner(server),
                })
            }
            GroupRole::Client => {
                let lease = Client::new(iface)?.lease().await?;
                let owner = lease
                    .server
                    .or(lease.router)
                    .ok_or_else(|| DhcpError::NoOwner {
                        iface: iface.to_owned(),
                    })?;
                let prefix = lease.prefix();
                link.add(lease.addr, prefix).await?;
                tracing::info!(iface, addr = %lease.addr, %owner, "miracast: group link up as client");
                Ok(Self {
                    iface: iface.to_owned(),
                    local: lease.addr,
                    prefix,
                    side: Side::Client { owner },
                })
            }
        }
    }

    /// This host's address on the group.
    #[must_use]
    pub const fn local(&self) -> Ipv4Addr {
        self.local
    }

    /// The group's network, with this host's address in it.
    #[must_use]
    pub fn subnet(&self) -> Ipv4Subnet {
        let host_bits = 32u32.saturating_sub(u32::from(self.prefix));
        let mask = u32::MAX.checked_shl(host_bits).unwrap_or(0);
        Ipv4Subnet {
            addr: self.local,
            netmask: Ipv4Addr::from(mask),
        }
    }

    /// The other device's address. An owner learns it when the peer
    /// asks for one, which it gets `limit` to do.
    ///
    /// # Errors
    ///
    /// [`DhcpError::NoClient`] when the peer never asked.
    pub async fn peer(&mut self, limit: Duration) -> Result<Ipv4Addr, DhcpError> {
        match &mut self.side {
            Side::Client { owner } => Ok(*owner),
            Side::Owner(server) => {
                let no_client = || DhcpError::NoClient {
                    iface: self.iface.clone(),
                    after: limit,
                };
                let granted = tokio::time::timeout(limit, server.leased.wait_for(Option::is_some))
                    .await
                    .map_err(|_| no_client())?;
                match granted {
                    Ok(addr) => (*addr).ok_or_else(no_client),
                    // The server task ended on a socket error.
                    Err(_) => Err(no_client()),
                }
            }
        }
    }
}

impl Drop for GroupLink {
    fn drop(&mut self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let iface = std::mem::take(&mut self.iface);
        let addr = self.local;
        runtime.spawn(async move {
            // The interface is usually gone with the group already.
            let removed = match Link::open(&iface).await {
                Ok(link) => link.remove(addr).await,
                Err(error) => Err(error),
            };
            if let Err(error) = removed {
                tracing::debug!(%error, "miracast: group address not removed");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io_failure(errno: nix::errno::Errno) -> DhcpError {
        DhcpError::Io {
            step: "talking to the DHCP server",
            iface: "p2p-wlan0-0".to_owned(),
            source: io::Error::from_raw_os_error(errno as i32),
        }
    }

    #[test]
    fn a_link_taken_down_or_removed_is_told_apart_from_other_failures() {
        use nix::errno::Errno;
        assert!(io_failure(Errno::ENETDOWN).is_link_loss());
        assert!(io_failure(Errno::ENODEV).is_link_loss());
        assert!(io_failure(Errno::ENXIO).is_link_loss());
        assert!(!io_failure(Errno::EPERM).is_link_loss());
        assert!(
            !DhcpError::Nak {
                iface: "p2p-wlan0-0".to_owned()
            }
            .is_link_loss()
        );
    }

    #[test]
    fn reads_the_state_of_an_interface() {
        assert_eq!(LinkState::of("lo").unwrap(), LinkState::Up);
        assert_eq!(LinkState::of("p2p-nonexistent-9").unwrap(), LinkState::Gone);
    }

    const PHONE: [u8; 6] = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
    const LAPTOP: [u8; 6] = [0x02, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE];

    fn from_client(mac: [u8; 6], kind: MessageType) -> Message {
        let mut message = Message::default();
        message
            .set_chaddr(&mac)
            .set_xid(0x1234_5678)
            .set_flags(Flags::default().set_broadcast());
        message.opts_mut().insert(DhcpOption::MessageType(kind));
        message
    }

    fn requesting(mac: [u8; 6], addr: Ipv4Addr) -> Message {
        let mut request = from_client(mac, MessageType::Request);
        request
            .opts_mut()
            .insert(DhcpOption::RequestedIpAddress(addr));
        request
    }

    /// What a client sees of an answer after it crossed the wire.
    fn received(answer: &Answer) -> Message {
        let bytes = encode(&answer.message).expect("encode");
        Message::decode(&mut Decoder::new(&bytes)).expect("decode")
    }

    #[test]
    fn offers_then_acknowledges_the_first_free_address() {
        let mut pool = Pool::default();
        let offer = pool
            .answer(&from_client(PHONE, MessageType::Discover))
            .expect("offer");
        assert_eq!(offer.leased, None);
        let offer = received(&offer);
        let first = Ipv4Addr::new(192, 168, 49, 2);
        assert_eq!(offer.opcode(), Opcode::BootReply);
        assert_eq!(offer.xid(), 0x1234_5678);
        assert_eq!(offer.chaddr(), PHONE);
        assert!(offer.flags().broadcast());
        assert_eq!(offer.yiaddr(), first);
        assert_eq!(offer.opts().msg_type(), Some(MessageType::Offer));

        let mut request = requesting(PHONE, first);
        request
            .opts_mut()
            .insert(DhcpOption::ServerIdentifier(OWNER_ADDR));
        let ack = pool.answer(&request).expect("ack");
        assert_eq!(ack.leased, Some(first));
        let lease = Lease::from_ack(&received(&ack));
        assert_eq!(
            lease,
            Lease {
                addr: first,
                mask: GROUP_MASK,
                server: Some(OWNER_ADDR),
                router: Some(OWNER_ADDR),
            }
        );
        assert_eq!(lease.prefix(), 24);
    }

    #[test]
    fn each_client_keeps_its_own_address() {
        let mut pool = Pool::default();
        let offered = |pool: &mut Pool, mac| {
            pool.answer(&from_client(mac, MessageType::Discover))
                .expect("offer")
                .message
                .yiaddr()
        };
        let phone = offered(&mut pool, PHONE);
        let laptop = offered(&mut pool, LAPTOP);
        assert_ne!(phone, laptop);
        assert_eq!(offered(&mut pool, PHONE), phone);
    }

    #[test]
    fn refuses_an_address_it_did_not_hand_out() {
        let mut pool = Pool::default();
        let stale = requesting(PHONE, Ipv4Addr::new(192, 168, 49, 77));
        let nak = pool.answer(&stale).expect("nak");
        assert_eq!(nak.leased, None);
        assert_eq!(nak.message.opts().msg_type(), Some(MessageType::Nak));
        assert_eq!(nak.message.yiaddr(), Ipv4Addr::UNSPECIFIED);
    }

    #[test]
    fn stays_out_of_exchanges_that_are_not_its_own() {
        let mut pool = Pool::default();
        let mut elsewhere = requesting(PHONE, Ipv4Addr::new(10, 0, 0, 7));
        elsewhere
            .opts_mut()
            .insert(DhcpOption::ServerIdentifier(Ipv4Addr::new(10, 0, 0, 1)));
        assert!(pool.answer(&elsewhere).is_none());
        assert!(
            pool.answer(&from_client(PHONE, MessageType::Release))
                .is_none()
        );

        let mut reply = from_client(PHONE, MessageType::Discover);
        reply.set_opcode(Opcode::BootReply);
        assert!(pool.answer(&reply).is_none());
    }

    #[test]
    fn runs_out_of_addresses_instead_of_reusing_one() {
        let mut pool = Pool::default();
        let hosts = u16::from(LAST_CLIENT_HOST - FIRST_CLIENT_HOST) + 1;
        for client in 0..hosts {
            assert!(pool.address_of(&client.to_be_bytes()).is_some());
        }
        assert_eq!(pool.address_of(&hosts.to_be_bytes()), None);
    }

    const SERVER_MAC: [u8; 6] = [0xa2, 0x35, 0xfc, 0x82, 0x2d, 0x95];

    fn offer_frame(payload: &[u8]) -> Vec<u8> {
        Frame::udp(
            (SERVER_MAC, SocketAddrV4::new(OWNER_ADDR, SERVER_PORT)),
            (
                [2, 0, 0, 0, 0, 1],
                SocketAddrV4::new(Ipv4Addr::new(192, 168, 49, 157), CLIENT_PORT),
            ),
            payload,
        )
        .unwrap()
    }

    #[test]
    fn a_frame_gives_back_the_datagram_it_was_built_from() {
        let frame = offer_frame(b"offer");
        assert_eq!(
            Frame::payload(&frame, SERVER_PORT, CLIENT_PORT),
            Some(&b"offer"[..])
        );
    }

    #[test]
    fn a_frame_carries_checksums_a_receiver_accepts() {
        // Odd length, so the padding of the last byte is covered too.
        let frame = offer_frame(b"offer");
        let ip = &frame[Frame::ETHERNET_HEADER..][..Frame::IPV4_HEADER];
        assert_eq!(Frame::checksum(&[ip]), 0);

        let udp = &frame[Frame::ETHERNET_HEADER + Frame::IPV4_HEADER..];
        let length = u16::try_from(udp.len()).unwrap().to_be_bytes();
        assert_eq!(
            Frame::checksum(&[&ip[12..], &[0, Frame::UDP], &length, udp]),
            0
        );
    }

    #[test]
    fn padding_after_the_datagram_is_not_part_of_it() {
        let mut frame = offer_frame(b"offer");
        frame.extend_from_slice(&[0; 18]);
        assert_eq!(
            Frame::payload(&frame, SERVER_PORT, CLIENT_PORT),
            Some(&b"offer"[..])
        );
    }

    #[test]
    fn frames_that_are_not_an_answer_are_passed_over() {
        let frame = offer_frame(b"offer");
        // This host's own request, which the socket hears as well.
        assert_eq!(Frame::payload(&frame, CLIENT_PORT, SERVER_PORT), None);

        let mut arp = frame.clone();
        arp[12..14].copy_from_slice(&[0x08, 0x06]);
        assert_eq!(Frame::payload(&arp, SERVER_PORT, CLIENT_PORT), None);

        let mut later_fragment = frame.clone();
        later_fragment[Frame::ETHERNET_HEADER + 7] = 1;
        assert_eq!(
            Frame::payload(&later_fragment, SERVER_PORT, CLIENT_PORT),
            None
        );

        assert_eq!(Frame::payload(&frame[..30], SERVER_PORT, CLIENT_PORT), None);
    }

    /// A veth pair standing in for a group: `<name>0` for the owner,
    /// `<name>1` for the client. Needs a network namespace of its own,
    /// which `unshare -rn` gives without privileges.
    struct Veth(&'static str);

    impl Veth {
        fn new(name: &'static str) -> Self {
            let veth = Self(name);
            veth.ip(&format!("link add {name}0 type veth peer name {name}1"));
            veth.ip(&format!("link set {name}0 up"));
            veth.ip(&format!("link set {name}1 up"));
            veth
        }

        fn ip(&self, args: &str) {
            let status = std::process::Command::new("ip")
                .args(args.split(' '))
                .status()
                .unwrap();
            assert!(status.success(), "ip {args}");
        }

        fn owner(&self) -> String {
            format!("{}0", self.0)
        }

        fn client(&self) -> String {
            format!("{}1", self.0)
        }
    }

    #[tokio::test]
    #[ignore = "needs a network namespace of its own: unshare -rn <test binary> --ignored"]
    async fn a_client_rides_out_its_link_going_down_with_a_new_address() {
        let veth = Veth::new("fa");
        let (owner, client) = (veth.owner(), veth.client());
        let owner_later = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            veth.ip(&format!("link set {client} down"));
            veth.ip(&format!("link set {client} address 02:00:00:00:00:42"));
            tokio::time::sleep(Duration::from_millis(300)).await;
            veth.ip(&format!("link set {client} up"));
            GroupLink::bring_up(&owner, GroupRole::Owner).await.unwrap()
        };
        let (joined, _owner) =
            tokio::join!(GroupLink::bring_up(&client, GroupRole::Client), owner_later);
        assert_eq!(joined.unwrap().local(), Ipv4Addr::new(192, 168, 49, 2));
    }

    #[tokio::test]
    #[ignore = "needs a network namespace of its own: unshare -rn <test binary> --ignored"]
    async fn a_client_raises_a_link_left_down() {
        let veth = Veth::new("fb");
        let (owner, client) = (veth.owner(), veth.client());
        let owner_later = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            veth.ip(&format!("link set {client} down"));
            GroupLink::bring_up(&owner, GroupRole::Owner).await.unwrap()
        };
        let (joined, _owner) =
            tokio::join!(GroupLink::bring_up(&client, GroupRole::Client), owner_later);
        assert_eq!(joined.unwrap().local(), Ipv4Addr::new(192, 168, 49, 2));
    }

    #[tokio::test]
    #[ignore = "needs a network namespace of its own: unshare -rn <test binary> --ignored"]
    async fn a_client_says_the_group_ended_when_its_link_is_removed() {
        let veth = Veth::new("fc");
        let client = veth.client();
        let removed = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            veth.ip(&format!("link set {client} down"));
            veth.ip(&format!("link del {client}"));
        };
        let (joined, ()) = tokio::join!(GroupLink::bring_up(&client, GroupRole::Client), removed);
        assert!(
            matches!(joined, Err(DhcpError::GroupGone { .. })),
            "{:?}",
            joined.err()
        );
    }
}
