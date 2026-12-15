# Acceptance and test evidence

For current gates see [release readiness](../development/RELEASE_099_READINESS.md)
and [acceptance environments](../roadmap/ACCEPTANCE_ENVIRONMENTS.md).
Before any host operation read [host authorization](HOST_AUTHORIZATION_ACCEPTANCE.md).
For opt-in network checks use [live protocol validation](NATIVE_LIVE_PROTOCOL_VALIDATION.md).

## Historical evidence

The [original index](https://github.com/k-kostin/omavless/blob/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing/README.md)
and [complete reports](https://github.com/k-kostin/omavless/tree/7bbd987149f86c39f56939aecfeef0b4c9c1beba/docs/testing)
preserve R5 subsystem checks, earlier release trials, DNS, UI and VM results.
Each result applies only to its recorded build and environment. Failed attempts
and unresolved checks remain part of that record.

## Native migration

The integration merged in #238; #240 adds the accepted subscription-row
refresh. See [current status](../roadmap/CURRENT_STATUS.md) for main and open
release work. Dated reports retain their original pre-merge wording.

- [R6 local closure](R6_LOCAL_CLOSURE_2026-09-13.md): exact installed identities,
  accepted migration scope and deliberately unclosed product/host evidence.
- [Publication candidate](R6_PUBLICATION_CANDIDATE_2026-09-13.md): final local
  checks, integration of earlier Draft work and owner-controlled publication.
- [AUTO-1](../roadmap/LOGIN_AUTOCONNECT_FOLLOWUP.md): enabled Last/pinned login
  follow-up; default Off is not enabled-autoconnect acceptance.
- [Network investigation](R6_NETWORK_DIAGNOSIS_2026-09-13.md): preserved failed
  probes and limits on attributing a failure to DNS, provider, VM or runtime.
- [Main UI acceptance](R6_PROFILE_SELECTION_UX_2026-09-13.md) and the
  [UI/UX contract](../roadmap/UI_UX_CONTRACT.md): accepted interaction semantics
  and required rendered checks for future changes.
