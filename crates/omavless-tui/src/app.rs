// SPDX-License-Identifier: MIT
use crate::{
    actions::{self, Command, Kind, Outcome, Request},
    activity::{Activity, Event},
    i18n::Locale,
    model::{Actual, Mode, ReadError, Snapshot, Status},
};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

pub const FRESH_FOR: Duration = Duration::from_secs(6);

#[cfg(feature = "private-backup")]
fn backup_navigation_key(code: KeyCode) -> bool {
    matches!(code, KeyCode::F(2) | KeyCode::Char('b' | 'B' | 'и' | 'И'))
}

pub struct App {
    pub import_summary: Option<omavless_domain::subscription_feed::ImportSummary>,
    pub import_reasons: Option<omavless_domain::subscription_feed::ImportReasons>,
    pub import_enabled: bool,
    pub import_open: bool,
    pub import: Option<crate::private_import::Workspace>,
    pub(crate) import_request: Option<crate::private_import::Request>,
    pub(crate) import_serial: u64,
    #[cfg(feature = "private-backup")]
    pub restore_enabled: bool,
    #[cfg(feature = "private-backup")]
    pub recovery_enabled: bool,
    #[cfg(feature = "private-backup")]
    pub restore: Option<crate::private_restore::Workspace>,
    #[cfg(feature = "private-backup")]
    pub restore_open: bool,
    #[cfg(feature = "private-backup")]
    restore_request: Option<crate::private_restore::Request>,
    #[cfg(feature = "private-backup")]
    pub backup_enabled: bool,
    #[cfg(feature = "private-backup")]
    pub backup: Option<crate::private_backup::Workspace>,
    #[cfg(feature = "private-backup")]
    pub backup_open: bool,
    #[cfg(feature = "private-backup")]
    pub(crate) backup_request: Option<crate::private_backup::Request>,
    pub jobs_enabled: bool,
    pub job: Option<crate::job_ui::Session>,
    pub settings: crate::settings::Settings,
    pub activity: Activity,
    pub palette: crate::theme::Palette,
    pub page: crate::inspection::Page,
    pub traffic_rates: Option<(u64, u64)>,
    pub traffic_history: crate::traffic_history::History,
    pub inspection_scroll: u16,
    pub snapshot: Option<Snapshot>,
    /// The page whose optional details were actually sampled. A previous
    /// page's fresh header is not evidence that this page's data is unavailable.
    pub(crate) snapshot_page: Option<crate::inspection::Page>,
    pub sampled_at: Option<Instant>,
    pub error: Option<ReadError>,
    pub selected: Option<String>,
    pub selected_subscription: Option<String>,
    pub subscription_selection_moved: bool,
    pub usage_request: Option<crate::subscription_usage::Request>,
    pub statistics_enabled: bool,
    pub statistics_pending: Option<crate::statistics::Request>,
    pub statistics_unknown: bool,
    pub statistics_error: &'static str,
    statistics_queued: Option<crate::statistics::Request>,
    statistics_minimum_sample: Option<Instant>,
    statistics_ack_after: Option<Instant>,
    pub usage_result: Option<crate::subscription_usage::Status>,
    usage_context: Option<crate::subscription_usage::Request>,
    /// Latest attempt per subscription in this window, not persisted/provider history.
    pub subscription_attempts: std::collections::BTreeMap<String, &'static str>,
    pub query: String,
    /// Local filter for the currently visible bounded rules/providers snapshot.
    pub operator_query: String,
    /// Display preference only; never stores row identities or close handles.
    pub connection_order: crate::connection_browsing::Order,
    /// Window-local type filter, independent of search and runtime state.
    pub connection_network: crate::connection_browsing::NetworkFilter,
    /// Categorical projection only; never proof of whole-system routing.
    pub connection_route: crate::connection_browsing::RouteFilter,
    /// UI-private and discarded when leaving the route-check page.
    pub route_query: String,
    pub route_editing: bool,
    pub route_request: Option<crate::route_inspection::Request>,
    pub route_result: Option<crate::route_inspection::Status>,
    /// Time of the explicit route read, independent of routine status polling.
    pub route_checked_at: Option<Instant>,
    route_context: Option<crate::route_inspection::Request>,
    pub favorites_only: bool,
    pub searching: bool,
    pub help: bool,
    pub locale: Locale,
    pub(crate) accepted: Option<(String, u64)>,
    pub actions_enabled: bool,
    pub viewport_ready: bool,
    pub confirmation: Option<Confirmation>,
    pub pending: Option<Request>,
    pub running: bool,
    pub unknown: bool,
    pub notice: &'static str,
    pub(crate) minimum_sample: Option<Instant>,
}
pub enum Confirmation {
    Job(crate::job_ui::Intent),
    Statistics(crate::statistics::Review),
    CancelJob,
    New(Command),
    Retry,
    Acknowledge { instance: String, revision: u64 },
}
#[derive(PartialEq, Eq, Debug)]
pub enum Action {
    SubmitImport,
    SubmitStatistics,
    #[cfg(feature = "private-backup")]
    SubmitRestore,
    #[cfg(feature = "private-backup")]
    SubmitBackup,
    StartJob,
    PollJob,
    CancelJob,
    None,
    Refresh,
    Close,
    Submit,
}

/// Current presentation of existing admission facts, never runtime authority.
#[cfg(feature = "private-backup")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreReadiness {
    Ready,
    Disabled,
    Resize,
    Unresolved,
    Busy,
    Stale,
    CapabilityMissing,
    Transition,
    Recovery,
    DisconnectFirst,
    Unverified,
}

#[cfg(feature = "private-backup")]
impl RestoreReadiness {
    pub fn key(self) -> &'static str {
        match self {
            Self::Ready => "tui.restore_entry",
            Self::Disabled => "tui.restore_unavailable",
            Self::Resize => "tui.restore_resize",
            Self::Unresolved => "tui.restore_unresolved",
            Self::Busy => "tui.restore_wait",
            Self::Stale => "tui.restore_fresh_required",
            Self::CapabilityMissing => "tui.restore_capability_missing",
            Self::Transition => "tui.restore_transition",
            Self::Recovery => "tui.restore_recovery",
            Self::DisconnectFirst => "tui.restore_disconnect_first",
            Self::Unverified => "tui.restore_state_unverified",
        }
    }
}

impl App {
    /// Discard a completed page read after navigation/selection moved. In
    /// particular, a late private Connections reply must not re-enter the
    /// snapshot after leaving that page.
    pub fn accept_for(
        &mut self,
        page: crate::inspection::Page,
        selected: Option<&str>,
        result: Result<Snapshot, ReadError>,
        started: Instant,
    ) -> bool {
        if self.page != page || self.selected.as_deref() != selected {
            return false;
        }
        self.accept(result, started);
        true
    }

    fn leave_private_connections(&mut self, next: crate::inspection::Page) {
        if next != crate::inspection::Page::Subscriptions {
            self.clear_usage();
        }
        if self.page != next {
            self.snapshot_page = None;
        }
        if self.page == crate::inspection::Page::Connections
            && next != crate::inspection::Page::Connections
            && let Some(snapshot) = &mut self.snapshot
        {
            snapshot.connection_rows = None;
        }
        if self.page == crate::inspection::Page::RouteCheck
            && next != crate::inspection::Page::RouteCheck
        {
            self.route_query.clear();
            self.route_editing = false;
            self.route_request = None;
            self.route_result = None;
            self.route_checked_at = None;
            self.route_context = None;
        }
    }
    pub fn new(locale: Locale) -> Self {
        Self {
            import_enabled: false,
            import_open: false,
            import: None,
            import_request: None,
            import_serial: 0,
            #[cfg(feature = "private-backup")]
            restore_enabled: false,
            #[cfg(feature = "private-backup")]
            recovery_enabled: false,
            #[cfg(feature = "private-backup")]
            restore: None,
            #[cfg(feature = "private-backup")]
            restore_open: false,
            #[cfg(feature = "private-backup")]
            restore_request: None,
            #[cfg(feature = "private-backup")]
            backup_enabled: false,
            #[cfg(feature = "private-backup")]
            backup: None,
            #[cfg(feature = "private-backup")]
            backup_open: false,
            #[cfg(feature = "private-backup")]
            backup_request: None,
            jobs_enabled: false,
            job: None,
            settings: crate::settings::Settings::new(locale),
            activity: Activity::default(),
            palette: crate::theme::Palette::default(),
            page: crate::inspection::Page::Profiles,
            traffic_rates: None,
            traffic_history: crate::traffic_history::History::default(),
            inspection_scroll: 0,
            snapshot: None,
            snapshot_page: None,
            sampled_at: None,
            error: None,
            selected: None,
            selected_subscription: None,
            subscription_selection_moved: false,
            usage_request: None,
            statistics_enabled: false,
            statistics_pending: None,
            statistics_unknown: false,
            statistics_error: "",
            statistics_queued: None,
            statistics_minimum_sample: None,
            statistics_ack_after: None,
            usage_result: None,
            usage_context: None,
            subscription_attempts: std::collections::BTreeMap::new(),
            query: String::new(),
            operator_query: String::new(),
            connection_order: crate::connection_browsing::Order::default(),
            connection_network: crate::connection_browsing::NetworkFilter::default(),
            connection_route: crate::connection_browsing::RouteFilter::default(),
            route_query: String::new(),
            route_editing: false,
            route_request: None,
            route_result: None,
            route_checked_at: None,
            route_context: None,
            favorites_only: false,
            searching: false,
            help: false,
            locale,
            accepted: None,
            actions_enabled: false,
            viewport_ready: true,
            confirmation: None,
            pending: None,
            running: false,
            unknown: false,
            notice: "",
            import_summary: None,
            import_reasons: None,
            minimum_sample: None,
        }
    }
    pub fn accept(&mut self, mut result: Result<Snapshot, ReadError>, started: Instant) {
        // A pre-command read cannot certify a post-command outcome.
        if self.minimum_sample.is_some_and(|minimum| started < minimum) {
            return;
        }
        if let (Some((instance, revision)), Ok(next)) = (&self.accepted, &result)
            && *instance == next.metadata.instance_id
            && next.revision < *revision
        {
            result = Err(ReadError::Changed);
        }
        match result {
            Ok(mut next) => {
                if self
                    .statistics_minimum_sample
                    .is_some_and(|minimum| started < minimum)
                {
                    next.statistics = None;
                } else if next.statistics.is_some() {
                    self.statistics_minimum_sample = None;
                    if self
                        .statistics_ack_after
                        .is_some_and(|after| started >= after)
                    {
                        self.statistics_unknown = false;
                        self.statistics_error = "";
                        self.statistics_ack_after = None;
                    }
                }
                if let Some(Confirmation::Statistics(review)) = &self.confirmation
                    && !review.matches(&next)
                {
                    self.confirmation = None;
                    self.statistics_error = "error.conflict";
                }
                if self
                    .accepted
                    .as_ref()
                    .is_some_and(|(id, _)| *id != next.metadata.instance_id)
                {
                    self.activity.record(Event::RuntimeChanged, started);
                }
                if self
                    .snapshot
                    .as_ref()
                    .is_none_or(|old| old.status() != next.status())
                {
                    self.activity
                        .record(Event::Observed(next.status()), started);
                }
                if self
                    .snapshot
                    .as_ref()
                    .is_none_or(|old| old.metadata.desired.mode != next.metadata.desired.mode)
                {
                    self.activity
                        .record(Event::ModeObserved(next.metadata.desired.mode), started);
                }
                self.traffic_rates = self
                    .snapshot
                    .as_ref()
                    .filter(|old| {
                        self.fresh(started)
                            && old.metadata.instance_id == next.metadata.instance_id
                            && old.revision == next.revision
                    })
                    .and_then(|old| next.traffic.as_ref()?.rates(old.traffic.as_ref()?));
                self.traffic_history.observe(self.traffic_rates, started);
                let changed = self
                    .accepted
                    .as_ref()
                    .is_none_or(|(id, _)| *id != next.metadata.instance_id);
                if changed {
                    self.selected_subscription = None;
                    self.subscription_attempts.clear();
                    self.import_summary = None;
                    self.import_reasons = None;
                }
                if self.accepted.as_ref().is_some_and(|(id, revision)| {
                    *id != next.metadata.instance_id || *revision != next.revision
                }) {
                    self.route_result = None;
                    self.clear_usage();
                    self.route_checked_at = None;
                }
                if self
                    .selected_subscription
                    .as_ref()
                    .is_some_and(|id| !next.metadata.subscriptions.iter().any(|s| s.id == *id))
                {
                    self.selected_subscription = None;
                }
                self.subscription_attempts
                    .retain(|id, _| next.metadata.subscriptions.iter().any(|s| s.id == *id));
                if changed
                    || self
                        .selected
                        .as_ref()
                        .is_some_and(|id| !next.metadata.profiles.iter().any(|p| p.id == *id))
                {
                    self.selected = None;
                }
                self.accepted = Some((next.metadata.instance_id.clone(), next.revision));
                self.snapshot = Some(next);
                self.snapshot_page = Some(self.page);
                if self.selected.as_ref().is_some_and(|id| {
                    !self.visible().iter().any(|i| {
                        self.snapshot
                            .as_ref()
                            .is_some_and(|s| s.metadata.profiles[*i].id == *id)
                    })
                }) {
                    self.selected = None;
                }
                self.sampled_at = Some(started);
                self.error = None;
                if self.notice == "tui.action_applied" {
                    self.notice = "tui.action_complete";
                }
            }
            Err(error) => {
                self.import_summary = None;
                self.import_reasons = None;
                if self.error != Some(error) {
                    self.activity.record(Event::ReadFailed(error), started);
                }
                self.traffic_rates = None;
                self.traffic_history.clear();
                self.route_result = None;
                self.clear_usage();
                self.route_checked_at = None;
                self.snapshot = None;
                self.snapshot_page = None;
                self.sampled_at = None;
                self.selected = None;
                self.selected_subscription = None;
                self.error = Some(error);
            }
        }
        #[cfg(feature = "private-backup")]
        {
            use crate::private_restore::State;
            use omavless_control_protocol::PrivatePreviewRefusal;

            if self.restore.as_ref().is_some_and(|restore| {
                restore.state() == State::PreviewRefused(PrivatePreviewRefusal::ReentryRequired)
            }) {
                self.refresh_restore_context(started);
            } else {
                self.refresh_restore_advice(started);
            }
        }
    }
    pub(crate) fn expire_private_connections(&mut self, now: Instant) {
        if !self.fresh(now)
            && let Some(snapshot) = &mut self.snapshot
        {
            snapshot.connection_rows = None;
        }
    }
    pub fn fresh(&self, now: Instant) -> bool {
        self.sampled_at
            .is_some_and(|then| now.saturating_duration_since(then) < FRESH_FOR)
    }
    pub fn status(&self, now: Instant) -> Status {
        if self.fresh(now) && !self.running {
            self.snapshot
                .as_ref()
                .map_or(Status::Unverified, Snapshot::status)
        } else {
            Status::Unverified
        }
    }
    pub fn visible(&self) -> Vec<usize> {
        self.snapshot.as_ref().map_or_else(Vec::new, |s| {
            crate::browsing::visible(s, &self.query, self.favorites_only)
        })
    }
    pub fn update_palette(&mut self, palette: crate::theme::Palette) {
        self.settings.update_palette(palette);
        self.palette = self.settings.palette();
    }
    pub fn accept_route(
        &mut self,
        target: Option<crate::route_inspection::Target>,
        status: Option<crate::route_inspection::Status>,
        at: Instant,
    ) {
        if self.page == crate::inspection::Page::RouteCheck
            && target.is_some()
            && self.route_context.as_ref().is_some_and(|request| {
                Some(request.target()) == target
                    && self
                        .accepted
                        .as_ref()
                        .is_some_and(|(instance, revision)| request.matches(instance, *revision))
            })
            && self.snapshot.is_some()
            && self.sampled_at == Some(at)
        {
            self.route_result = status;
            self.route_checked_at = self.route_result.as_ref().and_then(|result| {
                matches!(result, crate::route_inspection::Status::Observed(_)).then_some(at)
            });
        }
    }
    pub fn key(&mut self, key: KeyEvent) -> Action {
        self.key_at(key, Instant::now())
    }
    fn clear_usage(&mut self) {
        self.usage_request = None;
        self.usage_result = None;
        self.usage_context = None;
    }
    pub fn accept_usage(
        &mut self,
        request: Option<&crate::subscription_usage::Request>,
        status: Option<crate::subscription_usage::Status>,
        at: Instant,
    ) {
        if self.page == crate::inspection::Page::Subscriptions
            && self.sampled_at == Some(at)
            && request.is_some_and(|request| {
                self.selected_subscription.as_deref() == Some(request.target.as_str())
                    && self.snapshot.as_ref().is_some_and(|s| request.matches(s))
            })
            && self.usage_context.as_ref() == request
        {
            self.usage_result = status;
        }
    }
    pub fn key_at(&mut self, key: KeyEvent, now: Instant) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Action::Close;
        }
        self.refresh_import_context(now);
        if self.import_open {
            return self.import_key(key, now);
        }
        if self.import_unresolved() {
            return match key.code {
                KeyCode::Char('q') => Action::Close,
                KeyCode::Char('r') => Action::Refresh,
                KeyCode::F(3) => {
                    self.import_open = true;
                    Action::None
                }
                _ => Action::None,
            };
        }
        if key.kind == KeyEventKind::Press
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            && !self.searching
            && !self.route_editing
            && !self.help
            && self.confirmation.is_none()
            && (key.code == KeyCode::F(3)
                || (key.code == KeyCode::Char('i')
                    && self.page == crate::inspection::Page::Profiles))
            && self.import_enabled
        {
            self.open_import(now);
            return Action::None;
        }
        #[cfg(feature = "private-backup")]
        {
            self.refresh_restore_context(now);
            if self.restore_open {
                return self.restore_key(key, now);
            }
            self.refresh_backup_context(now);
            if self.backup_open {
                return self.backup_key(key, now);
            }
            if self.backup_unresolved() || self.restore_unresolved() {
                match key.code {
                    KeyCode::Char('q') => return Action::Close,
                    KeyCode::Char(',') => self.page = crate::inspection::Page::Settings,
                    code if backup_navigation_key(code) && self.backup_unresolved() => {
                        self.backup_open = true;
                    }
                    KeyCode::Char('R' | 'Y') if self.restore_unresolved() => {
                        self.restore_open = true
                    }
                    KeyCode::Char('r') => return Action::Refresh,
                    KeyCode::Tab | KeyCode::BackTab => {
                        let next = self.page.next(
                            key.code == KeyCode::BackTab
                                || key.modifiers.contains(KeyModifiers::SHIFT),
                        );
                        self.leave_private_connections(next);
                        self.page = next;
                        self.inspection_scroll = 0;
                        self.operator_query.clear();
                        return Action::Refresh;
                    }
                    KeyCode::Char('l' | 't' | '0')
                        if self.page == crate::inspection::Page::Settings =>
                    {
                        match key.code {
                            KeyCode::Char('l') => self.settings.next_language(),
                            KeyCode::Char('t') => self.settings.next_theme(),
                            _ => self.settings.reset(),
                        }
                        self.locale = self.settings.locale();
                        self.palette = self.settings.palette();
                    }
                    _ => (),
                }
                return Action::None;
            }
        }
        if self.actions_enabled && !self.viewport_ready {
            if key.code == KeyCode::Char('q') {
                return Action::Close;
            }
            if key.code == KeyCode::Esc {
                self.confirmation = None;
            }
            return Action::None;
        }
        if self.confirmation.is_some() {
            match key.code {
                KeyCode::Esc => self.confirmation = None,
                KeyCode::Char('q') => return Action::Close,
                KeyCode::Enter if key.kind == KeyEventKind::Press => {
                    // Held keys must not both open and confirm a network action.
                    let operation = if matches!(
                        self.confirmation,
                        Some(
                            Confirmation::New(_)
                                | Confirmation::Job(_)
                                | Confirmation::Statistics(_)
                        )
                    ) {
                        actions::operation_id()
                    } else {
                        Some(String::new())
                    };
                    if let Some(operation) = operation {
                        return self.confirm(now, operation);
                    }
                    self.notice = "tui.action_rejected";
                }
                _ => {}
            }
            return Action::None;
        }
        if self.help {
            if key.code == KeyCode::Char('q') {
                return Action::Close;
            }
            if matches!(key.code, KeyCode::Esc | KeyCode::Char('?')) {
                self.help = false;
            }
            return Action::None;
        }
        if self.searching {
            let operator = matches!(
                self.page,
                crate::inspection::Page::Connections
                    | crate::inspection::Page::Rules
                    | crate::inspection::Page::Providers
                    | crate::inspection::Page::CustomRules
            );
            let query = if operator {
                &mut self.operator_query
            } else {
                &mut self.query
            };
            match key.code {
                KeyCode::Esc | KeyCode::Enter => self.searching = false,
                KeyCode::Backspace => {
                    query.pop();
                    if operator {
                        self.inspection_scroll = 0;
                    } else {
                        self.selected = None;
                    }
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && !c.is_control()
                        && query.chars().count() < 80 =>
                {
                    query.push_str(&crate::model::display(&c.to_string(), 1));
                    if operator {
                        self.inspection_scroll = 0;
                    } else {
                        self.selected = None;
                    }
                }
                _ => {}
            }
            return Action::None;
        }
        if self.route_editing {
            match key.code {
                KeyCode::Esc => self.route_editing = false,
                KeyCode::Enter if key.kind == KeyEventKind::Press => {
                    self.route_editing = false;
                    let Some(target) = crate::route_inspection::Target::new(&self.route_query)
                    else {
                        self.route_context = None;
                        self.route_request = None;
                        self.route_result = Some(crate::route_inspection::Status::InvalidInput);
                        self.route_checked_at = None;
                        return Action::None;
                    };
                    if self.fresh(now)
                        && let Some(snapshot) = &self.snapshot
                    {
                        let request = crate::route_inspection::Request::new(
                            target,
                            snapshot.metadata.instance_id.clone(),
                            snapshot.revision,
                        );
                        self.route_context = Some(request.clone());
                        self.route_request = Some(request);
                        self.route_result = None;
                        self.route_checked_at = None;
                        return Action::Refresh;
                    }
                    self.route_context = None;
                    self.route_request = None;
                    self.route_result = Some(crate::route_inspection::Status::Unavailable);
                    self.route_checked_at = None;
                }
                KeyCode::Backspace => {
                    self.route_query.pop();
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                        && c.is_ascii_graphic()
                        && self.route_query.len() < 256 =>
                {
                    self.route_query.push(c)
                }
                _ => {}
            }
            return Action::None;
        }
        // Local presentation controls never submit a command or clear a
        // pending/unknown outcome. Modal/search handlers above retain priority.
        if key.kind == KeyEventKind::Press
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            if key.code == KeyCode::Char(',') {
                self.leave_private_connections(crate::inspection::Page::Settings);
                self.page = crate::inspection::Page::Settings;
                self.inspection_scroll = 0;
                self.operator_query.clear();
                return Action::None;
            }
            #[cfg(feature = "private-backup")]
            if self.page == crate::inspection::Page::Settings
                && key.code == KeyCode::Char('Y')
                && self.recovery_available()
            {
                self.restore = crate::private_restore::Workspace::new_recovery();
                self.restore_open = self.restore.is_some();
                self.notice = "";
                return Action::None;
            }
            #[cfg(feature = "private-backup")]
            if self.page == crate::inspection::Page::Settings && key.code == KeyCode::Char('R') {
                if self.restore_available(now)
                    && let Some(snapshot) = &self.snapshot
                {
                    self.restore = crate::private_restore::Workspace::new(
                        &snapshot.metadata.instance_id,
                        snapshot.revision,
                    );
                    self.restore_open = self.restore.is_some();
                } else if self.restore_enabled && self.notice.is_empty() {
                    // Full current guidance belongs in the scrollable body.
                    // Never replace an original operation's outcome notice.
                    self.notice = "tui.restore_blocked_hint";
                }
                return Action::None;
            }
            #[cfg(feature = "private-backup")]
            if self.page == crate::inspection::Page::Settings
                && key.code == KeyCode::Char('d')
                && self.restore_disconnect_available(now)
            {
                self.prepare(Kind::Disconnect, None, now);
                return Action::None;
            }
            #[cfg(feature = "private-backup")]
            if self.backup_enabled && backup_navigation_key(key.code) {
                if self.backup_available(now) {
                    if let Some(snapshot) = &self.snapshot {
                        self.backup = crate::private_backup::Workspace::new(
                            &snapshot.metadata.instance_id,
                            snapshot.revision,
                        );
                        if self.backup.is_some() {
                            self.leave_private_connections(crate::inspection::Page::Settings);
                            self.page = crate::inspection::Page::Settings;
                            self.backup_open = true;
                            self.notice = "";
                        }
                    }
                } else {
                    self.notice = "tui.backup_unavailable";
                }
                return Action::None;
            }
            if self.page == crate::inspection::Page::Settings
                && matches!(key.code, KeyCode::Char('l' | 't' | '0'))
            {
                match key.code {
                    KeyCode::Char('l') => self.settings.next_language(),
                    KeyCode::Char('t') => self.settings.next_theme(),
                    KeyCode::Char('0') => self.settings.reset(),
                    _ => {}
                }
                self.locale = self.settings.locale();
                self.palette = self.settings.palette();
                return Action::None;
            }
            if self.page == crate::inspection::Page::Settings {
                use omavless_domain::private_store::DnsPreset;
                let dns = match key.code {
                    KeyCode::Char('1') => Some(DnsPreset::PresetDefault),
                    KeyCode::Char('2') => Some(DnsPreset::Google),
                    KeyCode::Char('3') => Some(DnsPreset::Cloudflare),
                    _ => None,
                };
                if let Some(preset) = dns {
                    self.prepare(Kind::Dns(preset), None, now);
                    return Action::None;
                }
            }
        }
        if self.page == crate::inspection::Page::Traffic
            && key.kind == KeyEventKind::Press
            && key.modifiers.is_empty()
        {
            match key.code {
                KeyCode::Char('e' | 'x') => {
                    if self.statistics_can_change(now)
                        && let Some(snapshot) = &self.snapshot
                    {
                        let control = if key.code == KeyCode::Char('x') {
                            crate::statistics::Control::Reset
                        } else {
                            crate::statistics::Control::Set(
                                !snapshot.statistics.as_ref().unwrap().enabled,
                            )
                        };
                        self.confirmation = crate::statistics::Review::new(snapshot, control)
                            .map(Confirmation::Statistics);
                    }
                    return Action::None;
                }
                KeyCode::Char('r') => {
                    self.statistics_ack_after = Some(now);
                    return Action::Refresh;
                }
                _ => {}
            }
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) && key.kind == KeyEventKind::Press {
            let next = self
                .page
                .next(key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT));
            self.leave_private_connections(next);
            self.page = next;
            self.inspection_scroll = 0;
            self.operator_query.clear();
            return Action::Refresh;
        }
        if self.page != crate::inspection::Page::Profiles {
            if self.page == crate::inspection::Page::RouteCheck
                && key.kind == KeyEventKind::Press
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                && key.code == KeyCode::Char('/')
            {
                // As soon as input changes, the previous result is no longer
                // visibly tied to the displayed destination.
                self.route_result = None;
                self.route_checked_at = None;
                self.route_context = None;
                self.route_request = None;
                self.route_editing = true;
                return Action::None;
            }
            if self.page == crate::inspection::Page::Diagnostics
                && key.kind == KeyEventKind::Press
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                match key.code {
                    KeyCode::Char('H') => {
                        self.page = crate::inspection::Page::Host;
                        self.inspection_scroll = 0;
                        return Action::Refresh;
                    }
                    KeyCode::Char('R') => {
                        self.page = crate::inspection::Page::Rules;
                        self.inspection_scroll = 0;
                        self.operator_query.clear();
                        return Action::Refresh;
                    }
                    KeyCode::Char('P') => {
                        self.page = crate::inspection::Page::Providers;
                        self.inspection_scroll = 0;
                        self.operator_query.clear();
                        return Action::Refresh;
                    }
                    KeyCode::Char('C') => {
                        self.page = crate::inspection::Page::CustomRules;
                        self.inspection_scroll = 0;
                        self.operator_query.clear();
                        return Action::Refresh;
                    }
                    _ => {}
                }
            }
            if matches!(
                self.page,
                crate::inspection::Page::Connections
                    | crate::inspection::Page::Rules
                    | crate::inspection::Page::Providers
                    | crate::inspection::Page::CustomRules
            ) && key.kind == KeyEventKind::Press
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                match key.code {
                    KeyCode::Char('v') if self.page == crate::inspection::Page::Connections => {
                        self.connection_route = self.connection_route.next();
                        self.inspection_scroll = 0;
                        return Action::None;
                    }
                    KeyCode::Char('n') if self.page == crate::inspection::Page::Connections => {
                        self.connection_network = self.connection_network.next();
                        self.inspection_scroll = 0;
                        return Action::None;
                    }
                    KeyCode::Char('o') if self.page == crate::inspection::Page::Connections => {
                        self.connection_order = self.connection_order.next();
                        self.inspection_scroll = 0;
                        return Action::None;
                    }
                    KeyCode::Char('/') => {
                        self.searching = true;
                        return Action::None;
                    }
                    KeyCode::Char('c') => {
                        self.operator_query.clear();
                        if self.page == crate::inspection::Page::Connections {
                            self.connection_network =
                                crate::connection_browsing::NetworkFilter::default();
                            self.connection_route =
                                crate::connection_browsing::RouteFilter::default();
                        }
                        self.inspection_scroll = 0;
                        return Action::None;
                    }
                    _ => {}
                }
            }
            if self.page == crate::inspection::Page::Jobs
                && key.kind == KeyEventKind::Press
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                match key.code {
                    KeyCode::Char('g')
                        if self
                            .job
                            .as_ref()
                            .is_some_and(|j| !j.in_flight && !j.finished) =>
                    {
                        return Action::PollJob;
                    }
                    KeyCode::Char('x')
                        if self.job.as_ref().is_some_and(|j| {
                            !j.in_flight
                                && !j.finished
                                && j.tracker.progress.is_some_and(|p| p.cancellable)
                        }) =>
                    {
                        self.confirmation = Some(Confirmation::CancelJob)
                    }
                    _ => {}
                }
            }
            if self.page == crate::inspection::Page::Subscriptions
                && key.kind == KeyEventKind::Press
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                match key.code {
                    KeyCode::Char('n' | 'p') => {
                        if let Some(s) = &self.snapshot {
                            let rows = &s.metadata.subscriptions;
                            if !rows.is_empty() {
                                let old = rows.iter().position(|s| {
                                    Some(&s.id) == self.selected_subscription.as_ref()
                                });
                                let next = if key.code == KeyCode::Char('p') {
                                    old.unwrap_or(0).saturating_sub(1)
                                } else {
                                    old.map_or(0, |i| (i + 1).min(rows.len() - 1))
                                };
                                self.selected_subscription = Some(rows[next].id.clone());
                                self.subscription_selection_moved = true;
                                self.clear_usage();
                            }
                        }
                    }
                    KeyCode::Char('s') => self.prepare_subscription(now),
                    KeyCode::Char('u') if self.fresh(now) && !self.running && !self.unknown => {
                        if let Some(snapshot) = &self.snapshot
                            && snapshot.capabilities.subscription_usage
                            && let Some(target) = self
                                .selected_subscription
                                .as_deref()
                                .and_then(crate::client::ProfileTarget::new)
                        {
                            let request = crate::subscription_usage::Request::new(
                                target,
                                snapshot.metadata.instance_id.clone(),
                                snapshot.revision,
                            );
                            if request.matches(snapshot) {
                                self.usage_context = Some(request.clone());
                                self.usage_request = Some(request);
                                self.usage_result =
                                    Some(crate::subscription_usage::Status::Loading);
                                return Action::Refresh;
                            }
                        }
                    }
                    KeyCode::Char('S') => {
                        self.prepare_job(crate::jobs::Kind::RefreshAll, None, now)
                    }
                    _ => {}
                }
            }
            match key.code {
                KeyCode::Char('q') => return Action::Close,
                KeyCode::Char('r') => return Action::Refresh,
                KeyCode::Char('?') => self.help = true,
                KeyCode::Down | KeyCode::Char('j') => {
                    self.inspection_scroll = self.inspection_scroll.saturating_add(1)
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.inspection_scroll = self.inspection_scroll.saturating_sub(1)
                }
                KeyCode::Home => self.inspection_scroll = 0,
                KeyCode::End => self.inspection_scroll = u16::MAX,
                KeyCode::Esc => {
                    let next = if matches!(
                        self.page,
                        crate::inspection::Page::Host
                            | crate::inspection::Page::Rules
                            | crate::inspection::Page::Providers
                            | crate::inspection::Page::CustomRules
                            | crate::inspection::Page::RouteCheck
                    ) {
                        crate::inspection::Page::Diagnostics
                    } else {
                        crate::inspection::Page::Profiles
                    };
                    self.leave_private_connections(next);
                    self.page = next;
                    self.operator_query.clear();
                    return Action::Refresh;
                }
                _ => {}
            }
            return Action::None;
        }
        if self.actions_enabled
            && key.kind == KeyEventKind::Press
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            match key.code {
                KeyCode::Char('c') => self.prepare(Kind::Connect, None, now),
                KeyCode::Char('d') => self.prepare(Kind::Disconnect, None, now),
                KeyCode::Char('s') => self.prepare(Kind::RefreshSubscription, None, now),
                KeyCode::Char('t') => {
                    if self.selected.is_some() {
                        self.prepare_job(
                            crate::jobs::Kind::ProfileProbe,
                            self.selected.clone(),
                            now,
                        );
                    } else {
                        self.notice = "tui.select_available";
                    }
                }
                KeyCode::Char('T') => self.prepare_job(crate::jobs::Kind::ProfileProbe, None, now),
                KeyCode::Char('1') => self.prepare(Kind::Mode, Some(Mode::Global), now),
                KeyCode::Char('2') => self.prepare(Kind::Mode, Some(Mode::Rule), now),
                KeyCode::Char('3') => self.prepare(Kind::Mode, Some(Mode::Direct), now),
                KeyCode::Char('u') if self.unknown && !self.running => {
                    self.confirmation = Some(Confirmation::Retry)
                }
                KeyCode::Char('a') if self.can_acknowledge(now) => {
                    if let Some(s) = &self.snapshot {
                        self.confirmation = Some(Confirmation::Acknowledge {
                            instance: s.metadata.instance_id.clone(),
                            revision: s.revision,
                        });
                    }
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Char('q') => return Action::Close,
            KeyCode::Char('r') => return Action::Refresh,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('/') => self.searching = true,
            KeyCode::Char('f')
                if key.kind == KeyEventKind::Press
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.favorites_only = !self.favorites_only;
                self.selected = None;
            }
            KeyCode::Esc => {
                self.query.clear();
                self.favorites_only = false;
                self.selected = None;
            }
            KeyCode::Down
            | KeyCode::Up
            | KeyCode::Char('j' | 'k' | 'G')
            | KeyCode::Home
            | KeyCode::End => {
                let rows = self.visible();
                let Some(s) = &self.snapshot else {
                    return Action::None;
                };
                if rows.is_empty() {
                    self.selected = None;
                    return Action::None;
                }
                let old = rows
                    .iter()
                    .position(|i| self.selected.as_ref() == Some(&s.metadata.profiles[*i].id));
                let next = match key.code {
                    KeyCode::Home => 0,
                    KeyCode::End | KeyCode::Char('G') => rows.len() - 1,
                    KeyCode::Up | KeyCode::Char('k') => old.unwrap_or(0).saturating_sub(1),
                    _ => old.map_or(0, |i| (i + 1).min(rows.len() - 1)),
                };
                self.selected = Some(s.metadata.profiles[rows[next]].id.clone());
            }
            _ => {}
        }
        Action::None
    }

    pub fn statistics_can_change(&self, now: Instant) -> bool {
        self.statistics_enabled
            && !self.unknown
            && !self.running
            && !self.statistics_unknown
            && self.statistics_pending.is_none()
            && self.statistics_minimum_sample.is_none()
            && self.eligible(Kind::Mode, now)
            && self.snapshot.as_ref().is_some_and(|s| {
                s.capabilities.statistics
                    && s.status() == Status::Disconnected
                    && s.statistics.is_some()
            })
    }
    pub fn take_statistics_request(&mut self) -> Option<crate::statistics::Request> {
        self.statistics_queued.take()
    }
    pub fn finish_statistics(&mut self, completion: crate::statistics::Completion, now: Instant) {
        if !self
            .statistics_pending
            .as_ref()
            .is_some_and(|request| request.same(&completion.request))
        {
            return;
        }
        self.statistics_pending = None;
        self.statistics_unknown = completion.unknown;
        self.statistics_error = completion.error;
        self.statistics_minimum_sample = Some(now);
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.statistics = None;
        }
    }

    fn eligible(&self, kind: Kind, now: Instant) -> bool {
        self.actions_enabled
            && !self.import_open
            && !self.import_unresolved()
            && self.viewport_ready
            && self.pending.is_none()
            && (kind == Kind::Disconnect || !self.job.as_ref().is_some_and(|j| j.blocks_actions()))
            && self.fresh(now)
            && self.snapshot.as_ref().is_some_and(|s| {
                s.actions_available
                    && (!matches!(kind, Kind::Dns(_))
                        || (s.capabilities.dns
                            && s.status() == Status::Disconnected
                            && !s.metadata.desired.connected
                            && s.metadata
                                .dns
                                .as_ref()
                                .is_some_and(|dns| dns.source == crate::model::DnsSource::Bundled)))
                    && !matches!(
                        s.metadata.last_known_actual,
                        Actual::Starting | Actual::Stopping | Actual::Reconnecting
                    )
                    && (kind == Kind::Disconnect
                        || matches!(s.status(), Status::Connected | Status::Disconnected))
            })
    }

    #[cfg(feature = "private-backup")]
    pub fn backup_available(&self, now: Instant) -> bool {
        self.backup_enabled
            && !self.import_open
            && !self.import_unresolved()
            && !self.restore_unresolved()
            && self.viewport_ready
            && self.fresh(now)
            && !self.running
            && !self.unknown
            && self.pending.is_none()
            && !self.job.as_ref().is_some_and(|j| j.blocks_actions())
            && self.snapshot.as_ref().is_some_and(|s| {
                s.capabilities.private_backup
                    && matches!(s.status(), Status::Connected | Status::Disconnected)
            })
    }
    #[cfg(feature = "private-backup")]
    pub(crate) fn backup_unresolved(&self) -> bool {
        self.backup.as_ref().is_some_and(|w| {
            matches!(
                w.state(),
                crate::private_backup::State::Submitted | crate::private_backup::State::Unknown
            )
        })
    }
    #[cfg(feature = "private-backup")]
    pub(crate) fn refresh_backup_context(&mut self, now: Instant) {
        let available = self.backup_available(now);
        let context = self
            .snapshot
            .as_ref()
            .map(|s| (s.metadata.instance_id.clone(), s.revision));
        if let Some(w) = &mut self.backup {
            w.observe_deadline(now);
            let (instance, revision) = context
                .as_ref()
                .map_or(("", 0), |(id, rev)| (id.as_str(), *rev));
            w.check_header(instance, revision, available);
        }
    }
    #[cfg(feature = "private-backup")]
    fn backup_key(&mut self, key: KeyEvent, now: Instant) -> Action {
        use crate::private_backup::State;
        let Some(w) = &mut self.backup else {
            return Action::None;
        };
        if key.code == KeyCode::Esc {
            w.cancel(); // Submitted/Unknown are retained, not cancelled.
            self.backup_open = false;
            self.notice = "";
            return Action::None;
        }
        if matches!(w.state(), State::Submitted | State::Unknown) {
            return if key.code == KeyCode::Char('q') {
                Action::Close
            } else {
                Action::None
            };
        }
        if !self.viewport_ready || key.kind != KeyEventKind::Press {
            return Action::None;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Action::None;
        }
        match (w.state(), key.code) {
            (State::Editing, KeyCode::Tab) => w.next_field(),
            (State::Editing, KeyCode::BackTab) => w.previous_field(),
            (State::Editing, KeyCode::Backspace) => w.backspace(),
            (State::Editing, KeyCode::Char(ch)) => {
                w.push(ch);
            }
            (State::Editing, KeyCode::Enter) => {
                if !w.confirm() {
                    self.notice = "tui.backup_invalid";
                } else {
                    self.notice = "";
                }
            }
            (State::Confirming, KeyCode::Enter) => {
                if let Some(operation) = actions::operation_id() {
                    self.backup_request = w.submit_at(operation, now);
                    if self.backup_request.is_some() {
                        return Action::SubmitBackup;
                    }
                }
                w.cancel();
                self.notice = "tui.backup_unavailable";
            }
            (_, KeyCode::Char('q')) => return Action::Close,
            _ => (),
        }
        Action::None
    }
    #[cfg(feature = "private-backup")]
    pub fn take_backup_request(&mut self) -> Option<crate::private_backup::Request> {
        self.backup_request.take()
    }
    #[cfg(feature = "private-backup")]
    pub fn finish_backup(&mut self, result: crate::private_backup::Completion) {
        if let Some(w) = &mut self.backup {
            w.accept(result);
        }
    }

    #[cfg(feature = "private-backup")]
    pub fn restore_available(&self, now: Instant) -> bool {
        self.restore_readiness(now) == RestoreReadiness::Ready
    }
    #[cfg(feature = "private-backup")]
    pub fn restore_readiness(&self, now: Instant) -> RestoreReadiness {
        use RestoreReadiness as R;
        if !self.restore_enabled {
            return R::Disabled;
        }
        if !self.viewport_ready {
            return R::Resize;
        }
        if self.unknown
            || self
                .import
                .as_ref()
                .is_some_and(|w| w.state() == crate::private_import::State::Unknown)
            || self
                .backup
                .as_ref()
                .is_some_and(|w| w.state() == crate::private_backup::State::Unknown)
            || self
                .job
                .as_ref()
                .is_some_and(|j| j.blocks_actions() && j.tracker.unknown)
        {
            return R::Unresolved;
        }
        if self.import_open
            || self.import_unresolved()
            || self.running
            || self.pending.is_some()
            || self.backup_unresolved()
            || self.job.as_ref().is_some_and(|j| j.blocks_actions())
        {
            return R::Busy;
        }
        let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.fresh(now)) else {
            return R::Stale;
        };
        if !snapshot.capabilities.private_restore {
            return R::CapabilityMissing;
        }
        if snapshot.status() == Status::Recovery {
            return R::Recovery;
        }
        if matches!(
            snapshot.metadata.last_known_actual,
            Actual::Starting | Actual::Stopping | Actual::Reconnecting
        ) {
            return R::Transition;
        }
        match snapshot.status() {
            Status::Disconnected if !snapshot.metadata.desired.connected => R::Ready,
            Status::Connected => R::DisconnectFirst,
            _ => R::Unverified,
        }
    }
    #[cfg(feature = "private-backup")]
    pub fn restore_disconnect_available(&self, now: Instant) -> bool {
        !self.restore_unresolved()
            && self.restore_readiness(now) == RestoreReadiness::DisconnectFirst
            && self.eligible(Kind::Disconnect, now)
    }
    #[cfg(feature = "private-backup")]
    fn refresh_restore_advice(&mut self, now: Instant) {
        if self.notice == "tui.restore_blocked_hint" && self.restore_available(now) {
            self.notice = "";
        }
    }
    #[cfg(feature = "private-backup")]
    pub fn recovery_available(&self) -> bool {
        self.recovery_enabled
            && self.restore_enabled
            && self.viewport_ready
            && !self.running
            && !self.unknown
            && self.pending.is_none()
            && !self.import_open
            && !self.import_unresolved()
            && !self.backup_unresolved()
            && !self.restore_unresolved()
            && !self.job.as_ref().is_some_and(|j| j.blocks_actions())
    }
    #[cfg(feature = "private-backup")]
    pub(crate) fn restore_unresolved(&self) -> bool {
        self.restore.as_ref().is_some_and(|w| w.unresolved())
    }
    #[cfg(feature = "private-backup")]
    pub(crate) fn refresh_restore_context(&mut self, now: Instant) {
        self.refresh_restore_advice(now);
        let available = self.restore_available(now);
        let context = self
            .snapshot
            .as_ref()
            .map(|s| (s.metadata.instance_id.clone(), s.revision));
        if let Some(w) = &mut self.restore {
            w.observe_deadline(now);
            let (id, rev) = context
                .as_ref()
                .map_or(("", 0), |(id, rev)| (id.as_str(), *rev));
            w.check_header(id, rev, available);
        }
    }
    #[cfg(feature = "private-backup")]
    fn restore_key(&mut self, key: KeyEvent, now: Instant) -> Action {
        use crate::private_restore::State;
        let Some(w) = &mut self.restore else {
            return Action::None;
        };
        if key.code == KeyCode::Esc {
            w.cancel();
            self.restore_open = false;
            self.notice = "";
            return Action::None;
        }
        if matches!(
            w.state(),
            State::Previewing | State::Submitted | State::Unknown | State::AvailabilityUnverified
        ) {
            return if key.code == KeyCode::Char('q') {
                Action::Close
            } else {
                Action::None
            };
        }
        if !self.viewport_ready
            || key.kind != KeyEventKind::Press
            || key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Action::None;
        }
        match (w.state(), key.code) {
            (State::Editing, KeyCode::Tab | KeyCode::BackTab) => w.next_field(),
            (State::Editing, KeyCode::Backspace) => w.backspace(),
            (State::Editing, KeyCode::Char(ch)) => {
                w.push(ch);
            }
            (State::Editing, KeyCode::Enter) => {
                self.restore_request = w.begin_preview_at(now);
                if self.restore_request.is_some() {
                    self.notice = "";
                    return Action::SubmitRestore;
                }
                self.notice = "tui.restore_invalid";
            }
            (State::Confirming, KeyCode::Enter) => {
                if let Some(id) = actions::operation_id() {
                    self.restore_request = w.submit_at(id, now);
                    if self.restore_request.is_some() {
                        return Action::SubmitRestore;
                    }
                }
                w.cancel();
                self.notice = "tui.restore_unavailable";
            }
            (_, KeyCode::Char('q')) => return Action::Close,
            _ => (),
        }
        Action::None
    }
    #[cfg(feature = "private-backup")]
    pub fn take_restore_request(&mut self) -> Option<crate::private_restore::Request> {
        self.restore_request.take()
    }
    #[cfg(feature = "private-backup")]
    pub fn finish_restore(&mut self, result: crate::private_restore::Completion) {
        // Known accepted other-daemon metadata must be applied before an
        // original reply, independent of event-loop/key/tick delivery order.
        self.refresh_restore_context(Instant::now());
        if let Some(w) = &mut self.restore {
            w.accept(result);
        }
    }
    #[cfg(feature = "private-backup")]
    pub(crate) fn restore_worker_disconnected(&mut self) {
        self.restore_enabled = false;
        if let Some(w) = &mut self.restore {
            w.worker_disconnected();
        }
    }

    fn can_acknowledge(&self, now: Instant) -> bool {
        self.unknown
            && !self.running
            && self.fresh(now)
            && self.viewport_ready
            && self.snapshot.as_ref().is_some_and(|s| {
                s.observation.facts.is_some()
                    && !matches!(
                        s.metadata.last_known_actual,
                        Actual::Starting | Actual::Stopping | Actual::Reconnecting
                    )
            })
    }

    pub fn prepare(&mut self, kind: Kind, mode: Option<Mode>, now: Instant) {
        self.import_summary = None;
        self.import_reasons = None;
        if !self.eligible(kind, now) {
            self.notice = "tui.action_blocked";
            return;
        }
        let Some(s) = &self.snapshot else {
            return;
        };
        // Disconnect and mode always target the runtime's current session, never selection.
        let id = if matches!(kind, Kind::Connect | Kind::RefreshSubscription) {
            self.selected.as_deref().unwrap_or("")
        } else {
            &s.metadata.desired.profile_id
        };
        let profile = s.metadata.profiles.iter().find(|p| p.id == id);
        if matches!(kind, Kind::Connect | Kind::RefreshSubscription)
            && (profile.is_none_or(|p| !p.connectable() && kind == Kind::Connect)
                || !self
                    .visible()
                    .iter()
                    .any(|i| s.metadata.profiles[*i].id == id))
        {
            self.notice = "tui.select_available";
            return;
        }
        let subscription = profile
            .and_then(|p| p.subscription_id.as_ref())
            .and_then(|id| s.metadata.subscriptions.iter().find(|sub| sub.id == *id));
        if kind == Kind::RefreshSubscription && subscription.is_none() {
            self.notice = "tui.select_subscription_profile";
            return;
        }
        self.confirmation = Some(Confirmation::New(Command {
            instance: s.metadata.instance_id.clone(),
            revision: s.revision,
            kind,
            profile: id.into(),
            subscription: subscription.map(|sub| sub.id.clone()),
            name: profile.map_or_else(String::new, |p| p.name.clone()),
            source: profile
                .and_then(|p| p.subscription_id.as_ref())
                .and_then(|id| s.metadata.subscriptions.iter().find(|sub| sub.id == *id))
                .map(|sub| sub.name.clone()),
            was_connected: s.metadata.desired.connected,
            mode: mode.unwrap_or(s.metadata.desired.mode),
        }));
        self.notice = "";
    }

    fn prepare_subscription(&mut self, now: Instant) {
        if self.jobs_enabled
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.capabilities.refresh_selected)
        {
            self.prepare_job(
                crate::jobs::Kind::RefreshSelected,
                self.selected_subscription.clone(),
                now,
            );
            return;
        }
        if !self.eligible(Kind::RefreshSubscription, now) {
            self.notice = "tui.action_blocked";
            return;
        }
        let Some(s) = &self.snapshot else {
            return;
        };
        let Some(sub) = s
            .metadata
            .subscriptions
            .iter()
            .find(|sub| Some(&sub.id) == self.selected_subscription.as_ref())
        else {
            self.notice = "tui.select_subscription";
            return;
        };
        self.confirmation = Some(Confirmation::New(Command {
            instance: s.metadata.instance_id.clone(),
            revision: s.revision,
            kind: Kind::RefreshSubscription,
            profile: String::new(),
            subscription: Some(sub.id.clone()),
            name: sub.name.clone(),
            source: Some(sub.name.clone()),
            was_connected: s.metadata.desired.connected,
            mode: s.metadata.desired.mode,
        }));
        self.notice = "";
    }

    pub fn prepare_job(&mut self, kind: crate::jobs::Kind, target: Option<String>, now: Instant) {
        if !self.jobs_enabled || !self.eligible(Kind::RefreshSubscription, now) {
            self.notice = "tui.action_blocked";
            return;
        }
        let Some(s) = &self.snapshot else {
            return;
        };
        if kind == crate::jobs::Kind::RefreshSelected {
            if self.page != crate::inspection::Page::Subscriptions
                || target.is_none()
                || target != self.selected_subscription
            {
                self.notice = "tui.select_subscription";
                return;
            }
        } else if target.as_ref().is_some_and(|id| {
            !self
                .visible()
                .iter()
                .any(|i| s.metadata.profiles[*i].id == *id)
        }) {
            self.notice = "tui.select_available";
            return;
        }
        if let Some(intent) = crate::job_ui::Intent::new(s, kind, target) {
            self.confirmation = Some(Confirmation::Job(intent));
            self.notice = "";
        } else {
            self.notice = "tui.job_unsupported";
        }
    }

    /// Explicit confirmation only; callers must never automate host authorization.
    pub fn confirm(&mut self, now: Instant, operation: String) -> Action {
        if !self.actions_enabled || !self.viewport_ready {
            return Action::None;
        }
        let Some(confirmation) = self.confirmation.take() else {
            return Action::None;
        };
        match confirmation {
            Confirmation::Statistics(review) => {
                if !self.statistics_can_change(now)
                    || !self.snapshot.as_ref().is_some_and(|s| review.matches(s))
                {
                    self.statistics_error = "error.conflict";
                    return Action::None;
                }
                let Some(request) = crate::statistics::Request::new(review, operation) else {
                    return Action::None;
                };
                self.statistics_pending = Some(request.clone());
                self.statistics_queued = Some(request);
                self.statistics_error = "";
                return Action::SubmitStatistics;
            }
            Confirmation::Job(intent) => {
                if !self.jobs_enabled
                    || !self.eligible(Kind::RefreshSubscription, now)
                    || !self.snapshot.as_ref().is_some_and(|s| intent.matches(s))
                    || if intent.kind == crate::jobs::Kind::RefreshSelected {
                        self.page != crate::inspection::Page::Subscriptions
                            || intent.target != self.selected_subscription
                    } else {
                        intent.target.is_some() && intent.target != self.selected
                    }
                {
                    self.notice = "tui.action_changed";
                    return Action::None;
                }
                let Some(request) = intent.request(operation) else {
                    self.notice = "tui.action_rejected";
                    return Action::None;
                };
                self.job = Some(crate::job_ui::Session::new(intent, request, now));
                self.page = crate::inspection::Page::Jobs;
                self.inspection_scroll = 0;
                return Action::StartJob;
            }
            Confirmation::CancelJob => {
                if self
                    .job
                    .as_ref()
                    .is_some_and(|j| !j.in_flight && !j.finished)
                {
                    return Action::CancelJob;
                }
                return Action::None;
            }
            Confirmation::New(command) => {
                if !self.eligible(command.kind, now)
                    || !self.snapshot.as_ref().is_some_and(|s| {
                        s.metadata.instance_id == command.instance
                            && s.revision == command.revision
                            && (!matches!(command.kind, Kind::Connect | Kind::RefreshSubscription)
                                || (command.kind == Kind::RefreshSubscription
                                    && command.profile.is_empty()
                                    && self.page == crate::inspection::Page::Subscriptions
                                    && self.selected_subscription == command.subscription)
                                || (self.selected.as_ref() == Some(&command.profile)
                                    && self
                                        .visible()
                                        .iter()
                                        .any(|i| s.metadata.profiles[*i].id == command.profile)
                                    && s.metadata.profiles.iter().any(|p| {
                                        p.id == command.profile
                                            && p.name == command.name
                                            && (p.connectable()
                                                || command.kind == Kind::RefreshSubscription)
                                            && (command.kind != Kind::RefreshSubscription
                                                || p.subscription_id == command.subscription)
                                    })))
                            && (command.kind != Kind::RefreshSubscription
                                || s.metadata.subscriptions.iter().any(|sub| {
                                    Some(&sub.id) == command.subscription.as_ref()
                                        && Some(&sub.name) == command.source.as_ref()
                                }))
                    })
                {
                    self.notice = "tui.action_changed";
                    return Action::None;
                }
                self.pending = Request::new(command, operation);
                if self.pending.is_none() {
                    self.notice = "tui.action_rejected";
                    return Action::None;
                }
            }
            Confirmation::Retry => {
                if !self.unknown || self.running || self.pending.is_none() {
                    return Action::None;
                }
                // Retain every byte of the original request, including its old fences.
            }
            Confirmation::Acknowledge { instance, revision } => {
                if self.can_acknowledge(now)
                    && self.snapshot.as_ref().is_some_and(|s| {
                        s.metadata.instance_id == instance && s.revision == revision
                    })
                {
                    self.pending = None;
                    self.unknown = false;
                    self.notice = "tui.action_acknowledged";
                    self.activity.record(Event::Acknowledged, now);
                } else {
                    self.notice = "tui.action_changed";
                }
                return Action::None;
            }
        }
        self.running = true;
        if self.unknown {
            self.activity.record(Event::Retried, now);
        } else if let Some(request) = &self.pending {
            self.activity
                .record(Event::Submitted(request.command.kind), now);
            if request.command.kind == Kind::RefreshSubscription
                && let Some(sub) = &request.command.subscription
            {
                self.subscription_attempts
                    .insert(sub.clone(), "tui.action_pending");
            }
        }
        self.notice = "tui.action_pending";
        self.sampled_at = None;
        self.minimum_sample = Some(now);
        Action::Submit
    }

    pub fn finish(&mut self, mut outcome: Outcome, now: Instant) {
        if !self.running || self.pending.is_none() {
            return;
        }
        // A rejection of an exact retry (e.g. restarted daemon/evicted receipt)
        // does not prove whether the original request was applied.
        if self.unknown && matches!(outcome, Outcome::Rejected(_) | Outcome::ImportRejected(_)) {
            outcome = Outcome::Unknown;
        }
        self.running = false;
        self.sampled_at = None;
        self.minimum_sample = Some(now);
        self.unknown = outcome == Outcome::Unknown;
        self.import_summary = match outcome {
            Outcome::ImportApplied(summary) => Some(summary),
            _ => None,
        };
        self.import_reasons = match outcome {
            Outcome::ImportRejected(reasons) => Some(reasons),
            _ => None,
        };
        self.activity.record(
            match outcome {
                Outcome::Applied | Outcome::ImportApplied(_) => Event::Applied,
                Outcome::Rejected(key) => Event::rejected(key),
                Outcome::ImportRejected(_) => Event::Rejected,
                Outcome::Unknown => Event::Unknown,
            },
            now,
        );
        self.notice = match outcome {
            Outcome::Applied | Outcome::ImportApplied(_) => "tui.action_applied",
            Outcome::ImportRejected(_) => "tui.action_rejected",
            Outcome::Rejected(key) => key,
            Outcome::Unknown => "tui.action_unknown",
        };
        if let Some(request) = &self.pending
            && request.command.kind == Kind::RefreshSubscription
            && let Some(sub) = &request.command.subscription
        {
            self.subscription_attempts.insert(sub.clone(), self.notice);
        }
        if !self.unknown {
            self.pending = None;
        }
    }
}
