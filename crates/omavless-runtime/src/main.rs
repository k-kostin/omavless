// SPDX-License-Identifier: MIT

use nix::unistd::Uid;
use omavless_runtime::desired::{DesiredPaths, read_desired};
use omavless_runtime::production_observation::current_cutover_preflight;
use omavless_runtime::profile_mutation_protocol::MAX_PROFILE_NAME_INPUT_BYTES;
use omavless_runtime::semantic_cli::{
    MAX_SUBSCRIPTION_STDIN_BYTES, parse_semantic_import_preview, parse_semantic_mutation,
    parse_semantic_read,
};
use omavless_runtime::store_preflight::current_store_preflight;
use omavless_runtime::{
    RuntimeError, RuntimePaths, RuntimeServer, call, call_semantic_lifecycle,
    is_semantic_lifecycle_method,
};
use serde_json::json;
use signal_hook::consts::signal::{SIGINT, SIGTERM};
use signal_hook::flag;
use std::env;
use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

const USAGE: &str = "Usage: omavless COMMAND\n\nCommands:\n  daemon\n  hello\n  status\n  capabilities\n  connect PROFILE_ID [rule|global|direct]\n  disconnect\n  mode rule|global|direct\n  profile list\n  profile rename PROFILE_ID       read the new name from stdin\n  profile favorite PROFILE_ID on|off\n  profile delete PROFILE_ID\n  subscription list\n  subscription edit-input SUBSCRIPTION_ID\n  subscription add                read name + URL lines from stdin\n  subscription update SUBSCRIPTION_ID\n                                  read name + URL lines from stdin\n  subscription delete SUBSCRIPTION_ID\n  subscription refresh SUBSCRIPTION_ID\n  subscription refresh-all INSTANCE_ID OPERATION_ID [REVISION]\n  operation get INSTANCE_ID OPERATION_ID\n  operation cancel INSTANCE_ID OPERATION_ID\n  preflight\n  store-preflight\n  cutover-preflight";

fn read_semantic_input(maximum_bytes: usize) -> Result<String, String> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take((maximum_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "OmaVLESS semantic command input could not be read".to_owned())?;
    if bytes.len() > maximum_bytes {
        return Err("OmaVLESS semantic command input is too large".to_owned());
    }
    String::from_utf8(bytes).map_err(|_| "OmaVLESS semantic command input is invalid".to_owned())
}

enum CliError {
    #[cfg(feature = "tui")]
    Terminal(&'static str),
    Message(String),
    DaemonStartup(RuntimeError),
    DesktopCancelled,
    ActionOutcomeUnknown,
    SemanticOutcomeUnknown,
    PreservationOutcomeUnknown,
    ActionNotAdmitted,
    QuitAdmissionBusy,
    LoginSkip,
    LoginFailure(String),
}

fn semantic_lifecycle_error(error: RuntimeError) -> CliError {
    match error {
        RuntimeError::Protocol | RuntimeError::Io => CliError::SemanticOutcomeUnknown,
        _ => CliError::Message(error.to_string()),
    }
}

impl From<String> for CliError {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for CliError {
    fn from(message: &str) -> Self {
        Self::Message(message.to_owned())
    }
}

#[cfg(feature = "tui")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrivatePairTui {
    Backup,
    Restore,
}

#[cfg(feature = "tui")]
fn private_pair_tui_entry(arguments: &[std::ffi::OsString]) -> Option<PrivatePairTui> {
    if !cfg!(feature = "t4-manager-actor-service") {
        return None;
    }
    if omavless_runtime::product_scope::backup_only() {
        return (arguments == ["tui"]).then_some(PrivatePairTui::Backup);
    }
    // The selected development build exposes its supported client features
    // through ordinary Open app. Stable/default builds lack this feature.
    if arguments == ["tui"] || arguments == ["tui", "--developer-private-restore"] {
        return Some(PrivatePairTui::Restore);
    }
    if arguments == ["tui", "--developer-private-backup"] {
        return Some(PrivatePairTui::Backup);
    }
    None
}

#[cfg(all(feature = "tui", any(feature = "t4-manager-actor-service", test)))]
fn consumer_recovery_tui_entry(arguments: &[std::ffi::OsString]) -> bool {
    arguments == ["tui"] && private_pair_tui_entry(arguments) == Some(PrivatePairTui::Restore)
}

#[cfg(feature = "tui")]
fn tui_client_tools() -> Result<omavless_tui::ClientTools, CliError> {
    let paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
    Ok(omavless_tui::ClientTools {
        import: Some(tui_import_adapter()?),
        statistics: Some(Box::new(
            move |request: omavless_tui::statistics::Request| {
                let result = call(&paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable);
                request.settle(result)
            },
        )),
    })
}

#[cfg(feature = "tui")]
fn tui_import_adapter() -> Result<omavless_tui::ImportAdapter, CliError> {
    let paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
    Ok(Box::new(move |request| {
        tui_import_entry::dispatch(request, |method, params| {
            if method == "plugin.action" {
                omavless_runtime::call_plugin_action(&paths, params)
            } else {
                call(&paths, method, params)
            }
            .map_err(|_| omavless_tui::model::ReadError::Unavailable)
        })
    }))
}

#[cfg(feature = "tui")]
mod tui_import_entry;

fn selected_set_reply_loss_entry(arguments: &[std::ffi::OsString]) -> bool {
    cfg!(all(feature = "tui", feature = "product-image-witness"))
        && !omavless_runtime::product_scope::backup_only()
        && arguments
            == [
                "tui",
                "--developer-conditional-close",
                "--selected-set",
                "--discard-first-confirm-reply",
            ]
}

#[cfg(feature = "acceptance-connection-close")]
fn close_acceptance_entry(
    arguments: &[std::ffi::OsString],
) -> Option<omavless_runtime::close_acceptance::Scenario> {
    use omavless_runtime::close_acceptance::Scenario;
    if omavless_runtime::product_scope::backup_only() {
        return None;
    }
    if arguments
        == [
            "daemon",
            "--product-image-witness",
            "--acceptance-close-before-attempt",
        ]
    {
        Some(Scenario::BeforeAttempt)
    } else if arguments
        == [
            "daemon",
            "--product-image-witness",
            "--acceptance-close-final-proof",
        ]
    {
        Some(Scenario::FinalProof)
    } else if arguments
        == [
            "daemon",
            "--product-image-witness",
            "--acceptance-close-between-members",
        ]
    {
        Some(Scenario::BetweenMembers)
    } else {
        None
    }
}

fn run() -> Result<(), CliError> {
    let arguments: Vec<_> = env::args_os().skip(1).collect();
    if arguments.iter().any(|a| {
        a.to_str()
            .is_some_and(|s| s.starts_with("--acceptance-close-"))
    }) {
        #[cfg(feature = "acceptance-connection-close")]
        if close_acceptance_entry(&arguments).is_none() {
            return Err("Close acceptance selector refused".into());
        }
        #[cfg(not(feature = "acceptance-connection-close"))]
        return Err("Close acceptance selector is unavailable".into());
    }
    if arguments
        .iter()
        .any(|argument| argument == "--discard-first-confirm-reply")
        && !selected_set_reply_loss_entry(&arguments)
    {
        return Err("Reply-loss cut requires the explicit Product selected-set workspace".into());
    }
    if omavless_runtime::product_scope::cli_disabled(&arguments) {
        return Err(if omavless_runtime::product_scope::backup_only() {
            "Restore/development selectors are unavailable in this Backup-only build".into()
        } else {
            "OmaVLESS development selectors are unavailable in this build".into()
        });
    }
    if arguments == ["app", "can-start"] {
        if !omavless_runtime::runtime_relaunch::can_start() {
            return Err("OmaVLESS runtime start is unavailable".into());
        }
        println!("available");
        return Ok(());
    }
    if arguments == ["app", "start"] {
        omavless_runtime::runtime_relaunch::start()
            .map_err(|e| CliError::Message(e.to_string()))?;
        println!("ready");
        return Ok(());
    }
    #[cfg(feature = "t4-manager-actor-service")]
    if arguments
        .first()
        .is_some_and(|argument| argument == "backup")
    {
        if omavless_runtime::private_pair_api::preview_arguments_admitted(&arguments) {
            if std::io::IsTerminal::is_terminal(&io::stdin()) {
                return Err("private_pair_private_stdin_required".into());
            }
            let output = omavless_runtime::private_pair_api::preview_from_private_input(
                &arguments,
                io::stdin().lock(),
            )
            .map_err(CliError::from)?;
            println!("{output}");
            return Ok(());
        }
        if !omavless_runtime::private_pair_api::arguments_admitted(&arguments) {
            return Err("private_pair_arguments_refused".into());
        }
        if std::io::IsTerminal::is_terminal(&io::stdin()) {
            return Err("private_pair_private_stdin_required".into());
        }
        let marker =
            omavless_runtime::private_pair_api::from_private_input(&arguments, io::stdin().lock())
                .map_err(CliError::from)?;
        println!("{marker}");
        return Ok(());
    }
    #[cfg(feature = "t4-manager-actor-service")]
    if arguments
        .first()
        .is_some_and(|argument| argument == "developer")
    {
        if !omavless_runtime::developer_current_restore::arguments_admitted(&arguments) {
            return Err("developer_current_restore_arguments_refused".into());
        }
        if std::io::IsTerminal::is_terminal(&io::stdin()) {
            return Err("developer_current_restore_private_stdin_required".into());
        }
        let marker = omavless_runtime::developer_current_restore::from_private_input(
            &arguments,
            io::stdin().lock(),
        )
        .map_err(CliError::from)?;
        println!("{marker}");
        return Ok(());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "restore")
    {
        #[cfg(feature = "t4-manager-actor-service")]
        if omavless_runtime::restore_old_cli::arguments_admitted(&arguments) {
            if std::io::IsTerminal::is_terminal(&io::stdin()) {
                return Err("Restore recovery requires bounded private JSON on stdin".into());
            }
            omavless_runtime::restore_old_cli::recover_selected_from_private_input(
                &arguments,
                io::stdin().lock(),
            )
            .map_err(|error| CliError::Message(error.to_string()))?;
            println!("Recovery completed; ordinary runtime verified disconnected.");
            return Ok(());
        }
        if !omavless_runtime::restore_abort_cli::arguments_admitted(&arguments) {
            return Err(
                "Usage: omavless restore abort --confirm-rollback (private JSON on stdin)".into(),
            );
        }
        omavless_runtime::restore_abort_cli::abort_from_private_input(io::stdin().lock())
            .map_err(|error| CliError::Message(error.to_string()))?;
        println!("OLD restored; recovery fence remains. Normal startup is still blocked.");
        return Ok(());
    }
    #[cfg(feature = "tui")]
    if arguments == ["tui", "--available"] {
        println!("omavless.tui.v1");
        return Ok(());
    }
    #[cfg(all(feature = "tui", feature = "product-image-witness"))]
    if selected_set_reply_loss_entry(&arguments) {
        let paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        let (mut cut, report) =
            omavless_runtime::selected_set_reply_loss::FirstConfirmReplyLoss::arm();
        let result = omavless_tui::developer_close::run_selected_set(move |request| {
            cut.call(&paths, request.method(), request.params())
                .map_err(|_| omavless_tui::model::ReadError::Unavailable)
        });
        // run_selected_set has returned and its terminal guard has dropped.
        // Only this closed diagnostic is emitted; no operation or target data.
        let _ = writeln!(io::stderr(), "{}", report.diagnostic());
        return result.map_err(CliError::Terminal);
    }
    #[cfg(all(feature = "tui", feature = "product-image-witness"))]
    if arguments == ["tui", "--developer-conditional-close", "--selected-set"] {
        let paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        return omavless_tui::developer_close::run_selected_set(move |request| {
            call(&paths, request.method(), request.params())
                .map_err(|_| omavless_tui::model::ReadError::Unavailable)
        })
        .map_err(CliError::Terminal);
    }
    #[cfg(all(feature = "tui", feature = "developer-conditional-close"))]
    if arguments == ["tui", "--developer-conditional-close"] {
        let paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        return omavless_tui::developer_close::run(move |request| {
            call(&paths, request.method(), request.params())
                .map_err(|_| omavless_tui::model::ReadError::Unavailable)
        })
        .map_err(CliError::Terminal);
    }
    #[cfg(all(feature = "tui", feature = "t4-manager-actor-service"))]
    if let Some(selection) = private_pair_tui_entry(&arguments) {
        let uid = nix::unistd::Uid::current();
        if uid.is_root() || uid != nix::unistd::Uid::effective() {
            return Err("Private Backup/Restore requires an ordinary user".into());
        }
        let paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        let action_paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        let job_paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        let backup_paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        if selection == PrivatePairTui::Restore {
            let restore_paths =
                RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
            let mut recovery = omavless_runtime::restore_recovery_preview::Consumer::default();
            return omavless_tui::run_full_private_restore(
                move |request| {
                    call(&paths, request.method(), request.params())
                        .map_err(|_| omavless_tui::model::ReadError::Unavailable)
                },
                move |request| {
                    omavless_runtime::call_plugin_action(&action_paths, request.params())
                        .map_err(|_| omavless_tui::model::ReadError::Unavailable)
                },
                move |request| {
                    call(&job_paths, request.method(), request.params())
                        .map_err(|_| omavless_tui::model::ReadError::Unavailable)
                },
                move |request| {
                    omavless_runtime::private_pair_api::create_for_tui(&backup_paths, request)
                },
                move |request| {
                    if request.is_recovery() {
                        recovery.execute(request)
                    } else {
                        omavless_runtime::private_pair_api::restore_for_tui(&restore_paths, request)
                    }
                },
                tui_client_tools()?,
                consumer_recovery_tui_entry(&arguments),
            )
            .map_err(CliError::Terminal);
        }
        return omavless_tui::run_full_private_backup(
            move |request| {
                call(&paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)
            },
            move |request| {
                omavless_runtime::call_plugin_action(&action_paths, request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)
            },
            move |request| {
                call(&job_paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)
            },
            move |request| {
                omavless_runtime::private_pair_api::create_for_tui(&backup_paths, request)
            },
            tui_client_tools()?,
        )
        .map_err(CliError::Terminal);
    }
    #[cfg(feature = "tui")]
    if arguments == ["tui"] && private_pair_tui_entry(&arguments).is_none() {
        let paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        let action_paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        let job_paths = RuntimePaths::current().map_err(|_| "Runtime location unavailable")?;
        return omavless_tui::run_full(
            move |request| {
                call(&paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)
            },
            move |request| {
                omavless_runtime::call_plugin_action(&action_paths, request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)
            },
            move |request| {
                call(&job_paths, request.method(), request.params())
                    .map_err(|_| omavless_tui::model::ReadError::Unavailable)
            },
            tui_client_tools()?,
        )
        .map_err(CliError::Terminal);
    }
    if arguments
        .first()
        .is_some_and(|arg| arg == "login-condition" || arg == "login-prepare")
    {
        if arguments.len() != 1 {
            return Err(CliError::LoginFailure(
                "Invalid OmaVLESS login command".to_owned(),
            ));
        }
        if arguments[0] == "login-condition" {
            return match omavless_runtime::login_activation::condition() {
                Ok(true) => Ok(()),
                Ok(false) => Err(CliError::LoginSkip),
                Err(error) => Err(CliError::LoginFailure(error.to_string())),
            };
        }
        return omavless_runtime::login_activation::prepare()
            .map_err(|error| CliError::LoginFailure(error.to_string()));
    }
    if arguments == ["-h"] || arguments == ["--help"] {
        #[cfg(feature = "tui")]
        println!("  tui                             terminal controls; close leaves VPN unchanged");
        #[cfg(all(feature = "tui", feature = "developer-conditional-close"))]
        println!(
            "  tui --developer-conditional-close  opt-in development workspace; not product pair adoption"
        );
        #[cfg(all(feature = "tui", feature = "product-image-witness"))]
        println!(
            "  tui --developer-conditional-close --selected-set  explicit Product set workspace"
        );
        #[cfg(all(feature = "tui", feature = "product-image-witness"))]
        if !omavless_runtime::product_scope::backup_only() {
            println!(
                "      --discard-first-confirm-reply  opt-in one-shot development response-loss cut"
            );
        }
        println!(
            "{USAGE}\n  import preview                  read private input from stdin; private UI output"
        );
        if omavless_runtime::product_scope::restore_enabled() {
            println!(
                "  restore abort --confirm-rollback\n                                  read private recovery input from stdin; keeps fence"
            );
        }
        if omavless_runtime::product_scope::backup_only() {
            println!(
                "  backup create --confirm-private-export  read private backup input from stdin"
            );
        }
        println!("  profile import                  read confirmed name + profile link from stdin");
        println!("  profile export PROFILE_ID qr|file  explicit private credential output");
        println!("  profile details PROFILE_ID  explicit private endpoint metadata");
        println!("  profile edit-input PROFILE_ID    explicit private editor input");
        println!(
            "  subscription usage SUBSCRIPTION_ID  explicit private provider information; one GET"
        );
        println!("  routing rules                    private custom-rule editor list");
        println!("  plugin snapshot                  private UI metadata; not live health");
        println!("  runtime observation              fresh local facts; not VPN connectivity");
        println!("  doctor                           bounded local facts; network not tested");
        println!("  runtime traffic                  owned TUN counters, or unavailable");
        println!("  plugin target                    read committed launcher target only");
        println!(
            "  cutover activate                 explicit disconnected native ownership transition"
        );
        println!(
            "  dns-pair status|prepare-template|select\n                                  inspect or opt in to the reviewed pair while stopped"
        );
        println!("  plugin connect INSTANCE REVISION OPERATION PROFILE rule|global|direct");
        println!("  plugin disconnect INSTANCE REVISION OPERATION [CONNECT_OPERATION]");
        println!(
            "  plugin quit INSTANCE REVISION OPERATION  confirmed full exit; disables runtime and Omarchy plugin"
        );
        println!(
            "  plugin onboarding-complete INSTANCE REVISION OPERATION  save completion only; no host setup or login activation"
        );
        println!("  plugin mode INSTANCE REVISION OPERATION rule|global|direct");
        println!("  plugin profile-rename INSTANCE REVISION OPERATION   stdin: ID newline NAME");
        println!("  plugin profile-favorite INSTANCE REVISION OPERATION stdin: ID newline on|off");
        println!("  plugin profile-delete INSTANCE REVISION OPERATION   stdin: ID");
        println!(
            "  plugin routing-preset INSTANCE REVISION OPERATION   stdin: PRESET newline on|off (keep mode)"
        );
        println!(
            "  plugin custom-rule-add INSTANCE REVISION OPERATION  stdin: KIND newline ACTION newline VALUE"
        );
        println!("  plugin custom-rule-delete INSTANCE REVISION OPERATION stdin: ID");
        println!(
            "  plugin subscription-add INSTANCE REVISION OPERATION    stdin: NAME newline URL"
        );
        println!(
            "  plugin subscription-update INSTANCE REVISION OPERATION stdin: ID newline NAME newline URL"
        );
        println!(
            "  plugin subscription-delete|subscription-refresh INSTANCE REVISION OPERATION stdin: ID"
        );
        println!(
            "    replacement/subscription actions: exit 74 means not submitted; exit 73 means outcome unknown"
        );
        println!("  plugin profile-import INSTANCE REVISION OPERATION   stdin: NAME newline INPUT");
        println!(
            "  plugin profile-replace INSTANCE REVISION OPERATION  stdin: ID newline NAME newline INPUT"
        );
        println!("  diagnostics summary|rules|providers  bounded live controller diagnostics");
        println!(
            "  diagnostics setup                safe TUN setup log hints; no automatic repair"
        );
        println!("  runtime test                      explicit current-route HTTPS/IP observation");
        println!("  diagnostics export               shareable bounded native support report");
        println!("  routing preset PRESET [keep-mode]  adopt a bundled routing policy");
        println!("  routing rule-add KIND ACTION     read private rule value from stdin");
        println!("  routing rule-delete RULE_ID       remove one custom rule");
        println!("  routing refresh-providers INSTANCE_ID OPERATION_ID [REVISION]");
        println!(
            "  subscription refresh-selected INSTANCE_ID OPERATION_ID SUBSCRIPTION_ID REVISION"
        );
        println!("  subscription schedule SUBSCRIPTION_ID");
        println!("  subscription schedule SUBSCRIPTION_ID off|daily OPERATION_ID REVISION");
        println!("    poll/cancel the same handle; transport loss or restart must not resubmit");
        println!("  routing check                    read private domain/IP query from stdin");
        println!(
            "  runtime ping                     read one ASCII DNS/IP target from stdin; TUN-bound ICMP"
        );
        println!("  onboarding complete              mark first-use setup complete");
        println!(
            "  setup initialize                 create initial private config only; no activation"
        );
        #[cfg(feature = "developer-upgrade082")]
        println!(
            "  setup upgrade082-vm              attended QEMU VM UPDATE only; DNS is separate"
        );
        #[cfg(feature = "setup-upgrade082")]
        println!(
            "  setup upgrade082                 first migration; stdin delivery metadata, tty consent"
        );
        #[cfg(feature = "setup-upgrade082")]
        println!(
            "  setup update-pair                stopped published predecessor or exact target; stdin metadata, tty consent"
        );
        println!(
            "  store-compatibility              read-only native store check and recovery guidance"
        );
        println!(
            "  store-preserve-original          save exact original bytes; unencrypted consent + new private destination via stdin"
        );
        println!(
            "    stdin JSON object: destination (absolute new private file), confirmUnencrypted: true"
        );
        println!(
            "  profile replace PROFILE_ID      read confirmed name + replacement link from stdin"
        );
        println!(
            "  desktop capabilities|core-readiness|clipboard-read|clipboard-copy|pick-import|pick-report-export|pick-profile-export|file-read|edit|qr|qr-data-uri|export-file|cleanup"
        );
        println!(
            "                                  explicit private client-only helpers; input through stdin"
        );
        return Ok(());
    }
    if arguments.first().is_some_and(|arg| arg == "dns-pair") {
        let outcome = match arguments.as_slice() {
            [_, command] if command == "status" => {
                omavless_runtime::managed_selection::status_current()
            }
            [_, command] if command == "select" => {
                omavless_runtime::managed_selection::select_current()
            }
            [_, command] if command == "prepare-template" => {
                omavless_runtime::managed_selection::prepare_template_current()
            }
            _ => return Err("Invalid DNS pair command".into()),
        }
        .map_err(|error| error.to_string())?;
        println!("{outcome}");
        return Ok(());
    }
    if arguments.first().is_some_and(|arg| arg == "plugin")
        && arguments.get(1).is_some_and(|arg| arg == "target")
    {
        if arguments.len() != 2 {
            return Err("Invalid plugin target command".into());
        }
        let target = omavless_runtime::frontend_bridge::current_plugin_target()
            .map_err(|error| error.to_string())?;
        println!(
            "{}",
            match target {
                omavless_runtime::cutover_transaction::BridgeTarget::Legacy => "legacy",
                omavless_runtime::cutover_transaction::BridgeTarget::Rust => "rust",
            }
        );
        return Ok(());
    }
    if arguments.first().is_some_and(|arg| arg == "desktop") {
        use omavless_runtime::desktop_helpers::{
            self, DesktopHelpers, MAX_PATH_BYTES, MAX_TEXT_BYTES,
        };
        if arguments.len() != 2 {
            return Err("Invalid desktop helper command".into());
        }
        let helpers = DesktopHelpers::current();
        let output = match arguments[1].to_str() {
            Some("capabilities") => {
                println!("{}", helpers.capabilities());
                return Ok(());
            }
            Some("core-readiness") => {
                println!("{}", helpers.core_readiness().map_err(|e| e.to_string())?);
                return Ok(());
            }
            Some("clipboard-read") => helpers.clipboard_read(),
            Some("cleanup") => {
                let directory =
                    desktop_helpers::current_desktop_runtime().map_err(|e| e.to_string())?;
                let removed = desktop_helpers::cleanup(&directory).map_err(|e| e.to_string())?;
                println!("{}", json!({"removed": removed}));
                return Ok(());
            }
            Some("pick-import") => helpers.pick_import(),
            Some("pick-report-export" | "pick-profile-export") => {
                let locale = read_semantic_input(8)?;
                let kind = if arguments[1] == "pick-report-export" {
                    desktop_helpers::ExportKind::Report
                } else {
                    desktop_helpers::ExportKind::Profile
                };
                helpers.pick_export(kind, locale.trim_end_matches('\n'))
            }
            Some("file-read") => {
                let path = read_semantic_input(MAX_PATH_BYTES + 1)?;
                desktop_helpers::read_import_file(path.trim_end_matches('\n').as_bytes())
            }
            Some("clipboard-copy" | "edit" | "qr" | "qr-data-uri") => {
                let input = read_semantic_input(MAX_TEXT_BYTES)?;
                match arguments[1].to_str() {
                    Some("clipboard-copy") => helpers
                        .clipboard_copy(input.as_bytes())
                        .map(|()| Vec::new()),
                    Some("qr") => helpers.qr_png(input.as_bytes()),
                    Some("qr-data-uri") => helpers
                        .qr_data_uri(input.as_bytes())
                        .map(String::into_bytes),
                    _ => {
                        let directory = desktop_helpers::current_desktop_runtime()
                            .map_err(|e| e.to_string())?;
                        helpers.edit(input.as_bytes(), &directory)
                    }
                }
            }
            Some("export-file") => {
                let input = read_semantic_input(MAX_PATH_BYTES + 1 + MAX_TEXT_BYTES)?;
                let (path, content) = input
                    .split_once('\n')
                    .ok_or("Invalid desktop helper input")?;
                desktop_helpers::export_file(path.as_bytes(), content.as_bytes())
                    .map(|()| Vec::new())
            }
            _ => return Err("Invalid desktop helper command".into()),
        }
        .map_err(|e| match e {
            desktop_helpers::Error::Cancelled => CliError::DesktopCancelled,
            _ => CliError::Message(e.to_string()),
        })?;
        io::stdout()
            .lock()
            .write_all(&output)
            .map_err(|_| "Desktop helper output failed".to_string())?;
        return Ok(());
    }
    if arguments == ["preflight"] {
        let paths = DesiredPaths::current().map_err(|error| error.to_string())?;
        let state =
            read_desired(&paths, Uid::current().as_raw()).map_err(|error| error.to_string())?;
        println!(
            "{}",
            serde_json::to_string(&json!({
                "schemaVersion": state.schema_version,
                "generation": state.generation,
                "connected": state.connected,
                "profilePresent": !state.profile_id.is_empty(),
                "mode": state.mode,
            }))
            .map_err(|_| "Output failed")?
        );
        return Ok(());
    }
    if arguments == ["store-preflight"] {
        let result = current_store_preflight().map_err(|error| error.to_string())?;
        let projection = result.projection;
        println!(
            "{}",
            serde_json::to_string(&json!({
                "version": projection.version,
                "profileCount": projection.profile_count,
                "subscriptionCount": projection.subscription_count,
                "protocolCounts": {
                    "vless": projection.vless_count,
                    "trojan": projection.trojan_count,
                    "hysteria2": projection.hysteria2_count,
                    "tuic": projection.tuic_count,
                    "wireguard": projection.wireguard_count,
                    "amneziawg": projection.amneziawg_count,
                },
                "activePresent": projection.active_present,
                "lastPresent": projection.last_present,
                "routingPreset": projection.routing_preset,
                "customRuleCount": projection.custom_rule_count,
                "startupConfigured": projection.startup_configured,
                "onboardingComplete": projection.onboarding_complete,
                "configReady": result.config_ready,
            }))
            .map_err(|_| "Output failed")?
        );
        return Ok(());
    }
    if arguments.first().is_some_and(|arg| arg == "setup") {
        #[cfg(feature = "setup-upgrade082")]
        if arguments.len() == 3 && arguments[1] == "prepare-pair-root" {
            let result = omavless_runtime::setup_upgrade082::prepare_pair_root(&arguments[2])
                .map_err(|error| error.to_string())?;
            println!("{result}");
            return Ok(());
        }
        #[cfg(feature = "developer-upgrade082")]
        if arguments == ["setup", "upgrade082-vm"] {
            let result = omavless_runtime::setup_upgrade082::run_development_update()
                .map_err(|error| error.to_string())?;
            println!("{result}");
            return Ok(());
        }
        #[cfg(feature = "setup-upgrade082")]
        if arguments == ["setup", "upgrade082"] {
            let result = omavless_runtime::setup_upgrade082::run_delivery_update()
                .map_err(|error| error.to_string())?;
            println!("{result}");
            return Ok(());
        }
        #[cfg(feature = "setup-upgrade082")]
        if arguments == ["setup", "update-pair"] {
            let result = omavless_runtime::setup_upgrade082::run_pair_update()
                .map_err(|error| error.to_string())?;
            println!("{result}");
            return Ok(());
        }
        if arguments != ["setup", "initialize"] {
            return Err("Invalid native setup command".into());
        }
        let result =
            omavless_runtime::fresh_setup::prepare_current().map_err(|error| error.to_string())?;
        println!(
            "{}",
            json!({"schemaVersion":1,"outcome":"prepared",
            "createdFiles":result.created_files,"ownershipActivated":false,
            "startupEnabled":false,"onboardingComplete":false})
        );
        return Ok(());
    }
    if arguments == ["store-preserve-original"] {
        use omavless_runtime::store_preservation::{
            MAX_INPUT_BYTES, PreservationError, preserve_current_original,
        };
        if std::io::IsTerminal::is_terminal(&io::stdin()) {
            return Err("Original preservation requires non-terminal stdin".into());
        }
        let input = read_semantic_input(MAX_INPUT_BYTES)?;
        preserve_current_original(&input).map_err(|error| match error {
            PreservationError::Unknown => CliError::PreservationOutcomeUnknown,
            _ => CliError::Message(error.to_string()),
        })?;
        writeln!(
            io::stdout(),
            "{}",
            json!({"schemaVersion":1,"outcome":"preserved","unencrypted":true})
        )
        .map_err(|_| CliError::PreservationOutcomeUnknown)?;
        return Ok(());
    }
    if arguments == ["store-compatibility"] {
        let result = omavless_runtime::store_preflight::current_store_compatibility()
            .map_err(|error| error.to_string())?;
        println!("{}", result.public_json());
        return Ok(());
    }
    if arguments == ["cutover-preflight"] {
        let result = current_cutover_preflight().map_err(|error| error.to_string())?;
        println!(
            "{}",
            serde_json::to_string(&result.public_json()).map_err(|_| "Output failed")?
        );
        return Ok(());
    }
    if arguments
        .first()
        .is_some_and(|argument| argument == "cutover")
    {
        if !omavless_runtime::cutover_activation::is_activation(&arguments) {
            return Err("Invalid cutover command".into());
        }
        let outcome = omavless_runtime::cutover_activation::activate()
            .map_err(|error| match error {
                omavless_runtime::cutover_transaction::CutoverTransactionError::PreconditionsFailed =>
                    "Ownership cutover preconditions are not satisfied; require the matching installed package, disconnected legacy state, disabled startup and compatible private store. Run cutover-preflight and store-compatibility; do not edit ownership markers.".to_owned(),
                _ => error.to_string(),
            })?;
        println!(
            "{}",
            json!({"version": 1, "outcome": "rust_committed", "generation": outcome.marker.generation()})
        );
        return Ok(());
    }
    if arguments.first().is_some_and(|arg| arg == "plugin")
        && arguments.get(1).is_some_and(|arg| arg == "watch-removal")
    {
        if arguments.len() != 2 {
            return Err("Invalid OmaVLESS removal watcher command".into());
        }
        let stopped = omavless_runtime::full_quit::removal::run()
            .map_err(|message| CliError::Message(message.into()))?;
        println!("{}", json!({"schemaVersion":1,"runtimeStopped":stopped}));
        return Ok(());
    }
    if arguments.first().is_some_and(|arg| arg == "plugin")
        && arguments.get(1).is_some_and(|arg| arg == "quit")
    {
        let [_, _, instance, revision, operation] = arguments.as_slice() else {
            return Err("Invalid OmaVLESS quit command".into());
        };
        let instance = instance.to_str().ok_or("Invalid OmaVLESS quit command")?;
        let operation = operation.to_str().ok_or("Invalid OmaVLESS quit command")?;
        let revision = revision
            .to_str()
            .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or("Invalid OmaVLESS quit command")?;
        use omavless_runtime::full_quit::{self, FullQuitError};
        full_quit::run(instance, revision, operation).map_err(|error| match error {
            FullQuitError::AdmissionBusy => CliError::QuitAdmissionBusy,
            FullQuitError::RequestOutcomeUnknown => CliError::SemanticOutcomeUnknown,
            _ => CliError::Message(error.to_string()),
        })?;
        println!(
            "{}",
            json!({"schemaVersion":1,"shutdown":true,"pluginDisabled":true})
        );
        return Ok(());
    }
    let explicit_admission = arguments.first().is_some_and(|arg| arg == "plugin")
        && arguments
            .get(1)
            .and_then(|arg| arg.to_str())
            .is_some_and(|arg| {
                (arg == "disconnect" && arguments.len() > 5)
                    || matches!(
                        arg,
                        "profile-replace"
                            | "onboarding-complete"
                            | "subscription-add"
                            | "subscription-update"
                            | "subscription-delete"
                            | "subscription-refresh"
                            | "routing-preset"
                            | "custom-rule-add"
                            | "custom-rule-delete"
                    )
            });
    // This classification is valid only before dispatch. After entering the
    // socket client, transport errors remain outcome-unknown. Other actions
    // retain their existing exit-code contract.
    let admission_error = |message: String| {
        if explicit_admission {
            CliError::ActionNotAdmitted
        } else {
            CliError::Message(message)
        }
    };
    let paths = RuntimePaths::current().map_err(|error| admission_error(error.to_string()))?;
    #[cfg(feature = "acceptance-connection-close")]
    if let Some(cut) = close_acceptance_entry(&arguments) {
        let stop = Arc::new(AtomicBool::new(false));
        flag::register(SIGINT, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        flag::register(SIGTERM, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        return RuntimeServer::bind_current_product_close_acceptance(paths, cut)
            .and_then(|server| server.serve_until(&stop))
            .map_err(|error| CliError::Message(error.to_string()));
    }
    #[cfg(feature = "product-image-witness")]
    if arguments == ["daemon", "--product-image-witness"] {
        let stop = Arc::new(AtomicBool::new(false));
        flag::register(SIGINT, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        flag::register(SIGTERM, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        return RuntimeServer::bind_current_product_image(paths)
            .and_then(|server| server.serve_until(&stop))
            .map_err(|error| CliError::Message(error.to_string()));
    }
    #[cfg(feature = "developer-image-witness")]
    if arguments == ["daemon", "--developer-image-witness"] {
        let stop = Arc::new(AtomicBool::new(false));
        flag::register(SIGINT, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        flag::register(SIGTERM, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        return RuntimeServer::bind_current_development_image(paths)
            .and_then(|server| server.serve_until(&stop))
            .map_err(|error| CliError::Message(error.to_string()));
    }
    if arguments == ["daemon"] {
        let stop = Arc::new(AtomicBool::new(false));
        flag::register(SIGINT, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        flag::register(SIGTERM, Arc::clone(&stop)).map_err(|_| "Signal setup failed")?;
        let server = RuntimeServer::bind_current(paths).map_err(CliError::DaemonStartup)?;
        return server
            .serve_until(&stop)
            .map_err(|error| CliError::Message(error.to_string()));
    }
    if arguments == ["doctor"] {
        let response =
            call(&paths, "runtime.observation", json!({})).map_err(|error| error.to_string())?;
        let report = omavless_runtime::doctor::project(&response)?;
        println!("{report}");
        return Ok(());
    }
    let (method, params) = if arguments == ["hello"] {
        ("system.hello", json!({"versions": [1]}))
    } else if arguments == ["status"] {
        ("status.get", json!({}))
    } else if arguments == ["capabilities"] {
        ("capabilities.get", json!({}))
    } else if arguments == ["runtime", "ping"] {
        let input = read_semantic_input(omavless_runtime::tun_ping::MAX_INPUT)?;
        omavless_runtime::semantic_cli::parse_semantic_ping(&arguments, &input)
            .map_err(|error| error.to_string())?
            .into_parts()
    } else if arguments == ["routing", "check"] {
        let input = read_semantic_input(omavless_domain::routing::MAX_CUSTOM_RULE_VALUE_BYTES)?;
        omavless_runtime::semantic_cli::parse_semantic_route_check(&arguments, &input)
            .map_err(|error| error.to_string())?
            .into_parts()
    } else if arguments == ["import", "preview"] {
        let input =
            read_semantic_input(omavless_runtime::import_read_protocol::MAX_IMPORT_STDIN_BYTES)?;
        parse_semantic_import_preview(&arguments, Some(&input))
            .map_err(|error| error.to_string())?
            .into_parts()
    } else if arguments == ["profile", "import"] {
        let input =
            read_semantic_input(omavless_runtime::semantic_cli::MAX_PROFILE_IMPORT_STDIN_BYTES)?;
        omavless_runtime::semantic_cli::parse_semantic_profile_import(&arguments, Some(&input))
            .map_err(|error| error.to_string())?
            .into_parts()
    } else if arguments.len() == 3 && arguments[0] == "profile" && arguments[1] == "replace" {
        let input =
            read_semantic_input(omavless_runtime::semantic_cli::MAX_PROFILE_IMPORT_STDIN_BYTES)?;
        omavless_runtime::semantic_cli::parse_semantic_profile_replace(&arguments, Some(&input))
            .map_err(|error| error.to_string())?
            .into_parts()
    } else if let Some(params) = omavless_runtime::plugin_action::cli_params(
        &arguments,
        omavless_runtime::plugin_action::cli_input_limit(&arguments)
            .map(read_semantic_input)
            .transpose()
            .map_err(admission_error)?
            .as_deref(),
    )
    .map_err(|error| admission_error(error.to_string()))?
    {
        ("plugin.action", params)
    } else {
        match parse_semantic_read(&arguments).map_err(|error| error.to_string())? {
            Some(request) => request.into_parts(),
            None => {
                let input_limit = if arguments.len() == 3
                    && arguments[0] == "profile"
                    && arguments[1] == "rename"
                {
                    Some(MAX_PROFILE_NAME_INPUT_BYTES)
                } else if (arguments.len() == 2
                    && arguments[0] == "subscription"
                    && arguments[1] == "add")
                    || (arguments.len() == 3
                        && arguments[0] == "subscription"
                        && arguments[1] == "update")
                {
                    Some(MAX_SUBSCRIPTION_STDIN_BYTES)
                } else if arguments.len() == 4
                    && arguments[0] == "routing"
                    && arguments[1] == "rule-add"
                {
                    Some(omavless_domain::routing::MAX_CUSTOM_RULE_VALUE_BYTES)
                } else {
                    None
                };
                let private_input = input_limit.map(read_semantic_input).transpose()?;
                parse_semantic_mutation(&arguments, private_input.as_deref())
                    .map_err(|error| error.to_string())?
                    .into_parts()
            }
        }
    };
    let response = if method == "plugin.action" {
        omavless_runtime::call_plugin_action(&paths, params)
            .map_err(|_| CliError::ActionOutcomeUnknown)?
    } else if is_semantic_lifecycle_method(method) {
        call_semantic_lifecycle(&paths, method, params).map_err(semantic_lifecycle_error)?
    } else if method == "subscriptions.schedule.configure" {
        let response = call(&paths, method, params.clone()).map_err(|error| match error {
            RuntimeError::Io | RuntimeError::Protocol => CliError::ActionOutcomeUnknown,
            _ => CliError::Message(error.to_string()),
        })?;
        if response["ok"] == true
            && !omavless_runtime::semantic_cli::schedule_configure_response_matches(
                &params, &response,
            )
        {
            return Err(CliError::ActionOutcomeUnknown);
        }
        response
    } else if method == "subscriptions.refresh_selected" {
        let response = call(&paths, method, params.clone()).map_err(|error| match error {
            RuntimeError::Io | RuntimeError::Protocol => CliError::ActionOutcomeUnknown,
            _ => CliError::Message(error.to_string()),
        })?;
        if response["ok"] == true
            && !omavless_runtime::long_operation_protocol::selected_refresh_start_response_matches(
                &params, &response,
            )
        {
            return Err(CliError::ActionOutcomeUnknown);
        }
        response
    } else {
        call(&paths, method, params).map_err(|error| error.to_string())?
    };
    println!(
        "{}",
        serde_json::to_string(&response).map_err(|_| "Output failed")?
    );
    if response["ok"] == true {
        Ok(())
    } else {
        Err("OmaVLESS runtime rejected the request".into())
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        #[cfg(feature = "tui")]
        Err(CliError::Terminal(message)) => {
            // The terminal may have been physically closed, including stderr.
            let _ = writeln!(io::stderr(), "{message}");
            ExitCode::from(2)
        }
        Err(CliError::DesktopCancelled) => ExitCode::from(3),
        Err(CliError::LoginSkip) => ExitCode::from(1),
        Err(CliError::LoginFailure(message)) => {
            // ExecCondition treats 1..254 as a skip, not a failed prerequisite.
            // Only a proven non-native ownership phase may take that path.
            eprintln!("{message}");
            ExitCode::from(255)
        }
        Err(CliError::ActionOutcomeUnknown) => {
            eprintln!(
                "OmaVLESS action outcome is unknown; retain the original operation for reconciliation"
            );
            ExitCode::from(73)
        }
        Err(CliError::SemanticOutcomeUnknown) => {
            eprintln!("OmaVLESS action outcome is unknown; inspect status before another action");
            ExitCode::from(73)
        }
        Err(CliError::PreservationOutcomeUnknown) => {
            let _ = writeln!(
                io::stderr(),
                "{}",
                omavless_runtime::store_preservation::PreservationError::Unknown
            );
            ExitCode::from(73)
        }
        Err(CliError::ActionNotAdmitted) => {
            eprintln!("OmaVLESS action was not submitted; review the input before retrying");
            ExitCode::from(74)
        }
        Err(CliError::QuitAdmissionBusy) => {
            eprintln!(
                "{}",
                omavless_runtime::full_quit::FullQuitError::AdmissionBusy
            );
            ExitCode::from(75)
        }
        Err(CliError::DaemonStartup(error)) => {
            eprintln!("{error}");
            ExitCode::from(error.daemon_start_exit_status())
        }
        Err(CliError::Message(message)) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reply_loss_selector_requires_exact_product_selected_set_entry() {
        let args = |parts: &[&str]| {
            parts
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            selected_set_reply_loss_entry(&args(&[
                "tui",
                "--developer-conditional-close",
                "--selected-set",
                "--discard-first-confirm-reply",
            ])),
            cfg!(all(feature = "tui", feature = "product-image-witness"))
                && !omavless_runtime::product_scope::backup_only()
        );
        for parts in [
            &["tui"][..],
            &["tui", "--developer-conditional-close", "--selected-set"],
            &[
                "tui",
                "--developer-conditional-close",
                "--discard-first-confirm-reply",
            ],
            &["tui", "--selected-set", "--discard-first-confirm-reply"],
            &["daemon", "--discard-first-confirm-reply"],
            &["--discard-first-confirm-reply"],
            &[
                "tui",
                "--discard-first-confirm-reply",
                "--developer-conditional-close",
                "--selected-set",
            ],
            &[
                "tui",
                "--developer-conditional-close",
                "--selected-set",
                "--discard-first-confirm-reply",
                "extra",
            ],
            &[
                "tui",
                "--developer-conditional-close",
                "--selected-set",
                "--discard-first-confirm-reply",
                "--discard-first-confirm-reply",
            ],
        ] {
            assert!(!selected_set_reply_loss_entry(&args(parts)));
        }
    }

    #[cfg(feature = "tui")]
    #[test]
    fn normal_tui_uses_the_selected_build_not_a_hidden_user_selector() {
        let args = |parts: &[&str]| {
            parts
                .iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            consumer_recovery_tui_entry(&args(&["tui"])),
            cfg!(all(
                feature = "t4-manager-actor-service",
                not(feature = "product-private-backup")
            ))
        );
        for parts in [
            &["tui", "--developer-private-restore"][..],
            &["tui", "--developer-private-backup"],
            &["tui", "--available"],
            &["tui", "extra"],
            &["daemon"],
        ] {
            assert!(!consumer_recovery_tui_entry(&args(parts)));
        }
        #[cfg(all(
            feature = "t4-manager-actor-service",
            not(feature = "product-private-backup")
        ))]
        {
            assert_eq!(
                private_pair_tui_entry(&args(&["tui"])),
                Some(PrivatePairTui::Restore)
            );
            assert_eq!(
                private_pair_tui_entry(&args(&["tui", "--developer-private-backup"])),
                Some(PrivatePairTui::Backup)
            );
            assert_eq!(
                private_pair_tui_entry(&args(&["tui", "--developer-private-restore"])),
                Some(PrivatePairTui::Restore)
            );
        }
        #[cfg(feature = "product-private-backup")]
        {
            assert_eq!(
                private_pair_tui_entry(&args(&["tui"])),
                Some(PrivatePairTui::Backup)
            );
            for selector in ["--developer-private-backup", "--developer-private-restore"] {
                assert_eq!(private_pair_tui_entry(&args(&["tui", selector])), None);
            }
        }
        #[cfg(not(feature = "t4-manager-actor-service"))]
        for parts in [
            &["tui"][..],
            &["tui", "--developer-private-backup"],
            &["tui", "--developer-private-restore"],
        ] {
            assert_eq!(private_pair_tui_entry(&args(parts)), None);
        }
        for parts in [
            &["tui", "--available"][..],
            &["tui", "--developer-private-restore", "extra"],
            &["daemon"],
            &["status"],
        ] {
            assert_eq!(private_pair_tui_entry(&args(parts)), None);
        }
    }

    #[test]
    fn semantic_lifecycle_transport_error_requires_status_reconciliation() {
        assert!(matches!(
            semantic_lifecycle_error(RuntimeError::Protocol),
            CliError::SemanticOutcomeUnknown
        ));
        assert!(matches!(
            semantic_lifecycle_error(RuntimeError::Io),
            CliError::SemanticOutcomeUnknown
        ));
        assert!(matches!(
            semantic_lifecycle_error(RuntimeError::SocketUnavailable),
            CliError::Message(_)
        ));
        assert!(matches!(
            semantic_lifecycle_error(RuntimeError::PermissionDenied),
            CliError::Message(_)
        ));
    }
}

#[cfg(all(test, feature = "acceptance-connection-close"))]
mod close_acceptance_selector_tests {
    use super::*;
    #[test]
    fn close_acceptance_selector_requires_exact_product_daemon_and_excludes_backup() {
        use omavless_runtime::close_acceptance::Scenario;
        for (flag, cut) in [
            ("--acceptance-close-before-attempt", Scenario::BeforeAttempt),
            ("--acceptance-close-final-proof", Scenario::FinalProof),
            (
                "--acceptance-close-between-members",
                Scenario::BetweenMembers,
            ),
        ] {
            let args = ["daemon", "--product-image-witness", flag].map(std::ffi::OsString::from);
            assert_eq!(
                close_acceptance_entry(&args),
                (!omavless_runtime::product_scope::backup_only()).then_some(cut)
            );
            for wrong in [
                vec!["daemon", flag],
                vec!["tui", "--product-image-witness", flag],
                vec!["daemon", flag, "--product-image-witness"],
                vec!["daemon", "--product-image-witness", flag, flag],
            ] {
                assert!(
                    close_acceptance_entry(
                        &wrong
                            .into_iter()
                            .map(std::ffi::OsString::from)
                            .collect::<Vec<_>>()
                    )
                    .is_none()
                );
            }
        }
    }
}
