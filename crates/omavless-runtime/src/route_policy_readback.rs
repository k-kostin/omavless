// SPDX-License-Identifier: MIT
//! Read-only Linux route-policy witness for the pinned bundled Meta policy.
//! Only a bound snapshot of this policy can confirm managed route cleanup.

use nix::libc;
use nix::sys::socket::{
    AddressFamily, MsgFlags, NetlinkAddr, SockFlag, SockProtocol, SockType, bind, getsockname,
    recvfrom, sendto, setsockopt, socket, sockopt,
};
use nix::sys::time::{TimeVal, TimeValLike};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

const TABLE: u32 = 2022;
// Includes the IPv6 strict-route unreachable and Linux goto/nop rules, which
// have no Meta output interface or lookup table. The pinned bundled policy
// does not enable auto-redirect, per-interface selection, or port exclusion.
const PRIORITIES: std::ops::RangeInclusive<u32> = 9000..=9010;
const FRA_PRIORITY: u16 = 6;
const FRA_TABLE: u16 = 15;
const MESSAGE_HEADER: usize = 16;
const RECORD_HEADER: usize = 12;
const MAX_DATAGRAM_BYTES: usize = 64 * 1024;
const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;
const DUMPS: [(u8, u16, u16); 4] = [
    (libc::AF_INET as u8, libc::RTM_GETRULE, libc::RTM_NEWRULE),
    (libc::AF_INET6 as u8, libc::RTM_GETRULE, libc::RTM_NEWRULE),
    (libc::AF_INET as u8, libc::RTM_GETROUTE, libc::RTM_NEWROUTE),
    (libc::AF_INET6 as u8, libc::RTM_GETROUTE, libc::RTM_NEWROUTE),
];

pub(crate) struct Snapshot {
    namespace: (u64, u64),
    _namespace_pin: Option<File>,
    routes: [u8; 32],
    collides: bool,
}

impl Snapshot {
    pub(crate) fn read(deadline: Instant) -> Option<Self> {
        time_left(deadline)?;
        let namespace_pin = File::open("/proc/thread-self/ns/net").ok()?;
        let namespace = namespace_identity(&namespace_pin)?;
        let socket = socket(
            AddressFamily::Netlink,
            SockType::Raw,
            SockFlag::SOCK_CLOEXEC,
            SockProtocol::NetlinkRoute,
        )
        .ok()?;
        let fd = socket.as_raw_fd();
        bind(fd, &NetlinkAddr::new(0, 0)).ok()?;
        let port = getsockname::<NetlinkAddr>(fd).ok()?.pid();
        let kernel = NetlinkAddr::new(0, 0);
        let mut datagram = vec![0; MAX_DATAGRAM_BYTES];
        let mut remaining = MAX_SNAPSHOT_BYTES;
        let mut routes = Sha256::new();
        let mut collides = false;
        for (index, (family, request, response)) in DUMPS.into_iter().enumerate() {
            let sequence = index as u32 + 1;
            let mut query = [0; MESSAGE_HEADER + RECORD_HEADER];
            let len = query.len() as u32;
            query[..4].copy_from_slice(&len.to_ne_bytes());
            query[4..6].copy_from_slice(&request.to_ne_bytes());
            let flags = (libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16;
            query[6..8].copy_from_slice(&flags.to_ne_bytes());
            query[8..12].copy_from_slice(&sequence.to_ne_bytes());
            query[12..16].copy_from_slice(&port.to_ne_bytes());
            query[MESSAGE_HEADER] = family;
            setsockopt(&socket, sockopt::SendTimeout, &time_left(deadline)?).ok()?;
            if sendto(fd, &query, &kernel, MsgFlags::empty()).ok()? != query.len() {
                return None;
            }
            let mut dump = Dump::new(port, sequence, family, response);
            loop {
                setsockopt(&socket, sockopt::ReceiveTimeout, &time_left(deadline)?).ok()?;
                let (size, sender) = recvfrom::<NetlinkAddr>(fd, &mut datagram).ok()?;
                if sender != Some(kernel) || size == 0 || size >= datagram.len() {
                    return None;
                }
                remaining = remaining.checked_sub(size)?;
                if dump.ingest(&datagram[..size])? {
                    break;
                }
            }
            collides |= dump.collides;
            if response == libc::RTM_NEWROUTE {
                routes.update(dump.digest.finalize());
            }
        }
        let current_namespace = File::open("/proc/thread-self/ns/net").ok()?;
        if Instant::now() >= deadline || namespace_identity(&current_namespace)? != namespace {
            return None;
        }
        Some(Self {
            namespace,
            _namespace_pin: Some(namespace_pin),
            routes: routes.finalize().into(),
            collides,
        })
    }

    pub(crate) fn clean(self) -> Option<Self> {
        (!self.collides).then_some(self)
    }

    pub(crate) fn confirms_cleanup(&self, after: &Self) -> bool {
        !self.collides
            && !after.collides
            && self.namespace == after.namespace
            && self.routes == after.routes
    }

    #[cfg(test)]
    pub(crate) fn fixture(collides: bool) -> Self {
        Self {
            namespace: (1, 2),
            _namespace_pin: None,
            routes: [3; 32],
            collides,
        }
    }
}

fn namespace_identity(namespace: &File) -> Option<(u64, u64)> {
    let metadata = namespace.metadata().ok()?;
    Some((metadata.dev(), metadata.ino()))
}

fn time_left(deadline: Instant) -> Option<TimeVal> {
    let micros =
        i64::try_from(deadline.checked_duration_since(Instant::now())?.as_micros()).ok()?;
    (micros > 0).then(|| TimeVal::microseconds(micros))
}

struct Dump {
    port: u32,
    sequence: u32,
    family: u8,
    kind: u16,
    collides: bool,
    digest: Sha256,
}

impl Dump {
    fn new(port: u32, sequence: u32, family: u8, kind: u16) -> Self {
        Self {
            port,
            sequence,
            family,
            kind,
            collides: false,
            digest: Sha256::new(),
        }
    }

    fn ingest(&mut self, mut datagram: &[u8]) -> Option<bool> {
        while !datagram.is_empty() {
            let (header, _) = datagram.split_at_checked(MESSAGE_HEADER)?;
            let len = u32::from_ne_bytes(header[..4].try_into().ok()?) as usize;
            let kind = u16::from_ne_bytes(header[4..6].try_into().ok()?);
            let flags = u16::from_ne_bytes(header[6..8].try_into().ok()?);
            if flags != libc::NLM_F_MULTI as u16
                || header[8..12] != self.sequence.to_ne_bytes()
                || header[12..16] != self.port.to_ne_bytes()
            {
                return None;
            }
            let payload = datagram.get(MESSAGE_HEADER..len)?;
            datagram = datagram.get(len.checked_next_multiple_of(4)?..)?;
            if kind == libc::NLMSG_DONE as u16 {
                return (payload == [0; 4] && datagram.is_empty()).then_some(true);
            }
            if kind != self.kind || payload.first() != Some(&self.family) {
                return None;
            }
            self.collides |= occupied(payload, kind)?;
            if kind == libc::RTM_NEWROUTE {
                // Include every route in the baseline, including local routes
                // the kernel added for the TUN address. A changed foreign
                // route is a conservative refusal, never authority to fix it.
                self.digest.update((len as u32).to_ne_bytes());
                self.digest.update(payload);
            }
        }
        Some(false)
    }
}

fn occupied(payload: &[u8], kind: u16) -> Option<bool> {
    let mut attributes = payload.get(RECORD_HEADER..)?;
    let table = if kind == libc::RTM_NEWRULE {
        FRA_TABLE
    } else {
        libc::RTA_TABLE
    };
    let mut collides = false;
    while !attributes.is_empty() {
        let len = u16::from_ne_bytes(attributes.get(..2)?.try_into().ok()?) as usize;
        let key = u16::from_ne_bytes(attributes.get(2..4)?.try_into().ok()?);
        let value = attributes.get(4..len)?;
        attributes = attributes.get(len.checked_next_multiple_of(4)?..)?;
        let attribute = key & 0x3fff;
        if attribute == table {
            if attribute != key {
                return None;
            }
            collides |= u32::from_ne_bytes(value.try_into().ok()?) == TABLE;
        }
        if kind == libc::RTM_NEWRULE && attribute == FRA_PRIORITY {
            if attribute != key {
                return None;
            }
            collides |= PRIORITIES.contains(&u32::from_ne_bytes(value.try_into().ok()?));
        }
    }
    Some(collides)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u32 = 4321;

    fn message(kind: u16, flags: u16, payload: &[u8]) -> Vec<u8> {
        let len = (MESSAGE_HEADER + payload.len()) as u32;
        let mut result = Vec::new();
        result.extend(len.to_ne_bytes());
        result.extend(kind.to_ne_bytes());
        result.extend(flags.to_ne_bytes());
        result.extend(1u32.to_ne_bytes());
        result.extend(PORT.to_ne_bytes());
        result.extend(payload);
        result.resize(result.len().next_multiple_of(4), 0);
        result
    }

    fn rule(priority: u32, table: u32, action: u8) -> Vec<u8> {
        let mut payload = vec![10, 0, 0, 0, 0, 0, 0, action, 0, 0, 0, 0];
        for (key, value) in [(6u16, priority), (15, table)] {
            payload.extend(8u16.to_ne_bytes());
            payload.extend(key.to_ne_bytes());
            payload.extend(value.to_ne_bytes());
        }
        message(32, 2, &payload)
    }

    #[test]
    fn complete_dump_distinguishes_foreign_rules_table_collisions_and_strict_unreachable() {
        let done = message(3, 2, &[0; 4]);
        for (row, collision) in [
            (rule(5270, 52, 1), false),
            (rule(8999, 2022, 1), true),
            (rule(9000, 0, 7), true),
            (rule(9010, 0, 3), true),
            (rule(19999, 254, 1), false),
        ] {
            let mut dump = Dump::new(PORT, 1, 10, 32);
            assert_eq!(dump.ingest(&row), Some(false));
            assert_eq!(dump.ingest(&done), Some(true));
            assert_eq!(dump.collides, collision);
        }
    }

    #[test]
    fn interrupted_filtered_truncated_and_unsuccessful_terminal_dumps_are_unavailable() {
        let mut truncated = rule(5270, 52, 1);
        truncated.pop();
        let mut wrong_sequence = message(3, 2, &[0; 4]);
        wrong_sequence[8] ^= 0x80;
        let mut trailing = message(3, 2, &[0; 4]);
        trailing.extend(rule(5270, 52, 1));
        for data in [
            message(3, 0x12, &[0; 4]),
            message(3, 0x22, &[0; 4]),
            message(3, 2, &(-4i32).to_ne_bytes()),
            truncated,
            wrong_sequence,
            trailing,
        ] {
            let mut dump = Dump::new(PORT, 1, 10, 32);
            assert_eq!(dump.ingest(&data), None);
        }
        assert!(time_left(Instant::now()).is_none());
    }

    #[test]
    fn upgraded_strict_route_still_requires_all_four_complete_dumps() {
        // The upgraded core can omit the IPv6 unreachable rule on a kernel
        // without IPv6 support. A complete empty dump is valid evidence;
        // EAFNOSUPPORT from any dump is still an unavailable observation.
        for (family, _, kind) in DUMPS {
            let complete = message(libc::NLMSG_DONE as u16, 2, &[0; 4]);
            let unsupported = message(
                libc::NLMSG_DONE as u16,
                2,
                &(-libc::EAFNOSUPPORT).to_ne_bytes(),
            );
            let mut dump = Dump::new(PORT, 1, family, kind);
            assert_eq!(dump.ingest(&complete), Some(true));
            assert!(!dump.collides);
            let mut dump = Dump::new(PORT, 1, family, kind);
            assert_eq!(dump.ingest(&unsupported), None);
        }
        let mut ipv6 = Dump::new(PORT, 1, libc::AF_INET6 as u8, libc::RTM_NEWRULE);
        assert_eq!(
            ipv6.ingest(&rule(9000, 0, 7 /* FR_ACT_UNREACHABLE */)),
            Some(false)
        );
        assert!(ipv6.collides);
    }

    #[test]
    fn cleanup_requires_the_same_namespace_and_complete_route_inventory() {
        let before = Snapshot::fixture(false);
        assert!(before.confirms_cleanup(&Snapshot::fixture(false)));
        let mut after = Snapshot::fixture(false);
        after.routes[0] = 4;
        assert!(!before.confirms_cleanup(&after));
        after.routes = before.routes;
        after.namespace.1 += 1;
        assert!(!before.confirms_cleanup(&after));
        assert!(!before.confirms_cleanup(&Snapshot::fixture(true)));
        assert!(Snapshot::fixture(true).clean().is_none());
    }
}
