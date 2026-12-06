// SPDX-License-Identifier: MIT
#![cfg(feature = "private-backup")]
mod support;
use omavless_tui::{
    app::{Action, App},
    client::{Read, load_page},
    i18n::Locale,
    inspection::Page,
    model::ReadError,
    private_restore::State,
    view,
};
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
};
use serde_json::{Value, json};
use std::time::Instant;
fn response(read: Read) -> Value {
    let mut v = support::response(read);
    match read {
        Read::Snapshot => {
            v["result"]["desired"]["connected"] = false.into();
            v["result"]["desired"]["profileId"] = "".into();
            v["result"]["lastKnownActual"] = "disconnected".into();
        }
        Read::Observation => {
            v["result"]["desired"]["connected"] = false.into();
            v["result"]["lastKnownActual"] = "disconnected".into();
            v["result"]["facts"] = json!({"ownedCoreRunning":false,"visibleMihomoCount":0,"ownedAuxiliaryMihomoCount":0,"visibleTunCount":0,"managedTunCount":0,"ownedControllerConfigVerified":false,"desiredProfileMatchesOwned":false});
        }
        _ => (),
    }
    v
}
fn sample(app: &mut App, now: Instant) {
    let mut s = load_page(&mut |r| Ok(response(r)), Page::Settings).unwrap();
    s.capabilities.private_restore = true;
    s.capabilities.private_backup = true;
    app.accept(Ok(s), now);
}
fn press(app: &mut App, key: KeyCode, now: Instant) -> Action {
    app.key_at(KeyEvent::new(key, KeyModifiers::NONE), now)
}
fn open(locale: Locale) -> (App, Instant) {
    let now = Instant::now();
    let mut app = App::new(locale);
    app.actions_enabled = true;
    app.restore_enabled = true;
    app.backup_enabled = true;
    sample(&mut app, now);
    press(&mut app, KeyCode::Char(','), now);
    press(&mut app, KeyCode::Char('R'), now);
    assert!(app.restore_open);
    (app, now)
}
fn fill(app: &mut App, now: Instant, path: &str) {
    for ch in path.chars() {
        press(app, KeyCode::Char(ch), now);
    }
    press(app, KeyCode::Tab, now);
    for ch in "synthetic-only-secret".chars() {
        press(app, KeyCode::Char(ch), now);
    }
}
fn preview(app: &mut App, now: Instant) {
    assert_eq!(press(app, KeyCode::Enter, now), Action::SubmitRestore);
    let r = app.take_restore_request().unwrap();
    assert_eq!(r.method(), "backup.preview");
    app.finish_restore(r.settle(Ok(json!({"ok":true,"revision":7,"result":{"profiles":3,"subscriptions":1,"scope":"privatePair","ciphertextDigest":"a".repeat(64)}}))));
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Confirming);
}
fn render(app: &App, now: Instant, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| view::draw(f, app, now)).unwrap();
    t.backend()
        .buffer()
        .content
        .chunks(w as usize)
        .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}
fn joined(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && *c != '│')
        .collect()
}

fn open_recovery(locale: Locale) -> (App, Instant) {
    let now = Instant::now();
    let mut app = App::new(locale);
    app.restore_enabled = true;
    app.recovery_enabled = true;
    // Deliberately no daemon snapshot or capability. This is a distinct
    // local entry, not failed socket-connect authority or normal Restore.
    press(&mut app, KeyCode::Char(','), now);
    press(&mut app, KeyCode::Char('Y'), now);
    assert!(app.restore_open && app.restore.as_ref().unwrap().is_recovery());
    (app, now)
}

#[test]
fn recovery_entry_without_daemon_is_local_masked_and_cancel_does_not_confirm() {
    for locale in [Locale::En, Locale::Ru] {
        let (mut app, now) = open_recovery(locale);
        fill(&mut app, now, "/private/synthetic.ovb");
        let text = render(&app, now, 70, 24);
        assert!(text.contains("********") && !text.contains("synthetic-only-secret"));
        assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
        let request = app.take_restore_request().unwrap();
        assert!(request.is_recovery());
        assert_eq!(request.params(), Value::Null);
        assert_ne!(request.method(), "backup.restore_previewed");
        press(&mut app, KeyCode::Esc, now);
        app.finish_restore(request.settle_recovery(
            omavless_tui::private_restore::RecoveryResult::Preview {
                profiles: 2,
                subscriptions: 1,
                keep_new: false,
            },
        ));
        assert_eq!(app.restore.as_ref().unwrap().state(), State::Cancelled);
        assert!(app.take_restore_request().is_none());
    }
}

#[test]
fn recovery_confirm_shows_exact_old_or_new_and_unknown_unavailable_are_sticky() {
    use omavless_tui::private_restore::RecoveryResult;
    for locale in [Locale::En, Locale::Ru] {
        for keep_new in [false, true] {
            let (mut app, now) = open_recovery(locale);
            fill(&mut app, now, "/private/synthetic.ovb");
            press(&mut app, KeyCode::Enter, now);
            let preview = app.take_restore_request().unwrap();
            app.finish_restore(preview.settle_recovery(RecoveryResult::Preview {
                profiles: 2,
                subscriptions: 1,
                keep_new,
            }));
            let text = render(&app, now, 70, 24);
            for key in [
                if keep_new {
                    "tui.recovery_keep_new"
                } else {
                    "tui.recovery_keep_old"
                },
                "tui.recovery_confirm",
                "tui.recovery_return",
            ] {
                assert!(
                    joined(&text).contains(&joined(locale.text(key))),
                    "{key}: {text}"
                );
            }
            assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
            let confirm = app.take_restore_request().unwrap();
            assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
            app.finish_restore(confirm.settle_recovery(if keep_new {
                RecoveryResult::AvailabilityUnverified
            } else {
                RecoveryResult::Unknown
            }));
            assert_eq!(
                app.restore.as_ref().unwrap().state(),
                if keep_new {
                    State::AvailabilityUnverified
                } else {
                    State::Unknown
                }
            );
            assert!(!app.recovery_available());
            assert!(app.restore.as_ref().unwrap().unresolved());
            press(&mut app, KeyCode::Esc, now);
            press(&mut app, KeyCode::Char('Y'), now);
            assert!(app.restore_open);
            assert!(app.take_restore_request().is_none());
        }
    }
}

#[test]
fn recovery_completed_return_is_neutral_but_uncertain_states_keep_exit_warning() {
    use omavless_tui::private_restore::RecoveryResult;
    for locale in [Locale::En, Locale::Ru] {
        for outcome in [
            None,
            Some(RecoveryResult::Completed),
            Some(RecoveryResult::Unknown),
            Some(RecoveryResult::AvailabilityUnverified),
        ] {
            let completed = matches!(outcome, Some(RecoveryResult::Completed));
            let (mut app, now) = open_recovery(locale);
            fill(&mut app, now, "/private/synthetic.ovb");
            press(&mut app, KeyCode::Enter, now);
            let preview = app.take_restore_request().unwrap();
            app.finish_restore(preview.settle_recovery(RecoveryResult::Preview {
                profiles: 2,
                subscriptions: 1,
                keep_new: false,
            }));
            press(&mut app, KeyCode::Enter, now);
            let confirm = app.take_restore_request().unwrap();
            if let Some(outcome) = outcome {
                app.finish_restore(confirm.settle_recovery(outcome));
            }
            for (width, height) in [(70, 24), (100, 30), (50, 14)] {
                let text = joined(&render(&app, now, width, height));
                let warning = joined(locale.text("tui.recovery_return"));
                assert_eq!(text.contains(&warning), !completed);
                if completed {
                    let neutral = match locale {
                        Locale::En => "Esc: Settings · Ctrl+C: close client",
                        Locale::Ru => "Esc: настройки · Ctrl+C: выйти",
                    };
                    assert!(text.contains(&joined(neutral)));
                    if width >= 70 {
                        assert!(text.contains(&joined(locale.text("tui.recovery_completed"))));
                    }
                }
                assert!(!text.contains("synthetic-only-secret"));
            }
            assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
            assert!(app.take_restore_request().is_none());
        }
    }
}

#[test]
fn recovery_long_path_confirmation_and_settings_keys_fit_minimum_bilingual_surface() {
    use omavless_tui::private_restore::RecoveryResult;
    let path = format!("/private/{}.ovb", "x".repeat(147));
    assert_eq!(path.len(), 160);
    for locale in [Locale::En, Locale::Ru] {
        let (mut app, now) = open_recovery(locale);
        fill(&mut app, now, &path);
        press(&mut app, KeyCode::Enter, now);
        let r = app.take_restore_request().unwrap();
        app.finish_restore(r.settle_recovery(RecoveryResult::Preview {
            profiles: omavless_domain::store::MAX_PROFILES as u64,
            subscriptions: omavless_domain::store::MAX_SUBSCRIPTIONS as u64,
            keep_new: true,
        }));
        assert_eq!(app.restore.as_ref().unwrap().state(), State::Confirming);
        let text = render(&app, now, 70, 24);
        for key in [
            "tui.recovery_keep_new",
            "tui.recovery_off",
            "tui.recovery_confirm",
            "tui.recovery_return",
        ] {
            assert!(
                joined(&text).contains(&joined(locale.text(key))),
                "{key}: {text}"
            );
        }
        assert!(joined(&text).contains(&path));
        assert!(locale.text("tui.settings_recovery_keys").chars().count() <= 68);
    }
}
#[test]
fn preview_refusals_render_closed_en_ru_messages_and_resize_safely() {
    use omavless_control_protocol::{PrivatePreviewRefusal as Refusal, error_response};

    let cases = [
        (Some(Refusal::Input), "tui.restore_preview_input"),
        (Some(Refusal::Busy), "tui.restore_preview_busy"),
        (Some(Refusal::Conflict), "tui.restore_preview_conflict"),
        (Some(Refusal::Restarting), "tui.restore_preview_restarting"),
        (Some(Refusal::Recovery), "tui.restore_preview_recovery"),
        (Some(Refusal::Unavailable), "tui.restore_preview_capability"),
        (
            Some(Refusal::ArchiveSourceUnavailable),
            "tui.restore_preview_archive_source",
        ),
        (
            Some(Refusal::ArchiveUnreadable),
            "tui.restore_preview_archive_unreadable",
        ),
        (
            Some(Refusal::ReentryRequired),
            "tui.restore_preview_reentry",
        ),
        (None, "tui.restore_preview_transport"),
        (None, "tui.restore_preview_unavailable"),
    ];
    for locale in [Locale::En, Locale::Ru] {
        for (refusal, key) in cases {
            let (mut app, now) = open(locale);
            fill(&mut app, now, "/private/synthetic.ovb");
            assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
            let request = app.take_restore_request().unwrap();
            let response = if let Some(reason) = refusal {
                let mut wire =
                    error_response("test-preview", 7, reason.code(), false, reason.details())
                        .unwrap();
                // Render just the locally owned meaning, even if a decoded
                // message includes an ordinary public string from the peer.
                wire["error"]["message"] = "raw fixture diagnostic".into();
                Ok(wire)
            } else if key == "tui.restore_preview_transport" {
                Err(ReadError::Unavailable)
            } else {
                Err(ReadError::Invalid)
            };
            app.finish_restore(request.settle(response));
            for (width, height) in [(100, 30), (70, 24), (69, 24), (70, 23)] {
                let text = render(&app, now, width, height);
                let text = joined(&text);
                assert!(
                    !text.contains("synthetic-only-secret")
                        && !text.contains("rawfixturediagnostic")
                );
                let supported = width >= 70 && height >= 24;
                assert_eq!(
                    text.contains(&joined(locale.text(key))),
                    supported,
                    "{key} at {width}x{height}"
                );
                if !supported {
                    assert!(text.contains(&joined(locale.text("tui.action_resize"))));
                }
                assert_eq!(
                    text.contains(&joined("systemctl --user restart omavless-runtime.service")),
                    supported && refusal == Some(Refusal::ReentryRequired)
                );
            }
            assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
            assert!(app.take_restore_request().is_none());
        }
    }
}

#[test]
fn preview_restart_advice_is_visible_only_for_the_current_verified_header() {
    use omavless_control_protocol::PrivatePreviewRefusal::ReentryRequired;
    const COMMAND: &str = "systemctl --user restart omavless-runtime.service";
    for locale in [Locale::En, Locale::Ru] {
        for changed in [
            "instance",
            "revision",
            "unavailable",
            "connected",
            "late",
            "reply-revision",
        ] {
            let (mut app, now) = open(locale);
            fill(&mut app, now, "/private/synthetic.ovb");
            assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
            let request = app.take_restore_request().unwrap();
            let reply_revision = if changed == "reply-revision" { 8 } else { 7 };
            let reply = request.settle(Ok(json!({
                "ok":false,"revision":reply_revision,
                "error":{"code":"capability_unavailable","retryable":false,
                    "details":{"previewReason":"reentry_required"}}
            })));
            let accept_drift = |app: &mut App| {
                if changed == "unavailable" {
                    app.accept(Err(ReadError::Unavailable), now);
                    return;
                }
                let mut next = app.snapshot.as_ref().unwrap().clone();
                match changed {
                    "revision" => next.revision += 1,
                    "connected" => {
                        next.metadata.desired.connected = true;
                        next.metadata.last_known_actual = omavless_tui::model::Actual::Connected;
                    }
                    _ => next.metadata.instance_id = "fresh-daemon".into(),
                }
                app.accept(Ok(next), now);
            };
            if changed == "late" {
                accept_drift(&mut app);
                app.finish_restore(reply);
            } else {
                app.finish_restore(reply);
                if changed != "reply-revision" {
                    assert_eq!(
                        app.restore.as_ref().unwrap().state(),
                        State::PreviewRefused(ReentryRequired)
                    );
                    let text = render(&app, now, 70, 24);
                    assert!(joined(&text).contains(&joined(COMMAND)));
                    assert!(!text.contains("synthetic-only-secret"));
                    accept_drift(&mut app);
                }
            }
            assert_eq!(
                app.restore.as_ref().unwrap().state(),
                State::Changed,
                "{changed}"
            );
            assert!(!joined(&render(&app, now, 70, 24)).contains(&joined(COMMAND)));
            assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
            assert!(app.take_restore_request().is_none());
        }
    }

    let (mut app, now) = open(Locale::En);
    fill(&mut app, now, "/private/synthetic.ovb");
    preview(&mut app, now);
    assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
    let request = app.take_restore_request().unwrap();
    app.finish_restore(request.settle(Err(ReadError::Unavailable)));
    app.accept(Err(ReadError::Unavailable), now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Unknown);
    assert!(app.restore.as_ref().unwrap().unresolved());
    assert!(!render(&app, now, 70, 24).contains(COMMAND));
}

#[test]
fn absent_selector_capability_connected_and_narrow_never_send() {
    let now = Instant::now();
    let mut app = App::new(Locale::En);
    sample(&mut app, now);
    press(&mut app, KeyCode::Char(','), now);
    press(&mut app, KeyCode::Char('R'), now);
    assert!(!app.restore_open);
    app.snapshot.as_mut().unwrap().capabilities.private_restore = true;
    app.restore_enabled = true;
    app.snapshot.as_mut().unwrap().metadata.desired.connected = true;
    press(&mut app, KeyCode::Char('R'), now);
    assert!(!app.restore_open);
    app.restore_enabled = true;
    app.snapshot.as_mut().unwrap().metadata.desired.connected = false;
    app.snapshot.as_mut().unwrap().capabilities.private_restore = false;
    press(&mut app, KeyCode::Char('R'), now);
    assert!(!app.restore_open);
    let (mut app, now) = open(Locale::En);
    fill(&mut app, now, "/private/public-fixture.ovb");
    app.viewport_ready = false;
    assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
    assert!(app.take_restore_request().is_none());
    let text = render(&app, now, 50, 14);
    assert!(!text.contains("synthetic-only-secret"));
    assert!(joined(&text).contains(&joined(Locale::En.text("tui.action_resize"))));
}

#[test]
fn restore_capability_needs_both_exact_methods_not_one_or_other_backup() {
    use omavless_tui::inspection::Capabilities;
    for methods in [
        vec![],
        vec![json!("backup.preview")],
        vec![json!("backup.restore_previewed")],
        vec![json!("backup.create"), json!("backup.restore")],
    ] {
        assert!(!Capabilities::parse(&methods).private_restore);
    }
    assert!(
        Capabilities::parse(&[json!("backup.preview"), json!("backup.restore_previewed")])
            .private_restore
    );
}
#[test]
fn bilingual_form_confirmation_full_target_warning_and_one_submit() {
    for locale in [Locale::En, Locale::Ru] {
        let (mut app, now) = open(locale);
        fill(&mut app, now, "/private/public-fixture.ovb");
        let text = render(&app, now, 70, 24);
        assert!(text.contains("********"));
        assert!(!text.contains("synthetic-only-secret"));
        preview(&mut app, now);
        let text = render(&app, now, 70, 24);
        for key in [
            "tui.restore_replace",
            "tui.restore_confirm",
            "tui.restore_return",
            "tui.restore_preview_data",
        ] {
            assert!(joined(&text).contains(&joined(locale.text(key))), "{key}");
        }
        assert!(text.contains("/private/public-fixture.ovb"));
        assert!(!text.contains("synthetic-only-secret"));
        assert!(!text.contains(&"a".repeat(64)));
        assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
        assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
        let r = app.take_restore_request().unwrap();
        assert_eq!(r.params()["expectedCiphertextDigest"], "a".repeat(64));
        assert!(app.take_restore_request().is_none());
    }
}
#[test]
fn cancelled_confirm_and_changed_preview_context_never_replace() {
    let (mut app, now) = open(Locale::En);
    fill(&mut app, now, "/private/public-fixture.ovb");
    preview(&mut app, now);
    press(&mut app, KeyCode::Esc, now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Cancelled);
    assert!(app.restore.as_ref().unwrap().archive().is_empty());
    assert!(app.take_restore_request().is_none());
    let (mut app, now) = open(Locale::Ru);
    fill(&mut app, now, "/private/public-fixture.ovb");
    preview(&mut app, now);
    app.snapshot.as_mut().unwrap().revision += 1;
    press(&mut app, KeyCode::Enter, now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Changed);
    assert!(app.take_restore_request().is_none());
}
#[test]
fn hidden_submitted_unknown_blocks_backup_mutations_and_full_quit_without_new_id() {
    let (mut app, now) = open(Locale::En);
    fill(&mut app, now, "/private/public-fixture.ovb");
    preview(&mut app, now);
    press(&mut app, KeyCode::Enter, now);
    let r = app.take_restore_request().unwrap();
    let id = r.params()["operationId"].clone();
    press(&mut app, KeyCode::Esc, now);
    assert!(!app.restore_open);
    for key in ['b', 'c', 'd', 'Q', 'a', 'u'] {
        assert_eq!(press(&mut app, KeyCode::Char(key), now), Action::None);
    }
    assert!(app.take_backup_request().is_none());
    assert!(app.pending.is_none() && app.confirmation.is_none());
    press(&mut app, KeyCode::Char('R'), now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Submitted);
    app.finish_restore(r.settle(Err(ReadError::Unavailable)));
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Unknown);
    press(&mut app, KeyCode::Esc, now);
    press(&mut app, KeyCode::Char('R'), now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Unknown);
    assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
    assert!(app.take_restore_request().is_none());
    assert!(id.as_str().is_some());
}
#[test]
fn unavailable_snapshot_while_pending_does_not_discard_original_success() {
    let (mut app, now) = open(Locale::En);
    fill(&mut app, now, "/private/public-fixture.ovb");
    preview(&mut app, now);
    press(&mut app, KeyCode::Enter, now);
    let r = app.take_restore_request().unwrap();
    app.accept(Err(ReadError::Unavailable), now);
    press(&mut app, KeyCode::Enter, now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Submitted);
    app.finish_restore(r.settle(Ok(json!({"ok":true,"revision":8,"result":{"completed":true,"replayed":false,"scope":"privatePair"}}))));
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Completed);
}
#[test]
fn known_other_parsed_header_permanently_rejects_late_positive() {
    let (mut app, now) = open(Locale::En);
    fill(&mut app, now, "/private/public-fixture.ovb");
    preview(&mut app, now);
    press(&mut app, KeyCode::Enter, now);
    let r = app.take_restore_request().unwrap();
    let other = load_page(
        &mut |read| {
            let mut v = response(read);
            if matches!(read, Read::Hello | Read::Snapshot | Read::Observation) {
                v["result"]["instanceId"] = "known-other-daemon".into();
            }
            Ok(v)
        },
        Page::Settings,
    )
    .unwrap();
    app.accept(Ok(other), now); // NO intervening key, refresh or tick
    app.finish_restore(r.settle(Ok(json!({"ok":true,"revision":8,"result":{"completed":true,"replayed":false,"scope":"privatePair"}}))));
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Unknown);
}

#[test]
fn cancel_preview_then_reentry_waits_for_exact_original_without_spawning_another() {
    let (mut app, now) = open(Locale::En);
    fill(&mut app, now, "/private/public-fixture.ovb");
    assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
    let original = app.take_restore_request().unwrap();
    press(&mut app, KeyCode::Esc, now);
    assert!(!app.restore_open);
    for key in ['b', 'c', 'Q'] {
        assert_eq!(press(&mut app, KeyCode::Char(key), now), Action::None);
    }
    press(&mut app, KeyCode::Char('R'), now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Cancelled);
    assert_eq!(press(&mut app, KeyCode::Enter, now), Action::None);
    assert!(app.take_restore_request().is_none());
    assert!(app.take_backup_request().is_none());
    app.finish_restore(original.settle(Ok(json!({"ok":true,"revision":7,"result":{"profiles":3,"subscriptions":1,"scope":"privatePair","ciphertextDigest":"a".repeat(64)}}))));
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Cancelled);
    assert!(app.restore.as_ref().unwrap().counts().is_none());
    press(&mut app, KeyCode::Esc, now);
    press(&mut app, KeyCode::Char('R'), now);
    assert_eq!(app.restore.as_ref().unwrap().state(), State::Editing);
}
#[test]
fn backup_unresolved_blocks_restore_and_original_backup_only_selector_keeps_layout() {
    let (mut app, now) = open(Locale::En);
    press(&mut app, KeyCode::Esc, now);
    press(&mut app, KeyCode::Char('b'), now);
    assert!(app.backup_open);
    fill(&mut app, now, "/private/public-backup.ovb");
    press(&mut app, KeyCode::Tab, now);
    for ch in "synthetic-only-secret".chars() {
        press(&mut app, KeyCode::Char(ch), now);
    }
    press(&mut app, KeyCode::Enter, now);
    press(&mut app, KeyCode::Enter, now);
    assert!(app.take_backup_request().is_some());
    press(&mut app, KeyCode::Esc, now);
    press(&mut app, KeyCode::Char('R'), now);
    assert!(!app.restore_open);
    let mut app = App::new(Locale::En);
    app.backup_enabled = true;
    sample(&mut app, now);
    press(&mut app, KeyCode::Char(','), now);
    let text = render(&app, now, 100, 32);
    assert!(!text.contains("EXPERIMENTAL:"));
    assert!(text.contains(Locale::En.text("tui.backup_entry")));
}

#[test]
fn global_backup_aliases_cannot_bypass_cancelled_pending_or_unknown_restore() {
    for key in [
        KeyCode::F(2),
        KeyCode::Char('b'),
        KeyCode::Char('B'),
        KeyCode::Char('и'),
        KeyCode::Char('И'),
    ] {
        for phase in 0..3 {
            let (mut app, now) = open(Locale::En);
            fill(&mut app, now, "/private/public-fixture.ovb");
            let expected = if phase == 0 {
                assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
                let _original = app.take_restore_request().unwrap();
                press(&mut app, KeyCode::Esc, now);
                State::Cancelled // Original worker fence still retained.
            } else {
                preview(&mut app, now);
                assert_eq!(press(&mut app, KeyCode::Enter, now), Action::SubmitRestore);
                let original = app.take_restore_request().unwrap();
                if phase == 2 {
                    app.finish_restore(original.settle(Err(ReadError::Unavailable)));
                }
                press(&mut app, KeyCode::Esc, now);
                if phase == 1 {
                    State::Submitted
                } else {
                    State::Unknown
                }
            };
            assert_eq!(press(&mut app, key, now), Action::None);
            assert!(
                !app.backup_open,
                "Backup alias must not steal a Restore workspace"
            );
            assert!(app.backup.is_none());
            assert!(app.take_backup_request().is_none());
            assert!(app.take_restore_request().is_none());
            assert_eq!(app.restore.as_ref().unwrap().state(), expected);
            press(&mut app, KeyCode::Char('R'), now);
            assert!(app.restore_open);
            assert_eq!(app.restore.as_ref().unwrap().state(), expected);
        }
    }
}

#[test]
fn backup_alias_letters_in_restore_fields_are_input_not_navigation() {
    for locale in [Locale::En, Locale::Ru] {
        let (mut app, now) = open(locale);
        for ch in "/private/bBиИ.ovb".chars() {
            assert_eq!(press(&mut app, KeyCode::Char(ch), now), Action::None);
        }
        assert_eq!(app.restore.as_ref().unwrap().archive(), "/private/bBиИ.ovb");
        press(&mut app, KeyCode::Tab, now);
        for ch in "bBиИ-synthetic-secret".chars() {
            assert_eq!(press(&mut app, KeyCode::Char(ch), now), Action::None);
        }
        assert_eq!(press(&mut app, KeyCode::F(2), now), Action::None);
        assert!(app.restore_open && !app.backup_open);
        let text = render(&app, now, 70, 24);
        assert!(text.contains("********"));
        assert!(!text.contains("bBиИ-synthetic-secret"));
        assert!(app.take_backup_request().is_none());
        assert!(app.take_restore_request().is_none());
    }
}

#[test]
fn maximum_path_and_primary_footer_keys_are_visible_at_70x24_in_both_locales() {
    let path = format!("/private/{}.ovb", "x".repeat(147));
    assert_eq!(path.len(), 160);
    for locale in [Locale::En, Locale::Ru] {
        let (mut app, now) = open(locale);
        fill(&mut app, now, &path);
        preview(&mut app, now);
        let text = render(&app, now, 70, 24);
        assert!(joined(&text).contains(&path));
        for key in [
            "tui.restore_replace",
            "tui.restore_off",
            "tui.restore_confirm",
            "tui.restore_return",
        ] {
            assert!(joined(&text).contains(&joined(locale.text(key))), "{key}");
        }
        press(&mut app, KeyCode::Esc, now);
        let text = render(&app, now, 70, 24);
        assert!(joined(&text).contains(&joined(locale.text("tui.settings_restore_keys"))));
        press(&mut app, KeyCode::End, now);
        view::clamp_scroll(&mut app, 70, 24, now);
        let text = render(&app, now, 70, 24);
        assert!(joined(&text).contains(&joined(locale.text("tui.restore_entry"))));
    }
}
