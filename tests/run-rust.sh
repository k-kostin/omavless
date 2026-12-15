#!/usr/bin/env bash
set -euo pipefail

repo_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd -- "$repo_dir"

if ! command -v cc >/dev/null 2>&1; then
  echo 'Rust checks require a C linker; on Omarchy run: omarchy pkg add gcc' >&2
  exit 2
fi

# Optimize only SHA-256 and Argon2 in cargo test builds. Keep runtime code at
# its normal debug profile, and retain dependency assertions/overflow checks.
# These per-invocation overrides are absent from ordinary build/check/clippy/run
# and release commands; real KDF parameters, inputs and fault cases stay unchanged.
crypto_test_profile=(
  --config profile.test.package.sha2.opt-level=3
  --config profile.test.package.sha2.debug-assertions=true
  --config profile.test.package.sha2.overflow-checks=true
  --config profile.test.package.argon2.opt-level=3
  --config profile.test.package.argon2.debug-assertions=true
  --config profile.test.package.argon2.overflow-checks=true
)

# Closed labels only: never print command arguments, environment or private inputs.
# SECONDS is Bash's elapsed counter; these are command wall times, not a
# compile/test split. Retain Cargo's own timings when that distinction matters.
check_number=0
run_check() {
  local label="$1-$((++check_number))" started=$SECONDS status
  shift
  printf 'OVT_CHECK_START %s\n' "$label" >&2
  if "$@"; then status=0; else status=$?; fi
  printf 'OVT_CHECK_END %s elapsed_s=%d exit=%d\n' \
    "$label" "$((SECONDS - started))" "$status" >&2
  return "$status"
}

# Fail fast on all existing static configurations before executing long tests.
# This changes scheduling, not flags, profiles, coverage or acceptance gates.
run_check fmt-workspace cargo fmt --all -- --check
run_check lint-workspace cargo clippy --workspace --all-targets --locked -- -D warnings
run_check check-tui cargo check --locked -p omavless-runtime --features tui
run_check lint-tui cargo clippy --locked -p omavless-runtime --features tui --all-targets -- -D warnings
run_check fmt-close-clients rustfmt --edition 2024 --check \
  crates/omavless-runtime/src/native_coordinator/connection_close_client_integration.rs \
  crates/omavless-runtime/src/native_coordinator/connection_close_client_terminal.rs \
  crates/omavless-runtime/src/native_coordinator/connection_close_real_cli_foot.rs \
  crates/omavless-runtime/src/native_coordinator/connection_close_set.rs \
  crates/omavless-runtime/src/native_coordinator/connection_close_preview_tests.rs \
  crates/omavless-runtime/src/native_coordinator/connection_close_preview.rs
run_check lint-backup-close-tui cargo clippy --locked -p omavless-tui --all-targets --features developer-conditional-close,private-backup -- -D warnings
run_check check-t4-only cargo check --locked -p omavless-runtime --no-default-features --features t4-manager-actor-service
run_check lint-t4 cargo clippy --locked -p omavless-runtime --all-targets --features t4-manager-actor-service -- -D warnings
run_check lint-product cargo clippy --locked -p omavless-runtime --all-targets --features product-private-backup -- -D warnings
run_check lint-product-restore cargo clippy --locked -p omavless-runtime --all-targets --features product-private-restore,setup-upgrade082 -- -D warnings
run_check lint-setup-upgrade cargo clippy --locked -p omavless-runtime --all-targets --features product-private-backup,setup-upgrade082 -- -D warnings
run_check check-image-t4 cargo check --locked -p omavless-runtime --all-targets --features product-image-witness,t4-manager-actor-service
run_check lint-image-t4 cargo clippy --locked -p omavless-runtime --all-targets --features product-image-witness,t4-manager-actor-service -- -D warnings

# Explicit instrumented image: no default activation; same guards/deadlines.
run_check check-close-acceptance cargo check --locked -p omavless-runtime --all-targets --features acceptance-connection-close,t4-manager-actor-service,setup-upgrade082
run_check lint-close-acceptance cargo clippy --locked -p omavless-runtime --all-targets --features acceptance-connection-close,t4-manager-actor-service,setup-upgrade082 -- -D warnings

# This fixture forks a helper holding an inherited flock and tests a fixed
# cleanup budget. Running it beside unrelated process-heavy tests can spend
# that budget on scheduler contention, not the owned-group cleanup under test.
# Keep every assertion and run this one case separately, once, below.
# The exact-proof drain fixture likewise checks short owner/lease deadlines;
# its private controller/process work must not compete with unrelated forks.
# Keep semantic assertions and the short held-proof bound. Successful complete
# Disconnect also includes an independently budgeted real owned-child stop.
auxiliary_inventory_test='auxiliary_core::tests::finish_inventory_refusal_retains_owned_child_and_first_failure_evidence'
# These remaining owned-child fixtures also exercise bounded procfs/group
# cleanup. Keep the whole module away from unrelated fork-heavy tests, with
# its existing reject-only case still executed separately and exactly once.
# This preserves every assertion/deadline; it does not establish the internal
# cause of the prior concurrent identity/quiesce Cleanup refusal.
auxiliary_module='auxiliary_core::tests::'
# This fixed child probe retains its one-second bound and every assertion.
# Isolate it from unrelated process/crypto-heavy tests in both broad suites.
# The prior false positive-case result has no recorded internal cause; this
# scheduling choice is not a causal diagnosis or a retry of that original.
# The Quit fixture writes and executes a synthetic systemctl. Keep its process
# boundary independent of concurrent fork/exec and service timing tests.
quit_query_test='full_quit::tests::installation_query_and_parser_agree_at_the_process_boundary'
startup_capability_test='startup_validation::tests::startup_capability_probe_is_fixed_bounded_and_checks_effective_flags'
# This reject-only inventory fixture retains the original Child and then proves
# real group teardown. Run that bounded procfs observation without unrelated
# process-heavy tests; keep its fault, quarantine and first-failure assertions.
# Isolated success does not establish the cause of a previous concurrent failure.
close_drain_tests=(
  'native_coordinator::connection_close::tests::actual_owner_disconnect_cancels_stalled_read_or_reply_before_lifecycle_effects'
  'conditional_close_candidate::tests::cancel_and_drain_held_exact_lease_times_out_and_permanently_cancels'
  'conditional_close_candidate::tests::cancel_and_drain_released_exact_lease_acknowledges_only_after_unlock'
  'native_coordinator::connection_close::tests::actual_owner_disconnect_drains_exact_proof_lease_or_returns_bounded_busy'
  'native_coordinator::connection_close::tests::actual_owner_disconnect_slow_core_preserves_graceful_stop_and_cleanup'
  'native_coordinator::connection_close::tests::actual_owner_disconnect_paused_proof_unwind_releases_before_fixture_cleanup'
)
close_drain_skips=()
for close_drain_test in "${close_drain_tests[@]}"; do
  close_drain_skips+=(--skip "$close_drain_test")
done
run_check test-auxiliary-inventory cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib \
  "$auxiliary_inventory_test" -- --exact --test-threads=1
run_check test-startup-capability cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib \
  "$startup_capability_test" -- --exact --test-threads=1
run_check test-quit-query cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib \
  "$quit_query_test" -- --exact --test-threads=1
run_check test-auxiliary-owned-group cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib \
  "$auxiliary_module" -- --skip "$auxiliary_inventory_test" --test-threads=1
run_check test-default-workspace cargo test "${crypto_test_profile[@]}" --workspace --locked --exclude omavless-dns-broker --exclude omavless-dns-resolved -- \
  --skip core::tests::helper_resources_are_drained_even_after_leader_exit_or_term_spawn \
  --skip "$auxiliary_module" \
  --skip "$quit_query_test" \
  --skip "$startup_capability_test" \
  "${close_drain_skips[@]}"
run_check test-helper-drain cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib \
  core::tests::helper_resources_are_drained_even_after_leader_exit_or_term_spawn -- \
  --exact --test-threads=1
for close_drain_test in "${close_drain_tests[@]}"; do
  run_check test-default-proof-drain cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib "$close_drain_test" -- --exact --test-threads=1
done
# Dependency unit tests are not executed by the runtime's Product-feature suite.
# Keep root-only reboot fixtures explicitly separate from these source controls.
run_check test-product-image-upgrade cargo test "${crypto_test_profile[@]}" --locked -p omavless-image-witness --features product-epochs --lib
run_check test-close-acceptance-channel cargo test "${crypto_test_profile[@]}" --locked -p omavless-image-witness --features product-epochs,acceptance-channel-cut --lib acceptance_channel_tests
run_check test-close-acceptance-owner cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features acceptance-connection-close,t4-manager-actor-service,setup-upgrade082 --lib acceptance_
run_check test-close-acceptance-regression cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features acceptance-connection-close,t4-manager-actor-service,setup-upgrade082 --lib product_selected_set
run_check test-close-acceptance-selector cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features acceptance-connection-close,t4-manager-actor-service,setup-upgrade082 --bin omavless close_acceptance_selector
run_check test-close-acceptance-backup cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup,acceptance-connection-close,setup-upgrade082 --bin omavless close_acceptance_selector
# These suites launch real private bus processes and assert short wire deadlines.
# Concurrent fork/exec can also briefly inherit another test's flock descriptor
# before CLOEXEC closes it, turning a malformed-journal test into an unrelated
# ownership refusal. Serialize these fixtures, not production operations; their
# explicit race/failure cases and all assertions remain enabled.
run_check test-dns-serial cargo test "${crypto_test_profile[@]}" --locked -p omavless-dns-broker -p omavless-dns-resolved -- --test-threads=1
run_check pty-tui python3 tests/test-tui-terminal.py "${CARGO_TARGET_DIR:-target}/debug/examples/fixture_preview"
run_check build-import-preview cargo build --locked -p omavless-tui --example private_import_preview
run_check pty-import python3 tests/test-tui-import-terminal.py "${CARGO_TARGET_DIR:-target}/debug/examples/private_import_preview"
# Real ordinary client, fixed same-UID synthetic peer; not daemon/store/VPN acceptance.
run_check build-native-tui cargo build --locked -p omavless-runtime --bin omavless --no-default-features --features tui
run_check wire-native-import bash tests/run-tui-native-import-wire.sh "${CARGO_TARGET_DIR:-target}/debug/omavless"
run_check test-tui-commands cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features tui tui_commands_conform_to_canonical_mutation_parser
run_check test-private-import cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features tui tui_private_import_uses_existing_canonical
run_check test-import-entry cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --bin omavless --features tui tui_import_entry::tests
run_check test-close-tui cargo test "${crypto_test_profile[@]}" --locked -p omavless-tui --features developer-conditional-close
# Real production CLI PTYs: preserved modes, handled exits and non-terminal refusals.
# These do not send Snapshot/Prepare or start a runtime, core, helper or network.
run_check test-terminal-return-default cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --test cli developer_terminal_pty_ -- --test-threads=1
run_check test-terminal-return-developer cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --test cli developer_terminal_pty_ -- --test-threads=1
run_check test-terminal-return-product cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-image-witness,t4-manager-actor-service,setup-upgrade082 --test cli developer_terminal_pty_ -- --test-threads=1
run_check test-terminal-return-backup cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup,product-image-witness,setup-upgrade082 --test cli developer_terminal_pty_ -- --test-threads=1
run_check test-terminal-return-restore cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,product-image-witness,setup-upgrade082 --test cli developer_terminal_pty_ -- --test-threads=1
# The Product library suite does not discover binary or integration CLI tests.
# Exercise the exact opt-in and its developer/Backup-only refusals separately.
run_check test-reply-loss-developer-selector cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --bin omavless reply_loss_selector
run_check test-reply-loss-developer-cli cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --test cli reply_loss_
run_check test-reply-loss-product-selector cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-image-witness,t4-manager-actor-service,setup-upgrade082 --bin omavless reply_loss_selector
run_check test-reply-loss-product-cli cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-image-witness,t4-manager-actor-service,setup-upgrade082 --test cli reply_loss_
run_check test-reply-loss-backup-selector cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup,product-image-witness,setup-upgrade082 --bin omavless reply_loss_selector
run_check test-reply-loss-backup-cli cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup,product-image-witness,setup-upgrade082 --test cli reply_loss_
run_check test-close-runtime cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --lib developer_connection_close::tests
run_check test-close-terminal cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --lib \
  native_coordinator::connection_close::tests::terminal_demo_is_closed_and_original_operation_cannot_be_replaced_or_resent -- --exact
run_check test-close-diagnostics cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --lib \
  native_coordinator::connection_close::tests::client_reply_diagnostic_discards_private_values_and_reports_only_closed_enums -- --exact
run_check test-close-ui cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --lib real_ui_
run_check test-close-receipt cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib managed_close_receipt::tests
run_check test-close-release-pair cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features developer-conditional-close --lib release_pair::tests
run_check test-managed-pair cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib managed_pair::tests
# Backup-only is a distinct artifact configuration, not inferred from the
# product+T4 union below. These are ordinary source controls; VM gates stay ignored.
run_check test-backup-tui cargo test "${crypto_test_profile[@]}" --locked -p omavless-tui --features private-backup
run_check test-backup-close-tui cargo test "${crypto_test_profile[@]}" --locked -p omavless-tui --features developer-conditional-close,private-backup
run_check test-t4-pair cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features t4-manager-actor-service normal_pair
run_check test-t4-backup cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features t4-manager-actor-service backup_tui_
run_check test-t4-restore cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features t4-manager-actor-service restore_tui_
# Public 0.9.8 narrows this research implementation to Backup. Retain full
# T4-only Restore/fence tests above and check the product restriction separately.
run_check test-product-scope cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup --lib product_scope
# Exercise the exact 0.9.9 package features, not only the image-witness union.
run_check test-product-restore-scope cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082 --lib product_scope
run_check test-product-restore-recovery cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082 --lib restore_engine::stage::native::recovery_tests::
run_check test-product-restore-socket cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082 --lib product_restore_socket_refuses
run_check test-product-restore-pair cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082 --lib normal_pair_promoted_candidate
run_check test-product-restore-preview-reentry cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082 --lib \
  native_coordinator::restore_candidate::first_execution::tests::normal_preview_reentry_after_settled_restore_in_two_synthetic_processes -- --exact --test-threads=1
run_check test-product-restore-setup cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082 --lib setup_upgrade082
run_check test-product-restore-cli cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082 --test cli product_restore_cli_
# The actor binary is absent from both packages. Exercise its refusal only
# in a deliberately mixed build, without changing the shipped feature set.
run_check test-mixed-actor-refusal cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-restore,setup-upgrade082,t4-manager-actor-service --test cli product_restore_cli_standalone_actor_refuses_before_scenario_dispatch -- --exact
run_check test-production-owner cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup --lib production_owner::tests::
run_check test-product-pair cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup --lib normal_pair_promoted_candidate
run_check test-product-tui cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup --bin omavless normal_tui_
# Released setup helper is a separate executable feature. Backup-only tests
# alone do not compile or exercise its retained update/preparation boundaries.
# These are owned inert source fixtures, not installed host/DNS acceptance.
run_check test-setup-upgrade cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --features product-private-backup,setup-upgrade082 --lib setup_upgrade082
run_check test-dns-maintenance cargo test "${crypto_test_profile[@]}" --locked -p omavless-dns-broker --features release-package --lib maintenance_mask -- --test-threads=1
run_check test-image-scope cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-private-backup,product-image-witness product_scope
run_check test-image-pair cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-private-backup,product-image-witness normal_pair_promoted_candidate
# Internal 0.9.8 assembly: compilation selects both opt-ins, not host activation.
# Run ordinary synthetic/private-file tests only; all VM/resource gates stay ignored.
# This real-crypto fixture checks downstream canonical-stage retention after
# authentication. Keep its five-second budget and every assertion, but avoid
# spending that budget beside unrelated crypto/process-heavy union tests.
# It exists only with t4-manager-actor-service, not in the default runtime.
canonical_stage_retention_test='manager_actor_service::transfer::tests::failed_canonical_stage_keeps_auth_and_normalized_private_returns'
run_check test-image-auxiliary-inventory cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-image-witness,t4-manager-actor-service \
  "$auxiliary_inventory_test" -- --exact --test-threads=1
run_check test-image-startup-capability cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-image-witness,t4-manager-actor-service \
  "$startup_capability_test" -- --exact --test-threads=1
run_check test-image-quit-query cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-image-witness,t4-manager-actor-service \
  "$quit_query_test" -- --exact --test-threads=1
run_check test-image-auxiliary-owned-group cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-image-witness,t4-manager-actor-service \
  "$auxiliary_module" -- --skip "$auxiliary_inventory_test" --test-threads=1
run_check test-image-t4 cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-image-witness,t4-manager-actor-service -- \
  --skip core::tests::helper_resources_are_drained_even_after_leader_exit_or_term_spawn \
  --skip "$auxiliary_module" \
  --skip "$quit_query_test" \
  --skip "$startup_capability_test" \
  --skip "$canonical_stage_retention_test" \
  "${close_drain_skips[@]}"
for close_drain_test in "${close_drain_tests[@]}"; do
  run_check test-image-proof-drain cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-image-witness,t4-manager-actor-service \
    "$close_drain_test" -- --exact --test-threads=1
done
run_check test-canonical-retention cargo test "${crypto_test_profile[@]}" --locked -p omavless-runtime --lib --features product-image-witness,t4-manager-actor-service \
  "$canonical_stage_retention_test" -- --exact --test-threads=1
run_check parity cargo run --quiet --locked -p omavless-parity -- \
  compare tests/parity_cases/r0-reference.json tests/parity_cases/r0-candidate.json
