//! Single serialized fixed-purpose root listener. No client-selected targets.
use crate::{
    admission::RootContext,
    diagnostic::{Refusal, report},
    journal::Journal,
    transaction::{Lease, Outcome},
};
use omavless_dns_channel::{Error as ChannelError, Response, Session};
use omavless_dns_resolved::ManagedResolved;
use omavless_dns_retention::Retention;
use omavless_dns_tun::HeldTun;
use std::{
    fmt,
    time::{Duration, Instant},
};

pub(crate) fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    AdmissionRefused,
    Unavailable,
    RecoveryRequired,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AdmissionRefused => "DNS broker admission was refused.",
            Self::Unavailable => "DNS broker is unavailable.",
            Self::RecoveryRequired => "DNS broker state requires administrator recovery.",
        })
    }
}
impl std::error::Error for Error {}

/// Only valid in the fixed admitted root service. Not wired to current runtime
/// or package installation. Unexpected pending state is never automatically reset.
pub fn serve() -> Result<(), Error> {
    let context = RootContext::admit().map_err(|_| Error::AdmissionRefused)?;
    let mut journal = Journal::open_root().map_err(|_| Error::RecoveryRequired)?;
    if journal.requires_recovery() || journal.phase().is_some() {
        return Err(Error::RecoveryRequired);
    }
    let until = deadline();
    context
        .set_deadline(until)
        .map_err(|_| Error::Unavailable)?;
    fresh_retention(&context, until)?;
    let listener = crate::access::bind_idle(&context, || {
        if journal.requires_recovery() || journal.phase().is_some() {
            return Err(crate::access::Error);
        }
        fresh_retention(&context, until)
            .map(|_| ())
            .map_err(|_| crate::access::Error)
    })
    .map_err(|_| Error::Unavailable)?;
    let access =
        crate::access::SocketAccess::grant(&context).map_err(|_| Error::AdmissionRefused)?;
    context.notify_ready().map_err(|_| Error::Unavailable)?;
    loop {
        let mut session = next_session(
            &context,
            || access.recheck().map_err(|_| Error::AdmissionRefused),
            || listener.accept(),
        )?;
        let proof = match session.receive_acquire().and_then(|fd| {
            fd.try_clone_to_owned()
                .map_err(|_| ChannelError::InvalidDescriptor)
        }) {
            Ok(proof) => proof,
            Err(error) => {
                report(Refusal::Channel(error));
                continue;
            }
        };
        let until = deadline();
        context
            .set_deadline(until)
            .map_err(|_| Error::Unavailable)?;
        // Kernel admission is mandatory even for an enrolled same-user process.
        let held = match HeldTun::admit(proof) {
            Ok(held) => held,
            Err(error) => {
                report(Refusal::Tun(error));
                let _ = session.reply(Response::Rejected);
                continue;
            }
        };
        let index = held.interface_index();
        let resolved = match ManagedResolved::from_admitted_parts_with_deadline(
            context.connection().clone(),
            context.resolved_owner().to_owned(),
            held,
            until,
        ) {
            Ok(resolved) => resolved,
            Err(error) => {
                report(Refusal::Resolved(error));
                let _ = session.reply(Response::Rejected);
                continue;
            }
        };
        let retention = fresh_retention(&context, until)?;
        let proof = session
            .proof()
            .ok_or(Error::Unavailable)?
            .try_clone_to_owned()
            .map_err(|_| Error::Unavailable)?;
        if session.reply(Response::Applying).is_err() {
            continue;
        }
        let mut lease = Lease::new(&context, &mut journal, resolved, retention, proof, index);
        match lease.apply() {
            Outcome::Refused | Outcome::Clean => {
                let _ = session.reply(Response::Rejected);
            }
            Outcome::RecoveryRequired => {
                let _ = session.reply(Response::RecoveryRequired);
                return Err(Error::RecoveryRequired);
            }
            Outcome::Ready => {
                // Loss here does not mean DNS cleanup. All our writes are joined;
                // run the same owned-object cleanup before releasing retention.
                let explicit = if session.reply(Response::Ready).is_ok() {
                    match wait_release(&mut session, &mut lease) {
                        Some(explicit) => explicit,
                        None => {
                            let _ = session.reply(Response::RecoveryRequired);
                            return Err(Error::RecoveryRequired);
                        }
                    }
                } else {
                    false
                };
                if explicit {
                    let _ = session.reply(Response::Releasing);
                }
                if lease.release() != Outcome::Clean {
                    let _ = session.reply(Response::RecoveryRequired);
                    return Err(Error::RecoveryRequired);
                }
                if explicit {
                    let _ = session.reply(Response::Released);
                }
            }
        }
    }
}

// Called only after startup's empty admission, a prewrite refusal, or verified
// Clean. Accept owns an Idle session with no userspace proof. Rights may already
// be queued in the kernel; receive_acquire must stay after this authority gate.
// An observed error returns through serve's ?, terminating the original context.
pub(crate) fn next_session(
    context: &RootContext,
    mut recheck_access: impl FnMut() -> Result<(), Error>,
    mut accept: impl FnMut() -> Result<Session, ChannelError>,
) -> Result<Session, Error> {
    loop {
        recheck_access()?;
        let session = match accept() {
            Ok(session) => session,
            Err(ChannelError::Timeout | ChannelError::PeerRejected) => continue,
            Err(_) => return Err(Error::Unavailable),
        };
        context
            .set_deadline(Instant::now() + Duration::from_secs(5))
            .map_err(|_| Error::Unavailable)?;
        context.recheck().map_err(|error| {
            report(Refusal::Authority(error));
            Error::RecoveryRequired
        })?;
        return Ok(session);
    }
}

fn wait_release(session: &mut Session, lease: &mut Lease<'_>) -> Option<bool> {
    loop {
        if !lease.check_active() {
            return None;
        }
        match session.receive_release() {
            Ok(()) => return Some(true),
            Err(ChannelError::Idle) => continue,
            Err(_) => return Some(false),
        }
    }
}

fn fresh_retention(context: &RootContext, until: Instant) -> Result<Retention, Error> {
    let mut retention = Retention::from_admitted_parts_with_deadline(
        context.connection().clone(),
        context.manager_owner(),
        context.duplicate_notify().map_err(|_| Error::Unavailable)?,
        until,
    )
    .map_err(|_| Error::RecoveryRequired)?;
    retention
        .verify_fresh()
        .map_err(|_| Error::RecoveryRequired)?;
    Ok(retention)
}
