// SPDX-License-Identifier: MIT
use std::sync::Arc;

// Separate bounded capacity: a controller wait never occupies the ordinary
// lifecycle slot, and uncertain receipts never evict into resend eligibility.
const EXTERNAL_CLOSE_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExternalCloseOutcome {
    Closed,
    Missing,
    Changed,
    Unsupported,
    Unknown,
    RefusedBeforeWrite,
    MissingAttestation,
}

impl From<crate::conditional_close_candidate::Outcome> for ExternalCloseOutcome {
    fn from(value: crate::conditional_close_candidate::Outcome) -> Self {
        use crate::conditional_close_candidate::Outcome;
        match value {
            Outcome::Closed => Self::Closed,
            Outcome::Missing => Self::Missing,
            Outcome::Changed => Self::Changed,
            Outcome::Unsupported => Self::Unsupported,
            Outcome::Unknown => Self::Unknown,
            Outcome::RefusedBeforeWrite => Self::RefusedBeforeWrite,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExternalCloseReceipt {
    pub(crate) outcome: ExternalCloseOutcome,
    pub(crate) revision: u64,
}

#[derive(Clone)]
pub(crate) struct ExternalCloseToken(Arc<()>);

pub(crate) enum ExternalCloseAdmission {
    Reserved(ExternalCloseToken),
    Replay(ExternalCloseReceipt),
}

#[cfg(feature = "product-image-witness")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExternalSetMember {
    Closed,
    Missing,
    Changed,
    Unsupported,
    Unknown,
    NotAttempted,
}
#[cfg(feature = "product-image-witness")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExternalSetReceipt {
    pub(crate) members: Vec<ExternalSetMember>,
    pub(crate) revision: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExternalFamily {
    Single,
    #[cfg(feature = "product-image-witness")]
    Set(usize),
}
#[derive(Clone)]
enum ExternalReceipt {
    Single(ExternalCloseReceipt),
    #[cfg(feature = "product-image-witness")]
    Set(ExternalSetReceipt),
}
enum ExternalAdmission {
    Reserved(ExternalCloseToken),
    Replay(ExternalReceipt),
}
#[cfg(feature = "product-image-witness")]
pub(crate) enum ExternalSetAdmission {
    Reserved(ExternalCloseToken),
    Replay(ExternalSetReceipt),
}

struct ExternalCloseEntry {
    operation_id: OperationId,
    digest: MutationDigest,
    token: ExternalCloseToken,
    base_revision: u64,
    receipt: Option<ExternalReceipt>,
    family: ExternalFamily,
}

impl MutationCoordinator {
    #[cfg(feature = "product-image-witness")]
    pub(crate) fn close_receipt_capacity_available(&self) -> bool {
        self.external_closes.len() < EXTERNAL_CLOSE_LIMIT
    }

    #[cfg(feature = "product-image-witness")]
    pub(crate) fn external_close_reservation_current(&self, token: &ExternalCloseToken) -> bool {
        self.external_closes.iter().any(|entry| {
            Arc::ptr_eq(&entry.token.0, &token.0)
                && entry.receipt.is_none()
                && entry.base_revision == self.revision
        })
    }

    pub(crate) fn reserve_external_close(
        &mut self,
        operation_id: &str,
        expected_revision: u64,
        digest: MutationDigest,
        long_operation_id_in_use: bool,
    ) -> Result<ExternalCloseAdmission, CoordinatorError> {
        match self.reserve_external_close_common(
            operation_id,
            expected_revision,
            digest,
            long_operation_id_in_use,
            ExternalFamily::Single,
        )? {
            ExternalAdmission::Reserved(token) => Ok(ExternalCloseAdmission::Reserved(token)),
            ExternalAdmission::Replay(ExternalReceipt::Single(receipt)) => {
                Ok(ExternalCloseAdmission::Replay(receipt))
            }
            #[cfg(feature = "product-image-witness")]
            _ => Err(CoordinatorError::OperationConflict),
        }
    }

    fn reserve_external_close_common(
        &mut self,
        operation_id: &str,
        expected_revision: u64,
        digest: MutationDigest,
        long_operation_id_in_use: bool,
        family: ExternalFamily,
    ) -> Result<ExternalAdmission, CoordinatorError> {
        let operation_id = OperationId::parse(operation_id)?;
        #[cfg(feature = "t4-manager-actor-service")]
        if self.pair_operations.known(&operation_id.0) {
            return Err(CoordinatorError::OperationConflict);
        }
        if long_operation_id_in_use || self.matching_operation(&operation_id).is_some() {
            return Err(CoordinatorError::OperationConflict);
        }
        if let Some(entry) = self
            .external_closes
            .iter()
            .find(|entry| entry.operation_id.0 == operation_id.0)
        {
            if entry.digest != digest || entry.family != family {
                return Err(CoordinatorError::OperationConflict);
            }
            return entry
                .receipt
                .clone()
                .map(ExternalAdmission::Replay)
                .ok_or(CoordinatorError::Busy);
        }
        if expected_revision != self.revision {
            return Err(CoordinatorError::RevisionConflict);
        }
        if self.revision == MAX_REVISION {
            return Err(CoordinatorError::RevisionExhausted);
        }
        if self.active.is_some()
            || !self.queue.is_empty()
            || self.external_closes.len() == EXTERNAL_CLOSE_LIMIT
            || self
                .external_closes
                .iter()
                .any(|entry| entry.receipt.is_none())
        {
            return Err(CoordinatorError::Busy);
        }
        #[cfg(feature = "t4-manager-actor-service")]
        if self.pair_operations.unresolved() {
            return Err(CoordinatorError::Busy);
        }
        let token = ExternalCloseToken(Arc::new(()));
        self.external_closes.push(ExternalCloseEntry {
            operation_id,
            digest,
            token: token.clone(),
            base_revision: self.revision,
            receipt: None,
            family,
        });
        Ok(ExternalAdmission::Reserved(token))
    }

    /// Product preview confirmations with an older revision cannot enter an
    /// effect. Retain that proven refusal in the SAME non-evicting namespace so
    /// a lost response can be resolved by receipt, never by resending Confirm.
    /// This wrapper never relaxes ordinary admission or returns a new token on
    /// its stale path. Future revisions remain errors, not fabricated receipts.
    #[cfg(feature = "product-image-witness")]
    pub(crate) fn reserve_product_external_close(
        &mut self,
        operation_id: &str,
        expected_revision: u64,
        digest: MutationDigest,
        long_operation_id_in_use: bool,
    ) -> Result<ExternalCloseAdmission, CoordinatorError> {
        match self.reserve_external_close(
            operation_id,
            expected_revision,
            digest,
            long_operation_id_in_use,
        ) {
            Err(CoordinatorError::RevisionConflict) if expected_revision < self.revision => {
                // The original admission already checked valid IDs, all replay
                // namespaces and digest equality BEFORE its revision refusal.
                // Keep its remaining capacity/serialization fences as well.
                if self.revision == MAX_REVISION {
                    return Err(CoordinatorError::RevisionExhausted);
                }
                if self.active.is_some()
                    || !self.queue.is_empty()
                    || self.external_closes.len() == EXTERNAL_CLOSE_LIMIT
                    || self
                        .external_closes
                        .iter()
                        .any(|entry| entry.receipt.is_none())
                {
                    return Err(CoordinatorError::Busy);
                }
                #[cfg(feature = "t4-manager-actor-service")]
                if self.pair_operations.unresolved() {
                    return Err(CoordinatorError::Busy);
                }
                let receipt = ExternalCloseReceipt {
                    outcome: ExternalCloseOutcome::RefusedBeforeWrite,
                    revision: self.revision,
                };
                self.external_closes.push(ExternalCloseEntry {
                    operation_id: OperationId::parse(operation_id)?,
                    digest,
                    // Metadata identity only: never returned to the effect
                    // scheduler; its entry is already terminal at publication.
                    token: ExternalCloseToken(Arc::new(())),
                    base_revision: self.revision,
                    receipt: Some(ExternalReceipt::Single(receipt)),
                    family: ExternalFamily::Single,
                });
                Ok(ExternalCloseAdmission::Replay(receipt))
            }
            result => result,
        }
    }

    pub(crate) fn finish_external_close(
        &mut self,
        token: &ExternalCloseToken,
        outcome: ExternalCloseOutcome,
    ) -> Result<ExternalCloseReceipt, CoordinatorError> {
        let entry = self
            .external_closes
            .iter_mut()
            .find(|entry| Arc::ptr_eq(&entry.token.0, &token.0))
            .ok_or(CoordinatorError::InvalidToken)?;
        if entry.family != ExternalFamily::Single {
            return Err(CoordinatorError::InvalidToken);
        }
        if let Some(ExternalReceipt::Single(receipt)) = &entry.receipt {
            return Ok(*receipt);
        }
        // An effect may have changed controller state. Advance once only when
        // still on this reservation's revision; never overwrite a successor.
        if matches!(
            outcome,
            ExternalCloseOutcome::Closed | ExternalCloseOutcome::Unknown
        ) && entry.base_revision == self.revision
        {
            self.revision = self
                .revision
                .checked_add(1)
                .filter(|revision| *revision <= MAX_REVISION)
                .ok_or(CoordinatorError::RevisionExhausted)?;
        }
        let receipt = ExternalCloseReceipt {
            outcome,
            revision: self.revision,
        };
        entry.receipt = Some(ExternalReceipt::Single(receipt));
        Ok(receipt)
    }

    #[cfg(feature = "developer-conditional-close")]
    pub(crate) fn external_close_receipt(
        &self,
        operation_id: &str,
    ) -> Result<Option<Option<ExternalCloseReceipt>>, CoordinatorError> {
        let id = OperationId::parse(operation_id)?;
        self.external_closes
            .iter()
            .find(|entry| entry.operation_id.0 == id.0)
            .map(|entry| {
                if entry.family != ExternalFamily::Single {
                    return Err(CoordinatorError::OperationConflict);
                }
                Ok(match &entry.receipt {
                    Some(ExternalReceipt::Single(receipt)) => Some(*receipt),
                    None => None,
                    #[cfg(feature = "product-image-witness")]
                    _ => return Err(CoordinatorError::OperationConflict),
                })
            })
            .transpose()
    }

    #[cfg(feature = "product-image-witness")]
    pub(crate) fn reserve_external_set(
        &mut self,
        operation: &str,
        revision: u64,
        digest: MutationDigest,
        long_id: bool,
        count: usize,
    ) -> Result<ExternalSetAdmission, CoordinatorError> {
        if !(1..=128).contains(&count) {
            return Err(CoordinatorError::InvalidBounds);
        }
        match self.reserve_external_close_common(
            operation,
            revision,
            digest,
            long_id,
            ExternalFamily::Set(count),
        ) {
            Ok(ExternalAdmission::Reserved(token)) => Ok(ExternalSetAdmission::Reserved(token)),
            Ok(ExternalAdmission::Replay(ExternalReceipt::Set(receipt))) => {
                Ok(ExternalSetAdmission::Replay(receipt))
            }
            Ok(_) => Err(CoordinatorError::OperationConflict),
            Err(CoordinatorError::RevisionConflict) if revision < self.revision => {
                // Replay/cross-family namespaces were checked first. Preserve the
                // same bounded pending/capacity/revision fences on stale refusal.
                if self.active.is_some()
                    || !self.queue.is_empty()
                    || self.external_closes.len() == EXTERNAL_CLOSE_LIMIT
                    || self.external_closes.iter().any(|e| e.receipt.is_none())
                {
                    return Err(CoordinatorError::Busy);
                }
                if self.revision == MAX_REVISION {
                    return Err(CoordinatorError::RevisionExhausted);
                }
                #[cfg(feature = "t4-manager-actor-service")]
                if self.pair_operations.unresolved() {
                    return Err(CoordinatorError::Busy);
                }
                let receipt = ExternalSetReceipt {
                    members: vec![ExternalSetMember::NotAttempted; count],
                    revision: self.revision,
                };
                self.external_closes.push(ExternalCloseEntry {
                    operation_id: OperationId::parse(operation)?,
                    digest,
                    token: ExternalCloseToken(Arc::new(())),
                    base_revision: self.revision,
                    family: ExternalFamily::Set(count),
                    receipt: Some(ExternalReceipt::Set(receipt.clone())),
                });
                Ok(ExternalSetAdmission::Replay(receipt))
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(feature = "product-image-witness")]
    pub(crate) fn finish_external_set(
        &mut self,
        token: &ExternalCloseToken,
        members: Vec<ExternalSetMember>,
    ) -> Result<ExternalSetReceipt, CoordinatorError> {
        let entry = self
            .external_closes
            .iter_mut()
            .find(|e| Arc::ptr_eq(&e.token.0, &token.0))
            .ok_or(CoordinatorError::InvalidToken)?;
        if entry.family != ExternalFamily::Set(members.len()) {
            return Err(CoordinatorError::InvalidToken);
        }
        if let Some(ExternalReceipt::Set(receipt)) = &entry.receipt {
            return Ok(receipt.clone());
        }
        if members
            .iter()
            .any(|m| matches!(m, ExternalSetMember::Closed | ExternalSetMember::Unknown))
            && entry.base_revision == self.revision
        {
            self.revision = self
                .revision
                .checked_add(1)
                .filter(|r| *r <= MAX_REVISION)
                .ok_or(CoordinatorError::RevisionExhausted)?;
        }
        let receipt = ExternalSetReceipt {
            members,
            revision: self.revision,
        };
        entry.receipt = Some(ExternalReceipt::Set(receipt.clone()));
        Ok(receipt)
    }
    #[cfg(feature = "product-image-witness")]
    pub(crate) fn external_set_receipt(
        &self,
        operation: &str,
    ) -> Result<Option<Option<ExternalSetReceipt>>, CoordinatorError> {
        let id = OperationId::parse(operation)?;
        self.external_closes
            .iter()
            .find(|e| e.operation_id.0 == id.0)
            .map(|e| {
                if !matches!(e.family, ExternalFamily::Set(_)) {
                    return Err(CoordinatorError::OperationConflict);
                }
                Ok(match &e.receipt {
                    Some(ExternalReceipt::Set(r)) => Some(r.clone()),
                    None => None,
                    _ => return Err(CoordinatorError::OperationConflict),
                })
            })
            .transpose()
    }
}
