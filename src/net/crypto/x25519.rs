//! X25519 Diffie-Hellman (RFC 7748) using 5x51-bit field limbs.
//! Used for the ephemeral ECDHE key exchange in TLS 1.2.

type Fe = [u64; 5];

const MASK51: u64 = (1u64 << 51) - 1;

const FE_ZERO: Fe = [0, 0, 0, 0, 0];
const FE_ONE: Fe = [1, 0, 0, 0, 0];

// 2p where p = 2^255 - 19, used for subtraction without underflow.
const TWO_P: Fe = [
    2 * ((1u64 << 51) - 19),
    2 * ((1u64 << 51) - 1),
    2 * ((1u64 << 51) - 1),
    2 * ((1u64 << 51) - 1),
    2 * ((1u64 << 51) - 1),
];

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3], a[4] + b[4]]
}

fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    [
        a[0] + TWO_P[0] - b[0],
        a[1] + TWO_P[1] - b[1],
        a[2] + TWO_P[2] - b[2],
        a[3] + TWO_P[3] - b[3],
        a[4] + TWO_P[4] - b[4],
    ]
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let a0 = a[0] as u128;
    let a1 = a[1] as u128;
    let a2 = a[2] as u128;
    let a3 = a[3] as u128;
    let a4 = a[4] as u128;
    let b0 = b[0] as u128;
    let b1 = b[1] as u128;
    let b2 = b[2] as u128;
    let b3 = b[3] as u128;
    let b4 = b[4] as u128;
    let b1_19 = b1 * 19;
    let b2_19 = b2 * 19;
    let b3_19 = b3 * 19;
    let b4_19 = b4 * 19;

    let mut c0 = a0 * b0 + a1 * b4_19 + a2 * b3_19 + a3 * b2_19 + a4 * b1_19;
    let mut c1 = a0 * b1 + a1 * b0 + a2 * b4_19 + a3 * b3_19 + a4 * b2_19;
    let mut c2 = a0 * b2 + a1 * b1 + a2 * b0 + a3 * b4_19 + a4 * b3_19;
    let mut c3 = a0 * b3 + a1 * b2 + a2 * b1 + a3 * b0 + a4 * b4_19;
    let mut c4 = a0 * b4 + a1 * b3 + a2 * b2 + a3 * b1 + a4 * b0;

    let mask = MASK51 as u128;
    c1 += c0 >> 51;
    c0 &= mask;
    c2 += c1 >> 51;
    c1 &= mask;
    c3 += c2 >> 51;
    c2 &= mask;
    c4 += c3 >> 51;
    c3 &= mask;
    c0 += (c4 >> 51) * 19;
    c4 &= mask;
    c1 += c0 >> 51;
    c0 &= mask;

    [c0 as u64, c1 as u64, c2 as u64, c3 as u64, c4 as u64]
}

fn fe_sq(a: &Fe) -> Fe {
    fe_mul(a, a)
}

fn fe_mul_small(a: &Fe, k: u64) -> Fe {
    fe_mul(a, &[k, 0, 0, 0, 0])
}

/// z^(p-2) = z^-1 mod p, with p - 2 = 2^255 - 21.
fn fe_invert(z: &Fe) -> Fe {
    let exp: [u64; 4] = [
        0xffff_ffff_ffff_ffeb,
        0xffff_ffff_ffff_ffff,
        0xffff_ffff_ffff_ffff,
        0x7fff_ffff_ffff_ffff,
    ];
    let mut result = FE_ONE;
    let mut base = *z;
    for bit in 0..255 {
        let limb = exp[bit / 64];
        if (limb >> (bit % 64)) & 1 != 0 {
            result = fe_mul(&result, &base);
        }
        base = fe_sq(&base);
    }
    result
}

fn fe_frombytes(bytes: &[u8; 32]) -> Fe {
    let load8 = |off: usize| -> u64 {
        u64::from_le_bytes([
            bytes[off],
            bytes[off + 1],
            bytes[off + 2],
            bytes[off + 3],
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ])
    };
    [
        load8(0) & MASK51,
        (load8(6) >> 3) & MASK51,
        (load8(12) >> 6) & MASK51,
        (load8(19) >> 1) & MASK51,
        (load8(24) >> 12) & MASK51,
    ]
}

fn fe_tobytes(fe: &Fe) -> [u8; 32] {
    let mut h = *fe;
    // Full carry propagation. Repeating the chain resolves the wrap-around
    // carry from limb 4 into limb 0 and any overflow it creates in limb 1.
    for _ in 0..4 {
        let mut carry = h[0] >> 51;
        h[0] &= MASK51;
        h[1] += carry;
        carry = h[1] >> 51;
        h[1] &= MASK51;
        h[2] += carry;
        carry = h[2] >> 51;
        h[2] &= MASK51;
        h[3] += carry;
        carry = h[3] >> 51;
        h[3] &= MASK51;
        h[4] += carry;
        carry = h[4] >> 51;
        h[4] &= MASK51;
        h[0] += carry * 19;
    }
    // Canonical reduction: if h >= p, subtract p. Detect this by adding 19:
    // h >= 2^255 - 19  <=>  h + 19 >= 2^255, i.e. bit 255 becomes the top carry.
    let mut t = h;
    t[0] += 19;
    let mut carry = t[0] >> 51;
    t[0] &= MASK51;
    t[1] += carry;
    carry = t[1] >> 51;
    t[1] &= MASK51;
    t[2] += carry;
    carry = t[2] >> 51;
    t[2] &= MASK51;
    t[3] += carry;
    carry = t[3] >> 51;
    t[3] &= MASK51;
    t[4] += carry;
    let q = t[4] >> 51;
    if q == 1 {
        t[4] &= MASK51;
        // After the final pass all limbs are below 2^51.
        h = t;
    }
    // Place the 51-bit limbs at consecutive bit offsets into 32 LE bytes.
    let mut out = [0u8; 32];
    let mut acc: u128 = 0;
    let mut acc_bits = 0u32;
    let mut idx = 0usize;
    for limb in h {
        acc |= (limb as u128) << acc_bits;
        acc_bits += 51;
        while acc_bits >= 8 && idx < 32 {
            out[idx] = acc as u8;
            acc >>= 8;
            acc_bits -= 8;
            idx += 1;
        }
    }
    // 5 * 51 = 255 bits: the final 7 bits still need to be emitted.
    if idx < 32 {
        out[idx] = acc as u8;
    }
    out
}

fn cswap(swap: u64, a: &mut Fe, b: &mut Fe) {
    let mask = 0u64.wrapping_sub(swap & 1);
    for i in 0..5 {
        let t = mask & (a[i] ^ b[i]);
        a[i] ^= t;
        b[i] ^= t;
    }
}

/// Raw X25519 scalar multiplication (RFC 7748 section 5).
pub fn x25519(scalar: &[u8; 32], u_bytes: &[u8; 32]) -> [u8; 32] {
    let mut k = *scalar;
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;

    let x1 = fe_frombytes(u_bytes);
    let mut x2 = FE_ONE;
    let mut z2 = FE_ZERO;
    let mut x3 = x1;
    let mut z3 = FE_ONE;
    let mut swap = 0u64;

    let a24 = 121665u64;
    for t in (0..255).rev() {
        let kt = ((k[t / 8] >> (t % 8)) & 1) as u64;
        swap ^= kt;
        cswap(swap, &mut x2, &mut x3);
        cswap(swap, &mut z2, &mut z3);
        swap = kt;

        let a = fe_add(&x2, &z2);
        let aa = fe_sq(&a);
        let b = fe_sub(&x2, &z2);
        let bb = fe_sq(&b);
        let e = fe_sub(&aa, &bb);
        let c = fe_add(&x3, &z3);
        let d = fe_sub(&x3, &z3);
        let da = fe_mul(&d, &a);
        let cb = fe_mul(&c, &b);
        let da_plus_cb = fe_add(&da, &cb);
        let da_minus_cb = fe_sub(&da, &cb);
        x3 = fe_sq(&da_plus_cb);
        z3 = fe_mul(&x1, &fe_sq(&da_minus_cb));
        x2 = fe_mul(&aa, &bb);
        z2 = fe_mul(&e, &fe_add(&aa, &fe_mul_small(&e, a24)));
    }
    cswap(swap, &mut x2, &mut x3);
    cswap(swap, &mut z2, &mut z3);

    fe_tobytes(&fe_mul(&x2, &fe_invert(&z2)))
}

/// Derive the 32-byte X25519 public key for a private scalar.
pub fn x25519_public(private: &[u8; 32]) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[0] = 9;
    x25519(private, &base)
}

/// Derive the shared secret; returns `None` for an all-zero result.
pub fn x25519_shared(private: &[u8; 32], peer_public: &[u8; 32]) -> Option<[u8; 32]> {
    let shared = x25519(private, peer_public);
    if shared.iter().all(|&b| b == 0) {
        None
    } else {
        Some(shared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> [u8; 32] {
        let b = s.as_bytes();
        let mut out = [0u8; 32];
        for i in 0..32 {
            let hi = (b[i * 2] as char).to_digit(16).unwrap() as u8;
            let lo = (b[i * 2 + 1] as char).to_digit(16).unwrap() as u8;
            out[i] = (hi << 4) | lo;
        }
        out
    }

    fn hex(bytes: &[u8]) -> alloc::string::String {
        use core::fmt::Write;
        let mut s = alloc::string::String::new();
        for b in bytes {
            let _ = write!(s, "{:02x}", b);
        }
        s
    }

    #[test]
    fn rfc7748_vectors() {
        // Section 5.2, test vector 1.
        let k = unhex("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4");
        let u = unhex("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c");
        assert_eq!(
            hex(&x25519(&k, &u)),
            "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552"
        );
        // Section 5.2, test vector 2.
        let k = unhex("4b66e9d4d1b4673c5ad22691957d6af5c11b6421e0ea01d42ca4169e7918ba0d");
        let u = unhex("e5210f12786811d3f4b7959d0538ae2c31dbe7106fc03c3efc4cd549c715a493");
        assert_eq!(
            hex(&x25519(&k, &u)),
            "95cbde9476e8907d7aade45cb4b873f88b595a68799fa152e6f8f7647aac7957"
        );
        // Section 6.1 Diffie-Hellman.
        let alice_priv = unhex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
        let bob_priv = unhex("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
        let alice_pub = x25519_public(&alice_priv);
        let bob_pub = x25519_public(&bob_priv);
        assert_eq!(hex(&alice_pub), "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
        assert_eq!(hex(&bob_pub), "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
        let shared = x25519_shared(&alice_priv, &bob_pub).unwrap();
        assert_eq!(hex(&shared), "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");
        assert_eq!(shared, x25519_shared(&bob_priv, &alice_pub).unwrap());
    }
}
