// SPDX-License-Identifier: MIT
//! Retained file operations shared by native Restore and the opt-in T4 harness.
//! Product callers receive a native engine, never an actor or a channel.

use std::time::Instant;

#[path = "manager_actor_io.rs"]
mod retained_io;
#[path = "manager_actor_stage.rs"]
pub(crate) mod stage;
pub(crate) use stage::NativeStep;
pub(crate) use stage::{NativeEngine, NativeIntentPaused, NativeStageView};
pub(crate) const NATIVE_RETAINED_ROLE_CEILING: usize =
    retained_io::IO_SLOTS + stage::NATIVE_HISTORY_SLOTS + 3 + 3 + 2 + 1 + 1 + 2;
#[cfg(test)]
pub(crate) const NATIVE_VM_LOWER_SLOTS: usize = retained_io::IO_SLOTS;

#[cfg(feature = "t4-manager-actor-service")]
pub(crate) const ACTOR_NOFILE: u64 = 64;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unavailable;

pub(crate) fn tick(until: Instant) -> Result<(), Unavailable> {
    if Instant::now() < until {
        Ok(())
    } else {
        Err(Unavailable)
    }
}
