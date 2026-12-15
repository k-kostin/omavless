# Test suites

Run `bash tests/run.sh` for isolated checks and `bash tests/run-rust.sh` for
Rust and parity checks. See [acceptance environments](../docs/roadmap/ACCEPTANCE_ENVIRONMENTS.md)
before selecting installed, host or network tests.

- [Frozen references](frozen_reference/README.md) are synthetic replies from
  the archived implementation. Each file groups cases for one tool.
- `fixtures/` and `parity_cases/` hold inputs and expected contracts.
- `research/` contains three historical experiments. The export tests check
  their provenance without authorizing execution or installing them.
  [Actor state](research/actor-state/README.md) models ownership,
  [prepared replies](research/prepared-local-reply/README.md) preserve a
  driver and patch, and [ancillary data](research/rustix-owned-ancillary/README.md)
  preserves the Rustix experiments and licenses.
- [Acceptance evidence](../docs/testing/README.md) separates historical runs
  from current release requirements.
