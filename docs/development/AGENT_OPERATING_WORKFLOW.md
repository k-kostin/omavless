# Agent operating workflow

Owner-directed process correction, October21, 2026. Use for NEW work and
continuation; frozen attempts retain their original contracts and outcomes.
This sequences the [execution policy](EXECUTION_POLICY.md) and the owner-required
pre-feature research stage (October27). It grants no new privilege, retry
allowance or publication permission. Full-source guidance is
distributed only after integration; a local checked candidate is not integrated.

## 1. Resolve authority once per scope

Read current owner decisions, task ownership and source instructions. Record
the target, allowed actions, exclusions and decision reference, without secrets.
Reassess only when the target/scope changes, authority is revoked or actual
evidence conflicts. A compaction or unchanged heartbeat is not revocation.

| Situation | Next action |
| --- | --- |
| Existing owner authority covers the exact target/action | Continue under that authority; do not ask for it again. |
| Authority exists, but an input/tool/prerequisite is genuinely unavailable | Diagnose the technical dependency; request only the missing input once. Do not relabel it as missing permission or invent a human-only requirement. |
| New target/action or explicit owner choice is required | Explain the precise scope change and obtain that decision before effects. |
| Prior effect or original completion is uncertain | Stop dependent mutations; follow the execution policy's observation/recovery path. |

Where guest sudo entry is authorized, use only its verified normal guest prompt
with legitimately available input. Keep credentials out of argv, environment,
files, logs, memory pages and automation prompts; never search or guess them.
Unavailable input remains a real dependency. Agent-entered authorization is not
physical-human acceptance. Guest authority does not include the physical host.

## 2. Keep one current plan

### Value and release scope

Before commissioning research, implementation or a harness, identify the smallest
safe user outcome for the selected release. Classify the feature as core,
supporting or optional by its contribution to that outcome, not its technical
interest. Record what already works, the minimum remaining delivery and what can
wait. Use the cumulative budget below; implementation, acceptance infrastructure
and waiting all count. A feature's inclusion in a roadmap is not a reason to
develop its broadest possible version.

At every retrospective, the primary must review value as well as technical
failures: what useful behavior was delivered, what remains, its expected cost,
and which more valuable release work it blocks. Evaluate the next investment
on its future benefit; already-spent effort is accounting, not a reason to finish.
Do not wait for the owner to notice disproportionate spending.

For a supporting or optional feature, review scope BEFORE another expensive
batch when its cumulative budget is exhausted or infeasible, two end-to-end or
harness attempts fail without a usable increment, or another tooling approach
is needed after a batch delivered no usable behavior. It must not roll into a
second working day without this explicit value and scope decision. These are
planning checkpoints, not product deadlines or permission to kill an operation.

Present concrete alternatives and recommend one: finish a smaller safe MVP,
split delivery across versions, defer the feature, or drop it. Compare the
remaining user value, cost and release impact. Routine implementation choices
within the approved outcome remain the primary's responsibility; changing an
agreed feature or target version requires the owner's concrete scope decision.
Until that decision, settle owned work safely and preserve evidence rather than
launching another costly batch for that feature. Continue independent authorized
work where the approved dependency order permits it.

Apply the selected decision to the current plan and release dependencies.
Preserve useful code and original results; a deferred feature is not PASS.
Keep unfinished functionality disabled or excluded from the release through its
existing trusted selection boundary. Reduce feature scope, not required safety,
privacy, correctness or recovery guarantees. Bugs that threaten the shipped
core or user data still require correction or a safe release exclusion.

The retrospective is complete only when it records the chosen scope/version,
the disposition of the unfinished work, the next valuable outcome and its finite
remaining budget. Renaming a harness, adding agents or renewing a timebox does
not replace this decision. The owner's October28 T3 split is the first applied
case: read-only Connections in0.9.9, new Single/Set Close retained for1.0.0.

For process findings, also apply the mandatory
[retrospective closure and distribution gate](EXECUTION_POLICY.md#retrospective-closure-and-distribution).
Close the checkpoint with finding → applied correction → behavior check →
distribution status, including when no release-scope change is needed. Follow
that existing gate rather than treating a saved retrospective as the correction.

### Research before feature implementation

Before implementing each new feature, follow [Feature research](FEATURE_RESEARCH.md).
The primary reads the closest existing implementations and posts a self-contained,
ready-to-copy ChatGPT Pro Deep Research request in this chat for the owner to run.
Keep the feature `research_pending` until the report is returned, its material
claims are checked against primary sources, and the applicable design/test choices
are recorded in the existing checkpoint. The external report informs the primary's
decision; it is not implementation authority or acceptance evidence.

For an active feature, apply this stage before a substantial new approach or
bespoke harness. Reuse an accepted report within its unchanged scope; routine
fixes do not restart research. Refresh only new questions or changed applicability.
While awaiting the report, prepare read-only context and perform independently
authorized work; keep dependent implementation/new experiments pending. Settle
already-owned operations safely under their original contracts. A missing report
is a requested research dependency, not a request to renew existing permission.

### Outcome and cost budget

Use one primary by default. Delegate only an authorized independent deliverable
whose benefit exceeds coordination and repeated context/review cost. Keep the
required independent reviews on one frozen affected candidate; refresh only the
changed boundary and its dependencies after a correction.

Before estimating, separate missing product behavior, missing required evidence
and broken tooling in the current completion matrix. Each open row names the
user guarantee, owning requirement, earned evidence, required evidence layer
(source, integration, installed or release), and the next concrete proof.
Keep the selected item's boundary stable; add a criterion only for an applicable
requirement or a newly demonstrated defect. Broader research, platform and
release obligations keep their own disposition. Preserve explicitly required
installed and security gates; an unreachable fault input is an applicability
question to resolve before building its harness, not a silently waived check.
Estimate implementation, tooling and acceptance separately. A proof method
which has not been selected remains unestimated; do not turn it into a promised
number of days or describe it as an unimplemented user feature.

Before declaring that only CI remains, reconcile each changed write, stop or
privileged boundary with its positive ordinary-path evidence. Registration,
negative admission controls and an initially idle process prove different
claims; name the missing effect/return proof at its required evidence layer.

Before work, name the plan item, complete supported outcome, completion evidence
and a finite cumulative budget covering discovery, harness, implementation,
review, build/CI, installed checks, rework and closure. Carry previous spending
on the same outcome across successors. When the budget becomes infeasible,
record the reached boundary and changed feasibility before choosing the finite
remaining work. A smaller diagnostic can finish as a diagnostic; it cannot
close the original product outcome. Stop after the owner's selected item; a
one-item instruction does not resume a paused recurring automation.

At a cost retrospective, distinguish account-wide usage from attributable task
cost. Use available account measurements at the productive batch boundaries;
missing per-task accounting stays UNKNOWN. Neither an overnight grant nor an
ACTIVE scheduler supplies an unlimited allowance. A new quota concern requires
an explicit operating choice, without buying credits, consuming reset grants or
changing models automatically.

Keep the operational checkpoint normally within 80 lines. Each requested outcome
has exact inputs, operator, earned gates, remaining dependency and next action.
Use explicit states: actionable, external-wait, owner-choice, complete. A
terminal failure is actionable diagnosis, not unchanged waiting.

Name the current activity separately: product implementation, harness work,
acceptance or waiting; scheduler ACTIVE is not feature development ACTIVE.
Unimplemented tooling is agent-owned work, not an external blocker. For each
blocked action name the missing input or proof and the exact release condition;
list independently actionable work within the approved order. A held actor
blocks only actions with a demonstrated dependency. Preserve an explicit owner
fence even without a technical dependency, but keep it separate from tooling
gaps and unavailable input. Claim exhaustion only against named alternatives,
not because prepared proposals are complete.

A no-defect assessment closes only that assessment, not the feature backlog.
Do not require a pre-existing bug to implement an approved missing capability.
After a source slice or negative assessment, select the next complete user
outcome from the authorized feature contract, not another renamed bug search.
Before entering quiet wait, classify the remaining user outcomes in the authorized source scope:
implemented but awaiting acceptance, independently implementable, or blocked by
a named unavailable input/decision. A blocked installed step does not block
independent source work merely because integration remains ordered. Do not
broaden source authority to later tracks, bypass a held actor, or manufacture
an unnecessary feature to keep busy. If no complete supported outcome is
selected, report that planning gap once and replan; scheduler wakeups must not
silently replace the next engineering decision. Prove this correction by
actually starting the chosen user outcome, not only a rule/navigation test.

Replace superseded current text. Keep original receipts and historical limits
behind links under the [retention policy](README.md#compact-operational-checkpoints).
Archive the complete prior index before compaction; historical ACTIVE/PENDING
is not present custody or an instruction to restart it. Read the applicable
history when a dependency or diagnosis needs it, not on every heartbeat.

Read each required page in full once per unchanged phase, retaining its revision,
body hash and read time. Select one canonical body from a tool response rather
than printing both content and compiled truth. Full readback comparison can run
against the complete returned body without printing it again. Preserve the full
prior index when compacting or replacing it; small material edits need their
original import and full readback, not a new historical archive each time.

### Storage is part of the outcome budget

Apply the [proactive retention gate](README.md#proactive-retention-gate) before
allocating another checkout, build cache, artifact set or VM fixture, and at
phase closure, pause or handoff. Reuse the authorized checkout and compatible
cache; a new commit, PR or agent does not justify another full copy. Complete
eligible retirement before new allocation. Keep named exceptions in the same
checkpoint, with an actual consumer and release condition. Do not defer this
work until storage pressure or an owner reminder.

## 3. Measure the baseline before effects

Check critical input availability before harness implementation or delegation:
use existing evidence or one permitted cheap observation to establish the
required environment, ordinary entry/return, access, legitimate input and
original-process custody. Record unavailable or unmeasured dependencies first.
Authority is not input availability; checking availability never permits secret
lookup, a new prompt after an unanswered request, or probing an owner-held actor.
If blocked, select only work independent of that dependency and useful to the
same approved outcome; do not build speculative support for an unusable route.
Refresh volatile facts immediately before effects, not on unchanged wakeups.

For an unfamiliar tool or parser boundary, earn the smallest permitted actual
interface sample before constructing a large harness. Bind the selected version,
numeric/text grammar and original completion. Derive sanitized fixtures from
that sample; a version/help probe or a synthetic GREEN alone does not qualify
the actual output grammar. Keep raw private input outside the diagnostic surface.

Use the existing owned observer/driver and one minimal read-only preflight.
For an installed scenario bind the actual guest/process identity, executable
and shell/config root, native/frontend inputs, service active AND enabled state,
requested network state and the state-preservation categories the scenario needs.
Record safe values/digests only; do not inspect private contents unnecessarily.

Derive expectations from that measured baseline. A different shell path or
enabled unit is an applicability mismatch, not permission to change the machine
to fit the script. Revalidate volatile identities immediately before their
effect; reuse unchanged static evidence only within its proven applicability.
Separate files-installed proof from distinct loaded-feature proof.

Start connection diagnosis at the ordinary UI/setup path and exact selected
working input before assigning a failure to credentials or a provider. Keep UI
readiness, proxy reachability and TUN/host-policy failures distinct; a timeout
alone identifies none of them.

Before batching lifecycle actions, read the actual service's rate/restart limits
as well as action deadlines. Pace the controller outside product operations;
limits do not authorize policy changes, clearing failure counters or replaying
earned scenarios. Preserve completed checks and repair only the missing return.

## 4. Qualify the harness before the live journey

Prefer the maintained procedure and the smallest real end-to-end scenario.
An affected-boundary review is enough for a narrow correction; full independent
review remains required where the execution policy changes authority or safety.
Do not manufacture a new wrapper/observer merely to rename each refusal.

Keep one maintained driver with fixed-purpose interfaces. Bind fresh identities
as independently checked data where that interface supports it; revalidate
custody before effects. Review changed logic and affected invariants rather than
recreating the driver for each PID or planning window. Frozen executors retain
their contracts; this does not admit arbitrary paths, methods or caller claims.

Freeze one user-visible journey and its complete kit in the existing checkpoint:
initial state, ordinary entry/exit, success and refusal criteria, every interface,
path, permission, dependency, original process owner and restoration reserve.
For preserved data that the journey will replace, qualify recovery input which
outlives the initiating process and can be read independently before mutation.
A key available only inside that process is not an independent return path.
Use the owning private-data contract or wholly disposable synthetic input;
this is not authority to persist credentials or broaden file access.
Keep one cumulative preparation clock for the same user outcome, from its first
start through rework and reviews. Timebox the finite missing work against the
measured delivery cycle. Do not automatically commission another preparatory
component when it expires: the primary chooses a smaller supported complete
route, a finite implementation batch, or an honest blocked disposition. A new
budget requires new feasibility evidence, remaining work and a completion test;
renaming the task or starting another heartbeat does not reset spent time.
This planning budget cannot extend product deadlines or terminate retained actors.

After two installed attempts for the same outcome fail in the harness before
the intended product boundary, stop new VM dispatches for that path. Count them
across renamed successors. Preserve their original effects and custody, reproduce
the demonstrated fault against the complete real-provider route, and qualify
its correction before selecting another installed attempt. A new attempt also
needs enough measured preparation and return time within the cumulative budget;
another planning window does not supply that evidence. Continue independently
actionable in-scope work without replaying the failed operations.

Assign the complete missing link, not another prerequisite proposal: fixed
interfaces, ordinary terminal result, refusal/unknown settlement and one
composition check must fit the same deliverable. Delegate only when authorized.
Trace each proposed harness guarantee to an existing contract or measured failure;
use the maintained procedure where it already supplies that guarantee. A new
helper is justified by the missing link it closes, not by another component's
GREEN. Keep component evidence distinct from whole-kit qualification and stop
construction when the declared deliverable is complete. Required safety,
negative controls, crypto, custody and runtime deadlines remain unchanged.

Before a new expensive producer or live dispatch, exercise the complete parent
route with the exact real providers: lexical dependencies, command shape,
framing, timing, original-child settlement and owned cleanup. Check loaded
package selection and the entire journey's budget against the actual environment.
A matching function hash or a callback substituting success does not prove the
provider can run in that parent. A collection of component passes is not whole-kit
qualification. Keep model/tool round trips outside short-lived actions; the
bounded controller acquires fresh evidence and acts within the existing deadline
without renewing its observation timestamp. A known missing link refuses
admission before build or guest dispatch; stale environment evidence remains
UNKNOWN. Where an owner holds an actor, preserve it and forbid a replacement
actor/namespace as a bypass. Map its actual dependencies separately from
unimplemented tooling.

Derive sanitized positive fixtures from the actual selected interface/schema.
Validate envelope fields and types exactly. For preservation comparisons,
separate state from documented per-request metadata such as a correlation ID.
Exclude ONLY the demonstrated volatile field; reject every other changed field
and retain independent private-byte checks where required. Prove the old
comparison RED and the corrected one GREEN with inert controls before live use.

Exercise expected enabled/disabled baselines, wrong identity/root, malformed
and bool-versus-int receipts, child-success/outer-refusal, late/incomplete output
and absent prior-phase records as applicable. Verify nonzero selected cases and
the project's actual pinned toolchain. A model fixture is not installed proof.

For a finite server, reserve time for the journey and owned cleanup before
starting. Aggregate success follows original child/server EXIT0 and required
listener/resource closure, not an early success marker. Uncertain mutation
completion stops dependents; it does not authorize a compensating delete,
automatic restart or extending the original deadline.

## 5. Classify each original result

Retain both the product child outcome and the harness qualification separately.
Design bounded privacy-safe stage diagnostics before execution: closed stage
and failed-predicate codes, reached-effects class, original child exit/late flag
and identity. Preserve UNKNOWN when the first failed predicate was not captured.
Do not print exception strings, raw remote bodies, headers or private snapshots
to improve a generic refusal. Use sanitized exception classes/numeric status
only where that diagnostic surface is already admitted.

| Observed result | Continuation |
| --- | --- |
| Original child and required postconditions succeed | Admit that exact gate and continue. |
| Child succeeds, outer verifier refuses | Keep the gate failed/unqualified; diagnose the harness separately. Later observations do not retroactively pass it. |
| Known refusal before effects | Correct the demonstrated applicability/harness defect; qualify a separately admitted successor. |
| Effect/completion unknown | Preserve the scope and stop dependent mutations; no blind resend/cleanup. |
| Hosted infrastructure transport failure | Preserve the original; use only the applicable bounded retry authority. A green retry is a new attempt, not a rewritten failure. |

## 6. Publish meaningful checkpoints, not bookkeeping pushes

Prepare a local change before requesting review. A reviewable change or a
required hosted test earns its first Draft. A session transfer, a progress
report or an unchanged wait does not. On completion apply the
[branch cleanup lifecycle](../roadmap/DEVELOPMENT_WORKFLOW.md#branch-cleanup-lifecycle)
and the [retention policy](README.md#proactive-retention-gate).

Reviewers retain their own reports. The primary records its decision, original
evidence links and remaining gates in one material checkpoint. Fold dispatch-only
metadata into the next such checkpoint unless authority, custody or a new blocker
changes; the owning memory procedure still governs every actual shared write.

Before final producer/pin publication, reconcile ALL selected-tuple consumers:
metadata, frontend/DNS expectations, inventory, update/remover allowlists and
their existing positive/negative tests on both declared architectures. Run the
actual focused selectors and confirm the hosted runner discovers new tests.
Keep assertions, provenance and the reviewed native-input projection intact.

Batch compatible scenarios on one unchanged package pair; select compatible
runtime corrections before producer freeze. Keep incompatible initial states
separate rather than clearing data to force a batch. Reuse earned gates only
within their exact input/projection and environment applicability; do not
rebuild native archives solely for harness/prose changes with unchanged native
inputs. This does not waive final exact-source CI, affected installed checks or
independent merged distribution admission. Prepared proposals are not delivered
features and extra agents cannot parallelize a serial acceptance dependency.

Run affected local checks and review, then use automatic exact-head Test on
the Draft PR. Freeze the reviewed native source when packages are needed, then
dispatch only the required architectures using the [native producer
procedure](../../packaging/release/README.md#native-architecture-builds-without-a-personal-omarchy-host). Inspect the
actual archives and matching pair, then run the applicable installed checks.
Both architectures from the same frozen producer are required for delivery.
Budget the native jobs actually requested, and keep final PR Test, independent
development-push Test, source CI and FIRST as separate gates.

Discover each exact-head CI dependency once; retain run/event/attempt/job IDs.
Follow only that running dependency to all required terminal jobs/steps. Stop
polling a completed gate. Reopen only gates affected by new inputs or a declared
contract; report-only changes belong in the owning checkpoint, not source pushes.
Required own PR and independent exact merged-push checks, export/source-CI and
first generated bootstrap remain separate under existing contracts.

Record original queue/compile/test/step durations when available; UNKNOWN is
better than inventing a breakdown. Optimize only a measured bottleneck, keeping
assertions, fault/configuration coverage, crypto, trust and deadlines. No
automatic full local duplicate matrix or speculative cache/CI redesign.

Track implementation, harness, build/CI, VM, rework and waiting separately using
original start/end records. Mark missing active durations UNKNOWN; identify
overlap instead of adding observation lag to work time. Record new launches as
zero when none occurred, not the historic cost of those stages as zero. Verify a
process change in the live queue/next applicable execution as well as its source;
navigation tests alone prove neither compliance nor time saved.

### Early feedback and timings

The maintained Rust runner executes all existing format/type/lint configurations
before long tests. Its `OVT_CHECK_START` / `OVT_CHECK_END` records identify each
command, elapsed seconds and original exit status without echoing arguments.
Use these command wall times with Cargo's build/test output; a command duration
alone does not distinguish compilation, fixture setup and test execution.
Preserve the complete recipe and serial deadline-sensitive fixtures when changing
scheduling. When changing a `#[cfg]` predicate or a gated test helper, compare
its predicate with each caller's predicate. Run focused lint on the selected
product tuple and the smallest applicable CI feature combination that omits
the caller. Inert recipe tests prove command preservation and fail-fast behavior,
not a hosted speedup. Measure total CI time on the next ordinary candidate;
start a separate profiling experiment only for a remaining specific question.

## 7. Wait quietly, close explicitly

Keep a continuation compact, normally within 25 lines, with links to the current
checkpoint and canonical procedure. Store only scope/boundaries, current exact
dependency, original operation/attempt IDs, next admissible action, real missing
input and completion disposition. Do not copy old receipts or credentials.
Use the product's scheduler/wait mechanism; retain one observer per dependency.

### Hosted CI completion

For a NEW exact public-source CI dependency, prefer one supported completion wait
over coarse scheduled wakeups when the current tool session can remain active.
After binding its repository, full head, workflow, event and attempt, an existing
GitHub CLI session can use [the documented run wait](https://cli.github.com/manual/gh_run_watch):

```sh
timeout 30m gh run watch RUN_ID --repo OWNER/REPO --compact --exit-status --interval 30
```

Replace the three placeholders with the already discovered dependency. Keep the
original local child/session and consume output through waits of at most 60s;
stay quiet on unchanged progress. Start no second observer or custom service.
The 30-minute bound ends only this read-only observer, never the hosted run.
An observer timeout, transport/auth refusal or lost result is not a CI outcome:
retain it, apply stalled-operation triage and use the existing scheduler if a
live wait is unavailable. Keep existing authentication unchanged; unsupported
credentials are a tool limitation, not a reason to obtain different credentials.

Completion is a signal to read back the bound run/attempt and ALL actual jobs
and steps once through the existing evidence path. CLI exit success alone does
not admit a gate. An unexpected head/event/attempt invalidates this wait's
applicability; preserve the observation rather than adopting the new attempt.
Stop at terminal state; completed gates stay closed. Frozen attempts retain their
original observation restrictions. PR, independent merged-push and distribution
admission remain separate. Record actual completion-to-observation lag; a shorter
poll interval is an expected improvement, not measured time saved.

### Stalled-operation triage

Before waiting, record the original operation/attempt, queued/running/unknown
state, observable progress signal, last material progress time, next check and
the exact outcomes it blocks. In particular, queued is not started, and a
still-present folder proves neither execution nor failure. Never invent a
completion API, operation ID or proof of absence.

When two consecutive observations show no progress, or after 30 minutes without
an observable start/progress signal, reassess instead of repeating the same
poll. These are review checkpoints, NOT operation timeouts: they do not permit
kill, resend, compensating cleanup, deadline changes or a late PASS. A known
running compile/test may legitimately take longer; compare its actual phase
and recorded durations before calling it stalled. Preserve the original result.

1. Draw a small resource/dependency map: operation, potentially affected paths,
   refs/registrations, required completion proof and blocked next actions. For
   an unknown mutation, block only actions whose safety depends on that outcome.
   A shared Git directory can be a real dependency; document it rather than
   assuming every other task is either safe or blocked. Independent reads,
   preservation planning and separately authorized source work remain eligible.
2. Use one bounded supported status/diagnostic path if available. A missing
   status/completion API is a concrete tool blocker, not evidence of success,
   failure or ownerlessness. Keep the original operation fenced. Any new recovery
   or remaining authority must come from the owner, not this triage.
3. Replan all requested outcomes. Execute authorized independent work; list
   exhausted alternatives and the exact unavailable input/tool where none remain.
   Preserve useful future work with its source carrier and next task before
   retiring a working folder; branch deletion is a separate decision/check.
4. Report once when productive work stops: last actual result/time, what is
   waiting, what cannot safely proceed, and the smallest required decision or
   external change. An unanswered question is not repeated on each pulse. A
   scheduled observation is not development progress. Keep an explicitly
   requested monitor active, but back off unchanged observations (normally up
   to hourly) and notify only a meaningful change. Respect an owner's explicit
   cadence; absence of that cadence is not a reason for frequent empty polls.

### Outcome reporting

Lead with the plain-language outcome, last actual change and time, then the
blocker and next action. If no development or cleanup occurred since the last
checkpoint, say so when asked; do not substitute tool-call counts or "continuing"
for progress. Report GitHub branches, local branches and working folders
separately. Explain a working folder as a local project copy when that distinction
matters; a reviewed catalogue, saved future-work plan, removed folder and deleted
remote branch are different outcomes. Avoid internal identifiers unless they
help the owner make the next decision; retain exact technical receipts below.

For unchanged external waits, do no VM probes, closed-CI replay or memory imports.
Notify only material completion, a new real error or a needed decision, subject
to higher-priority required progress updates. A scheduled wakeup is not renewed
effect authority. An available authorized next step must not be silently dropped.

Apply the [whole-task closure check](EXECUTION_POLICY.md#delivery-closure-check).
Settle original owned children, restore the declared state and complete the
[retention gate](README.md#proactive-retention-gate), including exact dispositions
for retained exceptions. A pause stops product/VM work; it does not erase the
primary's responsibility to retire already completed disposable outputs within
existing authority. Preserve explicit owner stop boundaries. Save the material
checkpoint through the existing memory procedure. Pause only the completed continuation; a later
task does not reactivate it. Report local adoption, checked source and integrated
distribution separately. Documentation tests protect discovery, not actual
agent compliance or measured performance improvement.
