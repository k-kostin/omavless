// SPDX-License-Identifier: MIT

//! The one Connect currently admitted by this runtime, with no host authority
//! on the peer that requests cancellation.

use crate::mutation::{MutationDigest, MutationToken};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

const OPEN: u8 = 0;
const CANCELLED: u8 = 1;
const FINISHING: u8 = 2;

#[derive(Default)]
pub(crate) struct Slot(Mutex<Option<Arc<Attempt>>>);

#[derive(PartialEq, Eq)]
struct Identity {
    operation_id: String,
    revision: u64,
    digest: MutationDigest,
    token: MutationToken,
}

struct Attempt {
    identity: Identity,
    phase: AtomicU8,
}

pub(crate) struct Registration<'a> {
    slot: &'a Slot,
    operation_id: &'a str,
    revision: u64,
    digest: MutationDigest,
    token: MutationToken,
}

pub(crate) struct Running<'a> {
    slot: &'a Slot,
    attempt: Arc<Attempt>,
}

impl Slot {
    pub(crate) fn registration<'a>(
        &'a self,
        operation_id: &'a str,
        revision: u64,
        digest: MutationDigest,
        token: MutationToken,
    ) -> Registration<'a> {
        Registration {
            slot: self,
            operation_id,
            revision,
            digest,
            token,
        }
    }

    pub(crate) fn request(&self, operation_id: &str, revision: u64) -> bool {
        let Ok(current) = self.0.lock() else {
            return false;
        };
        current.as_ref().is_some_and(|attempt| {
            attempt.identity.operation_id == operation_id
                && attempt.identity.revision == revision
                && attempt
                    .phase
                    .compare_exchange(OPEN, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
        })
    }
}

impl<'a> Registration<'a> {
    pub(crate) fn enter(self) -> Option<Running<'a>> {
        let mut current = self.slot.0.lock().ok()?;
        if current.is_some() {
            return None;
        }
        let attempt = Arc::new(Attempt {
            identity: Identity {
                operation_id: self.operation_id.to_owned(),
                revision: self.revision,
                digest: self.digest,
                token: self.token,
            },
            phase: AtomicU8::new(OPEN),
        });
        *current = Some(Arc::clone(&attempt));
        Some(Running {
            slot: self.slot,
            attempt,
        })
    }
}

impl Running<'_> {
    pub(crate) fn requested(&self) -> bool {
        self.attempt.phase.load(Ordering::Acquire) == CANCELLED
    }

    /// Linearization point for normal completion versus the addressed Stop.
    /// Once the owner has won, no later request can affect this or a future
    /// operation, even if an existing commit step fails and compensates.
    pub(crate) fn cancellation_won(&self) -> bool {
        self.attempt
            .phase
            .compare_exchange(OPEN, FINISHING, Ordering::AcqRel, Ordering::Acquire)
            == Err(CANCELLED)
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Ok(mut current) = self.slot.0.lock()
            && current
                .as_ref()
                .is_some_and(|active| active.identity == self.attempt.identity)
        {
            *current = None;
        }
    }
}
