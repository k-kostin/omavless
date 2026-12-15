# Opt-in DNS broker host candidate — not an installer

This directory is a reviewable service template and an attended acceptance
contract for issue #270. The production package does **not** install or enable
this service. Its presence in Git is not evidence that password-free DNS has
passed a host test. No script here runs sudo, modifies host DNS, installs a unit,
releases a retained TUN, or changes the installed VPN.

The owning contracts are [DNS authorization](../../docs/roadmap/DNS_AUTHORIZATION.md),
[TUN authority](../../docs/development/DNS_TUN_AUTHORITY.md), and
[FD-store retention](../../docs/development/DNS_FDSTORE.md).

## Fixed host boundary

The candidate runs `/usr/lib/omavless/omavless-dns-broker --serve` as root, not
Mihomo, the application runtime or arbitrary client code as root. Its only
client operation vocabulary is the fixed DNS lease protocol. No interface
names, DNS addresses, shell commands, unit names or file paths are accepted
from a client. The application and core continue running as the enrolled user.

`CAP_NET_ADMIN` is retained because the Linux `TUNGETDEVNETNS` inspection ioctl
requires it. This is a real capability and must not be described as a
capability-free broker. The implementation has no netlink/route mutation API.
The unit stays in the host network and user namespaces. `PrivateDevices=yes`
does not require reopening `/dev/net/tun`: the core transfers an existing FD;
the broker inspects and holds it. This combination still needs the installed
host gate rather than inference from static unit validation.

Root admission requires the fixed system bus and notification socket, pinned
systemd/resolved owners, and service properties matching this exact unit:
MainPID is the broker, NotifyAccess is `main`, FD store capacity is one, and
both FD-store and runtime-directory preservation are `yes`.

### Enrollment and filesystem access

One administrator-approved installation transaction must create:

| Path | Required policy |
| --- | --- |
| `/usr/lib/omavless/omavless-dns-broker` | reviewed binary, root-owned, not writable by ordinary users |
| `/etc/omavless-dns` | root-owned protected directory, no group/other write |
| `/etc/omavless-dns/enrollment.json` | root-owned regular file, mode 0600, one hard link, at most 256 bytes |
| `/run/omavless-dns` | unit-created root:root 0711, preserved on stop |
| `/run/omavless-dns/private` | root:root 0700, preserved journal directory |
| `/run/omavless-dns/control.sock` | root-owned socket, narrow ACL described below |

Enrollment is exactly `{"schema":1,"uid":1000,"policy":"meta-ipv4-v1"}`,
where `1000` is an **illustrative** nonzero numeric UID, not an installation
default. The administrator must choose the actual local desktop account. Zero,
UID sentinel, unknown/duplicate fields and invalid or oversized files are
refused. Changing enrollment while a lease/journal/store exists is forbidden;
first reach a proven empty state or the explicit recovery boundary.
The experimental package has a separate, root-only `--enroll UID` / `--revoke`
administrator vocabulary. It uses the installed empty-state package guard,
rejects an existing `Meta` link and writes only this fixed file; package
installation never invokes it. It does not activate or enable the system
service. The service's `[Install]` target makes an explicit administrator
`systemctl enable` possible after enrollment; there is no default boot start.

The socket starts at mode 0600. Before READY or accepting a request, the broker
sets and reads back one exact POSIX ACL: owner `rw`, enrolled UID `rw`, owning
group none, mask `rw`, other none. Its resulting mode is 0660 because mode group
bits represent the ACL mask; this does **not** grant the owning group access.
No supplementary group, relogin, default ACL, world access or runtime `setfacl`
command is needed. Peer credentials remain mandatory on every protocol frame.
Ordinary applications of the enrolled UID share this deliberately narrow
capability; this is not executable/app identity authentication.

The typed access helper uses no-follow xattrs on the fixed filesystem socket
node, protected root-owned ancestors, inode checks and exact readback. Setting
xattrs on the listener FD would target sockfs, not the filesystem node. An
unsupported ACL filesystem or any readback failure blocks startup; there is
no permissive fallback. Cross-UID denial needs an actual attended host test.

## Startup, stop and recovery

Startup refuses inherited or systemd-stored FDs, persisted or staging journal
records, active leases, and unknown socket state. Those states require explicit
recovery. A retained descriptor requires inspection of prior custody. Closing
a child descriptor leaves the manager's retained descriptor in place.

An admitted root broker may rebind the fixed `/run/omavless-dns/control.sock`
after an idle stop. It holds the journal lock and confirms an empty journal
and FD store. The existing node must be a root-owned, single-link 0660 socket
with the enrolled user's exact ACL. Two nonblocking Seqpacket probes must both
return `ECONNREFUSED`, with root authority, fixed ancestors, empty custody and
the socket identity and ACL rechecked before unlinking. An ambiguous result
refuses startup. The ALPM guard continues to refuse upgrades and removals
while a socket remains.

`READY=1` is sent only after root admission, journal admission, verified empty
FD store, listener creation and exact ACL readback. It means broker availability,
not VPN readiness. Core readiness is a separate per-lease response following
kernel identity admission, retained-object verification, fixed DNS application
and readback. No watchdog is configured until the broker implements it.

`Restart=no` intentionally makes a crash visible rather than entering a
recovery/refusal loop. `FileDescriptorStorePreserve=yes`, per-FD `FDPOLL=0` and
`RuntimeDirectoryPreserve=yes` preserve quarantine through stop, crash, upgrade
or failed restart. The unit has no cleanup hook. `systemctl stop` and a successful
new `GetAll` are **not** proof that old resolved method calls have settled.
Even a clean ordinary stop may leave the old filesystem socket node; a later
start refuses it rather than unlinking unknown state. Only after independently
proving an inactive unit, empty private journal/FD store, restored resolver and
no live core/TUN/listener may an administrator remove that exact inactive socket
node. The [experimental package procedure](package/README.md#replacementremoval-gate)
requires this proof before replacement/removal too. An unknown old write is not
made safe by socket removal.

Clean release must prove the original resolver owner/boundary, revert/read back
the reserved link's baseline, durably record cleanup, remove and verify the FD
store empty, and only then clear the journal and release the original object.
Any unknown outcome preserves quarantine; it must never be promoted by retrying
an inconclusive readback. Stopping/disabling the plugin is not a shortcut.

Until an independently tested administrative recovery procedure exists, an
unknown old-write state uses an **explicit coordinated reboot** as the bounded
recovery boundary. Before that reboot, do not remove the journal, use
`systemctl clean --what=fdstore`, unload/remove the broker unit, replace enrollment,
or close the last retained TUN. Reboot ends the old bus/core/link epoch; it does
not authorize a future unattended reconnect. This candidate is not a kill switch.

Package upgrades/removal must refuse or defer while any lease, journal, stored
FD or unknown outcome remains. Do not remove the unit before retained state is
resolved. The [experimental package fixture](package/README.md) implements a
read-only ALPM PreTransaction refusal guard. Actual experimental-package
active/quarantined refusal and clean-state removal/reinstall are now recorded
in the [PC-VM evidence](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/DNS_BROKER_PC_PREINSTALL_2026-09-27.md);
normal release packaging and remaining failure paths are not covered by those
tests. The unit intentionally has no enable/boot target.

## Resource policy

The accepted typed D-Bus response is capped at 16 KiB, but zbus may allocate a
larger frame up to its upstream 128 MiB wire ceiling before rejecting it.
MemoryHigh=192M/MemoryMax=256M and no swap bound host impact, not every theoretical
combination of queued frames. Resource exhaustion can kill the broker and must
therefore exercise the same retained-object quarantine path. A 32-task and
128-descriptor cap is provisional until actual aarch64/x86-64 host acceptance.
Do not claim these settings prove resource acceptance solely from unit parsing.

## Later attended host acceptance (one explicit installation consent)

1. Build and identify the exact broker and reviewed core-adapter pair. Preserve
   the current runtime/package and a usable rollback route. Use a visible owner
   terminal for administrator consent; never a background password collector.
2. Require disconnected/settled starting state and no unknown old broker state.
   Show the chosen numeric account, exact fixed paths, fixed privileges and
   package identities **before** confirming enrollment. Do not copy private
   VPN data into enrollment or command arguments.
3. Install only the explicit candidate binary/unit/enrollment; recheck ownership
   and modes. Start the service manually, without enabling boot autostart. There
   is deliberately no unattended installation script in this directory yet.
4. Verify RootContext service properties and READY, exact ACL, enrolled-user
   success and another ordinary user's refusal. Verify that no broad polkit
   rule or extra privileged application/runtime appeared.
5. Use the reviewed opt-in core adapter for one real connect/disconnect. Check
   exactly one expected TUN, original namespace, reserved DNS baseline, FD store
   identity before writes, actual resolver state/readback, and no repeated DNS
   prompts after enrollment. Verify ordinary networking and no physical-link
   changes. Keep the previous default path available until this passes.
6. Prove negative/partial/unknown outcomes and broker/core crash retention with
   bounded probes and explicit recovery. No unknown state may recycle an index
   or be cleared as an apparent normal disconnect. Verify stop/restart/upgrade
   and removal refusal while retained state exists.
7. Complete clean release and verify empty store/journal before any removal or
   rollback. If this cannot be proven, stop testing and use the documented
   administrative recovery boundary; do not improvise destructive cleanup.

Static tests and disposable private sockets cover configuration/ACL mechanics,
not these real DNS acceptance gates. No production password-free claim is made
until the exact installed pair passes them.

### Opt-in installed-owner acceptance runner

The older `native_service_acceptance.py` uses `OMAVLESS_HOME` and an isolated
user unit. Current login admission correctly rejects that path; its managed-DNS
option now refuses before private fixture or host access. Do not weaken the
production guard or count an isolated fixture as installed evidence.

After separately attended installation, enrollment and startup, run the new
`tests/installed_dns_broker_acceptance.py --run --experimental-core-sha
REVIEWED_CORE_SHA256 --experimental-broker-sha REVIEWED_BROKER_SHA256` in a
visible terminal in the isolated guest. Both independently reviewed installed
binaries must match these pins. The ordinary-user runner cannot inspect the
root broker's `/proc/PID/exe` inode on a hardened host; it instead pins the
root-owned packaged unit, systemd's running ExecStart and PID, and the root
process's name, UID and cgroup. This is systemd service identity, not an
independent running-inode proof. It uses the
installed Rust owner and its current last-selected usable VLESS profile, or an
explicit `--profile-index N` (zero-based among available VLESS profiles) when
a fresh VM has no last selection. The index is resolved once from the private
snapshot before Connect; it is not a latency or usability test. The runner
does not import or print a profile. It refuses an absent profile,
connected baseline, enabled startup, wrong installed core or unavailable root
broker before connecting. Preserve a reviewed rollback package separately.

For this disposable installed-owner trial, select the opt-in Mihomo through the
user manager's transient `OMAVLESS_MIHOMO` environment while disconnected,
then start the packaged runtime. Do **not** add a systemd drop-in to
`omavless-runtime.service`: native login admission intentionally rejects any
`DropInPaths`. An application distribution mechanism must replace this
temporary selection method before calling the broker a shipped feature.

The runner requires a distinct `ready` and `settled` acknowledgement for Connect,
each Full VPN → Routing → Direct → Full VPN mode change, Disconnect and any
restoration of the initial mode. Refusal stops automatic effects and leaves the
guest for manual inspection. Each connected step checks the actual owned core,
fixed TUN, core controller, broker FD store and resolved readback. Full VPN also
checks bounded TUN-bound HTTPS. A clean Disconnect must leave no TUN, no manual
recovery and no retained broker lease, then restore the original selected mode.

This is one positive installed mode-sequence gate, not crash, cancellation,
negative authorization, package-removal or privacy-leak acceptance. The owner
must independently note whether any OS dialog appeared. Failure/unknown
retention follows the recovery contract, never journal deletion or forced stop.
