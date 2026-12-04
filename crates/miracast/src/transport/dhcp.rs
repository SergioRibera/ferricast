//! Addresses on a Wi-Fi Direct group interface.
//!
//! A group forms without addresses. Its owner takes one and hands the
//! others out over DHCP, so until that has happened neither side can
//! reach the other's RTSP port. [`GroupLink`] does whichever side the
//! group negotiation left this host with, on the group's own interface
//! (`SO_BINDTODEVICE`) and without a system DHCP daemon: nothing
//! manages an interface the supplicant created a moment ago.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use dhcproto::v4::{DhcpOption, Flags, Message, MessageType, Opcode, OptionCode};
use dhcproto::{Decodable, Decoder, Encodable, Encoder};
use futures_util::TryStreamExt;
use socket2::{Domain, Protocol, Socket, Type};
use thiserror::Error;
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
    #[error("{iface} has no usable hardware address")]
    NoMac {
        iface: String,
        #[source]
        source: io::Error,
    },
    #[error("encoding a DHCP message: {0}")]
    Encode(#[from] dhcproto::error::EncodeError),
    #[error("no DHCP {phase} on {iface}")]
    Timeout { phase: &'static str, iface: String },
    #[error("the DHCP server on {iface} refused the address it offered")]
    Nak { iface: String },
    #[error("the lease on {iface} does not say who the group owner is")]
    NoOwner { iface: String },
    #[error("no device asked for an address on {iface} within {after:?}")]
    NoClient { iface: String, after: Duration },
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

/// The client side: asks the group owner for an address.
struct Client<'a> {
    iface: &'a str,
    socket: UdpSocket,
    mac: [u8; 6],
    xid: u32,
}

impl<'a> Client<'a> {
    fn new(iface: &'a str) -> Result<Self, DhcpError> {
        Ok(Self {
            iface,
            socket: bind_on(iface, CLIENT_PORT)?,
            mac: Self::read_mac(iface)?,
            xid: rand::random(),
        })
    }

    /// The hardware address, from sysfs: one read instead of a netlink
    /// round trip.
    fn read_mac(iface: &str) -> Result<[u8; 6], DhcpError> {
        let no_mac = |source| DhcpError::NoMac {
            iface: iface.to_owned(),
            source,
        };
        let text =
            std::fs::read_to_string(format!("/sys/class/net/{iface}/address")).map_err(no_mac)?;
        let mut mac = [0u8; 6];
        let mut octets = text.trim().split(':');
        for byte in &mut mac {
            *byte = octets
                .next()
                .and_then(|octet| u8::from_str_radix(octet, 16).ok())
                .ok_or_else(|| no_mac(io::ErrorKind::InvalidData.into()))?;
        }
        Ok(mac)
    }

    fn message(&self, kind: MessageType) -> Message {
        let mut message = Message::default();
        message
            .set_flags(Flags::default().set_broadcast())
            .set_chaddr(&self.mac)
            .set_opcode(Opcode::BootRequest)
            .set_xid(self.xid);
        let mut client_id = vec![1]; // hardware type: Ethernet
        client_id.extend_from_slice(&self.mac);
        let options = message.opts_mut();
        options.insert(DhcpOption::MessageType(kind));
        options.insert(DhcpOption::ClientIdentifier(client_id));
        options.insert(DhcpOption::ParameterRequestList(vec![
            OptionCode::SubnetMask,
            OptionCode::Router,
        ]));
        message
    }

    /// Sends `request` until the server answers it with a `want`.
    async fn exchange(
        &self,
        request: &Message,
        want: MessageType,
        phase: &'static str,
    ) -> Result<Message, DhcpError> {
        let io = |source| DhcpError::Io {
            step: "talking to the DHCP server",
            iface: self.iface.to_owned(),
            source,
        };
        let bytes = encode(request)?;
        let server = SocketAddrV4::new(Ipv4Addr::BROADCAST, SERVER_PORT);
        let mut buffer = vec![0u8; MAX_MESSAGE_BYTES];
        for _ in 0..CLIENT_ATTEMPTS {
            self.socket.send_to(&bytes, server).await.map_err(io)?;
            let answer = async {
                loop {
                    let (len, _) = self.socket.recv_from(&mut buffer).await.map_err(io)?;
                    let Some(message) = buffer
                        .get(..len)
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
                return answer;
            }
        }
        Err(DhcpError::Timeout {
            phase,
            iface: self.iface.to_owned(),
        })
    }

    async fn lease(&self) -> Result<Lease, DhcpError> {
        let discover = self.message(MessageType::Discover);
        let offer = self
            .exchange(&discover, MessageType::Offer, "offer")
            .await?;

        let mut request = self.message(MessageType::Request);
        let options = request.opts_mut();
        options.insert(DhcpOption::RequestedIpAddress(offer.yiaddr()));
        if let Some(server) = offer.opts().get(OptionCode::ServerIdentifier) {
            options.insert(server.clone());
        }
        let ack = self
            .exchange(&request, MessageType::Ack, "acknowledgement")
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
    /// `CAP_NET_ADMIN` and the privileged DHCP ports) or, as client,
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
                link.add(lease.addr, lease.prefix()).await?;
                tracing::info!(iface, addr = %lease.addr, %owner, "miracast: group link up as client");
                Ok(Self {
                    iface: iface.to_owned(),
                    local: lease.addr,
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
}
