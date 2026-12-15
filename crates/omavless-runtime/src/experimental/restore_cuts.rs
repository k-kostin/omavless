// SPDX-License-Identifier: MIT
pub(crate) fn lose_new_complete_at_history_synced_from_private_input(
    input: impl Read,
) -> Result<(), Error> {
    if !crate::product_scope::restore_enabled() {
        return Err(Error::Disabled);
    }
    if !history_synced_loss_witness_channel_admitted() {
        return Err(Error::RecoveryRefused);
    }
    cut_complete_from_private_input(input, CompleteCutEntry::HistorySyncedLoss)
        .and(Err(Error::RecoveryRefused)) // no living return can report completion
}

fn history_synced_loss_witness_channel_admitted() -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let stderr = std::io::stderr();
    let Ok(metadata) = nix::sys::stat::fstat(&stderr) else {
        return false;
    };
    if nix::sys::stat::SFlag::from_bits_truncate(metadata.st_mode) != nix::sys::stat::SFlag::S_IFIFO
    {
        return false;
    }
    let Ok(flags) = nix::fcntl::fcntl(&stderr, nix::fcntl::FcntlArg::F_GETFL) else {
        return false;
    };
    if !nix::fcntl::OFlag::from_bits_truncate(flags).contains(nix::fcntl::OFlag::O_NONBLOCK) {
        return false;
    }
    let mut channels = [PollFd::new(&stderr, PollFlags::OUT)];
    matches!(
        poll(
            &mut channels,
            Some(&Timespec {
                tv_sec: 0,
                tv_nsec: 0
            })
        ),
        Ok(1)
    ) && channels[0].revents() == PollFlags::OUT
}

pub(crate) fn history_synced_loss_arguments_admitted(arguments: &[OsString]) -> bool {
    arguments
        == [
            "developer",
            "lose-new-complete-at-history-synced",
            "--confirm-private-history-synced-process-loss",
        ]
}

pub(crate) fn closure_cut_arguments_admitted(arguments: &[OsString]) -> bool {
    arguments
        == [
            "developer",
            "cut-new-complete-after-closure",
            "--confirm-private-closure-cut",
        ]
}

pub(crate) fn history_closure_cut_arguments_admitted(arguments: &[OsString]) -> bool {
    arguments
        == [
            "developer",
            "cut-new-complete-after-closure-with-history",
            "--confirm-private-history-closure-cut",
        ]
}

pub(crate) fn history_complete_only_cut_arguments_admitted(arguments: &[OsString]) -> bool {
    arguments
        == [
            "developer",
            "cut-new-complete-only-with-history",
            "--confirm-private-history-complete-only-cut",
        ]
}

enum CompleteCutEntry {
    EmptyHistory,
    ClosureWithPrior,
    CompleteOnlyWithPrior,
    HistorySyncedLoss,
}

/// A separate fresh stopped-owner process, not daemon IPC or ordinary recovery.
/// No caller step, no automatic Start, no successful availability claim.
pub(crate) fn cut_new_complete_after_closure_from_private_input(
    input: impl Read,
) -> Result<(), Error> {
    cut_complete_from_private_input(input, CompleteCutEntry::EmptyHistory)
}

pub(crate) fn cut_new_complete_after_closure_with_history_from_private_input(
    input: impl Read,
) -> Result<(), Error> {
    cut_complete_from_private_input(input, CompleteCutEntry::ClosureWithPrior)
}

pub(crate) fn cut_new_complete_only_with_history_from_private_input(
    input: impl Read,
) -> Result<(), Error> {
    cut_complete_from_private_input(input, CompleteCutEntry::CompleteOnlyWithPrior)
}

fn cut_complete_from_private_input(input: impl Read, entry: CompleteCutEntry) -> Result<(), Error> {
    if !crate::product_scope::restore_enabled() {
        return Err(Error::Disabled);
    }
    let request = parse(input)?;
    let uid = Uid::current();
    if uid.is_root() || uid != Uid::effective() {
        return Err(Error::RecoveryRefused);
    }
    let runtime = RuntimePaths::current().map_err(|_| Error::RecoveryRefused)?;
    let paths = CutoverPaths::current(uid.as_raw()).map_err(|_| Error::RecoveryRefused)?;
    let desired = DesiredPaths::current().map_err(|_| Error::RecoveryRefused)?;
    let host = NativeHostPaths::current(&runtime.directory).map_err(|_| Error::RecoveryRefused)?;
    let recovery = FreshRecovery::reserve().map_err(|_| Error::RecoveryRefused)?;
    let result = match entry {
        CompleteCutEntry::EmptyHistory => recovery.cut_new_complete_after_closure(
            Path::new(request.archive.0.as_str()),
            request.passphrase.0.as_bytes(),
            paths,
            desired,
            host,
            uid.as_raw(),
        ),
        CompleteCutEntry::ClosureWithPrior => recovery.cut_new_complete_after_closure_with_history(
            Path::new(request.archive.0.as_str()),
            request.passphrase.0.as_bytes(),
            paths,
            desired,
            host,
            uid.as_raw(),
        ),
        CompleteCutEntry::CompleteOnlyWithPrior => recovery.cut_new_complete_only_with_history(
            Path::new(request.archive.0.as_str()),
            request.passphrase.0.as_bytes(),
            paths,
            desired,
            host,
            uid.as_raw(),
        ),
        CompleteCutEntry::HistorySyncedLoss => recovery.lose_new_complete_at_history_synced(
            Path::new(request.archive.0.as_str()),
            request.passphrase.0.as_bytes(),
            paths,
            desired,
            host,
            uid.as_raw(),
        ),
    };
    result.map_err(|_| Error::RecoveryRefused)
}
