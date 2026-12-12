// SPDX-License-Identifier: MIT

//! Bounded, in-memory classification of our child's stdout/stderr. Raw lines
//! never leave this module: no journal, file, IPC text, or credential redaction
//! by regex. Counts are hints from log text, NOT connection or health verdicts.

use serde::Serialize;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_LINE: usize = 4096;
const DRAIN_READS: usize = 16;
const IDLE: Duration = Duration::from_millis(10);
const HINT_CAPACITY: usize = 24;

#[derive(Clone, Copy)]
enum Counter {
    Dns,
    Tls,
    Timeout,
    Connection,
    OtherWarning,
    Oversized,
    TunSetup,
    FirewallSetup,
    SetupPermission,
}

impl Counter {
    fn token(self) -> &'static str {
        match self {
            Self::Dns => "dns",
            Self::Tls => "tls",
            Self::Timeout => "timeout",
            Self::Connection => "connection",
            Self::OtherWarning => "other",
            Self::Oversized => "oversized",
            Self::TunSetup => "tun_setup",
            Self::FirewallSetup => "firewall_setup",
            Self::SetupPermission => "setup_permission",
        }
    }
}

#[derive(Clone, Copy)]
struct Hint {
    sequence: u32,
    category: Counter,
}

struct HintRing {
    values: [Option<Hint>; HINT_CAPACITY],
    next: usize,
    count: usize,
    sequence: u32,
}

impl Default for HintRing {
    fn default() -> Self {
        Self {
            values: [None; HINT_CAPACITY],
            next: 0,
            count: 0,
            sequence: 0,
        }
    }
}

impl HintRing {
    fn push(&mut self, category: Counter) {
        if self.sequence == u32::MAX {
            self.values = [None; HINT_CAPACITY];
            self.next = 0;
            self.count = 0;
            self.sequence = 0;
        }
        self.sequence = self.sequence.saturating_add(1);
        self.values[self.next] = Some(Hint {
            sequence: self.sequence,
            category,
        });
        self.next = (self.next + 1) % HINT_CAPACITY;
        self.count = (self.count + 1).min(HINT_CAPACITY);
    }

    fn ordered(&self) -> Vec<Hint> {
        let start = (self.next + HINT_CAPACITY - self.count) % HINT_CAPACITY;
        (0..self.count)
            .filter_map(|offset| self.values[(start + offset) % HINT_CAPACITY])
            .collect()
    }
}

#[derive(Default)]
struct Counts {
    values: [AtomicU32; 9],
    hints: Mutex<HintRing>,
    read_failed: AtomicBool,
    finished: AtomicBool,
    incomplete: AtomicBool,
}

impl Counts {
    fn increment(&self, counter: Counter) {
        let _ =
            self.values[counter as usize].fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
                Some(v.saturating_add(1))
            });
    }

    fn record_hint(&self, category: Counter) {
        if let Ok(mut hints) = self.hints.lock() {
            hints.push(category);
        } else {
            self.incomplete.store(true, Ordering::Relaxed);
        }
    }
}

/// Fixed classifications of recent warning/error lines. No raw text, host,
/// URI, profile, timestamp, or destination survives the collector.
pub struct CoreLogHints {
    hints: Vec<Hint>,
    incomplete: bool,
}

impl CoreLogHints {
    pub(crate) fn projection(value: Option<Self>) -> serde_json::Value {
        use serde_json::json;
        json!({
            "schemaVersion":1,
            "scope":"latest_owned_core_log_categories",
            "availability":if value.is_some() {"observed"} else {"unavailable"},
            "items":value.as_ref().map(|v| v.hints.iter().map(|hint| {
                json!({"sequence":hint.sequence,"category":hint.category.token()})
            }).collect::<Vec<_>>()),
            "incomplete":value.map(|v| v.incomplete),
            "interpretation":"log_hints_not_health",
        })
    }
}

/// Copyable only as fixed public categories/counts, with no raw log storage.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreDiagnostics {
    scope: &'static str,
    dns_errors: u32,
    tls_errors: u32,
    timeout_errors: u32,
    connection_errors: u32,
    other_warnings: u32,
    oversized_lines: u32,
    read_failed: bool,
    finished: bool,
    incomplete: bool,
    // Separate versioned diagnostic read; keep the existing observation shape
    // byte-compatible with older frontend parsers.
    #[serde(skip)]
    tun_setup: u32,
    #[serde(skip)]
    firewall_setup: u32,
    #[serde(skip)]
    setup_permission: u32,
}

impl CoreDiagnostics {
    pub(crate) fn setup_projection(value: Option<Self>) -> serde_json::Value {
        use serde_json::json;
        json!({"schemaVersion":1,"scope":"latest_owned_core_setup_log_hints",
            "availability":if value.is_some() {"observed"} else {"unavailable"},
            "counts":value.map(|v| json!({"tunSetup":v.tun_setup,
                "firewallSetup":v.firewall_setup,"setupPermission":v.setup_permission,
                "otherWarnings":v.other_warnings,"oversizedLines":v.oversized_lines})),
            "incomplete":value.map(|v| v.incomplete || v.read_failed),
            "finished":value.map(|v| v.finished),
            "interpretation":"log_hints_not_cause_or_health",
            "remediation":"inspect_host_setup_no_automatic_repair"})
    }
}

#[derive(Clone, Default)]
pub(crate) struct DiagnosticReader(Arc<Counts>);

impl DiagnosticReader {
    pub(crate) fn snapshot(&self) -> CoreDiagnostics {
        // Acquire before reading counters so a finished snapshot includes the
        // worker's final drain. Live snapshots remain approximate samples.
        let finished = self.0.finished.load(Ordering::Acquire);
        let value = |kind: Counter| self.0.values[kind as usize].load(Ordering::Relaxed);
        CoreDiagnostics {
            scope: "latest_owned_core_log_counts",
            dns_errors: value(Counter::Dns),
            tls_errors: value(Counter::Tls),
            timeout_errors: value(Counter::Timeout),
            connection_errors: value(Counter::Connection),
            other_warnings: value(Counter::OtherWarning),
            oversized_lines: value(Counter::Oversized),
            read_failed: self.0.read_failed.load(Ordering::Relaxed),
            finished,
            incomplete: self.0.incomplete.load(Ordering::Relaxed),
            tun_setup: value(Counter::TunSetup),
            firewall_setup: value(Counter::FirewallSetup),
            setup_permission: value(Counter::SetupPermission),
        }
    }

    pub(crate) fn hints(&self) -> CoreLogHints {
        match self.0.hints.lock() {
            Ok(hints) => CoreLogHints {
                hints: hints.ordered(),
                incomplete: self.0.incomplete.load(Ordering::Relaxed)
                    || self.0.read_failed.load(Ordering::Relaxed),
            },
            Err(_) => CoreLogHints {
                hints: Vec::new(),
                incomplete: true,
            },
        }
    }
}

// Deliberately not Debug/Serialize. Oversized lines are discarded in full,
// rather than treating their tail as another log record.
#[derive(Default)]
struct Lines {
    bytes: Vec<u8>,
    oversized: bool,
}

impl Lines {
    fn push(&mut self, bytes: &[u8], counts: &Counts) {
        for &byte in bytes {
            if byte == b'\n' {
                self.finish(counts);
            } else if !self.oversized {
                if self.bytes.len() == MAX_LINE {
                    self.bytes.fill(0);
                    self.bytes.clear();
                    self.oversized = true;
                } else {
                    self.bytes.push(byte.to_ascii_lowercase());
                }
            }
        }
    }

    fn finish(&mut self, counts: &Counts) {
        if self.oversized {
            counts.increment(Counter::Oversized);
            counts.record_hint(Counter::Oversized);
        } else if let Some(category) = classify(&self.bytes) {
            counts.increment(category);
            counts.record_hint(category);
            classify_setup(&self.bytes, counts);
        }
        self.bytes.fill(0);
        self.bytes.clear();
        self.oversized = false;
    }
}

fn classify_setup(line: &[u8], counts: &Counts) {
    let has = |token: &[u8]| line.windows(token.len()).any(|part| part == token);
    // Caller already required a warning/error/fatal record. Require TUN-start
    // context before interpreting generic errno words; never prescribe repairs
    // from a bare EEXIST, a destination name or a normal connection failure.
    if !has(b"start tun listening error:") {
        return;
    }
    counts.increment(Counter::TunSetup);
    if has(b"initialize auto redirect:") && (has(b"nftables") || has(b"iptables")) {
        counts.increment(Counter::FirewallSetup);
    }
    if has(b"operation not permitted") || has(b"permission denied") {
        counts.increment(Counter::SetupPermission);
    }
}

fn classify(line: &[u8]) -> Option<Counter> {
    let has = |token: &[u8]| line.windows(token.len()).any(|part| part == token);
    // Do not count a successful dial, a config echo or informational DNS line
    // as a failure. Unknown log formats remain unclassified, not healthy.
    if ![
        b"level=warning".as_slice(),
        b"level=error",
        b"level=fatal",
        b"[warn]",
        b"[error]",
        b"[fatal]",
    ]
    .iter()
    .any(|token| has(token))
    {
        return None;
    }
    Some(
        if [
            b"dns resolve failed".as_slice(),
            b"couldn't find ip",
            b"no such host",
            b"dns exchange failed",
        ]
        .iter()
        .any(|token| has(token))
        {
            Counter::Dns
        } else if [
            b"tls handshake".as_slice(),
            b"x509:",
            b"certificate verify",
            b"reality verification",
            b"reality handshake",
            b"tls:",
        ]
        .iter()
        .any(|token| has(token))
        {
            Counter::Tls
        } else if has(b"timeout") || has(b"timed out") || has(b"deadline exceeded") {
            Counter::Timeout
        } else if [
            b"connection refused".as_slice(),
            b"connection reset",
            b"network is unreachable",
            b"no route to host",
            b"unexpected eof",
        ]
        .iter()
        .any(|token| has(token))
        {
            Counter::Connection
        } else {
            Counter::OtherWarning
        },
    )
}

pub(crate) struct Capture {
    reader: DiagnosticReader,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

#[cfg(test)]
std::thread_local! {
    pub(crate) static FAIL_NEXT_CAPTURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Capture {
    /// Anonymous socket pair: no public /tmp path, listener or on-disk logs.
    /// Start the collector before spawning the child, so failure cannot leave
    /// a running unsupervised core behind.
    pub(crate) fn start() -> io::Result<(Self, UnixStream)> {
        #[cfg(test)]
        if FAIL_NEXT_CAPTURE.replace(false) {
            return Err(io::Error::from_raw_os_error(nix::libc::EMFILE));
        }
        let (mut input, output) = UnixStream::pair()?;
        input.set_nonblocking(true)?;
        let reader = DiagnosticReader::default();
        let counts = Arc::clone(&reader.0);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("core-log-counts".into())
            .spawn(move || {
                let mut lines = Lines::default();
                let mut buffer = [0_u8; MAX_LINE];
                loop {
                    let ending = stopping.load(Ordering::Acquire);
                    let mut empty = false;
                    for _ in 0..DRAIN_READS {
                        match input.read(&mut buffer) {
                            Ok(0) => {
                                lines.finish(&counts);
                                counts.finished.store(true, Ordering::Release);
                                return;
                            }
                            Ok(size) => {
                                lines.push(&buffer[..size], &counts);
                                buffer[..size].fill(0);
                            }
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                empty = true;
                                break;
                            }
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                            Err(_) => {
                                counts.read_failed.store(true, Ordering::Relaxed);
                                counts.incomplete.store(true, Ordering::Relaxed);
                                lines.finish(&counts);
                                counts.finished.store(true, Ordering::Release);
                                return;
                            }
                        }
                    }
                    if ending {
                        // At most 64 KiB final drain, even with an inherited open
                        // writer or a flooding child. Never block lifecycle stop.
                        lines.finish(&counts);
                        counts.incomplete.store(true, Ordering::Relaxed);
                        counts.finished.store(true, Ordering::Release);
                        return;
                    }
                    thread::sleep(if empty {
                        IDLE
                    } else {
                        Duration::from_millis(1)
                    });
                }
            })?;
        Ok((
            Self {
                reader,
                stop,
                worker: Some(worker),
            },
            output,
        ))
    }

    pub(crate) fn reader(&self) -> DiagnosticReader {
        self.reader.clone()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::Instant;

    #[test]
    fn setup_hints_require_tun_context_and_never_change_legacy_shape() {
        let counts = Counts::default();
        let mut lines = Lines::default();
        for line in [
            "level=error msg=Start TUN listening error: initialize auto redirect: missing nftables support: netlink receive: invalid argument\n",
            "level=error msg=Start TUN listening error: operation not permitted private-secret\n",
            "level=error msg=Start TUN listening error: initialize auto redirect: iptables permission denied\n",
            "level=warning msg=EEXIST private-secret\n",
            "level=warning msg=permission denied while reading private file\n",
            "level=warning msg=connection refused nftables.invalid\n",
            "level=info msg=Start TUN listening error: operation not permitted\n",
        ] {
            for chunk in line.as_bytes().chunks(3) {
                lines.push(chunk, &counts);
            }
        }
        let snapshot = DiagnosticReader(Arc::new(counts)).snapshot();
        let legacy = serde_json::to_value(snapshot).unwrap();
        assert_eq!(legacy.as_object().unwrap().len(), 10);
        assert_eq!(legacy["otherWarnings"], 5);
        assert_eq!(legacy["connectionErrors"], 1);
        let hints = CoreDiagnostics::setup_projection(Some(snapshot));
        assert_eq!(hints["counts"]["tunSetup"], 3);
        assert_eq!(hints["counts"]["firewallSetup"], 2);
        assert_eq!(hints["counts"]["setupPermission"], 2);
        assert_eq!(hints["interpretation"], "log_hints_not_cause_or_health");
        let encoded = hints.to_string();
        assert!(encoded.len() < 1024);
        for secret in [
            "private-secret",
            "nftables.invalid",
            "EEXIST",
            "permission denied",
        ] {
            assert!(!encoded.contains(secret));
        }
        assert!(hints.get("healthy").is_none());
        assert!(hints.get("cause").is_none());
    }

    #[test]
    fn absent_capture_and_oversized_lines_do_not_fabricate_setup_evidence() {
        let absent = CoreDiagnostics::setup_projection(None);
        assert_eq!(absent["availability"], "unavailable");
        assert!(absent["counts"].is_null());
        assert!(absent["incomplete"].is_null());
        let counts = Counts::default();
        let mut lines = Lines::default();
        lines.push(&vec![b'x'; MAX_LINE + 1], &counts);
        lines.push(
            b"level=error msg=Start TUN listening error: permission denied\n",
            &counts,
        );
        let snapshot = DiagnosticReader(Arc::new(counts)).snapshot();
        let hints = CoreDiagnostics::setup_projection(Some(snapshot));
        assert_eq!(hints["counts"]["tunSetup"], 0);
        assert_eq!(hints["counts"]["oversizedLines"], 1);
    }

    #[test]
    fn categories_are_bounded_private_and_not_a_health_claim() {
        let counts = Counts::default();
        let mut lines = Lines::default();
        for line in [
            "level=warning msg=DNS resolve failed: couldn't find IP https://private.invalid/credential\n",
            "level=error msg=TLS handshake error secret-profile\n",
            "level=warning msg=dial timed out 192.0.2.1\n",
            "level=warning msg=connection refused private-token\n",
            "level=error msg=something else private-token\n",
            "level=info msg=DNS resolve failed\n",
        ] {
            for chunk in line.as_bytes().chunks(7) {
                lines.push(chunk, &counts);
            }
        }
        let view = DiagnosticReader(Arc::new(counts));
        let value = serde_json::to_value(view.snapshot()).unwrap();
        for key in [
            "dnsErrors",
            "tlsErrors",
            "timeoutErrors",
            "connectionErrors",
            "otherWarnings",
        ] {
            assert_eq!(value[key], 1);
        }
        let encoded = value.to_string();
        for private in ["private", "credential", "192.0.2.1", "secret-profile"] {
            assert!(!encoded.contains(private));
        }
        assert!(encoded.len() < 512);
        assert!(value.get("healthy").is_none());
    }

    #[test]
    fn huge_invalid_utf8_and_unterminated_lines_never_grow_or_reframe() {
        let counts = Counts::default();
        let mut lines = Lines::default();
        for _ in 0..2048 {
            lines.push(&[0xff; 1024], &counts);
            assert!(lines.bytes.len() <= MAX_LINE);
        }
        lines.push(b"level=error msg=TLS handshake error\n", &counts);
        lines.push(b"level=warning msg=dial timed out", &counts);
        lines.finish(&counts);
        assert_eq!(
            counts.values[Counter::Oversized as usize].load(Ordering::Relaxed),
            1
        );
        assert_eq!(
            counts.values[Counter::Tls as usize].load(Ordering::Relaxed),
            0
        );
        assert_eq!(
            counts.values[Counter::Timeout as usize].load(Ordering::Relaxed),
            1
        );
        counts.values[0].store(u32::MAX, Ordering::Relaxed);
        counts.increment(Counter::Dns);
        assert_eq!(counts.values[0].load(Ordering::Relaxed), u32::MAX);
    }

    #[test]
    fn capture_drains_and_drop_does_not_wait_for_inherited_writer() {
        let (capture, mut output) = Capture::start().unwrap();
        let reader = capture.reader();
        output
            .write_all(b"level=warning msg=DNS resolve failed private-token\n")
            .unwrap();
        let before = Instant::now();
        drop(capture); // writer intentionally still open
        assert!(before.elapsed() < Duration::from_secs(1));
        assert_eq!(reader.snapshot().dns_errors, 1);
        assert!(reader.snapshot().finished);
        assert!(reader.snapshot().incomplete);
    }

    #[test]
    fn sustained_output_is_drained_without_unbounded_storage() {
        let (capture, mut output) = Capture::start().unwrap();
        output
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let reader = capture.reader();
        let line = b"level=warning msg=dial timed out private-token\n";
        let chunk = line.repeat(1000);
        for _ in 0..20 {
            output.write_all(&chunk).unwrap();
        }
        drop(output);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !reader.snapshot().finished && Instant::now() < deadline {
            thread::sleep(IDLE);
        }
        assert_eq!(reader.snapshot().timeout_errors, 20000);
        assert!(reader.snapshot().finished);
        assert!(!reader.snapshot().incomplete);
        assert!(!reader.snapshot().read_failed);
    }

    #[test]
    fn eof_flushes_tail_without_journal_or_disk() {
        let (capture, mut output) = Capture::start().unwrap();
        let reader = capture.reader();
        output
            .write_all(b"level=error msg=connection reset")
            .unwrap();
        drop(output);
        let deadline = Instant::now() + Duration::from_secs(1);
        while !reader.snapshot().finished && Instant::now() < deadline {
            thread::sleep(IDLE);
        }
        assert!(reader.snapshot().finished);
        assert_eq!(reader.snapshot().connection_errors, 1);
    }

    #[test]
    fn recent_hint_ring_is_bounded_ordered_and_never_contains_log_payloads() {
        let counts = Counts::default();
        let mut lines = Lines::default();
        for index in 0..40 {
            let line = format!(
                "level=warning msg=DNS resolve failed private-token-{index} at 192.0.2.1\n"
            );
            lines.push(line.as_bytes(), &counts);
        }
        let view = DiagnosticReader(Arc::new(counts));
        let projected = CoreLogHints::projection(Some(view.hints()));
        let items = projected["items"].as_array().unwrap();
        assert_eq!(items.len(), HINT_CAPACITY);
        assert_eq!(items[0]["sequence"], 17);
        assert_eq!(items[23]["sequence"], 40);
        assert!(items.iter().all(|item| item["category"] == "dns"));
        assert_eq!(projected["interpretation"], "log_hints_not_health");
        let encoded = projected.to_string();
        for private in ["private-token", "192.0.2.1", "failed at"] {
            assert!(!encoded.contains(private));
        }
        assert!(encoded.len() < 1600);
        let absent = CoreLogHints::projection(None);
        assert_eq!(absent["availability"], "unavailable");
        assert!(absent["items"].is_null());
    }
}
