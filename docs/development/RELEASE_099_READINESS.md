# 0.9.9 development readiness and release remainder

This matrix defines the 0.9.9 release scope and required evidence. For live
work, follow [#850](https://github.com/k-kostin/omavless/issues/850) and
[#851](https://github.com/k-kostin/omavless/issues/851) and their successor PRs.
The December 1 checkpoints below preserve the original outcomes and limits.
Stable main remains `bcd744ecb3c1c61bbfe4a8ab090358b225ce1e76`, publishing
0.9.8 fix.8 from full source `5edf4eb203926d8bd39a3ff80f611a19435c3787`.
The proposed 0.9.9 guide and local packages are not public download acceptance.

[#852](https://github.com/k-kostin/omavless/pull/852) integrated the login
startup, DNS and warm frontend corrections at
`e37c5153c88be864e1cdd972faf735e27d63d8a9`. Its owning PR records exact
merged-push CI, source-CI/FIRST and the affected installed evidence. The final
0.9.9 composition still needs proof for the inputs selected for that delivery.

## What is already earned

Earlier #843/#846 compositions earned ordinary x86_64 0.9.8-to-0.9.9 update
with data preservation, affected Help/Settings review and reboot/Start with VPN
autoconnect Off. Their PR and independent merged-development push checks, exact merged
source export, offline validation, committed distribution, source-CI admission,
full Git byte/mode inspection before its first generated bootstrap, and
post-clean checks completed. Their original receipts belong to #843 and #846;
this editorial reconciliation does not repeat or broaden those results.

The accepted #846 native producer was
`c1784e91d05cf5fae7a4282deebcb730bcf1c8cc` for both architectures. Actual app/DNS
archives, matching pins and corresponding-source inputs were inspected. The
installed ordinary-update result is x86_64 evidence; archive inspection is not
an installed ARM64 result. Any later source composition must pass the existing
[input-equivalence and delivery procedure](../../packaging/release/README.md).

#846 additionally earned the ordinary x86_64 VM reboot/Start journey with VPN
autoconnect Off, including app startup enabled after a genuine new boot. It did
not run the physical sleep/network/Tailscale journey. The November 24 review
corrections below have their own inspected producer and installed evidence;
the older #846 pair is not relabelled as containing those changes.

## Review corrections before final composition

The accepted correction pair selects common native source
`d0b50bda4c0298f77e87cbfb3e670ad47bdfa279` in [#847](https://github.com/k-kostin/omavless/pull/847).
Both app and DNS workflows completed on both architectures; all four actual
archives were inspected, including all 2052 Git files and modes in each DNS
corresponding-source archive. The frontend pins, inventory and removal allowlist
select those inspected bytes. The application/core/broker binaries are unchanged
from the preceding reviewed producer; the integration-test correction changed
the protected source input and therefore required this new common producer.
These remain unpublished inputs. Exact merged-push CI, offline composition,
source-CI admission, first generated bootstrap and post-clean checks completed
for #847; its owning PR retains the original failed checks and bounded successor.

The owner selected sequential handling of the November 24 product and workflow
reviews. The following corrections are integrated through #847 with focused
regressions and affected installed evidence, not public release acceptance:

- retain keyboard target identity across inventory reordering and clear removed
  selections instead of substituting a different profile;
- allow owned Disconnect despite a damaged profile catalog; Full Quit still
  requires independent fresh clean-host proof;
- select `product-private-restore` for 0.9.9: normal Backup/Restore remains,
  developer cut/pause/actor commands are refused before dispatch;
- copy package bytes through an unprivileged stream, rehash root-private copies
  after sudo authentication and pass only those copies to pacman, for both
  clean setup and upgrade;
- expose the selected pair and startup capabilities in the same durably
  promoted first session;
- use the existing cancellable selected-refresh job in both panel entry points,
  leaving urgent Disconnect available;
- align panel/TUI core classification through shared synthetic facts, settle
  completed HTTPS tests when observation disappears, and localize removal
  confirmations while retaining literal confirmation words and version guards.

Independent product/workflow reviews gave source and metadata GO before the
CI-test correction; the corrected product PTY matrix additionally has product
review GO and passing real-CLI controls. The original PR CI failure is retained:
it expected a developer screen in the restricted Backup build. Final PR and
independent merged-push CI passed. Installed x86_64 evidence includes the package
installation mechanism, reboot with VPN autoconnect Off, developer CLI/IPC
refusals, normal Backup A → synthetic B → Preview/Restore A, and owned Disconnect
with an unreadable catalog. Damaged-catalog Full Quit remains source-only.
Neither that evidence nor modelled root admission in source tests establishes
clean public installation/download, installed ARM acceptance or physical networking.
Reuse the existing operating workflow and retention gate: one writer, one
checkout/cache, one whole budget including failed checks and original outcomes.
Do not start separate producer cycles for individual findings or substitute
another audit/framework for completing these gates.

The owner selected the returned Gemini findings on November 25: test the exact
`product-private-restore,setup-upgrade082` configuration, keep the original job
Unknown when local polling ends, and close private-read pathname races through
held-descriptor checks. These corrections were integrated through #849, with
matching native producer `58f3c1c006c8cae8239ed92ab72e101189de7a1d` and affected
installed evidence. Do not reopen the
completed #847 Restore journey or treat a proposed architecture rewrite as a
0.9.9 blocker. The separate process PR [#848](https://github.com/k-kostin/omavless/pull/848)
is integrated in the November 25 baseline `e8b6893aa5019373f1746f874a2e370fb8b2f96b`.
Its PR-only Rust allocation does not waive
the full merged-development push or distribution source-CI gates.

The affected installed check in [#849](https://github.com/k-kostin/omavless/pull/849)
found an additional terminal-delivery defect: with archive bytes on sudo stdin,
its PTY relay did not deliver the user's pacman confirmation. The original
pre-commit attempt was cancelled with exit 130; installed packages stayed
unchanged. This limits the earlier mechanism result, without rewriting it.
The correction separates root-private preparation from ordinary terminal-input
installation, binds readiness to the sudo UID and exact archive tuple, and
consumes readiness atomically before pacman. An uncertain claimed transaction
cannot be resubmitted or discarded. Source regressions and an inert real-sudo
shell control do not replace the new matched producer and affected installed
proof for both shell setup and the native updater. Those affected gates, final
exact merged-push CI and fresh source-CI/FIRST admission completed November 25;
the owning PRs retain the original failures and exact receipts.

## Issue #851: application login startup after an update

The December 1 correction is a local candidate, not an installed or published
fix. Plain Shut down deliberately disables the application user unit. The
updater requires that disabled/stopped boundary, and ordinary Start intentionally
does not enable login startup (#811). Once Shut down has run, the former value
is unavailable; VPN autoconnect cannot substitute for application enablement.
The accepted #846 cold-start fix does not solve this different preference gap.
In the November 25 reboot fixture, application enablement was restored manually
before reboot. That result does not prove updater preservation of login startup.

At successful stopped setup completion, a disabled unit now gets an explicit
`LOGIN` choice. Enter keeps it off; an enabled unit is preserved. The check is
shared by the resumed DNS, selection and helper-start continuations. Package-only
success and interrupted/failed setup do not enable anything. Consent is followed
by fresh setup/enablement checks, one fixed `enable` without `--now` and readback.
An uncertain enablement is reported without retry or compensation. Plain Shut
down, ordinary Start, VPN preferences, native updater admission and package pins
are unchanged. No persistent preference journal is introduced.

Source review additionally found two adjacent failure paths: a failed stopped
query must not become `ready`, and a mistyped LOGIN must not strand completed
DNS setup. Readiness now needs positive active/running/PID facts. LOGIN input
can be corrected before any effect; Enter leaves the preference alone. EOF
reports completed component setup with the login choice unmade. A submitted
enablement with an unconfirmed outcome still stops without retry.

Focused Bash/PTY regressions and code review are the selected local gate. Still
**UNRUN**: installed update → explicit LOGIN → genuine reboot with VPN autoconnect
Off, plus the session-only and interrupted-update controls. These belong to the
next authorized installed composition; source tests do not close #851. The guide
updates describe this new choice in both languages; the previously approved
November 12 pair remains historical approval, not approval of these added lines.

## Issue #850: December 1 DNS and refresh checkpoint

New reporter compatibility issue [#850](https://github.com/k-kostin/omavless/issues/850)
remains open. On December 1 the owner selected its concrete compatibility fix
for 0.9.9, with the live primary PC's network preserved until the owner returns.
Selected producer 58f3c1c still refuses effective DNSOverTLS=opportunistic;
the last usable offline candidate 64235a2c therefore retains that limitation
and truthful EN/RU guidance. It is not replaced by unbuilt source.

The native source successor admits preserved opportunistic TLS with DNSSEC Off,
matching systemd's explicit plaintext fallback contract. Mandatory TLS and
DNSSEC remain refused. No setter, root IPC method, global resolver change or
other-interface write is added. Private-bus regressions cover apply/reset and
mode drift. The first b52fd640 candidate earned library tests but received
SOURCE NO-GO: its mock incorrectly preserved a link override across RevertLink.
The correction compares all four effective reset defaults against the same
pinned Manager before admission and directly before reset, refuses mismatched
or unreadable defaults, and models RevertLink returning those defaults.
It preserves effective values, not the origin of an explicit override.
Actual systemd fallback/timing/routing with the selected core remains
**UNRUN**. Before claiming #850 fixed, earn independent source review, matching
new native producer/pins and isolated installed proof. Do not relabel old
packages or the #851-only offline kit as carrying this native correction.

The same report's QML TypeError was reproduced in the actual hidden-row text
binding during subscription refresh. A profile row has no subscription object;
`visible: false` does not stop evaluation of `text`. The local candidate guards
the read and tests profile, transient missing-subscription, selected group and
other-group states. No refresh handler, target, wording or layout changes.
Behavior is source-tested; loaded QML/rendering remains an installed check.

## Completion matrix

Row numbers preserve the owner's full 0.9.9 scope inventory. **Accepted** means
the stated development scope earned its owning gates. **Retained** identifies
existing behavior and inherited evidence, not new installed acceptance for every
protocol/platform. **Open**, **Hold** and **External** retain their concrete next
proof. **Deferred** is a version decision, never a passing test.

The separately excluded full GUI/G1, V0 protocol campaign, standalone Arch/NixOS
delivery and Xray backend/routing are not additional 0.9.9 blockers. Retained
research and historical results do not activate those tracks.

| Row | Selected user result | State and evidence | Remaining boundary |
| --- | --- | --- | --- |
| 1 | Explicit Restore recovery preserving the selected old history and returning to ordinary Off | Accepted selected recovery scope through [#823](https://github.com/k-kostin/omavless/pull/823)–[#826](https://github.com/k-kostin/omavless/pull/826); [Restore contract](../roadmap/PRIVATE_BACKUP_RESTORE.md) | Preserve failed aggregates and individual earned outcomes; no universal power-cut, all-platform or public-install claim. |
| 2 | Read-only Connections | Retained accepted read-only scope; [TUI contract](../roadmap/TUI_APP.md) | New Single/Set Close entirely deferred to 1.0.0; unfinished [#833](https://github.com/k-kostin/omavless/pull/833) is not 0.9.9 readiness work. |
| 3 | Import and use the supported experimental WG/AWG subset | Accepted selected code and installed scope through [#835](https://github.com/k-kostin/omavless/pull/835), with later combined CI/source admission; [protocol contract](../../PROTOCOL_ROADMAP.md) | Experimental IPv4 stock WG/AWG3-order12 evidence does not cover every AWG format, IPv6, ARM installation or kill switch. |
| 4 | Subscription refresh progress/Cancel and selected Daily scheduling | Accepted selected refresh/replay/restart-no-resend and Daily CLI slices, [#836](https://github.com/k-kostin/omavless/pull/836)/[#837](https://github.com/k-kostin/omavless/pull/837) | No new scheduler, graphical schedule editor or automatic retry authority; physical resume/network remains row 5. |
| 5 | Last/pinned login behavior and recovery after sleep/network changes | Accepted selected x86_64 VM Last/pinned and same-login Disconnect/restart-Off evidence; [AUTO-1 contract](../roadmap/LOGIN_AUTOCONNECT_FOLLOWUP.md) | **Hold:** physical suspend/resume and real network transitions require the separately owner-ready session. Selected VM login evidence does not close them. |
| 6 | App Proxy without TUN | Deferred entirely to 1.0.0 by owner choice | Preserve [S1 research](https://github.com/k-kostin/omavless/pull/693); no curl-only replacement or activation for 0.9.9. |
| 7 | Full VPN kill switch | Deferred entirely to 1.0.0 by owner choice | No default-off readiness batch for 0.9.9; retain future [security/physical gates](../roadmap/KILL_SWITCH.md). |
| 8 | Persistent Lockdown | Deferred entirely to 1.0.0 by its separate owner choice | No implicit permanent internet-blocking or startup policy. |
| 9 | Useful Connections details, activity/history and bounded diagnostics | Retained read-only implementation and owning T2/T3 evidence; [TUI contract](../roadmap/TUI_APP.md) | No durable raw-log framework or new Close writer. Preserve exact accepted scopes; do not turn code presence into new all-platform installed proof. |
| 10 | Opt-in recorded TUN traffic across runtime restarts | Accepted selected statistics development delivery, [#841](https://github.com/k-kostin/omavless/pull/841)/[#842](https://github.com/k-kostin/omavless/pull/842); [statistics contract](PERSISTENT_TRAFFIC_STATISTICS.md) | Partial observed RX/TX for one period, not provider quota or complete internet traffic. Original C5 CI failure remains failed; the combined successor does not rewrite it. |
| 11 | Three DNS presets saved while Off for the next connection | Accepted [#840](https://github.com/k-kostin/omavless/pull/840); [DNS contract](USER_DNS_PRESETS.md) | No arbitrary DNS editor, hot reload, root API or general leak/health claim; custom-template and WG DNS boundaries remain. |
| 12 | Supported routing presets and custom rules | Retained semantic preset selection and rule list/add/delete/check; [control-plane contract](../roadmap/CONTROL_PLANE.md) | General template editing belongs to deferred row 15. Existing controls need no second writer or reimplementation. |
| 13 | Explicit bounded batch profile checks with progress and cancellation | Retained selected/all probe jobs and TUI Jobs; [probe semantics](PROBE_SEMANTICS.md) and [T2 evidence](../testing/T2_MVP_2026-09-24.md) | Preserve supported-target and unavailable-result limits. Historical negative connected measurements are not positive coverage of every protocol or WG/AWG target. |
| 14 | Main-panel HTTPS Test and Ping with truthful results | Accepted [#839](https://github.com/k-kostin/omavless/pull/839), including affected EN/RU rendering, keyboard and Off preservation | No new prober or broad network/ARM/physical acceptance claim. |
| 15 | Own-format YAML import/export and text/template editors | Deferred entirely to 1.0.0 by owner choice | Existing URI/WG import/export, text editing, presets and custom rules remain; no partial YAML plumbing for 0.9.9. |
| 16 | Complete matching EN/RU guidance, accessible Help and locale routing | Technical guide/Help composition accepted in [#843](https://github.com/k-kostin/omavless/pull/843); owner approved the November 12 pair; #851 adds a bounded new startup-choice explanation | **Open:** review only the new wording delta, then activate the matching marker in the authorized stable EN/RU/Help snapshot. Do not repeat the completed whole-guide reading. Russian Help retains English fallback until that snapshot. |
| 17 | Ordinary Tailscale coexistence without manual repairs | Historical conditional [#808](https://github.com/k-kostin/omavless/issues/808) evidence retained | **Hold:** explicit owner-ready physical session. Historical VM configuration and separate GBrain DNS work do not establish this outcome. |
| 18 | Guided installation/update and reachable all-state removal | Accepted selected Remove UI [#820](https://github.com/k-kostin/omavless/pull/820) and ordinary installed update [#843](https://github.com/k-kostin/omavless/pull/843) | Public download and clean guided installation from the selected public delivery remain distinct. Official repositories/Marketplace are separate channels. |
| 19 | Existing Backup/Restore reliability and selected KDF hardening | Accepted selected [#838](https://github.com/k-kostin/omavless/pull/838) and inherited Backup/Restore gates | Do not recreate completed workspace/openat work. Retained catalog/recovery research is not automatically a new blocker or a new accepted capability. |
| 20 | Required builders, fixtures and concurrency controls | Maintained source fixture/export/validation route is available and used; [delivery tooling](../../packaging/release/README.md) | Distinct retained [#550](https://github.com/k-kostin/omavless/pull/550)/[#572](https://github.com/k-kostin/omavless/pull/572) work requires an actual selected dependency; no new framework or speculative test-failure claim. |
| 21 | Save exact original legacy-store bytes before normal startup | Accepted [#842](https://github.com/k-kostin/omavless/pull/842), closing [#169](https://github.com/k-kostin/omavless/issues/169); [preservation contract](ORIGINAL_STORE_PRESERVATION.md) | Explicit private **unencrypted whole-file copy**, not repair, supported-profile export or permission to Connect. Strict XHTTP rejection remains. |
| 22 | Accurate support and reporter follow-up | External wait in [#773](https://github.com/k-kostin/omavless/issues/773) after the existing response | No duplicate support reply or inferred reporter success; missing confirmation is not missing Remove implementation. |
| 23 | Complete CI with useful early failures and timings | Required PR/push recipes retained; accepted workflow corrections remain integrated | No measured full-CI speedup or Blaze adoption. Performance experiments cannot waive exact-head checks. |
| 24 | Bounded storage and justified retention | Operational admission gate before allocation and at closure; [retention policy](README.md#proactive-retention-gate) | Fresh whole accounting and retirement remain necessary. The finite whole allowance is not ordinary 20+5 GiB compliance or authority to delete unknown/private state. |
| 25 | Useful source carriers and qualified branch/worktree retirement | Operational classification under the [cleanup lifecycle](../roadmap/DEVELOPMENT_WORKFLOW.md#branch-cleanup-lifecycle) | Preserve actual open-PR/base, unique/evidence and active-writer dependencies. A remote ref, local ref and working folder are different cleanup outcomes. |
| 26 | One truthful final 0.9.9 delivery | #852 owns the earned gates for its development composition and matching delivery draft | **Open:** verify the final selected candidate, rows 5/16/17 and final release/platform scope, then applicable public package/download/install, main and tag/assets gates. Owner excludes Marketplace verification submission. |
| 27 | Extra TUIC 0-RTT / Hysteria2 Realm and local handshake timeout | Deferred entirely to 1.0.0 by owner choice | Existing experimental families remain; no unsafe implicit 0-RTT or new provider-controlled tuning. |
| 28 | Manual core chooser | Deferred entirely to 1.0.0 by owner choice | Ordinary setup/update/version inventory remains. No arbitrary binary path, second unverified pair or decorative selector substituted for the feature. |

## Exact remaining decisions and proofs

1. **Historical approved guide pair, activation pending:** the November 12 English guide SHA256 was
   `20464ca1574e0e517fcc9c05a95fde6235574ea347ed504c2b028ed847aa1014`;
   Russian is `47824f4fe895466664ba65d3ccafcaf8fab1a355ad1b5440b0d505e9540bba1e`.
   [`GuideLinks.js`](../../plugin/GuideLinks.js) records `humanReview: null`.
   The owner completed meaning review on November 12 ("Руководство ок.").
   The #851 candidate updates both guides; their current hashes are recorded in
   `GuideLinks.js`. Review the new delta before activating its matching marker
   with the authorized stable snapshot, while preserving the original approval.
   Do not activate it while the RU main destination is unavailable.
2. **Physical readiness:** obtain the separately selected ordinary sleep/network
   and Tailscale journey on the physical PC. Keep requested host network state
   and the existing authorization boundaries; do not substitute another VM run.
3. **Final composition and public delivery:** select exact source/frontend and
   matched packages, reconcile these retained limits, and earn applicable
   [release gates](../roadmap/DEVELOPMENT_WORKFLOW.md#release-reconciliation-checklist).
   Public asset availability and a real public guided install cannot be inherited
   from offline inspection or cache-seeded update. Main, tags/assets and
   publication retain their applicable owner authorization. Marketplace
   verification submission is excluded by the owner.

Rows with retained implementation are not a request to rebuild existing features.
Seven entire owner deferrals are excluded from 0.9.9 blockers, not marked PASS.
Supporter's external reply is independent of technical source admission.
The accepted development CI/installed operations stay closed unless a later
selected input materially changes their boundary. This page adds no new feature,
waives no failed/unknown gate and grants no publication or host authority.
