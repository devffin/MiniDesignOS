//! Minimal unsigned big-integer helpers for RSA moduli up to 4096 bits.
//! Numbers are little-endian arrays of 64-bit limbs.

use alloc::vec;
use alloc::vec::Vec;

/// Maximum number of 64-bit limbs (4096 bits).
pub const MAX_LIMBS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigUint {
    /// Little-endian limbs, normalized (no trailing zero limbs).
    pub limbs: Vec<u64>,
}

impl BigUint {
    pub fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub fn from_be_bytes(bytes: &[u8]) -> Self {
        // Skip leading zero bytes.
        let mut start = 0;
        while start < bytes.len() && bytes[start] == 0 {
            start += 1;
        }
        let bytes = &bytes[start..];
        if bytes.is_empty() {
            return Self::zero();
        }
        let limb_count = (bytes.len() + 7) / 8;
        let mut limbs = vec![0u64; limb_count];
        for (i, &b) in bytes.iter().rev().enumerate() {
            limbs[i / 8] |= (b as u64) << ((i % 8) * 8);
        }
        Self { limbs }
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 64 + (64 - top.leading_zeros() as usize),
        }
    }

    pub fn bit(&self, index: usize) -> bool {
        let limb = index / 64;
        if limb >= self.limbs.len() {
            return false;
        }
        (self.limbs[limb] >> (index % 64)) & 1 != 0
    }

    fn normalize(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    pub fn cmp_val(&self, other: &Self) -> core::cmp::Ordering {
        if self.limbs.len() != other.limbs.len() {
            return self.limbs.len().cmp(&other.limbs.len());
        }
        for i in (0..self.limbs.len()).rev() {
            if self.limbs[i] != other.limbs[i] {
                return self.limbs[i].cmp(&other.limbs[i]);
            }
        }
        core::cmp::Ordering::Equal
    }

    /// Compute (self - other) assuming self >= other.
    pub fn sub(&self, other: &Self) -> Self {
        let mut out = vec![0u64; self.limbs.len()];
        let mut borrow = 0u64;
        for i in 0..self.limbs.len() {
            let a = self.limbs[i];
            let b = if i < other.limbs.len() { other.limbs[i] } else { 0 };
            let (d1, b1) = a.overflowing_sub(b);
            let (d2, b2) = d1.overflowing_sub(borrow);
            out[i] = d2;
            borrow = (b1 as u64) + (b2 as u64);
        }
        let mut r = Self { limbs: out };
        r.normalize();
        r
    }

    /// Schoolbook multiplication, truncated to 2*MAX_LIMBS limbs.
    pub fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self::zero();
        }
        let mut out = vec![0u64; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &b) in other.limbs.iter().enumerate() {
                let idx = i + j;
                let prod = (a as u128) * (b as u128) + out[idx] as u128 + carry;
                out[idx] = prod as u64;
                carry = prod >> 64;
            }
            let mut idx = i + other.limbs.len();
            while carry != 0 && idx < out.len() {
                let sum = out[idx] as u128 + carry;
                out[idx] = sum as u64;
                carry = sum >> 64;
                idx += 1;
            }
        }
        let mut r = Self { limbs: out };
        r.normalize();
        r
    }

    /// Modulo reduction by binary long division (used on products up to 2n limbs).
    pub fn rem(&self, modulus: &Self) -> Self {
        if modulus.is_zero() {
            return Self::zero();
        }
        if self.cmp_val(modulus) == core::cmp::Ordering::Less {
            return self.clone();
        }
        let mut r = Self::zero();
        let bits = self.bit_len();
        for i in (0..bits).rev() {
            // r = (r << 1) | bit
            let mut carry = if self.bit(i) { 1u64 } else { 0u64 };
            if r.limbs.is_empty() {
                if carry != 0 {
                    r.limbs.push(1);
                }
            } else {
                for limb in r.limbs.iter_mut() {
                    let next = *limb >> 63;
                    *limb = (*limb << 1) | carry;
                    carry = next;
                }
                if carry != 0 {
                    r.limbs.push(carry);
                }
            }
            if r.cmp_val(modulus) != core::cmp::Ordering::Less {
                r = r.sub(modulus);
            }
        }
        r
    }

    /// Modular exponentiation `self^exp mod modulus`.
    pub fn modpow(&self, exp: &Self, modulus: &Self) -> Self {
        if modulus.is_zero() {
            return Self::zero();
        }
        let mut result = Self::from_u64(1).rem(modulus);
        let mut base = self.rem(modulus);
        let bits = exp.bit_len();
        for i in 0..bits {
            if exp.bit(i) {
                result = result.mul(&base).rem(modulus);
            }
            if i + 1 < bits {
                base = base.mul(&base).rem(modulus);
            }
        }
        result
    }

    pub fn from_u64(v: u64) -> Self {
        if v == 0 {
            Self::zero()
        } else {
            Self { limbs: vec![v] }
        }
    }

    pub fn to_be_bytes_fixed(&self, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        for (i, &limb) in self.limbs.iter().enumerate() {
            let bytes = limb.to_le_bytes();
            for (j, &b) in bytes.iter().enumerate() {
                let pos = i * 8 + j;
                if pos < len {
                    out[len - 1 - pos] = b;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bigint_basic_ops() {
        let a = BigUint::from_be_bytes(&[0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(a.bit_len(), 65);
        let b = BigUint::from_u64(7);
        let m = BigUint::from_u64(1000);
        let p = a.mul(&b);
        // 2^64 * 7 mod 1000 = 616 * 7 mod 1000 = 312.
        assert_eq!(p.rem(&m), BigUint::from_u64(312));
        // 3^200 mod 1000 = 001
        let e = BigUint::from_u64(200);
        assert_eq!(BigUint::from_u64(3).modpow(&e, &m), BigUint::from_u64(1));
    }
}
