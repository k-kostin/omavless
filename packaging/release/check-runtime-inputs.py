"""Check the local source inputs Cargo recorded for the packaged 0.9.9 CLI."""
from pathlib import Path
import sys

REQUIRED = {
    "restore_engine.rs", "manager_actor_stage/native.rs", "private_pair_api.rs",
    "setup_upgrade082.rs", "private_pair_input.rs",
}
EXCLUDED = {
    "manager_actor_service.rs", "manager_actor_capture.rs", "manager_actor_canonical.rs",
    "manager_actor_protocol.rs", "manager_actor_transfer.rs", "manager_actor_stage/fixture.rs",
    "experimental/restore_cuts.rs", "developer_current_restore.rs", "conditional_close_candidate.rs",
    "native_coordinator/connection_close.rs", "experimental/close_mutations.rs",
}


def check(path):
    # The native producer works in a clean checkout without spaces.
    with path.open(encoding="utf-8") as stream:
        target, separator, inputs = stream.readline().partition(": ")
    if not separator or Path(target).name != "omavless":
        raise ValueError("unexpected Cargo dep-info target")
    paths = {Path(item).resolve() for item in inputs.split()}
    src = Path("crates/omavless-runtime/src").resolve()
    missing = {name for name in REQUIRED if src / name not in paths}
    forbidden = {name for name in EXCLUDED if src / name in paths}
    forbidden.update(p.name for p in paths if p.name.startswith("omavless-runtime-acceptance-"))
    if missing or forbidden:
        raise ValueError(f"release inputs missing={sorted(missing)} forbidden={sorted(forbidden)}")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
