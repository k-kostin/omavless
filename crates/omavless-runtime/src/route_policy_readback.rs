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
const RTA_NH_ID: u16 = 30;
const RTA_NESTED_METRICS: u16 = libc::RTA_METRICS | (1 << 15);
const RTAX_CC_ALGO: u16 = 16;
const RTAX_FASTOPEN_NO_COOKIE: u16 = 17;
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
    routes: Vec<RouteRecord>,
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
        let mut routes = Vec::new();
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
            routes.extend(dump.routes);
        }
        routes.sort_unstable();
        let current_namespace = File::open("/proc/thread-self/ns/net").ok()?;
        if Instant::now() >= deadline || namespace_identity(&current_namespace)? != namespace {
            return None;
        }
        Some(Self {
            namespace,
            _namespace_pin: Some(namespace_pin),
            routes,
            collides,
        })
    }

    pub(crate) fn clean(self) -> Option<Self> {
        (!self.collides).then_some(self)
    }

    pub(crate) fn confirms_cleanup(&self, after: &Self, index: Option<u32>) -> bool {
        if self.collides || after.collides || self.namespace != after.namespace {
            return false;
        }
        let Some(index) = index else {
            // Startup can fail after spawning but before authenticating the
            // TUN. Without its index, no change can be proven foreign.
            return self.routes == after.routes;
        };
        // A pre-spawn reference to this index is ambiguous too. It may
        // refer to an older interface, not the Meta owned by this process.
        if self
            .routes
            .iter()
            .chain(&after.routes)
            .any(|row| row.interfaces.contains(&index))
        {
            return false;
        }
        // An independent nexthop ID can be rebound without rewriting the
        // route record. Without resolving it, retain the previous full
        // comparison boundary; its numeric value is not a foreign proof.
        if self
            .routes
            .iter()
            .chain(&after.routes)
            .any(|row| row.unresolved_nexthop)
        {
            return self.routes == after.routes;
        }
        // The qualified writer uses table 2022 and rules 9000..=9010;
        // kernel routes induced by its link are checked by interface.
        // Leave opaque or unqualified entries in the compared multiset.
        self.routes
            .iter()
            .filter(|row| !row.foreign_shape)
            .eq(after.routes.iter().filter(|row| !row.foreign_shape))
    }

    #[cfg(test)]
    pub(crate) fn fixture(collides: bool) -> Self {
        Self {
            namespace: (1, 2),
            _namespace_pin: None,
            routes: Vec::new(),
            collides,
        }
    }
}

#[cfg(test)]
impl Snapshot {
    pub(crate) fn foreign_dhcp_fixture(changed: bool) -> Self {
        tests::foreign_dhcp_snapshot(changed)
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
    routes: Vec<RouteRecord>,
}

impl Dump {
    fn new(port: u32, sequence: u32, family: u8, kind: u16) -> Self {
        Self {
            port,
            sequence,
            family,
            kind,
            collides: false,
            routes: Vec::new(),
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
            if kind == libc::RTM_NEWROUTE {
                let (route, collides) = RouteRecord::parse(payload)?;
                self.collides |= collides;
                self.routes.push(route);
            } else {
                self.collides |= rule_collides(payload)?;
            }
        }
        Some(false)
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct RouteRecord {
    digest: [u8; 32],
    interfaces: Vec<u32>,
    foreign_shape: bool,
    unresolved_nexthop: bool,
}

impl RouteRecord {
    fn parse(payload: &[u8]) -> Option<(Self, bool)> {
        let (header, mut attributes) = payload.split_at_checked(RECORD_HEADER)?;
        let mut digest = Sha256::new();
        digest.update(header);
        let mut foreign_shape = matches!(
            header[7],
            libc::RTN_UNICAST | libc::RTN_LOCAL | libc::RTN_BROADCAST
        );
        let mut interfaces = Vec::new();
        let mut direct_output = None;
        let mut has_multipath = false;
        let mut table = None;
        let mut unresolved_nexthop = false;
        let mut seen = std::collections::BTreeSet::new();
        while !attributes.is_empty() {
            let (key, value) = next_attribute(&mut attributes)?;
            let attribute = key & 0x3fff;
            if !seen.insert(attribute) {
                return None;
            }
            if attribute != key && key != RTA_NESTED_METRICS {
                match attribute {
                    libc::RTA_TABLE
                    | libc::RTA_OIF
                    | libc::RTA_IIF
                    | libc::RTA_MULTIPATH
                    | RTA_NH_ID => {
                        return None;
                    }
                    _ => foreign_shape = false,
                }
            }
            if attribute == libc::RTA_PAD && key == attribute {
                if !value.is_empty() {
                    return None;
                }
                continue;
            }
            digest.update(key.to_ne_bytes());
            digest.update((value.len() as u16).to_ne_bytes());
            match key {
                libc::RTA_TABLE => table = Some(u32::from_ne_bytes(value.try_into().ok()?)),
                libc::RTA_IIF => interfaces.push(interface_index(value)?),
                libc::RTA_OIF => {
                    let index = interface_index(value)?;
                    interfaces.push(index);
                    direct_output = Some(index);
                }
                libc::RTA_MULTIPATH => {
                    has_multipath = true;
                    let (plain, indirect) =
                        parse_multipath(value, header[0], &mut interfaces, &mut digest)?;
                    foreign_shape &= plain;
                    unresolved_nexthop |= indirect;
                    continue;
                }
                libc::RTA_METRICS | RTA_NESTED_METRICS => {
                    foreign_shape &= parse_metrics(value, &mut digest)?;
                    continue;
                }
                libc::RTA_CACHEINFO => {
                    let raw: &[u8; 32] = value.try_into().ok()?;
                    // rtnl_put_cacheinfo reports refcount, time since last use,
                    // time remaining, and packets/uses as observation-time
                    // counters. Keep rta_error and the remaining ABI fields.
                    digest.update([0u8; 12]);
                    digest.update(&raw[12..16]);
                    digest.update([0u8; 4]);
                    digest.update(&raw[20..]);
                    continue;
                }
                libc::RTA_EXPIRES => {
                    let _: &[u8; 4] = value.try_into().ok()?;
                    digest.update([0; 4]);
                    continue;
                }
                libc::RTA_DST | libc::RTA_SRC | libc::RTA_GATEWAY | libc::RTA_PREFSRC => {
                    if !route_address(header[0], value) {
                        return None;
                    }
                }
                libc::RTA_PRIORITY | libc::RTA_FLOW | libc::RTA_MARK => {
                    let _: &[u8; 4] = value.try_into().ok()?;
                }
                libc::RTA_PREF => {
                    let _: &[u8; 1] = value.try_into().ok()?;
                }
                RTA_NH_ID => {
                    nexthop_id(value)?;
                    unresolved_nexthop = true;
                    foreign_shape = false;
                }
                // Opaque attributes, including independent nexthop objects
                // and encapsulation, never establish a foreign output proof.
                _ => foreign_shape = false,
            }
            digest.update(value);
        }
        let table = effective_table(header[4], table)?;
        let foreign_shape = foreign_shape && (direct_output.is_some() ^ has_multipath);
        Some((
            Self {
                digest: digest.finalize().into(),
                interfaces,
                foreign_shape,
                unresolved_nexthop,
            },
            table == TABLE,
        ))
    }
}

fn next_attribute<'a>(attributes: &mut &'a [u8]) -> Option<(u16, &'a [u8])> {
    let len = u16::from_ne_bytes(attributes.get(..2)?.try_into().ok()?) as usize;
    let key = u16::from_ne_bytes(attributes.get(2..4)?.try_into().ok()?);
    let value = attributes.get(4..len)?;
    *attributes = attributes.get(len.checked_next_multiple_of(4)?..)?;
    Some((key, value))
}

fn interface_index(bytes: &[u8]) -> Option<u32> {
    let index = i32::from_ne_bytes(bytes.try_into().ok()?);
    (index > 0).then_some(index as u32)
}

fn route_address(family: u8, value: &[u8]) -> bool {
    matches!(
        (i32::from(family), value.len()),
        (libc::AF_INET, 4) | (libc::AF_INET6, 16)
    )
}

fn nexthop_id(bytes: &[u8]) -> Option<u32> {
    let id = u32::from_ne_bytes(bytes.try_into().ok()?);
    (id != 0).then_some(id)
}

fn parse_metrics(mut value: &[u8], digest: &mut Sha256) -> Option<bool> {
    let mut known = true;
    let mut seen = std::collections::BTreeSet::new();
    while !value.is_empty() {
        let (key, data) = next_attribute(&mut value)?;
        if !seen.insert(key & 0x3fff) {
            return None;
        }
        match key {
            RTAX_CC_ALGO => {
                let name = data.strip_suffix(&[0])?;
                if name.is_empty() || name.len() >= 16 || name.contains(&0) {
                    return None;
                }
            }
            1..=RTAX_FASTOPEN_NO_COOKIE => {
                let _: &[u8; 4] = data.try_into().ok()?;
            }
            // RTAX is its own attribute namespace. Unfamiliar types cannot
            // qualify a foreign path, and their bytes remain protected.
            _ => known = false,
        }
        digest.update(key.to_ne_bytes());
        digest.update((data.len() as u16).to_ne_bytes());
        digest.update(data);
    }
    Some(known)
}

fn parse_multipath(
    mut value: &[u8],
    family: u8,
    interfaces: &mut Vec<u32>,
    digest: &mut Sha256,
) -> Option<(bool, bool)> {
    if value.is_empty() {
        return None;
    }
    let mut plain = true;
    let mut indirect = false;
    while !value.is_empty() {
        let header = value.get(..8)?; // struct rtnexthop
        let len = u16::from_ne_bytes(header[..2].try_into().ok()?) as usize;
        let mut attributes = value.get(8..len)?;
        value = value.get(len.checked_next_multiple_of(4)?..)?;
        interfaces.push(interface_index(&header[4..8])?);
        // Keep hop order, weights and flags. Ignore only validated alignment.
        digest.update(header);
        let mut seen = std::collections::BTreeSet::new();
        while !attributes.is_empty() {
            let (key, data) = next_attribute(&mut attributes)?;
            let attribute = key & 0x3fff;
            if !seen.insert(attribute) {
                return None;
            }
            if matches!(attribute, libc::RTA_IIF | libc::RTA_OIF | RTA_NH_ID) && key != attribute {
                return None;
            }
            match key {
                libc::RTA_GATEWAY if route_address(family, data) => {}
                libc::RTA_GATEWAY => return None,
                libc::RTA_IIF | libc::RTA_OIF => {
                    interfaces.push(interface_index(data)?);
                    plain = false;
                }
                RTA_NH_ID => {
                    nexthop_id(data)?;
                    indirect = true;
                    plain = false;
                }
                // Opaque hop attributes do not prove a foreign-only path.
                _ => plain = false,
            }
            digest.update(key.to_ne_bytes());
            digest.update((data.len() as u16).to_ne_bytes());
            digest.update(data);
        }
    }
    Some((plain, indirect))
}

fn effective_table(short: u8, extended: Option<u32>) -> Option<u32> {
    // When the header cannot represent the table, Linux may use the
    // UNSPEC/COMPAT marker and place the number in the extended attribute.
    const RT_TABLE_COMPAT: u8 = 252;
    if extended
        .is_some_and(|table| short != 0 && short != RT_TABLE_COMPAT && u32::from(short) != table)
    {
        return None;
    }
    Some(extended.unwrap_or(u32::from(short)))
}

fn rule_collides(payload: &[u8]) -> Option<bool> {
    let (header, mut attributes) = payload.split_at_checked(RECORD_HEADER)?;
    let mut table = None;
    let mut priority = None;
    while !attributes.is_empty() {
        let (key, value) = next_attribute(&mut attributes)?;
        let slot = match key & 0x3fff {
            FRA_TABLE => &mut table,
            FRA_PRIORITY => &mut priority,
            _ => continue,
        };
        if key != key & 0x3fff || slot.is_some() {
            return None;
        }
        *slot = Some(u32::from_ne_bytes(value.try_into().ok()?));
    }
    Some(
        effective_table(header[4], table)? == TABLE
            || priority.is_some_and(|priority| PRIORITIES.contains(&priority)),
    )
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

    fn route_payload(family: u8, protocol: u8, attributes: &[(u16, &[u8])]) -> Vec<u8> {
        let mut result = vec![family, 0, 0, 0, 254, protocol, 0, 1, 0, 0, 0, 0];
        for &(name, value) in attributes {
            let len = (4 + value.len()) as u16;
            result.extend(len.to_ne_bytes());
            result.extend(name.to_ne_bytes());
            result.extend(value);
            result.resize(result.len().next_multiple_of(4), 0);
        }
        result
    }

    fn from_route_records(ipv4: &[Vec<u8>], ipv6: &[Vec<u8>]) -> Snapshot {
        let mut result = Snapshot::fixture(false);
        for (index, (family, _, kind)) in DUMPS.into_iter().enumerate() {
            let sequence = index as u32 + 1;
            let mut dump = Dump::new(PORT, sequence, family, kind);
            let records = match (kind, family as i32) {
                (libc::RTM_NEWROUTE, libc::AF_INET) => ipv4,
                (libc::RTM_NEWROUTE, libc::AF_INET6) => ipv6,
                _ => &[],
            };
            for row in records {
                let mut wire = message(kind, libc::NLM_F_MULTI as u16, row);
                wire[8..12].copy_from_slice(&sequence.to_ne_bytes());
                assert_eq!(dump.ingest(&wire), Some(false));
            }
            let mut done = message(libc::NLMSG_DONE as u16, libc::NLM_F_MULTI as u16, &[0; 4]);
            done[8..12].copy_from_slice(&sequence.to_ne_bytes());
            assert_eq!(dump.ingest(&done), Some(true));
            result.collides |= dump.collides;
            result.routes.extend(dump.routes);
        }
        result.routes.sort_unstable();
        result
    }

    fn v6_ra_route(output: u32, remaining_ticks: i32) -> Vec<u8> {
        let mut cache_info = [0; 32];
        cache_info[8..12].copy_from_slice(&remaining_ticks.to_ne_bytes());
        route_payload(
            libc::AF_INET6 as u8,
            9, // RTPROT_RA
            &[
                (libc::RTA_OIF, &output.to_ne_bytes()),
                (libc::RTA_CACHEINFO, &cache_info),
                (libc::RTA_PREF, &[0]),
            ],
        )
    }

    fn foreign_dhcp_route(changed: bool) -> Vec<u8> {
        let (output, gateway) = if changed {
            (4u32, [192, 0, 2, 254])
        } else {
            (3u32, [192, 0, 2, 1])
        };
        route_payload(
            libc::AF_INET as u8,
            16, // RTPROT_DHCP
            &[
                (libc::RTA_OIF, &output.to_ne_bytes()),
                (libc::RTA_GATEWAY, &gateway),
            ],
        )
    }

    pub(super) fn foreign_dhcp_snapshot(changed: bool) -> Snapshot {
        from_route_records(&[foreign_dhcp_route(changed)], &[])
    }

    #[test]
    fn route_witness_accepts_volatile_expiry_and_alignment_without_losing_route_fields() {
        let before = from_route_records(&[], &[v6_ra_route(3, 900)]);
        let mut changed = v6_ra_route(3, 880);
        *changed.last_mut().unwrap() = 0xff; // Alignment after the one-byte RTA_PREF.
        let after = from_route_records(&[], &[changed]);
        assert!(before.confirms_cleanup(&after, None));
    }

    #[test]
    fn route_witness_accepts_dispatch_order_of_the_same_route_records() {
        let one = v6_ra_route(3, 900);
        let two = v6_ra_route(4, 880);
        let before = from_route_records(&[], &[one.clone(), two.clone()]);
        let after = from_route_records(&[], &[two, one]);
        assert!(before.confirms_cleanup(&after, None));
    }

    fn hop(index: u32) -> Vec<u8> {
        let mut hop = vec![8, 0, 0, 0];
        hop.extend(index.to_ne_bytes());
        hop
    }

    #[test]
    fn scoped_cleanup_rejects_residual_routes_by_table_and_interface() {
        let before = Snapshot::fixture(false);
        let direct = route_payload(
            libc::AF_INET as u8,
            2,
            &[(libc::RTA_OIF, &7u32.to_ne_bytes())],
        );
        let mut multipath = hop(8);
        multipath.extend(hop(7));
        let multi = route_payload(libc::AF_INET as u8, 2, &[(libc::RTA_MULTIPATH, &multipath)]);
        let input = route_payload(
            libc::AF_INET as u8,
            2,
            &[
                (libc::RTA_OIF, &8u32.to_ne_bytes()),
                (libc::RTA_IIF, &7u32.to_ne_bytes()),
            ],
        );
        let mut table = route_payload(
            libc::AF_INET as u8,
            2,
            &[
                (libc::RTA_TABLE, &TABLE.to_ne_bytes()),
                (libc::RTA_OIF, &8u32.to_ne_bytes()),
            ],
        );
        table[4] = 252; // Extended table encoding.
        for row in [direct, multi, input, table] {
            let after = from_route_records(&[row], &[]);
            assert!(!before.confirms_cleanup(&after, Some(7)));
            assert!(!after.confirms_cleanup(&after, Some(7)));
        }
    }

    #[test]
    fn indirect_nexthop_keeps_full_route_comparison_even_if_its_id_is_unchanged() {
        let opaque = route_payload(libc::AF_INET as u8, 2, &[(RTA_NH_ID, &17u32.to_ne_bytes())]);
        let before = from_route_records(&[opaque.clone(), foreign_dhcp_route(false)], &[]);
        let changed = from_route_records(&[opaque, foreign_dhcp_route(true)], &[]);
        assert!(!before.confirms_cleanup(&changed, Some(7)));
        assert!(before.confirms_cleanup(&before, Some(7)));
        let missing = foreign_dhcp_snapshot(false);
        assert!(!before.confirms_cleanup(&missing, Some(7)));
        assert!(!missing.confirms_cleanup(&before, Some(7)));
    }

    #[test]
    fn scoped_cleanup_keeps_unknown_fields_and_protected_routes_in_the_baseline() {
        let opaque = |value| {
            route_payload(
                libc::AF_INET as u8,
                2,
                &[(libc::RTA_OIF, &8u32.to_ne_bytes()), (450, &[value])],
            )
        };
        let before = from_route_records(&[opaque(1), foreign_dhcp_route(false)], &[]);
        let stable = from_route_records(&[opaque(1), foreign_dhcp_route(true)], &[]);
        assert!(before.confirms_cleanup(&stable, Some(7)));
        assert!(!before.confirms_cleanup(&stable, None));
        let changed = from_route_records(&[opaque(2), foreign_dhcp_route(true)], &[]);
        assert!(!before.confirms_cleanup(&changed, Some(7)));
        let missing = foreign_dhcp_snapshot(true);
        assert!(!before.confirms_cleanup(&missing, Some(7)));
        assert!(!missing.confirms_cleanup(&before, Some(7)));
    }

    #[test]
    fn cache_counters_do_not_change_a_route_with_ordinary_metrics() {
        let route = |counters: [u32; 4], metric_type: u16, mtu: u32| {
            let mut cache = [0; 32];
            for (offset, count) in [0, 4, 8, 16].into_iter().zip(counters) {
                cache[offset..offset + 4].copy_from_slice(&count.to_ne_bytes());
            }
            let mut metrics = Vec::new();
            metrics.extend(8u16.to_ne_bytes());
            metrics.extend(metric_type.to_ne_bytes());
            metrics.extend(mtu.to_ne_bytes());
            route_payload(
                libc::AF_INET6 as u8,
                9, // RTPROT_RA
                &[
                    (libc::RTA_OIF, &8u32.to_ne_bytes()),
                    (libc::RTA_CACHEINFO, &cache),
                    (RTA_NESTED_METRICS, &metrics),
                ],
            )
        };
        let a = [1, 200, 300, 4];
        let b = [2, 220, 280, 5];
        let mtu = 2; // RTAX_MTU
        let before = from_route_records(&[], &[route(a, mtu, 1400)]);
        let counters = from_route_records(&[], &[route(b, mtu, 1400)]);
        assert!(before.confirms_cleanup(&counters, None));
        let changed_mtu = from_route_records(&[], &[route(b, mtu, 1500)]);
        assert!(!before.confirms_cleanup(&changed_mtu, None));
        assert!(before.confirms_cleanup(&changed_mtu, Some(7)));
        let unknown_before = from_route_records(&[], &[route(a, 222, 1400)]);
        let unknown_counters = from_route_records(&[], &[route(b, 222, 1400)]);
        assert!(unknown_before.confirms_cleanup(&unknown_counters, Some(7)));
        let unknown_change = from_route_records(&[], &[route(b, 222, 1500)]);
        assert!(!unknown_before.confirms_cleanup(&unknown_change, Some(7)));
    }

    #[test]
    fn canonical_route_comparison_preserves_significant_cache_fields_and_hop_order() {
        let initial_cache = v6_ra_route(3, 900);
        let mut altered_cache = v6_ra_route(3, 880);
        // RTA_CACHEINFO starts after the route header, OIF and NLA header.
        // rta_error is immediately after rta_expires and remains significant.
        altered_cache[12 + 8 + 4 + 12] = 1;
        let before = from_route_records(&[], &[initial_cache]);
        let after = from_route_records(&[], &[altered_cache]);
        assert!(!before.confirms_cleanup(&after, None));

        let route = |first, second| {
            let mut paths = hop(first);
            paths.extend(hop(second));
            route_payload(libc::AF_INET as u8, 2, &[(libc::RTA_MULTIPATH, &paths)])
        };
        let before = from_route_records(&[route(3, 4)], &[]);
        let after = from_route_records(&[route(4, 3)], &[]);
        assert!(!before.confirms_cleanup(&after, None));
    }

    #[test]
    fn malformed_or_ambiguous_routes_and_reserved_tableless_rules_cannot_look_clean() {
        let v4 = libc::AF_INET as u8;
        let mut tableless = rule(9000, 0, 7);
        tableless.truncate(tableless.len() - 8);
        let len = tableless.len() as u32;
        tableless[..4].copy_from_slice(&len.to_ne_bytes());
        let mut rules = Dump::new(PORT, 1, libc::AF_INET6 as u8, libc::RTM_NEWRULE);
        assert_eq!(rules.ingest(&tableless), Some(false));
        assert!(rules.collides);
        for row in [
            route_payload(v4, 2, &[(libc::RTA_OIF, &[7])]),
            route_payload(
                v4,
                2,
                &[
                    (libc::RTA_OIF, &7u32.to_ne_bytes()),
                    (libc::RTA_OIF, &8u32.to_ne_bytes()),
                ],
            ),
            route_payload(v4, 2, &[(libc::RTA_TABLE, &TABLE.to_ne_bytes())]),
            route_payload(v4, 2, &[(RTA_NH_ID, &[0; 4])]),
            route_payload(v4, 2, &[(libc::RTA_MULTIPATH, &[10, 0, 0, 0, 7, 0, 0, 0])]),
        ] {
            let mut dump = Dump::new(PORT, 1, v4, libc::RTM_NEWROUTE);
            assert_eq!(dump.ingest(&message(libc::RTM_NEWROUTE, 2, &row)), None);
        }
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
        assert!(before.confirms_cleanup(&Snapshot::fixture(false), None));
        let changed = from_route_records(&[], &[v6_ra_route(3, 900)]);
        assert!(!before.confirms_cleanup(&changed, None));
        let mut after = Snapshot::fixture(false);
        after.namespace.1 += 1;
        assert!(!before.confirms_cleanup(&after, Some(7)));
        assert!(!before.confirms_cleanup(&Snapshot::fixture(true), Some(7)));
        assert!(Snapshot::fixture(true).clean().is_none());
    }
}
