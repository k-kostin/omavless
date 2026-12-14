# OmaVLESS roadmap

[Current release and candidate](docs/roadmap/CURRENT_STATUS.md) ·
[Release criteria](docs/development/RELEASE_099_READINESS.md) ·
[Architecture](docs/roadmap/ARCHITECTURE.md)

## 0.9.9

Finish the installed upgrade and recovery paths. A user must be able to
update components, choose whether the app starts at login, connect and stop,
and recover from an interrupted operation without losing the original data.

- Exercise the selected packages and panel together. Verify the warning on
  incomplete cleanup and the ability to retry after an early startup failure.
- Check reboot with VPN autoconnect off, sleep and resume, network changes,
  and coexistence with Tailscale on the appropriate hardware.
- Check DNS policy preservation and refusal, including reset on disconnect.
- Verify English and Russian Help against the same published version. Test
  installation from the real release assets and removal with the panel absent.

The [28-row matrix](docs/development/RELEASE_099_READINESS.md#completion-matrix)
distinguishes existing coverage, remaining checks and deferred features.
Use the [release reconciliation checklist](docs/roadmap/DEVELOPMENT_WORKFLOW.md#release-reconciliation-checklist)
before promoting a snapshot.

## 1.0 planning

The following work is deferred. Each item still needs its own design and
acceptance criteria.

- Close individual connections or sets of connections.
- Offer an application proxy without a TUN device.
- Add a Full VPN kill switch and, separately, persistent lockdown.
- Import, export and edit YAML configurations and templates.
- Evaluate additional TUIC and Hysteria2 options.
- Allow a manual core choice.

For earlier investigations see the [source inventory](docs/development/DEVELOPMENT_INVENTORY.md#new-base-queue).
Start a new change from current source. Carry over the smallest useful part
of an experiment and its regression cases.

## History

The accepted rc/0.9.5 superseded rc/0.9.0. See the
[earlier roadmap and migration results](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/DEVELOPMENT_ROADMAP.md)
for historical decisions, failures and links to the original evidence.
