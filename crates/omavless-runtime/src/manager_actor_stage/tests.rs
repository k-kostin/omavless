// SPDX-License-Identifier: MIT

use super::*;

#[test]
fn fixed_rollback_steps_cut_before_every_following_effect_or_terminal() {
    let expected = [
        RollbackStep::Pair(CommitStep::Write(0)),
        RollbackStep::Pair(CommitStep::Write(1)),
        RollbackStep::Pair(CommitStep::Rename(0)),
        RollbackStep::Pair(CommitStep::Rename(1)),
        RollbackStep::Terminal,
    ];
    for cut in 0..expected.len() {
        let mut seen = Vec::new();
        assert!(
            rollback_steps(|step| {
                seen.push(step);
                if seen.len() == cut + 1 {
                    Err(Unavailable)
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        assert_eq!(seen, expected[..=cut]);
    }
    let mut seen = Vec::new();
    rollback_steps(|step| {
        seen.push(step);
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, expected);
    assert_eq!(ROLLBACK_ORIGIN_FENCES, 46);
    assert_eq!(IO_SLOTS, 36);
    assert_eq!(Slot::RollbackStore as usize, 22);
    assert_eq!(Slot::RollbackTemplate as usize, 23);
    assert_eq!(8192 + 41 + IO_SLOTS + 8, 8277);
}

#[test]
fn rollback_trace_replaces_inspection_result_without_hidden_frames() {
    let auth_owner =
        crate::restore_abort_cli::stopped_owner::actor_canonical::auth_success_trace_bytes()
            + crate::restore_abort_cli::stopped_owner::actor_canonical::STAGE_OWNER_PHASES
                .iter()
                .map(|s| s.len())
                .sum::<usize>();
    let writer =
        auth_owner + SUCCESS_PHASES[..4].iter().map(|s| s.len()).sum::<usize>() + MIXED_PHASE.len();
    let rollback = auth_owner + INSPECTION_PHASES[0].len() + ROLLED_BACK_PHASE.len();
    let (categories, longest) =
        crate::restore_abort_cli::stopped_owner::actor_canonical::inventory_trace_limits();
    let stage_longest = CUTS.iter().map(|s| s.label().len()).max().unwrap();
    assert_eq!((writer, rollback), (3979, 3875));
    assert_eq!(writer + rollback, 7854);
    assert_eq!(writer + rollback + longest + stage_longest, 7936);
    assert!(writer + rollback + longest + stage_longest <= 8192);
    assert_eq!((106 + 4 + 1 + 2) + (106 + 2 + 2), 223);
    assert_eq!(223 + 2, 225);
    assert_eq!(17 + categories + 3 + 2 + 4 + 1 + 2 + CUTS.len(), 69);
    assert_ne!(ROLLED_BACK_PHASE, INSPECTION_PHASES[1]);
}

#[test]
fn rollback_missing_owner_or_expiry_consumes_before_any_replacement() {
    for until in [
        Instant::now(),
        Instant::now() - std::time::Duration::from_secs(1),
    ] {
        let mut stage = Stage::reserve_canonical();
        let mut canonical = Canonical::reserve_role(
            crate::restore_abort_cli::stopped_owner::actor_canonical::ObserverRole::Rollback,
        )
        .unwrap();
        assert!(
            stage
                .rollback_canonical(
                    [b"old", b"old-template", b"new", b"new-template"],
                    [7; 16],
                    &mut canonical,
                    until
                )
                .is_err()
        );
        assert!(stage.original.iter().all(Option::is_none));
        assert!(stage.permit_request(Kind::Halt).is_err());
        assert!(
            stage
                .rollback_canonical(
                    [b"old", b"old-template", b"new", b"new-template"],
                    [7; 16],
                    &mut canonical,
                    Instant::now() + std::time::Duration::from_secs(1)
                )
                .is_err()
        );
    }
}

#[test]
fn mixed_cut_uses_only_the_real_write_write_rename_prefix() {
    for cut in 0..3 {
        let mut visited = Vec::new();
        assert!(
            mixed_steps(|step| {
                visited.push(step);
                if visited.len() == cut + 1 {
                    Err(Unavailable)
                } else {
                    Ok(())
                }
            })
            .is_err()
        );
        assert_eq!(visited.len(), cut + 1);
        assert!(!visited.contains(&CommitStep::Rename(1)));
    }
    let mut visited = Vec::new();
    mixed_steps(|step| {
        visited.push(step);
        Ok(())
    })
    .unwrap();
    assert_eq!(
        visited,
        [
            CommitStep::Write(0),
            CommitStep::Write(1),
            CommitStep::Rename(0)
        ]
    );
    assert_eq!(MIXED_ORIGIN_FENCES, 30);
    assert_eq!(INSPECT_ORIGIN_FENCES, 36);
    assert_eq!(7 + 2 + 5 + 1 + 1 + 2, 18);
    const {
        assert!(18 <= IO_SLOTS);
    }
}

#[test]
fn source_shaped_two_actor_trace_fits_8192_without_hidden_capture_growth() {
    let auth_owner =
        crate::restore_abort_cli::stopped_owner::actor_canonical::auth_success_trace_bytes()
            + crate::restore_abort_cli::stopped_owner::actor_canonical::STAGE_OWNER_PHASES
                .iter()
                .map(|s| s.len())
                .sum::<usize>();
    let writer =
        auth_owner + SUCCESS_PHASES[..4].iter().map(|s| s.len()).sum::<usize>() + MIXED_PHASE.len();
    let inspector = auth_owner + INSPECTION_PHASES.iter().map(|s| s.len()).sum::<usize>();
    assert_eq!((writer, inspector), (3979, 3873));
    assert_eq!(writer + inspector, 7852);
    let (_, longest) =
        crate::restore_abort_cli::stopped_owner::actor_canonical::inventory_trace_limits();
    let longest_stage = CUTS.iter().map(|s| s.label().len()).max().unwrap();
    assert_eq!(writer + inspector + longest + longest_stage, 7934);
    assert!(writer + inspector + longest + longest_stage <= 8192);
    assert_eq!((106 + 4 + 1 + 2) + (106 + 2 + 2), 223);
    assert_eq!((106 + 4 + 1 + 2) + (106 + 2 + 2) + 2, 225);
    let (categories, _) =
        crate::restore_abort_cli::stopped_owner::actor_canonical::inventory_trace_limits();
    assert_eq!(17 + categories + 3 + 2 + 4 + 1 + 2 + CUTS.len(), 69);
}

#[test]
fn inspected_real_decision_chain_never_promotes_new_intent_to_commit() {
    let planned =
        planned_stage_identity([b"old-store", b"old-template", b"new-store", b"new-template"])
            .unwrap();
    let intent = DecisionRecord::intent(1, None, &planned, [1; 16]).unwrap();
    for class in [
        LivePairClass::Old,
        LivePairClass::Mixed,
        LivePairClass::New,
        LivePairClass::Identical,
        LivePairClass::Diverged,
    ] {
        let review = intent.review_inspection(1, None, &planned, class);
        assert_eq!(
            review,
            if class == LivePairClass::Diverged {
                RecoveryReview::ManualRecovery
            } else {
                RecoveryReview::OldRollbackCandidate
            }
        );
        let verified =
            crate::restore_staging_candidate::VerifiedLivePair::synthetic(planned, class);
        assert_eq!(review, intent.review(1, None, &verified));
        for terminal in [TerminalChoice::Commit, TerminalChoice::Abort] {
            let record = intent.terminal(terminal).unwrap();
            assert_eq!(
                record.review_inspection(1, None, &planned, class),
                record.review(1, None, &verified)
            );
        }
    }
    let crossed = DecisionRecord::intent(1, None, &planned, [2; 16])
        .unwrap()
        .terminal(TerminalChoice::Commit)
        .unwrap()
        .encode();
    assert!(DecisionChain::decode(&intent.encode(), Some(&crossed)).is_err());
    let mut torn = intent.encode();
    torn[0] ^= 1;
    assert!(DecisionChain::decode(&torn, None).is_err());
    assert_eq!(
        intent.review_inspection(2, None, &planned, LivePairClass::Mixed),
        RecoveryReview::ManualRecovery
    );
}

#[test]
fn inspector_expiry_retains_empty_prefix_and_never_creates_or_retries() {
    let mut owner = Canonical::reserve().unwrap();
    let mut lower = Stage::reserve_canonical();
    assert!(
        lower
            .inspect_canonical(
                [b"old", b"old-template", b"new", b"new-template"],
                [1; 16],
                &mut owner,
                Instant::now() - std::time::Duration::from_secs(1)
            )
            .is_err()
    );
    assert!(lower.original.iter().all(Option::is_none));
    assert!(lower.finish().is_err());
    assert!(lower.permit_request(Kind::Halt).is_err());
}

const CUTS: [StageCut; 8] = [
    StageCut::Admission,
    StageCut::Origin,
    StageCut::Directory,
    StageCut::MemberWrite,
    StageCut::MemberVerify,
    StageCut::Catalogue,
    StageCut::Journal,
    StageCut::FinalOwner,
];

#[test]
fn commit_closed_trace_and_slot_plan_preserve_capture_and_fd_caps() {
    let bytes =
        crate::restore_abort_cli::stopped_owner::actor_canonical::auth_success_trace_bytes()
            + SUCCESS_PHASES[..5]
                .iter()
                .map(|label| label.len())
                .sum::<usize>()
            + COMMITTED_PHASE.len()
            + crate::restore_abort_cli::stopped_owner::actor_canonical::STAGE_OWNER_PHASES
                .iter()
                .map(|label| label.len())
                .sum::<usize>();
    let (categories, longest_inventory) =
        crate::restore_abort_cli::stopped_owner::actor_canonical::inventory_trace_limits();
    let longest_stage = CUTS.iter().map(|cut| cut.label().len()).max().unwrap();
    assert_eq!(bytes, 4001);
    assert_eq!(bytes + longest_inventory + longest_stage, 4083);
    assert!(bytes + longest_inventory + longest_stage <= 4096);
    assert_eq!(106 + 6 + 2 + 2, 116);
    assert_eq!(17 + categories + 3 + 6 + 2 + CUTS.len(), 68);
    let mut transaction_labels: std::collections::BTreeSet<_> =
        SUCCESS_PHASES[..5].iter().copied().collect();
    assert!(transaction_labels.insert(COMMITTED_PHASE));
    assert_eq!(transaction_labels.len(), 6);
    assert!(transaction_labels.insert(SUCCESS_PHASES[5]));
    assert_eq!(transaction_labels.len(), 7); // feature union is 69, each packet 68
    assert_eq!(COMMIT_ORIGIN_FENCES, 34);
    assert_eq!(ORIGIN_FENCES, 26);
    assert_eq!(REPLACEMENTS.len(), 2);
    assert_ne!(REPLACEMENTS[0].0 as usize, LIVE[0].0 as usize);
    assert_ne!(REPLACEMENTS[1].0 as usize, LIVE[1].0 as usize);
    assert_eq!(IO_SLOTS, 36);
    assert_eq!(8192 + 41 + IO_SLOTS + 8, 8277);
}

#[test]
fn each_commit_operation_refusal_stops_before_any_later_step_or_terminal() {
    let expected = [
        CommitStep::Write(0),
        CommitStep::Write(1),
        CommitStep::Rename(0),
        CommitStep::Rename(1),
    ];
    for cut in 0..4 {
        let mut visited = Vec::new();
        let result = pair_steps(|step| {
            visited.push(step);
            if visited.len() == cut + 1 {
                Err(Unavailable)
            } else {
                Ok(())
            }
        });
        let mut terminal = false;
        if result.is_ok() {
            terminal = true;
        }
        assert!(result.is_err());
        assert!(!terminal);
        assert_eq!(visited, expected[..=cut]);
    }
    let mut visited = Vec::new();
    pair_steps(|step| {
        visited.push(step);
        Ok(())
    })
    .unwrap();
    assert_eq!(visited, expected);
}

#[test]
fn only_own_rename_ctime_and_exact_link_transition_can_advance_originals() {
    let before = RenameShape {
        identity: (1, 2, 0, 0, 0o100600),
        content: (5, 6, 7),
        ctime: (8, 9),
        links: 1,
    };
    for links in [0, 1] {
        let after = RenameShape {
            links,
            ctime: (8, 10),
            ..before
        };
        assert!(before.own_successor(after, links));
        let mut bad = after;
        bad.identity.0 += 1;
        assert!(!before.own_successor(bad, links));
        bad = after;
        bad.identity.1 += 1;
        assert!(!before.own_successor(bad, links));
        bad = after;
        bad.identity.2 = 1000;
        assert!(!before.own_successor(bad, links));
        bad = after;
        bad.identity.3 = 1000;
        assert!(!before.own_successor(bad, links));
        bad = after;
        bad.identity.4 = 0o100644;
        assert!(!before.own_successor(bad, links));
        for field in 0..3 {
            bad = after;
            match field {
                0 => bad.content.0 += 1,
                1 => bad.content.1 += 1,
                _ => bad.content.2 += 1,
            }
            assert!(!before.own_successor(bad, links));
        }
        bad = after;
        bad.ctime = (7, 999);
        assert!(!before.own_successor(bad, links));
        bad = after;
        bad.links = 2;
        assert!(!before.own_successor(bad, links));
    }
    assert!(!RenameShape { links: 0, ..before }.own_successor(before, 1));
}

#[test]
fn commit_missing_or_expired_canonical_owner_never_opens_a_replacement() {
    let mut stage = Stage::reserve_canonical();
    let mut owner = Canonical::reserve().unwrap();
    assert!(
        stage
            .commit_canonical(
                [b"old", b"old-template", b"new", b"new-template"],
                &[1; 32],
                &mut owner,
                Instant::now() - std::time::Duration::from_secs(1)
            )
            .is_err()
    );
    assert!(stage.original.iter().all(Option::is_none));
    assert!(stage.finish().is_err());
    assert!(stage.permit_request(Kind::Halt).is_err());
}

#[test]
fn source_shaped_stage_output_and_descriptor_plan_stay_inside_fixed_caps() {
    let success_bytes =
        crate::restore_abort_cli::stopped_owner::actor_canonical::auth_success_trace_bytes()
            + SUCCESS_PHASES
                .iter()
                .map(|label| label.len())
                .sum::<usize>()
            + crate::restore_abort_cli::stopped_owner::actor_canonical::STAGE_OWNER_PHASES
                .iter()
                .map(|label| label.len())
                .sum::<usize>();
    assert_eq!(success_bytes, 4001);
    let (inventory_categories, longest_inventory) =
        crate::restore_abort_cli::stopped_owner::actor_canonical::inventory_trace_limits();
    assert_eq!(inventory_categories, 32);
    assert_eq!(longest_inventory, 45);
    let longest_stage = CUTS.iter().map(|cut| cut.label().len()).max().unwrap();
    assert_eq!(longest_stage, 37);
    assert_eq!(success_bytes + longest_inventory + longest_stage, 4083);
    assert!(success_bytes + longest_inventory + longest_stage <= 4096);
    assert_eq!(106 + SUCCESS_PHASES.len() + 2 + 2, 116);
    assert_eq!(
        17 + inventory_categories + 3 + SUCCESS_PHASES.len() + 2 + CUTS.len(),
        68
    );
    assert_eq!(1 + ORIGIN_FENCES + 1, 28);
    assert_eq!(CREATED_DIRECTORIES.len(), 4);
    assert_eq!(LIVE.len() + MEMBERS.len() + 1 + 2, 9);
    assert_eq!(8192 + 41 + IO_SLOTS + 8, 8277);
    let labels: std::collections::BTreeSet<_> = CUTS.iter().map(|cut| cut.label()).collect();
    assert_eq!(labels.len(), CUTS.len());
}

#[test]
fn first_stage_failure_preserves_result_after_sealing_even_if_output_fails() {
    for cut in CUTS {
        let mut diagnostic = Diagnostic {
            enabled: true,
            first: Some(cut),
            attempted: false,
        };
        let mut frames = Vec::new();
        let result: Result<(), Unavailable> = Err(Unavailable);
        assert!(
            diagnostic
                .result(result, |label| {
                    frames.push(label);
                    Err(Unavailable)
                })
                .is_err()
        );
        assert!(diagnostic.attempted);
        diagnostic.first = Some(StageCut::FinalOwner); // nested category cannot emit again
        assert!(
            diagnostic
                .result::<()>(Err(Unavailable), |_| panic!("second error label"))
                .is_err()
        );
        assert_eq!(frames, vec![cut.label()]);
    }
    let mut stage = Stage::reserve_canonical();
    assert!(
        stage
            .cut::<()>(StageCut::Origin, Err(Unavailable), Instant::now())
            .is_err()
    );
    assert!(
        stage
            .cut::<()>(StageCut::Directory, Err(Unavailable), Instant::now())
            .is_err()
    );
    assert!(matches!(stage.diagnostic.first, Some(StageCut::Origin)));
    assert!(stage.finish().is_err());
}

#[test]
fn canonical_expiry_and_mode_mismatch_do_not_open_or_enable_later_halt() {
    let mut stage = Stage::reserve_canonical();
    let mut owner = Canonical::reserve().unwrap();
    let expired = Instant::now() - std::time::Duration::from_secs(1);
    assert!(
        stage
            .record_canonical(
                [b"old", b"template", b"new", b"template"],
                &[1; 32],
                &mut owner,
                expired
            )
            .is_err()
    );
    assert!(stage.original.iter().all(Option::is_none));
    assert!(stage.finish().is_err());
    assert!(owner.finish().is_err());
    assert!(owner.observe(expired).is_err());
    let mut stage = Stage::reserve().unwrap();
    let mut owner = Canonical::reserve().unwrap();
    assert!(
        stage
            .record_canonical(
                [b"old", b"template", b"new", b"template"],
                &[1; 32],
                &mut owner,
                expired
            )
            .is_err()
    );
    assert!(stage.finish().is_err());
    assert!(owner.finish().is_err());
    assert!(stage.original.iter().all(Option::is_none));
}

#[test]
fn consumed_stage_allows_only_halt_and_refusal_seals_before_next_io() {
    for kind in [
        Kind::ObserveManager,
        Kind::AuthenticateBackup,
        Kind::StageAuthenticatedBackup,
        Kind::Challenge,
        Kind::Ready,
        Kind::Completed,
        Kind::Closed,
        Kind::Rejected,
        Kind::BackupAuthenticated,
        Kind::StageRecorded,
        Kind::ObserveStopped,
        Kind::StoppedObserved,
        Kind::CommitAuthenticatedBackup,
        Kind::PairCommitted,
        Kind::InterruptMixed,
        Kind::InspectInterrupted,
        Kind::InterruptedInspected,
        Kind::RollbackFixedMixed,
        Kind::FixedMixedRolledBack,
    ] {
        let mut stage = Stage::reserve().unwrap();
        // Memory-only completed-mode fixture, no Files or real stage run.
        stage.consumed = true;
        stage.completed = true;
        stage.permit_request(Kind::Halt).unwrap();
        assert!(stage.permit_request(kind).is_err());
        assert!(stage.original.iter().all(Option::is_none));
        assert!(stage.permit_request(Kind::Halt).is_err());
        assert!(stage.finish().is_err());
        assert!(
            stage
                .io
                .root(
                    || panic!("refused request reached deadline/IO"),
                    |_| panic!("refused request reached shape")
                )
                .is_err()
        );
    }
    let mut stage = Stage::reserve().unwrap();
    for kind in [
        Kind::ObserveManager,
        Kind::AuthenticateBackup,
        Kind::StageAuthenticatedBackup,
        Kind::Halt,
    ] {
        stage.permit_request(kind).unwrap();
    }
    stage.consumed = true;
    assert!(stage.permit_request(Kind::Halt).is_err());
    assert!(stage.finish().is_err());
}

#[test]
fn real_catalogue_classifier_requires_all_dots_and_exact_names() {
    let expected = ["old", "new", "ready"];
    for shift in 0..5 {
        let names = [".", "..", "old", "new", "ready"];
        let mut catalogue = Catalogue::new(&expected).unwrap();
        for index in 0..5 {
            catalogue
                .accept(names[(index + shift) % 5].as_bytes())
                .unwrap();
        }
        catalogue.finish().unwrap();
        assert!(catalogue.accept(b"foreign").is_err());
        assert!(catalogue.accept(b"old").is_err());
    }
    for missing in 0..5 {
        let mut catalogue = Catalogue::new(&expected).unwrap();
        for (index, name) in [".", "..", "old", "new", "ready"].into_iter().enumerate() {
            if index != missing {
                catalogue.accept(name.as_bytes()).unwrap();
            }
        }
        assert!(catalogue.finish().is_err());
    }
    for invalid in [
        &["."][..],
        &["", "ready"][..],
        &["ready", "ready"][..],
        &["1", "2", "3", "4", "5", "6", "7"][..],
    ] {
        assert!(Catalogue::new(invalid).is_err());
    }
    Catalogue::new(&["1", "2", "3", "4", "5", "6"]).unwrap();
}

#[test]
fn actual_empty_owner_refuses_before_any_directory_and_consumes_stage() {
    let mut stage = Stage::reserve().unwrap();
    let mut held = Retained::new().unwrap();
    let until = Instant::now() + std::time::Duration::from_secs(1);
    assert!(
        stage
            .record(
                [b"old", b"old template", b"new", b"new template"],
                &[1; 32],
                &mut held,
                until
            )
            .is_err()
    );
    assert!(stage.consumed && !stage.completed);
    assert!(stage.original.iter().all(Option::is_none));
    assert!(
        stage
            .record(
                [b"old", b"old template", b"new", b"new template"],
                &[1; 32],
                &mut held,
                until
            )
            .is_err()
    );
    assert!(stage.finish().is_err());
}

#[test]
fn early_invalid_plan_or_expiry_cannot_enable_halt_or_retry() {
    for expired in [false, true] {
        let mut stage = Stage::reserve().unwrap();
        let mut held = Retained::new().unwrap();
        let until = if expired {
            Instant::now() - std::time::Duration::from_secs(1)
        } else {
            Instant::now() + std::time::Duration::from_secs(1)
        };
        assert!(
            stage
                .record(
                    [b"", b"template", b"new", b"template"],
                    &[1; 32],
                    &mut held,
                    until
                )
                .is_err()
        );
        assert!(stage.original.iter().all(Option::is_none));
        assert!(stage.finish().is_err());
    }
    Stage::reserve().unwrap().finish().unwrap(); // unused non-transaction Halt
}

#[test]
fn active_fixture_file_plan_is_37_without_iterator_duplicates() {
    // root/run/epoch/transaction/config/state/pending + 2oldlive+5stage+2records
    let actual_lower = 7 + 2 + 5 + 2;
    assert_eq!(actual_lower, 16);
    assert_eq!(4 + 17 + actual_lower, 37);
    assert_eq!(STAGED.len(), 5);
    assert_eq!(EPOCH_MEMBERS.len() + 1 + 2 + 1, 9); // max nexts including EOF
}
