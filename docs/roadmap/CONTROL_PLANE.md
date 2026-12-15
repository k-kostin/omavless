# OmaVLESS control-plane contract

Status: accepted T0 semantic contract, updated 2026-08-30 for the selected Rust
implementation path. This document defines the T1/R5 ownership boundary. The
v1 API semantics remain stable; implementation language is no longer an open
choice.

Implementation/migration authority:
[`RUST_MIGRATION.md`](RUST_MIGRATION.md).
Host/distribution authority: [`PLATFORM.md`](PLATFORM.md).

## 0. Historical T1a checkpoint and current Rust reference gate

Current source update, 2026-09-14: the Python module and its developer probe
described below have been retired from main under the
[reference retirement](LEGACY_RETIREMENT.md). They remain in frozen
`archive/python-legacy`. Rust `omavless-control-protocol` is canonical; its
differential tests consume archived Python replies bound to exact synthetic
inputs, and still execute the real Rust parser for every case. For the current
developer probe use `cargo run -p omavless-control-protocol --bin omavless-control-protocol-probe -- --help`.
No current runtime ownership or v1 wire semantics change in this cleanup.

The following explains the historical T1a → R1 transition:

`omavless_control_protocol.py` already implements a credential-free reference
for strict v1 frame/envelope mechanics:

- UTF-8 NDJSON decoding;
- duplicate-key rejection;
- byte/depth/string bounds;
- version/ID/revision/operation validation;
- stable success/error envelopes;
- one-frame stream helpers.

`tests/control_protocol_cases/` is now explicitly a **language-neutral contract
corpus**. `tools/control_protocol_probe.py` remains a developer reference probe,
not the future daemon.

R1 implements the same v1 mechanics in Rust and compares both implementations.
After R1 parity, Rust is canonical for new control-plane/runtime code; the
Python implementation is retained only as a temporary migration oracle until
its removal gate.

The R1 implementation crate is `omavless-control-protocol`. Its checked-in
differential gate covers the shared corpus plus deterministic invalid/boundary
cases and publishes only stable acceptance/error classifications. It remains a
library/developer probe in Stage 0R; current QML and `backend.py` do not import
or execute it.

T1a still opens no socket, dispatches no lifecycle method and owns no runtime
state. Current `backend.py` remains the production plugin path until R5/T1.

## 1. Decision summary

T1 introduces one same-user, systemd-managed **Rust** headless runtime. It is
the only canonical owner of:

- desired and actual connection state;
- profile/subscription/store mutations;
- routing mode;
- owned Mihomo lifecycle;
- background work;
- operation serialization.

The runtime is distributed separately from the Omarchy marketplace plugin. One
primary `omavless` executable provides the daemon and semantic CLI surface:

```text
omavless daemon
omavless status
omavless connect ...
omavless disconnect
omavless doctor
```

The bar plugin, future Ratatui TUI and CLI are clients. They do not start a core,
edit canonical state behind the runtime or carry a second VPN state machine.

Mihomo remains the first production core and an external package/process. T1 is
not permission to add Xray, K1 privileges or unrelated protocol families.

## 2. Ownership and process model

### Runtime process

The packaged user unit is `omavless-runtime.service`. It executes the equivalent
of:

```text
omavless daemon
```

and acquires the lifetime owner lock before opening IPC or reconciling state.

During first cutover the legacy `omavless.service` may remain the private Mihomo
supervisor unit. Only the Rust runtime may prepare its config, start/restart/stop
or adopt it after ownership cutover. The old unit is an implementation detail,
not a second control plane.

The Rust runtime owns:

- desired/actual VPN state;
- active profile and requested mode;
- profile/subscription/favorite/custom-rule/startup mutations;
- generated core config and owned Mihomo service/controller/TUN;
- one serialized mutation queue;
- bounded background refresh/reconciliation/traffic sampling;
- capability discovery and redacted diagnostics;
- local operational events and bounded high-volume views.

It does not own foreign VPNs, arbitrary TUNs, shell commands, Omarchy UI
lifetime or future root networking policy.

### Client responsibilities

1. **Omarchy bar plugin** renders compact status/actions and later `Open app`.
   QML may own presentation focus/forms, never tunnel intent or core lifecycle.
2. **Ratatui TUI** is the full workspace after R6; terminal lifetime is client
   lifetime only.
3. **CLI** validates user-facing args, performs semantic requests and renders
   bounded human/JSON output. It is not a Mihomo/shell/systemctl passthrough.
4. **Runtime** validates every request again, owns state and performs work.

## 3. Socket and peer boundary

V1 endpoint:

```text
$XDG_RUNTIME_DIR/omavless/control.sock
```

Requirements:

- parent directory mode `0700`, current user owned;
- socket mode `0600`, current user owned;
- refuse symlinked/wrong-owner runtime directory/socket;
- Linux `SO_PEERCRED` same-UID verification;
- group/cross-user access unsupported.

Both endpoints verify peer credentials. Before writing any request (including
explicit private subscription/editor input), the native client validates the
private directory/socket shape and modes, then verifies the connected peer UID.
It accepts a success or error response only when its ID matches the request on
that unary connection. Failure exposes a fixed local error, never the rejected
peer's payload. These checks do not imply that a same-user process is outside
the existing same-user trust boundary.

Private transport does not authorize disclosure of private store contents.
Ordinary responses never contain profile URI, reusable protocol credential,
subscription URL, controller secret or generated private config.

Lifetime lock:

```text
$XDG_RUNTIME_DIR/omavless/owner.lock
```

Failure to acquire it exits without touching the core.

## 4. Framing and negotiation

V1 uses UTF-8 newline-delimited JSON. Unary clients send one request frame,
receive one response frame and close. Event watching uses a separate explicitly
requested stream.

Limits:

- request frame: maximum 64 KiB including newline;
- ordinary response/event frame: maximum 256 KiB;
- nesting depth: maximum 16;
- JSON string: maximum 32 KiB unless a method is stricter;
- JSON integers: `-2^63..2^64-1`; revisions remain `0..2^63-1`;
- unknown top-level fields and duplicate JSON keys rejected;
- invalid UTF-8, non-object frame, trailing data and missing newline rejected
  before dispatch;
- reads/writes/complete unary calls have bounded deadlines.

Normal first request:

```json
{"api":"omavless.control","version":1,"id":"hello-1","method":"system.hello","params":{"versions":[1]}}
```

Success envelope:

```json
{"api":"omavless.control","version":1,"id":"status-1","ok":true,"revision":42,"result":{}}
```

Error envelope:

```json
{"api":"omavless.control","version":1,"id":"connect-1","ok":false,"revision":42,"error":{"code":"conflict","message":"Another transition is active","retryable":true}}
```

Request IDs are opaque 1-64 character ASCII correlation values, not authority.
A new daemon `instanceId` invalidates client event cursors/cached freshness; the
client negotiates again and fetches current status.

R1 Rust parity must preserve these limits/envelopes before the Rust protocol
crate becomes canonical.

## 5. API categories and v1 methods

Method names are semantic and core-neutral. Exact response schemas remain
versioned and bounded.

### System and capabilities

- `system.hello` — negotiate version and return instance/revision/limits;
- `capabilities.get` — modes, adapters, diagnostics/background/UI capabilities;
- `status.get` — desired/actual state, active opaque profile ID, safe label,
  mode, core health, protection and transition summary;
- `events.watch` — bounded state events plus heartbeat.

### Profiles and imports

- `profiles.list`, `profiles.get` — safe metadata only;
- `profiles.edit_input` — explicit sensitive standalone editor seed;
- `profiles.details` — explicit private UI endpoint/transport facts for one record;
- `imports.classify`, `profiles.import`, `profiles.importBundle` — explicit bounded sensitive input;
- `profiles.replace`, `profiles.rename`, `profiles.favorite`, `profiles.delete`;
- `profiles.test` — bounded latency/availability;
- `profiles.export` — explicit credential release for `qr`/`file` purpose only.

Credential-bearing import/export data never appears in argv, ordinary status,
logs or event broadcasts. V1 has no generic filesystem-write method.

`profiles.details` accepts exactly `{"profileId": ID}` and returns version-1
`version/name/protocol/server/transport/security/sni` fields under the native
ownership/private-store read lease. This is intentional same-user private UI
data, not ordinary status or shareable diagnostics. Credential fields, profile
IDs, raw URI, credential hints and TUN addresses are excluded. Name is bounded
by the store's 80-character limit, endpoint by 1018 bytes, SNI by 1012 bytes,
protocol/security by 16 bytes and transport by 32 bytes. Frontends must use
plain-text sinks and discard this read on detail closure, selected-record change
or stale instance/revision. The fixed CLI is `profile details ID`.

`profiles.edit_input` accepts exactly `{"profileId": ID}`, with no mutation
metadata, path, seed text or purpose flag. Its fixed CLI is
`omavless profile edit-input PROFILE_ID`. Only an exact committed native owner
serves it; the migration lock spans ownership revalidation, strict private-store
validation and projection creation. Success is explicitly sensitive
`{"name": NAME, "input": PRIVATE_INPUT}`: the stored URI or canonical native
WireGuard/AmneziaWG configuration. The 80-scalar store name, 32-KiB
transport string and 256-KiB response bounds apply, without truncation. An
oversized stored link returns `capability_unavailable`. Missing IDs return
`not_found`; provider-managed records return `invalid_argument` before release,
matching standalone `profiles.replace` admission rather than opening an editor
whose save must fail. QR/file export of managed records remains supported.

The frontend supplies the displayed editor name from this response and may
append the established newline to seed its private editor. Treat name/input as
plain text, not markup or localized provider content. CLI stdout is sensitive;
never journal it or include it in shareable diagnostics. This read does not
write a temp file, start an editor, reserve a record, mutate revision or touch
the tunnel. Later confirmation uses `profiles.replace`, which independently
revalidates current ownership/store/revision. The existing strict XHTTP legacy
store differences described below apply; no new permissive parser is added.

`profiles.export` accepts exactly `{"profileId": ID, "purpose": "qr"|"file"}`.
The fixed CLI is `omavless profile export PROFILE_ID qr|file`. Its URI success is
explicitly sensitive `{"format":"uri","content":TEXT}`: the validated stored
link, not a rewritten URI, name, file path, subscription URL or generated QR.
Both standalone and subscription-managed profiles may be exported, matching
the existing Python export action. Only an exact committed Rust owner serves
it, holding the migration lock across ownership validation and private-store
lookup. It does not mutate revision/store, fetch, launch a program or touch
the tunnel. Missing records return `not_found` with no ID echo.

The native data path retains the requested purpose. For WireGuard/AmneziaWG,
`file` returns `{"format":"wireguard-conf","content":TEXT}` containing the
canonical reimportable `.conf`, never a private JSON store row or fake URI.
`qr` explicitly returns `capability_unavailable`; clients must not feed native
configuration to the URI QR renderer. Both file/editor reads reject an
unrepresentable or over-32-KiB native export without changing stored bytes.
The QML file writer uses a separate typed export parser, not its QR parser.

The v1 32-KiB string and 256-KiB response bounds apply without truncation;
a valid stored link exceeding the transport string bound returns
`capability_unavailable`. This does not promise that every link fits a QR
symbol. The frontend must handle QR capacity failure separately, supply data
to its encoder through stdin, and keep rendered QR/temp files private. File
export chooses its destination locally and writes the link plus one newline
using the established private atomic-write policy. No daemon path argument is
accepted. Explicit CLI stdout contains credentials; consumers must not log it
or copy it into diagnostics. Editor-purpose release is not authorized by these
two purpose values and remains a separate frontend contract.

Compatibility boundary: the existing native store parser validates XHTTP
options strictly, whereas Python's export loader disables strict XHTTP-extra
validation. Four canonical negative cases (unknown XHTTP fields, stream-one
download, conflicting download mode, recursive extra) remain exportable by
Python but fail native store validation. Export must not bypass the complete
store validator to release them. Controlled cutover must identify such legacy
stores before switching and retain the legacy repair/export path; this API
does not authorize deleting or silently rewriting unsupported records.

`imports.classify` accepts exactly `{"input": TEXT}`, without paths, caller
store snapshots, duplicate flags or mutation metadata. The fixed CLI is
`omavless import preview`; it reads UTF-8 from bounded stdin, never a URI in
argv. The v1 string cap limits this transport to 32 KiB (including whitespace),
even though the pure domain classifier accepts 64 KiB. The complete escaped
request must also fit the existing 64-KiB frame cap; oversized input fails
without truncation. A file-import frontend reads its bounded file contents into
this same input; the daemon does not open caller-selected files.

Only an exact committed owner serves classification. It holds the shared
migration lock across ownership revalidation, validated private-store lookup
and preview creation. Success preserves the version-1 confirmation shape:
`{"version":1,"kind":"profile","profile":PREVIEW}` or
`{"version":1,"kind":"subscription","suggestedName":"Subscription","duplicate":BOOL}`.
Profile PREVIEW is explicit **private UI data**, including endpoint, SNI,
provider label and the existing masked hint; never copy it to logs, events or
shareable diagnostics. Subscription results contain no URL. Invalid content
returns fixed `invalid_argument`; unsafe/malformed stores fail closed rather
than pretending a subscription is new. Classification performs no fetch or
store/lifecycle mutation and does not increment revision. Confirmation and the
later mutation must independently revalidate current state; a preview reserves
nothing.

The 0.9.9 development candidate adds a third classification result:
`{"version":1,"kind":"bundle","counts":{"accepted":N,"duplicates":N,"skipped":N},"previewFingerprint":HEX}`.
It accepts bounded raw newline-separated links or standard/URL-safe/wrapped
Base64, using canonical supported-profile validation. Whole prose/JSON/YAML
documents and mixed subscription-URL lists refuse. The existing 32-KiB input,
1,024-line and 256-total-stored-profile bounds apply. Counts expose no links;
unsupported/invalid entries can be skipped when the bundle contains a valid
profile, subject to the whole-import refusal below. Canonical duplicates are
counted separately, including existing records. One UUID on different servers
is not a duplicate.

Development #256 adds an optional closed `skipReasons` object to the bundle
preview. Its six keys are `unsupported_field`, `unsupported_transport`,
`unsupported_option`, `invalid_profile`, `unsupported_protocol`, and `duplicate`;
only positive bounded integer counters are allowed. They never contain provider
text, unknown field names, values, links, endpoints or line indexes. Their sum
equals `counts.skipped + counts.duplicates`. EN/RU clients translate fixed keys,
never backend messages. The existing input budgets and strict canonical parser
are unchanged; no unsupported transport or option becomes accepted.

Applied subscription add/update/single-refresh replies optionally carry a sibling
`importSummary` with exactly `accepted`, `duplicates`, `skipped`, `skipReasons`.
Here skipped excludes duplicates, even though the legacy feed's internal skipped
count included them. Exact mutation replay retains the original typed summary in
the original outcome cache without another fetch. Refresh-all exposes the same
summary only on its successfully committed terminal operation record (maximum
64 feeds × 1,024 candidates); failed/cancelled prefixes are not reported as saved.
Compatible and saved-but-incompatible entries both count toward `accepted`.
The existing profile list and UI snapshot optionally carry `compatibilityIssue`
on an incompatible subscription row. Its display name comes from a bounded
URI fragment, with a unique protocol label as the fallback. No URI or query
parameter is included.

A refused import/feed retains `invalid_argument` with optional
`error.details = {"importReasons": COUNTERS}` (1–1,024 rejected or duplicate
candidates). Recognized but unsupported VLESS multiplexing (`mux`,
`muxConcurrency`) and provider extensions (`x-durev-type`, `x-durev-sni-change`,
`x-durev-fixed`) make the individual subscription server unavailable for
connection, startup and probes. The bounded original URI is stored privately
and is returned only through explicit private export. The local bundle keeps
its strict admission. Remote subscriptions also retain recognizable bounded
Shadowsocks, ShadowsocksR and VMess records without admitting them for
execution. Byte-identical duplicates count separately. Entries with distinct
original URI bytes remain separate even when their canonical identities match.
An incomplete refresh keeps unmatched prior rows marked unconfirmed. A full
refusal preserves previous profiles, timestamp and revision. A failed
refresh-all reports reasons from the refused feed. Public details are limited
to the closed reason codes and bounded counts.

V5 settings reads report saved login intent. Login separately validates the
selected server. An unavailable target cannot start a connection. Changes to
saved intent are published by the store transaction.

`profiles.importBundle` requires exactly `input`, `previewFingerprint`,
`operationId` and `expectedRevision`. The lowercase 64-hex fingerprint binds
the exact original store bytes and input using a domain-separated, length-framed
SHA-256 hash. It is a preview consistency check, not authorization. Confirmation
rechecks it inside the existing private-store transaction preparation; a changed
store or input returns conflict. Ownership, lock, revision/replay and final
exact-byte atomic replacement guards remain mandatory. No remote fetch,
selection, startup preference or VPN lifecycle change occurs. New records are
standalone local profiles; existing records are never replaced. Colliding names
receive bounded deterministic suffixes. An all-existing bundle is a no-op.

The plugin uses the existing instance-fenced action bridge with action
`profile-bundle-import`. Its fixed CLI reads fingerprint, one newline, then exact
input from bounded stdin; neither input nor fingerprint goes into argv. QML shows
counts and requires explicit Add; Cancel/close discards the draft. Late results
and stale contexts cannot authorize a write. Older frontends refuse the unknown
preview kind instead of treating a bundle as a single profile. This candidate
extension is not shipped in the accepted stable 0.9.8 package.

The first exact v1 list projections use empty parameter objects. A successful
`profiles.list` result is
`{"profiles":[{"id", "name", "protocol", "subscriptionId", "missing", "favorite"}], "lastProfileId"}`;
a successful `subscriptions.list` result is
`{"subscriptions":[{"id", "name", "updatedAt", "profileCount", "staleCount"}]}`.
The arrays inherit the canonical store caps of 256 profiles and 64
subscriptions, names inherit the 80-scalar store bound, and the complete
response still must fit the ordinary 256-KiB frame cap. IDs and labels are
private local display metadata released only over the same-user socket; they
must not be copied to journals or shareable diagnostics. Profile URI,
endpoint, subscription bearer URL, subscription identity key and protocol
credentials are absent. These methods are advertised only by an exact
committed Rust owner; a transition candidate or stale owner fails closed.

The first native `profiles.import` mutation adds a **new** standalone profile
only. It requires explicit `name` and `input`, with optional `operationId`
and `expectedRevision`. The input must be one valid supported profile link or
strict standalone WireGuard/AmneziaWG configuration (including the bounded
supported `vpn://` container). Subscription URLs, arbitrary config,
caller-generated IDs, replacement IDs and
paths are rejected. The name is bounded to 320 UTF-8 input bytes and canonical
80-scalar name rules; the link uses the same v1 32-KiB string/frame bounds as
preview. The fixed CLI `omavless profile import` reads confirmed name on its
first stdin line and the link from the remaining text. Empty names are not
implicit confirmation; UI clients supply their confirmed preview name.

Native configuration admission additionally requires its canonical private
export to fit 32 KiB and reimport to the same credential record, within the
actual 64-KiB serialized request / 256-KiB response envelopes. CRLF and JSON
escaping do not bypass byte bounds. Preview/cancel never migrates the store;
the first confirmed native insertion and legacy-to-v4 promotion are one
existing exact-byte transaction. Mixed v4 remains sticky and old URI-only
stores retain their existing versions until they need v5. Store v5 preserves
saved-but-incompatible rows, distinguishable original URIs and unconfirmed
rows from incomplete refreshes. An active unconfirmed row stays available
for an explicit Disconnect. A later complete refresh may remove it after
the connection ends. V5 stays in force after later writes, including WG/AWG
changes. Backup uses its existing encryption format and accepts v3, v4 and
v5 payloads. Runtime and Restore versions whose readers end at v4 reject v5
before modifying it. Downgrade requires a separately retained older backup.
Data support is not connection readiness. The development managed subset uses
one credential-derived compatibility predicate before connected intent,
startup selection or active replacement quiesce, and repeats it at render,
prepare and start. Unsupported active replacement is refused before stopping
the old owner; ordinary Disconnect/Quit/delete cleanup stays available.

### Experimental managed WG/AWG subset

The source contract targets Mihomo `v1.19.31`, commit
`ab405bad5beeeac8b003bb01f60f134f6df54471`, and its pinned
`metacubex/amneziawg-go` engine `0c1c6f40ecd7`. Actual matching producer/package,
lazy UAPI initialization, traffic and lifecycle gates remain required; parser
acceptance or `mihomo -t` alone is not that evidence. This is not full P4/R6 or
all-generation interoperability acceptance.

The verified normal traffic-ready family adds only the read-only
`/configs/traffic-ready` report. Local startup and observation require ABI 1
`ready: true` from the same owned core before and after topology/selector reads.
Published listeners, DNS ownership and configured rules can precede external
traffic admission while initial providers and cached selection load. Keep the
original startup deadline; Running is not remote handshake or egress proof.
The separately verified conditional-close family retains its own fixed
`/connections/conditional-capabilities` report and original Session binding;
the normal traffic-ready family grants NO conditional-close authority.
Older two-patch and unmanaged URI paths retain configured-only compatibility.
WG/AWG source admission accepts the verified normal traffic-ready family or
the exact three-patch `release-close` family: both fixed read-only reports derive
`ready` from the pinned core's `tunnel.Status() == Running`. Each keeps its own
endpoint, strict receipt/hash binding and before/after observations; no endpoint
fallback or copied boolean qualifies another family. The separate K1 close/device
family remains WG-refused pending its own qualification. This source composition
is not installed WG-on-close-pair evidence and grants no close permit.
The requirement holds before intent/quiesce, repeated at prepare/start/login.
Active replacement
derives this requirement from sealed candidate credentials, not a client label;
inactive data import/edit and explicit Disconnect/Quit remain available. Invalid
or missing reports never fall back to legacy configured-only readiness. See
the [core report contract](../../tests/core_dns_adapter/TRAFFIC_READY.md).

Initial managed admission requires IPv4 interface/AllowedIPs/endpoint transport
and IPv4 imported DNS servers, when present. The pinned core sends imported DNS
through the same WG outbound; an IPv4-only local address and peer AllowedIPs do
not provide an IPv6 path to a DNS server. IPv6 or mixed DNS remains private data
for editing/export, but refuses execution before intent/quiesce rather than
dropping the IPv6 entry, falling back to system DNS or widening the tunnel.
An omitted DNS setting stays omitted; IPv4 DNS lists retain their exact order.
The renderer fixes one `peers[]` entry with its exact endpoint/public key/PSK
and AllowedIPs; the adapter's synthesized root-peer path ignores root
AllowedIPs. Per-proxy `ip-version: ipv4` also constrains hostname resolution,
without changing global IPv6/template policy. Dual-stack records stay intact
and exportable but are not currently connection-admitted.

Nonconstant peer keepalive ranges are retained privately but explicitly
unsupported for execution, never lowered to a minimum. Constant intervals
remain representable. A scalar `PersistentKeepalive = 0` explicitly disables
persistent keepalive; it survives private store/export as zero and renders as
`persistent-keepalive: 0`, distinct from an omitted field. Positive scalar
intervals retain their uint16 bound. Zero-containing ranges remain rejected;
this scalar support does not introduce randomized range execution.

The pinned corresponding source binds this interpretation: Mihomo's
`adapter/outbound/wireguard.go` forwards a nonzero scalar to each explicit peer
and leaves a fresh peer's default interval zero otherwise. Vendored standard
WireGuard and AWG v1/v3 timers do not arm persistent keepalive for zero.
This does not disable ordinary authenticated handshake/data timers, prove
installed timer behavior or widen any managed family/traffic-ready gate.
Earlier strict readers rejected explicit zero. Newly stored zero values require
the updated application; downgrade compatibility is not implied by unchanged
private record/schema field names or by the source round-trip tests.

AWG Jc/Jmin/Jmax/S1–S4 are interpreted as decimal by the native parser.
Their private spelling remains intact, but their numeric YAML projection uses
canonical decimal integers: `S1 = 00012` becomes `s1: 12`, not YAML `00012`.
The pinned Mihomo common YAML wrapper uses go.yaml.in/yaml/v3, whose resolver
also accepts legacy octal literals. Forwarding the original spelling could
therefore change a validated value before lazy UAPI admission. Header and timer
range fields remain quoted strings; all existing managed bounds still apply.
This source correction is not an installed handshake or packet-size result.

H1–H4 use uint32 ordered, pairwise nonoverlapping ranges;
legacy v1/v2 admission additionally requires each minimum >4, or its exact
corresponding default singleton 1/2/3/4. Other low-header values/ranges stay
private data but refuse connection because that engine would substitute defaults.
Padding is uint16 and nonzero header protection requires every S padding to be
at least 12. Legacy v1/v2 additionally require the four total packet sizes
`148+S1`, `92+S2`, `64+S3`, `32+S4` to differ pairwise and each be below
65535 (missing legacy S3/S4 mean zero). This is the Linux pinned-engine lazy
UAPI rule, not a new private-data rewrite. Other numeric/data bounds are not
widened. Managed junk execution additionally requires Jc ≤64, ordered Jmin/Jmax
and Jmax ≤4096.

For v3/v3.1, only exact static `b`, `t`, `r`, `rc`, `rd` expressions are
currently admitted, with valid arguments, at most 128 tags and at most 4096
generated bytes per I packet. Dynamic `d`/`ds`/`dz`, ignored/trailing text,
extra arguments and the different legacy-generation junk grammar are explicit
execution refusals, not silently normalized. Those private configurations may
still be stored, edited and exported subject to transport bounds.

Imported DNS remains an outbound resolver setting, not a rewrite of managed
system VPN DNS. Peer AllowedIPs do not override the application's existing
TUN/private-address exclusions or routing mode. No automatic dual-stack,
private-network access, DNS inheritance or compatibility with another VPN is
claimed. QML/TUI show the experimental IPv4/options scope in Preview and
profile display; private parameters and endpoints are never error text.

The owner generates an opaque record ID only after mutation/replay admission
and acquiring the migration lock. It rechecks duplicate names and complete
store bounds before one private atomic replacement. Success is only
`{"accepted":true}`; clients refresh `profiles.list`. The operation uses the
shared revision/replay namespace, does not select/connect the new record, and
does not restart an existing tunnel. An uncertain write is compensated to exact
original bytes; an unprovable restoration becomes `manual_recovery_required`.
Existing-profile replacement uses the separate `profiles.replace` method with
required `profileId`, `name`, `input` and optional mutation metadata. It
cannot create a missing record or edit a subscription-managed record. The fixed
`profile replace PROFILE_ID` CLI reads the same private name/link stdin shape.
ID, favorite, selection and startup references are preserved; exact unchanged
content is a no-op. Duplicate names and all canonical input/store bounds still
apply.

An active replacement uses the existing profile transaction: quiesce while
preserving connected intent, commit the candidate, recover the same profile ID.
Ordinary candidate failure restores exact prior store bytes and recovers the
old profile; failed/uncertain cleanup or restoration requires manual recovery.
Inactive replacement commits without a core restart, with verified compensation
on an uncertain write. Replay never restarts the core twice. This method does
not activate the installed frontend or perform ownership cutover.

### Subscriptions

- `subscriptions.list` — safe metadata/counts, no bearer URL;
- `subscriptions.preview`, `subscriptions.add`, `subscriptions.update` — bearer
  URL accepted only as bounded sensitive request data;
- `subscriptions.edit_input` — explicit same-user editor read for one opaque
  subscription ID; its bounded success result contains exactly the stored
  `name` and bearer `url` and is therefore sensitive rather than an ordinary
  list/status response;
- `subscriptions.refresh`, `subscriptions.refresh_all`;
- `subscriptions.usage` — explicit private, transient provider-information read;
- `subscriptions.test`;
- `subscriptions.delete`.

Classification alone never fetches arbitrary remote content.

The 0.9.5 beta `subscriptions.usage` accepts exactly `{"subscriptionId": ID}`.
One current-store URL is fetched under the existing bounded remote pool, outside
owner/store locks, with ownership/revision/exact URL revalidation at completion.
Only a final successful, supported feed response supplies optional numeric
`Subscription-Userinfo` assertions. It does not refresh/save the feed or mutate
VPN state. The private result has `schemaVersion:1`, scope
`private_provider_reported_usage`, `instanceId`, `availability` (`reported` or
`not_provided`), and `usage` (null or exact decimal-string `uploadBytes`,
`downloadBytes`, `totalBytes`, nullable `expiryUnixSeconds`). No bearer URL,
profile name, raw header or record ID is returned. Three seconds and the
existing response/header/body bounds apply. Ordinary lists/status/support
exclude usage. See the [transient privacy and presentation contract](../development/T4_SUBSCRIPTION_METADATA.md).

`subscriptions.edit_input` accepts exactly `{"subscriptionId": ID}` with no
mutation metadata or extra fields. It is advertised and served only while the
same process proves exact committed Rust ownership under the migration lock.
The bearer URL is permitted only in this intentional success response and must
remain absent from capabilities, status, list output, errors, logs, process
argv and shareable diagnostics. A missing record returns the stable
`not_found` error without echoing the ID or any stored value.

The first native single-refresh request is an exact object with required
`subscriptionId` and optional `operationId` and `expectedRevision`. The
runtime resolves the bearer URL only from its private store; callers cannot
supply or override it. Provider I/O runs outside the serialized owner and
migration lock, then completion rechecks the captured global revision, exact
ownership and the original subscription URL/update snapshot before one atomic
commit. The success result is only `{"accepted":true}`; clients obtain updated
bounded metadata through `subscriptions.list`. `subscriptions.refresh_all`
uses the separate long-operation scheduling contract below.

The inactive native refresh-all store foundation snapshots the complete
ordered `(id, url, updatedAt)` set, performs sequential bounded provider work
outside both the owner and migration lock, then revalidates that complete set
before one all-or-nothing atomic replacement. Concurrent label-only and
unrelated store edits are preserved; membership, order, URL or refresh-token
changes reject the entire stale batch. All members receive one monotonic
refresh timestamp. Retained decoded URI data across the batch is capped at the
private-store size bound, and an empty set performs no fetch, time read or
write. That store foundation alone was not a live method: a refresh of up to
64 providers cannot fit the five-second unary deadline. The native scheduler
now exposes the bounded start/poll/cancel contract below only behind committed
native ownership; the installed QML/Python path is unchanged.

The accepted v1 long-operation contract begins with exactly these methods:

- `subscriptions.refresh_all` starts one batch with required `instanceId` and
  `operationId` plus optional `expectedRevision`; no subscription IDs, URLs,
  paths, deadlines or concurrency controls are client input;
- `operations.get` accepts exactly `instanceId` and `operationId` and returns
  one projection;
- `operations.cancel` accepts exactly `instanceId` and `operationId` and
  returns `accepted` plus the current projection. V1 has no generic
  operation-list or task-execution method.

The client echoes the current opaque ASCII `system.hello.instanceId` (1..128
bytes) on all three requests. This binds an operation handle to one daemon
instance: after restart an old get/cancel returns `not_found` even if a new
client reused the same operation ID.

Start is acknowledged within the ordinary five-second unary deadline after
ownership/revision checks, the bounded private snapshot and scheduler handoff,
never after provider I/O. Start and get both return exactly
`{"operation": PROJECTION}`. The operation projection always contains exactly
`instanceId`, `operationId`, fixed method `subscriptions.refresh_all`, `state`,
`baseRevision`, nullable `outcomeRevision`, bounded `progress` as completed and
total provider counts, `cancelRequested`, `cancellable` and nullable stable
`error`. States are `queued`, `running`, `succeeded`, `failed` and `cancelled`;
only terminal states have a non-decreasing outcome revision, only `failed` has
a stable safe error, and `total` is at most 64. Non-empty success commits at
exactly `baseRevision + 1`; empty no-change success remains at the base.
Provider identity and raw errors are absent.

The registry belongs to one daemon `instanceId`, permits at most one active
refresh-all and retains at most 128 terminal projections FIFO. A daemon restart
does not claim to resume jobs: clients renegotiate and a retry is a new
instance-bound operation. Exact operation ID plus semantic digest replays the
current/retained-terminal projection without scheduling twice; reuse for
different input is `conflict`, while an evicted terminal ID may run again. IDs
share one collision namespace with ordinary mutations, checked atomically under
the one owner lock. A different batch while one is active is retryable `busy`.

Cancellation is cooperative between bounded provider fetches. Cancellation
accepted while queued prevents the first fetch; cancellation accepted during a
fetch wins over that fetch's later failure and prevents further work. Before final
mutation admission the worker atomically closes cancellation: if cancellation
won, no commit occurs and state becomes `cancelled`; if the commit fence won,
cancel returns `accepted:false` and cannot undo a committed store. The executor
must enforce the existing per-provider timeout plus a 30-minute whole-job
ceiling. RuntimeServer now binds these primitives to one supervised worker,
the shared four-fetch pool and unified operation-ID ledger. The durable
interrupted-preset barrier blocks batch start/replay and final commit just as
it blocks ordinary mutations. Shutdown revokes completion before joining the
bounded fetch, without holding admission during that join. A failed spawn or
unwinding worker uses its exact private ticket to terminalize only its own job.
Polling and cancellation of already-known safe projections remain possible
after ownership withdrawal; starting or committing work does not. During
scheduler shutdown unary calls receive `daemon_restarting` promptly.
An ambiguous atomic store I/O failure becomes `manual_recovery_required` and
blocks the shared owner; it is never advertised as a safely retryable ordinary
failure. Unknown current store bytes are not blindly overwritten.

These are registered native prerequisites, not activation of the installed
frontend or a production ownership transition. The exact boundary and local
acceptance are in [R5_BATCH_SCHEDULER.md](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/R5_BATCH_SCHEDULER.md).

### Selected-subscription supervised refresh (T4 source candidate)

The independently advertised `subscriptions.refresh_selected` uses the same
start/get/cancel registry and worker. Its exact required start fields are
`instanceId`, `operationId`, `subscriptionId` and `expectedRevision`; the target
must already exist in the private store. It accepts no URL or target list.
Only that feed is fetched/committed, with total1 and fixed projection method
`subscriptions.refresh_selected`. Its digest includes the target and revision;
changing either under the same operation ID conflicts. Import summary/reasons
retain the existing bounded representation. Poll/cancel still accept only the
original instance and operation, never the subscription ID.

The existing ownership, global revision, commit/cancel, uncertain-I/O, shared
pool, operation retention and restart/no-resume rules above apply unchanged.
Legacy refresh-all never accepts subscriptionId. No timer, schedule persistence,
connection action, QML or TUI activation follows. The ordinary fixed CLI and
source completion boundary are in
[T4_SELECTED_SUBSCRIPTION_REFRESH.md](../development/T4_SELECTED_SUBSCRIPTION_REFRESH.md).
Installed integration remains separately ordered/gated.

### Native frontend action bridge

`plugin.action` is a fixed lifecycle facade carrying required `instanceId`,
`expectedRevision`, `operationId`, and `action` (connect/disconnect/mode), with
only the corresponding canonical profile/mode parameters. Stale instance is
rejected before mutation; existing canonical revision/replay logic owns effects.
The frontend-specific CLI waits up to 120 seconds for a bounded response and
reports transport loss as outcome unknown, never as rollback. Exact mappings,
success schema and retry semantics are in
[`R5_NATIVE_PLUGIN_ACTIONS.md`](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/R5_NATIVE_PLUGIN_ACTIONS.md).
The direct semantic CLI's connect/disconnect/mode calls use the same bounded
client wait: a lost reply can follow a committed host transition, so exit 73
requires a fresh status check before another action, never an automatic retry.

A completed Disconnect that reaped an owned process group includes the
optional boolean `stopGraceful` in the direct and paired frontend success
result. True identifies a successful graceful exit initiated by this Stop.
False also covers a child that exited before Stop or ended abnormally.
If cleanup is unverified after reaping, the response remains
`manual_recovery_required` and may include `error.details.stopGraceful`.
The written Off intent advances the revision and the same operation replays
that result without stopping again. A no-op can omit the field. The stop
mechanism alone provides no route, DNS, or Internet verification.
Ship the paired parsers together. The new panel also accepts the prior
Disconnect envelope, while a strict older parser can treat extended replies
as unknown.

The existing `plugin.action` Disconnect and `plugin disconnect INSTANCE
REVISION OPERATION [CONNECT_OPERATION]` accept an optional original Connect
operation ID. The runtime ties it to the currently admitted Connect and its
original revision within the authenticated local owner and daemon instance.
An accepted stop request returns `accepted:true` with both operation IDs and
the original revision. The original owner then checks cancellation before
intent, spawn, each bounded readiness attempt, and final commit. Its final
`cancelled` response represents verified Off at the new revision. Unverified
cleanup uses `manual_recovery_required` and can carry the same stop evidence.
A stop request that loses the commit race returns `conflict`. A fresh
ordinary Disconnect is available after reviewing the committed connection.
The panel retains the original Connect to reconcile a lost reply.
For addressed Disconnect, CLI exit 74 reports refusal before submission and
exit 73 reports a lost or invalid acknowledgement.

When a verified same-boot managed Stop fence blocks ordinary daemon startup,
the daemon exits with status 78. The packaged user unit keeps the failure
visible and skips automatic restarts for this status. The fence remains in
place, and other startup failures keep their existing restart policy.

### Fresh local runtime observation (v1)

`runtime.observation` takes empty params; fixed CLI
`omavless runtime observation`. The committed native owner holds the migration
lease across the desired read and bounded host observation, then rechecks both
desired intent and exact ownership. Schema v1 `local_runtime_observation` keeps
cached lifecycle state separate from fresh facts. `availability: unavailable`
has null facts, never fabricated zero counts. Facts contain no profile identity
or controller path. Strict visible process/TUN counts and PID-authenticated
configuration verification do not prove service/TUN ownership, routes, DNS or
internet access; those verification flags remain false. See
[`R5_NATIVE_RUNTIME_OBSERVATION.md`](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/R5_NATIVE_RUNTIME_OBSERVATION.md).
This additive method leaves `ui.snapshot` v1 unchanged.

The paired native candidate also returns optional `coreDiagnostics` (null before
an owned child has been captured). Its fixed scope is
`latest_owned_core_log_counts`: `dnsErrors`, `tlsErrors`, `timeoutErrors`,
`connectionErrors`, `otherWarnings`, `oversizedLines` are saturating unsigned
32-bit counts of classified log lines, not failed connections. `readFailed`
means collection failed; `finished` means the collector ended, not that VPN
cleanup succeeded. `incomplete` marks a read failure or a bounded shutdown before
EOF. Zero counts never prove Internet/DNS health. Older responses
without this field remain accepted by the paired frontend.

Capture uses an anonymous local socket pair, a nonblocking bounded drain and
at most 4 KiB per log line. Oversized records are discarded in full; invalid
UTF-8 is processed as bytes. Only fixed categories/counters leave the collector;
no log text, URLs, credentials, profile names or hostnames are journaled, stored
or sent over IPC. Counts survive stopping the latest child, reset on the next
spawn or runtime restart, and are not a per-profile history. Unknown log formats
may be unclassified. A bounded final drain can omit trailing data on shutdown.
Reading these counters performs no network request or lifecycle mutation and
does not raise any `verification` flag. This is diagnostic evidence, not a
replacement for an explicit HTTPS test or a reason to mark the plugin red.

### Private UI metadata read (v1)

`ui.snapshot` takes empty params; fixed CLI `omavless plugin snapshot`. It
requires committed native ownership and reads one canonical private store and
desired intent under the migration/store lease. The result has schemaVersion1,
runtime `instanceId`, separate desired intent and `lastKnownActual`, explicitly
unavailable live health, existing safe profile/subscription projections and
stored startup/onboarding/routing metadata. The ordinary response revision is
unchanged. This is private same-user UI data (IDs/display names included), not
a shareable support report; credentials/endpoints/configuration are excluded.
It does not implement legacy QML status or switch the frontend. See
[R5_UI_METADATA_SNAPSHOT.md](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/R5_UI_METADATA_SNAPSHOT.md).

### Connection and routing methods

The selected0.9.9 [user DNS preset candidate](../development/USER_DNS_PRESETS.md)
adds enum-only `dns.configure` and private `ui.snapshot.dns` saved intent/template
classification. It is an independently Off-gated store-only operation; arbitrary
URLs, hot reload and privileged DNS policy are not part of this method.

- `connection.connect` with opaque profile ID and optional mode;
- `connection.disconnect`;
- `routing.set_mode`;
- `routing.set_preset`;
- `routing.custom_rules.list/add/delete`;
- `routing.check`, `routing.refresh_providers`;
- `startup.get`, `startup.configure`.

There is no generic `run-core`, `systemctl`, controller-forward, process or shell
method.

`routing.refresh_providers` uses the existing instance-bound long-operation
registry and scheduler, not an extended unary timeout or another job owner.
Its exact start fields are `instanceId`, `operationId`, optional
`expectedRevision`. Fixed CLI: `routing refresh-providers INSTANCE OPERATION
[REVISION]`. `operations.get/cancel` are unchanged. One active operation across
subscription batches and rule updates is allowed; both share the ordinary
mutation-ID collision namespace and 128-terminal FIFO. The projection's fixed
method discriminant is now either `subscriptions.refresh_all` (total <=64) or
`routing.refresh_providers` (total <=256). Existing subscription projections
are unchanged; clients must negotiate capabilities before starting new methods.

Start requires exact committed native ownership and canonical connected Rule
state. It snapshots revision, desired generation/state and exact private
store/active-config digests under the migration lease; controller I/O never
runs under that lease or the owner mutex. A detached discovery uses the shared
four-work pool and a three-second budget before final fenced admission. Busy
pool, malformed/empty remote-provider set or stale completion reserves no
operation ID. Exact retries replay before discovery. The complete provider map
is validated and only HTTP vehicles produce internal percent-encoded PUT
targets; client names, URLs, paths, headers and deadlines are forbidden.

Sequential provider PUTs share that pool, each bounded to 60 seconds and the
worker bounded to 30 minutes including permit wait. Cancellation is cooperative
between requests, so an in-flight call may take its remaining budget. Before
each step the owner rechecks exact revision, desired/store/config snapshots
and ownership without controller reads; detached transport validates the
original Unix socket device/inode and peer PID after connecting, before any
request bytes. A replacement controller never receives a stale job's PUT.

Completion rechecks those snapshots under the short final lease and closes
cancellation through the existing registry fence. Accepted cancellation returns
without another controller check; otherwise a nonblocking socket/peer identity
proof precedes writing `rulesUpdatedAt` through the compensated
private-store writer. Successful non-empty completion advances revision once.
The stamp advances monotonically (`max(now, previous + 1)`); exhaustion fails
closed. This corrects the legacy equal/backward-clock ambiguity. No profile,
desired connection or active configuration changes accompany the stamp.

PUT effects are not transactional: successful remote refreshes survive later
provider failure, cancellation, timeout or ownership change. Such outcomes
never stamp the current store or claim that the core cache was rolled back.
Ordinary provider failures still allow bounded remaining targets to be tried.
Cancellation wins over an in-flight error when ownership/snapshots are still
valid; stale/unsafe ownership fails closed instead of publishing a cancelled
result under an unproven owner. Uncertain local timestamp-write compensation
requires manual recovery. Public operation results contain only bounded counts
and fixed errors, not provider names, URLs, raw core errors or controller paths.

`routing.set_preset` accepts required `preset` from exactly
`roscomvpn-default`, `china-cn-direct`, `iran-ir-direct`; optional boolean
`keepMode` (default false), `operationId` and `expectedRevision` only.
The fixed CLI is `routing preset PRESET [keep-mode]`. Templates are the exact
checked-in packaged bundles embedded at build time, never caller YAML, paths,
downloads or arbitrary config merges. First-run selection sets Rule mode;
settings selection explicitly preserves the canonical desired mode.

The native owner prepares one compensated template/store/desired transaction
under the shared migration lock and exact ownership/revision fence. It checks
all snapshots before effects and uses private exact-byte replacement for the
fixed template plus the existing private store writer. Mode rollback restores
the previous intent at a later desired generation, never rewinds generation.
If only the preference changes, no core restart occurs; exact no-op and replay
perform no duplicate write or host work. A template or desired-mode change
uses the existing active replacement transaction, with exact old policy/mode
recovery on ordinary failure and a hard manual-recovery barrier on ambiguity.
The files are individually atomic, not a fictitious cross-file filesystem
transaction; incomplete/externally changed compensation fails closed.

Before the first member write, a fixed private `0600`
`$XDG_STATE_HOME/omavless/routing-preset.pending.json` (under the same fallback
directory as `desired.json`) is durably published with create-if-absent and
directory fsync. It contains only schema version and a fixed transaction-kind
tag, not private snapshots, IDs or paths. It remains present through core
verification. Only the original live transaction may remove its unchanged
marker, after verifying every committed member or every restored member and
successful old-core recovery; removal is directory-synced. Failed old-core
recovery retains the marker even if file restoration succeeded.

Any remaining marker, including malformed/unsafe entries or an unreadable
path, blocks common mutation admission (before replay) and native startup
reconciliation with `manual_recovery_required`, before lifecycle effects.
Restart never infers whether the interrupted change committed. This is a
durable refusal barrier, not a cross-file journal or automatic repair. There
is deliberately no IPC/CLI command to remove it. Recovery requires separate
operator verification of the fixed store/template/desired state and owned
runtime; merely deleting the marker is not an accepted recovery procedure.
The shared migration lock excludes other cooperating writers throughout.
Same-user external filesystem tampering remains outside that exclusion guarantee.

An absent first-run template is an explicit absence snapshot, not an error or
permission to overwrite a racing file. Publication uses private atomic
create-if-absent; rollback removes only this attempt's exact candidate and
syncs the directory. Existing or changed files are never unlinked. Unlike the
legacy helper's eager default-template write, failed native onboarding restores
the original absence rather than leaving an unrequested default behind.

Success is only `{"accepted":true}`. No template/private destination appears
in the ordinary result. Python's template mode is a legacy input; after native
ownership the canonical desired mode is authoritative for `keepMode`. The
installed Python/QML owner is unchanged by this semantic prerequisite.

`routing.custom_rules.list` accepts exactly empty `params` and returns the
explicit private editor payload `{version:1,rules:[{id,kind,value,action}]}`.
The fixed semantic CLI spelling is `routing rules`. Original store order and
opaque rule IDs are preserved; only the four listed fields are projected.
The existing strict store/rule parser bounds the list at 128 records and each
rule value at 1024 bytes. There are no caller paths, filters, pagination,
mutation/replay fields, raw Mihomo objects or arbitrary configuration inputs.
The bounded list fits the ordinary response frame; clients still enforce the
global v1 frame bounds.

Rule destinations are private user configuration, not shareable diagnostics.
This explicit same-user response may carry them; status/capabilities must not.
Clients display values as plain text and must not log the response or translate
user content. Non-formatable domain wrappers retain this classification until
explicit response projection. The read holds the migration lock while checking
exact committed native generation, private file policy and the complete store.
It neither increments revision nor changes data, desired state or the core.
Rollback/stale ownership rejects access. Read-only legacy-owned daemons do not
advertise this capability. This list alone does not switch the installed
routing-tools UI.

The native mutations are exact `routing.custom_rules.add` with required
`kind`, `action`, `value`, and `routing.custom_rules.delete` with required
opaque `ruleId`. Both accept only optional `operationId` / `expectedRevision`.
Kinds are `domain`, `suffix`, `ipcidr`; actions `proxy`, `direct`, `reject`.
Values use the existing canonical domain/network parser and a 1024-byte input
cap. The owner generates IDs; callers cannot supply IDs for add, paths, shell,
template YAML or host observations. The 128-rule cap and duplicate canonical
kind/value rejection apply independently of action. Order and unrelated store
metadata survive; missing delete is `not_found`, duplicate add is `conflict`.

Fixed CLI spellings are `routing rule-add KIND ACTION` (private value through
bounded stdin) and `routing rule-delete RULE_ID`. Success is only
`{"accepted":true}` at the committed revision; refresh the explicit private
list afterward. Canonical intent plus revision form a domain-separated digest;
equivalent input retries never regenerate IDs or restart twice.

Both use the shared mutation/replay coordinator, exact native-generation fence,
migration lock and compensated private atomic writer. Trusted desired state and
fresh owned-runtime observation decide whether a config-affecting change needs
the existing active replacement quiesce/commit/recover transaction. Disconnected
changes write only the store. Candidate failure restores exact old bytes and
recovers the old config; uncertain cleanup/restoration is a hard
`manual_recovery_required`. Legacy `activeId` never proves liveness. Python
remains the installed routing-tools owner until the separate frontend cutover.

The v1 connection mutation parameters are exact objects:

- `connection.connect`: required `profileId`; optional `mode`, `operationId`
  and `expectedRevision`;
- `connection.disconnect`: optional `operationId` and `expectedRevision` only;
- `mode`, when present, is exactly `rule`, `global` or `direct`; omission keeps
  the current durable desired mode rather than guessing from host state;
- `profileId` must use the bounded internal record-ID syntax already enforced
  by the private store; URIs and arbitrary remote text are never accepted here;
- unknown method-specific fields are rejected before queueing.

Connecting a different profile while the current owned connection is verified
healthy uses the same compensated replacement as a connected mode change.
An identical profile/mode request is a no-op. Candidate failure restores the
previous profile/mode at a later desired generation or reports manual recovery;
compatibility-pointer commit failure must restore the previous connection as
well as the store before reporting `transition_failed_restored`.

The v1 routing-mode mutation is `routing.set_mode` with required `mode` and
optional `operationId` / `expectedRevision`. It uses the same three exact mode
values and the same replay/revision rules. While disconnected it changes only
durable desired state. While connected it replaces the one owned core and, if
the candidate fails, restores the previous profile/mode at a later generation
or returns `manual_recovery_required`; it never reports success from a UI-only
selection change.

The operation replay digest covers method, profile ID, explicit/omitted mode
and explicit/omitted expected revision. It excludes `operationId` itself and
uses a fixed 32-byte SHA-256 value, so the bounded cache never retains the
private action payload. This parser was originally an offline foundation; the
current Rust owner registers these operations through the existing coordinator.
WG/AWG execution remains constrained by the managed-subset contract and its
separate exact installed/live gates.

The v1 local-profile mutation parameters are also exact objects:

- `profiles.rename`: required `profileId` and `name`; optional `operationId`
  and `expectedRevision`;
- `profiles.favorite`: required `profileId` and boolean `enabled`; optional
  `operationId` and `expectedRevision`;
- `profiles.delete`: required `profileId`; optional `operationId` and
  `expectedRevision`;
- `profileId` uses the same bounded internal record-ID syntax as connection
  mutations, and unknown fields are rejected;
- rename input is non-empty UTF-8 and at most 320 bytes at the protocol
  boundary. The private-store domain layer then removes control characters,
  trims surrounding whitespace and enforces the canonical 80-character name
  limit before any write;
- provider-managed rename/delete restrictions, uniqueness and pointer/startup
  repair remain private-store domain semantics rather than protocol guesses.

Profile replay digests are domain-separated from connection digests and cover
the method, profile ID, rename text or favorite boolean as applicable, and
explicit/omitted expected revision. They exclude `operationId`; the request
object and digest types deliberately provide no formatting or serialization of
private fields.

The offline profile owner foundation now composes that parser with the shared
mutation coordinator and a prepared exact-byte store transaction. It holds the
established migration lock shared with Python across preparation, trusted
lifecycle observation, every store write and all compensation. The byte check
guards unexpected edits inside that exclusion boundary; it is not claimed as a
standalone lock-free filesystem CAS. A shared-lock acquisition failure occurs
before preparation or observation and retires the coordinator slot without a
replay-cache entry or revision change; an identical operation-ID retry may
therefore execute after transient contention clears. Favorite and inactive
rename/delete are store-only. Active status comes only from durable desired
state plus a fresh owned-runtime observation; the legacy store's
`activeId` and client input are never liveness authority. Active rename keeps
desired connected while it quiesces the owned core, commits the candidate and
recovers it; a recoverable failure restores the exact old bytes and old runtime.
Active delete first commits durable disconnect and verifies no owned core/TUN,
then deletes; any result other than a verified changed commit restores and
reconnects the old profile. Unexpected store bytes, incomplete cleanup or
failed compensation becomes
`manual_recovery_required`. The offline/unregistered restriction describes the
original foundation, not the current registered Rust owner. Current profile
mutations retain these coordinator/transaction boundaries; the WG/AWG managed
subset and its installed/live gates remain separate from private-data support.

The v1 subscription mutation parameters are exact objects:

- `subscriptions.add`: required `name` and `url`; optional `operationId` and
  `expectedRevision`;
- `subscriptions.update`: required `subscriptionId`, `name` and `url`; optional
  `operationId` and `expectedRevision`;
- `subscriptions.delete`: required `subscriptionId`; optional `operationId` and
  `expectedRevision`;
- `subscriptionId` uses the existing bounded internal record-ID syntax. Add
  never accepts a client-selected/generated ID;
- name input is at most 320 UTF-8 bytes and must normalize, using the private
  store's control-removal/trim rules, to 1..80 Unicode scalar values;
- URL input is at most 8 KiB and must pass the canonical subscription URL
  validator before it can become fetch intent;
- generated subscription/profile IDs, fetched entries, timestamps, service
  liveness, filesystem paths, commands and other host observations are not
  request fields. Trusted owner stages supply them after bounded fetch and
  before one atomic store transaction.

Subscription replay digests are domain-separated from connection and profile
digests. They cover the method, normalized name/URL and subscription ID where
applicable, plus the presence and value of `expectedRevision`; `operationId`
is excluded. The private intent/request types have no `Debug`, cloning or
serialization implementation. Native socket add/update first perform a
reservation-free ownership/revision/manual-recovery preflight, then run at most
four bounded provider fetches outside the owner mutex and migration lock.
Finalization re-parses and re-admits the original request before decode/commit,
so concurrent disconnect or ownership change wins and stale fetched data is
discarded. Delete remains a local serialized store/lifecycle mutation.

Once registered, successful profile mutations use the same exact bounded
`{"accepted":true}` result and committed revision as connection mutations;
clients obtain the resulting safe metadata through `profiles.list`. No private
record data is returned from the mutation response.

Successful v1 connection mutations return the exact bounded result
`{"accepted":true}` at the committed revision; clients fetch `status.get` for
the resulting lifecycle state. An exact `operationId` + digest retry returns
that cached response before current-revision preconditions are evaluated.
Different input under the same operation ID remains `conflict`. The internal
request-to-owner response binding remains offline until production dispatch can
load a committed `rust` ownership marker and the full cutover transaction is
accepted.

### Diagnostics and traffic

The native live-rule checkpoint registers `diagnostics.summary`,
`diagnostics.rules` and `diagnostics.providers` with exact empty parameters.
Fixed CLI commands are `diagnostics summary|rules|providers`. Summary returns
`{version:1,rules:ROWS,providers:ROWS}`; individual reads include only their
respective collection. Each ROWS contains `total`, `shown`, `truncated`, `items`.
Rule rows contain `type/payload/target`; provider rows contain
`name/behavior/ruleCount/updatedAt/status/refreshable`, preserving the current
frontend presentation contract. Targets are only DIRECT/REJECT/VPN.

Only an exact committed, connected native owner serves these reads. It captures
strict-store private redaction inputs and revision under the shared lease,
releases both owner and migration locks for controller I/O, then revalidates
ownership/revision/redaction state before releasing results. An intervening
disconnect wins and the stale result is discarded with `conflict`. The existing
four-work permit pool is shared with subscription fetches, leaving client slots
for status and urgent disconnect. No background sampler or cache is added.

Only the fixed same-user `0700` native runtime directory and its `0600`
`mihomo.sock` are used; Unix peer credentials are verified. There is no TCP,
caller path, arbitrary endpoint, authorization/header or forwarding parameter.
Private redaction inputs are capped at 512 fragments and 64 KiB total; an
oversized private snapshot makes the entire diagnostic unavailable, never a
partially redacted result. Individual controller text above 8 KiB is replaced
wholly with `[redacted]`. Projection checks the shared deadline between rows,
and completion checks it again after owner revalidation before publication.

The whole controller phase has a three-second deadline (including both summary
GETs), nonblocking connect admission and the existing 512-KiB raw response cap.
Core errors never echo raw bodies. Rule rows are capped at 2,048 / 160 KiB;
providers at 256 / 64 KiB, with explicit truncation so combined results fit
v1's 256-KiB envelope. This is a documented narrowing of Python's larger output
budget, not silent JSON truncation.

Projection strips unknown fields, reduces policy groups to categories, removes
URI-looking strings and UUIDs, and redacts known private names, IDs, links,
endpoints and credentials from the strict canonical store. Public rule-set
names and rule destinations remain useful diagnostic metadata; do not assume
arbitrary user rule destinations are anonymized browsing history. The current
installed QML/Python launcher is unchanged. Provider refresh, route checking,
traffic and profile testing remain separate operations.

- `diagnostics.summary`;
- `diagnostics.rules`, `diagnostics.providers`;
- `diagnostics.export` — returns redacted content, not arbitrary daemon file
  write;
- `traffic.summary`;
- `traffic.connections`, `logs.read` — explicit bounded/paged local views.

No unbounded log tail is part of v1. Any stream uses a separate connection,
bounded queue and drop/count marker so stalled clients cannot backpressure
lifecycle work.

### Native route-check fast paths

`routing.check` accepts exactly `{"query": "destination"}` (at most 1024 input
bytes); CLI `routing check` reads it from bounded stdin, never an argument.
The committed native owner validates the current private store and returns the
existing version-1 route result for global/direct modes, ordered custom-rule
matches, and disconnected unmatched queries. It performs no DNS or network I/O,
does not mutate state, and is unavailable after owner-marker revocation.

Queries are canonical domain names or IPv4/IPv6 addresses. Scoped IPv6 is
intentionally rejected: a client query must not choose a host interface.
Mapped IPv6 query output uses the established hexadecimal suffix form
(`::ffff:c000:201` for the synthetic `::ffff:192.0.2.1`). Python3.14 changed
its display to dotted suffixes; the parity oracle explicitly normalizes only
that equivalent query-address spelling and tags those comparisons. Routing
outcomes, rule payloads and all other fields remain exact comparisons.
Result query and matching custom-rule payload are explicitly private local UI
data, not diagnostic/log/export fields. Errors never echo the query.

Connected Routing-mode queries without a custom-rule match use a bounded native
observation only when the committed owner can prove its live core identity and
the accepted local proxy connection. Otherwise they return
`capability_unavailable`, never a guessed match. This does not change the pure
fast paths above. See [route observation acceptance](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/R5_ROUTE_OBSERVATION.md).

The detached operation shares the four-work admission cap with other bounded
controller/provider work and has a three-second total deadline. No controller or
TCP I/O holds the owner mutex or migration lease. Revision, exact desired state,
private-store bytes, active-config bytes, owned PID and private redaction inputs
are snapshotted and rechecked before publishing. Changed state discards the
result. Urgent disconnect is not held behind probe I/O; dropping the probe closes
it on every completion/error, with expiry providing bounded cancellation.

Only the fixed private Unix controller is used, with same-user permissions and
SO_PEERCRED UID/PID matching the parent-owned core. The mixed port is read from
that controller, never supplied by a client. After connecting to IPv4 loopback,
the runtime proves the server-side established TCP tuple belongs to that PID
using bounded proc inode evidence **before sending the query**. Unreadable proc
evidence fails closed. Installed file capabilities currently prevent that proof
on this guest; #178's packaging/ownership gate remains independent. No production
binary copying, capability removal or security relaxation is permitted.

The only sent bytes are a fixed HTTP CONNECT and Host for the canonical query at
port 443. There is no TLS/application body, arbitrary URL, caller port, socket
path, header or command. Controller connections must match source/inbound
loopback addresses, source/inbound ports, destination/443, TCP and HTTPS-CONNECT
type. Destination-only matches and global rule hit counters are not evidence.
Ambiguous/unknown chains, oversized observations and unobserved short-lived
rejects fail closed. Public policy categories are DIRECT, REJECT or generated
PROXY; raw chains, process data and connection IDs are never returned. Rule text
is bounded/redacted; query remains explicit private UI data, never shareable
diagnostics. The legacy Python reference's unsafe global-hit fallback is removed
in the same checkpoint, rather than preserved as a migration oracle bug.

### Shareable native configuration report

`diagnostics.export` accepts exactly empty params; fixed CLI spelling is
`diagnostics export`. It returns redacted JSON content, never a daemon write or
caller path. Schema version 1 has fixed scope `native_configuration`, bounded
`configuration` counts/preferences/update facts, runtime implementation/version,
explicit `lastKnownState` and `routingTransactionPending`, and `coverage`
booleans. No profile/record/provider identity, destination, credential or private
path is present. The complete result is below 4 KiB independent of store size.

Only the exact committed native owner serves it, holding the migration lease
through complete strict-store validation and projection. It performs no host or
controller I/O and changes no revision/state. Lifecycle is explicitly last-known;
coverage marks live host observation, controller queries and login activation as
unverified. Stored startup settings are not effective legacy-unit enablement.
See [the support checkpoint](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/R5_SUPPORT_DIAGNOSTICS.md) for the Python
subset differential and fields still awaiting migration. This is distinct from
live-rule `diagnostics.summary` and cannot replace full host diagnostics yet.

### Onboarding completion

`onboarding.complete` accepts only optional `operationId` and
`expectedRevision`. The fixed CLI is `omavless onboarding complete`; no caller
boolean, reset, path, profile or startup policy is accepted. Only an exact
committed native owner advertises it. Success is `{"accepted":true}` and sets
only the normalized private store's `onboardingComplete` flag. Already complete
is a semantic no-op with no write or revision bump. Exact replay returns the
cached result; stale revisions, shared operation-ID collisions, revoked
ownership and the durable preset recovery barrier retain ordinary semantics.

The shared migration lock spans strict store validation, compare-before-write
and compensation. An uncertain changed write restores exact original bytes;
unprovable restoration blocks all mutations with `manual_recovery_required`.
There is no host observation, core restart, desired-state mutation or login
activation. Python's installed onboarding remains unchanged until the bridge
cutover; this method adds no UI reset or generic settings-write API.

### Host readiness

Rust migration adds a semantic host-readiness boundary without exposing package
manager commands:

- runtime/core installed/available state;
- TUN privilege readiness;
- runtime service provisioning readiness;
- bounded host/doctor remediation code/text.

Arch and NixOS may implement those checks differently; the API stays semantic.

## 6. Errors, revisions and mutation serialization

Stable machine codes are UI-localization keys. Messages are bounded English
fallbacks and may not include raw backend/core/controller/provider output.

Reserved categories include:

```text
invalid_request
unsupported_version
unknown_method
invalid_argument
not_found
conflict
busy
capability_unavailable
dns_pair_required
permission_denied
core_rejected
subscription_unavailable
transition_failed_restored
manual_recovery_required
daemon_restarting
internal_error
```

`manual_recovery_required` is always hard failure, never silently rendered as
ordinary disconnected.

`dns_pair_required` refuses a new supported connection before stopping an
existing owner when the explicitly selected managed DNS pair is absent or
invalid. It carries no private package path or profile data.

`subscription_unavailable` identifies a subscription transport/download failure,
not a Mihomo lifecycle rejection. It is an additive native error category;
matching frontend parsers and EN/RU catalogs must ship with the runtime. Raw
URLs, HTTP bodies and TLS errors remain private. Contextual subscription
feedback must not masquerade as a new Connect failure or suppress recovery.

Every committed state change increments daemon `revision`. Mutations may carry
`expectedRevision`; mismatch returns `conflict` before side effects.

All mutations enter one runtime-owned queue. At most one lifecycle/store commit
is active. Urgent disconnect may move ahead of queued work but does not interrupt
an unsafe atomic phase. Fetches/probes snapshot state, perform bounded I/O and
compare-and-commit afterward.

Retryable mutations may carry client `operationId` (1-64 ASCII). The daemon
keeps a bounded per-instance result cache without storing credential-bearing
request bodies. Same ID + same digest returns prior result; same ID + different
input returns `conflict`.

## 7. State classes

### Persistent private configuration

Retain `~/.config/omavless/` and current private atomic/mode-`0600` rules during
migration. T1/R5 must not create a second canonical store.

### Desired state

`$XDG_STATE_HOME/omavless/desired.json` (default
`~/.local/state/omavless/desired.json`) is mode `0600` below mode `0700` state
directory. It stores only intent needed across restart:

- connected/disconnected;
- opaque profile ID;
- requested mode;
- schema version/generation.

No URI, endpoint, password, key, subscription URL, controller secret, Arch
package-manager state or generation-specific Nix store executable path belongs
there.

### Actual state

`starting`, `connected`, `reconnecting`, `failed`, `stopping`, `disconnected`
lives in runtime and may be mirrored in bounded disposable runtime snapshot.
Socket disappearance never proves safe disconnection.

### Caches/high-volume data

- replaceable data below `$XDG_CACHE_HOME/omavless/`;
- bounded traffic/connection/event data in memory;
- credential-safe operational journal;
- explicitly generated redacted diagnostic exports;
- no raw log/high-volume telemetry appended to desired/profile state.

## 8. Restart and stale-client behavior

At start, Rust runtime acquires ownership, loads/migrates state, then inspects
owned service/process/controller/TUN before accepting mutations.

- desired connected + matching healthy core -> adopt, publish `connected`;
- desired connected + owned core absent -> `reconnecting`, one bounded recovery;
- desired disconnected + owned core running -> stop and verify cleanup;
- inconsistent/foreign ownership -> do not kill; block with remediation;
- multiple owned cores/TUNs -> `manual_recovery_required`, no arbitrary choice.

Clients use `instanceId` + revision to detect restart. In-flight connection loss
has unknown outcome; reconnect, read status and retry only with operation ID.

## 9. Close, quit, disable, remove and stop

Owner-directed local contract amendment, 2026-09-10: **Full Quit is an explicit
shutdown action, not UI close**. A local native implementation now exists;
installed CLI/Service connected and disconnected gates pass. Human keyboard
and authorization-rejection gates remain pending. See the
[candidate evidence](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/R5_NATIVE_FULL_QUIT.md); this is not a shipped capability.

- **Close panel** — UI only.
- **Close TUI/terminal** — client only.
- **Disconnect** — persist desired disconnected and stop/verify owned core.
  Explicit cleanup may use a retained, identity-verified owned process handle
  even when controller readiness or profile matching is unavailable. It never
  selects a PID/interface from a foreign inventory. Success still requires a
  fresh empty-owned-state proof and committed compatibility pointers. Only a
  connection-failure latch can be cleared this way; store/cutover/pending-preset
  barriers, migration locks and instance/revision fences remain mandatory.
- **Close UI** — close selected UI only, including ordinary client exit.
- **Quit OmaVLESS / Turn off OmaVLESS** — explicitly confirmed full shutdown
  from Settings: disconnect and verify owned core/TUN cleanup, stop the native
  runtime, then disable the Omarchy plugin. Preserve installed packages, private
  profiles/subscriptions, routing preferences and other settings.
- **Disable plugin** — explicit Omarchy frontend cleanup; after runtime cutover
  it performs documented disconnect/disable transition but does not uninstall
  standalone package.
- **Remove plugin** — same tunnel-cleanup intent, then remove Omarchy frontend
  and legacy generated integration only.
- **Stop runtime** — administrative or the verified final runtime step of Full
  Quit; semantic CLI refuses while
  desired state is connected unless disconnect is explicitly requested first.

Closing UI never substitutes for disconnect/Full Quit/disable/remove. Panel
close, shell reload, terminal exit and lost clients must not invoke Full Quit.

### Re-enable after verified shutdown

Re-enabling the frontend does not imply starting the application or connecting
a VPN. A proven stopped committed installation offers **Start OmaVLESS**, not
reinstall or an empty-profile claim. Its fixed native `app start` leaves unit
enablement and startup preferences unchanged and never sends Connect. Read-only
eligibility is advisory: the action rechecks canonical package/units, owner and
migration admission, desired Off, pending barriers and current-manager receipt.
Without a consumed receipt, configured startup Off is required and only the
real packaged login-preparation service runs first. Its result is re-admitted
under leases before runtime start. No lock spans a child service start; no
receipt is fabricated and no uncertain start is automatically retried.
Fresh authenticated runtime facts, fixed-unit peer PID and installed executable
identity are required before reporting readiness. Each unary reply uses its
authenticated stream; status is bracketed by two Hello replies with the same
nonempty instance and revision, and all three authenticated peers must be the
same fixed-unit PID. The canonical status reply has no instanceId; do not invent
one in readiness fixtures or silently expand the public protocol to fit a client.
An actual native-dispatch regression retains that wire shape. Independently authorized
concurrent actions/manual offline writes are not an atomic no-connect guarantee;
a post-start observation is not rollback or proof that no such action occurred.
The frontend keeps the existing stopped-broker setup path ahead of application
start when both are stopped. It must not make that stricter repair action
unreachable by starting the user service first; no broker guard is relaxed.

### Full Quit ordering and failure boundary

1. Show confirmation explaining that VPN, runtime and plugin will stop, while
   installation and private settings remain. Cancelling has no lifecycle effect.
2. Use the one native owner to persist disconnected intent and drain/revoke its
   background work. Serialize against reconnect/mode/profile mutations; an
   earlier disconnected observation is not permission to stop a newly connected
   successor. Retain ownership/instance/revision fences through the shutdown
   boundary, with no competing client-side VPN state machine.
3. Verify owned primary and auxiliary Mihomo children, TUN and live controller
   cleanup. Unknown facts, foreign ownership, failed authentication, denied
   authorization and `manual_recovery_required` are not successful shutdown.
   Both runtime and final CLI verification use the native configured/retained
   TUN scope: an unrelated Tailscale interface is not our cleanup target. Unknown
   configuration retains conservative whole-inventory checks; configured-name
   collisions and retained interface-identity changes are not ignored.
4. Stop and verify the fixed native runtime through the bounded host integration.
   Verify that its service/login integration cannot immediately respawn or
   reconnect as a side effect of this action. Do not delete package-owned units,
   reset private startup preferences or hand ownership back to Python.
5. Only after the preceding checks succeed, disable the fixed OmaVLESS plugin
   through supported Omarchy integration. This is not package removal or an
   operation on other plugins. Re-enabling the plugin is a separate explicit
   user action, not an automatic retry of the old connection request.

Keep the initiating UI visible with a bounded safe error if disconnect, cleanup
or runtime stop fails or is uncertain. A failed final plugin-disable step also
remains visible where the shell permits it; do not report success without
verification. Already completed disconnect must not be undone by reconnecting
merely to conceal a later failure. Socket disappearance alone never proves
runtime/core cleanup. Return stage-specific facts for safe retry/recovery,
without credential-bearing raw host errors.

This is a fixed-purpose native shutdown contract. It authorizes no arbitrary
shell command, caller-selected service/plugin/path/PID, privileged IPC or generic
`systemctl` passthrough. The Settings action is enabled only for an implementation
which can prove the native-owner and cleanup requirements; legacy/preparing or
unsupported states show an explicit unavailable/remediation outcome.

## 10. Python -> Rust migration and ownership cutover

The control-plane migration follows R0-R6; T1 is the R5 ownership cutover.

### Stage 0 — current Python plugin owner

QML starts bounded `backend.py` commands. Python owns store/config/service/Mihomo
lifecycle. This is current production and rollback reference.

### Stage 0R — Rust parity layers, Python still owns production

R0-R4 may add Rust crates/binary test surfaces while Python remains canonical
runtime owner. No Rust process may independently own the tunnel.

Each migrated subsystem gains language-neutral/differential evidence. New large
backend features should prefer the Rust layer once their owning stage exists.

### Stage 1 / R5 — Rust package introduced, legacy owner still active

The standalone package installs the Rust `omavless` executable, CLI and runtime
unit. Runtime ownership is not switched merely because the package exists.

A bounded preflight validates:

- current store/schema;
- service/controller/TUN ownership;
- core/host readiness;
- control protocol compatibility;
- no stale generation-specific executable path.

Preflight opens no competing canonical runtime if it cannot acquire ownership.

### Stage 2 — explicit Rust cutover transaction

While holding the shared migration ownership lock:

- the shared lock is the existing same-user
  `$XDG_RUNTIME_DIR/omavless.<uid>.lock`, reused by both the legacy Python
  operation path and Rust migration tooling;
- the durable ownership marker is the bounded private
  `$XDG_STATE_HOME/omavless/ownership.json` (or the documented HOME fallback),
  with explicit `legacy`, `cutoverPreparing`, `rust` and
  `rollbackPreparing` phases;
- an absent marker means legacy ownership for compatibility; an invalid,
  unsafe, stale or preparing marker fails closed and requires an explicit
  resume/rollback decision.

1. quiesce new legacy mutations;
2. inspect current service/controller/TUN ownership;
3. write bounded desired state from consistent current state;
4. persist the exact `cutoverPreparing` generation and stop the legacy owner;
5. release the migration lock for one bounded candidate bootstrap;
6. the Rust runtime acquires that lock, validates the exact preparing
   generation, reconciles a mutation-free candidate, and releases the lock;
7. verify `system.hello`, `status.get` and host observation against the same
   candidate instance and immediate target Rust generation;
8. reacquire the migration lock and revalidate the exact preparing marker;
9. switch the plugin compatibility bridge to semantic Rust CLI/socket;
10. mark Rust runtime ownership, after which that same candidate may expose
    mutations.

This generation-fenced handoff is the only exception to continuous migration
lock ownership. A runtime merely started during `cutoverPreparing` stays
read-only until the explicit same-UID bootstrap. A write error is not proof
that a marker write failed: the coordinator re-reads durable marker state
before compensation. An exact committed Rust successor resumes Rust recovery;
an unchanged preparing marker may be compensated; divergent or unreadable
state requires manual recovery.

Any inconsistent state aborts without creating two owners.

### Stage 3 — plugin through Rust IPC

Direct Python lifecycle/store mutation is disabled after ownership marker
changes. The plugin uses packaged semantic CLI/API and requires compatible
hello/capabilities.

For one compatibility window Python may remain only as disconnected rollback or
parity oracle. It is not a fallback that can silently start a second tunnel
while Rust owns state.

### Stage 4 / R6 — Python runtime retirement

Before TUI implementation:

- every plugin-required production backend operation is Rust-owned;
- normal operation succeeds with Python unavailable;
- `backend.py` is not spawned by normal path;
- no venv/pip/Python package setup exists;
- regression corpora survive Python oracle removal;
- rollback/recovery is validated before legacy owner code deletion.

### Stage 5 / T2 — Ratatui client

Only after R6 does the production TUI attach as another client of the existing
Rust runtime. It cannot start another owner/core.

## 11. Distribution and host integration

The primary application package is `omavless` and exposes one native Rust
program. Host mechanics remain outside semantic API.

### Arch

Package owns stable executable/runtime unit; Mihomo stays separately packaged.
Reviewed file-capability setup may remain an Arch host implementation.

### NixOS

Package/module/wrapper must provide stable entry points and generation-safe
service/privilege behavior. Do not persist resolved `/nix/store/...` paths as
durable desired state and do not copy Arch `setcap` workflow onto immutable
store binaries.

### Omarchy

Marketplace plugin never downloads/builds/curl-pipes the runtime, invokes a
package manager silently or introduces sudo/pkexec. It detects the installed
compatible runtime and later exposes `Open app`:

```text
omarchy launch or focus tui --app-id=org.omarchy.omavless omavless tui
```

If launcher spelling changes in future Omarchy, only frontend integration
changes; control/runtime semantics remain stable.

If runtime is down, clients may ask user systemd manager to start the packaged
runtime under bounded deadline. They never start Mihomo directly as fallback.

## 12. Security invariants

- same-user private socket + peer credential verification;
- credentials only in explicitly sensitive methods, never ordinary status/event
  or logs;
- core controller secret remains behind runtime;
- strict JSON/schema/size/depth/time bounds;
- one mutation queue + one lifetime owner lock;
- no arbitrary shell/process/systemd/filesystem/controller-forward/privileged
  API;
- no sudo/pkexec normal runtime/client path;
- foreign VPNs/TUNs detected, never killed;
- R-stage parity tooling obeys credential privacy rules;
- K1 privileged design remains separate.

## 13. T1/R5 acceptance plan

T1/R5 is merge-eligible only when deterministic Rust/Python migration evidence
and exact-head host integration cover at least:

1. R1 protocol corpus parity and stable limits/errors;
2. accepted R2-R4 domain/OS behavior required for cutover;
3. plugin + CLI reading same revision;
4. conflicting mutation serialization with no lost update;
5. UI/client close leaving desired connected and one runtime/core/TUN healthy;
6. runtime restart adopting/recovering matching owned tunnel without duplicate;
7. inconsistent/foreign restart state blocking safely;
8. Quickshell restart/panel reopen without tunnel disturbance;
9. plugin disable/remove cleanup with no legacy owner left;
10. stale instance/revision rejection and reconnect;
11. malformed/oversized/deep/slow IPC rejection without lifecycle failure;
12. socket/owner/peer permission checks;
13. no credential/controller secret/private raw error in status/events/journal/
    argv/environment/shareable diagnostics;
14. package upgrade, pre-cutover removal and disconnected rollback;
15. exactly one canonical runtime/supervisor/core/TUN in healthy cases;
16. bounded readers/fetches unable to stall urgent disconnect;
17. connection loss during in-flight mutation + operation-ID retry without a
    second transition;
18. production plugin bridge proven against Rust owner before Python fallback is
    disabled;
19. confirmed Full Quit from connected and already-disconnected states leaves
    disconnected intent, no owned core/auxiliary/TUN/live controller, stopped
    runtime and disabled plugin; packages/private settings survive;
20. Full Quit cancellation, rejected authorization, concurrent reconnect, failed
    cleanup/runtime stop and failed plugin disable never silently hide uncertain
    VPN state or kill foreign processes; explicit plugin re-enable recovers the
    UI without replaying a stale connection request.

Arch and NixOS packaging/generation gates remain separate host evidence.

## 14. Deliberately open implementation choices

Rust is selected; the following remain implementation details until a concrete
slice needs them:

- exact crate decomposition;
- specific async helper libraries beyond the need for bounded async I/O;
- internal traffic ring/event representation;
- journal reader implementation;
- eventual core-supervisor unit rename;
- exact Arch/Nix package repository/maintainer path.

These choices do not reopen Python versus Rust. The accepted target remains one
Rust runtime/control plane and, after R6, a Rust Ratatui client.

## 15. T2 candidate additions — bounded probes and count-only reads

Development contract, 2026-09-24. These additive v1 methods belong to the
[T2 MVP candidate](../development/T2_MVP.md), not released 0.8.2. Clients must
negotiate capabilities rather than infer method availability from an unchanged
API version. Native ownership, private socket/peer checks, frame bounds and
shared mutation/operation collision rules are unchanged. This is not a new
runtime, a privileged IPC channel or a full C1 connection-list API.

### `profiles.probe` and `profiles.probe_results`

`profiles.probe` accepts exactly required `instanceId`, `operationId`, optional
`expectedRevision`, and optional `profileId`. An explicit profile ID means
exactly one current non-missing stored record; omitted ID means all current
non-missing profiles, including standalone and subscription-managed profiles.
IDs retain canonical store validation. A client cannot supply an arbitrary
list, URL, credentials, resolver, address, configuration, command, concurrency
or deadline. The runtime snapshots the selected private set under its ownership
lease, with the existing 256-profile cap.

The new method is a discriminant of the existing instance-bound long-operation
registry and supervised probe scheduler. It shares the one-active-job limit
with subscription/provider work, operation-ID collision/replay rules,
`operations.get`, and `operations.cancel`. Start acknowledges scheduling rather
than waiting for probe I/O. Projection fields/states are unchanged; `method`
is `profiles.probe`, progress total is at most 256, and successful measurement
does **not** increment the canonical revision. Empty all-profile selection is
a zero-target result, not a fabricated successful server measurement. A TUI may
decline to offer a start when no eligible rows exist.

The executor reuses the existing subscription-probe machinery: canonical
private profiles, bounded trusted-config resolver policy, at most four pinned
addresses per endpoint, at most 64 generated probe targets per chunk and one
owned auxiliary Mihomo child at a time. Its generated configuration has no
TUN and no TCP controller; the primary requested tunnel is not replaced.
Three fixed public HTTPS endpoints are tested through the private auxiliary
Unix controller. Each controller round has a ten-second exchange budget and a
fixed five-second core delay timeout; the enclosing DNS/permit/core job has a
30-minute ceiling. No caller can extend those limits. Existing shared work
admission and cancellation/cleanup fencing remain mandatory.

The per-profile delay is the median of accepted successful samples, rounded
to integral milliseconds with ties to even. It is not ICMP, packet loss,
system-DNS health or a complete connectivity verdict. `resolved:false` is
distinct from resolution succeeding but all HTTPS checks failing/timing out.
Progress may remain zero until completion because this adapter publishes its
collected profile results at the final fence; clients must not invent progress.
Terminal job success does not assert that each row is reachable.

`profiles.probe_results` accepts exactly `instanceId` and `operationId`.
Success is the explicitly private UI projection:

```text
{version: 1, profileId: ID_OR_NULL,
 results: [{id: RECORD_ID, resolved: BOOL, reachable: BOOL, latencyMs: INTEGER}]}
```

`profileId` is the requested ID or null for all profiles. At most 256 rows are
returned; each contains only those four fields, no name, endpoint, URI,
credential, controller path or raw error. Reachable means resolved with
`latencyMs` in 0..60000; an unreachable row has `latencyMs:-1`. A selected-ID
response has exactly that one target. IDs are private same-user correlation
data, not public diagnostic/log content.

The owner retains only the latest 16 successful probe-result batches in
memory, separate from the bounded terminal-operation receipts. Results do not
survive daemon restart. Before release, the owner rechecks exact instance,
revision, desired state and store/template/active-config digests; stale results
are refused rather than attached to a changed profile. The result method must
match the retained job kind: a subscription-result read cannot expose a
profile-probe result, or vice versa. Cancellation and uncertain auxiliary
cleanup retain the existing hard recovery barrier. Closing a TUI does not
cancel the owner job or remove that barrier.

### `runtime.connections`

This count-only semantic read accepts exactly empty `params`; the TUI calls it
directly through the private control client. The versioned result is:

```text
{schemaVersion: 1, scope: "owned_core_active_connection_count",
 availability: "observed" | "unavailable", count: INTEGER_OR_NULL}
```

An observed count is 0..4096. Unavailable always has `count:null`; disconnected,
missing/changed/unproven core, malformed/oversized response and failed host
observation are not converted into zero. An authenticated core response with
an empty list (or its supported null empty-list encoding) yields observed zero.

Only a committed owner with connected desired/actual state may attempt the
fixed `/connections` GET. It verifies current owned PID/configuration/profile
and managed-TUN facts before and after reading, authenticates the exact child
over the existing private Unix controller, and rechecks durable desired state
before returning. Controller data retains the 512-KiB response cap and a
750-ms read deadline alongside the existing bounded host observations. More
than 4096 rows, or non-object rows, fail closed; no partial count is reported.

Raw objects exist only within the owner-side count projection and are dropped
without logging or IPC release. The reply has no destinations, hostnames,
process names, chains, connection IDs, traffic content or credentials. It does
not mutate revision/store/core state, prove Internet access, or allow connection
closing, filtering or arbitrary controller forwarding. TUI traffic reads also
fence the result to the current instance/revision and show unavailable when
that context cannot be established.

### `runtime.connection_overview` (T3 development)

This additional exact-empty-params read retains `runtime.connections` unchanged
for older clients. The owned-core `/connections` response is projected inside
the Rust host to a small, versioned aggregate: total (0..4096), TCP/UDP/other
network counts, and conservative DIRECT/REJECT/PROXY/unclassified chain counts.
Each category set must sum to total. Unknown chains are **unclassified**, never
assumed VPN. No connection ID, destination, hostname, process, profile name,
raw chain, per-connection transfer or query-controlled filter crosses IPC.
Malformed or oversized controller data yields unavailable, not a partial zero.

The read shares the same authenticated owned PID/controller, 750-ms deadline,
pre/post fresh observation, desired-state and revision fences as the count-only
method. It makes no route or Internet-protection claim and has no close action.
The TUI prefers it only when advertised, otherwise retains the count-only read;
neither method runs on a hidden page.

### `runtime.connection_rows` (private T3 development)

This separate exact-empty-params read is requested only while the terminal's
Connections page is open. It uses the same owned PID/controller, 750-ms read
deadline, pre/post observation, desired-state and revision fences as the two
reads above. The response is bounded to at most 128 of 4096 owned-core rows,
with explicit total, shown and truncated fields; unavailable is never shown
as zero. Each row contains only a validated destination host and/or parsed IP,
numeric port, TCP/UDP/other category and conservative
DIRECT/REJECT/PROXY/unclassified category. Unknown or conflicting chains are
unclassified. Process/source addresses, raw chain names, IDs, credentials and
traffic payloads are discarded in Rust before IPC. Malformed row, network or
chain structure fails closed for the whole response; unsafe destination fields
are omitted from their individual row rather than echoed or guessed.

Destinations remain **private**, unlike the aggregate overview: this method
must not enter ordinary status, support exports or shareable diagnostics. The
TUI brackets the result by the same instance and revision and discards it when
the page is left. It has no filtering or close-connection mutation and does not
prove that the rest of the system uses the same route. Installed and live T3
acceptance is still pending.

### `runtime.connection_details` (explicit private C1 development)

This separately advertised, exact-empty-params read leaves the preceding v1
methods and payloads unchanged. It uses the same owned-core controller read,
750-ms deadline, pre/post fresh observation and desired/revision/instance fences.
The result has schemaVersion1, scope `owned_core_private_connection_details`
and the same availability/total/shown/truncated/rows envelope. No paging, target,
filter, controller path or arbitrary request is accepted.

Each of at most128 received rows adds nullable `processName` and `chain`.
`processName` is the core-reported basename, at most64 UTF-8 bytes: never
processPath, UID, PID, source address, command arguments or a new host scan.
Missing, empty, unsafe or path-shaped names are unavailable; no path fallback or
process attribution is invented when Mihomo did not collect it. `chain` is a
nonempty list of at most16 core-reported labels, each at most64 UTF-8 bytes and
at most256 label bytes in total. Unsafe, oversized or absent optional labels
are unavailable, not silently shortened. Controls and the terminal-safe label
boundary's explicit bidi/isolate/zero-width-format characters and
leading/trailing whitespace are rejected. Existing conservative route categories
remain independent: arbitrary chain names do not prove VPN protection, system
routing or process ownership. The bounded projection must fit the unchanged
256-KiB response frame, including worst-case JSON escaping.

Both fields are private display data: Rust Debug stays redacted; no ordinary
status, support export, diagnostic log, persistence or close authority gains
them. Only the explicitly open Connections page negotiates this read, preferring
it over legacy rows. Its failure is unavailable, not a hidden legacy retry.
Older runtimes retain their v1 rows with an explicit details-unavailable hint.
The client validates bounds and owner/revision before retaining these fields,
then drops the whole projection on stale/error/page leave like legacy rows.
SOURCE tests and synthetic rendering are not installed C1 acceptance.

### Existing details read in the TUI

`profiles.details` remains the explicit same-user private method documented
above; its wire schema is unchanged. The terminal's new reader pins the target
to the selected profile and checks instance/revision freshness before display.
It keeps only allowlisted protocol, transport and security tokens, discarding
the private endpoint, SNI and returned name fields. Missing/unknown categories
are unavailable, not guessed. Displayed core/capability facts describe the
current Mihomo implementation and negotiated APIs, not protocol maturity or
server interoperability. The standalone `profiles.details` CLI retains its
existing sensitive-output classification.
