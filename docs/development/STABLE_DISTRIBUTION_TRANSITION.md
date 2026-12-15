# Stable distribution and development separation

Deployed October16 through [#795](https://github.com/k-kostin/omavless/pull/795).
Main is now the generated stable user distribution, not the full source tree.
The release is [v0.9.8-fix.8](https://github.com/k-kostin/omavless/releases/tag/v0.9.8-fix.8).
The [execution policy](EXECUTION_POLICY.md#retrospective-closure-and-distribution)
governs retained decisions and their actual distribution.

## Current map — after fix.8 delivery

- Released full source: `5edf4eb203926d8bd39a3ff80f611a19435c3787`, retained on
  `dev/098-finalization-integration` and through generated release ancestry.
- Generated release: `42d106b8ba8741a8a575b265309f27fce7fc413f`; promoted main:
  `bcd744ecb3c1c61bbfe4a8ab090358b225ce1e76`. Both have user tree
  `8db26d9ca4a0f82fb2885f94ccb537af55073a53`, 66 tracked files.
- Native app/DNS producer remains `2d54b430866fd5b2849cd815f8552a4e9e2d16a8`;
  remover source remains `0250efeb87ff5f6c331a2d067c181a29084b37a2`.
- Source Test, actual exporter/source-bootstrap, distribution PR/main checks,
  all seven anonymous asset downloads/hashes and actual public-main clone
  verification passed separately. #795/#794 retain their bounded receipts.
  Additional installed ARM acceptance of the final frontend was owner-waived,
  not passed; earlier Mac evidence retains its original inputs and limits.
- Full-source developer-rule updates are separate from this immutable release.
  This docs follow-up does not change main, package pins, release or Marketplace.
  Owner-selected `development` was created from released full source5edf4eb2,
  not an older beta. Developer-rule/fixture changes in #796 remain pending their
  own CI/integration. No frontier feature was imported to create this home.
- Use [current status](../roadmap/CURRENT_STATUS.md) for the live queue and
  [the retrospective](POST_FIX8_RETROSPECTIVE.md) for correction/distribution
  status. Reconcile old stacked PRs before retargeting or deleting their bases.

## Development import-reason selection — #256

[PR #818](https://github.com/k-kostin/omavless/pull/818) selected the unpublished
app/DNS producer `4b6318cdfc584d271876bfd169f65acf770efb3b` for strict import
reason reporting. Strict app/DNS archive inspection passed on both architectures;
the owning PR retains the exact workflow completion status. The selected
package/ELF/receipt identities are in
`plugin/runtime-release.json`, `plugin/dns-release.json` and
`plugin/component-updates.json`; the standalone remover admits both new app
ELFs while retaining the previous inspected nonpublic pairs. Public predecessor
and modified/mixed/version-label refusals remain separate controls.

The previous selected419 tuple and its installed checks remain retained. Exact487
CI failed two stale expected wire objects, each locally reproduced. The narrow4b
correction preserves exact assertions and adds the intended import summary. Even
this cfg(test)-only Rust change requires a new producer under the full native-input
projection; the old archives are not relabelled. No protocol/runtime behavior,
build/trust policy or public predecessor inventory changes follow from this fix.

The owning PR records actual installed checks, checked development integration
and completed fresh merged-source distribution admission. This is not a public
release. The stable map above and immutable historical packages stay unchanged;
no new pair is a public updater predecessor merely because it was built.

## Development Connections-order selection — #721

[PR #819](https://github.com/k-kostin/omavless/pull/819) narrowly ports local TUI
Connections ordering onto current development, not the old beta assembly.
It selects inspected app/DNS producer
`fb47cd807d9aa31bf9aba12dd8b7775809cceda3` on both architectures. Its exact PR
Test, Native and DNS workflows completed successfully. The actual four archives,
ELF machines/identities, source receipts, units and ABI were checked independently;
the three metadata consumers above now identify this tuple. The standalone
remover admits both new app ELFs and retains exact4b,419 and earlier inspected
nonpublic pairs, without broadening public/version-label admission.

The source/render/PTY controls are not installed acceptance. The owning PR keeps
remaining candidate, installed, final-head CI and merged-admission gates current.
Full native-input equivalence to the pin successor must include cfg(test), not
exclude test blobs. No Rust, workflow, trust or public predecessor registry is
changed merely to select these packages; previous evidence is not relabelled.

## Current source composition — 2026-10-15

Historical preparation ledger below: earlier pending gates and publication
holds describe their dated candidates. The current map above supersedes those
pending lists, not the original failures, inputs or unrun checks.

October16 returned-Mac gate: original helper4345 refused the correctly installed
selected fix.8 before Quit because both new application ELF hashes were missing.
Helper0250efeb adds only those exact selected identities. The actual successor
classifier regression derives positives from current component-updates plus
public predecessors, keeping unknown/development-label/unsafe-file refusals.
The execution policy owns the reusable delivery/removal coherence rule. Matching
guide pins change; native2d54 archives/inputs remain unchanged. Old-cycle removal
and fix.8 ARM setup/onboarding are earned in the
[new Mac report](https://github.com/k-kostin/omavless/blob/0eefbfed586cdc1bde37b7d7c57360fbcc1aca4c/docs/testing/PR790_ARM64_2026-10-15.md);
final corrected Quit/reboot/removal/reinstall and successor source/distribution
gates are pending, not inherited from the earlier green source/user tree.

October16 owner addition: include local agent-first Help in fix.8 and the user
storefront. One shared screen serves setup/non-ready onboarding and Settings;
copy only the public prompt, with optional independent guide/issue links.
No runtime/package/remover authority changes. Preserve the exact2d54/G0a4 x64
update result and native pair, then verify the frontend successor's affected
EN/RU/navigation/clipboard states and its own final source/distribution gates.
The previous source73/G0a4 candidate is not silently treated as the new final UI.
Complete all non-Mac preparation before the owner connects Mac for acceptance;
no ARM waiver or release/tag/assets publication follows from this addition.

October16 source successor `2d54b430866fd5b2849cd815f8552a4e9e2d16a8` corrects
the Rust packaging-payload test to expect USER_README.md. Source82 full CI
failed that obsolete developer-help expectation; exact local red101 and corrected
default/released suites3/3, focused Clippy/fmt passed. Native builds38858155305/
38858156867 completed for both architectures; strict archive checks passed.
They rebuild the matching pair because this test is also in DNS's
corresponding-source payload, so no equivalence exception is introduced.
Actual stock widget update, offered65ee component update, separate helper/app
Start and normal Disconnected/ready UI passed in x64 with configuration retained.
That exact offline-candidate proof remains65ee, not the new producer. Current
successor pins/build/CI/export results belong in #794.

October 16 affected-update correction: the installed selected-pair updater must
preserve the original setup backup after ordinary preset selection rather than
misclassify portable routing as unfinished setup. The scoped correction retains
all initial/unknown/pending/unsafe-member guards and requires a new producer.
Archive README copy must also match its selected delivery; inspect actual mapped
help in every selected artifact before final freeze. Current gates are in #794.
The corrected native producer is `65ee224c64d384bb59eacfa92eee32cd83ec8cb1`;
both architecture app/DNS archives passed build/strict-inspection gates.

Earlier October 16 successor: preceding native producer
`da54f90e4eb6c725b2847bf96b00ef602f214e51` has both architecture app/DNS archives
built and strictly inspected. Its matching frontend pins propose fix.8;
publication, final source/export checks and affected installed acceptance remain
separate. Root user release notes are now concise; the original journal is
preserved in [the historical reference](CHANGELOG_REFERENCE.md). Current exact
frontend/distribution/CI identities belong in #794, not another diary commit.
The earlier composition below preserves its original selected inputs.

The owner continued finalization without the powered-off Mac. This local source
candidate combines the selected product changes and reusable rules, not the
future main/development file migration. Current main is
`1688c5a30a10f637bfaf1fa528738ce8e98b3706`, a five-Markdown rules-only update.
The published product baseline remains `ed0346c5b224c503ec4871f43d8e65fe367a632d`.

| Input | Exact source / scope |
| --- | --- |
| #790 | `67fc7aabe888243bd38f56ab63cbf372fee7ca2d`: full remover and short ready onboarding. |
| #791 | `3a3afd948dfead66b860282be9c9c4b4cddf92bc`: retrospective closure/distribution, retained rules and this map. |
| Rules-only main follow-up | `1688c5a30a10f637bfaf1fa528738ce8e98b3706`: narrowed #791, including the socket-fixture rule. Reconciled into the full source without importing the separate test-only runtime-file change. |
| #792 | `cfae8a137e82c6eef1800b805e10a459ec7010ca`: installer/export helper payload and current shipped Security/Troubleshooting. Includes #790. |
| #793 | `8ce9d4dfae26bd9cb2180657af691974fb4e76c8`: package-before-widget removal and regressions. Includes #790/#792. |
| Public native baseline | Public fix.7 app/DNS producer `d4d4310be6ade7e7e166f8b672cf90c7ad3e5b3b`. A successor changing protected Rust blobs needs a newly built pair; never relabel these archives or claim equivalence. |

The two policy conflicts retain both the inert-subprocess witness rule and
dependent-command/socket/test-selection rules. CI prose describes the actual
per-PR concurrency in the selected source, without claiming it reached main.
Combined source CI is its own gate; individual green PR checks are not enough.

| Acceptance | Current bounded result |
| --- | --- |
| x64 public 0.8.2 after real Connect | Helper7f54 normal Quit, ordinary reboot and full removal0; controlled no-provider fixture, not Internet/default-policy acceptance. |
| x64 emergency recovery | Helper7f54 completed removal0 after separately authorized lab powercycle/checkpoint recovery. Original unobserved reboot remains unknown, not uninterrupted product recovery. |
| x64 alternate installer | Actual #792 archive fresh/existing installs and installed-helper offline early cancellation0; layout/private state preserved. Starts from separately prepared committed public owner, not clean setup. |
| x64 helper4345 continuation | Actual package removal before widget prompt; cancel1 retained data/masks/progress/exclusion; same-command completion0. That run had a disabled widget. |
| x64 helper4345 enabled-widget unload | Separate ordinary enable without app Start, helper preparation and real reboot retained enabled widget. Packages/ELF absent before actual unload0; shield disappeared without shell restart or new critical warning. Own cleanup and foreign core/DNS preservation independently verified. |
| ARM64 helper7f54 | Retained removing continuation, pacman N1 then same-command completion0; own cleanup and foreign core/DNS preservation verified. |
| ARM64 main/onboarding | Ordinary main add and real setup/onboarding completed via supported continuation after an incorrect consent response. Not an uninterrupted clean-first-use PASS. Candidate short ready content/control shape reviewed. |
| ARM64 fresh normal Quit | Corrected helper preparation0 and second actual reboot verified. Final removal remains blocked by an unrelated interrupted package-manager transaction; repair is separate administration, progress remains prepared. |

ARM results above come from the
[immutable Mac report](https://github.com/k-kostin/omavless/blob/a58fe2fbe39a372f91ae702f8880a064361e261f/docs/testing/PR790_ARM64_2026-10-15.md),
not inherited from x64. Helper4345 is not yet ARM-installed acceptance. The
owner excluded the Qt issue from that release task. The report nevertheless
records a reproduced Qt6.12.0 Color-collision/rendering defect on clean public
source; this is a known compatibility failure, not proof of a VM-only cause.
The retained import-pin workaround is not a shipped fix or general Qt PASS.
The separately selected Commons.Color successor was subsequently checked in
an x86_64 Qt6.12 guest together with a separate Omarchy shell patch; that is
not an ARM retest, a fix.8 update or an upstream Omarchy release.
No connected/Internet ARM scenario was earned. Mac repair/resume waits for
that machine to return; never reset its removal records or masks to bypass it.

See [the successor's owning report](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/REMOVAL_UNLOAD_ORDER_2026-10-15.md)
for source/installed proof boundaries. Current CI/head/VM ownership updates
belong in the integration PR, not a new report commit per action. The existing
[report-retention rule](README.md#acceptance-reports-stay-current) keeps one
current summary and separates historical evidence from machine-repair notes.

## Audiences and branches

main serves a person operating the stable product **and that person's agent**.
Agent-readable setup/support instructions and reviewed product helpers belong
there. This is different from instructions for developing OmaVLESS.

| Location | Maintained purpose |
| --- | --- |
| main | Stable user distribution and matching user/user-agent documentation; changes only through an authorized selected release. |
| development | Owner-selected full-source integration home, created from released5edf4eb2. Source/tests/build tooling, architecture/roadmaps and developer rules stay here. Integrate checked selected work, never every unfinished experiment. |
| dev/* | Scoped feature, test or documentation work; one active writer and a meaningful reusable checkpoint. |
| beta/*, rc/* | Temporary selected test assemblies and frozen release candidates, not permanent homes for developer documentation. |
| Local private storage | Raw captures/logs, build outputs, VM images and disposable scratch, with purpose/retention and no secret material in Git. |

Do not rewrite history, remove unique commits, delete evidence branches or move
an active fixture to make the working tree look smaller. A clean main tree does
not remove old Git objects or solve local build-cache storage by itself.

## Selected main file boundary

The inventory below is implemented by
`packaging/release/export-distribution.py` and its regression suite. It exports
only committed selected-source blobs into an empty private directory, never
into main or a live installation. Source/runtime equivalence, helper identity,
guide destinations and legacy anchors are checked before the export record is
written. A directory name alone is not proof of runtime dependency closure.

| Current paths | Intended destination / condition |
| --- | --- |
| manifest.json, preview.png, backend.sh, plugin/* | main: selected released frontend, catalogs, fixed native launcher, setup scripts and matched component metadata. No experimental feature activation. |
| tools/uninstall.sh from #790 | main: reviewed full-removal helper; keep pinned source/hash and supported-version admission. Not the old restricted tools/clean-reinstall-098.sh. |
| install.sh | main only if retained as a supported alternate install route and brought into agreement with the canonical distribution file set; no whole-repository copy. |
| templates/* | Preserve in development. Keep in main until actual consumer dependency closure and alternate-install compatibility prove whether the released frontend needs them. Do not infer that compile-time Rust use is a frontend runtime dependency. |
| README.md, CHANGELOG.md, LICENSE, THIRD_PARTY_NOTICES.md | main: concise product entry, useful release changes and required legal/provenance material. No development journal. |
| docs/user/* and selected docs/marketing/images/* | main: consolidate actual stable instructions, retain working legacy destinations/anchors where users or shipped controls refer to them, and retain only selected public assets. |
| AGENTS.md plus stable user-agent assistance guide | main: short role router and supported installation/maintenance procedures for the user's agent. Never route a repair into development code automatically. |
| crates/*, Cargo.*, rust-toolchain.toml, packaging/*, tests/*, parity/research tools | development and immutable source provenance: build/test the real native source there, not from an incomplete distribution checkout. |
| docs/development/*, docs/roadmap/*, docs/testing/*, developer skills, DEVELOPMENT_ROADMAP.md, PROTOCOL_ROADMAP.md, CONTRIBUTING.md | development: preserve useful canonical decisions/evidence; replace main's contributor entry with a short stable pointer if needed. Reconcile every existing link before moving. |
| GLOSSARY.md | Maintain in development as editorial authority; publish only user-useful terminology in the stable guide, not a duplicate mutable developer policy. |
| .github/* | Separate source/build checks from distribution validation before stripping main's Rust workspace. Do not simply retain a broken workflow or skip the release's required source tests. |

Native packages remain architecture-matched immutable artifacts with reachable
source and dependency-license provenance. The selected source SHA, feature
selection, frontend tree and app/DNS hashes must be reconciled; a matching
displayed 0.9.8-1 label is insufficient. Keep this metadata out of the product
README prose. No main tree should silently rebuild Cargo for the user.
Preserve the exact full native source, dependency patches, build scripts and
licenses behind an immutable source reference/archive, not only a moving
development link. Validate references from notices and installed package docs.

The full source tree is the only normal source of product edits, including
frontend, manuals and helpers. Export them into main; do not maintain a second
editable implementation there. A separately owner-authorized emergency main
patch must be reconciled into the source before the next export or it can be
silently lost. Contributor routing uses a separate checkout, never an installed
user plugin converted into a development worktree.

## Concrete dependencies already inspected

- manifest.json selects plugin/Panel.qml. Panel reads ../manifest.json; Service
  resolves ../backend.sh; SetupPage resolves setup-runtime.sh.
- setup-runtime.sh sources setup-predecessor.sh and consumes runtime-release,
  dns-release and component-updates JSON in its own directory. Preserve the
  selected tuple and predecessor/update support when exporting plugin/.
- Both SetupPage and Panel link to docs/user/NATIVE_INSTALL.md on main. Keep
  that destination current, or preserve a clear current landing page; do not
  break it as part of a cosmetic guide rename.
- Historical public main ed0346c5 stages selected root files, plugin/,
  templates/ and docs/user/, but not tools/uninstall.sh. Included #792 closes
  that gap in this source candidate: both the source installer and the exported
  archive retain only the reviewed helper, with missing/redirected-input
  refusals before live replacement. Actual x64 fresh/existing alternate
  installs and installed-helper offline cancellation passed on the #792 archive;
  the earlier ordinary Omarchy-add acceptance remains distinct. Further
  distribution changes must preserve that helper/help payload equivalence.
- packaging/arch/stage-payload.sh installs packaging/arch/README.md into the
  native package's /usr/share/doc/omavless/README.md. That file is developer
  oriented. A frontend/docs change does not update already published package
  bytes. Decide explicitly whether final 0.9.8 needs rebuilt native artifacts
  for this documentation change; never relabel immutable existing archives.

## Stable user and user-agent documentation

The source candidate now contains one comprehensive user guide at the existing
`docs/user/NATIVE_INSTALL.md` destination, one assistance guide at
`docs/user/USER_AGENT_GUIDE.md`, and a short README front door. Everyday use,
setup/update/removal, FAQ and recovery are consolidated into the user guide.
The exporter turns old pages into short current pointers while preserving
their anchors and an immutable historical source link.

The assistance guide covers the same published version and operations: identify
installed components, explain effects, obtain required consent, run supported
helpers, observe actual completion and collect bounded privacy-safe diagnostics.
It does not teach source development, promise unimplemented noninteractive
commands or bypass package/network/ownership checks. A main AGENTS.md directs
support agents here and contributor agents to development's current entry.

The two guides must agree with actual UI and terminal terminology and offered
actions. Source [editorial rules](../roadmap/UI_UX_CONTRACT.md#end-user-editorial-rule)
remain in development; only their product-facing result is shipped in main.

The selected guides were delivered with fix.8. Future edits in a source branch
remain drafts until their own selected export and authorized promotion. Keep
that boundary in the PR/handoff, not in the user's instructions. Validate the
exact final source and exported guide/helper pair before each promotion; do not
add a post-publication bookkeeping commit to user main.

## Implemented distribution checks

- Public source removal instructions follow the published main delivery, while
  a nonpublic developer export can ship a newer inspected remover. If their
  pins differ, the exporter accepts only the exact reviewed public guide and
  its regular, mode644 frozen helper witness, then rebinds the single canonical
  immutable URL/checksum pair in the generated draft to its selected source
  commit and shipped helper. Unknown, edited or ambiguous recipes refuse before
  payload writes. The source guide is unchanged; the generated guide/helper
  invariant, native-input projection and unpublished state remain mandatory.
  This is not installed acceptance or authorization to publish the draft.
- Offline export and verification independently recompute the file manifest,
  modes, lengths, hashes, native producer/features and app/DNS tuple. Missing,
  unexpected, redirected or modified files are refused. The result remains
  explicitly `draft-unpublished`; no installation or publication is performed.
- Stable-tree CI does not pretend the stripped tree can build Cargo. It obtains
  the exact full source and admits the validator against separately reviewed
  bootstrap hashes before running it in isolated Python without bytecode caches.
  The validator requires a complete successful **push** Test run for that exact
  full-source SHA and the reviewed source workflow. A PR merge-context check or
  an old green parent does not substitute. Source workflow and bootstrap changes
  require independent review and explicit trust-pin reconciliation.
- The exporter and trust boundary passed independent Astra source review. The
  first actual offline export at `1f191c8d69112583df460268245c213370f9afe6`
  passed export, verification and clean-source bootstrap admission. Its full
  local isolated suite passed 810 Python cases (two existing skips) plus the
  JS/QML suites; the focused export/CI suite has 23 cases. These are not installed
  acceptance, hosted exact-source CI, ARM completion or release authorization.
- The routing-fixture shutdown correction is preserved separately at
  `52084e7ab866046c1eae60dbce544761da617af1`. It changes a complete Rust input blob
  despite being test-only, so the accepted d4 native pair is **not** silently
  reused with it. Do not weaken the native-input projection. The source-permitted
  fixture race and original failed CI remain recorded; its actual CI interleaving
  was not traced and the original failure was not reproduced locally.

## Preparation and promotion sequence

1. Freeze the current public main/tag identities. Inventory and preserve unique
   source, evidence and active owners before classifying old refs or local cache.
2. Complete #790: exact-head CI, bounded x64 uncertain-Quit recovery, successful-
   used public0.8.2 removal and ARM64 removal/reboot/resume/reinstall. Earlier
   failed-restored0.8.2 is not a successful-used PASS. Mac checks can run in
   parallel with the sole Linux VM operator. No repeated unchanged acceptance.
3. Independently prepare this file/link map and the final user/assistance copy.
   Keep developer research separate; do not move files under active acceptance.
4. Select a full source integration snapshot and create development only in the
   agreed migration. Preserve source/build/tests and carried #791/#758 process
   corrections there; do not seed it by merging every frontier branch.
5. Implement a bounded explicit distribution exporter and its tests from that
   selected source. Export committed allowlisted files, never HOME, caches or
   untracked fixture data. Keep output outside live installations. No exporter
   may write main, publish or run privileged commands automatically.
6. Validate source/build gates at the selected full-source SHA; separately
   validate the produced distribution tree, matching immutable artifacts,
   help destinations and alternate installer file-set equivalence. Main/tag CI
   must work on the resulting tree, not assume removed Cargo/tests are present.
   Distribution CI must verify the source SHA's required successful checks and
   bind its exported tree and artifact tuple to that exact source. A current
   green development branch or an unrelated historical run is insufficient.
   Subsequent edits to exported files need a new exact-head distribution check.
   Trace links inside user guides as well as QML links, including references to
   developer documents which will no longer exist in main.
7. Test the exact assembled user journey including import, Connect/Disconnect,
   update/partial setup and removal as affected. Record genuine unavailable
   cases explicitly, not inherited PASSes from a different executable tree.
8. Present one complete proposed main update with its source/artifact mapping,
   user-facing documentation and marketplace submission text. Obtain the
   owner's separate applicable approvals. Then reconcile source PRs and retire
   only safely superseded refs; no post-publication housekeeping commit that
   immediately changes the selected marketplace snapshot.

Do not copy all development into main by a normal blanket merge, independently
hand-edit two implementations, or make a distribution repo whose native source
cannot be found. Old immutable tags/assets and their original evidence remain.
Changes to CI/export trust require their own proportionate independent review.

## Portable handoff and local retention

One current handoff carries exact branch/SHA, product/artifact versions, done and
unrun checks, next commands/expected outcomes, required artifact download or
explicit safe transfer, and VM ownership. A Mac agent must not depend on an
unavailable PC ~/.cache path or reconstruct the task from hundreds of receipts.

Shared Git retains meaningful reproducible source/tests, important decisions
and short sanitized acceptance outcomes. Temporary commands/screenshots/logs
stay local; a reusable prototype earns a scoped source checkpoint rather than
one PR per intermediate attempt. Necessary source/evidence must not have its
only copy in disposable cache. Secrets and raw private profiles never enter Git.
