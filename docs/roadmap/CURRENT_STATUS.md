# Current delivery status

| Channel | Version | Where to start |
| --- | --- | --- |
| Public installation | 0.9.8 fix.8 | [Install and update](https://github.com/k-kostin/omavless/blob/main/docs/user/NATIVE_INSTALL.md) · [Matching source](https://github.com/k-kostin/omavless/tree/5edf4eb203926d8bd39a3ff80f611a19435c3787) |
| Development | 0.9.9 candidate | [Readiness and outstanding checks](../development/RELEASE_099_READINESS.md) · [Draft guide](../user/NATIVE_INSTALL.md) |

## What changed in the candidate

- [#852](https://github.com/k-kostin/omavless/pull/852) separates login startup
  from VPN autoconnect and handles compatible opportunistic DNS policies.
- [#853](https://github.com/k-kostin/omavless/pull/853) separates panel and
  service responsibilities and retires the earlier controller.
- [#854](https://github.com/k-kostin/omavless/pull/854) preserves manual recovery
  warnings when changing modes and allows retry after log preparation fails.

[Development CI](https://github.com/k-kostin/omavless/actions/runs/49038140822)
passed for 7bbd9871. Packages were built for x86_64 and aarch64. The final
installed and physical checks, translated Help activation and public delivery
are still open. See the [roadmap](../../DEVELOPMENT_ROADMAP.md) for scope and
the [release reconciliation checklist](DEVELOPMENT_WORKFLOW.md#release-reconciliation-checklist)
for the publication procedure.

## Earlier work

The [source inventory](../development/DEVELOPMENT_INVENTORY.md#new-base-queue)
maps prior experiments to their original evidence. The
[delivery history](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/roadmap/CURRENT_STATUS.md)
records the earlier rc/0.9.0 and rc/0.9.5 results, migration decisions and
superseded acceptance plans.
