//! Minimal SNTP v4 client helpers (RFC 4330): request/response packets and
//! clock-offset arithmetic. The transport lives in [`super::NetStack`].

pub const NTP_PORT: u16 = 123;
pub const NTP_PACKET_LEN: usize = 48;
/// Seconds between the NTP epoch (1900-01-01) and the Unix epoch (1970-01-01).
pub const NTP_UNIX_OFFSET: u64 = 2_208_988_800;
/// Plausible synchronized Unix time window: 2000-01-01 .. 2100-01-01.
pub const MIN_PLAUSIBLE_UNIX: u64 = 946_684_800;
pub const MAX_PLAUSIBLE_UNIX: u64 = 4_102_444_800;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtpPacket {
    pub stratum: u8,
    pub originate_ts: u64,
    pub receive_ts: u64,
    pub transmit_ts: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NtpError {
    Short,
    Mode,
    Version,
    Unsynchronized,
    KissOfDeath,
    InvalidStratum,
    OriginateMismatch,
    ZeroTimestamp,
}

impl NtpError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::Short => "NTP : réponse tronquée",
            Self::Mode => "NTP : paquet inattendu",
            Self::Version => "NTP : version non prise en charge",
            Self::Unsynchronized => "NTP : serveur non synchronisé",
            Self::KissOfDeath => "NTP : serveur indisponible (KoD)",
            Self::InvalidStratum => "NTP : strate invalide",
            Self::OriginateMismatch => "NTP : réponse ne correspondant pas à la requête",
            Self::ZeroTimestamp => "NTP : horodatage nul",
        }
    }
}

fn be64(data: &[u8], off: usize) -> u64 {
    u64::from_be_bytes([
        data[off],
        data[off + 1],
        data[off + 2],
        data[off + 3],
        data[off + 4],
        data[off + 5],
        data[off + 6],
        data[off + 7],
    ])
}

/// Build a 48-byte SNTP v4 client request (LI=0, VN=4, mode=3) carrying
/// `transmit_ts` in the transmit timestamp field.
pub fn build_request(transmit_ts: u64) -> [u8; NTP_PACKET_LEN] {
    let mut p = [0u8; NTP_PACKET_LEN];
    p[0] = 0x23; // LI 0, VN 4, mode 3 (client)
    p[40..48].copy_from_slice(&transmit_ts.to_be_bytes());
    p
}

/// Validate an SNTP server reply against the transmit timestamp we sent.
pub fn decode_response(pkt: &[u8], expected_originate: u64) -> Result<NtpPacket, NtpError> {
    if pkt.len() < NTP_PACKET_LEN {
        return Err(NtpError::Short);
    }
    let b0 = pkt[0];
    let mode = b0 & 0x07;
    if mode != 4 {
        return Err(NtpError::Mode);
    }
    let version = (b0 >> 3) & 0x07;
    if version != 3 && version != 4 {
        return Err(NtpError::Version);
    }
    if b0 >> 6 == 3 {
        return Err(NtpError::Unsynchronized);
    }
    let stratum = pkt[1];
    if stratum == 0 {
        return Err(NtpError::KissOfDeath);
    }
    if stratum > 15 {
        return Err(NtpError::InvalidStratum);
    }
    let originate_ts = be64(pkt, 24);
    if originate_ts != expected_originate {
        return Err(NtpError::OriginateMismatch);
    }
    let receive_ts = be64(pkt, 32);
    let transmit_ts = be64(pkt, 40);
    if receive_ts >> 32 == 0 || transmit_ts >> 32 == 0 {
        return Err(NtpError::ZeroTimestamp);
    }
    Ok(NtpPacket {
        stratum,
        originate_ts,
        receive_ts,
        transmit_ts,
    })
}

/// Encode a Unix time plus a 32-bit binary fraction as an NTP timestamp.
pub fn unix_to_ntp(secs: u64, frac: u32) -> u64 {
    (secs.wrapping_add(NTP_UNIX_OFFSET) << 32) | frac as u64
}

/// Convert an NTP timestamp to Unix seconds, handling the 2036 era rollover
/// for dates between 2036 and 2104 (era 1).
pub fn ntp_to_unix_secs(ts: u64) -> u64 {
    let secs = ts >> 32;
    if secs >= NTP_UNIX_OFFSET {
        secs - NTP_UNIX_OFFSET
    } else {
        secs.wrapping_add(1u64 << 32) - NTP_UNIX_OFFSET
    }
}

/// Binary fraction of a second for `subticks / tick_hz`.
pub fn ticks_to_fraction(subticks: u64, tick_hz: u64) -> u32 {
    if tick_hz == 0 {
        return 0;
    }
    ((subticks as u128 * (1u128 << 32)) / tick_hz as u128) as u32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NtpSample {
    /// Synchronized Unix time (seconds) at the receive tick.
    pub unix_secs: u64,
    /// Server clock minus local wall clock at the exchange midpoint (ms).
    pub offset_ms: i64,
    /// Estimated network round-trip delay minus server processing (ms).
    pub delay_ms: u64,
}

/// Convert a signed 32.32 fixed-point duration in seconds to milliseconds,
/// rounding to the nearest millisecond.
fn fixed_to_ms_rounded(fixed: i128) -> i64 {
    let scaled = fixed * 1000;
    let rounding = 1i128 << 31;
    let rounded = if scaled >= 0 {
        (scaled + rounding) >> 32
    } else {
        -((-scaled + rounding) >> 32)
    };
    rounded as i64
}

/// Combine an SNTP reply with local clock readings. `local_wall_send_ntp` is
/// the local wall clock expressed as an NTP timestamp at the moment the request
/// was sent; `rtt_ticks` is the elapsed time until the reply arrived.
pub fn compute_sample(
    local_wall_send_ntp: u64,
    rtt_ticks: u64,
    tick_hz: u64,
    receive_ts: u64,
    transmit_ts: u64,
) -> Option<NtpSample> {
    if tick_hz == 0 {
        return None;
    }
    let local_send = local_wall_send_ntp as i128;
    let elapsed = (rtt_ticks as i128 * (1i128 << 32)) / tick_hz as i128;
    let local_recv = local_send + elapsed;
    let local_mid = (local_send + local_recv) / 2;
    let t2 = receive_ts as i128;
    let t3 = transmit_ts as i128;
    let server_mid = (t2 + t3) / 2;
    let offset = server_mid - local_mid;
    let now = local_recv + offset;
    let unix_fixed = now - ((NTP_UNIX_OFFSET as i128) << 32);
    if unix_fixed < 0 {
        return None;
    }
    // Round to the nearest second.
    let unix_secs = ((unix_fixed + (1i128 << 31)) >> 32) as u64;
    let offset_ms = fixed_to_ms_rounded(offset);
    let delay_fixed = elapsed - (t3 - t2);
    let delay_ms = if delay_fixed > 0 {
        fixed_to_ms_rounded(delay_fixed) as u64
    } else {
        0
    };
    Some(NtpSample {
        unix_secs,
        offset_ms,
        delay_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_798_545_600; // 2026-12-29 12:00:00 UTC

    #[test]
    fn request_layout() {
        let req = build_request(0x1122_3344_5566_7788);
        assert_eq!(req.len(), 48);
        assert_eq!(req[0], 0x23);
        assert!(req[1..40].iter().all(|&b| b == 0));
        assert_eq!(&req[40..48], &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    }

    fn reply(li: u8, vn: u8, mode: u8, stratum: u8, orig: u64, rx: u64, tx: u64) -> [u8; 48] {
        let mut p = [0u8; 48];
        p[0] = (li << 6) | (vn << 3) | mode;
        p[1] = stratum;
        p[24..32].copy_from_slice(&orig.to_be_bytes());
        p[32..40].copy_from_slice(&rx.to_be_bytes());
        p[40..48].copy_from_slice(&tx.to_be_bytes());
        p
    }

    #[test]
    fn decodes_valid_reply_and_rejects_bad_ones() {
        let orig = unix_to_ntp(T0, 0x8000_0000);
        let rx = unix_to_ntp(T0, 0x8000_0000);
        let tx = unix_to_ntp(T0 + 1, 0);
        let ok = reply(0, 4, 4, 2, orig, rx, tx);
        let decoded = decode_response(&ok, orig).expect("valid reply");
        assert_eq!(decoded.stratum, 2);
        assert_eq!(decoded.originate_ts, orig);
        assert_eq!(decoded.receive_ts, rx);
        assert_eq!(decoded.transmit_ts, tx);
        // SNTP v3 servers are accepted too.
        assert!(decode_response(&reply(0, 3, 4, 1, orig, rx, tx), orig).is_ok());

        assert_eq!(decode_response(&ok[..47], orig), Err(NtpError::Short));
        assert_eq!(
            decode_response(&reply(0, 4, 3, 2, orig, rx, tx), orig),
            Err(NtpError::Mode)
        );
        assert_eq!(
            decode_response(&reply(0, 2, 4, 2, orig, rx, tx), orig),
            Err(NtpError::Version)
        );
        assert_eq!(
            decode_response(&reply(3, 4, 4, 2, orig, rx, tx), orig),
            Err(NtpError::Unsynchronized)
        );
        assert_eq!(
            decode_response(&reply(0, 4, 4, 0, orig, rx, tx), orig),
            Err(NtpError::KissOfDeath)
        );
        assert_eq!(
            decode_response(&reply(0, 4, 4, 16, orig, rx, tx), orig),
            Err(NtpError::InvalidStratum)
        );
        assert_eq!(
            decode_response(&reply(0, 4, 4, 2, orig ^ 1, rx, tx), orig),
            Err(NtpError::OriginateMismatch)
        );
        assert_eq!(
            decode_response(&reply(0, 4, 4, 2, orig, rx, 0), orig),
            Err(NtpError::ZeroTimestamp)
        );
    }

    #[test]
    fn timestamp_conversion_handles_era_rollover() {
        let ts = unix_to_ntp(T0, 0);
        assert_eq!(ntp_to_unix_secs(ts), T0);
        // 2046-03-22T15:14:00Z is in NTP era 1 (32-bit seconds wrapped in 2036).
        let future = 2_400_000_000u64;
        let ntp_ts = unix_to_ntp(future, 0);
        assert_eq!(ntp_to_unix_secs(ntp_ts), future);
        assert_eq!((ntp_ts >> 32) < NTP_UNIX_OFFSET, true);
        // Fractional part must not disturb the seconds conversion.
        assert_eq!(ntp_to_unix_secs(unix_to_ntp(T0, 0xffff_ffff)), T0);
    }

    #[test]
    fn computes_offset_delay_and_rounded_time() {
        // Local wall clock is exact at send (T0 + 0.000), RTT 100 ms.
        // Server receive +20 ms, transmit +30 ms, midpoint +25 ms.
        let local_send = unix_to_ntp(T0, 0);
        let t2 = unix_to_ntp(T0, ticks_to_fraction(20, 1000));
        let t3 = unix_to_ntp(T0, ticks_to_fraction(30, 1000));
        let s = compute_sample(local_send, 10, 100, t2, t3).expect("sample");
        assert_eq!(s.offset_ms, -25);
        assert_eq!(s.delay_ms, 90);
        assert_eq!(s.unix_secs, T0);

        // Local wall clock one hour behind; instant exchange at T0 + 0.6 s
        // rounds up to the next second.
        let local_behind = unix_to_ntp(T0 - 3600, 0);
        let t = unix_to_ntp(T0, ticks_to_fraction(6, 10));
        let s = compute_sample(local_behind, 0, 100, t, t).expect("sample");
        assert_eq!(s.offset_ms, 3_600_600);
        assert_eq!(s.delay_ms, 0);
        assert_eq!(s.unix_secs, T0 + 1);

        // Pre-1970 result is rejected (NTP timestamp 1900-01-01 + 1000 s).
        let ancient = 1000u64 << 32;
        assert_eq!(compute_sample(ancient, 0, 100, ancient, ancient), None);
    }
}
