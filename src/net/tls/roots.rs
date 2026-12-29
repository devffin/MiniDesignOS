//! Embedded trust store: a snapshot of the Mozilla/Ubuntu root CA bundle,
//! stored as a flat sequence of `u16` big-endian length-prefixed DER
//! certificates (`roots.bin`).

use alloc::vec::Vec;

/// Root CA certificates bundled at build time.
static ROOT_BUNDLE: &[u8] = include_bytes!("roots.bin");

/// Number of trust anchors embedded in the kernel.
pub fn root_count() -> usize {
    let mut count = 0usize;
    let mut pos = 0usize;
    while pos + 2 <= ROOT_BUNDLE.len() {
        let len = u16::from_be_bytes([ROOT_BUNDLE[pos], ROOT_BUNDLE[pos + 1]]) as usize;
        pos += 2;
        if pos + len > ROOT_BUNDLE.len() {
            break;
        }
        count += 1;
        pos += len;
    }
    count
}

/// Return all embedded root certificates as DER slices.
pub fn bundle_roots() -> Vec<&'static [u8]> {
    let mut out = Vec::with_capacity(root_count());
    let mut pos = 0usize;
    while pos + 2 <= ROOT_BUNDLE.len() {
        let len = u16::from_be_bytes([ROOT_BUNDLE[pos], ROOT_BUNDLE[pos + 1]]) as usize;
        pos += 2;
        if pos + len > ROOT_BUNDLE.len() {
            break;
        }
        out.push(&ROOT_BUNDLE[pos..pos + len]);
        pos += len;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_is_well_formed() {
        let roots = bundle_roots();
        assert!(roots.len() >= 80, "expected a full CA bundle, got {}", roots.len());
        assert_eq!(roots.len(), root_count());
        // Every entry must look like a DER SEQUENCE.
        for root in &roots {
            assert!(root.len() > 200 && root[0] == 0x30);
        }
    }
}
