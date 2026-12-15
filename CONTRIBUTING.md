# Contributing to OmaVLESS

Start with [current delivery status](docs/roadmap/CURRENT_STATUS.md) and the
[delivery roadmap](DEVELOPMENT_ROADMAP.md). Check open issues and PRs before
starting overlapping work. Agents additionally follow [AGENTS.md](AGENTS.md)
and its mandatory detailed guide.

## Source layout

| Area | Responsibility |
| --- | --- |
| `plugin/` | QML frontend and presentation modules |
| `crates/` | Rust application, runtime and domain logic |
| `packaging/` | Host packaging and offline release assembly |
| `templates/` | Runtime configuration templates |
| `tests/`, `tools/` | Isolated checks, recorded fixtures and developer tooling |
| `docs/user/` | Installation, controls, troubleshooting and security |
| `docs/development/` | Agent guidance and documentation/retention policy |
| `docs/roadmap/` | Architecture, feature contracts and delivery status |
| `docs/testing/` | Acceptance procedures and reproducible evidence |
| `skills/` | Reusable project review/localization procedures |

Root manifest/launchers/install entry points remain where Omarchy expects them.
The source repository is not the installed payload: the release assembler ships
an allowlisted frontend, not agent guidance, tests or developer tooling.

The panel renders one native catalog and reads live VPN state separately.
`Service.qml` coordinates native snapshots, application availability and
shared mutations through one internal action transport. `NativeProfiles.qml`
and `NativeSubscriptions.qml` own their editors and scoped reads.
`NativeImport.qml` owns acquisition and preview, and `NativeBatchOperations.qml`
owns daemon jobs and probe results. The panel receives their presentation
state and named actions. Dedicated modules handle traffic, ping, diagnostics
and recorded traffic. On a cold start or a failed snapshot,
the panel waits for native facts or offers the applicable setup or recovery
action. The archived frontend is outside that lifecycle.

## Workflow

Since October16, main is the generated stable user distribution. For development
start from the declared full-source entry in the
[source/distribution map](docs/development/STABLE_DISTRIBUTION_TRANSITION.md#current-map--after-fix8-delivery),
not a stripped main checkout or the user's installed plugin. Keep immutable
released source separate from later developer-rule updates.

Start a narrow `dev/<topic>` branch from `development` or the selected
candidate. Open one Draft PR when the change is ready for feedback or needs
hosted checks. Include the user impact, tests and remaining risks. Keep
session notes and local experiments out of Git. Optional kind prefixes include
`dev/fix/<topic>` and `dev/docs/<topic>`. A temporary `beta/<version>` assembles
selected development checkpoints; a later `rc/<version>` freezes release scope.
Neither is a second permanent product or a separate set of docs. Current
0.9.8 delivery came from `dev/098-stable-preparation` (#726), now merged and
retired, with the selected `rc/0.9.8` Backup-only scope and stable `v0.9.8-fix.1`
delivery; see [selection and affected gates](docs/development/RC_098.md). New work
uses the current full-source base. Internal RC
freeze need not repeat public provisioning at each version. The publicly
accepted artifact baseline is `rc/0.9.5`; `beta/0.9.5` retains development history and
`rc/0.9.0` remains unchanged as superseded acceptance history. Only release
fixes belong in the selected RC; new scope needs a separately declared branch.
Follow [the canonical workflow](docs/roadmap/DEVELOPMENT_WORKFLOW.md) for ownership,
exact-head gates, affected rechecks, merge approval and cleanup. Existing open
branches need not be renamed for cosmetics. Published releases use immutable
version tags and an exact reviewed marketplace snapshot.

Main is the stable user release snapshot, user documentation included. Docs-only PRs do
not have automatic merge permission. Keep daily status in issues/PRs, include
the next roadmap/docs revision in the named beta/RC, and complete the workflow's
release reconciliation checklist before an explicitly owner-authorized main update.
Developer retrospectives and rules stay in full source, not the user export.

## Checks

```sh
./tests/run.sh
./tests/run-rust.sh
git diff --check
```

For focused frontend checks, run the affected `tests/test-native-*.js` suites
with Node, followed by `bash tests/test-qml.sh`. The latter checks shared
QML contracts and runs `qmllint` when available. The general runner includes
two QML tests with synthetic backends and private home directories.
`tests/test-native-flows-qml.js` covers the real Service import, export, batch
and action paths with Quickshell. The recorded-traffic test also needs the
Omarchy QML imports. Each reports a skip when its environment is unavailable.

These are local development checks, not proof of live networking or installed
UI behavior. Read the [testing index](docs/testing/README.md) and
[acceptance policy](docs/roadmap/ACCEPTANCE_ENVIRONMENTS.md) to select additional
gates. Host/lifecycle scripts are not an unattended bulk test suite; preserve
the user's VPN and follow their authorization requirements.

Before reusing a local Cargo cache, compare the compiler, feature set, profile
overrides, debug information and incremental settings with its existing outputs.
A mismatched debug/incremental profile can rebuild dependencies and exceed the
storage budget even with the same toolchain and target directory. Declare these
settings before allocation; local symbol-storage choices do not change the
hosted CI recipe or qualify an unrun configuration. Pin Cargo subcommands too:
an absolute `cargo` and `RUSTC` do not prevent `cargo clippy` from finding a
system `cargo-clippy`/`clippy-driver` through `PATH`. Check both Clippy versions
and put the selected toolchain's bin directory first before allocation.

Some Rust crash/recovery controls re-execute `std::env::current_exe()`. Do not
rebuild their active test ELF, even for an unrelated focused filter: replacing
or unlinking that pathname can make the running suite's next re-exec fail with
ENOENT. Compile once, copy the exact ELF to a unique private HOME location,
verify its hash, and run that immutable copy; alternatively reserve a separate
Cargo target for the whole suite and leave it untouched until original completion.
Keep durable private stdout/stderr and the original exit status. A later isolated
pass does not relabel an earlier failed run, and this scheduling problem does
not warrant changing application recovery code.

The Rust runner optimizes only `sha2` and `argon2` in Cargo's test profile,
explicitly keeping debug assertions and overflow checks in both dependencies.
These per-invocation overrides are passed only to `cargo test`; ordinary
build/check/clippy/run commands, release builds and the parity executable are
unchanged. Runtime code keeps its default debug profile. Real cryptography,
Argon2id's 64 MiB/three passes/one lane, inputs, fault cases and deadlines are
unchanged. Every original test configuration/filter remains required. A focused
speed measurement is not evidence of whole-CI speed or timing-sensitive
coverage.
Static format/type/lint checks run before executable tests. Each command emits
an `OVT_CHECK_END` line with its closed label, elapsed seconds and original exit
status; arguments are not repeated. This is command wall time, not a separate
compile/test measurement. Follow [early feedback and timings](docs/development/AGENT_OPERATING_WORKFLOW.md#early-feedback-and-timings)
and [hosted CI completion](docs/development/AGENT_OPERATING_WORKFLOW.md#hosted-ci-completion)
to diagnose the next ordinary run without duplicating a full matrix.
When probing an isolated Rust toolchain, bind its `CARGO_HOME`/`RUSTUP_HOME` and
disable automatic installation (`RUSTUP_AUTO_INSTALL=0`): even `--version` on a
rustup shim can otherwise initialize the ordinary user's toolchain store.

For docs-only work, verify local links, discovery paths and any affected tooling.
Never repeat unchanged R6/live acceptance merely to update prose. CI may still
run its normal full suite. Runtime changes need owning regression coverage and
the applicable exact-head host gate.

## Documentation and privacy

Keep README focused on installing and using the product. Put architecture,
test counts, source identities and engineering decisions in the relevant docs
or PR, following [the retention policy](docs/development/README.md).
Preserve useful historical evidence; do not delete reports simply to shorten a
directory listing. Private fixtures, exported configurations, backups, raw logs,
unreviewed screenshots and build outputs never belong in Git.

To discuss a problem, provide the bounded support report, reproduction and
versions; do not post private profiles, endpoints, subscription URLs or secrets.
