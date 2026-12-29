//! Minimal IPv4 network stack: Ethernet framing, ARP, DHCP, DNS, TCP and a
//! small HTTP/1.0 client. The stack is polled from the kernel main loop and
//! talks to hardware through the portable [`NetDevice`] trait.

pub mod assets;
pub mod crypto;
pub mod http;
pub mod ntp;
pub mod tls;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;
use crate::util::TextBuf;

use assets::{asset_label, AssetLoader};
use http::{
    find_header_end, parse_ipv4, parse_page, parse_response_head, parse_url, resolve_location,
    HttpSession, HttpState, ParsedUrl, MAX_BODY_BYTES, MAX_REDIRECT_COUNT,
};
use tls::TlsClient;
use crypto::sha2::Sha256;

const ETH_HEADER_LEN: usize = 14;
const ETHERTYPE_IPV4: u16 = 0x0800;
const ETHERTYPE_ARP: u16 = 0x0806;
const IP_PROTO_ICMP: u8 = 1;
const IP_PROTO_TCP: u8 = 6;
const IP_PROTO_UDP: u8 = 17;

const DHCP_RETRY_TICKS: u64 = 200; // 2 s
const ARP_RETRY_TICKS: u64 = 100; // 1 s
const ARP_TTL_TICKS: u64 = 6000; // 60 s
const DNS_RETRY_TICKS: u64 = 150; // 1.5 s
const DNS_MAX_TRIES: u8 = 4;
const TCP_RETRY_TICKS: u64 = 150; // 1.5 s
const TCP_MAX_SYN_TRIES: u8 = 5;
const HTTP_TIMEOUT_TICKS: u64 = 2000; // 20 s
const HTTP_IDLE_TICKS: u64 = 1500; // 15 s
const MAX_RX_FRAMES_PER_POLL: usize = 32;

const LOCAL_DNS_PORT: u16 = 53053;
const LOCAL_NTP_PORT: u16 = 53123;
const NTP_RETRY_TICKS: u64 = 300; // 3 s
const NTP_MAX_TRIES: u8 = 3;
const NTP_TIMEOUT_TICKS: u64 = 1500; // 15 s
const NTP_RESYNC_TICKS: u64 = 24 * 3600 * 100; // 24 h
const DEFAULT_NTP_SERVER: &str = "pool.ntp.org";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct MacAddr(pub [u8; 6]);

impl MacAddr {
    pub const BROADCAST: Self = Self([0xff; 6]);
    pub const ZERO: Self = Self([0; 6]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Ipv4Addr(pub [u8; 4]);

impl Ipv4Addr {
    pub const ZERO: Self = Self([0; 4]);
    pub const BROADCAST: Self = Self([255, 255, 255, 255]);

    pub const fn new(a: u8, b: u8, c: u8, d: u8) -> Self {
        Self([a, b, c, d])
    }

    pub fn format(self, out: &mut TextBuf<20>) -> &str {
        out.clear();
        let _ = write!(out, "{}.{}.{}.{}", self.0[0], self.0[1], self.0[2], self.0[3]);
        out.as_str()
    }
}

pub fn format_mac(mac: MacAddr, out: &mut TextBuf<24>) -> &str {
    out.clear();
    let _ = write!(
        out,
        "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
        mac.0[0], mac.0[1], mac.0[2], mac.0[3], mac.0[4], mac.0[5]
    );
    out.as_str()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetPhase {
    Offline,
    Dhcp,
    Online,
    Failed,
}

impl NetPhase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Offline => "Hors ligne",
            Self::Dhcp => "Connexion…",
            Self::Online => "En ligne",
            Self::Failed => "Réseau indisponible",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockSource {
    None,
    Cmos,
    Ntp,
}

impl ClockSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "Aucune",
            Self::Cmos => "Horloge CMOS",
            Self::Ntp => "NTP",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NtpState {
    Idle,
    Resolving,
    Requesting,
    Synced,
    Failed,
}

impl NtpState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Idle => "Inactif",
            Self::Resolving => "Résolution DNS…",
            Self::Requesting => "Synchronisation…",
            Self::Synced => "Synchronisé",
            Self::Failed => "Échec",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtpStatus {
    pub state: NtpState,
    pub offset_ms: i64,
    pub delay_ms: u64,
    pub stratum: u8,
    pub server_ip: Option<Ipv4Addr>,
    pub last_sync_tick: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeStatus {
    pub unix: Option<u64>,
    pub source: ClockSource,
    pub ntp: NtpStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DnsOwner {
    Http,
    Ntp,
}

#[derive(Clone, Debug)]
struct NtpClient {
    state: NtpState,
    server: String,
    resolved_ip: Option<Ipv4Addr>,
    request_ts: u64,
    packet_sent: bool,
    sent_tick: u64,
    started_tick: u64,
    tries: u8,
    last_sync_tick: Option<u64>,
    offset_ms: i64,
    delay_ms: u64,
    stratum: u8,
    server_ip: Option<Ipv4Addr>,
    error: Option<String>,
    auto_started: bool,
}

impl NtpClient {
    fn new() -> Self {
        Self {
            state: NtpState::Idle,
            server: DEFAULT_NTP_SERVER.to_string(),
            resolved_ip: None,
            request_ts: 0,
            packet_sent: false,
            sent_tick: 0,
            started_tick: 0,
            tries: 0,
            last_sync_tick: None,
            offset_ms: 0,
            delay_ms: 0,
            stratum: 0,
            server_ip: None,
            error: None,
            auto_started: false,
        }
    }

    fn reset_query(&mut self) {
        self.resolved_ip = None;
        self.request_ts = 0;
        self.packet_sent = false;
        self.sent_tick = 0;
        self.tries = 0;
        self.error = None;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetStatus {
    pub present: bool,
    pub phase: NetPhase,
    pub ip: Ipv4Addr,
    pub gateway: Ipv4Addr,
    pub dns: Ipv4Addr,
    pub mac: MacAddr,
}

impl Default for NetStatus {
    fn default() -> Self {
        Self {
            present: false,
            phase: NetPhase::Offline,
            ip: Ipv4Addr::ZERO,
            gateway: Ipv4Addr::ZERO,
            dns: Ipv4Addr::ZERO,
            mac: MacAddr::ZERO,
        }
    }
}

#[derive(Clone, Debug)]
pub struct NetLogLine {
    pub error: bool,
    pub text: String,
}

/// Hardware abstraction used by [`NetStack`]. The kernel implements this on
/// top of the Intel e1000 driver; host tests can provide a mock device.
pub trait NetDevice {
    /// Pop one received Ethernet frame (without FCS) into `buf`.
    fn receive(&mut self, buf: &mut [u8]) -> Option<usize>;
    /// Queue one Ethernet frame for transmission.
    fn transmit(&mut self, frame: &[u8]) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DhcpState {
    Selecting,
    Requesting,
    Bound,
}

#[derive(Clone, Copy, Debug)]
struct DhcpClient {
    state: DhcpState,
    xid: u32,
    server_id: Ipv4Addr,
    offered: Ipv4Addr,
    mask: Ipv4Addr,
    gateway: Ipv4Addr,
    dns: Ipv4Addr,
    lease_secs: u32,
    last_sent: u64,
    attempts: u32,
}

impl DhcpClient {
    const fn new() -> Self {
        Self {
            state: DhcpState::Selecting,
            xid: 0,
            server_id: Ipv4Addr::ZERO,
            offered: Ipv4Addr::ZERO,
            mask: Ipv4Addr::ZERO,
            gateway: Ipv4Addr::ZERO,
            dns: Ipv4Addr::ZERO,
            lease_secs: 0,
            last_sent: 0,
            attempts: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ArpEntry {
    ip: Ipv4Addr,
    mac: MacAddr,
    expires: u64,
}

const ARP_SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TcpState {
    Closed,
    SynSent,
    Established,
    PeerClosed,
}

#[derive(Clone, Copy, Debug)]
struct TcpConn {
    active: bool,
    state: TcpState,
    peer_ip: Ipv4Addr,
    peer_port: u16,
    local_port: u16,
    iss: u32,
    snd_nxt: u32,
    rcv_nxt: u32,
    last_sent: u64,
    syn_tries: u8,
}

impl TcpConn {
    const fn new() -> Self {
        Self {
            active: false,
            state: TcpState::Closed,
            peer_ip: Ipv4Addr::ZERO,
            peer_port: 0,
            local_port: 0,
            iss: 0,
            snd_nxt: 0,
            rcv_nxt: 0,
            last_sent: 0,
            syn_tries: 0,
        }
    }
}

pub struct NetStack {
    mac: MacAddr,
    present: bool,
    phase: NetPhase,
    ip: Ipv4Addr,
    netmask: Ipv4Addr,
    gateway: Ipv4Addr,
    dns: Ipv4Addr,
    dhcp: DhcpClient,
    arp: [Option<ArpEntry>; ARP_SLOTS],
    arp_pending_ip: Ipv4Addr,
    arp_last_req: u64,
    ip_ident: u16,
    // DNS state shared by the HTTP request and the NTP client (one query at
    // a time; `dns_owner` tells which requester the pending answer belongs to).
    dns_id: u16,
    dns_next_id: u16,
    dns_active: bool,
    dns_packet_sent: bool,
    dns_sent_tick: u64,
    dns_tries: u8,
    dns_answer: Option<Result<Ipv4Addr, &'static str>>,
    dns_owner: DnsOwner,
    ntp: NtpClient,
    tcp: TcpConn,
    /// Ethernet source MAC of the frame currently being processed, used to
    /// learn neighbor entries from IPv4 traffic.
    recent_src_mac: Option<MacAddr>,
    pub http: HttpSession,
    /// Page session saved while `http` carries an image asset request.
    saved_http: Option<HttpSession>,
    /// Pending image queue and decoded-image cache for the browser.
    assets: AssetLoader,
    /// TLS client session for the current HTTPS request.
    tls: TlsClient,
    tls_request_sent: bool,
    /// Entropy pool mixed by the kernel (timing samples) for TLS randomness.
    entropy_pool: [u8; 32],
    entropy_counter: u64,
    /// Current UTC time and the tick at which it was set, used for
    /// certificate validity checks, the UI clock and NTP offset display.
    wall_clock_unix: Option<u64>,
    wall_clock_tick: u64,
    clock_source: ClockSource,
    logs: Vec<NetLogLine>,
    pub rx_frames: u64,
    pub tx_frames: u64,
}

impl Default for NetStack {
    fn default() -> Self {
        Self::new()
    }
}

impl NetStack {
    pub fn new() -> Self {
        let mut entropy_pool = [0u8; 32];
        for (i, byte) in entropy_pool.iter_mut().enumerate() {
            *byte = (i as u8).wrapping_mul(37).wrapping_add(11);
        }
        Self {
            mac: MacAddr::ZERO,
            present: false,
            phase: NetPhase::Offline,
            ip: Ipv4Addr::ZERO,
            netmask: Ipv4Addr::ZERO,
            gateway: Ipv4Addr::ZERO,
            dns: Ipv4Addr::ZERO,
            dhcp: DhcpClient::new(),
            arp: [None; ARP_SLOTS],
            arp_pending_ip: Ipv4Addr::ZERO,
            arp_last_req: 0,
            ip_ident: 1,
            dns_id: 0,
            dns_next_id: 0x4d44,
            dns_active: false,
            dns_packet_sent: false,
            dns_sent_tick: 0,
            dns_tries: 0,
            dns_answer: None,
            dns_owner: DnsOwner::Http,
            ntp: NtpClient::new(),
            tcp: TcpConn::new(),
            recent_src_mac: None,
            http: HttpSession::new(),
            saved_http: None,
            assets: AssetLoader::new(),
            tls: TlsClient::new(),
            tls_request_sent: false,
            entropy_pool,
            entropy_counter: 0,
            wall_clock_unix: None,
            wall_clock_tick: 0,
            clock_source: ClockSource::None,
            logs: Vec::new(),
            rx_frames: 0,
            tx_frames: 0,
        }
    }

    /// Set the wall clock (UTC seconds since the Unix epoch) at `ticks` and
    /// record where the time came from (CMOS RTC or NTP).
    pub fn set_wall_clock_at(&mut self, unix_secs: u64, ticks: u64, source: ClockSource) {
        self.wall_clock_unix = Some(unix_secs);
        self.wall_clock_tick = ticks;
        self.clock_source = source;
    }

    /// Set the wall clock from the CMOS RTC at tick 0 (compatibility helper).
    pub fn set_wall_clock(&mut self, unix_secs: u64) {
        self.set_wall_clock_at(unix_secs, 0, ClockSource::Cmos);
    }

    /// Current UTC time extrapolated from the wall clock with PIT ticks.
    pub fn current_unix(&self, ticks: u64) -> Option<u64> {
        let base = self.wall_clock_unix?;
        Some(base.saturating_add(ticks.saturating_sub(self.wall_clock_tick) / 100))
    }

    /// Wall clock with sub-second remainder in PIT ticks (0..100).
    fn wall_clock_subsecond(&self, ticks: u64) -> Option<(u64, u32)> {
        let base = self.wall_clock_unix?;
        let elapsed = ticks.saturating_sub(self.wall_clock_tick);
        Some((base.saturating_add(elapsed / 100), (elapsed % 100) as u32))
    }

    pub fn clock_source(&self) -> ClockSource {
        self.clock_source
    }

    pub fn ntp_status(&self) -> NtpStatus {
        NtpStatus {
            state: self.ntp.state,
            offset_ms: self.ntp.offset_ms,
            delay_ms: self.ntp.delay_ms,
            stratum: self.ntp.stratum,
            server_ip: self.ntp.server_ip,
            last_sync_tick: self.ntp.last_sync_tick,
        }
    }

    pub fn ntp_server(&self) -> &str {
        &self.ntp.server
    }

    pub fn ntp_error(&self) -> Option<&str> {
        self.ntp.error.as_deref()
    }

    pub fn time_status(&self, ticks: u64) -> TimeStatus {
        TimeStatus {
            unix: self.current_unix(ticks),
            source: self.clock_source,
            ntp: self.ntp_status(),
        }
    }

    /// Configure the NTP server hostname or literal IPv4 address. An empty
    /// value is ignored; a change restarts synchronization on the next poll.
    pub fn set_ntp_server(&mut self, server: &str) {
        let server = server.trim();
        if server.is_empty() || server.len() > 253 {
            return;
        }
        if server != self.ntp.server {
            self.cancel_ntp_dns();
            self.ntp.server = server.to_string();
            self.ntp.reset_query();
            self.ntp.state = NtpState::Idle;
            self.ntp.auto_started = false;
        }
    }

    /// Ask for an immediate NTP synchronization. Returns false (and logs an
    /// error) when the network is not online yet.
    pub fn request_time_sync(&mut self, ticks: u64) -> bool {
        if self.phase != NetPhase::Online {
            self.ntp.state = NtpState::Failed;
            self.ntp.error = Some("réseau indisponible".to_string());
            self.push_log(true, "NTP erreur : réseau indisponible".to_string());
            return false;
        }
        self.start_ntp_sync(ticks);
        true
    }

    /// Test hook: prevent NTP from auto-starting on the next polls so mock
    /// tests of other protocols see deterministic frames.
    #[cfg(test)]
    pub(crate) fn disable_auto_ntp(&mut self) {
        self.ntp.auto_started = true;
    }

    /// Mix timing/hardware samples into the entropy pool used to derive TLS
    /// client randoms and ephemeral X25519 keys.
    pub fn mix_entropy(&mut self, sample: &[u8]) {
        let mut h = Sha256::new();
        h.update(&self.entropy_pool);
        h.update(sample);
        h.update(&self.entropy_counter.to_le_bytes());
        self.entropy_counter = self.entropy_counter.wrapping_add(1);
        self.entropy_pool = h.finalize();
    }

    fn derive_entropy(&mut self, ticks: u64) -> [u8; 64] {
        self.entropy_counter = self.entropy_counter.wrapping_add(1);
        let mut h = Sha256::new();
        h.update(&self.entropy_pool);
        h.update(&self.entropy_counter.to_le_bytes());
        h.update(&ticks.to_le_bytes());
        let first = h.finalize();
        let mut h2 = Sha256::new();
        h2.update(&first);
        h2.update(&self.entropy_pool);
        h2.update(b"MiniDesignOS TLS entropy");
        let second = h2.finalize();
        let mut out = [0u8; 64];
        out[..32].copy_from_slice(&first);
        out[32..].copy_from_slice(&second);
        let mut h3 = Sha256::new();
        h3.update(&second);
        h3.update(&first);
        h3.update(&self.entropy_counter.to_le_bytes());
        self.entropy_pool = h3.finalize();
        out
    }

    /// The page session shown to the UI. While an image asset is being fetched
    /// into [`Self::http`], this returns the saved page session instead.
    pub fn display_http(&self) -> &HttpSession {
        self.saved_http.as_ref().unwrap_or(&self.http)
    }

    /// Decoded images available to the layout engine (canonical URL -> image).
    pub fn images(&self) -> &crate::image::ImageMap {
        self.assets.cache()
    }

    /// Bumped whenever the decoded-image cache changes.
    pub fn image_revision(&self) -> u64 {
        self.assets.revision()
    }

    /// Number of images still queued or in flight for the current page.
    pub fn images_pending(&self) -> usize {
        self.assets.pending()
    }

    /// Test helper: insert a decoded image into the cache as if it had been
    /// fetched from the network.
    #[cfg(test)]
    pub(crate) fn test_store_image(&mut self, key: &str, image: crate::image::Image) {
        self.assets.store(key.to_string(), image);
    }

    fn cancel_asset_fetch(&mut self) {
        self.assets.abort();
        if let Some(saved) = self.saved_http.take() {
            self.http = saved;
        }
    }

    /// Inform the stack that a supported NIC with this MAC is present. DHCP
    /// discovery starts on the next `poll`.
    pub fn attach(&mut self, mac: MacAddr, ticks: u64) {
        self.cancel_asset_fetch();
        self.mac = mac;
        self.present = true;
        self.phase = NetPhase::Dhcp;
        self.ip = Ipv4Addr::ZERO;
        self.netmask = Ipv4Addr::ZERO;
        self.gateway = Ipv4Addr::ZERO;
        self.dns = Ipv4Addr::ZERO;
        self.arp = [None; ARP_SLOTS];
        self.dhcp = DhcpClient::new();
        self.dhcp.xid = 0x4d44_0000u32
            ^ (ticks as u32).wrapping_mul(0x9e37_79b1)
            ^ ((mac.0[4] as u32) << 8)
            ^ mac.0[5] as u32;
        if self.dhcp.xid == 0 {
            self.dhcp.xid = 0x1234_5678;
        }
        self.dhcp.last_sent = u64::MAX; // force an immediate first DISCOVER
        self.cancel_ntp_dns();
        self.ntp.reset_query();
        self.ntp.state = NtpState::Idle;
        self.ntp.auto_started = false;
        self.push_log(false, format!("DHCP : découverte (MAC {})", format_mac(mac, &mut TextBuf::<24>::new())));
    }

    pub fn is_present(&self) -> bool {
        self.present
    }

    pub fn status(&self) -> NetStatus {
        NetStatus {
            present: self.present,
            phase: self.phase,
            ip: self.ip,
            gateway: self.gateway,
            dns: self.dns,
            mac: self.mac,
        }
    }

    /// Drain format strings waiting to be mirrored to the kernel serial log.
    pub fn drain_logs(&mut self) -> Vec<NetLogLine> {
        core::mem::take(&mut self.logs)
    }

    fn push_log(&mut self, error: bool, text: String) {
        if self.logs.len() < 48 {
            self.logs.push(NetLogLine { error, text });
        }
    }

    /// Advance the stack: receive frames, run DHCP timers, and drive the
    /// current HTTP request. Call regularly from the kernel main loop.
    pub fn poll(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        // Start the next queued image only when the page session was already
        // `Done` before this poll. This keeps `nettest` and the UI observing
        // the page's `Done` state for at least one poll before assets begin.
        self.pump_assets(ticks);
        let mut buf = [0u8; 2048];
        for _ in 0..MAX_RX_FRAMES_PER_POLL {
            match dev.receive(&mut buf) {
                Some(len) => {
                    if len == 0 {
                        continue;
                    }
                    let n = len.min(buf.len());
                    self.rx_frames = self.rx_frames.wrapping_add(1);
                    self.on_frame(&buf[..n], ticks, dev);
                }
                None => break,
            }
        }
        self.poll_dhcp(ticks, dev);
        self.poll_http(ticks, dev);
        self.poll_ntp(ticks, dev);
    }

    // ---------------------------------------------------------------------
    // Frame I/O helpers
    // ---------------------------------------------------------------------

    fn transmit(&mut self, dev: &mut dyn NetDevice, frame: &[u8]) -> bool {
        let ok = dev.transmit(frame);
        if ok {
            self.tx_frames = self.tx_frames.wrapping_add(1);
        }
        ok
    }

    fn send_eth(&mut self, dev: &mut dyn NetDevice, dst: MacAddr, ethertype: u16, payload: &[u8]) -> bool {
        let mut frame = vec![0u8; (ETH_HEADER_LEN + payload.len()).max(60)];
        frame[0..6].copy_from_slice(&dst.0);
        frame[6..12].copy_from_slice(&self.mac.0);
        frame[12..14].copy_from_slice(&ethertype.to_be_bytes());
        frame[14..14 + payload.len()].copy_from_slice(payload);
        self.transmit(dev, &frame)
    }

    fn send_ipv4(
        &mut self,
        dev: &mut dyn NetDevice,
        src: Ipv4Addr,
        dst: Ipv4Addr,
        proto: u8,
        payload: &[u8],
    ) -> bool {
        if payload.len() + 20 > 1500 {
            return false;
        }
        let dst_mac = if dst == Ipv4Addr::BROADCAST {
            MacAddr::BROADCAST
        } else {
            let hop = self.next_hop(dst);
            match self.arp_lookup(hop, 0) {
                Some(mac) => mac,
                None => return false,
            }
        };
        let total_len = (20 + payload.len()) as u16;
        let mut packet = vec![0u8; total_len as usize];
        packet[0] = 0x45;
        packet[1] = 0;
        packet[2..4].copy_from_slice(&total_len.to_be_bytes());
        let id = self.ip_ident;
        self.ip_ident = self.ip_ident.wrapping_add(1);
        packet[4..6].copy_from_slice(&id.to_be_bytes());
        packet[6..8].copy_from_slice(&0x4000u16.to_be_bytes()); // DF
        packet[8] = 64;
        packet[9] = proto;
        packet[12..16].copy_from_slice(&src.0);
        packet[16..20].copy_from_slice(&dst.0);
        let csum = checksum(&packet[..20]);
        packet[10..12].copy_from_slice(&csum.to_be_bytes());
        packet[20..].copy_from_slice(payload);
        self.send_eth(dev, dst_mac, ETHERTYPE_IPV4, &packet)
    }

    fn send_udp(
        &mut self,
        dev: &mut dyn NetDevice,
        src_ip: Ipv4Addr,
        dst_ip: Ipv4Addr,
        src_port: u16,
        dst_port: u16,
        payload: &[u8],
    ) -> bool {
        let len = 8 + payload.len();
        if len > 1472 {
            return false;
        }
        let mut udp = vec![0u8; len];
        udp[0..2].copy_from_slice(&src_port.to_be_bytes());
        udp[2..4].copy_from_slice(&dst_port.to_be_bytes());
        udp[4..6].copy_from_slice(&(len as u16).to_be_bytes());
        udp[8..].copy_from_slice(payload);
        let mut csum = l4_checksum(src_ip, dst_ip, IP_PROTO_UDP, &udp);
        if csum == 0 {
            csum = 0xffff;
        }
        udp[6..8].copy_from_slice(&csum.to_be_bytes());
        self.send_ipv4(dev, src_ip, dst_ip, IP_PROTO_UDP, &udp)
    }

    // ---------------------------------------------------------------------
    // ARP
    // ---------------------------------------------------------------------

    fn next_hop(&self, dst: Ipv4Addr) -> Ipv4Addr {
        if self.ip == Ipv4Addr::ZERO || self.netmask == Ipv4Addr::ZERO {
            return dst;
        }
        let same_net = (dst.0[0] & self.netmask.0[0] == self.ip.0[0] & self.netmask.0[0])
            && (dst.0[1] & self.netmask.0[1] == self.ip.0[1] & self.netmask.0[1])
            && (dst.0[2] & self.netmask.0[2] == self.ip.0[2] & self.netmask.0[2])
            && (dst.0[3] & self.netmask.0[3] == self.ip.0[3] & self.netmask.0[3]);
        if same_net || self.gateway == Ipv4Addr::ZERO {
            dst
        } else {
            self.gateway
        }
    }

    fn arp_lookup(&mut self, ip: Ipv4Addr, now: u64) -> Option<MacAddr> {
        for slot in self.arp.iter_mut() {
            if let Some(entry) = slot {
                if now != 0 && entry.expires != 0 && now > entry.expires {
                    *slot = None;
                    continue;
                }
                if entry.ip == ip {
                    return Some(entry.mac);
                }
            }
        }
        None
    }

    fn arp_insert(&mut self, ip: Ipv4Addr, mac: MacAddr, ticks: u64) {
        if ip == Ipv4Addr::ZERO || mac == MacAddr::ZERO || mac == MacAddr::BROADCAST {
            return;
        }
        let mut free: Option<usize> = None;
        let mut oldest_idx = 0usize;
        let mut oldest_exp = u64::MAX;
        for (i, slot) in self.arp.iter().enumerate() {
            match slot {
                Some(e) if e.ip == ip => {
                    self.arp[i] = Some(ArpEntry {
                        ip,
                        mac,
                        expires: ticks.saturating_add(ARP_TTL_TICKS),
                    });
                    return;
                }
                Some(e) => {
                    if e.expires < oldest_exp {
                        oldest_exp = e.expires;
                        oldest_idx = i;
                    }
                    if ticks > e.expires && free.is_none() {
                        free = Some(i);
                    }
                }
                None => {
                    if free.is_none() {
                        free = Some(i);
                    }
                }
            }
        }
        let idx = free.unwrap_or(oldest_idx);
        self.arp[idx] = Some(ArpEntry {
            ip,
            mac,
            expires: ticks.saturating_add(ARP_TTL_TICKS),
        });
    }

    fn send_arp_request(&mut self, dev: &mut dyn NetDevice, target_ip: Ipv4Addr) {
        let mut p = [0u8; 28];
        p[0..2].copy_from_slice(&1u16.to_be_bytes());
        p[2..4].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
        p[4] = 6;
        p[5] = 4;
        p[6..8].copy_from_slice(&1u16.to_be_bytes());
        p[8..14].copy_from_slice(&self.mac.0);
        p[14..18].copy_from_slice(&self.ip.0);
        // target MAC already zero
        p[24..28].copy_from_slice(&target_ip.0);
        self.send_eth(dev, MacAddr::BROADCAST, ETHERTYPE_ARP, &p);
    }

    fn send_arp_reply(&mut self, dev: &mut dyn NetDevice, dst_mac: MacAddr, dst_ip: Ipv4Addr) {
        let mut p = [0u8; 28];
        p[0..2].copy_from_slice(&1u16.to_be_bytes());
        p[2..4].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
        p[4] = 6;
        p[5] = 4;
        p[6..8].copy_from_slice(&2u16.to_be_bytes());
        p[8..14].copy_from_slice(&self.mac.0);
        p[14..18].copy_from_slice(&self.ip.0);
        p[18..24].copy_from_slice(&dst_mac.0);
        p[24..28].copy_from_slice(&dst_ip.0);
        self.send_eth(dev, dst_mac, ETHERTYPE_ARP, &p);
    }

    /// Resolve the MAC for a destination, sending a rate-limited ARP request
    /// when it is not cached yet.
    fn resolve_mac(&mut self, dst: Ipv4Addr, ticks: u64, dev: &mut dyn NetDevice) -> Option<MacAddr> {
        if dst == Ipv4Addr::BROADCAST {
            return Some(MacAddr::BROADCAST);
        }
        let target = self.next_hop(dst);
        if target == Ipv4Addr::ZERO {
            return None;
        }
        if let Some(mac) = self.arp_lookup(target, ticks) {
            return Some(mac);
        }
        if self.arp_pending_ip != target
            || ticks.saturating_sub(self.arp_last_req) >= ARP_RETRY_TICKS
        {
            self.send_arp_request(dev, target);
            self.arp_pending_ip = target;
            self.arp_last_req = ticks;
        }
        None
    }

    fn on_arp(&mut self, payload: &[u8], ticks: u64, dev: &mut dyn NetDevice) {
        if payload.len() < 28 {
            return;
        }
        let htype = be16(payload, 0);
        let ptype = be16(payload, 2);
        if htype != 1 || ptype != ETHERTYPE_IPV4 || payload[4] != 6 || payload[5] != 4 {
            return;
        }
        let op = be16(payload, 6);
        let sha = MacAddr([payload[8], payload[9], payload[10], payload[11], payload[12], payload[13]]);
        let spa = Ipv4Addr([payload[14], payload[15], payload[16], payload[17]]);
        let tha = MacAddr([payload[18], payload[19], payload[20], payload[21], payload[22], payload[23]]);
        let tpa = Ipv4Addr([payload[24], payload[25], payload[26], payload[27]]);
        if spa != Ipv4Addr::ZERO {
            self.arp_insert(spa, sha, ticks);
        }
        if op == 1 && self.phase == NetPhase::Online && tpa == self.ip {
            let _ = tha;
            self.send_arp_reply(dev, sha, spa);
        }
    }

    // ---------------------------------------------------------------------
    // Receive path
    // ---------------------------------------------------------------------

    fn on_frame(&mut self, frame: &[u8], ticks: u64, dev: &mut dyn NetDevice) {
        if frame.len() < ETH_HEADER_LEN {
            return;
        }
        let dst = MacAddr([frame[0], frame[1], frame[2], frame[3], frame[4], frame[5]]);
        if dst != self.mac && dst != MacAddr::BROADCAST && (dst.0[0] & 1) == 0 {
            return;
        }
        let ethertype = u16::from_be_bytes([frame[12], frame[13]]);
        let payload = &frame[ETH_HEADER_LEN..];
        self.recent_src_mac = Some(MacAddr([
            frame[6], frame[7], frame[8], frame[9], frame[10], frame[11],
        ]));
        match ethertype {
            ETHERTYPE_ARP => self.on_arp(payload, ticks, dev),
            ETHERTYPE_IPV4 => self.on_ipv4(payload, ticks, dev),
            _ => {}
        }
        self.recent_src_mac = None;
    }

    fn on_ipv4(&mut self, packet: &[u8], ticks: u64, dev: &mut dyn NetDevice) {
        if packet.len() < 20 {
            return;
        }
        if packet[0] >> 4 != 4 {
            return;
        }
        let ihl = ((packet[0] & 0x0f) as usize) * 4;
        if ihl < 20 || packet.len() < ihl {
            return;
        }
        let total_len = be16(packet, 2) as usize;
        if total_len < ihl || total_len > packet.len() {
            return;
        }
        if checksum(&packet[..ihl]) != 0 {
            return;
        }
        let flags_frag = be16(packet, 6);
        if flags_frag & 0x3fff != 0 {
            return; // fragments are not supported
        }
        let proto = packet[9];
        let src = Ipv4Addr([packet[12], packet[13], packet[14], packet[15]]);
        let dst = Ipv4Addr([packet[16], packet[17], packet[18], packet[19]]);
        let payload = &packet[ihl..total_len];

        // Learn the sender's MAC from IPv4 traffic too (so replies to DNS/TCP
        // peers do not need a second ARP round-trip).
        if let Some(mac) = self.recent_src_mac {
            if src != Ipv4Addr::ZERO && src != Ipv4Addr::BROADCAST && !self.is_local_ip(src) {
                self.arp_insert(src, mac, ticks);
            }
        }

        match proto {
            IP_PROTO_UDP => self.on_udp(src, dst, payload, ticks, dev),
            IP_PROTO_TCP => {
                if dst == self.ip {
                    self.on_tcp(src, dst, payload, ticks, dev);
                }
            }
            IP_PROTO_ICMP => {
                if dst == self.ip {
                    self.on_icmp(src, dst, payload, dev);
                }
            }
            _ => {}
        }
    }

    fn is_local_ip(&self, ip: Ipv4Addr) -> bool {
        ip == self.ip
    }

    fn on_udp(
        &mut self,
        src_ip: Ipv4Addr,
        _dst_ip: Ipv4Addr,
        udp: &[u8],
        ticks: u64,
        dev: &mut dyn NetDevice,
    ) {
        if udp.len() < 8 {
            return;
        }
        let src_port = be16(udp, 0);
        let dst_port = be16(udp, 2);
        let len = be16(udp, 4) as usize;
        if len < 8 || len > udp.len() {
            return;
        }
        let payload = &udp[8..len];
        if dst_port == 68 && self.phase == NetPhase::Dhcp {
            self.on_dhcp(payload, dev);
        } else if src_port == 53 && dst_port == LOCAL_DNS_PORT {
            // DNS response
            let _ = src_ip;
            self.on_dns(payload);
        } else if src_port == ntp::NTP_PORT && dst_port == LOCAL_NTP_PORT {
            self.on_ntp_response(src_ip, payload, ticks);
        }
    }

    fn on_icmp(&mut self, src: Ipv4Addr, _dst: Ipv4Addr, icmp: &[u8], dev: &mut dyn NetDevice) {
        if icmp.len() < 8 || icmp[0] != 8 || icmp[1] != 0 {
            return;
        }
        // Echo request -> echo reply.
        let mut reply = icmp.to_vec();
        reply[0] = 0;
        reply[2] = 0;
        reply[3] = 0;
        let csum = checksum(&reply);
        reply[2..4].copy_from_slice(&csum.to_be_bytes());
        if self.phase == NetPhase::Online {
            let _ = self.send_ipv4(dev, self.ip, src, IP_PROTO_ICMP, &reply);
        }
    }

    // ---------------------------------------------------------------------
    // DHCP
    // ---------------------------------------------------------------------

    fn poll_dhcp(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        if self.phase != NetPhase::Dhcp {
            return;
        }
        let due = self.dhcp.last_sent > ticks
            || ticks.saturating_sub(self.dhcp.last_sent) >= DHCP_RETRY_TICKS;
        if !due {
            return;
        }
        self.dhcp.last_sent = ticks;
        self.dhcp.attempts = self.dhcp.attempts.saturating_add(1);
        match self.dhcp.state {
            DhcpState::Selecting => {
                let xid = self.dhcp.xid;
                self.send_dhcp(dev, 1, xid, Ipv4Addr::ZERO, Ipv4Addr::ZERO);
                if self.dhcp.attempts == 5 {
                    self.push_log(true, "DHCP : aucune réponse du serveur".to_string());
                }
            }
            DhcpState::Requesting => {
                let xid = self.dhcp.xid;
                let offered = self.dhcp.offered;
                let server = self.dhcp.server_id;
                self.send_dhcp(dev, 3, xid, offered, server);
            }
            DhcpState::Bound => {}
        }
    }

    fn send_dhcp(&mut self, dev: &mut dyn NetDevice, msg_type: u8, xid: u32, requested: Ipv4Addr, server: Ipv4Addr) {
        let mut pkt = vec![0u8; 300];
        pkt[0] = 1; // BOOTREQUEST
        pkt[1] = 1; // Ethernet
        pkt[2] = 6; // MAC length
        pkt[3] = 0;
        pkt[4..8].copy_from_slice(&xid.to_be_bytes());
        // flags: broadcast (0x8000) so replies do not require IP configuration yet
        pkt[10..12].copy_from_slice(&0x8000u16.to_be_bytes());
        pkt[28..34].copy_from_slice(&self.mac.0);
        pkt[236..240].copy_from_slice(&[99, 130, 83, 99]);
        let mut pos = 240usize;
        // Message type.
        pkt[pos] = 53;
        pkt[pos + 1] = 1;
        pkt[pos + 2] = msg_type;
        pos += 3;
        // Client identifier.
        pkt[pos] = 61;
        pkt[pos + 1] = 7;
        pkt[pos + 2] = 1;
        pkt[pos + 3..pos + 9].copy_from_slice(&self.mac.0);
        pos += 9;
        // Parameter request list: subnet, router, DNS.
        pkt[pos] = 55;
        pkt[pos + 1] = 3;
        pkt[pos + 2] = 1;
        pkt[pos + 3] = 3;
        pkt[pos + 4] = 6;
        pos += 5;
        // Hostname.
        let host = b"MiniDesignOS";
        pkt[pos] = 12;
        pkt[pos + 1] = host.len() as u8;
        pkt[pos + 2..pos + 2 + host.len()].copy_from_slice(host);
        pos += 2 + host.len();
        if msg_type == 3 {
            // Requested IP address.
            pkt[pos] = 50;
            pkt[pos + 1] = 4;
            pkt[pos + 2..pos + 6].copy_from_slice(&requested.0);
            pos += 6;
            // Server identifier.
            pkt[pos] = 54;
            pkt[pos + 1] = 4;
            pkt[pos + 2..pos + 6].copy_from_slice(&server.0);
            pos += 6;
        }
        pkt[pos] = 255;
        let _ = self.send_udp(dev, Ipv4Addr::ZERO, Ipv4Addr::BROADCAST, 68, 67, &pkt);
    }

    fn on_dhcp(&mut self, pkt: &[u8], dev: &mut dyn NetDevice) {
        if pkt.len() < 240 || pkt[0] != 2 || pkt[236..240] != [99, 130, 83, 99] {
            return;
        }
        let xid = be32(pkt, 4);
        if xid != self.dhcp.xid {
            return;
        }
        let yiaddr = Ipv4Addr([pkt[16], pkt[17], pkt[18], pkt[19]]);
        let siaddr = Ipv4Addr([pkt[20], pkt[21], pkt[22], pkt[23]]);
        let mut msg_type = 0u8;
        let mut server = siaddr;
        let mut mask = self.dhcp.mask;
        let mut gateway = self.dhcp.gateway;
        let mut dns = self.dhcp.dns;
        let mut lease = 0u32;
        let mut pos = 240usize;
        while pos < pkt.len() {
            let code = pkt[pos];
            if code == 0 {
                pos += 1;
                continue;
            }
            if code == 255 {
                break;
            }
            if pos + 1 >= pkt.len() {
                break;
            }
            let len = pkt[pos + 1] as usize;
            if pos + 2 + len > pkt.len() {
                break;
            }
            let val = &pkt[pos + 2..pos + 2 + len];
            match code {
                53 if len >= 1 => msg_type = val[0],
                54 if len >= 4 => server = Ipv4Addr([val[0], val[1], val[2], val[3]]),
                1 if len >= 4 => mask = Ipv4Addr([val[0], val[1], val[2], val[3]]),
                3 if len >= 4 => gateway = Ipv4Addr([val[0], val[1], val[2], val[3]]),
                6 if len >= 4 => dns = Ipv4Addr([val[0], val[1], val[2], val[3]]),
                51 if len >= 4 => lease = be32(val, 0),
                _ => {}
            }
            pos += 2 + len;
        }

        match (self.dhcp.state, msg_type) {
            (DhcpState::Selecting, 2) => {
                self.dhcp.offered = yiaddr;
                self.dhcp.server_id = server;
                self.dhcp.mask = mask;
                self.dhcp.gateway = gateway;
                self.dhcp.dns = dns;
                self.dhcp.lease_secs = lease;
                self.dhcp.state = DhcpState::Requesting;
                self.dhcp.last_sent = u64::MAX; // send REQUEST immediately
                self.push_log(
                    false,
                    format!(
                        "DHCP : offre {} (serveur {})",
                        yiaddr.format(&mut TextBuf::<20>::new()),
                        server.format(&mut TextBuf::<20>::new())
                    ),
                );
            }
            (DhcpState::Requesting, 5) => {
                self.ip = yiaddr;
                self.netmask = if mask == Ipv4Addr::ZERO {
                    Ipv4Addr::new(255, 255, 255, 0)
                } else {
                    mask
                };
                self.gateway = gateway;
                self.dns = dns;
                self.dhcp.state = DhcpState::Bound;
                self.dhcp.lease_secs = lease;
                self.dhcp.server_id = server;
                self.phase = NetPhase::Online;
                self.push_log(
                    false,
                    format!(
                        "DHCP : bail obtenu ip={} gw={} dns={} ({} s)",
                        self.ip.format(&mut TextBuf::<20>::new()),
                        self.gateway.format(&mut TextBuf::<20>::new()),
                        self.dns.format(&mut TextBuf::<20>::new()),
                        lease
                    ),
                );
            }
            (DhcpState::Requesting, 6) => {
                self.dhcp.state = DhcpState::Selecting;
                self.dhcp.offered = Ipv4Addr::ZERO;
                self.dhcp.last_sent = u64::MAX;
                self.push_log(true, "DHCP : demande refusée, nouvelle tentative".to_string());
            }
            _ => {
                let _ = dev;
            }
        }
    }

    // ---------------------------------------------------------------------
    // DNS
    // ---------------------------------------------------------------------

    fn start_dns_query(&mut self, host: &str, owner: DnsOwner) {
        self.dns_next_id = self.dns_next_id.wrapping_add(1);
        if self.dns_next_id == 0 {
            self.dns_next_id = 1;
        }
        self.dns_id = self.dns_next_id;
        self.dns_owner = owner;
        self.dns_active = true;
        self.dns_packet_sent = false;
        self.dns_sent_tick = 0;
        self.dns_tries = 0;
        self.dns_answer = None;
        let _ = host;
    }

    fn cancel_ntp_dns(&mut self) {
        if self.dns_active && self.dns_owner == DnsOwner::Ntp {
            self.dns_active = false;
            self.dns_packet_sent = false;
            self.dns_answer = None;
        }
    }

    fn send_dns_query(&mut self, dev: &mut dyn NetDevice, host: &str, ticks: u64) -> bool {
        let mut q = Vec::with_capacity(64);
        q.extend_from_slice(&self.dns_id.to_be_bytes());
        q.extend_from_slice(&0x0100u16.to_be_bytes()); // RD
        q.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
        q.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
        q.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
        q.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
        for label in host.trim_end_matches('.').split('.') {
            if label.is_empty() || label.len() > 63 {
                return false;
            }
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&1u16.to_be_bytes()); // QTYPE A
        q.extend_from_slice(&1u16.to_be_bytes()); // QCLASS IN
        self.dns_sent_tick = ticks;
        let ok = self.send_udp(dev, self.ip, self.dns, LOCAL_DNS_PORT, 53, &q);
        if ok {
            self.tx_frames = self.tx_frames.wrapping_add(0);
        }
        ok
    }

    fn on_dns(&mut self, msg: &[u8]) {
        if !self.dns_active || msg.len() < 12 {
            return;
        }
        if be16(msg, 0) != self.dns_id {
            return;
        }
        let flags = be16(msg, 2);
        if flags & 0x8000 == 0 {
            return; // not a response
        }
        let rcode = flags & 0x000f;
        if rcode != 0 {
            self.dns_answer = Some(Err(match rcode {
                3 => "DNS : nom de domaine introuvable",
                2 => "DNS : échec du serveur",
                _ => "DNS : erreur de résolution",
            }));
            return;
        }
        let qd = be16(msg, 4) as usize;
        let an = be16(msg, 6) as usize;
        let mut pos = 12usize;
        for _ in 0..qd {
            match skip_dns_name(msg, pos) {
                Some(p) => pos = p,
                None => return,
            }
            if pos + 4 > msg.len() {
                return;
            }
            pos += 4;
        }
        for _ in 0..an {
            match skip_dns_name(msg, pos) {
                Some(p) => pos = p,
                None => return,
            }
            if pos + 10 > msg.len() {
                return;
            }
            let rtype = be16(msg, pos);
            let rclass = be16(msg, pos + 2);
            let rdlen = be16(msg, pos + 8) as usize;
            pos += 10;
            if pos + rdlen > msg.len() {
                return;
            }
            if rtype == 1 && rclass == 1 && rdlen == 4 {
                self.dns_answer = Some(Ok(Ipv4Addr([msg[pos], msg[pos + 1], msg[pos + 2], msg[pos + 3]])));
                return;
            }
            pos += rdlen;
        }
        self.dns_answer = Some(Err("DNS : aucune adresse IPv4"));
    }

    // ---------------------------------------------------------------------
    // NTP (SNTP v4 client over UDP)
    // ---------------------------------------------------------------------

    fn start_ntp_sync(&mut self, ticks: u64) {
        self.cancel_ntp_dns();
        self.ntp.reset_query();
        self.ntp.auto_started = true;
        self.ntp.started_tick = ticks;
        let server = self.ntp.server.clone();
        if let Some(ip) = parse_ipv4(&server) {
            self.ntp.resolved_ip = Some(ip);
            self.ntp.server_ip = Some(ip);
            self.ntp.state = NtpState::Requesting;
        } else {
            self.ntp.state = NtpState::Resolving;
        }
    }

    fn ntp_fail(&mut self, msg: &str) {
        self.cancel_ntp_dns();
        self.ntp.state = NtpState::Failed;
        self.ntp.packet_sent = false;
        self.ntp.error = Some(msg.to_string());
        self.push_log(true, format!("NTP erreur : {}", msg));
    }

    fn ntp_local_timestamp(&self, ticks: u64) -> u64 {
        match self.wall_clock_subsecond(ticks) {
            Some((secs, sub)) => {
                ntp::unix_to_ntp(secs, ntp::ticks_to_fraction(sub as u64, 100))
            }
            // Without a wall clock the sample computation still yields the
            // absolute server time because the local timestamp only acts as
            // an arbitrary reference point.
            None => ntp::unix_to_ntp(0, 0),
        }
    }

    fn poll_ntp(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        if self.phase != NetPhase::Online {
            return;
        }
        if !self.ntp.auto_started {
            self.start_ntp_sync(ticks);
        } else if self.ntp.state == NtpState::Synced {
            if let Some(last) = self.ntp.last_sync_tick {
                if ticks.saturating_sub(last) >= NTP_RESYNC_TICKS {
                    self.start_ntp_sync(ticks);
                }
            }
        }
        let state = self.ntp.state;
        if state != NtpState::Resolving && state != NtpState::Requesting {
            return;
        }
        if ticks.saturating_sub(self.ntp.started_tick) > NTP_TIMEOUT_TICKS {
            self.ntp_fail("délai d’attente dépassé");
            return;
        }
        match state {
            NtpState::Resolving => self.poll_ntp_resolving(ticks, dev),
            NtpState::Requesting => self.poll_ntp_requesting(ticks, dev),
            _ => {}
        }
    }

    fn poll_ntp_resolving(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        if self.dns_active && self.dns_owner != DnsOwner::Ntp {
            return; // HTTP owns the shared DNS state; wait for it.
        }
        if self.dns_active {
            if let Some(answer) = self.dns_answer.take() {
                self.dns_active = false;
                self.dns_packet_sent = false;
                match answer {
                    Ok(ip) => {
                        self.ntp.resolved_ip = Some(ip);
                        self.ntp.server_ip = Some(ip);
                        self.ntp.state = NtpState::Requesting;
                        self.ntp.request_ts = 0;
                        self.ntp.packet_sent = false;
                        self.ntp.sent_tick = 0;
                        self.ntp.tries = 0;
                        self.push_log(
                            false,
                            format!(
                                "DNS : {} → {}",
                                self.ntp.server,
                                ip.format(&mut TextBuf::<20>::new())
                            ),
                        );
                    }
                    Err(msg) => {
                        let cleaned = msg.strip_prefix("DNS : ").unwrap_or(msg);
                        self.ntp_fail(cleaned);
                    }
                }
                return;
            }
            if !self.dns_packet_sent {
                if self.resolve_mac(self.dns, ticks, dev).is_none() {
                    return;
                }
                let host = self.ntp.server.clone();
                if self.send_dns_query(dev, &host, ticks) {
                    self.dns_packet_sent = true;
                    self.dns_tries = self.dns_tries.saturating_add(1);
                }
            } else if ticks.saturating_sub(self.dns_sent_tick) >= DNS_RETRY_TICKS {
                if self.dns_tries >= DNS_MAX_TRIES {
                    self.ntp_fail("résolution DNS impossible");
                    return;
                }
                self.dns_packet_sent = false;
            }
            return;
        }
        let host = self.ntp.server.clone();
        self.start_dns_query(&host, DnsOwner::Ntp);
    }

    fn poll_ntp_requesting(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        let Some(server_ip) = self.ntp.resolved_ip else {
            self.ntp_fail("adresse du serveur inconnue");
            return;
        };
        if self.ntp.packet_sent && ticks.saturating_sub(self.ntp.sent_tick) >= NTP_RETRY_TICKS {
            if self.ntp.tries >= NTP_MAX_TRIES {
                self.ntp_fail("le serveur ne répond pas");
                return;
            }
            self.ntp.packet_sent = false;
        }
        if !self.ntp.packet_sent {
            if self.ntp.tries > 0 && ticks.saturating_sub(self.ntp.sent_tick) < NTP_RETRY_TICKS {
                return;
            }
            if self.resolve_mac(server_ip, ticks, dev).is_none() {
                return;
            }
            let ts = self.ntp_local_timestamp(ticks);
            let req = ntp::build_request(ts);
            self.ntp.tries = self.ntp.tries.saturating_add(1);
            self.ntp.sent_tick = ticks;
            if self.send_udp(dev, self.ip, server_ip, LOCAL_NTP_PORT, ntp::NTP_PORT, &req) {
                self.ntp.request_ts = ts;
                self.ntp.packet_sent = true;
            } else if self.ntp.tries >= NTP_MAX_TRIES {
                self.ntp_fail("envoi de la requête impossible");
            }
        }
    }

    fn on_ntp_response(&mut self, src_ip: Ipv4Addr, payload: &[u8], ticks: u64) {
        if self.ntp.state != NtpState::Requesting || !self.ntp.packet_sent {
            return;
        }
        if self.ntp.resolved_ip != Some(src_ip) {
            return;
        }
        let decoded = match ntp::decode_response(payload, self.ntp.request_ts) {
            Ok(d) => d,
            Err(ntp::NtpError::OriginateMismatch) => return, // stale reply
            Err(e) => {
                let cleaned = e.message().strip_prefix("NTP : ").unwrap_or(e.message());
                self.ntp_fail(cleaned);
                return;
            }
        };
        let rtt = ticks.saturating_sub(self.ntp.sent_tick);
        let Some(sample) = ntp::compute_sample(
            self.ntp.request_ts,
            rtt,
            100,
            decoded.receive_ts,
            decoded.transmit_ts,
        ) else {
            self.ntp_fail("horodatage du serveur invalide");
            return;
        };
        if !(ntp::MIN_PLAUSIBLE_UNIX..=ntp::MAX_PLAUSIBLE_UNIX).contains(&sample.unix_secs) {
            self.ntp_fail("heure du serveur incohérente");
            return;
        }
        self.set_wall_clock_at(sample.unix_secs, ticks, ClockSource::Ntp);
        self.ntp.state = NtpState::Synced;
        self.ntp.packet_sent = false;
        self.ntp.last_sync_tick = Some(ticks);
        self.ntp.offset_ms = sample.offset_ms;
        self.ntp.delay_ms = sample.delay_ms;
        self.ntp.stratum = decoded.stratum;
        self.ntp.error = None;
        let (y, mo, d, h, mi, s) = crate::util::utc_from_unix(sample.unix_secs);
        let msg = format!(
            "NTP : heure synchronisée avec {} ({}) — {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC (strate {}, décalage {:+} ms, délai {} ms)",
            self.ntp.server,
            src_ip.format(&mut TextBuf::<20>::new()),
            y,
            mo,
            d,
            h,
            mi,
            s,
            decoded.stratum,
            sample.offset_ms,
            sample.delay_ms
        );
        self.push_log(false, msg);
    }

    // ---------------------------------------------------------------------
    // TCP
    // ---------------------------------------------------------------------

    fn tcp_begin(&mut self, peer_ip: Ipv4Addr, peer_port: u16, ticks: u64) {
        let port = 49152u16.wrapping_add((self.http.generation as u16).wrapping_mul(37) & 0x3fff);
        let port = if port < 49152 { port + 49152 } else { port };
        let iss = 0x5245_5300u32
            ^ (ticks as u32).wrapping_mul(0x9e37_79b1)
            ^ (self.http.generation as u32).wrapping_mul(0x85eb_ca6b);
        self.tcp = TcpConn {
            active: true,
            state: TcpState::SynSent,
            peer_ip,
            peer_port,
            local_port: port,
            iss,
            snd_nxt: iss.wrapping_add(1),
            rcv_nxt: 0,
            last_sent: ticks,
            syn_tries: 1,
        };
    }

    fn send_tcp_raw(
        &mut self,
        dev: &mut dyn NetDevice,
        flags: u8,
        seq: u32,
        ack: u32,
        payload: &[u8],
    ) -> bool {
        if !self.tcp.active {
            return false;
        }
        if payload.len() + 40 > 1500 {
            return false;
        }
        let peer_ip = self.tcp.peer_ip;
        if self.resolve_mac(peer_ip, self.tcp.last_sent, dev).is_none() {
            return false;
        }
        let len = 20 + payload.len();
        let mut seg = vec![0u8; len];
        seg[0..2].copy_from_slice(&self.tcp.local_port.to_be_bytes());
        seg[2..4].copy_from_slice(&self.tcp.peer_port.to_be_bytes());
        seg[4..8].copy_from_slice(&seq.to_be_bytes());
        seg[8..12].copy_from_slice(&ack.to_be_bytes());
        seg[12] = 0x50; // data offset 5 words
        seg[13] = flags;
        seg[14..16].copy_from_slice(&64240u16.to_be_bytes());
        seg[20..].copy_from_slice(payload);
        let csum = l4_checksum(self.ip, peer_ip, IP_PROTO_TCP, &seg);
        seg[16..18].copy_from_slice(&csum.to_be_bytes());
        self.send_ipv4(dev, self.ip, peer_ip, IP_PROTO_TCP, &seg)
    }

    fn tcp_send_ack(&mut self, dev: &mut dyn NetDevice) -> bool {
        let seq = self.tcp.snd_nxt;
        let ack = self.tcp.rcv_nxt;
        self.send_tcp_raw(dev, 0x10, seq, ack, &[])
    }

    fn tcp_send_fin(&mut self, dev: &mut dyn NetDevice, ticks: u64) {
        if !self.tcp.active {
            return;
        }
        self.tcp.last_sent = ticks;
        let seq = self.tcp.snd_nxt;
        let ack = self.tcp.rcv_nxt;
        if self.send_tcp_raw(dev, 0x11, seq, ack, &[]) {
            self.tcp.snd_nxt = self.tcp.snd_nxt.wrapping_add(1);
        }
        self.tcp.active = false;
        self.tcp.state = TcpState::Closed;
    }

    fn on_tcp(&mut self, src_ip: Ipv4Addr, _dst_ip: Ipv4Addr, seg: &[u8], ticks: u64, dev: &mut dyn NetDevice) {
        if seg.len() < 20 {
            return;
        }
        let off = ((seg[12] >> 4) as usize) * 4;
        if off < 20 || off > seg.len() {
            return;
        }
        let src_port = be16(seg, 0);
        let dst_port = be16(seg, 2);
        let seq = be32(seg, 4);
        let ack = be32(seg, 8);
        let flags = seg[13];
        let payload = &seg[off..];
        if !self.tcp.active {
            return;
        }
        if src_ip != self.tcp.peer_ip || src_port != self.tcp.peer_port || dst_port != self.tcp.local_port {
            return;
        }
        if flags & 0x04 != 0 {
            // RST
            self.http_fail(ticks, "Connexion réinitialisée par le serveur");
            self.tcp.active = false;
            return;
        }
        match self.tcp.state {
            TcpState::SynSent => {
                const SYN: u8 = 0x02;
                const ACK: u8 = 0x10;
                if flags & (SYN | ACK) == (SYN | ACK) && ack == self.tcp.iss.wrapping_add(1) {
                    self.tcp.rcv_nxt = seq.wrapping_add(1);
                    self.tcp.snd_nxt = self.tcp.iss.wrapping_add(1);
                    self.tcp.state = TcpState::Established;
                    let _ = self.resolve_mac(src_ip, ticks, dev);
                    let _ = self.tcp_send_ack(dev);
                    self.tcp.last_sent = ticks;
                    self.start_http_request(dev, ticks);
                }
            }
            TcpState::Established => {
                let payload_len = payload.len();
                let mut accepted = false;
                if payload_len > 0 {
                    if seq == self.tcp.rcv_nxt {
                        let n = payload_len as u32;
                        self.tcp.rcv_nxt = self.tcp.rcv_nxt.wrapping_add(n);
                        accepted = true;
                        self.http_on_tcp_payload(payload, ticks, dev);
                        if self.http.state != HttpState::Done && self.http.state != HttpState::Failed {
                            let _ = self.tcp_send_ack(dev);
                        }
                    } else if seq.wrapping_sub(self.tcp.rcv_nxt) < 0x8000_0000 {
                        // Future data: duplicate ACK; sender will resend.
                        let _ = self.tcp_send_ack(dev);
                    } else {
                        // Retransmitted old data: duplicate ACK.
                        let _ = self.tcp_send_ack(dev);
                    }
                }
                if self.tcp.active && (flags & 0x01 != 0) {
                    // FIN consumes one sequence number after any payload.
                    let fin_seq = seq.wrapping_add(payload_len as u32);
                    if fin_seq == self.tcp.rcv_nxt {
                        self.tcp.rcv_nxt = self.tcp.rcv_nxt.wrapping_add(1);
                        self.tcp.state = TcpState::PeerClosed;
                        let _ = self.tcp_send_ack(dev);
                        self.tcp_send_fin(dev, ticks);
                        let _ = accepted;
                        if self.http.state != HttpState::Done && self.http.state != HttpState::Failed {
                            self.http_finish(ticks, false);
                        }
                    }
                } else if self.tcp.state == TcpState::PeerClosed && self.http.state != HttpState::Done {
                    let _ = accepted;
                }
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------------
    // HTTP
    // ---------------------------------------------------------------------

    /// Start loading a URL in the built-in browser. Returns immediately; the
    /// request progresses while `poll` is called. Any pending image assets for
    /// the previous page are aborted.
    pub fn request(&mut self, input: &str, ticks: u64) {
        self.cancel_asset_fetch();
        self.http.generation = self.http.generation.wrapping_add(1);
        let _ = self.configure_http_request(input, ticks, false);
    }

    /// Reset the shared TCP/TLS/DNS state and parse `input` into `self.http`.
    /// The caller must have prepared `self.http` (fresh session or reset) and
    /// set its generation.
    fn configure_http_request(&mut self, input: &str, ticks: u64, asset: bool) -> bool {
        self.http.reset_transfer();
        self.http.redirects = 0;
        self.http.started_tick = ticks;
        self.http.last_activity_tick = ticks;
        self.dns_owner = DnsOwner::Http;
        self.dns_active = false;
        self.dns_packet_sent = false;
        self.dns_answer = None;
        self.tcp = TcpConn::new();
        self.tls = TlsClient::new();
        self.tls_request_sent = false;
        self.http.url = input.trim().to_string();

        if self.phase != NetPhase::Online {
            self.http.state = HttpState::Failed;
            self.http.error = Some(match self.phase {
                NetPhase::Dhcp => "Réseau en cours de configuration (DHCP)…".to_string(),
                NetPhase::Failed => "Le réseau n’a pas pu être configuré".to_string(),
                _ => "Aucune carte réseau disponible".to_string(),
            });
            return false;
        }
        match parse_url(input) {
            Ok(parsed) => {
                self.http.url = parsed.full_url();
                self.http.host = parsed.host.clone();
                self.http.port = parsed.port;
                self.http.path = parsed.path.clone();
                self.http.tls = parsed.tls;
                self.http.resolved_ip = parsed.ipv4;
                self.http.state = if parsed.ipv4.is_some() {
                    HttpState::Connecting
                } else {
                    HttpState::Resolving
                };
                if asset {
                    self.push_log(false, format!("Image GET {}", self.http.url));
                } else {
                    self.push_log(false, format!("GET {}", self.http.url));
                }
                true
            }
            Err(err) => {
                self.http.state = HttpState::Failed;
                self.http.error = Some(err.message().to_string());
                false
            }
        }
    }

    // ---------------------------------------------------------------------
    // Image assets
    // ---------------------------------------------------------------------

    /// Start queued images while the page session is idle and `Done`. `data:`
    /// URIs are decoded locally in a loop; the first network asset is loaded
    /// into `http` while the page session is parked in `saved_http`.
    fn pump_assets(&mut self, ticks: u64) {
        if self.saved_http.is_some() || self.http.state != HttpState::Done {
            return;
        }
        if self.http.page.as_ref().and_then(|p| p.html.as_ref()).is_none() {
            self.assets.abort();
            return;
        }
        loop {
            let Some(key) = self.assets.pop_next() else {
                return;
            };
            if self.assets.contains(&key) {
                continue;
            }
            if crate::image::starts_with_data_scheme(&key) {
                self.load_data_uri_asset(&key);
                continue;
            }
            if self.phase != NetPhase::Online {
                // The page could only be displayed from cache while offline;
                // skip network assets rather than failing each one in turn.
                self.assets.abort();
                return;
            }
            let saved = core::mem::replace(&mut self.http, HttpSession::new());
            self.http.generation = self.assets.next_generation(saved.generation);
            self.saved_http = Some(saved);
            self.assets.in_flight = Some(key.clone());
            if self.configure_http_request(&key, ticks, true) {
                return;
            }
            let reason = self
                .http
                .error
                .clone()
                .unwrap_or_else(|| "requête impossible".to_string());
            self.finish_asset_failure(&key, &reason);
            if self.saved_http.is_some() || self.http.state != HttpState::Done {
                return;
            }
        }
    }

    fn load_data_uri_asset(&mut self, key: &str) {
        let decoded = crate::image::decode_data_uri(key).and_then(|(bytes, _mime)| {
            let label = asset_label(key);
            match crate::image::decode_with_format(&bytes) {
                Ok((image, fmt)) => Ok((image, fmt, bytes.len(), label)),
                Err(err) => Err(err),
            }
        });
        match decoded {
            Ok((image, fmt, bytes, label)) => {
                let (w, h) = (image.width, image.height);
                self.push_log(
                    false,
                    format!(
                        "Image {}×{} {} ({} octets) — {}",
                        w, h, fmt.name(), bytes, label
                    ),
                );
                self.assets.store(key.to_string(), image);
            }
            Err(err) => {
                self.push_log(
                    true,
                    format!("Image data ignorée : {} — {}", err.message(), asset_label(key)),
                );
            }
        }
    }

    /// Log an asset setup failure and restore the parked page session.
    fn finish_asset_failure(&mut self, key: &str, reason: &str) {
        self.push_log(
            true,
            format!("Image échouée : {} — {}", reason, asset_label(key)),
        );
        self.assets.in_flight = None;
        self.tcp.active = false;
        self.tcp.state = TcpState::Closed;
        if self.dns_owner == DnsOwner::Http {
            self.dns_active = false;
            self.dns_packet_sent = false;
            self.dns_answer = None;
        }
        if let Some(saved) = self.saved_http.take() {
            self.http = saved;
        }
    }

    /// Finish an image transfer running in `http`: decode and cache the image
    /// (or log the failure), then restore the page session.
    fn finish_asset_transfer(&mut self, _ticks: u64, truncated: bool) {
        let mut body = if self.http.chunked {
            http::decode_chunked(&self.http.raw).unwrap_or_else(|| self.http.raw.clone())
        } else {
            self.http.raw.clone()
        };
        let mut trunc = truncated || self.http.truncated_body;
        if let Some(cl) = self.http.content_length {
            if body.len() > cl {
                body.truncate(cl);
            }
        }
        if body.len() > MAX_BODY_BYTES {
            body.truncate(MAX_BODY_BYTES);
            trunc = true;
        }
        let status = self.http.status_code.unwrap_or(0);
        let key = self
            .assets
            .in_flight
            .clone()
            .unwrap_or_else(|| self.http.url.clone());
        let label = asset_label(&key);
        if (200..300).contains(&status) && !body.is_empty() && !trunc {
            match crate::image::decode_with_format(&body) {
                Ok((image, fmt)) => {
                    let (w, h) = (image.width, image.height);
                    self.push_log(
                        false,
                        format!(
                            "Image {}×{} {} ({} octets) — {}",
                            w, h, fmt.name(), body.len(), label
                        ),
                    );
                    self.assets.in_flight = None;
                    self.assets.store(key, image);
                }
                Err(err) => {
                    self.push_log(
                        true,
                        format!("Image ignorée : {} — {}", err.message(), label),
                    );
                    self.assets.in_flight = None;
                }
            }
        } else {
            let why = if status != 0 && !(200..300).contains(&status) {
                format!("HTTP {}", status)
            } else if trunc {
                "réponse tronquée".to_string()
            } else {
                "réponse vide".to_string()
            };
            self.push_log(true, format!("Image ignorée : {} — {}", why, label));
            self.assets.in_flight = None;
        }
        if let Some(saved) = self.saved_http.take() {
            self.http = saved;
        }
        self.tcp.active = false;
        self.tcp.state = TcpState::Closed;
        if self.dns_owner == DnsOwner::Http {
            self.dns_active = false;
            self.dns_packet_sent = false;
            self.dns_answer = None;
        }
    }

    fn poll_http(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        if !self.http.is_busy() {
            return;
        }
        if self.phase != NetPhase::Online {
            self.http_fail(ticks, "Réseau indisponible");
            return;
        }
        if ticks.saturating_sub(self.http.started_tick) > HTTP_TIMEOUT_TICKS {
            self.http_fail(ticks, "Délai d’attente dépassé");
            return;
        }
        match self.http.state {
            HttpState::Resolving => self.poll_http_resolving(ticks, dev),
            HttpState::Connecting => self.poll_http_connecting(ticks, dev),
            HttpState::Securing => {
                if ticks.saturating_sub(self.http.last_activity_tick) > HTTP_IDLE_TICKS {
                    self.http_fail(ticks, "TLS : le serveur ne répond plus");
                }
            }
            HttpState::Receiving => {
                if ticks.saturating_sub(self.http.last_activity_tick) > HTTP_IDLE_TICKS {
                    self.http_fail(ticks, "Le serveur ne répond plus");
                }
            }
            _ => {}
        }
    }

    fn poll_http_resolving(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        // A literal IPv4 host goes straight to the TCP phase.
        if let Some(ip) = self.http.resolved_ip {
            let _ = ip;
            self.http.state = HttpState::Connecting;
            self.http.last_activity_tick = ticks;
            return;
        }
        // HTTP requests have priority over NTP for the shared DNS state.
        if self.dns_active && self.dns_owner != DnsOwner::Http {
            self.dns_active = false;
            self.dns_packet_sent = false;
            self.dns_answer = None;
        }
        if self.dns_owner == DnsOwner::Http {
            if let Some(answer) = self.dns_answer.take() {
                self.dns_active = false;
                match answer {
                    Ok(ip) => {
                        self.http.resolved_ip = Some(ip);
                        self.http.state = HttpState::Connecting;
                        self.http.last_activity_tick = ticks;
                        self.push_log(
                            false,
                            format!(
                                "DNS : {} → {}",
                                self.http.host,
                                ip.format(&mut TextBuf::<20>::new())
                            ),
                        );
                    }
                    Err(msg) => self.http_fail(ticks, msg),
                }
                return;
            }
        }
        if !self.dns_active {
            let host = self.http.host.clone();
            self.start_dns_query(&host, DnsOwner::Http);
        }
        if !self.dns_packet_sent {
            if self.resolve_mac(self.dns, ticks, dev).is_none() {
                return; // ARP resolution in progress; resolve_mac retries itself
            }
            let host = self.http.host.clone();
            if self.send_dns_query(dev, &host, ticks) {
                self.dns_packet_sent = true;
                self.dns_tries = self.dns_tries.saturating_add(1);
            }
        } else if ticks.saturating_sub(self.dns_sent_tick) >= DNS_RETRY_TICKS {
            if self.dns_tries >= DNS_MAX_TRIES {
                self.http_fail(ticks, "DNS : délai dépassé");
                return;
            }
            self.dns_packet_sent = false;
        }
    }

    fn poll_http_connecting(&mut self, ticks: u64, dev: &mut dyn NetDevice) {
        let Some(ip) = self.http.resolved_ip else {
            self.http.state = HttpState::Resolving;
            return;
        };
        if !self.tcp.active {
            if self.resolve_mac(ip, ticks, dev).is_none() {
                return;
            }
            self.tcp_begin(ip, self.http.port, ticks);
            let iss = self.tcp.iss;
            if !self.send_tcp_raw(dev, 0x02, iss, 0, &[]) {
                // rare: MAC vanished; retry via poll
                self.tcp.last_sent = ticks.saturating_sub(TCP_RETRY_TICKS);
            }
            return;
        }
        if self.tcp.state == TcpState::SynSent
            && ticks.saturating_sub(self.tcp.last_sent) >= TCP_RETRY_TICKS
        {
            if self.tcp.syn_tries >= TCP_MAX_SYN_TRIES {
                self.http_fail(ticks, "Connexion : délai dépassé");
                return;
            }
            self.tcp.syn_tries = self.tcp.syn_tries.saturating_add(1);
            self.tcp.last_sent = ticks;
            let iss = self.tcp.iss;
            let _ = self.send_tcp_raw(dev, 0x02, iss, 0, &[]);
        }
    }

    fn http_request_bytes(&self) -> String {
        let default_port = if self.http.tls { 443 } else { 80 };
        let host_header = if self.http.port == default_port {
            self.http.host.clone()
        } else {
            format!("{}:{}", self.http.host, self.http.port)
        };
        format!(
            "GET {} HTTP/1.0\r\nHost: {}\r\nUser-Agent: MiniDesignOS/{}\r\nAccept: text/html, text/plain;q=0.9, */*;q=0.5\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
            self.http.path,
            host_header,
            crate::version()
        )
    }

    fn tcp_send_stream(&mut self, dev: &mut dyn NetDevice, data: &[u8]) -> bool {
        for chunk in data.chunks(1400) {
            let seq = self.tcp.snd_nxt;
            let ack = self.tcp.rcv_nxt;
            if !self.send_tcp_raw(dev, 0x18, seq, ack, chunk) {
                return false;
            }
            self.tcp.snd_nxt = self.tcp.snd_nxt.wrapping_add(chunk.len() as u32);
        }
        true
    }

    fn send_tls_outgoing(&mut self, dev: &mut dyn NetDevice) -> bool {
        let outgoing = self.tls.take_outgoing();
        if outgoing.is_empty() {
            return true;
        }
        self.tcp_send_stream(dev, &outgoing)
    }

    fn start_http_request(&mut self, dev: &mut dyn NetDevice, ticks: u64) {
        if self.http.state == HttpState::Done || self.http.state == HttpState::Failed {
            return;
        }
        self.http.last_activity_tick = ticks;
        self.tcp.last_sent = ticks;
        if self.http.tls {
            let Some(now) = self.current_unix(ticks) else {
                self.http_fail(ticks, "Horloge système indisponible pour vérifier le certificat HTTPS");
                return;
            };
            let entropy = self.derive_entropy(ticks);
            let is_ip = parse_ipv4(&self.http.host).is_some();
            self.tls.start(&self.http.host, is_ip, now, &entropy);
            self.tls_request_sent = false;
            self.http.tls_summary = None;
            self.http.state = HttpState::Securing;
            if !self.send_tls_outgoing(dev) {
                self.http_fail(ticks, "Impossible d’envoyer le ClientHello TLS");
            }
            return;
        }
        let request = self.http_request_bytes();
        if !self.tcp_send_stream(dev, request.as_bytes()) {
            self.http_fail(ticks, "Impossible d’envoyer la requête HTTP");
            return;
        }
        self.http.state = HttpState::Receiving;
        self.http.last_activity_tick = ticks;
    }

    /// TCP payload handler: feeds the TLS record layer for HTTPS requests and
    /// forwards decrypted/plain bytes to the HTTP parser.
    fn http_on_tcp_payload(&mut self, data: &[u8], ticks: u64, dev: &mut dyn NetDevice) {
        if !self.http.tls {
            self.http_on_data(data, ticks);
            return;
        }
        self.http.last_activity_tick = ticks;
        self.tls.feed_tcp(data);
        if !self.send_tls_outgoing(dev) && !self.tls.is_failed() {
            self.http_fail(ticks, "Impossible d’envoyer les données TLS");
            return;
        }
        if self.tls.is_failed() {
            let msg = self
                .tls
                .error()
                .unwrap_or("Erreur TLS inconnue")
                .to_string();
            self.http_fail(ticks, &msg);
            return;
        }
        if self.tls.is_established() && !self.tls_request_sent {
            let profile = self.tls.profile();
            let summary = match self.tls.verified_chain() {
                Some(chain) if !chain.anchor_cn.is_empty() => {
                    format!("{} · {}", profile, chain.anchor_cn)
                }
                _ => profile.to_string(),
            };
            let request = self.http_request_bytes();
            if let Err(err) = self.tls.queue_application(request.as_bytes()) {
                self.http_fail(ticks, &err);
                return;
            }
            if !self.send_tls_outgoing(dev) {
                self.http_fail(ticks, "Impossible d’envoyer la requête HTTPS");
                return;
            }
            self.http.tls_summary = Some(summary.clone());
            self.tls_request_sent = true;
            self.http.state = HttpState::Receiving;
            self.http.last_activity_tick = ticks;
            self.push_log(false, format!("TLS : poignée de main réussie ({})", summary));
        }
        let plaintext = self.tls.take_plaintext();
        if !plaintext.is_empty() {
            self.http_on_data(&plaintext, ticks);
        }
        if self.tls.is_closed() && self.http.state == HttpState::Receiving {
            self.http_finish(ticks, false);
        }
    }

    fn http_on_data(&mut self, data: &[u8], ticks: u64) {
        if self.http.state != HttpState::Receiving {
            return;
        }
        self.http.last_activity_tick = ticks;
        if self.http.raw.len() < MAX_BODY_BYTES + 16384 {
            let room = MAX_BODY_BYTES + 16384 - self.http.raw.len();
            let take = data.len().min(room);
            self.http.raw.extend_from_slice(&data[..take]);
            if take < data.len() {
                self.http.truncated_body = true;
            }
        } else {
            self.http.truncated_body = true;
        }
        self.process_http_buffer(ticks);
        if self.http.state == HttpState::Receiving && self.http.truncated_body {
            let live = self.http.content_length.is_none_or(|cl| self.http.raw.len() >= cl);
            if live {
                self.http_finish(ticks, true);
            }
        }
    }

    fn process_http_buffer(&mut self, ticks: u64) {
        if self.http.headers_done {
            self.check_http_complete(ticks);
            return;
        }
        let Some((head_len, body_start)) = find_header_end(&self.http.raw) else {
            if self.http.raw.len() > 16384 {
                self.http_fail(ticks, "Réponse HTTP invalide");
            }
            return;
        };
        let Some(head) = parse_response_head(&self.http.raw[..head_len]) else {
            self.http_fail(ticks, "Réponse HTTP illisible");
            return;
        };
        self.http.status_code = Some(head.status);
        self.http.content_type = head.content_type.clone();
        self.http.content_length = head.content_length;
        self.http.chunked = head.chunked;

        if matches!(head.status, 301 | 302 | 303 | 307 | 308) && head.location.is_some() {
            if self.http.redirects >= MAX_REDIRECT_COUNT {
                self.http_fail(ticks, "Trop de redirections");
                return;
            }
            let location = head.location.as_deref().unwrap_or("");
            let base = ParsedUrl {
                host: self.http.host.clone(),
                port: self.http.port,
                path: self.http.path.clone(),
                tls: self.http.tls,
                ipv4: None,
            };
            let new_url = match resolve_location(&base, location) {
                Ok(u) => u,
                Err(msg) => {
                    self.http_fail(ticks, &msg);
                    return;
                }
            };
            match parse_url(&new_url) {
                Ok(parsed) => {
                    self.http.redirects = self.http.redirects.saturating_add(1);
                    let redirects = self.http.redirects;
                    let old_url = self.http.url.clone();
                    self.http.reset_transfer();
                    // Use a fresh ephemeral port for the redirected request: the
                    // server may still hold the previous connection on the old
                    // 4-tuple (for example on a same-host redirect).
                    self.http.generation = self.http.generation.wrapping_add(1);
                    self.http.redirects = redirects;
                    self.http.url = parsed.full_url();
                    self.http.host = parsed.host.clone();
                    self.http.port = parsed.port;
                    self.http.path = parsed.path.clone();
                    self.http.tls = parsed.tls;
                    self.http.resolved_ip = parsed.ipv4;
                    self.http.state = if parsed.ipv4.is_some() {
                        HttpState::Connecting
                    } else {
                        HttpState::Resolving
                    };
                    self.http.started_tick = ticks;
                    self.http.last_activity_tick = ticks;
                    self.tcp.active = false;
                    self.tls = TlsClient::new();
                    self.tls_request_sent = false;
                    if self.dns_owner == DnsOwner::Http {
                        self.dns_active = false;
                        self.dns_packet_sent = false;
                        self.dns_answer = None;
                    }
                    self.push_log(false, format!("Redirection {} → {}", old_url, self.http.url));
                }
                Err(err) => self.http_fail(ticks, err.message()),
            }
            return;
        }

        let body = self.http.raw[body_start..].to_vec();
        self.http.raw = body;
        self.http.headers_done = true;
        self.check_http_complete(ticks);
    }

    fn check_http_complete(&mut self, ticks: u64) {
        if self.http.state != HttpState::Receiving {
            return;
        }
        if let Some(cl) = self.http.content_length {
            if self.http.raw.len() >= cl {
                if self.http.raw.len() > cl {
                    self.http.raw.truncate(cl);
                }
                self.http_finish(ticks, self.http.truncated_body);
                self.finish_tcp_after_response(ticks);
                return;
            }
        }
        if self.http.raw.len() >= MAX_BODY_BYTES {
            self.http.raw.truncate(MAX_BODY_BYTES);
            self.http.truncated_body = true;
            self.http_finish(ticks, true);
            self.finish_tcp_after_response(ticks);
        }
    }

    fn finish_tcp_after_response(&mut self, ticks: u64) {
        // The response is complete; politely close the connection if it is
        // still open.
        let _ = ticks;
    }

    fn http_finish(&mut self, ticks: u64, truncated: bool) {
        if self.http.state == HttpState::Done || self.http.state == HttpState::Failed {
            return;
        }
        if self.saved_http.is_some() {
            // Image asset transfer: decode/cache and restore the page session.
            self.http.state = HttpState::Done;
            self.http.last_activity_tick = ticks;
            self.finish_asset_transfer(ticks, truncated);
            return;
        }
        let mut body = if self.http.chunked {
            http::decode_chunked(&self.http.raw).unwrap_or_else(|| self.http.raw.clone())
        } else {
            self.http.raw.clone()
        };
        let mut trunc = truncated || self.http.truncated_body;
        if let Some(cl) = self.http.content_length {
            if body.len() > cl {
                body.truncate(cl);
            }
        }
        if body.len() > MAX_BODY_BYTES {
            body.truncate(MAX_BODY_BYTES);
            trunc = true;
        }
        let page = parse_page(&body, &self.http.content_type, trunc);
        let bytes = body.len();
        let title = page.title.clone();
        self.http.received = bytes;
        self.http.page = Some(page);
        self.http.truncated_body = trunc;
        self.http.state = HttpState::Done;
        self.http.last_activity_tick = ticks;
        // Queue `<img src>` assets discovered on the new HTML page. They start
        // on the next poll, once the UI has seen the page in `Done` state.
        let html = self.http.page.as_ref().and_then(|p| p.html.clone());
        match html {
            Some(html) => self.assets.plan_page(&html, &self.http.url),
            None => self.assets.abort(),
        }
        let scheme = if self.http.tls { "HTTPS" } else { "HTTP" };
        self.push_log(
            false,
            format!(
                "{} {} : {} octets{} — {}",
                scheme,
                self.http.status_code.unwrap_or(0),
                bytes,
                if trunc { " (tronqué)" } else { "" },
                if title.is_empty() { self.http.host.as_str() } else { title.as_str() }
            ),
        );
    }

    fn http_fail(&mut self, ticks: u64, msg: &str) {
        if self.http.state == HttpState::Failed || self.http.state == HttpState::Done {
            return;
        }
        self.http.state = HttpState::Failed;
        self.http.error = Some(msg.to_string());
        self.http.last_activity_tick = ticks;
        self.tcp.active = false;
        self.tcp.state = TcpState::Closed;
        if self.dns_owner == DnsOwner::Http {
            self.dns_active = false;
            self.dns_packet_sent = false;
            self.dns_answer = None;
        }
        if self.saved_http.is_some() {
            // Image asset failure: log it and restore the parked page session.
            let key = self
                .assets
                .in_flight
                .clone()
                .unwrap_or_else(|| self.http.url.clone());
            self.finish_asset_failure(&key, msg);
            return;
        }
        let scheme = if self.http.tls { "HTTPS" } else { "HTTP" };
        self.push_log(true, format!("{} erreur : {}", scheme, msg));
    }
}

// -------------------------------------------------------------------------
// Low-level helpers
// -------------------------------------------------------------------------

fn be16(data: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([data[off], data[off + 1]])
}

fn be32(data: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn checksum_sum(mut sum: u32, data: &[u8]) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for c in &mut chunks {
        sum += u16::from_be_bytes([c[0], c[1]]) as u32;
    }
    if let Some(&b) = chunks.remainder().first() {
        sum += (b as u32) << 8;
    }
    sum
}

fn fold_checksum(mut sum: u32) -> u16 {
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Standard Internet checksum (RFC 1071).
pub fn checksum(data: &[u8]) -> u16 {
    fold_checksum(checksum_sum(0, data))
}

fn l4_checksum(src: Ipv4Addr, dst: Ipv4Addr, proto: u8, segment: &[u8]) -> u16 {
    let mut sum = 0u32;
    sum = checksum_sum(sum, &src.0);
    sum = checksum_sum(sum, &dst.0);
    sum += proto as u32;
    sum += segment.len() as u32;
    sum = checksum_sum(sum, segment);
    fold_checksum(sum)
}

fn skip_dns_name(msg: &[u8], mut pos: usize) -> Option<usize> {
    loop {
        let len = *msg.get(pos)?;
        if len == 0 {
            return Some(pos + 1);
        }
        if len & 0xc0 == 0xc0 {
            return Some(pos + 2);
        }
        if len & 0xc0 != 0 {
            return None;
        }
        pos += 1 + len as usize;
        if pos > msg.len() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internet_checksum_known_values() {
        // IPv4 header from RFC 1071 example.
        let hdr = [
            0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x40, 0x00, 0x40, 0x11, 0x00, 0x00, 0xc0, 0xa8,
            0x00, 0x01, 0xc0, 0xa8, 0x00, 0xc7,
        ];
        assert_eq!(checksum(&hdr), 0xb861);
        assert_eq!(checksum(&[0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7]), 0x220d);
    }

    #[test]
    fn ipv4_and_mac_formatting() {
        let mut b = TextBuf::<20>::new();
        assert_eq!(Ipv4Addr::new(192, 168, 1, 20).format(&mut b), "192.168.1.20");
        let mut m = TextBuf::<24>::new();
        assert_eq!(format_mac(MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]), &mut m), "52:54:00:12:34:56");
    }

    #[test]
    fn dns_name_skipping_handles_compression() {
        // "example" + compression pointer to offset 12
        let msg = [3, b'w', b'w', b'w', 0xc0, 0x0c, 0];
        assert_eq!(skip_dns_name(&msg, 0), Some(6));
    }

    #[test]
    fn tcp_checksum_is_deterministic() {
        let seg = [0x30, 0x39, 0x00, 0x50, 0, 0, 0, 1, 0, 0, 0, 0, 0x50, 0x02, 0x20, 0x00, 0, 0, 0, 0];
        let a = l4_checksum(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(10, 0, 2, 2), IP_PROTO_TCP, &seg);
        let b = l4_checksum(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(10, 0, 2, 2), IP_PROTO_TCP, &seg);
        assert_eq!(a, b);
        assert_ne!(a, 0);
    }

    struct MockDev {
        rx: Vec<Vec<u8>>,
        rx_pos: usize,
        tx: Vec<Vec<u8>>,
    }

    impl MockDev {
        fn new() -> Self {
            Self { rx: Vec::new(), rx_pos: 0, tx: Vec::new() }
        }
        fn push_rx(&mut self, frame: Vec<u8>) {
            self.rx.push(frame);
        }
    }

    impl NetDevice for MockDev {
        fn receive(&mut self, buf: &mut [u8]) -> Option<usize> {
            if self.rx_pos >= self.rx.len() {
                return None;
            }
            let frame = &self.rx[self.rx_pos];
            self.rx_pos += 1;
            let n = frame.len().min(buf.len());
            buf[..n].copy_from_slice(&frame[..n]);
            Some(n)
        }
        fn transmit(&mut self, frame: &[u8]) -> bool {
            self.tx.push(frame.to_vec());
            true
        }
    }

    fn ipv4_frame(src_mac: MacAddr, dst_mac: MacAddr, src_ip: Ipv4Addr, dst_ip: Ipv4Addr, proto: u8, payload: &[u8]) -> Vec<u8> {
        let total = 20 + payload.len();
        let mut ip = vec![0u8; total];
        ip[0] = 0x45;
        ip[2..4].copy_from_slice(&(total as u16).to_be_bytes());
        ip[6..8].copy_from_slice(&0x4000u16.to_be_bytes());
        ip[8] = 64;
        ip[9] = proto;
        ip[12..16].copy_from_slice(&src_ip.0);
        ip[16..20].copy_from_slice(&dst_ip.0);
        let csum = checksum(&ip[..20]);
        ip[10..12].copy_from_slice(&csum.to_be_bytes());
        ip[20..].copy_from_slice(payload);
        let mut frame = vec![0u8; 14 + total];
        frame[0..6].copy_from_slice(&dst_mac.0);
        frame[6..12].copy_from_slice(&src_mac.0);
        frame[12..14].copy_from_slice(&0x0800u16.to_be_bytes());
        frame[14..].copy_from_slice(&ip);
        frame
    }

    fn udp_datagram(src_port: u16, dst_port: u16, payload: &[u8]) -> Vec<u8> {
        let mut udp = vec![0u8; 8 + payload.len()];
        udp[0..2].copy_from_slice(&src_port.to_be_bytes());
        udp[2..4].copy_from_slice(&dst_port.to_be_bytes());
        udp[4..6].copy_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
        udp[8..].copy_from_slice(payload);
        udp
    }

    fn dhcp_reply(client_mac: [u8; 6], xid: [u8; 4], msg_type: u8) -> Vec<u8> {
        let mut pkt = vec![0u8; 300];
        pkt[0] = 2; // BOOTREPLY
        pkt[1] = 1;
        pkt[2] = 6;
        pkt[4..8].copy_from_slice(&xid);
        pkt[10..12].copy_from_slice(&0x8000u16.to_be_bytes());
        pkt[16..20].copy_from_slice(&[10, 0, 2, 15]); // yiaddr
        pkt[20..24].copy_from_slice(&[10, 0, 2, 2]); // siaddr
        pkt[28..34].copy_from_slice(&client_mac);
        pkt[236..240].copy_from_slice(&[99, 130, 83, 99]);
        let mut pos = 240usize;
        for (code, val) in [
            (53u8, vec![msg_type]),
            (54, vec![10, 0, 2, 2]),
            (1, vec![255, 255, 255, 0]),
            (3, vec![10, 0, 2, 2]),
            (6, vec![10, 0, 2, 3]),
            (51, vec![0, 0, 0x10, 0]),
        ] {
            pkt[pos] = code;
            pkt[pos + 1] = val.len() as u8;
            pkt[pos + 2..pos + 2 + val.len()].copy_from_slice(&val);
            pos += 2 + val.len();
        }
        pkt[pos] = 255;
        pkt
    }

    #[test]
    fn dhcp_and_arp_icmp_with_mock_device() {
        let client = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let server = MacAddr([0x52, 0x54, 0x00, 0x12, 0x35, 0x56]);
        let mut stack = NetStack::new();
        let mut dev = MockDev::new();
        stack.attach(client, 0);
        stack.disable_auto_ntp();
        assert!(stack.is_present());
        stack.poll(0, &mut dev);
        assert_eq!(dev.tx.len(), 1, "discover frame");
        let disc = &dev.tx[0];
        assert_eq!(&disc[0..6], &[0xff; 6]);
        assert_eq!(&disc[12..14], &0x0800u16.to_be_bytes());
        assert_eq!(disc[14 + 9], 17); // UDP
        let udp_off = 14 + 20;
        assert_eq!(be16(disc, udp_off + 2), 67); // destination port
        let bootp = udp_off + 8;
        assert_eq!(disc[bootp], 1); // BOOTREQUEST
        let xid: [u8; 4] = [disc[bootp + 4], disc[bootp + 5], disc[bootp + 6], disc[bootp + 7]];
        // Option 61 client identifier: code, len=7, type=1, MAC.
        let opts = &disc[bootp + 240..];
        let mut found_id = false;
        let mut i = 0;
        while i + 1 < opts.len() && opts[i] != 255 {
            if opts[i] == 0 { i += 1; continue; }
            let len = opts[i + 1] as usize;
            if opts[i] == 61 {
                assert_eq!(len, 7);
                assert_eq!(&opts[i + 2..i + 9], &[1, 0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
                found_id = true;
            }
            i += 2 + len;
        }
        assert!(found_id, "DHCP client identifier option missing");

        // Offer -> request.
        dev.push_rx(ipv4_frame(server, MacAddr::BROADCAST, Ipv4Addr::new(10, 0, 2, 2), Ipv4Addr::BROADCAST, IP_PROTO_UDP, &udp_datagram(67, 68, &dhcp_reply(client.0, xid, 2))));
        stack.poll(1, &mut dev);
        assert_eq!(stack.phase, NetPhase::Dhcp);
        assert_eq!(dev.tx.len(), 2, "request frame");
        let req = &dev.tx[1];
        let req_udp = 14 + 20;
        assert_eq!(be16(req, req_udp + 2), 67);
        let req_bootp = req_udp + 8;
        assert_eq!(req[req_bootp + 240 + 2], 3, "DHCPREQUEST option 53");

        // Ack -> bound.
        dev.push_rx(ipv4_frame(server, MacAddr::BROADCAST, Ipv4Addr::new(10, 0, 2, 2), Ipv4Addr::BROADCAST, IP_PROTO_UDP, &udp_datagram(67, 68, &dhcp_reply(client.0, xid, 5))));
        stack.poll(2, &mut dev);
        assert_eq!(stack.phase, NetPhase::Online);
        let status = stack.status();
        assert_eq!(status.ip, Ipv4Addr::new(10, 0, 2, 15));
        assert_eq!(status.gateway, Ipv4Addr::new(10, 0, 2, 2));
        assert_eq!(status.dns, Ipv4Addr::new(10, 0, 2, 3));
        assert!(stack.drain_logs().iter().any(|l| l.text.contains("bail obtenu")));

        // ICMP echo request from the gateway; the stack must learn its MAC
        // from the IPv4 frame, answer via ARP table, and echo the payload.
        let mut icmp = vec![8, 0, 0, 0, 0x12, 0x34, 0x00, 0x01];
        icmp.extend_from_slice(b"ping");
        let cs = checksum(&icmp);
        icmp[2..4].copy_from_slice(&cs.to_be_bytes());
        let tx_before = dev.tx.len();
        dev.push_rx(ipv4_frame(server, client, Ipv4Addr::new(10, 0, 2, 2), Ipv4Addr::new(10, 0, 2, 15), IP_PROTO_ICMP, &icmp));
        stack.poll(3, &mut dev);
        assert_eq!(dev.tx.len(), tx_before + 1, "ICMP echo reply");
        let reply = dev.tx.last().unwrap();
        assert_eq!(&reply[0..6], &server.0);
        let ip_off = 14;
        assert_eq!(reply[ip_off + 9], IP_PROTO_ICMP);
        let icmp_off = ip_off + 20;
        assert_eq!(reply[icmp_off], 0); // echo reply
        assert_eq!(&reply[icmp_off + 8..icmp_off + 12], b"ping");
    }

    fn arp_reply_frame(src_mac: MacAddr, src_ip: Ipv4Addr, dst_mac: MacAddr, dst_ip: Ipv4Addr) -> Vec<u8> {
        let mut f = vec![0u8; 14 + 28];
        f[0..6].copy_from_slice(&dst_mac.0);
        f[6..12].copy_from_slice(&src_mac.0);
        f[12..14].copy_from_slice(&ETHERTYPE_ARP.to_be_bytes());
        let p = &mut f[14..];
        p[0..2].copy_from_slice(&1u16.to_be_bytes());
        p[2..4].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
        p[4] = 6;
        p[5] = 4;
        p[6..8].copy_from_slice(&2u16.to_be_bytes()); // reply
        p[8..14].copy_from_slice(&src_mac.0);
        p[14..18].copy_from_slice(&src_ip.0);
        p[18..24].copy_from_slice(&dst_mac.0);
        p[24..28].copy_from_slice(&dst_ip.0);
        f
    }

    #[allow(clippy::too_many_arguments)]
    fn tcp_frame(
        src_mac: MacAddr,
        dst_mac: MacAddr,
        src_ip: Ipv4Addr,
        dst_ip: Ipv4Addr,
        src_port: u16,
        dst_port: u16,
        seq: u32,
        ack: u32,
        flags: u8,
        payload: &[u8],
    ) -> Vec<u8> {
        let mut seg = vec![0u8; 20 + payload.len()];
        seg[0..2].copy_from_slice(&src_port.to_be_bytes());
        seg[2..4].copy_from_slice(&dst_port.to_be_bytes());
        seg[4..8].copy_from_slice(&seq.to_be_bytes());
        seg[8..12].copy_from_slice(&ack.to_be_bytes());
        seg[12] = 0x50;
        seg[13] = flags;
        seg[14..16].copy_from_slice(&64240u16.to_be_bytes());
        seg[20..].copy_from_slice(payload);
        let csum = l4_checksum(src_ip, dst_ip, IP_PROTO_TCP, &seg);
        seg[16..18].copy_from_slice(&csum.to_be_bytes());
        ipv4_frame(src_mac, dst_mac, src_ip, dst_ip, IP_PROTO_TCP, &seg)
    }

    fn tcp_payload(frame: &[u8]) -> Vec<u8> {
        let ip_total = be16(frame, 16) as usize;
        frame[14 + 40..14 + ip_total].to_vec()
    }

    #[test]
    fn https_requires_clock_starts_tls_and_redirect_uses_new_port() {
        let client = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let server = MacAddr([0x52, 0x54, 0x00, 0x12, 0x35, 0x56]);
        let client_ip = Ipv4Addr::new(10, 0, 2, 15);
        let server_ip = Ipv4Addr::new(10, 0, 2, 2);
        let mut stack = NetStack::new();
        let mut dev = MockDev::new();
        stack.attach(client, 0);
        stack.disable_auto_ntp();
        stack.phase = NetPhase::Online;
        stack.ip = client_ip;
        stack.netmask = Ipv4Addr::new(255, 255, 255, 0);
        stack.gateway = server_ip;
        stack.dns = Ipv4Addr::new(10, 0, 2, 3);
        dev.push_rx(arp_reply_frame(server, server_ip, client, client_ip));

        // 1. Without a wall clock, HTTPS must fail once TCP is established.
        stack.request("https://10.0.2.2/", 1);
        stack.poll(1, &mut dev); // ARP reply is consumed, then SYN is sent
        let syn = dev.tx.last().unwrap().clone();
        let port = be16(&syn, 34);
        let seq = be32(&syn, 38);
        dev.push_rx(tcp_frame(server, client, server_ip, client_ip, 443, port, 5000, seq.wrapping_add(1), 0x12, &[]));
        stack.poll(2, &mut dev);
        assert_eq!(stack.http.state, HttpState::Failed);
        assert!(stack.http.error.as_deref().unwrap().contains("Horloge"));

        // 2. With a wall clock, the connection enters the TLS phase and sends
        // a TLS 1.2 ClientHello record.
        stack.set_wall_clock(1_800_000_000);
        stack.request("https://10.0.2.2/", 10);
        stack.poll(10, &mut dev);
        let syn = dev.tx.last().unwrap().clone();
        let port = be16(&syn, 34);
        let seq = be32(&syn, 38);
        dev.push_rx(tcp_frame(server, client, server_ip, client_ip, 443, port, 6000, seq.wrapping_add(1), 0x12, &[]));
        stack.poll(11, &mut dev);
        assert_eq!(stack.http.state, HttpState::Securing);
        assert!(stack.tls.is_active());
        let payload = tcp_payload(dev.tx.last().unwrap());
        assert_eq!(&payload[..3], &[22, 0x03, 0x01], "TLS handshake record header");
        assert_eq!(payload[5], 1, "ClientHello");

        // 3. A plain HTTP same-host redirect must use a fresh TCP port so the
        // server does not confuse it with the previous connection.
        stack.request("http://10.0.2.2/", 20);
        stack.poll(20, &mut dev);
        let syn1 = dev.tx.last().expect("SYN frame").clone();
        assert_eq!(syn1[14 + 20 + 13] & 0x02, 0x02, "SYN flag");
        let port1 = be16(&syn1, 34);
        let seq1 = be32(&syn1, 38);
        dev.push_rx(tcp_frame(server, client, server_ip, client_ip, 80, port1, 7000, seq1.wrapping_add(1), 0x12, &[]));
        stack.poll(21, &mut dev);
        assert_eq!(stack.http.state, HttpState::Receiving);
        let get = tcp_payload(dev.tx.last().unwrap());
        let get_len = get.len();
        let rcv_nxt = seq1.wrapping_add(1 + get_len as u32);
        let resp = b"HTTP/1.0 302 Found\r\nLocation: /next\r\n\r\n";
        dev.push_rx(tcp_frame(server, client, server_ip, client_ip, 80, port1, 7001, rcv_nxt, 0x18, resp));
        stack.poll(22, &mut dev);
        assert_eq!(stack.http.state, HttpState::Connecting);
        assert_eq!(stack.http.url, "http://10.0.2.2/next");
        stack.poll(23, &mut dev);
        let syn2 = dev.tx.last().unwrap();
        let port2 = be16(syn2, 34);
        assert_ne!(port1, port2, "redirect must use a new ephemeral port");
    }

    fn udp_payload(frame: &[u8]) -> (u16, u16, Vec<u8>) {
        let ihl = ((frame[14] & 0x0f) as usize) * 4;
        let udp = 14 + ihl;
        let src = be16(frame, udp);
        let dst = be16(frame, udp + 2);
        let len = be16(frame, udp + 4) as usize;
        (src, dst, frame[udp + 8..udp + len].to_vec())
    }

    fn dns_query_name(query: &[u8]) -> String {
        let mut name = String::new();
        let mut pos = 12usize;
        loop {
            let len = query[pos] as usize;
            pos += 1;
            if len == 0 {
                break;
            }
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(core::str::from_utf8(&query[pos..pos + len]).unwrap());
            pos += len;
        }
        name
    }

    fn dns_response(query: &[u8], ip: [u8; 4]) -> Vec<u8> {
        let mut r = Vec::new();
        r.extend_from_slice(&query[0..2]); // transaction id
        r.extend_from_slice(&0x8180u16.to_be_bytes());
        r.extend_from_slice(&1u16.to_be_bytes());
        r.extend_from_slice(&1u16.to_be_bytes());
        r.extend_from_slice(&0u16.to_be_bytes());
        r.extend_from_slice(&0u16.to_be_bytes());
        let mut pos = 12usize;
        loop {
            let len = query[pos] as usize;
            pos += 1;
            if len == 0 {
                break;
            }
            pos += len;
        }
        pos += 4; // qtype + qclass
        r.extend_from_slice(&query[12..pos]);
        r.extend_from_slice(&[0xc0, 0x0c]); // pointer to question name
        r.extend_from_slice(&1u16.to_be_bytes()); // A
        r.extend_from_slice(&1u16.to_be_bytes()); // IN
        r.extend_from_slice(&60u32.to_be_bytes());
        r.extend_from_slice(&4u16.to_be_bytes());
        r.extend_from_slice(&ip);
        r
    }

    fn ntp_reply_frame(
        src_mac: MacAddr,
        dst_mac: MacAddr,
        src_ip: Ipv4Addr,
        dst_ip: Ipv4Addr,
        stratum: u8,
        originate: u64,
        receive: u64,
        transmit: u64,
    ) -> Vec<u8> {
        let mut p = [0u8; 48];
        p[0] = 0x24; // LI 0, VN 4, mode 4 (server)
        p[1] = stratum;
        p[24..32].copy_from_slice(&originate.to_be_bytes());
        p[32..40].copy_from_slice(&receive.to_be_bytes());
        p[40..48].copy_from_slice(&transmit.to_be_bytes());
        ipv4_frame(
            src_mac,
            dst_mac,
            src_ip,
            dst_ip,
            IP_PROTO_UDP,
            &udp_datagram(123, LOCAL_NTP_PORT, &p),
        )
    }

    #[test]
    fn ntp_syncs_clock_through_dns_and_udp() {
        let client = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let gw_mac = MacAddr([0x52, 0x54, 0x00, 0x12, 0x35, 0x56]);
        let dns_mac = MacAddr([0x52, 0x54, 0x00, 0x12, 0x36, 0x56]);
        let client_ip = Ipv4Addr::new(10, 0, 2, 15);
        let gw_ip = Ipv4Addr::new(10, 0, 2, 2);
        let dns_ip = Ipv4Addr::new(10, 0, 2, 3);
        let ntp_ip = Ipv4Addr::new(203, 0, 113, 5);
        const T0: u64 = 1_798_545_600; // 2026-12-29 12:00:00 UTC

        let mut stack = NetStack::new();
        let mut dev = MockDev::new();
        stack.attach(client, 0);
        stack.phase = NetPhase::Online;
        stack.ip = client_ip;
        stack.netmask = Ipv4Addr::new(255, 255, 255, 0);
        stack.gateway = gw_ip;
        stack.dns = dns_ip;
        // Local CMOS clock is far behind (2023) so the sync jump is visible.
        stack.set_wall_clock_at(1_700_000_000, 0, ClockSource::Cmos);
        dev.push_rx(arp_reply_frame(gw_mac, gw_ip, client, client_ip));
        dev.push_rx(arp_reply_frame(dns_mac, dns_ip, client, client_ip));

        // Tick 1: auto-start marks the NTP client as resolving its server.
        stack.poll(1, &mut dev);
        assert_eq!(stack.ntp_status().state, NtpState::Resolving);
        // Tick 2: DNS query for pool.ntp.org is sent.
        stack.poll(2, &mut dev);
        let (src_port, dst_port, query) = udp_payload(dev.tx.last().unwrap());
        assert_eq!(src_port, LOCAL_DNS_PORT);
        assert_eq!(dst_port, 53);
        assert_eq!(dns_query_name(&query), "pool.ntp.org");
        let dns_reply = dns_response(&query, ntp_ip.0);
        dev.push_rx(ipv4_frame(
            dns_mac,
            client,
            dns_ip,
            client_ip,
            IP_PROTO_UDP,
            &udp_datagram(53, LOCAL_DNS_PORT, &dns_reply),
        ));

        // Tick 3: answer consumed, client moves to the UDP request phase.
        stack.poll(3, &mut dev);
        assert_eq!(stack.ntp_status().state, NtpState::Requesting);
        // Tick 4: SNTP request sent to port 123 from the local NTP port.
        stack.poll(4, &mut dev);
        let tx = dev.tx.last().unwrap().clone();
        let (src_port, dst_port, req) = udp_payload(&tx);
        assert_eq!(src_port, LOCAL_NTP_PORT);
        assert_eq!(dst_port, 123);
        assert_eq!(req.len(), 48);
        assert_eq!(req[0], 0x23);
        let originate = u64::from_be_bytes(req[40..48].try_into().unwrap());

        let rx_ts = ntp::unix_to_ntp(T0, 0x4000_0000);
        dev.push_rx(ntp_reply_frame(
            gw_mac, client, ntp_ip, client_ip, 2, originate, rx_ts, rx_ts,
        ));
        stack.poll(5, &mut dev);
        let status = stack.ntp_status();
        assert_eq!(status.state, NtpState::Synced, "err={:?}", stack.ntp_error());
        assert_eq!(status.stratum, 2);
        assert_eq!(status.server_ip, Some(ntp_ip));
        assert_eq!(status.last_sync_tick, Some(5));
        assert!(
            (98_545_600_200..=98_545_600_210).contains(&status.offset_ms),
            "offset_ms={}",
            status.offset_ms
        );
        assert_eq!(status.delay_ms, 10);
        assert_eq!(stack.clock_source(), ClockSource::Ntp);
        assert_eq!(stack.current_unix(5), Some(T0));
        assert_eq!(stack.current_unix(105), Some(T0 + 1));
        let logs = stack.drain_logs();
        assert!(
            logs.iter().any(|l| !l.error && l.text.contains("NTP : heure synchronisée")),
            "logs={:?}",
            logs.iter().map(|l| l.text.clone()).collect::<Vec<_>>()
        );
        assert_eq!(stack.time_status(5).source, ClockSource::Ntp);
    }

    #[test]
    fn ntp_literal_server_retries_then_fails() {
        let client = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let gw_mac = MacAddr([0x52, 0x54, 0x00, 0x12, 0x35, 0x56]);
        let client_ip = Ipv4Addr::new(10, 0, 2, 15);
        let gw_ip = Ipv4Addr::new(10, 0, 2, 2);
        let mut stack = NetStack::new();
        let mut dev = MockDev::new();
        stack.attach(client, 0);
        assert!(!stack.request_time_sync(0), "offline sync must fail");
        stack.phase = NetPhase::Online;
        stack.ip = client_ip;
        stack.netmask = Ipv4Addr::new(255, 255, 255, 0);
        stack.gateway = gw_ip;
        stack.dns = Ipv4Addr::new(10, 0, 2, 3);
        stack.set_ntp_server("10.0.2.2");
        dev.push_rx(arp_reply_frame(gw_mac, gw_ip, client, client_ip));

        // Auto-start resolves a literal IPv4 server without DNS.
        stack.poll(0, &mut dev);
        assert_eq!(stack.ntp_status().state, NtpState::Requesting);
        let mut sends = 0;
        for t in [1u64, 301, 601] {
            stack.poll(t, &mut dev);
            let tx = dev.tx.last().unwrap().clone();
            let (src, dst, req) = udp_payload(&tx);
            if src == LOCAL_NTP_PORT && dst == 123 {
                assert_eq!(req[0], 0x23);
                sends += 1;
            }
        }
        assert_eq!(sends, 3, "three NTP attempts");
        // After the third attempt expires the client reports a failure.
        stack.poll(901, &mut dev);
        let status = stack.ntp_status();
        assert_eq!(status.state, NtpState::Failed);
        assert_eq!(stack.ntp_error(), Some("le serveur ne répond pas"));
        let logs = stack.drain_logs();
        assert!(
            logs.iter().any(|l| l.error && l.text.contains("NTP erreur : le serveur ne répond pas")),
            "logs={:?}",
            logs.iter().map(|l| l.text.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn ntp_dns_retries_then_fails() {
        let client = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let dns_mac = MacAddr([0x52, 0x54, 0x00, 0x12, 0x36, 0x56]);
        let client_ip = Ipv4Addr::new(10, 0, 2, 15);
        let dns_ip = Ipv4Addr::new(10, 0, 2, 3);
        let mut stack = NetStack::new();
        let mut dev = MockDev::new();
        stack.attach(client, 0);
        stack.phase = NetPhase::Online;
        stack.ip = client_ip;
        stack.netmask = Ipv4Addr::new(255, 255, 255, 0);
        stack.gateway = Ipv4Addr::new(10, 0, 2, 2);
        stack.dns = dns_ip;
        dev.push_rx(arp_reply_frame(dns_mac, dns_ip, client, client_ip));

        // Tick 1 auto-starts NTP; tick 2 sends the first DNS query.
        stack.poll(1, &mut dev);
        assert_eq!(stack.ntp_status().state, NtpState::Resolving);
        let mut queries = 0;
        for t in [2u64, 153, 304, 455] {
            stack.poll(t, &mut dev);
            let (src, dst, query) = udp_payload(dev.tx.last().unwrap());
            assert_eq!((src, dst), (LOCAL_DNS_PORT, 53));
            assert_eq!(dns_query_name(&query), "pool.ntp.org");
            queries += 1;
            if t != 455 {
                stack.poll(t + 150, &mut dev); // retry timer expires
            }
        }
        assert_eq!(queries, 4, "four DNS attempts");
        stack.poll(605, &mut dev);
        assert_eq!(stack.ntp_status().state, NtpState::Failed);
        assert_eq!(stack.ntp_error(), Some("résolution DNS impossible"));
    }

    #[test]
    fn http_dns_takes_priority_over_ntp_dns() {
        let client = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let gw_mac = MacAddr([0x52, 0x54, 0x00, 0x12, 0x35, 0x56]);
        let dns_mac = MacAddr([0x52, 0x54, 0x00, 0x12, 0x36, 0x56]);
        let client_ip = Ipv4Addr::new(10, 0, 2, 15);
        let gw_ip = Ipv4Addr::new(10, 0, 2, 2);
        let dns_ip = Ipv4Addr::new(10, 0, 2, 3);
        let mut stack = NetStack::new();
        let mut dev = MockDev::new();
        stack.attach(client, 0);
        stack.phase = NetPhase::Online;
        stack.ip = client_ip;
        stack.netmask = Ipv4Addr::new(255, 255, 255, 0);
        stack.gateway = gw_ip;
        stack.dns = dns_ip;
        dev.push_rx(arp_reply_frame(gw_mac, gw_ip, client, client_ip));
        dev.push_rx(arp_reply_frame(dns_mac, dns_ip, client, client_ip));

        // NTP starts resolving pool.ntp.org.
        stack.poll(1, &mut dev);
        stack.poll(2, &mut dev);
        let (_, dst, query) = udp_payload(dev.tx.last().unwrap());
        assert_eq!(dst, 53);
        assert_eq!(dns_query_name(&query), "pool.ntp.org");

        // An HTTP request needing DNS cancels the NTP query and sends its own.
        stack.request("http://example.test/", 10);
        stack.poll(10, &mut dev);
        let (src, dst, query) = udp_payload(dev.tx.last().unwrap());
        assert_eq!((src, dst), (LOCAL_DNS_PORT, 53));
        assert_eq!(dns_query_name(&query), "example.test");
        assert_eq!(stack.ntp_status().state, NtpState::Resolving);
        let answer = dns_response(&query, [10, 0, 2, 2]);
        dev.push_rx(ipv4_frame(
            dns_mac,
            client,
            dns_ip,
            client_ip,
            IP_PROTO_UDP,
            &udp_datagram(53, LOCAL_DNS_PORT, &answer),
        ));
        let tx_before = dev.tx.len();
        stack.poll(11, &mut dev);
        // HTTP consumed the DNS answer; NTP must not have stolen it and only
        // starts its own query afterwards (sent on the next poll).
        assert_ne!(stack.http.state, HttpState::Resolving);
        assert_eq!(stack.http.error, None);
        assert_eq!(dev.tx.len(), tx_before, "no immediate NTP transmission");
        stack.poll(12, &mut dev);
        // The TCP ARP/SYN may precede the NTP DNS query on later polls; look
        // for the DNS query in the frames emitted at tick 12.
        let mut saw_ntp_query = false;
        for frame in &dev.tx[tx_before..] {
            if frame[14 + 9] == IP_PROTO_UDP {
                let (_, dst, query) = udp_payload(frame);
                if dst == 53 && dns_query_name(&query) == "pool.ntp.org" {
                    saw_ntp_query = true;
                }
            }
        }
        assert!(saw_ntp_query, "NTP restarts its DNS query");
    }

    fn online_stack_for_http() -> (NetStack, MockDev, MacAddr, MacAddr, Ipv4Addr, Ipv4Addr) {
        let client = MacAddr([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);
        let server = MacAddr([0x52, 0x54, 0x00, 0x12, 0x35, 0x56]);
        let client_ip = Ipv4Addr::new(10, 0, 2, 15);
        let server_ip = Ipv4Addr::new(10, 0, 2, 2);
        let mut stack = NetStack::new();
        let mut dev = MockDev::new();
        stack.attach(client, 0);
        stack.disable_auto_ntp();
        stack.phase = NetPhase::Online;
        stack.ip = client_ip;
        stack.netmask = Ipv4Addr::new(255, 255, 255, 0);
        stack.gateway = server_ip;
        stack.dns = Ipv4Addr::new(10, 0, 2, 3);
        dev.push_rx(arp_reply_frame(server, server_ip, client, client_ip));
        stack.poll(1, &mut dev);
        (stack, dev, client, server, client_ip, server_ip)
    }

    /// Answer the client's latest SYN, wait for its GET, deliver `response`,
    /// then poll once so the response is processed.
    #[allow(clippy::too_many_arguments)]
    fn serve_http_exchange(
        stack: &mut NetStack,
        dev: &mut MockDev,
        client: MacAddr,
        server: MacAddr,
        client_ip: Ipv4Addr,
        server_ip: Ipv4Addr,
        server_isn: u32,
        response: &[u8],
        tick: u64,
    ) {
        let syn = dev.tx.last().expect("SYN frame").clone();
        let client_port = be16(&syn, 34);
        let client_isn = be32(&syn, 38);
        dev.push_rx(tcp_frame(
            server,
            client,
            server_ip,
            client_ip,
            80,
            client_port,
            server_isn,
            client_isn.wrapping_add(1),
            0x12,
            &[],
        ));
        stack.poll(tick, dev);
        let get = tcp_payload(dev.tx.last().expect("GET frame"));
        let rcv_nxt = server_isn.wrapping_add(1).wrapping_add(get.len() as u32);
        dev.push_rx(tcp_frame(
            server,
            client,
            server_ip,
            client_ip,
            80,
            client_port,
            server_isn.wrapping_add(1),
            rcv_nxt,
            0x18,
            response,
        ));
        stack.poll(tick + 1, dev);
    }

    const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAATElEQVR4nO2SMQoAIAwDT+iQsU+yL/dr4iB01E4ODoFycBlCG9AdDUekxCkzXANESsA5M7wur9tSwbWcC6Ii74KoyovZH5E/oh74xAntbj1WLgoAwAAAAABJRU5ErkJggg==";

    #[test]
    fn page_assets_fetch_decode_and_fallback_through_mock_network() {
        let (mut stack, mut dev, client, server, client_ip, server_ip) = online_stack_for_http();
        let png = include_bytes!("../image/testdata/rgba.png");
        let data_uri = format!("data:image/png;base64,{}", TINY_PNG_B64);
        let html = format!(
            "<html><body><img src=\"a.png\"><img src=\"{}\"><img src=\"missing.png\"></body></html>",
            data_uri
        );
        let page_response = format!(
            "HTTP/1.0 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{}",
            html.len(),
            html
        );

        stack.request("http://10.0.2.2/index.html", 10);
        stack.poll(10, &mut dev);
        assert_eq!(stack.http.state, HttpState::Connecting);
        let page_port = be16(dev.tx.last().unwrap(), 34);
        serve_http_exchange(
            &mut stack,
            &mut dev,
            client,
            server,
            client_ip,
            server_ip,
            5000,
            page_response.as_bytes(),
            11,
        );
        // The page is finished and displayed before any asset starts.
        assert_eq!(stack.http.state, HttpState::Done);
        assert!(stack.saved_http.is_none());
        assert_eq!(stack.display_http().url, "http://10.0.2.2/index.html");
        assert_eq!(stack.images_pending(), 3);
        assert!(stack.images().is_empty());
        assert_eq!(stack.image_revision(), 0);

        // Next poll: start the first network image; the UI still sees the page.
        stack.poll(13, &mut dev);
        assert!(stack.saved_http.is_some());
        assert_eq!(stack.http.url, "http://10.0.2.2/a.png");
        assert_eq!(stack.http.state, HttpState::Connecting);
        assert_eq!(stack.display_http().url, "http://10.0.2.2/index.html");
        assert_eq!(stack.display_http().state, HttpState::Done);
        assert!(stack.display_http().page.is_some());
        assert_eq!(stack.images_pending(), 3);
        let asset_port = be16(dev.tx.last().unwrap(), 34);
        assert_ne!(page_port, asset_port, "asset uses a different ephemeral port");

        let png_response = {
            let mut r = Vec::new();
            r.extend_from_slice(
                format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\n\r\n",
                    png.len()
                )
                .as_bytes(),
            );
            r.extend_from_slice(png);
            r
        };
        serve_http_exchange(
            &mut stack,
            &mut dev,
            client,
            server,
            client_ip,
            server_ip,
            6000,
            &png_response,
            14,
        );
        // Decoded, cached under the canonical key and page session restored.
        assert!(stack.saved_http.is_none());
        assert_eq!(stack.http.url, "http://10.0.2.2/index.html");
        assert_eq!(stack.http.state, HttpState::Done);
        assert_eq!(stack.images().len(), 1);
        let img = stack.images().get("http://10.0.2.2/a.png").expect("a.png cached");
        assert_eq!((img.width, img.height), (16, 16));
        assert_eq!(stack.image_revision(), 1);
        assert_eq!(stack.images_pending(), 2);

        // Next poll: the data URI decodes locally, then the missing image starts.
        stack.poll(16, &mut dev);
        assert_eq!(stack.http.url, "http://10.0.2.2/missing.png");
        assert_eq!(stack.display_http().url, "http://10.0.2.2/index.html");
        assert_eq!(stack.display_http().state, HttpState::Done);
        assert_eq!(stack.images().len(), 2);
        assert!(stack.images().contains_key(&data_uri));
        assert_eq!(stack.image_revision(), 2);
        assert_eq!(stack.images_pending(), 1);

        let not_found = b"HTTP/1.0 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 4\r\n\r\nnope";
        serve_http_exchange(
            &mut stack,
            &mut dev,
            client,
            server,
            client_ip,
            server_ip,
            7000,
            not_found,
            17,
        );
        // A failed asset never replaces the page: the session is restored and
        // the placeholder remains for the layout engine.
        assert!(stack.saved_http.is_none());
        assert_eq!(stack.http.url, "http://10.0.2.2/index.html");
        assert_eq!(stack.http.state, HttpState::Done);
        assert_eq!(stack.display_http().url, "http://10.0.2.2/index.html");
        assert_eq!(stack.images().len(), 2);
        assert!(!stack.images().contains_key("http://10.0.2.2/missing.png"));
        assert_eq!(stack.image_revision(), 2);
        assert_eq!(stack.images_pending(), 0);
        let logs = stack.drain_logs();
        assert!(
            logs.iter().any(|l| l.error && l.text.contains("HTTP 404") && l.text.contains("missing.png")),
            "logs={:?}",
            logs.iter().map(|l| l.text.clone()).collect::<Vec<_>>()
        );
        assert!(logs.iter().any(|l| !l.error && l.text.contains("Image 16×16 PNG")));
    }

    #[test]
    fn new_request_aborts_asset_fetch_and_keeps_page_cache() {
        let (mut stack, mut dev, client, server, client_ip, server_ip) = online_stack_for_http();
        let html = "<html><body><img src=\"slow.png\"></body></html>";
        let page_response = format!(
            "HTTP/1.0 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{}",
            html.len(),
            html
        );
        stack.request("http://10.0.2.2/first.html", 10);
        stack.poll(10, &mut dev);
        serve_http_exchange(
            &mut stack,
            &mut dev,
            client,
            server,
            client_ip,
            server_ip,
            5000,
            page_response.as_bytes(),
            11,
        );
        stack.poll(13, &mut dev);
        assert_eq!(stack.http.url, "http://10.0.2.2/slow.png");
        assert_eq!(stack.images_pending(), 1);

        // Navigating away cancels the in-flight image and queues nothing more.
        stack.request("http://10.0.2.2/next.html", 20);
        assert!(stack.saved_http.is_none());
        assert_eq!(stack.images_pending(), 0);
        assert_eq!(stack.http.url, "http://10.0.2.2/next.html");
        assert_eq!(stack.http.state, HttpState::Connecting);
        assert_eq!(stack.display_http().url, "http://10.0.2.2/next.html");
        stack.poll(20, &mut dev);
        let syn = dev.tx.last().expect("SYN for the new page");
        assert_eq!(syn[14 + 20 + 13] & 0x02, 0x02, "SYN flag");
    }
}
