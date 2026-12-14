# OmaVLESS architecture

The [QML panel](../../plugin/Panel.qml) and [terminal client](../../crates/omavless-tui)
send requests to the [Rust runtime](../../crates/omavless-runtime) over the
[local control protocol](CONTROL_PLANE.md). The runtime owns the connection
lifecycle and the Mihomo process. Clients display observed state. After a
lost reply, they must reconcile that state before requesting another change.

The [profile parser](../../crates/omavless-profile) validates imported data.
The [private store](../../crates/omavless-store) handles persistence. Keep
credentials out of public snapshots, command arguments and diagnostics.

The [DNS broker](../../crates/omavless-dns-broker) runs separately with the
privileges needed for managed DNS. The application uses a limited protocol
to request changes on its VPN link. See [DNS authorization](DNS_AUTHORIZATION.md)
and [service security](ARCH_SERVICE_SECURITY.md).

## Connection lifecycle

1. A panel or terminal command names a target and the state the user saw.
   The [request handler](../../crates/omavless-runtime/src/native_dispatch.rs)
   validates the request and returns a bounded result.
2. The [connection transaction](../../crates/omavless-runtime/src/connection_transaction.rs)
   coordinates changes to the desired state. The [lifecycle](../../crates/omavless-runtime/src/lifecycle.rs)
   compares that intent with observed processes and network resources.
3. The [host adapter](../../crates/omavless-runtime/src/native_host.rs)
   prepares the configuration and logs before launching the owned core.
   For a managed connection it records pending cleanup before the child can
   alter network state.
4. A stop request must account for the original process and its effects.
   If cleanup cannot be verified, report that recovery is required. Keep
   this result distinct from a lost reply. A failed log setup before the
   launch attempt allows an explicit retry.

## Boundaries for changes

| Change | Read first | Preserve |
| --- | --- | --- |
| Panel or terminal controls | [UI contract](UI_UX_CONTRACT.md), [TUI](TUI_APP.md) | Stable action targets across refreshes and explicit user consent |
| Imports and server compatibility | [Protocol roadmap](../../PROTOCOL_ROADMAP.md) | Strict validation of each profile and clear reasons for skipped entries |
| Backup and recovery | [Restore contract](PRIVATE_BACKUP_RESTORE.md) | The original data and the distinction between preview and replacement |
| Startup | [Login behavior](LOGIN_AUTOCONNECT_FOLLOWUP.md) | Application startup and VPN autoconnect are independent choices |
| Host integration | [Platform support](PLATFORM.md), [acceptance environments](ACCEPTANCE_ENVIRONMENTS.md) | Installed checks for the host behavior being claimed |
| Packaging | [Release assembly](../../packaging/release/README.md) | Reproducible source identity, matched packages and verified removal |

## Delivery

The development branch contains the Rust workspace, frontend and tests.
The [exporter](../../packaging/release/export-distribution.py) generates the
installation tree for main. The plugin installs matched native packages from
release assets. Python is used in tooling and tests. The retired Python backend
is not a fallback for installed users.

See [current delivery status](CURRENT_STATUS.md) for available features,
the [design archive](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/roadmap/ARCHITECTURE.md)
for the original migration and future interface proposals, and the
[migration record](RUST_MIGRATION.md) for earlier decisions.
