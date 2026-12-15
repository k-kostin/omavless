# OmaVLESS development workflow

Status: repository workflow policy, reconciled with October16 user distribution.

This workflow applies to current plugin work, incremental Python -> Rust
migration, standalone Arch/NixOS packaging and later TUI work.

`AGENTS.md` is the mandatory entry point. Backend/runtime/protocol/TUI work must
also read `RUST_MIGRATION.md`.

## 1. User release and full-source integration

`main` is the long-lived stable user distribution. It preserves the selected
product files, README, user guide and support-agent instructions, not developer
roadmaps or tests. The [source/distribution map](../development/STABLE_DISTRIBUTION_TRANSITION.md)
records its immutable matching full source and current developer entry. Do not
advance it between owner-authorized updates, even for documentation-only work.
Day-to-day development continues in task branches and versioned candidates;
issues and PRs provide the live operational status without changing release SHA.

Owner-selected October16 exception to the earlier one-lane policy:
`development` is the full-source integration home, seeded from released
source5edf4eb2, not a historical beta or an all-frontier assembly. Main is its
separately gated user export. Do not maintain permanent `rc`, `alpha` or `beta`
branches. A normal feature branch
+ Draft PR already expresses an alpha state. A cloud-ready Draft with local
gates pending expresses the next maturity state.

Owner-approved versioned stages, 2026-09-30:

- `beta/<version>` is a temporary development/integration/soak assembly. Include
  selected, independently checked checkpoints through scoped `dev/*` PRs and
  record their exact source heads, adaptations and remaining host gates. It may
  evolve in scope; it is not a public prerelease or a claim of release readiness.
- `rc/<version>` freezes the selected scope for final release acceptance. Only
  release fixes belong there, returned to owning PRs. Record artifact identities
  and declared acceptance gates separately from development integration.
- Declare each candidate's exact starting source: current main or an explicitly
  selected accepted candidate. For 0.9.5, start `beta/0.9.5` from accepted
  `rc/0.9.0` at `a543a45c34dcc953ef2e9cd019499146f85ac2eb`; leave that RC
  unchanged. Later create `rc/0.9.5` from a selected, recorded beta head. Do not
  divert 0.9.5 features into the accepted 0.9.0 candidate.

Both stages carry full-source documentation and developer rules. Main is their
reviewed user-only export, not a second editable implementation. Reconcile
source docs when integrating code. Neither stage
is a release tag, authorizes public assets/marketplace, or permits a main update.
Delete after release or recorded supersession under the cleanup rules below.
Old unversioned `beta/<scope>` scratch branches are grandfathered evidence, not
templates for new integration branches. There is no permanent beta/RC lane.

Selected acceptance, 2026-10-01: accepted `rc/0.9.5` supersedes 0.9.0 after
the [public RC1 checkpoint](../development/RC_095.md#public-rc1-acceptance).
Keep 0.9.0 branch/tags/assets intact as historical evidence; do not redirect
their identities to 0.9.5. Future scoped work targets its explicitly selected
candidate, not the superseded 0.9.0 lane. Acceptance and prerelease publication
still do not authorize main, stable or Marketplace promotion.

The later `rc/0.9.6` freezes the reviewed 0.9.6 beta scope at the owner's
request. Its [RC ledger](../development/RC_096.md) keeps final artifact,
public-download and clean-install gates explicit. Until those pass, 0.9.6 is
RC-integrated but not the replacement *accepted* candidate; 0.9.5 RC1 remains
immutable history.

The 0.9.7 maintenance candidate retains that 0.9.6 scope and adds only the
bounded Connections loading correction plus a manifest-derived Settings credit.
Its [own ledger](../development/RC_097.md) separates source integration from
installed, package and public acceptance. Neither an unpublished 0.9.6 source
nor this 0.9.7 source is a substitute for those gates; 0.9.5 RC1 keeps its
independent accepted artifact identity.

The owner-approved `archive/python-legacy` exception is a frozen full-repository
snapshot at `aa5873783c019edc303a732e55ea8c85f1f0b090`. It preserves the Python
reference and its tests, not a supported parallel release or development branch.

### Internal candidate checkpoints (owner decision, 2026-10-02)

An internal `rc/<version>` can freeze an explicitly selected, checked source
composition without publishing packages or repeating clean first-use on every
architecture at every number. Record its exact source, included scope, declared
checks and unrun checks; do not transfer earlier artifact identities or rename
an unrun check PASS. The 0.9.7 source checkpoint is the input to 0.9.8, not a
reason to repeat unchanged 0.9.7 ARM64/distribution acceptance first.

Installed checks remain necessary where the affected behavior needs them:
presentation needs rendered review, while private restore requires real
filesystem/owner integration and its interruption/recovery tests. Pure models
and green CI alone cannot establish a working backup/restore feature.
Architecture-specific checks require a concrete reason, not a routine label.

Public release acceptance is separate: before separately authorized publication,
complete the applicable package/provenance/pin, supported-architecture,
anonymous-download and clean guided-install gates. Existing 0.9.5 public
acceptance and pending historical 0.9.6/0.9.7 release gates retain their scope;
this policy does not retroactively claim them passed. Main, stable assets and
Marketplace updates still require their own owner authorization.
Retain it during cleanup; new work follows the selected development candidate
and ultimately an owner-authorized main update. See the
[retirement sequence](LEGACY_RETIREMENT.md).

### Internal beta with human acceptance pending (owner decision, 2026-10-07)

Internal beta may include runnable experimental features whose declared exact-
head programmatic checks and affected review pass while bounded hands-on
acceptance remains. Mark them manual-validation pending and attach an
[agent-assisted test card](../development/BETA_MANUAL_ACCEPTANCE.md): user
plugin/TUI actions, visible expectations, agent's reviewed observations/direct
questions, stop conditions and restoration. The beta is the environment for
obtaining that evidence, not a reward only after it already exists.

Missing client/runtime wiring, unresolved safety/ownership/recovery and unknown
prior effects are not human-only gaps. Prepare actual matching artifacts and
required capability setup before the user's quick interaction session; do not
replace guarantees with a green icon or ask the user to debug internal protocols.
Retain separate machine/fault/hardware gates and all release/main authorization.
Current example: [0.9.8 manual plan](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/BETA_098_MANUAL_PLAN.md).

## 2. Short-lived branch roles

New task branches use `dev/`, regardless of whether a human or agent writes them:

```text
dev/<topic>
dev/fix/<topic>
dev/docs/<topic>
```

Use bounded feature names which make ownership obvious. Do not rename existing
open/evidence branches solely for cosmetics or break their exact-head handoffs.
The `dev/` prefix is a task namespace; `development` is the selected integration
home. Scoped R6
is accepted; historical migration branch names are not a new work queue.

### Concurrent agent ownership

Keep local experiments and session notes outside the public queue. Record
the current writer, branch and exact commit in the project workspace. Once
a change needs external review or hosted checks, its PR is the shared record.

Before starting a branch, every local or cloud agent must fetch/prune and check:

- open PRs for the same roadmap stage or subsystem;
- recently updated remote branches with related names or changed files;
- whether a handoff's base/head still matches GitHub;
- whether the proposed diff overlaps another active branch.

One branch has one active writer. A handoff transfers the exact remote head and
states that the previous writer has stopped. If another agent advanced the
branch unexpectedly, fetch and reconcile those commits before doing more work;
do not overwrite them. Independent agents may work in parallel on independent
branches.

Open one Draft PR per reviewable outcome. Include the reason for the change,
what was checked and which decisions are still open. Keep intermediate edits
local until the next meaningful review or required CI run. Use the existing
package workflows for a selected build. Never open a PR just to reserve a name,
store a handoff or obtain a runner. Before any history rewrite or merge, fetch again and
compare the observed remote SHA. Reconstructed history may use
`--force-with-lease` against that exact SHA; unguarded force pushes are not
allowed.

### Agreed documentation-only updates

Owner-approved replacement, 2026-09-22: the September 17 standing authorization
to merge agreed documentation automatically is **revoked**. A request to record
a decision authorizes preparing/checking/pushing its documentation PR, not
updating `main`. Main merges, including docs-only merges, require the owner's
explicit instruction to update main. Release/tag/assets and marketplace changes
retain their separate applicable authorization.

Use narrow `dev/docs/*` PRs; run documentation/navigation checks and normal CI.
Mark checked work ready when appropriate, but keep it outside main until the
authorized update. Readiness and integration into beta or RC do not mean publication.
Preserve canonical paths in full source: main documents its released user
snapshot, the source candidate retains developer rules and the next roadmap,
and issues/PRs expose the current queue. Main's source entry must reach immutable
release source; a future moving developer home cannot replace that provenance.

Every proposed main update must complete the [release reconciliation checklist](#release-reconciliation-checklist).
There is no docs-only exception for bypassing that checklist or the main hold.

### Branch cleanup lifecycle

At merge, closure or deferral, the writer checks the head and base consumers,
linked checkouts, unpublished commits and any release evidence still in use.
Close superseded drafts once the remaining work has a durable reference.
Record any reason to keep a branch and the event that will end that need.
Retire redundant names in the same batch when authorized. Preserve unique
work in a verified, recoverable location before deleting its last convenience
ref. Verify every deletion against its original SHA and check the remaining
remote and local refs afterwards. Never automate deletion based on age.

After inclusion in an authorized main update, classify the source branch before
proposing deletion. Generated main carries source ancestry, but reachability
does not prove that a feature is enabled, its gates passed or its PR is resolved.
Retain the selected full-source carrier until a successor home exists. RC
integration alone is not grounds to delete the only independently reviewable
source/evidence branch.

Now that `development` exists, its initial released-source identity is known;
that alone does not authorize deleting the old carrier or retargeting all PRs.
Use the [development inventory](../development/DEVELOPMENT_INVENTORY.md) before
carrying an old-base feature or disposing of its independently reviewed history.
After closing a superseded PR, delete its branch once its unique commits have
been classified, except source/evidence branches intentionally retained for
RC-only integration until the authorized main update. Closing a duplicate PR
does not erase this retention category. Temporary integration, recovery and CI-automation branches
must be removed when their durable result is merged or recorded elsewhere.

A cleanup audit classifies every retained branch as one of:

- active open PR or intentionally preserved evidence branch;
- fully reachable from `main` / merged PR;
- closed and demonstrably superseded by accepted work;
- unmerged work with unique commits requiring preservation or explicit owner
  disposition;
- disposable automation with no unique durable result.

Never delete merely because a branch is old or has no PR. Inspect its unique
log and diff first. Never delete the source branch of an open evidence PR solely
to make the branch list tidy. If a concurrently produced PR describes stale or
contradictory state, close it with a reason rather than merging misleading
documentation.

For a cleanup proposal retain one dated public-metadata inventory outside Git:
branch/exact head, main and full-source reachability, PR head/base relationships,
local worktree ownership and the proposed disposition. Reachable branches with
no open head/base PR are review candidates, not an automatic deletion batch.
An open PR may be dormant evidence rather than an active writer; inspect its
owning contract before closing it. Separate closing a superseded PR, deleting
its remote branch and removing a local worktree. Before an authorized mutation,
refetch and require the same exact head and no newly introduced dependency.
Never retarget an old full-source PR to stripped user main for convenience.

## 3. Stacked branches

Stack only for a real dependency.

After predecessor merges:

1. update/rebase successor onto the declared selected full-source base;
2. resolve shared docs/changelog without dropping either decision;
3. rerun materially affected cloud/parity checks;
4. retarget to its owning full-source integration/candidate, not stripped main;
5. perform successor's own local gates;
6. merge only with separate owner approval.

Do not ceremonially rebase a long-lived evidence PR such as V0 solely because
unrelated docs/UI work advanced `main` if its exact tested patch remains valid.
Rebase when its runtime relationship materially changes or remaining evidence
becomes actionable.

## 4. PR maturity states

### CI event policy

In this full-source lane successor the Test workflow runs for every pull request
(including Drafts), development pushes and tag pushes. The immutable fix.8
workflow retains its historical dev/098-finalization-integration selector;
do not mutate that released source. Other feature pushes do not also run a
duplicate workflow: open the Draft PR at the first meaningful checkpoint to
obtain cloud evidence. Until then, run affected local checks according to the
[local/hosted allocation](../development/EXECUTION_POLICY.md#local-and-hosted-check-allocation);
a full local Rust run needs a declared purpose, not an automatic duplicate of
hosted CI. Every later PR synchronization runs the exact-head isolated gate.
Rust also runs except for the bounded developer-Markdown case below. Use the
[producer/final checkpoint procedure](../development/EXECUTION_POLICY.md#producer-and-final-integration-checkpoints)
for early whole-surface review and actual native/export preflights; it does not
skip automatic Draft checks or replace the independent development push proof.
The generated user tree instead runs its own Distribution workflow, fetching
the immutable admitted full source. Do not copy a Cargo workflow into stripped
main or remove the required full-source push check to reduce CI time. Changes
to the workflow/trust boundary require their own reviewed successor.

PR concurrency cancels superseded runs of the same PR, retaining the full
latest-head gates. Development push and source-tag checks remain independent;
user main has its separate generated Distribution checks. Before a manual
rerun/cancellation, inspect exact heads and status; never cancel another active
scope or describe a cancelled run as successful. Batch report-only updates
while a heavy run is active instead of repeatedly replacing it with identical
build work. This describes the selected source; an unmerged implementation is
not thereby present on public main. See the [execution policy](../development/EXECUTION_POLICY.md#4-risk-proportionate-review-and-exact-head-gates).

No event path filters or Draft skips are used. Keep the existing `test` job name and read-only token
permissions; do not replace `pull_request` with privileged
`pull_request_target`. Merged development and source-tag Test checks remain
independent of the PR check; user main does not run Cargo. This reduces duplicate runs, not acceptance coverage or
exact-head host gates. Branch/tag filter semantics follow the
[GitHub workflow contract](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#onpushbranchestagsbranches-ignoretags-ignore).

#### Developer-Markdown PR allocation

Owner-directed process follow-up, November24: a PR targeting `development` may
omit its Rust step only
when the complete trees of its exact event base and checked-out head differ
solely in the regular, non-executable Markdown instruction files enumerated by
[`tests/ci_scope.py`](../../tests/ci_scope.py). User guides, tests, build inputs,
workflow/classifier changes and unknown paths retain full Rust. Compare base to
head directly, not their merge base; check both sides of deletions/renames and
mode changes. An empty/unknown diff or unavailable metadata selects full Rust.

Before candidate tests run, fail the job for a missing/invalid event head or
checkout mismatch. Execute only the classifier read from an exact event base
on `development`; classifiers on intermediate PR bases are not executed and
those PRs retain full Rust. A missing base classifier selects full Rust. Skip only on an explicit
`rust_required=false`; missing output cannot skip. Keep the decision reason and
the actual `skipped` Rust conclusion visible. All isolated checks still execute
on the exact PR head. This changes PR evidence, not the implementation or result
of a skipped Rust matrix; content review of instruction changes still applies.

Development pushes and tags always run the complete Rust matrix. Source admission
additionally requires a successful **development-branch** push, both test steps
and the trusted workflow's branch-only confirmation step. Neither a lightweight
PR nor a tag (even named `development`) supplies merged-push evidence. Changing
this policy/classifier/workflow requires full PR Rust and joint review of the
workflow blob, exporter and validator pins. Remove any allowlisted Markdown file
from the exception if it becomes a compiled or package input.

### Draft / cloud work

Implementation or cloud/parity validation incomplete.

### Cloud-ready

Exact remote head passed all available deterministic/static/parity checks but
one or more declared host/integration checks remain.

### Local-validation pending

Useful when explicitly waiting for Try Omarchy, bare-metal, Arch or NixOS
acceptance. Keep unchecked list visible.

### Merge-ready

Exact merge candidate passed declared cloud/parity/local gates, diff was
re-reviewed after any rebase/fix and owner approval is given.

### Beta-integrated / not released

A selected checkpoint is included at recorded exact heads in `beta/<version>`.
Combined checks and remaining installed gates are explicit. This is development
integration, not a scope freeze, stage completion or public prerelease. Source
PRs/evidence remain discoverable, including deliberately inactive foundations.

### RC-integrated / not released

A completed checkpoint is included at recorded exact heads in `rc/<version>`.
Its source PRs remain discoverable; remaining stage/release gates are explicit.
This does not make it merged into main, finish its whole roadmap stage, or
authorize a tag, package publication or marketplace request.

### Merged

Accepted implementation is in `main`.

### Experimental

Independent product maturity label. A merged protocol can remain Experimental
while broader provider/server evidence is missing.

### Migrated

Do not use this word loosely. For a subsystem it means Rust is the accepted
production owner and any retained Python code is explicitly oracle/rollback,
not another live owner. Full project migration is not complete until R6.

## 5. Two active development lanes

### Plugin completion lane

Current QML/plugin work may continue while Rust migration proceeds:

- localization;
- presentation/accessibility/navigation;
- current diagnostics/routing/import/subscription UX;
- bug/security fixes;
- V0 evidence when fixtures exist.

Do not freeze a current bug because the backend will eventually be Rust.

### Rust migration lane

R0-R6 proceeds according to `RUST_MIGRATION.md`.

Avoid expanding large Python backend areas which are about to move. Once R2 is
available, new large protocol adapters are Rust-first. P4 WG/AWG depends on R2
and its own protocol-specific private/core/live/security gates. V0 remains an
independent maturity track and does not globally block P4 implementation.

## 6. Rust migration PR template requirements

Every R-stage PR body must answer:

1. What exact subsystem is moving?
2. Who owns it before this PR?
3. Who owns it after this PR?
4. What language-neutral contract/fixtures existed before replacement?
5. What Python/Rust differential or golden result passed?
6. Are any differences intentional? Why are they contract-correct?
7. How are credentials/private fixtures protected?
8. Does production plugin/runtime path change?
9. What host gate is required?
10. Can Python code be removed, or is it still oracle/rollback?
11. What exact head SHA was tested?

A PR which only shows `cargo test` against newly written Rust tests does not
establish migration parity.

## 7. Establish reference behavior before replacement

Before rewriting a subsystem, capture the behavior worth preserving in a
language-neutral form whenever practical:

- accepted/rejected fixture corpus;
- stable machine errors;
- canonical normalized model;
- redacted preview;
- generated core config semantics;
- migration outputs;
- routing outcomes;
- lifecycle state transitions.

Do not snapshot secrets into Git.

Known Python bugs are handled by explicit contract correction + regression test,
not blindly duplicated in Rust.

## 8. Differential test safety

- credentials never in argv;
- private fixtures untracked/mode `0600` where applicable;
- CI uses only credential-free fixtures;
- failure output does not dump raw profile/subscription input;
- shareable parity reports use IDs/categories, not endpoints or keys;
- bounded stdin/private files preferred over ad-hoc environment variables for
  sensitive comparison input.

## 9. Cloud agent responsibilities

Cloud agents may:

- research upstream behavior;
- implement bounded QML/Python/Rust changes;
- add language-neutral fixtures;
- run deterministic differential/static/security checks;
- prepare Draft PRs;
- rebase genuine stacks;
- update canonical docs.

Cloud agents must not claim unrun:

- Quickshell integration;
- real TUN/routes/systemd ownership;
- live provider/server interoperability;
- physical network behavior;
- Nix generation/package behavior;
- Python-absence R6 product behavior unless actually exercised in an installed
  environment.

## 10. Try Omarchy responsibilities

For applicable current plugin/R4/R5 candidates:

1. fetch exact candidate SHA;
2. verify base/diff;
3. run `omarchy plugin validate`, tests, installed QML checks and relevant
   Rust/Python checks;
4. execute PR-specific TUN/systemd/core/server checklist;
5. keep credentials/endpoints/provider names out of public output;
6. report failures on owning PR;
7. rerun affected gates if head changes;
8. merge only after explicit approval.

Try Omarchy is ARM64/virtualized evidence; label it honestly.

## 11. Bare-metal responsibilities

Bare-metal is secondary confidence unless concrete hardware-sensitive behavior
requires it. Required examples include physical NIC transitions, suspend/resume,
x86_64-only behavior or host firewall/kernel behavior not faithfully represented
in Try Omarchy.

Do not demand bare-metal merely because old roadmap text did.

## 12. Standalone Arch/NixOS responsibilities

### Arch

When R5a begins, test native package/runtime path independently of plugin-only
acceptance: install/update/remove, service, Mihomo/TUN readiness, CLI/runtime,
store migration, restart/rollback and Python-free operation when R6 applies.

### NixOS

When R5n begins, test package/module/wrapper semantics, stable entry points,
user service, privilege negative case, generation update/rollback, garbage
collection/stale store path and shared state migration.

Never reuse Arch evidence as Nix package proof.

## 13. R6 special procedure

Apply the 2026-09-13 owner scope amendment in
[acceptance environments](ACCEPTANCE_ENVIRONMENTS.md#3-r6-python-absence-gate):
enabled Last/pinned acceptance remains AUTO-1, while proven Off/default/native
operation closes the local migration gate. Keep the
[closure record](../testing/R6_LOCAL_CLOSURE_2026-09-13.md) and its failed/unrun
checks separate from publication readiness. Do not repeat completed host gates
just to update documents, or claim an unrun gate passed.

R6 must intentionally make Python unavailable to the installed normal
OmaVLESS path and exercise all required production operations. Merely not
observing a Python process during one happy-path connect is insufficient.

Record:

- package/head SHA;
- how Python was made unavailable to OmaVLESS;
- plugin bridge result;
- status/import/subscription/routing/connect/diagnostic/startup coverage;
- process tree showing no normal `backend.py` owner;
- recovery/rollback result;
- no venv/pip/runtime-Python installation requirement.

Only after this gate may T2 production implementation begin.

## 14. TUI workflow

Before R6: research/design/prototypes only.

After R6:

- Ratatui client is developed in narrow T2 PRs;
- it consumes only semantic Rust control API;
- no Python compatibility calls;
- concurrent plugin/TUI actions must serialize;
- terminal close/reopen must not disturb tunnel;
- Omarchy launch/focus/theme checks are distinct from standalone Arch/Nix TUI
  behavior.

## 15. Exact SHA discipline

Every handoff involving runtime/migration/local validation records:

- base SHA;
- feature head SHA;
- dependency PRs/stages;
- cloud/parity checks;
- unchecked host gates;
- current owner language/path.

If head changes, previous evidence applies only where unaffected; repeat
materially affected checks.

## 16. Release and marketplace model

Keep concepts separate:

```text
main                 stable owner-approved release snapshot, docs included
dev/<topic>          short-lived task branch + PR
beta/<version>       temporary selected development/integration/soak assembly
rc/<version>         temporary exact release candidate
version tag          immutable project release
marketplace snapshot exact reviewed plugin commit
native package       exact built/tagged application release
```

Marketplace verification covers an exact commit, not all future commits with
unchanged runtime bytes. The current catalog implementation compares observed
upstream SHA with the verified SHA: a difference produces `update-unverified`
while retaining `verificationSnapshotStatus: verified` for the old snapshot.
There is no Markdown-only exemption. A pending exact-commit request is not
invalidated by another commit, but does not cover that new commit. See the
[marketplace projection](https://github.com/omacom/omarchy-plugin-marketplace/blob/main/scripts/catalog-verification.mjs)
(checked 2026-09-22). Consult actual request/registry state, not historical
release prose, before claiming verification or publication.

Keep main unchanged while preparing the next candidate. Batch applicable docs
and code into the owner-authorized update, then submit the final exact SHA only
when marketplace submission is separately authorized. A serious documentation
or security correction may justify an earlier owner-authorized update; never
hide a necessary fix merely to retain a badge.

### Release reconciliation checklist

The RC PR body must record these items before proposing an update to main:

- Starting main SHA and all included source PR/head identities; no silent
  overwrite of another agent's work. List excluded/deferred PRs and reasons.
- Reconcile `DEVELOPMENT_ROADMAP.md`, `docs/roadmap/CURRENT_STATUS.md`, affected
  feature contracts, agent rules and user guides with the actual candidate.
  Explicitly review pending `dev/docs/*` PRs and accepted issue decisions.
- Apply [public guides follow main](../development/README.md#public-guides-follow-main):
  trace affected in-app help destinations and review their actual instructions
  against the proposed main/native delivery. Separate historical and draft
  guidance; update the affected public guides together with the implementation.
- Preserve historical exact-head evidence and failed/unrun gates. Label new
  work RC-integrated, not released/complete, until the applicable event occurs.
- Record resolved doc conflicts and remaining decisions; do not cherry-pick
  implementation while forgetting its acceptance or roadmap changes.
- Run combined checks; repeat host gates only where integration materially
  changes tested behavior. Record the exact RC head and remaining release gates.
- Apply the [installation user-path matrix](#installation-user-path-acceptance)
  when setup, native requirements or the frontend/runtime compatibility changes.
  Clean first-use acceptance cannot substitute for an existing-user update.
- Obtain explicit owner authorization for the main update. Afterwards fetch,
  verify remote main, reconcile source PRs/issues and clean up only safely
  included branches. Retain independent evidence PRs and the Python archive.
- Keep tag/assets and marketplace authorization separate. When authorized,
  submit the final main SHA and record the actual request/outcome in its PR or
  issue without another ceremonial main commit that immediately changes SHA.

### Installation user-path acceptance

Select these scenarios for changes to setup, supported native packages or the
frontend/runtime boundary. Record actual starting package/source identities,
the normal entry action, visible continuation and final outcome. Use installed
user paths, not preinstalled developer bundles or manual state repair:

| Starting state | Required outcome |
| --- | --- |
| Clean user, application and companion absent | Normal plugin add and guided first-use reaches ready without hidden prerequisites. |
| Previous public stable application and preserved data; plugin alone updated through Omarchy | A clearly offered supported update route, or an explicit actionable compatibility limitation. Do not treat this as fresh activation. |
| Packages installed; enrollment, selection or activation incomplete | Check again exposes the correct remaining action, without blind re-enrollment or profile reset. Exercise the relevant interruption boundaries separately. |
| Current release components stopped after Quit, disable or remove/re-add | Supported reopening keeps data and distinguishes stopped components from missing ones. |
| Unsafe, busy or outcome-unknown state | Mutations refuse with useful diagnosis and a reachable safe exit/recovery explanation; never force cleanup to make the test pass. |

A test which expects `needs_attention` proves a safe refusal, not a usable
upgrade or setup flow. Review the actual offered action and its implemented
target; a help link alone must not be described as an automated updater.
Likewise, matching displayed versions do not prove matching immutable package
bytes. Missing installed rows stay unrun and block readiness of that affected
user path, rather than inheriting a clean-install PASS. Preserve earlier
reports' scope and negative evidence; do not retrofit acceptance into history.

For a component-update fixture, retain the state produced by completed public
setup **and subsequent normal onboarding/routing choices**, not only a synthetic
stopped default store. A selected managed pair may keep its setup backup while
ordinary preset selection stores portable routing bytes; runtime rendering adds
the DNS flags. Exercise supported preset/mode combinations deterministically
and the affected installed continuation. Initial template conversion and
package-only preservation are different admissions: do not borrow a completed
setup's authority for an absent/invalid selector, or delete retained data to
make either path pass. Keep pending/unsafe/changed-member refusals covered.

Development fixtures must use the existing SHA-qualified snapshot packaging
mode, or an explicitly named beta/RC version. Do not assemble a feature branch
with the public stable package label merely because its Cargo version has not
changed. `--stable` is reserved for the selected release assembly, not ordinary
feature testing. Before handing a VM back for public installation acceptance,
record widget SHA plus installed application/companion producer and payload
identities; restore the matching public pair through the supported package path
if needed. Widget remove/add alone does not replace native development packages.

The marketplace plugin never silently builds Cargo sources or installs the
standalone package.

The root README is a product page, not the development ledger. Keep detailed
developer instructions discoverable through full-source AGENTS, and user-agent
instructions through distribution AGENTS; use the
[documentation and retention policy](../development/README.md) for their
placement. Repository cleanup must preserve useful roadmaps and evidence, not
lose their source entry or ship developer records as runtime payload.

## 17. Normal flow examples

Plugin/UI feature:

```text
declared full-source base -> dev/<topic> PR -> declared gates
              -> optional beta/<version> + reconciled docs / combined checks
              -> rc/<version> scope freeze + final release gates
              -> reviewed user export / distribution gates
              -> explicit owner main authorization -> user main
```

Rust migration slice:

```text
main
  -> establish/reference fixtures
  -> Rust candidate + differential gate
  -> host gate if applicable
  -> Rust ownership cutover for slice
  -> merge
  -> later PR removes Python oracle when safe
```

T1/R5:

```text
Python plugin owner
  -> Rust runtime package present but inactive
  -> migration preflight
  -> explicit one-owner cutover
  -> plugin semantic bridge
  -> compatibility window
  -> R6 Python retirement
```

This workflow exists to avoid two failure modes: a giant unverifiable rewrite,
and a permanent hybrid product which requires both Python and Rust forever.
