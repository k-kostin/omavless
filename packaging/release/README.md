# Native release, beta and RC preparation

## Current baseline and source lane

Fix.8 is delivered through #795, with full source5edf4eb2 and unchanged native
producer2d54b430. See the [current source/distribution map](../../docs/development/STABLE_DISTRIBUTION_TRANSITION.md#current-map--after-fix8-delivery)
for exact identities and evidence limits. The owner selected development as
the new full-source home; main remains the generated stable user distribution.
Historical preparation below does not reopen the completed delivery or grant
permission for another release.

The source lane runs full push Test on development and tags; PRs use the
[reviewed check allocation](../../docs/roadmap/DEVELOPMENT_WORKFLOW.md#developer-markdown-pr-allocation).
Its exact workflow blob and exporter trust pin must be independently
reviewed together. Generated user Distribution workflow/bootstrap stay
unchanged. Actual new exact-head push/source-bootstrap admission is a separate
required check after the lane is integrated, not inferred from unit fixtures
or this documentation. No main/release/tag/asset changes are part of this work.

## Historical finalization candidate

Proposed **0.9.8 / `v0.9.8-fix.8`** selects inspected matching packages from
`2d54b430866fd5b2849cd815f8552a4e9e2d16a8`: Native packages38858155305 and
DNS pair38858156867 completed successfully on both architectures. This successor corrects the Rust packaging test's obsolete
developer-README expectation; the stager already installs reviewed user help.
The test also belongs to DNS's corresponding-source archive, so the protected
input gate is unchanged and old packages are not relabelled. Actual app/core/
broker executables match65ee bytes; source identities, receipts and archive pins
come from these new builds. Exact combined source CI/export remain required.
The owner authorized storefront promotion to main on October16, not a CI/ARM
waiver or separate release/tag/assets, Marketplace or support posting.

The preceding functional correction selected native producer
`65ee224c64d384bb59eacfa92eee32cd83ec8cb1`. App38853222637 and DNS38853224670
completed successfully for both architectures; production archives and actual
payload hashes are strictly inspected and pinned. The selected-pair update
captures its existing selector/backup before template admission and preserves
their bytes after ordinary routing-preset selection. Initial-conversion,
pending and unsafe-member refusals remain; no backup deletion or repeated
enrollment. All three portable presets and modes are regression-covered.
Actual x64 update and separate existing-helper/app Start passed for these exact
65ee bytes; full source82 CI later failed the stale packaging expectation.
The successor's final source CI, user export and ARM remainder remain separate
gates in #794; old installed proof is not renamed as the new producer.
The optional frontend archive also has its own short user README; check its
mapped payload, not just root/docs/user, before a final delivery freeze.

Preceding proposed **0.9.8 / `v0.9.8-fix.8`** used common native producer
`da54f90e4eb6c725b2847bf96b00ef602f214e51`. Both architecture app and production
DNS archives were built by Native packages38849824759 and DNS pair38849826647,
strictly inspected and selected by observed archive/payload hashes. The core
and broker bytes are unchanged from fix.7; the application retains fix.7 as
an explicit supported predecessor and the package now contains user help.
Full source CI, final user-tree verification, affected installed update and
the separate ARM remainder are not inferred from these build/archive gates.
Main, immutable tag/assets, Marketplace and Aryan posting still need their
applicable owner authorization. No fix.8 tag/release has been created.

## Historical public baseline before fix.8

Current published correction: **0.9.8 / `v0.9.8-fix.7`**, using native app/DNS
producer `d4d4310be6ade7e7e166f8b672cf90c7ad3e5b3b` and inspected matching pins
for x86_64 and ARM64. Source version/package version remain 0.9.8 / 0.9.8-1.
The selected client features are `product-private-backup,setup-upgrade082`;
Restore and frontier features remain excluded. The owner authorizes main and
immutable release publication; its exact frontend, public/download/installed
gates and completed events belong to the release PR. Installed ARM64 remains
unrun under the owner's explicit publication allowance. Marketplace and support
posting remain separate. Do not overwrite fix.1–fix.6 tags/assets. The fix.7
frontend removes fix.6's brief false failure during core checking; native
package bytes, readiness classification and operation guards are unchanged.

Historical fix.1 preparation source version: **0.9.8**, with corrected validation
packages published at immutable `v0.9.8-fix.1`. Main/stable promotion is now
owner-authorized through #726; read GitHub for the actual completed event.
The owner subsequently approved the README and Marketplace update (#10984).
The QML clipboard correction keeps product/package version 0.9.8 / 0.9.8-1
and reuses this exact native pair; the fixing PR records its newer immutable
frontend delivery and exact review SHA. Original archives are not overwritten.
Both bootstrap maps pin the inspected app/DNS producer
`e3d2245966c725ee11b505899b22a20721ff2ddd` for ARM64 and x86_64; common frontend
`43735a1a84db6e513668a4f7beabf92206c7ad9d` selects the fixed delivery tag.
All seven public assets were anonymously downloaded and hash-verified; the
actual Required components installation and onboarding pass on Try Omarchy
ARM64. See [#726](https://github.com/k-kostin/omavless/pull/726) for exact delivery
and final CI status. Original `v0.9.8` tags/assets/failures remain unchanged.
Product/Arch versions remain `0.9.8` / `0.9.8-1`; existing validation users need
the guarded explicit reinstall, not an automatic version upgrade.
The selected runtime/client feature remains `product-private-backup`.
The [0.9.8 RC ledger](../../docs/development/RC_098.md) freezes the selected scope
and separates exact package/installed gates from historical beta evidence.
The [0.9.8 selection](../../docs/development/BETA_098.md) retains the 0.9.7
maintenance source and retained research checkpoints. Only the owner-selected
Backup-only scope is activated in the 0.9.8 product; connection-close, Restore,
K1 and background recovery remain excluded. Do not relabel 0.9.5 assets or
transfer historical full-T4 acceptance to this restricted binary.

The separately accepted **0.9.5-rc.1** bootstrap pins identify reviewed RC1 application/DNS packages from
`b0bfbee681f6abcbb4f8fb23e6957594d0a4ab10` for both architectures.
Pins alone do not prove public downloads or clean first-use acceptance; those
results belong to the [RC ledger](../../docs/development/RC_095.md).
Use the corrected public `omavless-0.9.5-rc.1-frontend2.tar.xz`; the initial
frontend is retained as superseded provenance, not an installation recommendation.
Do not relabel beta/older RC archives or substitute their hashes into RC1 metadata.

The separately accepted **0.9.0-rc.2** production pair has owner-attended ARM64 and separate x86_64 VM evidence;
public-download first use in an empty ARM64 account also passed. Final RC2
archives for both architectures are strictly inspected/pinned, and the final
ARM64 installed update/lifecycle passed. See the
[RC checkpoint](../../docs/development/RC_090.md#final-rc2-artifact-and-acceptance-checkpoint)
for exact identities, public-download/CI results and retained limitations.
Use the default RC assembler (no `--stable` flag). Assembly alone is not
acceptance, stable promotion or permission to update Marketplace.
The [managed-DNS release-distribution contract](../../docs/development/DNS_RELEASE_DISTRIBUTION.md)
tracks the separate companion package, enrollment, upgrade/removal and firewall
requirements beyond this single-package assembler. The separate
[`pair-dns-frontend.py`](pair-dns-frontend.py) checks an already built RC app,
production DNS companion and newer frontend together; neither is a public
installer.

Public **0.8.2** is stable and immutable; its
[release](https://github.com/k-kostin/omavless/releases/tag/v0.8.2) and
[verified downloads](../../docs/testing/NATIVE_082_ARTIFACTS_2026-09-21.md#public-prerelease-verification)
are not replaced by this branch. The stable main/marketplace submission stays
on its separately approved snapshot.
Earlier public `v0.8.0` and `v0.8.1` prereleases and their assets remain immutable.
The [0.8.1 artifact record](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/NATIVE_081_ARTIFACTS_2026-09-21.md)
is historical evidence, not proof of a 0.8.2 build.
Use explicit `--stable` only for a stable-version source. This directory does not publish a GitHub
release/tag, upload an artifact, update marketplace metadata or install software.
Marketplace changes require the owner present and explicit approval.
The [fresh-marketplace checkpoint](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/MARKETPLACE_FIRST_RUN_2026-09-15.md)
is also required: the installed package acceptance alone does not prove that a
marketplace user can obtain and initialize the application. The later
[clean x86_64 0.8.2 run](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/NATIVE_082_FRESH_VM_2026-09-21.md)
now covers that guided path, including initially absent Mihomo. It does not
itself promote the prerelease or submit a marketplace update.
The [ARM64 preparation report](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/NATIVE_080_RC_PREPARATION_2026-09-13.md)
records the actual built pair, checksums, isolated installer tests and remaining
installed-release gates. It is not a stable-release acceptance claim.

The build tuple is one reviewed source commit, locked Rust workspace version,
prebuilt native ELF SHA-256, Arch package and matching native-only frontend.
`Cargo.toml` supplies the product version; Cargo workspace members inherit it.
Arch spells `0.9.7-rc.1` as `0.9.7rc1` (package release `1`),
which sorts before stable `0.9.7`. The earlier `0.9.6-rc.1` remains a
separate unpublished candidate; neither version reuses 0.9.5 assets.
The candidate frontend manifest gets the exact Cargo spelling.
This follows Arch's [pkgver restrictions](https://man.archlinux.org/man/PKGBUILD.5.en)
and [version ordering](https://man.archlinux.org/man/vercmp.8.en); local tests
also exercise `vercmp` when installed.
The root `manifest.json` and source installer describe the same native version.
Plain source `./install.sh` is native-only; `--native-only` remains an alias.
The historical marketplace snapshot is unchanged.

## Offline artifact assembly

### Warm-shell frontend updates

Both the frontend archive and generated Git distribution place the complete
QML/local-JavaScript graph in one `qml-<sha256>/` directory selected by the
manifest. The digest covers sorted canonical paths, bytes and executable modes.
Only the current graph is shipped: no historical copies or symlink aliases.
Canonical development sources remain under `plugin/`; the Python-free source
installer applies the same projection. Shell helpers retain fixed `plugin/`
paths. A changed graph consequently has new Qt import URLs even within an
already running shell, including same-version updates.

Keep the archive-installer and Git fast-forward regression tests running a real
warm Qt engine: load OLD sibling JavaScript, update through the delivery entry,
then require NEW in that same engine without restarting it. A rescan exit status
or on-disk hashes alone cannot establish that the updated code was loaded.
Reject incomplete or modified generated namespaces before replacing the live
plugin. Installed acceptance additionally checks normal panel close/reopen and
preservation of shell/runtime identity and the owner's network state. Do not
add a whole-shell restart as an update prerequisite or a recovery success claim.

For the separately owner-selected unpublished0.9.9 **installation** path, see
[offline candidate setup](../../docs/development/OFFLINE_CANDIDATE_SETUP.md).
Its explicit committed channel uses local exact-pin archives and ordinary
package/DNS consent; it is not an authorization to publish or change fix.8 URLs.
The assembly tools below still perform no installation.

### Stable user-tree preparation

`export-distribution.py` prepares the proposed user-facing tree without changing
any branch, installation or release. Its complete source and reviewed templates
must already be committed at the selected full SHA. The output must be a new,
empty, owned directory outside the checkout and live Omarchy configuration,
with root/own, non-writable-by-others ancestors. Shared writable `/tmp` is not
an accepted output parent; use the project's HOME-backed storage policy.

```sh
python3 packaging/release/export-distribution.py export /absolute/empty/output FULL_SOURCE_SHA
python3 packaging/release/export-distribution.py verify /absolute/output
python3 packaging/release/export-distribution.py verify /absolute/output --source-ci
```

Offline verification proves committed-file selection, native-input equivalence,
the paired architecture/hash metadata, helper pin, link closure and exact tree
bytes/modes. It is not a package download/installation or ARM acceptance.
`--source-ci` additionally requires GitHub's completed successful full-source
development-branch push workflow for the exact head, including both isolated
and Rust steps and the branch-only confirmation step. PR
runs are not accepted as proof of the actual workflow-definition identity. The reviewed
workflow blob and explicit head checkout are enforced; a display name or a
caller-written success receipt is insufficient. Tag pushes, including a tag
named `development`, do not provide the branch-only step. API failures refuse.

The generated stable workflow fetches that immutable full source, then a fixed
bootstrap verifies every executable/imported validator member against the
reviewed distribution trust table BEFORE running it in isolated Python mode.
It does not execute a validator authorized only by its own candidate record,
nor run Cargo in the stripped user tree. Source history is fetched to
retain the existing native-producer ancestry check; a shallow single commit is
not enough. Source workflow changes require an explicit update/review of the
validator's workflow-blob policy; validator changes require an explicitly
reviewed trust-table update. The full-source lane is development; the frozen
fix.8 workflow's release-specific integration branch is retained in immutable
history, not kept as another moving source lane. Cancel a redundant same-head
PR run only after
the full push run is identified; cancelled is not PASS. Batch source pushes.
Draft metadata remains unpublished even after
technical verification; this tool never grants main/publication authorization.

The existing native projection is unchanged. Even a `cfg(test)` edit inside a
Rust blob refuses reuse of old package inputs. Do not weaken that boundary to
combine a newer test-only source with older artifacts. A newly selected native
producer/artifact pair must go through its ordinary build and acceptance path.

### Native architecture builds without a personal Omarchy host

Before freezing a new native producer, retain the previous published delivery
as an explicitly supported predecessor. Copy its independently verified payload
identities for both architectures into `plugin/published-pairs.json`, reconcile
the native and shell source allowlists, and check lookup/advisory inspection
with a different frontend target. Verify the compiled predecessor controls as
well. The previous target's special-case self recognition is not evidence that
the next delivery can update it. Do not register an unpublished/local build as
a public predecessor or relax receipt, byte-hash, ownership or shutdown guards.
Complete this step before building: the predecessor table is a compiled input.

When replacing an already installed nonpublic candidate, retain its exact ELF
identities in the remover and its inert admission controls. Recompute the
`remove-entry.sh` helper pin whenever standalone remover bytes change. Keep
nonpublic candidates out of `published-pairs.json`; they are not public predecessors.

The `Native packages` workflow builds its exact checked-out Git HEAD
in an official, dated Arch Linux
base-devel container on an x86_64 runner. Cargo uses the locked dependencies and
pinned 1.98.0 toolchain. Compilation and the existing strict native packager run
as an unprivileged disposable build user. It retains the package, build log,
toolchain/source identity, ELF/payload inspection and checksums as CI artifacts.
No release token, upload to Releases, installed service, TUN or private fixture
is used. An actual CLI `--help` invocation proves loader execution, not VPN health.

The ARM64 job uses GitHub's native `ubuntu-24.04-arm` runner and the official
Arch Linux ARM generic rootfs in a disposable Docker container, not emulation.
The 2026-08-05 image was downloaded from the official DE3 mirror and verified
against the build-system signature with fingerprint
`68B3537F39A313B3E574D06777193F152BDBE6A6`, published on the
[official downloads page](https://archlinuxarm.org/about/downloads).
The workflow pins its SHA-256
`42a4eeaa038994ffd31fa173256ef2f0ef511358eeb41b9ea1f8626391b9b319`;
an upstream image replacement fails closed and requires a reviewed pin update.
Distribution dependencies use normal signed pacman repositories. Both jobs run
the same unprivileged `build-native-ci.sh` and strict native package inspector.

The App and DNS workflows run on explicit dispatch. After affected checks,
review and the frozen producer's exact-head PR Test pass, dispatch both
workflows on a ref pointing to that producer. Pass its full commit SHA as
`source_sha` to each workflow. The event and checkout must match this SHA.
Use `architecture=x86_64` for an x86_64-only VM candidate. The default `both`
builds both architectures. `aarch64` can complete an already verified x86_64
pair while the ref still points to the same frozen source. Final delivery
requires App and DNS from that common producer on both architectures.

Record the exact workflow, repository, dispatch event, run and attempt, source,
selected jobs and steps, and artifact IDs and digests. A missing, skipped or
failed selected job, a mismatched SHA or an incoherent package pair refuses
intake. Verify the archive bytes, package version, architecture and source
receipts, then use the existing protected-input and ancestry checks to compose
a matching frontend. Artifacts remain unpublished. Final exact-head Test,
independent development-push Test, source CI, FIRST and installed acceptance
remain separate.
The generated same-source frontend is
not the final release frontend: pair the reviewed package with the later setup
pin commit using the existing tool.

On the matching Arch architecture, first run the normal gates and build the
reviewed clean commit with the locked toolchain. For example:

```sh
product_version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
client_features=$(bash packaging/release/client-features.sh "$product_version")
client_build_flags=()
[[ -z $client_features ]] || client_build_flags=(--features "$client_features")
cargo build --release --locked -p omavless-runtime --bin omavless "${client_build_flags[@]}"
```

Cargo may obtain locked build dependencies if they are not already cached; use
`--offline` when a complete cache is available. Build tools are developer-only.
Then create an empty absolute output directory **outside the checkout**, and run:

```sh
python3 packaging/release/build-candidate.py /absolute/empty-output /absolute/prebuilt/omavless FULL_SOURCE_COMMIT_SHA
```

The assembler requires a clean exact Git head and the matching explicit version
mode. Beta/RC versions use the no-flag assembler and `--candidate` packager;
stable sources require explicit `--stable`. The CI version projection recognizes
only stable and explicit positive beta/RC numbers, and preserves Arch ordering;
it never promotes a prerelease into stable. Absent bootstrap pins block provisioning, rather
than falling back to 0.8.2 or inventing asset hashes.
It then builds the frontend from
an allowlist of **committed regular Git blobs**, not a recursive worktree copy.
No private/untracked file, backend.py, test, agent skill or legacy uninstall
script is included. The wrapper always calls the accepted installer with
`--native-only`; arbitrary arguments cannot select a compatibility path.

Output:

- `omavless-0.9.5rc1-1-ARCH.pkg.tar.zst`;
- `omavless-0.9.5-rc.1-frontend.tar.xz`;
- `release-candidate.json`: full source, version, architecture and binary/archive
  hashes; explicitly caller-supplied prebuilt provenance;
- `SHA256SUMS`: both archives and the identity record;
- `arch-build/`: retained intermediate evidence; **not a release asset**.

Check hashes from the output directory with `sha256sum --check SHA256SUMS`.
Inspect package contents/dependencies and the frontend before installation.
Assembly does not execute the supplied ELF or prove it came from the named
source: retain the actual build command/toolchain, clean head and build log.
Do not present unsigned checksums as authenticity or cross-architecture proof.

Python is required only by this developer assembly tool and reference tests,
never by either delivered artifact. No new crate or runtime dependency is added.

## Reuse a reviewed package with a newer frontend

A frontend-only correction or bootstrap checksum pin need not rebuild the already
accepted native package. In particular, a package's hash cannot be embedded in
the same source commit that the package identifies: finalize the package first,
then commit its pins in the newer frontend. Keep **both** source identities.
The single-source assembler above retains its original strict checks.

On the package's architecture, use a clean descendant checkout and an empty,
current-user-owned absolute directory outside the checkout, under non-writable
by-others parents (for example a private build-artifacts directory, not `/tmp`):

```sh
python3 packaging/release/pair-frontend.py /absolute/empty-output /absolute/reviewed/omavless-0.8.2-1-ARCH.pkg.tar.zst FULL_FRONTEND_COMMIT_SHA REVIEWED_PACKAGE_SHA256
```

This offline developer tool:

- verifies the supplied archive hash before parsing, then reuses the existing
  bounded package inspector for ownership, paths, payload, architecture, version,
  embedded ELF hash and source identity;
- compares committed Git paths, modes and blob IDs between package source and
  frontend source, requiring ancestry and exact equality outside an explicit
  frontend/documentation/test/release-tool allowlist;
- protects all crates, Cargo/toolchain/build configuration, templates, systemd
  units, Arch packaging, licenses/notices and unknown new paths;
- checks populated `plugin/runtime-release.json` pins against this exact
  architecture/package/source; absent or empty pins are recorded as **not ready**
  for guided public installation, not fabricated;
- copies the original package bytes and creates the committed native-only
  frontend archive; neither artifact contains this developer Python tool;
- writes `frontend-pair.json` and `SHA256SUMS`, retaining runtime and frontend
  source commits, input-tree digest, ELF/archive hashes and unpublished status.

Review the allowlist when build inputs change. This is not a general compatibility
detector: API/runtime changes require a new build and their affected acceptance.
The exact root documentation entry `CONTRIBUTING.md` is allowed alongside
`AGENTS.md`; adding developer navigation must not invalidate an unchanged runtime
package. This is not a wildcard for new root files: unknown paths still fail closed.
`CHANGELOG.md` is also documentation-only, fixing #731's false rejection after
stable editorial promotion. It must be a regular non-executable Git blob;
executable or symlink substitutions refuse, and compiled/packaged inputs remain
protected. A later build that consumes it would change protected build code.
Original build provenance and host evidence remain required; checksums are not
signatures. Input equivalence does not prove frontend correctness, release asset
availability, guided download/install/activation or another architecture's behavior.
Use trusted local artifacts in private directories, not an adversarial same-user
workspace. A failure may leave partial files in the new output directory; no
existing archive is overwritten or cleaned up automatically.

The tool never builds, executes the ELF, installs packages, accesses the private
store, controls services, downloads, creates tags, uploads or publishes. Actual
published pins, clean guided E2E and owner release/marketplace approval remain
separate gates even when offline pairing succeeds.

## Offline managed-DNS RC triple

The 0.9 RC requires **both** exact-version packages. The historical
single-package `pair-frontend.py` is not sufficient for that release. After
reviewing each architecture's app and production-name `omavless-dns` CI
archives, copy them into a private directory outside Git and record their
full SHA-256 hashes and the common package-source commit. From a clean
descendant frontend commit, create an empty private output directory under
non-writable-by-others parents and run:

```sh
python3 packaging/release/pair-dns-frontend.py \
  /absolute/empty-output \
  /absolute/reviewed/omavless-0.9.0rc2-1-ARCH.pkg.tar.zst \
  /absolute/reviewed/omavless-dns-0.9.0rc2-1-ARCH.pkg.tar.zst \
  FULL_FRONTEND_COMMIT_SHA APP_PACKAGE_SHA256 DNS_PACKAGE_SHA256 \
  --arch ARCH
```

`ARCH` is `x86_64` or `aarch64`; omitting `--arch` defaults to the inspection
host's own architecture. This is offline archive inspection, not emulation or
execution of a foreign-architecture binary. The tool checks both archive
hashes before parsing, the application's fixed payload and exact companion
dependency, the DNS package's fixed
member list, root-owned regular file modes, metadata, source receipt, pinned
upstream/patch identities, payload hashes, native ELF architecture and
privileged script/unit bytes against the committed source. It requires one
common package source, unchanged runtime/build inputs between that source and
the frontend, and matching **both** bootstrap pins when pins are populated.
Empty maps are recorded as `bootstrapPins: empty`, not called install-ready.
The output is the original two packages, a committed-blob frontend archive,
`managed-dns-pair.json` and `SHA256SUMS`; the record explicitly states
`publication: unpublished-candidate` and
`publishedDownloadVerified: false`.

For an explicitly stable source, append `--stable` to this same triple command.
Default beta/RC mode rejects stable versions; stable mode rejects beta/RC
versions. This opt-in changes no archive/source/ELF/hash/pin checks and does not
publish anything. Use newly built stable packages, never renamed RC archives.

For each architecture, retain CI/build provenance and an independent package
review. The tool's caller-supplied hashes are not signatures; it cannot prove
that a GitHub release has these bytes, that CDN delivery succeeds, that the
installed pair works or that the owner accepted the RC. Publish immutable
assets and populate exact frontend pins only under the separate release
authorization and after the remaining installed/owner gates. Never reuse a
pin from one source, version or architecture for another.

## Release gates and deliberate stop

### Explicit stable assembly (offline preparation only)

The default assembler remains prerelease-only. Once the owner approves a clean source
commit with the stable Cargo/lock/manifest versions, use the same assembler
with an explicit `--stable`:

```sh
python3 packaging/release/build-candidate.py /absolute/empty-output /absolute/prebuilt/omavless FULL_SOURCE_COMMIT_SHA --stable
```

This mode requires a three-part stable version from committed `Cargo.toml`;
it rejects RC/beta/build suffixes and versions longer than 32 characters.
Conversely, the default mode continues to reject stable versions. No CLI
argument supplies or rewrites the version. The native binary must be built
from that exact source separately; the assembler inspects but never executes it.

Stable Arch packages use build-identity schema **3** with `productVersion`,
mapped exactly to `VERSION-1`; schema 2 remains RC-only, schema 1 remains
development/source-prefixed. The attended inspector understands all three and
retains exact source, hash, architecture, payload and permission checks. Older
inspectors reject schema 3: use the checker from the reviewed release source.
No installed runtime reader or service policy changes with this test-tool schema.

Outputs retain `release-candidate.json` and `publication: unpublished-candidate`
even when the version is stable. An assembled archive is not publication,
release approval, a signature or installed acceptance. No tag/upload/package
installation/service action occurs. Tests build RC and stable pairs around a
synthetic system ELF, not a falsely labelled OmaVLESS binary.

See the [acceptance policy](../../docs/roadmap/ACCEPTANCE_ENVIRONMENTS.md)
for the checks that require a physical machine.

For an already activated native installation, the developer package gate can
perform only the required update (no downgrade/removal rehearsal):

```sh
python3 tests/installed_native_package.py --run --upgrade-only --current-package /absolute/new-final.pkg.tar.zst --rollback-package /absolute/installed-old.pkg.tar.zst
```

Run in a real interactive terminal, after startup Off, verified disconnect and
settled OS authorization. `--rollback-package` must match the running installed
package; `--current-package` is the strictly newer candidate. Both retained
archives are inspected before effects. Each Stop/Install/Start requires a human
`ready` before and `settled` after. Passwords go only to the normal OS/pacman
prompt, never to these acknowledgement prompts. A failed step stops without
automatic compensation. Successful output verifies the actual running binary,
units, private-state preservation, enablement and disconnected core/TUN state.
Without `--upgrade-only`, the existing explicit recovery rehearsal is unchanged.

- [ ] Exact final candidate: full deterministic/parity/CI gates.
- [ ] Matching native architecture package and frontend inspection/checksums.
- [ ] Fresh and existing-native frontend installation/refusal tests, without
  accidental Python fallback or ownership activation.
- [ ] Attended package install/update and 0.7.0 migration on the final artifact
  where changed packaging/version behavior requires it; retain existing R6
  evidence where implementation is unchanged, rather than repeating all UI.
- [ ] Record architecture coverage: ARM64 evidence cannot manufacture x86_64
  package acceptance; publish only tested artifacts.
- [ ] Final release notes/install/upgrade instructions and known limitations.
- [ ] Owner approves final stable version/tag/release publication.
- [ ] **Separate owner-present approval for marketplace update.** Never infer
  this from a green PR, a tag or a completed R6 migration.

AUTO-1, DNS/provider findings and V0 fixture gaps remain explicitly open. The
release scope must not advertise them as validated features. No AUR/NixOS
publication, silent Cargo download, generic privileged helper, automatic
cutover or seamless connected package upgrade is introduced here.

Historical RC candidate packages use build-identity schema 2: the existing source, binary,
architecture and provenance fields plus `productVersion`. The attended package
checker requires its exact RC-to-Arch version mapping and unchanged payload
safety checks. Schema 1 development packages retain their SHA-in-version guard.
Current stable-format packages use schema 3, as described above; the RC mapping
does not apply to them.
None of these identity schemas is a signature or proof that caller-supplied bytes were built
from the declared source.
