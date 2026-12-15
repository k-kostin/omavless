// SPDX-License-Identifier: MIT

//! A surviving private transaction is an ambiguity fence, regardless of
//! which internal operation created it. Never infer that it is safe to retry,
//! connect, or stop from the marker's contents alone.

use crate::desired::DesiredPaths;
use std::path::Path;

pub(crate) fn pending(paths: &DesiredPaths) -> bool {
    pending_at(&paths.directory)
}

/// The fixed state directory is also available to startup/cutover callers
/// before they construct a desired-state owner. This remains an existence
/// fence: inaccessible, malformed and unexpected entry types all block.
pub(crate) fn pending_at(directory: &Path) -> bool {
    crate::routing_preset::pending_at(directory)
        || crate::restore_staging_candidate::staging_pending_at(directory)
        || journal_member_pending(directory, "restore-decision.intent")
        || journal_member_pending(directory, "restore-decision.terminal")
        || journal_member_pending(directory, "restore-finalization.pending")
        || journal_member_pending(directory, crate::restore_records::closure::CLOSURE_MEMBER)
        || journal_member_pending(
            directory,
            crate::restore_records::closure::NEXT_CLOSURE_MEMBER,
        )
        || disposition_pending(directory)
        || journal_member_pending(directory, crate::restore_records::handoff::SUCCESSOR_MEMBER)
}

/// Both records block ordinary writes, including a completion with no ticket.
/// Keep the checks at each effect boundary, never cache the result.
pub(crate) fn disposition_pending(directory: &Path) -> bool {
    journal_member_pending(directory, crate::restore_records::ticket::TICKET_MEMBER)
        || journal_member_pending(directory, crate::restore_records::complete::COMPLETE_MEMBER)
}

fn journal_member_pending(directory: &Path, name: &str) -> bool {
    !matches!(
        std::fs::symlink_metadata(directory.join(name)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn orphan_decision_members_remain_a_startup_fence() {
        let home = std::env::var_os("HOME").expect("test needs home");
        let root =
            crate::test_temp::directory_under(Path::new(&home), "orphan-restore-decision").unwrap();
        for name in [
            "restore-decision.intent",
            "restore-decision.terminal",
            "restore-finalization.pending",
            crate::restore_records::closure::CLOSURE_MEMBER,
            crate::restore_records::closure::NEXT_CLOSURE_MEMBER,
            crate::restore_records::ticket::TICKET_MEMBER,
            crate::restore_records::complete::COMPLETE_MEMBER,
            crate::restore_records::handoff::SUCCESSOR_MEMBER,
        ] {
            let disposition = matches!(
                name,
                crate::restore_records::ticket::TICKET_MEMBER
                    | crate::restore_records::complete::COMPLETE_MEMBER
            );
            fs::write(root.join(name), b"incomplete").unwrap();
            assert_eq!(disposition_pending(&root), disposition);
            assert!(pending_at(&root));
            fs::remove_file(root.join(name)).unwrap();
            std::os::unix::fs::symlink("missing-target", root.join(name)).unwrap();
            assert!(pending_at(&root));
            assert_eq!(disposition_pending(&root), disposition);
            fs::remove_file(root.join(name)).unwrap();
            assert!(!pending_at(&root));
        }
        assert!(!pending_at(&root));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn completion_never_cancels_the_ordinary_pending_fence() {
        let home = std::env::var_os("HOME").unwrap();
        let root = crate::test_temp::directory_under(Path::new(&home), "restore-fences").unwrap();
        let pending = root.join("restore-finalization.pending");
        let complete = root.join(crate::restore_records::closure::CLOSURE_MEMBER);
        fs::write(&pending, b"synthetic").unwrap();
        assert!(pending_at(&root));
        fs::write(&complete, b"synthetic").unwrap();
        assert!(pending_at(&root));
        fs::remove_file(pending).unwrap();
        assert!(pending_at(&root));
        fs::remove_file(complete).unwrap();
        assert!(!pending_at(&root));
        fs::remove_dir(root).unwrap();
    }
}

#[cfg(test)]
#[path = "restore_startup_guard_tests.rs"]
mod startup_guards;
