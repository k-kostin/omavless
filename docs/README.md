# Documentation

## Using OmaVLESS

For the public release, read the [installation and user guide](https://github.com/k-kostin/omavless/blob/main/docs/user/NATIVE_INSTALL.md)
or [removal instructions](https://github.com/k-kostin/omavless/blob/main/docs/user/CLEAN_REINSTALL_098.md).
Use the guide matching the version you installed.

For the 0.9.9 candidate, see the draft guide in
[English](user/NATIVE_INSTALL.md) or [Russian](user/NATIVE_INSTALL_RU.md).

## Developing and reviewing

Start with [CONTRIBUTING.md](../CONTRIBUTING.md) and the
[development documentation map](development/README.md). Agents read
[AGENTS.md](../AGENTS.md) and its required [detailed guide](development/AGENT_GUIDE.md).
The [delivery roadmap](../DEVELOPMENT_ROADMAP.md) and
[architecture/roadmap index](roadmap/README.md) retain their established paths.
The [current delivery status](roadmap/CURRENT_STATUS.md) separates the accepted
native application, published marketplace snapshot and remaining follow-ups.
Native release assembly and owner-controlled publication gates are described
in [packaging/release](../packaging/release/README.md).
Reusable project workflows live in [`skills/`](../skills/omavless-ui-review/SKILL.md),
not in the installed frontend payload.

## Current native integration evidence

Use the [testing index](testing/README.md), beginning with the local R6 closure
and publication candidate. Dated reports preserve observations at their actual
tested heads, including failures. They are not independent current task lists.

Repository layout: `plugin/` contains QML and presentation modules; `crates/`
contains Rust; `packaging/` contains host packaging; `tests/` contains isolated
tests and synthetic corpora. Root launchers/manifest remain where the supported
plugin installer expects them. Generated builds, private fixtures, captures and
live-result files do not belong in this documentation tree or in Git.
