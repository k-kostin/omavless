// SPDX-License-Identifier: MIT

//! Durable Restore formats. Checksums detect torn writes, not same-user forgery.
//! Decoding does not replace the owner's lease, live-state or durability checks.

use sha2::{Digest, Sha256};

pub(crate) mod closure;
pub(crate) mod complete;
pub(crate) mod handoff;
pub(crate) mod ticket;

fn checksum(domain: &[u8], body: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(domain)
        .chain_update(body)
        .finalize()
        .into()
}

// Only called on fixed-size output buffers, never on untrusted input.
fn seal(domain: &[u8], record: &mut [u8]) {
    let (body, digest) = record.split_at_mut(record.len() - 32);
    digest.copy_from_slice(&checksum(domain, body));
}
