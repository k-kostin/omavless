// SPDX-License-Identifier: MIT
//! Completion retains the full retirement receipt after its pending file is removed.

use crate::restore_retirement_candidate::{RECEIPT_BYTES, RetirementReceipt};

const MAGIC: &[u8; 8] = b"OVRCLS01";
pub(crate) const CLOSURE_MEMBER: &str = "restore-closure.complete";
/// Reserved name for successor publication. Its presence blocks ordinary startup.
pub(crate) const NEXT_CLOSURE_MEMBER: &str = "restore-closure.next";
const CHECKSUM_DOMAIN: &[u8] = b"omavless-restore-closure-v1\0";
const BODY_BYTES: usize = 8 + RECEIPT_BYTES;
pub(crate) const RECORD_BYTES: usize = BODY_BYTES + 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClosureRecordError {
    Invalid,
}

/// Fixed-size record carrying the entire terminal receipt, not
/// just its hash. This allows an independent restart reader to
/// recheck owner/desired/live bindings after the pending receipt is gone.
/// Its checksum detects tears, not a hostile same-user rewrite. Encoding
/// alone has no durability or startup authority.
pub(crate) struct ClosureRecord {
    receipt: RetirementReceipt,
}

impl ClosureRecord {
    pub(crate) fn from_verified_receipt(
        receipt: &RetirementReceipt,
    ) -> Result<Self, ClosureRecordError> {
        Ok(Self {
            receipt: RetirementReceipt::decode(&receipt.encode())
                .map_err(|_| ClosureRecordError::Invalid)?,
        })
    }

    pub(crate) fn encode(&self) -> [u8; RECORD_BYTES] {
        let mut raw = [0_u8; RECORD_BYTES];
        raw[..8].copy_from_slice(MAGIC);
        raw[8..BODY_BYTES].copy_from_slice(&self.receipt.encode());
        super::seal(CHECKSUM_DOMAIN, &mut raw);
        raw
    }

    pub(crate) fn decode(raw: &[u8]) -> Result<Self, ClosureRecordError> {
        if raw.len() != RECORD_BYTES || &raw[..8] != MAGIC {
            return Err(ClosureRecordError::Invalid);
        }
        if raw[BODY_BYTES..] != super::checksum(CHECKSUM_DOMAIN, &raw[..BODY_BYTES]) {
            return Err(ClosureRecordError::Invalid);
        }
        let receipt = RetirementReceipt::decode(&raw[8..BODY_BYTES])
            .map_err(|_| ClosureRecordError::Invalid)?;
        if receipt.encode() != raw[8..BODY_BYTES] {
            return Err(ClosureRecordError::Invalid);
        }
        Ok(Self { receipt })
    }

    pub(crate) fn receipt(&self) -> &RetirementReceipt {
        &self.receipt
    }

    pub(crate) fn matches_pending(&self, pending: &RetirementReceipt) -> bool {
        self.receipt.encode() == pending.encode()
    }
}
