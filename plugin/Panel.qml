// SPDX-License-Identifier: MIT
// Adapted from Omarchy VPN: https://github.com/jkoestinger/omarchy-vpn
// Copyright (c) 2026 Justin Köstinger
// Copyright (c) 2026 OmaVLESS contributors
// See LICENSE and THIRD_PARTY_NOTICES.md.

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "I18n.js" as I18n
import "NativePresentation.js" as NativePresentation
import "NativeSnapshot.js" as NativeSnapshot
import "SetupState.js" as SetupState
import "GuideLinks.js" as GuideLinks

Panel {
  id: root
  moduleName: "kdk.omavless"
  ipcTarget: "kdk.omavless"
  manageIpc: false
  // A bar-widget panel does not receive the host's manifest injection. Read
  // only our adjacent public manifest; the native package may temporarily be
  // on a different revision during an update.
  property var releaseManifest: null
  readonly property string releaseCredit: {
    var metadata = releaseManifest
    if (!metadata || typeof metadata.version !== "string" || typeof metadata.author !== "string") return ""
    if (metadata.version.length > 32 || !/^\d+\.\d+\.\d+(?:-[A-Za-z0-9.]+)?$/.test(metadata.version)) return ""
    if (!/^[A-Za-z0-9_-]{1,32}$/.test(metadata.author)) return ""
    return textFor("settings.release_credit", {version:metadata.version, author:metadata.author})
  }
  FileView {
    path: String(Qt.resolvedUrl("../manifest.json")).replace(/^file:\/\//, "")
    watchChanges: true
    printErrors: false
    onLoaded: {
      var raw = String(text())
      if (raw.length > 8192) { root.releaseManifest = null; return }
      try { root.releaseManifest = JSON.parse(raw) }
      catch (e) { root.releaseManifest = null }
    }
    onLoadFailed: root.releaseManifest = null
    onFileChanged: reload()
  }

  // Owner-selected restoration, October23/29. Keep read-only checks separate
  // from connection state; see docs/roadmap/MAIN_PANEL_DEFERRED_SECTIONS.md.
  readonly property bool showMainConnectionTest: true
  readonly property bool showMainLatencySection: true
  // First-run provisioning cannot depend on a working backend. The existing
  // native owner gate remains authoritative; no legacy controls are exposed
  // when the application is missing or ownership has not been committed.
  // nativeOwner can also mean a read-only failure surface after launcher exit
  // 71, including a missing binary or unactivated fresh account. A missing
  // app or absent parsed snapshot must show the setup shell, not stale VPN
  // controls. An existing parsed owner keeps its explicit recovery actions
  // when a companion or selection needs attention.
  // A prior parsed snapshot is historical DATA after an independently proved
  // stopped state. Do not leave its failed poll looking like a broken VPN.
  property bool componentSetupReview: false
  readonly property string runtimePanelState: setupPage.runtimePanelState
  onRuntimePanelStateChanged: if (runtimePanelState !== "") vless.enterNativeReadOnly()
  readonly property bool bootstrapRequired: componentSetupReview || (runtimePanelState === "" && SetupState.bootstrapRequired(
    setupPage.facts, vless.nativeOwner, vless.nativeSnapshot !== null
      || !!(vless.nativeObservation && vless.nativeObservation.availability === "observed"),
    vless.nativeActionRunning, vless.nativePending !== null, vless.nativeOutcomeUnknown))
  readonly property bool coreComponentMissing: setupPage.state !== "ready"
  property string focusSection: "header"
  property double statisticsResetRevision: -1
  property string statisticsResetInstance: ""
  property double statisticsResetSince: 0
  property string page: "main"
  property var helpReturnFocus: null
  property var removalReturnFocus: null
  property int subscriptionIndex: 0
  property int configIndex: 0
  property var expandedSubscriptions: ({})
  // Per-provider presentation only; probe data itself remains session-only in
  // Service.qml. Values are "default", "pingAsc" or "pingDesc".
  property var subscriptionSortModes: ({})
  property bool cursorActive: false
  // Pointer hover may move the visual cursor, but only keyboard navigation
  // is allowed to scroll a row into view. This guard distinguishes the two.
  property bool pointerSelectingConfig: false
  property string hoveredSubscriptionServerUuid: ""
  property string profileFilter: ""
  property string nativeProtocolFilter: ""
  // Equal inventories must not rebuild focused Repeater delegates on polls.
  readonly property string nativeProtocolOptionsKey: nativeAvailableProtocols().join(",")
  readonly property var nativeProtocolOptions: nativeProtocolOptionsKey === "" ? [] : nativeProtocolOptionsKey.split(",")
  onNativeProtocolOptionsChanged: reconcileNativeProtocolFilter()
  property bool profileSearchRequested: false
  // Attached scrollbars overlay Flickable content. Reserve a real gutter so
  // latency/status text never sits directly against the thumb.
  readonly property real scrollGutter: Style.space(16)
  // Profile ({uuid, name}) awaiting delete confirmation; non-null opens the
  // dialog. A profile object, not a name — names are not unique.
  property var pendingDelete: null
  property bool quitConfirmation: false
  property var pendingSubscriptionDelete: null
  property var editingSubscription: null
  // Incoming config already parsed into a redacted preview and awaiting a
  // name; "file" | "text" | "" (no prompt open).
  property string importKind: ""
  property string importPayload: ""
  property string subscriptionImportFile: ""
  // Profile ({uuid, name}) awaiting a new display name; non-null while the
  // rename dialog is open.
  property var pendingRename: null
  // Profile whose pencil was clicked — the chooser asks whether to edit
  // the config or the name; keyboard users go straight there with e / n.
  property var pendingEdit: null
  // Set when the panel closed to get out of the editor's way. The panel is
  // where lastError is read, so a handoff that produced no editor has to
  // bring it back; an IPC edit never sets this and stays headless.
  property bool editHandedOff: false
  property bool onboardingDismissed: false
  property string nativeOnboardingPresetPending: ""
  property bool nativeRoutingPresetSwitchMode: false
  property var nativeOnboardingCompletionPending: null
  property bool nativeOnboardingCompletionUnconfirmed: false
  Timer {
    id: onboardingCompletionTimeout
    interval: 8000
    repeat: false
    onTriggered: root.markOnboardingCompletionUnconfirmed()
  }
  // Relative update/test ages need one inexpensive shared clock. Without it,
  // text bound through helper functions would stay frozen until other state
  // happened to change.
  property double ageClock: Date.now()
  // Locale selection is presentation-only widget state. It never calls the
  // VPN service or reloads the plugin, so changing language cannot interrupt
  // a requested tunnel. OMAVLESS_LOCALE remains a bounded QA/support override.
  readonly property string localeOverride: Quickshell.env("OMAVLESS_LOCALE") || ""
  readonly property string localeSetting: normalizeLocaleSetting(
    root.settings && root.settings.locale !== undefined ? root.settings.locale : "system")
  readonly property string uiLocale: I18n.normalizeLocale(
    localeOverride !== "" ? localeOverride
      : (localeSetting === "system" ? Qt.locale().name : localeSetting))
  // Sheets and confirmations own pointer/scroll input while visible. Keeping
  // the page Flickables interactive underneath a translucent sheet lets one
  // wheel gesture move two surfaces and exposes two competing scrollbars.
  readonly property bool modalInputActive: removeReview.visible || helpPrompt.visible || onboardingWizard.visible
    || subscriptionUsagePrompt.visible
    || startupPrompt.visible || routingToolsPrompt.visible
    || routingPresetPrompt.visible || importDialog.visible || importEntryPrompt.visible || bundleImportPrompt.visible
    || subscriptionPrompt.visible || pendingEdit !== null
    || pendingDelete !== null || pendingSubscriptionDelete !== null || quitConfirmation
    || nativePendingPowerTarget !== null

  // A refresh can shrink the store below the discovery threshold. Keep an
  // active query editable, and let keyboard users request search at any size.
  function profileSearchVisible() {
    return vless.supports("subscriptionSearch")
      && (vless.profiles.length >= 8 || profileSearchRequested
        || profileFilter.trim() !== "")
  }

  function openProfileSearch() {
    if (!vless.supports("subscriptionSearch")) return
    profileSearchRequested = true
    Qt.callLater(function() { profileSearch.forceActiveFocus() })
  }

  function dismissProfileSearch() {
    if (profileFilter !== "") {
      profileFilter = ""
      profileSearch.text = ""
      if (!profileSearchVisible()) keyCatcher.forceActiveFocus()
    } else {
      profileSearchRequested = false
      keyCatcher.forceActiveFocus()
    }
  }

  function normalizeLocaleSetting(value) {
    var requested = String(value || "system").trim().toLowerCase()
    return requested === "en" || requested === "ru" ? requested : "system"
  }

  function languageSettingLabel() {
    if (localeSetting === "en") return textFor("language.english")
    if (localeSetting === "ru") return textFor("language.russian")
    return textFor("language.system")
  }

  function cycleLanguageSetting() {
    var next = localeSetting === "system" ? "en"
      : (localeSetting === "en" ? "ru" : "system")
    root.setWidgetSetting("locale", next, false)
  }

  function textFor(key, values) {
    return I18n.translate(key, uiLocale, values || {})
  }
  function nativeSubscriptionResultText() {
    var reasons = I18n.importReasons(vless.nativeSubscriptionReasons, root.uiLocale, true)
    if (reasons) return textFor("native.subscription.profileListRejected") + "\n" + reasons
    var base = textFor("native.subscription." + vless.nativeSubscriptionCode)
    if (vless.nativeSubscriptionCode !== "saved" || !vless.nativeSubscriptionSummary) return base
    var summary = vless.nativeSubscriptionSummary
    return base + "\n" + I18n.importSummary(summary, root.uiLocale)
      + (summary.skipped > 0 ? "\n" + textFor("subscription.refresh.partial") : "")
  }
  function nativeSubscriptionCompatibilityText(id) {
    var count = nativeView.profiles.filter(function(p) { return p.subscriptionId === id && !!p.compatibilityIssue }).length
    return count > 0 ? textFor("subscription.compatibility.count", {count:count}) : ""
  }
  function nativeImportErrorText() {
    var reasons = I18n.importReasons(vless.nativeImportReasons, root.uiLocale, true)
    return reasons ? textFor("native.importError.profilesRejected") + "\n" + reasons
      : textFor("native.importError." + vless.nativeImportCode)
  }

  function visibleErrorText() {
    var key = I18n.publicErrorKey(vless.desktopHelperErrorCode, vless.lastError)
    if (key !== "") return textFor(key)
    return vless.lastError
  }

  function desktopHelperRecoveryActive() {
    return I18n.publicErrorKey(vless.desktopHelperErrorCode, vless.lastError) !== ""
  }

  function localizedCount(baseKey, count) {
    return I18n.plural(baseKey, count, uiLocale)
  }

  function routingModeText(mode) {
    if (mode === "rule") return textFor("routing.mode.rule")
    if (mode === "global") return textFor("routing.mode.global")
    if (mode === "direct") return textFor("routing.mode.direct")
    return textFor("routing.mode.unknown")
  }

  property string nativeSelectedProfile: ""
  property string nativePowerProfileId: ""
  property var nativePendingPowerTarget: null
  property bool nativePowerConfirmationStale: false
  property string nativeExpandedDetailsId: ""
  property string nativeQrRefusalCode: ""
  onNativeSelectedProfileChanged: {
    nativeExpandedDetailsId = ""
    nativeQrRefusalCode = ""
  }
  onPageChanged: {
    nativeExpandedDetailsId = ""
    nativeQrRefusalCode = ""
    if (nativeProtocolChoices) nativeProtocolChoices.collapse(false)
    if (subscriptionUsagePrompt && subscriptionUsagePrompt.visible) closeNativeUsage()
  }
  property string nativeUsageTargetId: ""
  property int nativeUsageVisit: 0
  property bool nativeUsageQueued: false
  onNativeSubscriptionIdChanged: if (subscriptionUsagePrompt && subscriptionUsagePrompt.visible) closeNativeUsage()
  function openNativeUsage() {
    if (!opened || page !== "subscription" || modalInputActive || !vless.nativeCanAct
        || nativeSubscription === null || vless.nativeSubscriptionUsageBusy) return false
    nativeUsageTargetId = nativeSubscriptionId
    nativeUsageQueued = true
    var visit = ++nativeUsageVisit
    subscriptionUsagePrompt.visible = true
    Qt.callLater(function() {
      if (visit !== root.nativeUsageVisit || !subscriptionUsagePrompt.visible) return
      root.requestNativeUsage()
    })
    return true
  }
  function requestNativeUsage() {
    nativeUsageQueued = false
    if (!opened || page !== "subscription" || !subscriptionUsagePrompt.visible
        || nativeUsageTargetId !== nativeSubscriptionId || nativeSubscription === null) return false
    return vless.requestNativeSubscriptionUsage()
  }
  function closeNativeUsage() {
    nativeUsageVisit++
    nativeUsageQueued = false
    if (subscriptionUsagePrompt) subscriptionUsagePrompt.visible = false
    nativeUsageTargetId = ""
    if (vless) vless.clearNativeSubscriptionUsage()
    Qt.callLater(function() {
      if (!root.opened || root.modalInputActive) return
      if (root.page === "subscription" && nativeSubscriptionUsage.visible && nativeSubscriptionUsage.enabled) nativeSubscriptionUsage.forceActiveFocus()
      else keyCatcher.forceActiveFocus()
    })
  }
  property string nativeSubscriptionId: ""
  readonly property var nativeSubscription: nativeView.subscriptions.find(function(s) { return s.id === nativeSubscriptionId }) || null
  property int nativeCursor: -1
  property var nativeCursorTarget: null
  onNativeCursorChanged: if (nativeCursor < 0) nativeCursorTarget = null
  property var nativeExpanded: ({})
  readonly property var nativeLifecyclePending: vless.nativePending
    && ["connect", "disconnect", "mode"].indexOf(vless.nativePending.action) >= 0 ? vless.nativePending : null
  readonly property var nativeView: {
    var view = NativePresentation.project(root.runtimePanelState !== "" ? null : vless.nativeSnapshot,
      vless.nativeObservation, vless.nativeSnapshotFailed, nativeLifecyclePending, vless.nativeOutcomeUnknown)
    if (root.runtimePanelState !== "") view.state = root.runtimePanelState
    return view
  }
  onNativeViewChanged: {
    if (nativeView.connected && !vless.nativePending && !vless.nativeOutcomeUnknown)
      nativePowerProfileId = nativeView.activeId
    syncNativeSubscriptionRows()
  }
  readonly property string nativeSwitchTarget: vless.nativeModeSwitching ? nativeModeLabel(vless.nativeModeTransition.targetMode) : ""
  readonly property bool nativeRealFailure: {
    if (vless.nativeOutcomeUnknown || vless.nativeSnapshotFailed) return true
    if (!vless.nativeSnapshot) return false
    if (vless.nativeSnapshot.lastKnownActual === "manualRecoveryRequired") return true
    if (vless.nativeSnapshot.lastKnownActual !== "failed") return false
    // Keep an old failure visible until a new connection request is admitted.
    return !vless.nativeConnectionTransition
      || vless.nativeSnapshot.revision > vless.nativeConnectionTransition.revision
  }
  readonly property string nativeTransitionKind: {
    if (runtimePanelState !== "") return ""
    if (vless.nativeRuntimeRefreshing) {
      if (vless.nativeOutcomeUnknown || (vless.nativeSnapshot
          && ["failed", "manualRecoveryRequired"].indexOf(vless.nativeSnapshot.lastKnownActual) >= 0)) return ""
      return "refreshState"
    }
    if (nativeRealFailure) return ""
    if (vless.nativeRefusalVerification !== null) return "refreshState"
    if (vless.nativeModeSwitching) return "mode"
    if (vless.nativeConnectionSwitching) {
      var action = vless.nativeConnectionTransition.action
      if (action === "disconnect" || action === "profile-delete") return "disconnect"
      if (action === "profile-rename" || action === "profile-replace") return "profileChange"
      return vless.nativeConnectionTransition.switchingProfile ? "server" : "connect"
    }
    if (vless.nativeSnapshot && ["starting", "reconnecting", "stopping"].indexOf(vless.nativeSnapshot.lastKnownActual) >= 0)
      return vless.nativeSnapshot.lastKnownActual
    return ""
  }
  readonly property bool nativeObservedTransitionStop: vless.nativeCanStop && vless.nativeFactsCurrent
    && (nativeTransitionKind === "starting" || nativeTransitionKind === "reconnecting")
    && nativeView.state === nativeTransitionKind
  // Acknowledged metadata work invalidates the joined observation briefly.
  // Its bounded refresh is neither a VPN failure nor Connected proof.
  readonly property bool nativeMetadataVerifying: vless.nativeMetadataTransition !== null
    && !vless.nativeMetadataTransition.failed && !vless.nativeOutcomeUnknown
    && vless.nativeActionCode === "" && !vless.nativeSnapshotFailed
    && vless.nativeSnapshot !== null
    && vless.nativeSnapshot.instanceId === vless.nativeMetadataTransition.instanceId
    && ["failed", "manualRecoveryRequired"].indexOf(vless.nativeSnapshot.lastKnownActual) < 0
    && !NativeSnapshot.coherent(vless.nativeSnapshot, vless.nativeObservation)
  readonly property bool nativeStatusWaiting: nativeTransitionKind !== "" || nativeMetadataVerifying
  readonly property string nativeTransitionTarget: {
    var transition = vless.nativeConnectionTransition
    if (!transition || transition.action !== "connect") return ""
    var profile = nativeView.profiles.find(function(p) { return p.id === transition.profileId })
    return profile ? profile.name : ""
  }
  readonly property string nativeTransitionTitle: nativeTransitionKind === "mode"
    ? textFor("native.modeSwitch.title", {mode:nativeSwitchTarget})
    : textFor("native.progress." + nativeTransitionKind, {name:nativeTransitionTarget})
  readonly property string nativeMetadataAction: vless.nativeConnectionSwitching
    && vless.nativeConnectionTransition.action.indexOf("profile-") === 0 ? ""
    : vless.nativePending && vless.nativeMetadataBusy
      ? vless.nativePending.action : vless.nativeMetadataTransition ? vless.nativeMetadataTransition.action : ""
  readonly property string nativeMetadataTargetId: vless.nativePending && vless.nativeMetadataBusy
    ? vless.nativePending.targetId || "" : vless.nativeMetadataTransition ? vless.nativeMetadataTransition.targetId || "" : ""
  readonly property string nativeMetadataText: nativeMetadataAction.indexOf("subscription-") === 0
    ? textFor(vless.nativeMetadataTransition && vless.nativeMetadataTransition.failed ? "native.progress.refreshState"
      : nativeMetadataAction === "subscription-refresh" ? "native.progress.subscriptionRefresh" : "native.progress.subscriptionSave")
    : vless.nativeMetadataTransition && vless.nativeMetadataTransition.failed ? textFor("native.progress.refreshState")
    : textFor(nativeMetadataAction.indexOf("profile-") === 0 ? "native.progress.profileSave" : "native.progress.settingsSave")
  readonly property var nativeActiveProfile: NativePresentation.activeProfile(nativeView)
  readonly property var nativeActionProfile: nativeView.profiles.find(function(p) { return p.id === root.nativeSelectedProfile }) || null
  readonly property var nativeIpc: NativePresentation.ipc(vless.nativeSnapshot, vless.nativeObservation,
    vless.nativeSnapshotFailed, vless.nativePending, vless.nativeOutcomeUnknown)
  readonly property var nativeRows: buildNativeRows()
  onNativeRowsChanged: {
    syncNativeProfileRows()
    reconcileNativeCursor()
  }
  ListModel { id: nativeProfileModel }
  ListModel { id: nativeSubscriptionModel }
  Component.onCompleted: {
    syncNativeProfileRows()
    syncNativeSubscriptionRows()
  }
  property var nativeSettingsControl: null
  property var nativePowerControl: null

  function syncNativeProfileRows() {
    if (!nativeProfileModel || !nativeRows) return
    NativePresentation.reconcileRows(nativeProfileModel, nativeRows, function(row) {
      return row.kind === "profile" ? "profile:" + row.profile.id : "subscription:" + row.subscription.id
    })
  }

  function syncNativeSubscriptionRows() {
    if (!nativeSubscriptionModel || !nativeView) return
    NativePresentation.reconcileRows(nativeSubscriptionModel, nativeView.subscriptions, function(row) { return row.id })
  }

  function nativeRecord(profile) {
    return {uuid:profile.id, name:profile.name, protocol:profile.protocol, favorite:profile.favorite, managed:profile.subscriptionId !== ""}
  }

  function nativeEmptyProfilesText() {
    if (root.runtimePanelState !== "" && root.runtimePanelState !== "unavailable") return textFor("native.profiles.after_start")
    if (!vless.nativeSnapshot || vless.nativeSnapshotFailed)
      return textFor("native.profiles.unavailable")
    if (page === "subscription" && !nativeSubscription)
      return textFor("native.profiles.subscription_missing")
    if (nativeProtocolFilter !== "") return textFor("profiles.no_filter_match")
    if (profileFilter !== "")
      return textFor("profiles.no_match", {query:profileFilter})
    return textFor(page === "subscription"
      ? "native.profiles.subscription_empty" : "native.profiles.empty")
  }

  function runtimeDataUnavailableText() {
    return textFor(root.runtimePanelState === "unavailable"
      ? "native.state.unavailable" : "native.profiles.after_start")
  }

  function nativeEmptySubscriptionsText() {
    if (vless.nativeSnapshotFailed)
      return textFor("native.subscriptions.unavailable")
    if (!vless.nativeSnapshot)
      return textFor("native.subscriptions.loading")
    return textFor("native.subscriptions.empty")
  }

  function buildNativeRows() {
    var profiles = NativePresentation.filtered(nativeView.profiles, profileFilter, nativeProtocolFilter)
    if (page === "subscription") return sortNativeProbeProfiles(profiles.filter(function(p) {
      return p.subscriptionId === nativeSubscriptionId
    }), nativeSubscriptionId).map(function(p) { return {kind:"profile", profile:p} })
    var rows = []
    profiles.filter(function(p) { return p.subscriptionId === "" }).forEach(function(p) { rows.push({kind:"profile", profile:p}) })
    nativeView.subscriptions.forEach(function(subscription) {
      var children = profiles.filter(function(p) { return p.subscriptionId === subscription.id })
      if (nativeFiltersActive() && children.length === 0) return
      var expanded = nativeFiltersActive() || nativeExpanded[subscription.id] === true
      rows.push({kind:"subscription", subscription:subscription, expanded:expanded, count:children.length})
      if (expanded) children.forEach(function(p) { rows.push({kind:"profile", profile:p}) })
    })
    return rows
  }

  function nativeFiltersActive() {
    return profileFilter !== "" || nativeProtocolFilter !== ""
  }

  function nativeFilterSummary() {
    if (!vless.nativeSnapshot || vless.nativeSnapshotFailed || root.runtimePanelState !== "") return ""
    var all = nativeView.profiles.filter(function(profile) {
      return page !== "subscription" || profile.subscriptionId === nativeSubscriptionId
    })
    if (page === "subscription" && !nativeSubscription) return ""
    var matching = NativePresentation.filtered(all, profileFilter, nativeProtocolFilter)
    return textFor("profiles.filter_count", {matched:matching.length, total:all.length})
  }

  function nativeAvailableProtocols() {
    if (root.runtimePanelState !== "" || !vless.nativeSnapshot || vless.nativeSnapshotFailed
        || (page !== "main" && page !== "subscription")
        || (page === "subscription" && !nativeSubscription)) return []
    return NativePresentation.availableProtocols(nativeView.profiles.filter(function(profile) {
      return page !== "subscription" || profile.subscriptionId === nativeSubscriptionId
    }))
  }

  function reconcileNativeProtocolFilter() {
    if (nativeProtocolOptions.length <= 1 || nativeProtocolOptions.indexOf(nativeProtocolFilter) < 0)
      nativeProtocolFilter = ""
  }

  function collapseNativeProtocolChooser() {
    if (!vless.nativeOwner || root.bootstrapRequired || root.modalInputActive
        || (page !== "main" && page !== "subscription") || !nativeProtocolChoices.expanded) return false
    nativeProtocolChoices.collapse(false)
    return true
  }

  function setNativeProtocolFilter(protocol) {
    if (root.runtimePanelState !== "" || !vless.nativeSnapshot || vless.nativeSnapshotFailed
        || (protocol !== "" && (nativeProtocolOptions.length <= 1 || nativeProtocolOptions.indexOf(protocol) < 0))) return false
    nativeProtocolFilter = protocol
    nativeCursor = -1
    return true
  }

  function resetNativeFilters() {
    profileFilter = ""
    nativeProtocolFilter = ""
    nativeCursor = -1
  }

  function sortNativeProbeProfiles(profiles, subscriptionId) {
    var mode = subscriptionSortMode(subscriptionId)
    if (mode === "default") return profiles
    return profiles.slice().sort(function(a, b) {
      if ((a.id === nativeView.activeId) !== (b.id === nativeView.activeId)) return a.id === nativeView.activeId ? -1 : 1
      if (a.favorite !== b.favorite) return a.favorite ? -1 : 1
      var ar = vless.probeResult(a.id), br = vless.probeResult(b.id)
      var aRank = ar && ar.reachable ? 0 : 1, bRank = br && br.reachable ? 0 : 1
      if (aRank !== bRank) return aRank - bRank
      if (aRank === 0 && ar.latencyMs !== br.latencyMs) return mode === "pingDesc" ? br.latencyMs - ar.latencyMs : ar.latencyMs - br.latencyMs
      return a.name < b.name ? -1 : a.name > b.name ? 1 : 0
    })
  }

  function nativeProbeLabel(profileId) {
    var result = vless.probeResult(profileId)
    if (result === null) return ""
    return result.reachable ? textFor("native.probe.https_delay", {ms:result.latencyMs})
      : textFor(result.resolved ? "native.probe.https_failed" : "native.probe.dns_failed")
  }

  function sortNativeProbeResults() {
    var next = Object.assign({}, subscriptionSortModes)
    next[nativeSubscriptionId] = subscriptionSortMode(nativeSubscriptionId) === "pingAsc" ? "pingDesc" : "pingAsc"
    subscriptionSortModes = next
    nativeCursor = -1
  }

  function toggleNativeSubscription(id) {
    // Search exposes every matching child. Do not silently change the saved
    // expansion preference when no collapse can be visible.
    if (nativeFiltersActive()) return
    var next = Object.assign({}, nativeExpanded)
    next[id] = !next[id]
    nativeExpanded = next
  }

  function nativeSubscriptionToggleTooltip(row) {
    if (!row || row.kind !== "subscription") return ""
    if (nativeFiltersActive()) return textFor("native.subscriptions.search_expanded")
    return safeTooltip(textFor(row.expanded
      ? "native.subscriptions.collapse" : "native.subscriptions.expand",
      {name:row.subscription.name}))
  }

  function browseNativeSubscription(id) {
    if (!nativeView.subscriptions.some(function(s) { return s.id === id })) return false
    profileFilter = ""
    nativeProtocolFilter = ""
    nativeSubscriptionId = id
    page = "subscription"
    nativeCursor = -1
    nativeFlick.contentY = 0
    // Opening the list destroys its focused Open button. Restore keyboard
    // navigation after delegates settle, without stealing focus on another page.
    Qt.callLater(function() {
      if (root.page === "subscription" && root.nativeSubscriptionId === id)
        keyCatcher.forceActiveFocus()
    })
    return true
  }

  function setNativeCursor(index) {
    nativeCursor = index
    var row = nativeRows[index]
    nativeCursorTarget = row ? {kind:row.kind, id:row.kind === "profile" ? row.profile.id : row.subscription.id} : null
    if (row && row.kind === "profile") nativeSelectedProfile = row.profile.id
  }

  function reconcileNativeCursor() {
    if (nativeCursor < 0 || nativeCursorTarget === null) { nativeCursor = -1; return }
    var target = nativeCursorTarget
    nativeCursor = nativeRows.findIndex(function(row) {
      return row.kind === target.kind && (row.kind === "profile" ? row.profile.id : row.subscription.id) === target.id
    })
  }

  function moveNativeCursor(direction) {
    if ((page !== "main" && page !== "subscription") || nativeRows.length === 0 || direction === 0) return
    reconcileNativeCursor()
    setNativeCursor(nativeCursor < 0 ? (direction < 0 ? nativeRows.length - 1 : 0)
      : Math.max(0, Math.min(nativeRows.length - 1, nativeCursor + direction)))
    var item = nativeProfiles.itemAt(nativeCursor)
    if (item) scrollPanelControlIntoView(item)
  }

  function handleNativeNavigationKey(event) {
    // Keys bubble here from focused native buttons, while PanelKeyCatcher is
    // deliberately blocked by panelTabFocusActive. Editors keep their keys.
    if (!vless.nativeOwner || nativeSearch.activeFocus || root.modalInputActive) return
    if (event.key === Qt.Key_Up || event.key === Qt.Key_Down) {
      var direction = event.key === Qt.Key_Up ? -1 : 1
      if (page === "main" || page === "subscription") {
        root.moveNativeCursor(direction)
        keyCatcher.forceActiveFocus()
      } else root.focusPanelControl(direction)
      event.accepted = true
    } else if (event.key === Qt.Key_Tab || event.key === Qt.Key_Backtab || event.key === Qt.Key_Escape) {
      root.handlePanelControlKey(event)
    }
  }

  function activateNativeCursor() {
    reconcileNativeCursor()
    if ((page !== "main" && page !== "subscription") || nativeCursor < 0 || nativeCursor >= nativeRows.length) return
    var row = nativeRows[nativeCursor]
    if (row.kind === "subscription") toggleNativeSubscription(row.subscription.id)
    else {
      nativeSelectedProfile = row.profile.id
      nativeActivateProfile(row.profile.id)
    }
  }

  function nativeActivateProfile(id) {
    var profile = nativeView.profiles.find(function(p) { return p.id === id })
    if (!profile) return false
    if (nativeView.connected && nativeView.activeId === id)
      return vless.requestNativeAction("disconnect", "", "")
    if (!vless.nativeCanAct || profile.missing || profile.compatibilityIssue) return false
    if (root.coreComponentMissing) return false
    if (nativeView.connected || nativeView.state === "disconnected")
      return vless.requestNativeAction("connect", id, nativeView.mode)
    return false
  }

  function nativeModeLabel(mode) {
    return textFor(mode === "rule" ? "mode.routing" : mode === "global" ? "mode.full_vpn" : "mode.direct")
  }

  function nativePowerTarget() {
    // The store also uses Last as a compatibility pointer and can repair it
    // to another profile on deletion. Only a verified connection seen here
    // is eligible for a one-step reconnect.
    var id = nativePowerProfileId || nativeView.lastProfileId
    return nativeView.profiles.find(function(profile) { return profile.id === id && !profile.missing && !profile.compatibilityIssue }) || null
  }

  function nativePowerAction() {
    if (modalInputActive || vless.nativeOutcomeUnknown) return ""
    if (vless.nativeCanTargetedStop || nativeObservedTransitionStop) return "disconnect"
    if (nativeTransitionKind !== "") return ""
    if (nativeView.connected) return vless.nativeCanStop ? "disconnect" : ""
    if (!vless.nativeCanAct || coreComponentMissing || nativeView.state !== "disconnected" || !nativePowerTarget()) return ""
    return nativePowerProfileId ? "connect" : "confirm"
  }

  function nativeToggleConnection() {
    var action = nativePowerAction()
    if (action === "") return false
    nativePowerConfirmationStale = false
    if (action === "disconnect") {
      if (!vless.nativeCanTargetedStop && nativeView.activeId) nativePowerProfileId = nativeView.activeId
      return vless.requestNativeAction("disconnect", "", "")
    }
    var profile = nativePowerTarget()
    if (action === "connect") return nativeActivateProfile(profile.id)
    var snapshot = vless.nativeSnapshot
    if (!snapshot) return false
    if (!opened) root.open()
    nativePendingPowerTarget = {id:profile.id, name:profile.name,
      instanceId:snapshot.instanceId, revision:snapshot.revision}
    return true
  }

  function confirmNativePowerTarget() {
    var choice = nativePendingPowerTarget
    nativePendingPowerTarget = null
    var profile = nativePowerTarget()
    var snapshot = vless.nativeSnapshot
    if (!choice || !profile || profile.id !== choice.id || !snapshot
        || snapshot.instanceId !== choice.instanceId || snapshot.revision !== choice.revision
        || nativeView.state !== "disconnected" || vless.nativeOutcomeUnknown
        || !nativeActivateProfile(choice.id)) {
      nativePowerConfirmationStale = true
      return false
    }
    return true
  }

  function nativeLocalStatus() {
    // QML bindings can briefly observe the old derived flag while a new
    // observation is being assigned. Never dereference missing live facts.
    if (!vless.nativeFactsCurrent || !vless.nativeObservation || !vless.nativeObservation.facts)
      return textFor("native.localUnverified")
    var facts = vless.nativeObservation.facts
    if (!facts.ownedCoreRunning) return textFor("native.localStopped", {count:facts.visibleTunCount})
    if (facts.ownedControllerConfigVerified) return textFor("native.localReady")
    return textFor("native.localUnverified")
  }

  function routingSourceText() {
    var source = vless.routing.source
    if (vless.activeRoutingPreset) source = vless.activeRoutingPreset.id
    if (source === "roscomvpn" || source === "roscomvpn-default")
      return textFor("routing.source.russia")
    if (source === "china" || source === "china-cn-direct")
      return textFor("routing.source.china")
    if (source === "iran" || source === "iran-ir-direct")
      return textFor("routing.source.iran")
    if (source === "custom") return textFor("routing.source.custom")
    if (source === "basic") return textFor("routing.source.basic")
    if (source === "none") return textFor("routing.source.none")
    return textFor("routing.source.unavailable")
  }

  function routingTitleText() {
    return vless.routing.mode === "rule"
      ? routingSourceText() + " · " + routingModeText(vless.routing.mode)
      : routingModeText(vless.routing.mode)
  }

  function routingSummaryText() {
    var route = vless.routing
    if (route.mode === "global") return textFor("routing.summary.global")
    if (route.mode === "direct") return textFor("routing.summary.direct")
    if (route.mode !== "rule") return textFor("routing.summary.unavailable")
    if (route.source === "roscomvpn")
      return textFor("routing.summary.russia", { count: localizedCount("rule_set", route.providerCount) })
    if (route.source === "china")
      return textFor("routing.summary.china", { count: localizedCount("rule_set", route.providerCount) })
    if (route.source === "iran")
      return textFor("routing.summary.iran", { count: localizedCount("rule_set", route.providerCount) })
    if (route.source === "basic")
      return textFor("routing.summary.basic", { count: localizedCount("rule", route.ruleCount) })
    if (route.source === "custom")
      return textFor("routing.summary.custom", {
        rules: localizedCount("rule", route.ruleCount),
        sets: localizedCount("rule_set", route.providerCount)
      })
    if (route.source === "none") return textFor("routing.summary.none")
    return textFor("routing.summary.unavailable")
  }

  function routingPresetCountryText(preset) {
    if (!preset) return ""
    if (preset.id === "roscomvpn-default") return textFor("routing.source.russia")
    if (preset.id === "china-cn-direct") return textFor("routing.source.china")
    if (preset.id === "iran-ir-direct") return textFor("routing.source.iran")
    return preset.country
  }

  function routingPresetSummaryText(preset) {
    if (!preset) return ""
    if (preset.id === "roscomvpn-default") return textFor("routing.preset.russia")
    if (preset.id === "china-cn-direct") return textFor("routing.preset.china")
    if (preset.id === "iran-ir-direct") return textFor("routing.preset.iran")
    return preset.summary
  }

  function startupSummaryText() {
    if (!vless.startup.enabled) return textFor("startup.off")
    if (!vless.startup.configured) return textFor("startup.legacy")
    var target = vless.startup.target === "last"
      ? textFor("startup.last_used")
      : (vless.startupProfile ? vless.startupProfile.name : textFor("startup.unavailable"))
    return textFor("startup.summary", {
      target: target,
      mode: vless.startup.mode === "global" ? textFor("mode.full_vpn") : textFor("mode.routing")
    })
  }

  function nativeStartupSummaryText() {
    // Stored preferences only, never evidence of an enabled login service.
    if (!vless.nativeOwner || vless.nativeSnapshotFailed || !vless.nativeSnapshot)
      return textFor("native.startup.unavailable")
    var startup = vless.nativeSnapshot.startup
    if (!startup || !startup.configured) return textFor("native.startup.unconfigured")
    if (!startup.enabled) return textFor("startup.off")
    return textFor("startup.summary", {
      target: textFor(startup.target === "last" ? "startup.last_used" : "native.startup.specific"),
      mode: textFor(startup.mode === "global" ? "mode.full_vpn" : "mode.routing")
    })
  }

  readonly property color foreground: bar ? bar.foreground : Commons.Color.foreground
  readonly property color urgent: bar ? bar.urgent : Commons.Color.urgent
  readonly property color dim: Qt.darker(foreground, 1.55)
  // Deliberately distinct from the often near-white theme accent: these are
  // data-series colors, shared by the legend and chart. Saturation keeps the
  // two paths legible in a small panel without borrowing the urgent red.
  readonly property color trafficRxColor: "#55d6be"
  readonly property color trafficTxColor: "#c792ea"
  readonly property string fontFamily: bar ? bar.fontFamily : Style.font.family
  readonly property color iconColor: (vless.nativeOwner ? nativeView.connected : vless.active) ? foreground : dim
  // Keep the tiny bar mark to a clean silhouette; the link detail is readable
  // only at the hero's display size. Both use Material Design glyphs from the
  // same Nerd Font vocabulary as Omarchy's stock widgets. State changes the
  // silhouette as well as color for low-contrast themes.
  readonly property string barDisconnectedIcon: "󰒙"
  readonly property string barConnectedIcon: "󰒘"
  readonly property string heroDisconnectedIcon: "󰴴"
  readonly property string heroConnectedIcon: "󰴳"
  // Octicons shield-x has a deliberately heavier X than the Material alert
  // mark, so the failure state survives the bar's small pixel size.
  readonly property string problemIcon: ""
  readonly property string transitionIcon: "󰑓"
  readonly property string barStatusIcon: runtimePanelState === "appStopped" ? barDisconnectedIcon : runtimePanelState === "appStarting" ? transitionIcon : vless.nativeOwner ? (nativeStatusWaiting ? transitionIcon : nativeView.connected ? barConnectedIcon : nativeView.state === "disconnected" ? barDisconnectedIcon : problemIcon) : vless.lastError !== ""
    ? problemIcon
    : (vless.active ? barConnectedIcon : barDisconnectedIcon)
  readonly property string heroStatusIcon: runtimePanelState === "appStopped" ? heroDisconnectedIcon : runtimePanelState === "appStarting" ? transitionIcon : vless.nativeOwner ? (nativeStatusWaiting ? transitionIcon : nativeView.connected ? heroConnectedIcon : nativeView.state === "disconnected" ? heroDisconnectedIcon : problemIcon) : vless.lastError !== ""
    ? problemIcon
    : (vless.active ? heroConnectedIcon : heroDisconnectedIcon)
  // Urgent trumps everything: a failed operation or an externally dropped
  // tunnel must be visible without opening the panel.
  readonly property color barIconColor: runtimePanelState === "appStopped" ? Qt.darker(barForeground, 1.55) : runtimePanelState === "appStarting" ? Commons.Color.accent : vless.nativeOwner ? (nativeStatusWaiting ? Commons.Color.accent : nativeView.connected ? barForeground : nativeView.state === "disconnected" ? Qt.darker(barForeground, 1.55) : (bar ? bar.urgent : Commons.Color.urgent)) : vless.lastError !== ""
    ? (bar ? bar.urgent : Commons.Color.urgent)
    : (vless.active ? barForeground : Qt.darker(barForeground, 1.55))
  readonly property string toggleHint: vless.active
    ? textFor("action.disconnect")
    : (vless.toggleTarget !== "" ? textFor("action.connect") + " " + vless.toggleTarget
      : textFor("action.connect"))
  readonly property bool headerHasCursor: cursorActive && focusSection === "header" && vless.profiles.length > 0
  readonly property bool panelTabFocusActive: {
    var targets = root.panelTabTargets()
    for (var i = 0; i < targets.length; i++) {
      if (targets[i] && targets[i].activeFocus) return true
    }
    return false
  }
  readonly property string barTooltip: {
    if (vless.nativeOwner && nativeTransitionKind !== "") return "OmaVLESS · " + nativeTransitionTitle
    if (vless.nativeOwner) return "OmaVLESS · " + textFor("native.state." + nativeView.state)
    if (vless.lastError !== "") return vless.plainText("OmaVLESS · " + visibleErrorText(), 180)
    if (!vless.active) {
      var down = "OmaVLESS · " + textFor("status.disconnected")
      return vless.hasRoutingConflict ? down + " · Possible conflict: " + vless.conflictSummary : down
    }
    var line = vless.primaryName + " · " + vless.routingTitle
    if (vless.exitIp !== "") line += " · " + vless.exitIp
    if (vless.hasRoutingConflict) line += " · Possible conflict: " + vless.conflictSummary
    return vless.plainText(line, 220)
  }
  readonly property string mihomoInstallCommand: "omarchy pkg aur add mihomo-bin"
  readonly property string filePickerInstallCommand: "omarchy pkg add zenity"
  readonly property string profileEditorInstallCommand: "omarchy pkg add zenity"
  readonly property string qrEncoderInstallCommand: "omarchy pkg add qrencode"
  readonly property string mihomoCapabilityCommand: "sudo setcap cap_net_admin,cap_net_raw,cap_net_bind_service=+ep "
    + (vless.coreSetup.path !== "" ? Util.shellQuote(vless.coreSetup.path)
      : '"$(command -v mihomo)"')
  readonly property string mihomoVerifyCommand: "mihomo -v && getcap "
    + (vless.coreSetup.path !== "" ? Util.shellQuote(vless.coreSetup.path)
      : '"$(command -v mihomo)"')

  // Omarchy's shared tooltip components render AutoText. Keep the safety
  // boundary at the sink as well as in Service's public-data decoder so a
  // future adapter cannot turn provider metadata into rich-text markup.
  function safeTooltip(value, maximum) {
    return vless.plainText(value, maximum === undefined ? 512 : maximum)
  }

  function formatUptime(seconds) {
    var total = Math.max(0, Math.floor(Number(seconds) || 0))
    if (total < 60) return "<1m"
    var minutes = Math.floor(total / 60)
    if (minutes < 60) return minutes + "m"
    var hours = Math.floor(minutes / 60)
    if (hours < 24) return hours + "h " + (minutes % 60) + "m"
    return Math.floor(hours / 24) + "d " + (hours % 24) + "h"
  }

  function profileMatches(profile, subscription, query) {
    if (query === "") return true
    var fields = [profile.name, profile.rawName, profile.server, profile.sourceName]
    if (subscription) fields.push(subscription.name, subscription.rawName)
    for (var i = 0; i < fields.length; i++) {
      if (String(fields[i] || "").toLowerCase().indexOf(query) >= 0) return true
    }
    return false
  }

  readonly property string importNameClean: importDialog.value.trim()
  readonly property bool importNameValid: vless.isValidName(importNameClean)
  // Importing under the same display name edits that profile in place.
  readonly property int importNameCount: !importNameValid ? 0 : vless.nativeOwner
    ? (vless.nativeSnapshot ? vless.nativeSnapshot.profiles.filter(function(p) { return p.name === root.importNameClean }).length : 0)
    : vless.countByName(importNameClean)
  readonly property bool importReplaces: !vless.nativeOwner && importNameCount === 1
  // Several existing profiles use the typed name — "replace" cannot
  // know which one is meant, so the import is refused under this name.
  readonly property bool importAmbiguous: vless.nativeOwner ? importNameCount > 0 : importNameCount > 1
  readonly property bool importAccepted: importNameValid && !importAmbiguous
  readonly property var importReplaceTarget: importReplaces ? vless.findByName(importNameClean) : null
  readonly property string importSourceLabel: importKind === "native-entry" ? textFor("import.profile_title") : importKind === "native-file" ? textFor("native.importFile") : importKind === "native-clipboard" || importKind === "text"
    ? textFor("import.from_clipboard")
    : textFor("import.from_file", { name: String(importPayload).split("/").pop() })
  readonly property string importHintText: vless.nativeOwner
    ? (vless.nativeImportCode !== "" ? nativeImportErrorText() : !importNameValid ? textFor("rename.invalid_name") : importNameCount > 0
       ? textFor("rename.duplicate", {name:importNameClean}) : textFor("native.importName", {name:importNameClean})) : !importNameValid
    ? "Use a non-empty name up to 80 characters"
    : (importAmbiguous
      ? importNameCount + " profiles use the name " + importNameClean + " — pick another name"
      : (importReplaces
        ? "Replaces the existing profile " + (importReplaceTarget ? importReplaceTarget.name : importNameClean)
        : "Imports as profile " + importNameClean))

  // Rename touches the local display label only, so spaces are
  // fine. Duplicates are refused: every name-based entry point in the
  // widget treats an ambiguous name as an error, so don't let one be made.
  readonly property string renameClean: renameWindow.value.trim()
  function requestFileExport(profile) {
    if (profile && vless.startNativeExportPicker(profile, root.uiLocale)) root.close()
  }
  function requestReportExport() {
    if (vless.startNativeExportPicker(null, root.uiLocale)) root.close()
  }
  readonly property bool renameNameValid: vless.isValidName(renameClean)
  readonly property bool renameDuplicate: renameClean !== ""
    && (pendingRename === null || renameClean !== pendingRename.name)
    && (vless.nativeOwner
      ? !!(vless.nativeSnapshot && vless.nativeSnapshot.profiles.some(function(p) { return p.name === root.renameClean && (!root.pendingRename || p.id !== root.pendingRename.uuid) }))
      : vless.countByName(renameClean) > 0)
  readonly property bool renameAccepted: pendingRename !== null && renameNameValid && !renameDuplicate
  readonly property string renameHint: !renameNameValid
    ? textFor("rename.invalid_name")
    : (renameDuplicate
      ? textFor("rename.duplicate", { name: renameClean })
      : textFor("rename.link_unchanged"))

  readonly property string subscriptionNameClean: subscriptionPrompt.nameValue.trim()
  readonly property string subscriptionUrlClean: subscriptionPrompt.urlValue.trim()
  readonly property bool subscriptionNameValid: vless.isValidName(subscriptionNameClean)
  readonly property bool subscriptionUrlValid: subscriptionImportFile !== ""
    || /^https?:\/\/[^\s]+$/i.test(subscriptionUrlClean)
  readonly property bool subscriptionAccepted: subscriptionNameValid && subscriptionUrlValid
    && (!vless.nativeOwner || (vless.nativeSubscriptionCurrent() && !vless.nativePending))
  readonly property bool nativeSubscriptionStale: {
    var draft = vless.nativeSubscriptionDraft
    var snapshot = vless.nativeSnapshot
    return vless.nativeOwner && !!draft && !!snapshot && !draft.unresolved
      && !vless.nativePending && !vless.nativeOutcomeUnknown
      && (draft.instanceId !== snapshot.instanceId || draft.revision !== snapshot.revision)
  }
  property var nativeSubscriptionRecovery: null
  readonly property bool nativeSubscriptionCanRestore: !!nativeSubscriptionRecovery
    && vless.nativeOwner && vless.nativeSubscriptionCurrent()
    && vless.nativeSubscriptionDraft.id === nativeSubscriptionRecovery.id
    && !vless.nativePending && !vless.nativeOutcomeUnknown
  readonly property string subscriptionHint: vless.nativeOwner
    ? (nativeSubscriptionStale ? textFor("native.subscription.stale")
      : vless.nativeSubscriptionCode !== "" ? nativeSubscriptionResultText()
      : textFor("native.subscription.private")) : vless.subscriptionError !== ""
    ? vless.subscriptionError
    : (!subscriptionNameValid
    ? "Use a non-empty provider name up to 80 characters"
    : (subscriptionImportFile !== ""
      ? "URL validated from the selected file and kept private"
    : (!subscriptionUrlValid
      ? "Use the http:// or https:// URL supplied by your provider"
      : "URL stays private and is shown only in this editor")))

  function recoverNativeSubscriptionEdits() {
    if (nativeSubscriptionStale) {
      nativeSubscriptionRecovery = {id:vless.nativeSubscriptionDraft.id,
        name:subscriptionPrompt.nameValue, url:subscriptionPrompt.urlValue}
      vless.cancelNativeSubscription()
      subscriptionPrompt.dismiss()
      keyCatcher.forceActiveFocus()
    } else if (nativeSubscriptionCanRestore) {
      subscriptionPrompt.restoreFields(nativeSubscriptionRecovery.name, nativeSubscriptionRecovery.url)
      nativeSubscriptionRecovery = null
    }
  }

  function openSubscriptions() {
    if (vless.nativeOwner) { nativeSubscriptionId = ""; profileFilter = ""; nativeProtocolFilter = ""; page = "subscriptions"; nativeFlick.contentY = 0; return true }
    if (!vless.supports("subscriptions")) return
    page = "subscriptions"
    cursorActive = false
    subscriptionIndex = Math.max(0, Math.min(subscriptionIndex, vless.subscriptions.length - 1))
    if (!vless.probingProfiles) vless.clearSubscriptionMessage()
    if (panelFlick) panelFlick.contentY = 0
  }

  function closeSubscriptions() {
    if (vless.nativeOwner) vless.cancelNativeSubscription()
    page = "main"
    pendingSubscriptionDelete = null
    editingSubscription = null
    subscriptionImportFile = ""
    subscriptionPrompt.dismiss()
  }

  function openSettings() {
    if (vless.nativeOwner) { page = "settings"; nativeFlick.contentY = 0; vless.refreshNativeDesktopCapabilities(); return true }
    page = "settings"
    cursorActive = false
    if (settingsFlick) settingsFlick.contentY = 0
  }

  function openOnboarding(step) {
    if (removeReview.visible || removeReview.terminalOpened) return false
    if (vless.nativeOwner && (!vless.nativeSnapshot || vless.nativeSnapshotFailed || vless.nativePending)) return false
    onboardingDismissed = false
    onboardingWizard.openAt(step || 1)
    if (vless.nativeOwner) {
      vless.refreshNativeDesktopCapabilities()
      setupPage.check()
    }
    return true
  }

  function reviewComponentSetup() {
    // Navigation only. The existing controller rechecks and confirms effects.
    dismissOnboarding()
    page = "main"
    componentSetupReview = true
    setupFlick.contentY = 0
    setupPage.check()
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  function syncNativeOnboarding() {
    if (removeReview.visible || removeReview.terminalOpened) return
    if (!vless.nativeOwner || !vless.nativeSnapshot || vless.nativeSnapshotFailed || !root.opened) return
    if (vless.nativeStatusRefreshing) return
    if (nativeOnboardingCompletionPending !== null) {
      if (vless.nativePending || vless.nativeActionRunning || vless.nativeOutcomeUnknown) return
      if (vless.nativeActionCode !== "") {
        onboardingCompletionTimeout.stop()
        nativeOnboardingCompletionPending = null
        nativeOnboardingCompletionUnconfirmed = true
        if (!onboardingWizard.visible) openOnboarding(3)
        return
      }
      var completion = nativeOnboardingCompletionPending
      if (vless.nativeSnapshot.instanceId === completion.instanceId
          && vless.nativeSnapshot.revision >= completion.revision
          && vless.nativeSnapshot.onboardingComplete) {
        onboardingCompletionTimeout.stop()
        nativeOnboardingCompletionPending = null
        nativeOnboardingCompletionUnconfirmed = false
        dismissOnboarding()
      } else if (vless.nativeFactsCurrent && !vless.nativeMetadataBusy) {
        // Recovery acknowledgement or a new owner is not proof that Finish
        // succeeded. Release the local wait, leaving a deliberate retry.
        onboardingCompletionTimeout.stop()
        nativeOnboardingCompletionPending = null
        nativeOnboardingCompletionUnconfirmed = true
        if (!onboardingWizard.visible) openOnboarding(3)
      }
      return
    }
    if (nativeOnboardingPresetPending !== "" && !vless.nativePending && !vless.nativeOutcomeUnknown) {
      var presetRejected = vless.nativeActionCode !== "" || (vless.nativeMetadataErrorAction === "routing-preset" && vless.nativeMetadataErrorCode !== "")
      if (!presetRejected && onboardingWizard.visible && vless.nativeSnapshot.routing.storedPreset === nativeOnboardingPresetPending)
        onboardingWizard.step = 3
      if (presetRejected || vless.nativeSnapshot.routing.storedPreset === nativeOnboardingPresetPending)
        nativeOnboardingPresetPending = ""
    }
    if (!vless.nativeSnapshot.onboardingComplete && !onboardingDismissed && !onboardingWizard.visible
        && !vless.nativePending && !vless.nativeImportBusy && !importDialog.visible && !importEntryPrompt.visible && !bundleImportPrompt.visible && !subscriptionPrompt.visible)
      openOnboarding(nativeOnboardingCompletionUnconfirmed ? 3 : 1)
  }

  function chooseOnboardingPreset(preset) {
    if (!vless.useRoutingPreset(preset, false)) return false
    if (vless.nativeOwner) nativeOnboardingPresetPending = preset
    else onboardingWizard.step = 3
    return true
  }

  function dismissOnboarding() {
    onboardingDismissed = true
    nativeOnboardingPresetPending = ""
    onboardingWizard.dismiss()
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  function finishOnboarding() {
    if (vless.nativeOwner) {
      if ((nativeOnboardingCompletionPending !== null && !nativeOnboardingCompletionUnconfirmed) || !vless.nativeSnapshot) return
      nativeOnboardingCompletionUnconfirmed = false
      nativeOnboardingCompletionPending = {instanceId:vless.nativeSnapshot.instanceId,
        revision:vless.nativeSnapshot.revision}
      if (!vless.completeOnboarding()) nativeOnboardingCompletionPending = null
      else onboardingCompletionTimeout.restart()
      return
    }
    if (vless.completeOnboarding()) dismissOnboarding()
  }

  function markOnboardingCompletionUnconfirmed() {
    if (nativeOnboardingCompletionPending === null) return
    // Bound the local spinner, not the native operation. Preserve its fence
    // for a late confirmed result; unknown/pending still blocks any new action.
    nativeOnboardingCompletionUnconfirmed = true
  }

  function saveStartup(enabled, target, profileId, mode) {
    if (!vless.configureStartup(enabled, target, profileId, mode)) return
    startupPrompt.dismiss()
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  function openRoutingTools() {
    routingToolsPrompt.openTools()
    vless.loadCustomRules()
  }

  function nativeProviderUpdateDescription() {
    if (root.runtimePanelState !== "") return root.runtimeDataUnavailableText()
    var job = vless.nativeBatchJob
    if (!job || job.kind !== "providers") return root.textFor("settings.rules_automatic")
    var status = root.textFor("native.batch." + (vless.nativeBatchUnknown ? "unknown" : job.state))
      + " · " + root.textFor("native.batch.progress", {completed:job.completed, total:job.total})
    var code = vless.nativeBatchErrorCode || (job.errorCode ? "error." + job.errorCode : "")
    return code ? status + "\n" + root.textFor(code) : status
  }

  function closeRoutingTools() {
    routingToolsPrompt.dismiss()
    Qt.callLater(function() {
      if (root.opened && root.page === "settings" && vless.nativeOwner
          && nativeRoutingToolsSetting.focusTarget && nativeRoutingToolsSetting.focusTarget.enabled)
        nativeRoutingToolsSetting.focusTarget.forceActiveFocus()
      else keyCatcher.forceActiveFocus()
    })
  }

  function closeSettings() {
    page = "main"
  }

  function openHelp(section, returnFocus) {
    helpReturnFocus = returnFocus || null
    helpPrompt.openHelp(section)
  }

  function openRemoval(returnFocus) {
    if (!root.opened || removeReview.visible) return
    removalReturnFocus = returnFocus || null
    removeReview.openReview()
  }

  function closeRemoval() {
    if (removeReview.terminalOpened) { root.close(); return }
    removeReview.dismiss()
    var target = removalReturnFocus
    removalReturnFocus = null
    root.syncNativeOnboarding()
    Qt.callLater(function() {
      if (target && target.visible) target.forceActiveFocus()
      else if (onboardingWizard.visible) onboardingWizard.forceActiveFocus()
      else keyCatcher.forceActiveFocus()
    })
  }

  function closeHelp() {
    helpPrompt.dismiss()
    var target = helpReturnFocus
    helpReturnFocus = null
    Qt.callLater(function() {
      if (target && target.visible) target.forceActiveFocus()
      else if (onboardingWizard.visible) onboardingWizard.forceActiveFocus()
      else keyCatcher.forceActiveFocus()
    })
  }

  function nativeCoreSetupDescription() {
    if (vless.nativeCoreSetupStatus !== "") return textFor("native.core." + vless.nativeCoreSetupStatus)
    var facts = vless.nativeCoreSetupFacts
    if (facts === null) return textFor("native.core.notChecked")
    if (!facts.installed) return textFor("native.core.missing")
    return facts.version === null ? textFor("native.core.versionUnknown") : textFor("native.core.version", {version:facts.version})
  }

  function openAdvancedDiagnostics() {
    page = "diagnostics"
    cursorActive = false
    advancedDiagnosticsPage.resetSearchFocus()
  }

  function closeAdvancedDiagnostics() {
    page = "settings"
    cursorActive = false
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  // Omarchy's PanelKeyCatcher intentionally turns Tab into a semantic event.
  // Keep that event inside an active OmaVLESS page instead of delegating it
  // to Panel.switchPanel(), which moves to a neighboring bar plugin.
  function panelTabTargets() {
    if (root.bootstrapRequired) return setupPage.focusTargets
    if (page === "diagnostics") return advancedDiagnosticsPage.focusTargets
    if (vless.nativeOwner) {
      var targets = page === "settings" ? [nativeSettingsBack, nativeRefresh, nativeLanguageRow.focusTarget, nativeThroughputSetting.focusTarget, nativeGlobal, nativeRule, nativeDirect, nativeRoutingPresetSetting.focusTarget, nativeDnsDefault, nativeDnsGoogle, nativeDnsCloudflare, nativeStatisticsToggle, nativeStatisticsCheck, nativeStatisticsReviewReset, nativeRoutingToolsSetting.focusTarget, nativeProvidersRefresh.focusTarget, nativeSubscriptionsSetting.focusTarget, nativeCoreSetupRow.focusTarget, nativeOnboardingSetting.focusTarget, nativeAppStartupRow.focusTarget, nativeStartupSummaryRow.focusTarget, nativeHelpersRefresh.focusTarget, nativeFileImportRow.focusTarget, nativeProfileEditorRow.focusTarget, nativeQrExportRow.focusTarget, nativeDiagnosticsSetting.focusTarget, nativeHelpSetting.focusTarget, nativeSupportSetting.focusTarget, nativeSupportSetting.exportFocusTarget, nativeExitIpSetting.focusTarget, nativeQuitSetting.focusTarget]
        : page === "subscriptions" ? [nativeSettingsBack, nativeRefresh, nativeRecoveryDisconnect, nativeSubscriptionAdd, nativeSubscriptionRefreshAll]
        : page === "subscription" ? [nativeSettingsBack, nativeSubscriptionTest, nativeSubscriptionSort, nativeSubscriptionRefresh, nativeSubscriptionUsage, nativeSubscriptionEdit, nativeSubscriptionDelete, nativeSearch]
        : [nativeSettingsControl, nativePowerControl, nativeGlobal, nativeRule, nativeDirect, nativeSubscriptionsButton, nativeImportEntry, nativeImportClipboard, nativeImportFile, nativeSearch]
      if (page === "settings" && nativeStatisticsResetReview.visible)
        targets.splice(targets.indexOf(nativeRoutingToolsSetting.focusTarget), 0,
                       nativeStatisticsCancelReset, nativeStatisticsConfirmReset)
      if (page === "settings") targets.push(nativeRemoveSetting.focusTarget)
      targets = targets.concat([nativeBatchCheck, nativeBatchCancel, nativeBatchDismiss, nativeBatchAbandon])
      var searchIndex = targets.indexOf(nativeSearch)
      if (searchIndex >= 0)
        targets = targets.slice(0, searchIndex).concat(nativeProtocolChoices.tabTargets(), targets.slice(searchIndex))
      // Follow the visible order: mode, connection checks, then profiles.
      if (page === "main" && showMainConnectionTest) targets.splice(5, 0, nativeTestButton)
      if (page === "main" && showMainLatencySection) targets.splice(showMainConnectionTest ? 6 : 5, 0, nativePingTest)
      for (var s = 0; s < nativeSubscriptions.count; s++) {
        var subscriptionRow = nativeSubscriptions.itemAt(s)
        if (subscriptionRow) targets = targets.concat(subscriptionRow.focusTargets)
      }
      if (page !== "subscriptions") targets.push(nativeRecoveryDisconnect)
      targets = targets.concat([nativeEditorReopen, nativeEditorDiscard, nativeReconcile, nativeAcceptState])
      for (var i = 0; i < nativeProfiles.count; i++) {
        var row = nativeProfiles.itemAt(i)
        if (row) targets = targets.concat(row.focusTargets)
      }
      if (page === "main") targets = targets.concat(nativeRequiredComponents.focusTargets)
      if (page === "main") targets = [nativeStartApp, nativeStartCheck, nativeStartHelp].concat(targets)
      if (page === "main" || page === "subscription")
        targets = targets.concat([rowPin, rowRename, rowEdit, rowQr, rowExport, rowDetails, rowDelete])
      if (page === "main") targets = targets.concat([nativeOpenAppButton, nativeAppRefresh])
      return targets
    }
    if (page === "subscriptions") return [
      subscriptionBackButton, subscriptionRefreshButton, subscriptionAddButton
    ]
    if (page === "settings") return [
      settingsBackButton,
      settingsLanguageRow.focusTarget,
      settingsThroughputRow.focusTarget,
      settingsCoreRow.focusTarget,
      settingsFileImportRow.focusTarget,
      settingsProfileEditorRow.focusTarget,
      settingsQrExportRow.focusTarget,
      settingsStartupRow.focusTarget,
      settingsRoutingToolsRow.focusTarget,
      settingsRuleRefreshRow.focusTarget,
      settingsSubscriptionsRow.focusTarget,
      settingsDiagnosticsRow.focusTarget,
      settingsDiagnosticsExportRow.focusTarget,
      settingsExitIpRow.focusTarget
    ]
    if (page === "main") return [
      subscriptionsButton, fileImportButton, clipboardImportButton, profileSearch
    ]
    return []
  }

  function availablePanelTabTargets() {
    var source = root.panelTabTargets()
    var result = []
    for (var i = 0; i < source.length; i++) {
      var target = source[i]
      if (target && target.visible && target.enabled) result.push(target)
    }
    return result
  }

  function scrollPanelControlIntoView(target) {
    var flick = root.bootstrapRequired ? setupFlick : page === "diagnostics" ? advancedDiagnosticsPage.flickable : vless.nativeOwner ? nativeFlick : page === "subscriptions" ? subscriptionsFlick
      : (page === "settings" ? settingsFlick : panelFlick)
    if (!flick || !target) return
    // A docked control is already visible. Focusing it must not move the list.
    if (target.parent) {
      var ancestor = target
      while (ancestor && ancestor !== flick.contentItem) ancestor = ancestor.parent
      if (!ancestor) return
    }
    Qt.callLater(function() {
      if (!target || !flick) return
      var margin = Style.space(8)
      // Keep the setting's explanation visible with its focused action. An
      // oversized card still scrolls to the action itself, never hiding it.
      var item = target.focusScrollItem || target
      if (item.height > flick.height - 2 * margin) item = target
      var point = item.mapToItem(flick.contentItem, 0, 0)
      var top = point.y
      var bottom = top + item.height
      // Quit is the final focusable Settings row. Keep its adjacent passive
      // release credit visible for keyboard users reaching the end of the list.
      if (target === nativeQuitSetting.focusTarget && nativeReleaseCredit.visible) {
        var footer = nativeReleaseCredit.mapToItem(flick.contentItem, 0, 0)
        bottom = Math.max(bottom, footer.y + nativeReleaseCredit.height)
      }
      var maxY = Math.max(0, flick.contentHeight - flick.height)
      if (top < flick.contentY + margin)
        flick.contentY = Math.max(0, top - margin)
      else if (bottom > flick.contentY + flick.height - margin)
        flick.contentY = Math.min(maxY, bottom + margin - flick.height)
    })
  }

  function focusPanelControl(direction) {
    var targets = root.availablePanelTabTargets()
    if (targets.length === 0) return false
    var current = -1
    for (var i = 0; i < targets.length; i++) {
      if (targets[i].activeFocus) { current = i; break }
    }
    var next = current < 0
      ? (direction < 0 ? targets.length - 1 : 0)
      : (current + (direction < 0 ? -1 : 1) + targets.length) % targets.length
    targets[next].forceActiveFocus(direction < 0 ? Qt.BacktabFocusReason : Qt.TabFocusReason)
    root.cursorActive = false
    root.scrollPanelControlIntoView(targets[next])
    return true
  }

  function handlePanelControlKey(event) {
    if (event.key === Qt.Key_Escape) {
      if (root.collapseNativeProtocolChooser()) { event.accepted = true; return }
      if (root.page === "subscription") root.openSubscriptions()
      else if (root.page === "subscriptions") root.closeSubscriptions()
      else if (root.page === "settings") root.closeSettings()
      else root.close()
      event.accepted = true
      return
    }
    if (event.key !== Qt.Key_Tab && event.key !== Qt.Key_Backtab) return
    root.focusPanelControl((event.modifiers & Qt.ShiftModifier)
      || event.key === Qt.Key_Backtab ? -1 : 1)
    event.accepted = true
  }

  function requestRoutingMode(mode) {
    var value = String(mode || "")
    if (vless.nativeOwner) {
      if (!vless.nativeCanAct || vless.nativeOutcomeUnknown || !vless.nativeSnapshot) return false
      if (value === "rule" && vless.nativeSnapshot.routing.storedPreset === "") {
        nativeRoutingPresetSwitchMode = true
        routingPresetPrompt.openWith("")
        return true
      }
      return vless.requestNativeAction("mode", "", value)
    }
    if (value === "rule" && !vless.routingPresetConfigured) {
      routingPresetPrompt.openWith(vless.routing.preset || "roscomvpn-default")
      return
    }
    vless.setRoutingMode(value)
  }

  function applyFirstRoutingPreset(preset) {
    var keepMode = vless.nativeOwner && !nativeRoutingPresetSwitchMode
    nativeRoutingPresetSwitchMode = false
    routingPresetPrompt.dismiss()
    vless.useRoutingPreset(preset, keepMode)
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  function setWidgetSetting(key, value, jsonValue) {
    if (!bar || typeof bar.run !== "function") {
      vless.lastError = "Omarchy bar settings are unavailable"
      return false
    }
    var encoded = jsonValue ? JSON.stringify(value) : String(value)
    var command = "omarchy bar set " + Util.shellQuote(root.moduleName)
      + " " + Util.shellQuote(String(key)) + " " + Util.shellQuote(encoded)
      + (jsonValue ? " --json" : "")
    // Reflect the choice immediately; Omarchy persists the same value and
    // reinjects the canonical settings object into the widget afterwards.
    var updated = {}
    for (var current in root.settings) updated[current] = root.settings[current]
    updated[key] = value
    root.settings = updated
    bar.run(command)
    return true
  }

  function addSubscription() {
    if (vless.nativeOwner) return vless.startNativeSubscription("", "", "", "manual")
    if (vless.busy || vless.probingProfiles || vless.subscriptionEditorLoading) return
    vless.clearSubscriptionMessage()
    editingSubscription = null
    subscriptionImportFile = ""
    subscriptionPrompt.title = textFor("subscription.add_title")
    subscriptionPrompt.confirmLabel = textFor("common.add")
    subscriptionPrompt.openWith("", "")
  }

  function editSubscription(subscription) {
    if (vless.nativeOwner) return subscription ? vless.startNativeSubscription(subscription.id, "", "", "manual") : false
    if (vless.busy || vless.probingProfiles || vless.subscriptionEditorLoading || !subscription) return
    editingSubscription = subscription
    subscriptionImportFile = ""
    subscriptionPrompt.title = textFor("subscription.edit_title", { name: subscription.name })
    subscriptionPrompt.confirmLabel = textFor("common.save")
    subscriptionPrompt.openWith(subscription.rawName || subscription.name, "")
    vless.loadSubscriptionUrl(subscription)
  }

  function confirmSubscription() {
    if (!subscriptionAccepted) return
    if (vless.nativeOwner) {
      var draft = vless.nativeSubscriptionDraft
      if (draft) vless.requestNativeSubscriptionAction(draft.id ? "subscription-update" : "subscription-add", draft.id, subscriptionNameClean, subscriptionUrlClean)
      return
    }
    var uuid = editingSubscription ? editingSubscription.uuid : ""
    var started = subscriptionImportFile !== ""
      ? vless.saveSubscriptionFile(subscriptionNameClean, uuid, subscriptionImportFile)
      : vless.saveSubscription(subscriptionNameClean, uuid, subscriptionUrlClean)
    if (!started) return
    editingSubscription = null
    subscriptionImportFile = ""
    subscriptionPrompt.dismiss()
  }

  function requestNativeSubscriptionDelete(subscription) {
    if (!vless.nativeCanAct || !subscription) return false
    pendingSubscriptionDelete = {id:subscription.id, name:subscription.name,
      instanceId:vless.nativeSnapshot.instanceId, revision:vless.nativeSnapshot.revision}
    return true
  }

  function subscriptionAge(updatedAt) {
    var value = Number(updatedAt)
    if (!isFinite(value) || value <= 0) return textFor("age.never")
    var seconds = Math.max(0, Math.floor((ageClock - value) / 1000))
    if (seconds < 60) return textFor("age.just_now")
    if (seconds < 3600) return textFor("age.minutes", { count: Math.floor(seconds / 60) })
    if (seconds < 86400) return textFor("age.hours", { count: Math.floor(seconds / 3600) })
    return textFor("age.days", { count: Math.floor(seconds / 86400) })
  }

  function probeAge(subscriptionUuid) {
    var value = vless.subscriptionProbeTime(subscriptionUuid)
    if (value <= 0) return ""
    var seconds = Math.max(0, Math.floor((ageClock - value) / 1000))
    if (seconds < 60) return "tested just now"
    if (seconds < 3600) return "tested " + Math.floor(seconds / 60) + "m ago"
    return "tested " + Math.floor(seconds / 3600) + "h ago"
  }

  function plural(count, singular, pluralForm) {
    return count + " " + (count === 1 ? singular : pluralForm)
  }

  function favoriteCount(profiles) {
    var count = 0
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].favorite) count++
    }
    return count
  }

  function subscriptionMessageText() {
    if (vless.subscriptionError !== "") return vless.subscriptionError
    if (vless.subscriptionStatus === "") return ""
    return vless.probingProfiles
      ? vless.subscriptionStatus + " · " + vless.probeElapsedSeconds + "s"
      : vless.subscriptionStatus
  }

  function toggleSubscriptionProbe(subscription) {
    if (!subscription) return
    if (vless.probingProfiles && vless.probingSubscriptionUuid === subscription.uuid)
      vless.cancelProbe()
    else vless.probeSubscription(subscription)
  }

  function selectedSubscription() {
    if (vless.subscriptions.length === 0) return null
    return vless.subscriptions[Math.max(0, Math.min(
      subscriptionIndex, vless.subscriptions.length - 1
    ))]
  }

  function setSubscriptionCursor(index) {
    cursorActive = true
    subscriptionIndex = Math.max(0, Math.min(index, vless.subscriptions.length - 1))
  }

  function scrollSubscriptionCursorIntoView() {
    if (page !== "subscriptions" || !subscriptionsRepeater) return
    var item = subscriptionsRepeater.itemAt(subscriptionIndex)
    if (!subscriptionsFlick || !item) return
    Qt.callLater(function() {
      var point = item.mapToItem(subscriptionsFlick.contentItem, 0, 0)
      var margin = Style.space(6)
      var top = point.y
      var bottom = top + item.height
      var maxY = Math.max(0, subscriptionsFlick.contentHeight - subscriptionsFlick.height)
      if (top < subscriptionsFlick.contentY + margin)
        subscriptionsFlick.contentY = Math.max(0, top - margin)
      else if (bottom > subscriptionsFlick.contentY + subscriptionsFlick.height - margin)
        subscriptionsFlick.contentY = Math.min(maxY, bottom + margin - subscriptionsFlick.height)
    })
  }

  function subscriptionProfiles(subscriptionUuid) {
    var target = String(subscriptionUuid || "")
    var out = []
    for (var i = 0; i < vless.profiles.length; i++) {
      if (vless.profiles[i].subscriptionUuid === target) out.push(vless.profiles[i])
    }
    var sortMode = subscriptionSortMode(target)
    out.sort(function(a, b) {
      // A connected profile stays first in every order: the live tunnel is
      // stronger information than a transient endpoint test.
      if (a.active !== b.active) return a.active ? -1 : 1
      if (a.favorite !== b.favorite) return a.favorite ? -1 : 1
      if (sortMode === "default")
        return a.name < b.name ? -1 : (a.name > b.name ? 1 : 0)
      var ar = vless.probeResult(a.uuid)
      var br = vless.probeResult(b.uuid)
      var aRank = ar === null ? 1 : (ar.reachable ? 0 : (ar.resolved ? 3 : 2))
      var bRank = br === null ? 1 : (br.reachable ? 0 : (br.resolved ? 3 : 2))
      if (aRank !== bRank) return aRank - bRank
      if (aRank === 0 && ar.latencyMs !== br.latencyMs)
        return sortMode === "pingDesc"
          ? br.latencyMs - ar.latencyMs : ar.latencyMs - br.latencyMs
      return a.name < b.name ? -1 : (a.name > b.name ? 1 : 0)
    })
    return out
  }

  function subscriptionSortMode(subscriptionUuid) {
    var value = subscriptionSortModes[String(subscriptionUuid || "")]
    return value === "pingAsc" || value === "pingDesc" ? value : "default"
  }

  function cycleSubscriptionPingSort(subscriptionUuid) {
    var target = String(subscriptionUuid || "")
    if (target === "" || subscriptionProbeSummary(target).tested === 0) return
    rememberCursor()
    var next = {}
    for (var key in subscriptionSortModes) next[key] = subscriptionSortModes[key]
    next[target] = subscriptionSortMode(target) === "pingAsc" ? "pingDesc" : "pingAsc"
    subscriptionSortModes = next
    Qt.callLater(restoreCursor)
  }

  function subscriptionProbeSummary(subscriptionUuid) {
    var profiles = subscriptionProfiles(subscriptionUuid)
    var tested = 0
    var unavailable = 0
    var unresolved = 0
    for (var i = 0; i < profiles.length; i++) {
      var result = vless.probeResult(profiles[i].uuid)
      if (result === null) continue
      tested++
      if (!result.resolved) unresolved++
      else if (!result.reachable) unavailable++
    }
    return { tested: tested, unavailable: unavailable, unresolved: unresolved }
  }

  function activeSubscriptionProfile(subscriptionUuid) {
    var profiles = subscriptionProfiles(subscriptionUuid)
    for (var i = 0; i < profiles.length; i++) {
      if (profiles[i].active) return profiles[i]
    }
    return null
  }

  function probeLabel(profileUuid) {
    var result = vless.probeResult(profileUuid)
    if (result === null) return ""
    return result.reachable ? result.latencyMs + " ms"
      : (result.resolved ? "Unavailable" : "DNS failed")
  }

  function buildProfileRows() {
    var top = []
    var query = profileFilter.trim().toLowerCase()
    for (var i = 0; i < vless.profiles.length; i++) {
      var profile = vless.profiles[i]
      if (!profile.managed && profileMatches(profile, null, query)) {
        top.push({
          kind: "profile", profile: profile, active: profile.active,
          favorite: profile.favorite, name: profile.name
        })
      }
    }
    for (var s = 0; s < vless.subscriptions.length; s++) {
      var subscription = vless.subscriptions[s]
      var allProfiles = subscriptionProfiles(subscription.uuid)
      var providerMatch = query !== "" && (
        String(subscription.name || "").toLowerCase().indexOf(query) >= 0
        || String(subscription.rawName || "").toLowerCase().indexOf(query) >= 0)
      var visibleProfiles = []
      for (var m = 0; m < allProfiles.length; m++) {
        if (providerMatch || profileMatches(allProfiles[m], subscription, query))
          visibleProfiles.push(allProfiles[m])
      }
      if (query !== "" && !providerMatch && visibleProfiles.length === 0) continue
      var activeProfile = activeSubscriptionProfile(subscription.uuid)
      top.push({
        kind: "subscription", subscription: subscription,
        profiles: query === "" ? allProfiles : visibleProfiles,
        active: activeProfile !== null, favorite: favoriteCount(allProfiles) > 0,
        name: subscription.name
      })
    }
    top.sort(function(a, b) {
      if (a.active !== b.active) return a.active ? -1 : 1
      if (a.favorite !== b.favorite) return a.favorite ? -1 : 1
      return a.name < b.name ? -1 : (a.name > b.name ? 1 : 0)
    })
    var rows = []
    for (var t = 0; t < top.length; t++) {
      rows.push(top[t])
      if (top[t].kind !== "subscription"
          || (query === "" && expandedSubscriptions[top[t].subscription.uuid] !== true))
        continue
      rows.push({ kind: "subscription-sort", subscription: top[t].subscription })
      for (var p = 0; p < top[t].profiles.length; p++) {
        rows.push({ kind: "profile", profile: top[t].profiles[p], nested: true })
      }
    }
    return rows
  }

  readonly property var profileRows: buildProfileRows()

  function rowKey(row) {
    if (!row) return ""
    return row.kind === "subscription"
      ? "subscription:" + row.subscription.uuid
      : (row.kind === "subscription-sort"
        ? "subscription-sort:" + row.subscription.uuid
      : "profile:" + row.profile.uuid
      )
  }

  function toggleSubscriptionGroup(subscriptionUuid) {
    var target = String(subscriptionUuid || "")
    if (target === "") return
    rememberCursor()
    var next = {}
    for (var key in expandedSubscriptions) next[key] = expandedSubscriptions[key]
    next[target] = next[target] !== true
    expandedSubscriptions = next
    Qt.callLater(restoreCursor)
  }

  // Rows can re-sort after a connection or latency test, so the cursor tracks
  // the item it was on instead of the numeric slot that item used to occupy.
  property string cursorKey: ""

  function rememberCursor() {
    cursorKey = rowKey(selectedRow())
  }

  function restoreCursor() {
    if (focusSection === "configs" && cursorKey !== "") {
      for (var i = 0; i < profileRows.length; i++) {
        if (rowKey(profileRows[i]) === cursorKey) {
          configIndex = i
          break
        }
      }
    }
    ensureCursor()
  }

  function ensureCursor() {
    if (profileRows.length === 0) {
      focusSection = "header"
      configIndex = 0
      return
    }
    if (focusSection !== "configs" && focusSection !== "header") focusSection = "configs"
    if (configIndex >= profileRows.length) configIndex = Math.max(0, profileRows.length - 1)
    if (configIndex < 0) configIndex = 0
    // Whatever the cursor ended up on is what it should follow next time —
    // a clamp that lands on a different profile must not keep chasing the
    // one it left behind.
    rememberCursor()
  }

  function moveCursor(dx, dy) {
    cursorActive = true
    if (page === "subscriptions") {
      if (vless.subscriptions.length === 0 || dy === 0) return
      subscriptionIndex = Math.max(0, Math.min(
        vless.subscriptions.length - 1, subscriptionIndex + dy
      ))
      scrollSubscriptionCursorIntoView()
      return
    }
    ensureCursor()
    if (dy === 0) return
    if (focusSection === "header") {
      if (dy > 0 && profileRows.length > 0) {
        focusSection = "configs"
        configIndex = 0
        scrollCursorIntoView()
      }
      return
    }
    if (focusSection === "configs") {
      if (dy < 0 && configIndex === 0) {
        setHeaderCursor()
        return
      }
      configIndex = Math.max(0, Math.min(profileRows.length - 1, configIndex + dy))
      scrollCursorIntoView()
    }
  }

  function setHeaderCursor() {
    cursorActive = true
    focusSection = "header"
    if (panelFlick) panelFlick.contentY = 0
  }

  function setConfigCursor(index) {
    cursorActive = true
    focusSection = "configs"
    pointerSelectingConfig = true
    configIndex = index
    pointerSelectingConfig = false
    // Explicit, because hovering the row the cursor already sits on after a
    // reorder changes no index and so fires no change handler.
    rememberCursor()
  }

  function selectedRow() {
    if (profileRows.length === 0) return null
    return profileRows[Math.max(0, Math.min(configIndex, profileRows.length - 1))]
  }

  function selectedProfile() {
    var row = selectedRow()
    return row && row.kind === "profile" ? row.profile : null
  }

  function activateConfig(profile) {
    if (vless.busy || !profile) return
    if (profile.active) vless.disconnectOne(profile)
    else vless.connectTo(profile)
  }

  function activateCursor() {
    if (page === "subscriptions") {
      var subscription = selectedSubscription()
      if (subscription) toggleSubscriptionGroup(subscription.uuid)
      return
    }
    ensureCursor()
    if (focusSection === "header") vless.toggle()
    else if (focusSection === "configs") {
      var row = selectedRow()
      if (row && row.kind === "subscription") toggleSubscriptionGroup(row.subscription.uuid)
      else if (row && row.kind === "subscription-sort")
        cycleSubscriptionPingSort(row.subscription.uuid)
      else activateConfig(row ? row.profile : null)
    }
  }

  function requestDelete(profile) {
    if (vless.nativeOwner) {
      if (!vless.nativeCanAct || !profile || profile.managed) return false
      pendingDelete = profile
      return true
    }
    if (vless.busy || vless.editing || vless.importSourceBusy || !profile) return
    if (profile.managed) {
      openSubscriptions()
      vless.subscriptionStatus = "Managed by " + profile.sourceName + " — edit or remove the subscription here"
      return
    }
    pendingDelete = profile
  }

  function beginImport(kind, payload, suggested) {
    importKind = String(kind)
    importPayload = String(payload)
    // A provider filename can come back empty; offer a neutral profile name.
    importDialog.openWith(suggested !== "" ? String(suggested) : vless.suggestName())
  }

  function beginSubscriptionImport(kind, payload, suggested) {
    vless.clearSubscriptionMessage()
    editingSubscription = null
    subscriptionPrompt.title = kind === "file"
      ? textFor("subscription.add_from_file")
      : textFor("subscription.add_from_clipboard")
    subscriptionPrompt.confirmLabel = textFor("common.add")
    var name = suggested !== "" ? String(suggested) : "Subscription"
    if (kind === "file") {
      subscriptionImportFile = String(payload)
      subscriptionPrompt.openFromFile(name)
    } else {
      subscriptionImportFile = ""
      subscriptionPrompt.openWith(name, String(payload))
    }
  }

  function cancelImport(preserveNative) {
    if (vless.nativeOwner && !preserveNative) vless.cancelNativeImport()
    importKind = ""
    importPayload = ""
    importDialog.dismiss()
    bundleImportPrompt.dismiss()
    keyCatcher.forceActiveFocus()
  }

  function requestEdit(profile) {
    if (vless.nativeOwner) return false
    if (vless.busy || vless.editing || vless.importSourceBusy || !profile) return
    if (profile.managed) {
      openSubscriptions()
      vless.subscriptionStatus = "Managed by " + profile.sourceName + " — edit the subscription instead"
      return
    }
    pendingEdit = profile
  }

  // Either target takes the panel with it: the config goes to a zenity window
  // that would otherwise open behind a layer surface holding exclusive
  // keyboard focus, and the name goes to a centred window of its own.
  function confirmEdit(kind) {
    var profile = pendingEdit
    pendingEdit = null
    if (!profile || kind === "") return
    // A refused rename (a profile went away, an operation is running) leaves
    // nothing on screen — closing then would just lose the list.
    if (kind === "name") {
      if (!requestRename(profile)) return
    } else {
      if (!handOffToEditor(profile)) return
    }
    close()
  }

  function handOffToEditor(profile) {
    if (vless.nativeOwner) {
      if (!vless.startNativeEditor(profile)) return false
      editHandedOff = true
      return true
    }
    if (profile && profile.managed) {
      openSubscriptions()
      vless.subscriptionStatus = "Managed by " + profile.sourceName + " — edit the subscription instead"
      return false
    }
    if (!vless.editConfig(profile, "")) return false
    editHandedOff = true
    return true
  }

  // Returns whether the prompt opened, so callers know whether the panel has
  // anything to hand over to.
  function requestRename(profile) {
    if (vless.nativeOwner) {
      if (!vless.nativeLocalProfile(profile)) return false
      pendingRename = profile
      renameWindow.openWith(profile.name)
      close()
      return true
    }
    if (vless.busy || vless.editing || vless.importSourceBusy || !profile) return false
    if (profile.managed) {
      openSubscriptions()
      vless.subscriptionStatus = "Profile names are supplied by " + profile.sourceName
      return false
    }
    // Two overlay surfaces with exclusive keyboard focus would fight; the
    // code the user is no longer looking at loses.
    if (vless.qrVisible) vless.closeQr()
    pendingRename = profile
    renameWindow.openWith(profile.rawName || profile.name)
    return true
  }

  function cancelRename() {
    pendingRename = null
    renameWindow.dismiss()
  }

  function nativeSelectedRecord() {
    if (!vless.nativeSnapshot) return null
    var p = vless.nativeSnapshot.profiles.find(function(item) { return item.id === root.nativeSelectedProfile })
    return p ? {uuid:p.id, name:p.name, favorite:p.favorite, managed:p.subscriptionId !== ""} : null
  }

  function toggleNativeProfileDetails() {
    if (!vless.nativeCanAct || !nativeActionProfile || nativeActionProfile.compatibilityIssue) return false
    var id = nativeActionProfile.id
    var visible = nativeRows.some(function(row) { return row.kind === "profile" && row.profile.id === id })
    if (nativeExpandedDetailsId === id && visible) { nativeExpandedDetailsId = ""; return true }
    if (!visible) {
      profileFilter = ""
      nativeProtocolFilter = ""
      // Browsing another provider does not retarget the fixed action dock.
      // Reveal that dock's exact profile on Main rather than expanding an
      // invisible row outside the current subscription's scope.
      if (page === "subscription" && nativeActionProfile.subscriptionId !== nativeSubscriptionId) {
        nativeSubscriptionId = ""
        page = "main"
        nativeCursor = -1
        nativeFlick.contentY = 0
      }
      if (page === "main" && nativeActionProfile.subscriptionId && !nativeExpanded[nativeActionProfile.subscriptionId])
        toggleNativeSubscription(nativeActionProfile.subscriptionId)
    }
    nativeExpandedDetailsId = id
    Qt.callLater(function() {
      for (var i = 0; i < nativeRows.length; i++) {
        if (nativeRows[i].kind === "profile" && nativeRows[i].profile.id === id) {
          var item = nativeProfiles.itemAt(i)
          if (item) scrollPanelControlIntoView(item)
          break
        }
      }
    })
    return true
  }

  function confirmRename() {
    if (!renameAccepted) return
    var profile = pendingRename
    var name = renameClean
    cancelRename()
    vless.renameConfig(profile, name)
    // Native operation results live in the panel, not the closed editor.
    if (vless.nativeOwner) open()
  }

  function confirmImport() {
    if (!importAccepted) return
    if (vless.nativeOwner) {
      if (vless.confirmNativeImport(importNameClean)) cancelImport()
      return
    }
    var kind = importKind
    var payload = importPayload
    var name = importNameClean
    cancelImport()
    if (kind === "file") vless.importFile(payload, name)
    else if (kind === "text") vless.importText(payload, name)
  }

  function copyToClipboard(value) {
    vless.copyText(value)
  }

  function scrollCursorIntoView() {
    if (focusSection !== "configs" || !configRepeater) return
    // itemAt, not configColumn.children[i]: the Repeater itself sits in the
    // children list ahead of its delegates, so raw indexing is off by one.
    var item = configRepeater.itemAt(configIndex)
    if (!panelFlick || !item) return
    Qt.callLater(function() {
      if (!item) return
      var margin = Style.space(6)
      var point = item.mapToItem(panelFlick.contentItem, 0, 0)
      var top = point.y
      var bottom = top + item.height
      var viewTop = panelFlick.contentY
      var viewBottom = viewTop + panelFlick.height
      var maxY = Math.max(0, panelFlick.contentHeight - panelFlick.height)
      if (top < viewTop + margin) panelFlick.contentY = Math.max(0, top - margin)
      else if (bottom > viewBottom - margin) panelFlick.contentY = Math.min(maxY, bottom + margin - panelFlick.height)
    })
  }

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  // Closing tears down neither the QR nor the rename prompt — both live in
  // windows of their own, and showing either closes this panel, so a teardown
  // here would kill the very thing the user just asked for. Opening is the
  // other half of that exclusion: those windows are full-screen with
  // exclusive keyboard focus, so a panel opened underneath one (IPC `open`,
  // or a `pickConfigFile` landing) would be invisible, unclickable and
  // unfocused until it went away.
  onOpenedChanged: {
    closeNativeUsage()
    importEntryPrompt.dismiss()
    componentSetupReview = false
    quitConfirmation = false
    nativePendingPowerTarget = null
    nativePowerConfirmationStale = false
    nativeExpandedDetailsId = ""
    nativeQrRefusalCode = ""
    if (!opened && vless.nativeOwner) {
      vless.cancelNativeSubscription()
      nativeSubscriptionRecovery = null
    }
    pendingDelete = null
    pendingSubscriptionDelete = null
    pendingEdit = null
    profileSearchRequested = false
    editingSubscription = null
    subscriptionImportFile = ""
    subscriptionPrompt.dismiss()
    routingPresetPrompt.dismiss()
    nativeRoutingPresetSwitchMode = false
    startupPrompt.dismiss()
    removeReview.dismiss()
    removalReturnFocus = null
    helpPrompt.dismiss()
    helpReturnFocus = null
    onboardingWizard.dismiss()
    nativeOnboardingPresetPending = ""
    routingToolsPrompt.dismiss()
    cancelImport(opened)
    if (opened) {
      page = "main"
      onboardingDismissed = false
      if (vless.qrVisible) vless.closeQr()
      cancelRename()
      // The error surface is back on screen; whatever happens to the editor
      // now needs no rescue.
      editHandedOff = false
      cursorActive = false
      hoveredSubscriptionServerUuid = ""
      if (panelFlick) panelFlick.contentY = 0
      if (nativeFlick) nativeFlick.contentY = 0
      vless.refresh()
      Qt.callLater(function() {
        if (removeReview.terminalOpened) { removeReview.openReview(); return }
        keyCatcher.forceActiveFocus()
        if (vless.onboardingNeeded && !root.onboardingDismissed) root.openOnboarding(1)
        root.syncNativeOnboarding()
      })
    }
  }
  onConfigIndexChanged: {
    rememberCursor()
    if (!pointerSelectingConfig) scrollCursorIntoView()
  }
  onProfileRowsChanged: restoreCursor()

  Timer {
    interval: 60000
    repeat: true
    running: root.opened
    triggeredOnStart: true
    onTriggered: root.ageClock = Date.now()
  }

  Service {
    id: vless
    objectName: "omavlessService"
    settings: root.settings
    panelVisible: root.opened
    nativeRuntimeUnavailable: root.runtimePanelState !== ""
    nativeRoutingToolsVisible: root.opened && routingToolsPrompt.visible
    nativeCoreSetupVisible: root.opened && (root.page === "settings" || onboardingWizard.visible || root.componentSetupReview) && vless.nativeOwner
    nativeStartupSettingsVisible: root.opened && (root.page === "settings" || startupPrompt.visible) && vless.nativeOwner
    nativeStatisticsVisible: root.opened && root.page === "settings" && vless.nativeOwner
    nativeAppStartupVisible: root.opened && root.page === "settings" && vless.nativeOwner
    nativeUsageSubscriptionId: root.opened && root.page === "subscription" && subscriptionUsagePrompt.visible
      && root.nativeUsageTargetId === root.nativeSubscriptionId ? root.nativeUsageTargetId : ""
    nativeDetailsProfileId: root.opened && nativeOwner && nativeCanAct && root.nativeExpandedDetailsId === root.nativeSelectedProfile
      && (root.page === "main" || root.page === "subscription") ? root.nativeExpandedDetailsId : ""
    diagnosticsPageVisible: root.opened && root.page === "diagnostics"
    trafficMonitoring: !vless.nativeOwner && ((root.opened && root.page === "main") || vless.showBarThroughput)
    nativeTrafficMonitoring: vless.nativeOwner && ((root.opened && root.page === "main") || vless.showBarThroughput)
    nativePingMonitoring: root.showMainLatencySection && vless.nativeOwner && root.opened && root.page === "main"
    pingMonitoring: !vless.nativeOwner && root.opened && root.page === "main"
  }

  Connections {
    target: vless
    function onRuntimeInventoryRequested() { setupPage.check() }
    function onStatusFailureCountChanged() {
      // Read-only inventory only; never start/reinstall/clear uncertain work.
      if (vless.statusFailureCount > 0) setupPage.check()
    }
    function onNativeExportPickerFinished() {
      root.open()
      if (vless.nativeFileExportKind === "report") root.openSettings()
    }
    function onNativeSubscriptionReady(name, url, kind, editing) {
      if (!root.opened) root.open()
      root.editingSubscription = null
      root.subscriptionImportFile = ""
      subscriptionPrompt.title = root.textFor(editing ? "native.subscription.edit" : kind === "file" ? "native.subscription.file" : "subscription.add_title")
      subscriptionPrompt.confirmLabel = root.textFor(editing ? "common.save" : "common.add")
      subscriptionPrompt.openWith(name, url)
    }
    function onNativeSubscriptionSaved() {
      if (root.nativeSubscriptionRecovery && root.nativeSubscriptionRecovery.id === vless.nativeSubscriptionStatusId)
        root.nativeSubscriptionRecovery = null
      subscriptionPrompt.dismiss()
      root.editingSubscription = null
    }
    function onNativeRoutingRuleAdded(operationId) {
      routingToolsPrompt.completeRule(operationId)
    }
    function onNativeSnapshotChanged() {
      if (!vless.nativeOwner || !vless.nativeSnapshot) return
      if (root.page === "subscription" && !vless.nativeSnapshot.subscriptions.some(function(s) { return s.id === root.nativeSubscriptionId })) root.openSubscriptions()
      if (!vless.nativeSnapshot.profiles.some(function(p) { return p.id === root.nativeSelectedProfile })) {
        root.nativeSelectedProfile = ""
        // A group is a separate keyboard target. Losing/no profile selection
        // must not clear that still-present group during ordinary polling.
        if (root.nativeCursorTarget && root.nativeCursorTarget.kind === "profile") root.nativeCursor = -1
      }
      root.syncNativeOnboarding()
    }
    // The exit handler publishes error fields after releasing nativePending.
    // Observe its completed publication, not an intermediate success-shaped state.
    function onNativePendingChanged() { Qt.callLater(root.syncNativeOnboarding) }
    function onNativeMetadataErrorCodeChanged() { root.syncNativeOnboarding() }
    function onNativeActionCodeChanged() { root.syncNativeOnboarding() }
    function onNativeStatusRefreshingChanged() { Qt.callLater(root.syncNativeOnboarding) }
    function onNativeFactsCurrentChanged() { Qt.callLater(root.syncNativeOnboarding) }
    function onNativeMetadataBusyChanged() { Qt.callLater(root.syncNativeOnboarding) }
    function onNativeOutcomeUnknownChanged() { Qt.callLater(root.syncNativeOnboarding) }
    function onNativeOwnerChanged() {
      if (!vless.nativeOwner) {
        onboardingWizard.dismiss()
        root.nativeOnboardingPresetPending = ""
        root.nativeOnboardingCompletionPending = null
        root.nativeOnboardingCompletionUnconfirmed = false
        root.onboardingDismissed = true
        return
      }
      root.page = "main"
      root.quitConfirmation = false
      root.pendingDelete = null
      root.pendingSubscriptionDelete = null
      root.pendingEdit = null
      root.pendingRename = null
      root.cursorActive = false
      subscriptionPrompt.dismiss()
      routingPresetPrompt.dismiss()
      startupPrompt.dismiss()
      onboardingWizard.dismiss()
      routingToolsPrompt.dismiss()
      root.cancelImport()
    }
    function onProfilesChanged() { root.restoreCursor() }
    function onOnboardingNeededChanged() {
      if (root.opened && vless.onboardingNeeded && !root.onboardingDismissed)
        root.openOnboarding(1)
    }
    function onSubscriptionsChanged() {
      root.subscriptionIndex = Math.max(0, Math.min(
        root.subscriptionIndex, vless.subscriptions.length - 1
      ))
    }
    function onSubscriptionUrlReady(uuid, url) {
      if (!root.subscriptionPrompt.visible || root.editingSubscription === null
          || root.editingSubscription.uuid !== uuid) return
      root.subscriptionPrompt.urlValue = url
      root.subscriptionPrompt.focusUrl()
    }
    // The picker runs whether or not the popup is open (bar right-click,
    // IPC); open the popup so the name prompt has somewhere to appear.
    function onImportReady(kind, payload, suggestedName) {
      if (vless.nativeOwner && ["native-file", "native-clipboard", "native-entry"].indexOf(kind) < 0) return
      if (!root.opened) root.open()
      root.beginImport(kind, payload, suggestedName)
    }
    function onNativeBundleReady() {
      if (!root.opened) root.open()
      bundleImportPrompt.open()
    }
    function onNativeImportCodeChanged() {
      if (vless.nativeOwner && vless.nativeImportCode !== "" && !root.opened) root.open()
    }
    function onSubscriptionImportReady(kind, payload, suggestedName) {
      if (vless.nativeOwner) return
      if (!root.opened) root.open()
      root.beginSubscriptionImport(kind, payload, suggestedName)
    }
    // The QR window is centred on the screen and takes keyboard focus; the
    // panel behind it is in the way, so it goes — as does a rename prompt,
    // which holds the same kind of surface. One handler covers every entry
    // point — the q key, the row button and IPC.
    function onQrVisibleChanged() {
      if (!vless.qrVisible) return
      if (root.opened) root.close()
      if (root.pendingRename !== null) root.cancelRename()
    }
    // The panel stepped aside for an editor that never appeared — and it is
    // the only place lastError is read, so it comes back to say why. Cancel
    // and no-change do not reach this: they are not failures.
    function onEditFailed(reason) {
      if (!root.editHandedOff) return
      root.editHandedOff = false
      if (!root.opened) root.open()
    }
    // Cancel, no-change and completed saves are terminal but not failures.
    // Retire the UI-only marker so a later headless editor failure cannot
    // mistake this panel for the caller that needs reopening.
    function onEditFinished() { root.editHandedOff = false }
    function onNativeEditorAttention() {
      root.editHandedOff = false
      if (!root.opened) root.open()
    }
  }

  IpcHandler {
    target: root.ipcTarget
    function open() { root.open() }
    function subscriptions() {
      if (root.opened) {
        root.openSubscriptions()
        return
      }
      root.open()
      // onOpenedChanged deliberately resets every fresh panel to the profile
      // page. Defer the requested destination until that lifecycle hook has
      // finished, otherwise `subscriptions` would visibly open the main page.
      Qt.callLater(root.openSubscriptions)
    }
    function close() { root.close() }
    function show() { root.open() }
    function hide() { root.close() }
    // VPN toggle, not panel visibility — open/close/show/hide already cover
    // the popup, and the bar's left click promises the same thing.
    function toggle(): string {
      if (vless.nativeOwner) {
        var stopping = vless.nativeCanTargetedStop
        if (!root.nativeToggleConnection()) return "error: native action unavailable"
        if (stopping) return "ok: stop request pending"
        return root.nativePendingPowerTarget !== null ? "ok: confirmation required" : "ok"
      }
      return vless.toggle() ? "ok" : "error: " + vless.actionRejection
    }
    function refresh(): string {
      return vless.refresh() ? "ok" : "error: " + vless.actionRejection
    }
    function down(): string {
      if (vless.nativeOwner) {
        var stopping = vless.nativeCanTargetedStop
        if (!vless.requestNativeAction("disconnect", "", "")) return "error: native action unavailable"
        return stopping ? "ok: stop request pending" : "ok"
      }
      return vless.disconnectAll() ? "ok" : "error: " + vless.actionRejection
    }
    function status(): string { return vless.nativeOwner ? root.nativeIpc.status : vless.statusText }
    function routing(): string { return vless.nativeOwner ? root.nativeIpc.routing : vless.routingTitle + " · " + vless.routingSummary }
    // Credential-free support snapshot. Names, ids, endpoints, provider URLs
    // and free-form error strings stay out because they can identify a user
    // even when they do not contain the complete profile credential.
    function diagnostics(): string {
      if (vless.nativeOwner) return JSON.stringify(root.nativeIpc.diagnostics)
      return JSON.stringify({
        active: vless.active,
        profiles: vless.profiles.length,
        favorites: vless.favoriteProfileCount,
        subscriptions: vless.subscriptions.length,
        routingMode: vless.routing.mode,
        routingSource: vless.routing.source,
        coreInstalled: vless.coreSetup.installed,
        tunReady: vless.coreSetup.tunReady,
        statusFailures: vless.statusFailureCount,
        statusRunning: vless.statusProcessRunning
      })
    }
    // The connection grid without the panel. Rates and ping only move while
    // something is watching them, so a headless caller sees the totals and
    // the addresses live, and "--" where a sample would have to be paid for.
    function details(): string { return vless.nativeOwner ? root.nativeIpc.details : vless.detailsText() }
    // Native IPC requests a preview/confirmation, never implicit replacement.
    // Legacy import retains its original filename-based behavior.
    // (`import` is a JS keyword, hence the longer name.)
    function importConfig(path: string): string {
      if (vless.nativeOwner)
        return vless.startNativeImport("file", path) ? "ok: confirmation required" : "error: native import unavailable"
      var name = vless.sanitizeName(path)
      if (!vless.isValidName(name)) return "error: cannot derive a profile name from " + path
      if (vless.countByName(name) > 1) return "error: ambiguous profile name " + name
      return vless.importFile(path, name) ? name : "error: " + vless.actionRejection
    }
    // Takes a profile name or id; a name shared by several
    // profiles is refused rather than resolved to an arbitrary one.
    function edit(target: string): string {
      var resolved = vless.resolveTarget(target)
      if (!resolved.profile) return "error: " + resolved.error
      if (vless.nativeOwner) return vless.editConfig(resolved.profile, "") ? "ok" : "error: native editor unavailable"
      return vless.editConfig(resolved.profile, "") ? "ok" : "error: " + vless.actionRejection
    }
    // Same target resolution as edit; the new name is a display label, so
    // anything single-line goes — except a name another profile already
    // holds, which would poison every name-based entry point.
    function rename(target: string, newName: string): string {
      var resolved = vless.resolveTarget(target)
      if (!resolved.profile) return "error: " + resolved.error
      var profile = resolved.profile
      var value = String(newName || "").trim()
      if (value === "") return "error: the new name must not be empty"
      if (value !== profile.name && vless.countByName(value) > 0) return "error: a profile named " + value + " already exists"
      if (vless.nativeOwner) return vless.renameConfig(profile, value) ? "ok" : "error: native rename unavailable"
      return vless.renameConfig(profile, value) ? "ok" : "error: " + vless.actionRejection
    }
    function importPick(): string {
      if (vless.nativeOwner) {
        root.close()
        return vless.startNativeImport("file") ? "ok" : "error: native import unavailable"
      }
      return vless.pickConfigFile() ? "ok" : "error: " + vless.actionRejection
    }
    function importPaste(): string {
      if (vless.nativeOwner) return vless.startNativeImport("clipboard") ? "ok" : "error: native import unavailable"
      return vless.pasteConfig() ? "ok" : "error: " + vless.actionRejection
    }
    // Headless export — no warning dialog: an explicit path in argv is
    // already deliberate in a way a panel click is not. The file lands 0600.
    function exportConfig(target: string, path: string): string {
      var resolved = vless.resolveTarget(target)
      if (!resolved.profile) return "error: " + resolved.error
      if (String(path || "") === "") return "error: no destination path"
      return vless.exportToPath(resolved.profile, path) ? "ok" : "error: " + vless.actionRejection
    }
    // The QR has its own window, so this never touches the panel — a
    // headless caller gets the code centred on screen and nothing else.
    function qr(target: string): string {
      var resolved = vless.resolveTarget(target)
      if (!resolved.profile) return "error: " + resolved.error
      // "ok" has to mean a code is coming: with no panel in the way, the
      // return value is the only thing a headless caller gets back.
      var problem = vless.showQr(resolved.profile)
      return problem === "" ? "ok" : "error: " + (vless.nativeOwner ? root.textFor(problem) : problem)
    }
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: vless.showBarThroughput && (vless.nativeOwner ? root.nativeView.connected : vless.active) && vless.barThroughput !== ""
      ? root.barStatusIcon + " " + vless.barThroughput
      : root.barStatusIcon
    slotSize: vless.showBarThroughput && (vless.nativeOwner ? root.nativeView.connected : vless.active) && vless.barThroughput !== "" && !vertical
      ? Style.bar.iconSlot * 4 : Style.bar.iconSlot
    tooltipText: root.safeTooltip(root.barTooltip, 220)
    foreground: root.barIconColor
    onPressed: function(buttonCode) {
      if (buttonCode === Qt.RightButton) {
        if (vless.nativeOwner) {
          if (root.nativeView.connected || vless.nativeCanTargetedStop || root.nativeObservedTransitionStop)
            root.nativeToggleConnection()
          else root.open()
        } else if (vless.active) vless.disconnectAll()
        else root.open()
      } else if (buttonCode === Qt.MiddleButton) {
        vless.refresh()
        if (!vless.nativeOwner) vless.refreshExitIp()
      } else {
        // Left click opens/closes the panel — the VPN toggle lives on the
        // hero switch, the `t` key, and the IPC `toggle` command.
        root.toggle()
      }
    }
  }

  KeyboardPanel {
    id: panel
    anchorItem: button
    owner: root
    bar: root.bar
    open: root.opened
    focusTarget: keyCatcher
    // Wide enough for the detail grid: two label/value pairs per row, with a
    // real endpoint ("185.55.56.151:51820", not a short TEST-NET one) and a
    // /32 tunnel address both reading in full, and the six pixels the grid
    // gives back to align with the hero switch already deducted. A hostname
    // endpoint can still outgrow it — that is what the tooltip is for.
    contentWidth: panel.fittedContentWidth(Style.space(460))
    contentHeight: panel.fittedContentHeight(
      removeReview.visible || helpPrompt.visible || subscriptionUsagePrompt.visible ? Style.space(600) : root.bootstrapRequired ? setupPage.implicitHeight : onboardingWizard.visible ? Style.space(600) : root.page === "diagnostics" ? advancedDiagnosticsPage.implicitHeight : vless.nativeOwner ? nativeColumn.implicitHeight + (nativeProfileActions.visible ? nativeProfileActions.height + Style.space(12) : 0) + (nativeAppFooter.visible ? nativeAppFooter.height + Style.space(12) : 0) : root.page === "subscriptions" ? subscriptionsColumn.implicitHeight
        : (root.page === "settings" ? settingsColumn.implicitHeight
          : (root.page === "diagnostics"
            ? advancedDiagnosticsPage.implicitHeight : column.implicitHeight)),
      Style.space(600)
    )

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      blocked: removeReview.visible || helpPrompt.visible || subscriptionUsagePrompt.visible || root.quitConfirmation || root.pendingDelete !== null || root.pendingSubscriptionDelete !== null
        || root.pendingEdit !== null || importDialog.visible || importEntryPrompt.visible || bundleImportPrompt.visible || subscriptionPrompt.visible
        || routingPresetPrompt.visible || startupPrompt.visible || onboardingWizard.visible
        || routingToolsPrompt.visible || profileSearch.activeFocus || nativeSearch.activeFocus
        || root.panelTabFocusActive || advancedDiagnosticsPage.keyboardControlActive
      onMoveRequested: function(dx, dy) {
        if (root.bootstrapRequired) { root.focusPanelControl(dy < 0 ? -1 : 1); return }
        if (vless.nativeOwner) { root.moveNativeCursor(dy); return }
        if (!root.cursorActive) { root.cursorActive = true; return }
        root.moveCursor(dx, dy)
      }
      onActivateRequested: { if (root.bootstrapRequired) root.focusPanelControl(1); else if (vless.nativeOwner) root.activateNativeCursor(); else if (root.cursorActive) root.activateCursor() }
      onCloseRequested: {
        if (root.collapseNativeProtocolChooser()) return
        if (root.bootstrapRequired) root.close()
        else if (root.page === "subscription") root.openSubscriptions()
        else if (root.page === "subscriptions") root.closeSubscriptions()
        else if (root.page === "diagnostics") root.closeAdvancedDiagnostics()
        else if (root.page === "settings") root.closeSettings()
        else root.close()
      }
      onTabRequested: function(direction) { root.focusPanelControl(direction) }
      onDeleteRequested: {
        if (root.bootstrapRequired) return
        if (vless.nativeOwner) return
        if (root.page === "subscriptions") {
          if (root.cursorActive && !vless.probingProfiles)
            root.pendingSubscriptionDelete = root.selectedSubscription()
        } else if (root.cursorActive && root.focusSection === "configs") {
          root.requestDelete(root.selectedProfile())
        }
      }
      onTextKey: function(t) {
        if (root.bootstrapRequired) return
        if (root.page === "diagnostics") {
          if (t === "r" || t === "R") vless.refreshAdvancedDiagnostics()
          else if (t === "/") advancedDiagnosticsPage.resetSearchFocus()
          return
        }
        if (vless.nativeOwner) {
          if (t === "r" || t === "R") vless.refresh()
          else if (t === "g" || t === "G") root.openSettings()
          else if (t === "s" || t === "S") root.openSubscriptions()
          else if (root.page === "main" || root.page === "subscription") {
            if (t === "t" || t === "T") root.nativeToggleConnection()
            else if (t === "/") nativeSearch.forceActiveFocus()
            else if ((t === "q" || t === "Q") && root.nativeSelectedRecord() !== null)
              root.nativeQrRefusalCode = vless.showQr(root.nativeSelectedRecord())
          }
          return
        }
        if (root.page === "diagnostics") {
          if (t === "r" || t === "R") vless.refreshAdvancedDiagnostics()
          else if (t === "/") advancedDiagnosticsPage.resetSearchFocus()
          return
        }
        if (root.page === "settings") {
          if (t === "s" || t === "S") root.openSubscriptions()
          else if (t === "r" || t === "R") vless.refresh()
          return
        }
        if (root.page === "subscriptions") {
          if (t === "a" || t === "A") root.addSubscription()
          else if (t === "r" || t === "R") vless.refreshAllSubscriptions()
          else if ((t === "e" || t === "E") && root.cursorActive)
            root.editSubscription(root.selectedSubscription())
          else if ((t === "p" || t === "P") && root.cursorActive)
            root.toggleSubscriptionProbe(root.selectedSubscription())
          else if ((t === "x" || t === "X") && root.cursorActive && !vless.probingProfiles)
            root.pendingSubscriptionDelete = root.selectedSubscription()
          return
        }
        if (t === "t" || t === "T") vless.toggle()
        else if (t === "g" || t === "G") root.openSettings()
        else if (t === "/") root.openProfileSearch()
        else if (t === "r" || t === "R") vless.refresh()
        else if (t === "d" || t === "D") vless.disconnectAll()
        else if (t === "i" || t === "I") vless.pickConfigFile()
        else if (t === "v" || t === "V") vless.pasteConfig()
        else if (t === "f" || t === "F") {
          var favoriteProfile = root.selectedProfile()
          if (root.cursorActive && root.focusSection === "configs" && favoriteProfile)
            vless.toggleFavorite(favoriteProfile)
        }
        else if ((t === "s" || t === "S") && vless.supports("subscriptions")) root.openSubscriptions()
        else if (t === "p" || t === "P") {
          var row = root.selectedRow()
          if (root.cursorActive && root.focusSection === "configs"
              && row && row.kind === "subscription")
            root.toggleSubscriptionProbe(row.subscription)
        }
        // e and n skip the chooser, but not the closing: the panel is as much
        // in the way of zenity and of the rename window as it is of the QR.
        else if (t === "e" || t === "E") {
          if (root.cursorActive && root.focusSection === "configs") {
            if (root.handOffToEditor(root.selectedProfile())) root.close()
          }
        }
        else if (t === "n" || t === "N") {
          if (root.cursorActive && root.focusSection === "configs"
              && root.requestRename(root.selectedProfile())) root.close()
        }
        else if (t === "q" || t === "Q") {
          if (root.cursorActive && root.focusSection === "configs") vless.showQr(root.selectedProfile())
          else if (vless.active) vless.showQr(vless.primaryProfile)
        }
      }

      // The row highlight is the keyboard cursor, and only a cursor target
      // ever moved it — so leaving a row for the hero or the CONFIGS header
      // changed nothing and the row it left stayed lit. This sink lies under
      // the whole panel and takes the hover the instant no cursor target
      // holds it, which is exactly "the pointer left the list". Rows and
      // buttons sit above it and keep their hover, so a row holds its cursor
      // while the pointer is on its own actions. NoButton so clicks still
      // reach the items above it.
      MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.NoButton
        hoverEnabled: true
        onEntered: root.cursorActive = false
      }

      // The sink catches an exit that lands somewhere else in the panel; it
      // cannot catch one that lands nowhere. A pointer leaving the window
      // from a row enters nothing, so the row it left kept the cursor and
      // stayed lit under a pointer that was gone. A non-blocking handler,
      // hovered for the whole panel: rows and buttons below it keep their
      // own hover, and this only goes false when the pointer is out.
      HoverHandler {
        onHoveredChanged: if (!hovered) root.cursorActive = false
      }

      Flickable {
        id: setupFlick
        Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
        anchors.fill: parent
        visible: root.bootstrapRequired
        clip: true
        contentWidth: width
        contentHeight: setupPage.implicitHeight
        boundsBehavior: Flickable.StopAtBounds
        interactive: contentHeight > height && !root.modalInputActive
        ScrollBar.vertical: OmaScrollBar { policy: root.modalInputActive ? ScrollBar.AlwaysOff : ScrollBar.AsNeeded }
        SetupPage {
          id: setupPage
          width: Math.max(0, setupFlick.width - root.scrollGutter)
          locale: root.uiLocale
          componentReview: root.componentSetupReview
          reviewCoreState: onboardingWizard.nativeCoreState
          panelOpen: root.opened
          nativeEffectBlocked: removeReview.terminalOpened || vless.nativeActionRunning || vless.nativePending !== null
            || vless.nativeOutcomeUnknown || vless.nativeQuitting
          onReady: function(runtimeResumed) {
            vless.enterNativeReadOnly()
            vless.nativeRuntimeRefreshing = runtimeResumed
            vless.refreshAfterChange()
          }
          onFactsRefreshRequested: if (vless.nativeOwner) vless.refreshNativeCoreSetup()
          onHelpRequested: function(section, returnFocus) { root.openHelp(section, returnFocus) }
          onRemoveRequested: function(control) { root.openRemoval(control) }
          onTerminalRequested: root.close()
          onCloseRequested: {
            if (root.componentSetupReview) {
              root.componentSetupReview = false
              Qt.callLater(function() { keyCatcher.forceActiveFocus() })
            } else root.close()
          }
        }
      }

      Flickable {
        id: nativeFlick
        Keys.onPressed: function(event) { root.handleNativeNavigationKey(event) }
        anchors.top: parent.top
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.bottom: nativeProfileActions.visible ? nativeProfileActions.top : parent.bottom
        anchors.bottomMargin: nativeProfileActions.visible ? Style.space(12) : 0
        visible: !root.bootstrapRequired && vless.nativeOwner && root.page !== "diagnostics"
        clip: true
        contentWidth: width
        contentHeight: nativeColumn.implicitHeight
        boundsBehavior: Flickable.StopAtBounds
        interactive: contentHeight > height && !root.modalInputActive
        ScrollBar.vertical: OmaScrollBar { policy: root.modalInputActive ? ScrollBar.AlwaysOff : ScrollBar.AsNeeded }
        ColumnLayout {
          id: nativeColumn
          width: Math.max(0, nativeFlick.width - root.scrollGutter)
          spacing: Style.space(12)
          Item {
            id: nativeHeader
            Layout.fillWidth: true
            implicitHeight: nativeHero.implicitHeight
            visible: root.page === "main"
            readonly property real controlHeight: Math.max(Style.space(32), Style.font.icon + Style.spacing.sm * 2, Style.font.body + Style.spacing.controlPaddingY * 2)
            PanelHero {
              id: nativeHero
              width: parent.width
              title: "OmaVLESS"
              meta: root.nativeTransitionKind === "mode" ? root.textFor("native.modeSwitch.meta")
                : root.nativeStatusWaiting ? root.textFor("native.progress.meta")
                : root.textFor("native.state." + root.nativeView.state)
              foreground: root.foreground
              fontFamily: root.fontFamily
              iconOpacity: root.nativeView.connected || root.nativeStatusWaiting ? 1 : 0.5
              iconComponent: Component {
                PlainText {
                  text: root.heroStatusIcon
                  color: root.nativeStatusWaiting ? Commons.Color.accent : root.iconColor
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.display
                  RotationAnimation on rotation { from: 0; to: 360; duration: 1200; loops: Animation.Infinite; running: root.nativeTransitionKind !== "" }
                }
              }
              trailingControl: Component {
                Row {
                  height: nativeHeader.controlHeight
                  spacing: Style.space(4)
                  OmaNavigationButton {
                    size: nativeHeader.controlHeight
                    iconText: "󰒓"
                    focusable: true
                    tooltipText: root.textFor("tooltip.settings")
                    anchors.verticalCenter: parent.verticalCenter
                    foreground: root.foreground
                    fontFamily: root.fontFamily
                    Component.onCompleted: root.nativeSettingsControl = this
                    Component.onDestruction: root.nativeSettingsControl = null
                    onClicked: root.openSettings()
                  }
                  ToggleSwitch {
                    activeFocusOnTab: enabled
                    anchors.verticalCenter: parent.verticalCenter
                    checked: root.nativeView.connected
                    busy: vless.nativeActionRunning || root.nativeTransitionKind !== ""
                    enabled: !busy && !vless.nativeCanTargetedStop && root.nativePowerAction() !== ""
                    cursorRing: false
                    hasCursor: activeFocus
                    width: trackWidth + Style.space(12)
                    height: nativeHeader.controlHeight
                    foreground: root.foreground
                    Component.onCompleted: root.nativePowerControl = this
                    Component.onDestruction: root.nativePowerControl = null
                    onToggled: root.nativeToggleConnection()
                    Keys.onReturnPressed: if (enabled && !busy) root.nativeToggleConnection()
                    Keys.onEnterPressed: if (enabled && !busy) root.nativeToggleConnection()
                    Keys.onSpacePressed: if (enabled && !busy) root.nativeToggleConnection()
                  }
                }
              }
            }
          }

          PlainText {
            Layout.fillWidth: true
            readonly property var target: root.nativePowerTarget()
            visible: root.page === "main" && (root.nativePowerConfirmationStale
              || (root.nativeView.state === "disconnected" && root.nativeView.profiles.length > 0))
            text: root.nativePowerConfirmationStale ? root.textFor("native.power.changed")
              : target ? root.textFor("native.power.target", {name:target.name}) : root.textFor("native.power.choose")
            textFormat: Text.PlainText
            color: root.nativePowerConfirmationStale ? root.urgent : root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.Wrap
          }

          // Ordinary app lifecycle, not setup or VPN connection. Keep the
          // existing panel, mode selector and fixed profile dock in place.
          Flow {
            Layout.fillWidth: true
            visible: root.page === "main" && root.runtimePanelState !== ""
            spacing: Style.space(8)
            Button {
              id: nativeStartApp
              text: root.textFor(root.runtimePanelState === "appStarting" ? "native.state.appStarting" : "native.app.start")
              bordered: true
              focusable: true
              foreground: Commons.Color.accent
              enabled: root.runtimePanelState === "appStopped" && !setupPage.busy && !setupPage.nativeEffectBlocked && !setupPage.terminalOpened
              opacity: enabled ? 1 : 0.45
              Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
              onClicked: setupPage.install("start-app")
            }
            Button {
              id: nativeStartCheck
              text: root.textFor("setup.check")
              bordered: true
              focusable: true
              enabled: !setupPage.busy
              opacity: enabled ? 1 : 0.45
              Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
              onClicked: setupPage.check()
            }
            Button {
              id: nativeStartHelp
              text: root.textFor("setup.guide_short")
              bordered: true
              focusable: true
              Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
              onClicked: root.openHelp("install", nativeStartHelp)
            }
          }
          PlainText {
            Layout.fillWidth: true
            visible: root.page === "main" && root.runtimePanelState === "appStartFailed"
            text: root.textFor("native.app.start_failed")
            color: root.urgent
            font.family: root.fontFamily
            font.pixelSize: Style.font.body
            wrapMode: Text.Wrap
          }

          PlainText {
            id: nativeConnectedIdentity
            Layout.fillWidth: true
            visible: (root.page === "main" || root.page === "subscription") && root.nativeTransitionKind === "" && root.nativeActiveProfile !== null
            text: root.nativeActiveProfile ? root.textFor("native.profile.active", {name:root.nativeActiveProfile.name}) : ""
            textFormat: Text.PlainText
            color: root.foreground
            font.family: root.fontFamily
            font.pixelSize: Style.font.body
            wrapMode: Text.Wrap
          }

          BorderSurface {
            id: nativeModeTransitionCard
            Layout.fillWidth: true
            visible: root.page === "main" && root.nativeTransitionKind !== ""
            implicitHeight: nativeModeTransitionContent.implicitHeight + Style.space(20)
            color: Util.alpha(Commons.Color.accent, 0.07)
            borderSpec: Border.flat(Util.alpha(Commons.Color.accent, 0.7), Style.normalBorderWidth)
            radius: Style.cornerRadius
            RowLayout {
              id: nativeModeTransitionContent
              anchors.fill: parent
              anchors.margins: Style.space(10)
              spacing: Style.space(10)
              PlainText {
                text: root.transitionIcon
                color: Commons.Color.accent
                font.family: root.fontFamily
                font.pixelSize: Style.font.title
                RotationAnimation on rotation { from: 0; to: 360; duration: 1200; loops: Animation.Infinite; running: root.nativeTransitionKind !== "" }
              }
              ColumnLayout {
                Layout.fillWidth: true
                spacing: Style.space(3)
                PlainText { Layout.fillWidth: true; text: root.nativeTransitionTitle; textFormat: Text.PlainText; color: Commons.Color.accent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
                PlainText { Layout.fillWidth: true; text: root.textFor(root.nativeTransitionKind === "mode" ? "native.modeSwitch.detail" : "native.progress.verify"); textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
              }
            }
          }

          PlainText {
            Layout.fillWidth: true
            visible: vless.nativeFileExportStatus !== ""
            text: vless.nativeFileExportStatus !== "" ? root.textFor((vless.nativeFileExportKind === "report" ? "native.supportExport." : "native.fileExport.") + vless.nativeFileExportStatus) : ""
            color: ["failed", "pickerUnavailable", "helperUnavailable"].indexOf(vless.nativeFileExportStatus) >= 0 ? root.urgent : root.dim
            font.family: root.fontFamily; font.pixelSize: Style.font.body
            wrapMode: Text.Wrap
          }
          RowLayout {
            visible: root.page !== "main"
            Layout.fillWidth: true
            spacing: Style.space(10)
            OmaNavigationButton { id: nativeSettingsBack; iconText: "󰁍"; tooltipText: root.textFor("common.back"); focusable: true; onClicked: { if (root.page === "subscription") root.openSubscriptions(); else root.page = "main"; nativeFlick.contentY = 0 } }
            PlainText { Layout.fillWidth: true; Layout.minimumWidth: 0; text: root.page === "subscription" ? (root.nativeSubscription ? root.nativeSubscription.name : "") : root.textFor(root.page === "subscriptions" ? "settings.subscriptions" : "settings.title"); elide: Text.ElideRight; color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.title }
            OmaNavigationButton { id: nativeRefresh; visible: root.page !== "subscription"; iconText: "󰑓"; tooltipText: root.textFor("common.refresh"); focusable: true; enabled: !vless.statusProcessRunning && !vless.nativeActionRunning; onClicked: vless.refresh() }
          }
          PanelSectionHeader { Layout.fillWidth: true; visible: root.page === "settings"; text: root.textFor("settings.appearance"); foreground: root.foreground; fontFamily: root.fontFamily }
          PlainText { Layout.fillWidth: true; visible: root.page === "settings" && root.nativeMetadataAction !== "" && root.nativeMetadataAction.indexOf("subscription-") !== 0 && root.nativeMetadataAction.indexOf("profile-") !== 0; text: root.nativeMetadataText; textFormat: Text.PlainText; color: Commons.Color.accent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: root.page === "settings" && vless.nativeMetadataErrorCode !== "" && vless.nativeMetadataErrorAction.indexOf("subscription-") !== 0 && vless.nativeMetadataErrorAction.indexOf("profile-") !== 0; text: vless.nativeMetadataErrorCode ? root.textFor("error." + vless.nativeMetadataErrorCode) : ""; textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          SettingsActionRow { id: nativeLanguageRow; Layout.fillWidth: true; visible: root.page === "settings"; title: root.textFor("settings.language"); description: root.textFor("settings.language_description"); actionText: root.languageSettingLabel(); onAction: root.cycleLanguageSetting() }
          SettingsActionRow {
            id: nativeThroughputSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.bar_throughput")
            description: root.textFor("traffic.native_note")
            actionText: root.textFor(vless.showBarThroughput ? "common.on" : "common.off")
            onAction: root.setWidgetSetting("showBarThroughput", !vless.showBarThroughput, true)
          }
          PlainText { Layout.fillWidth: true; visible: vless.nativeSnapshotFailed && root.runtimePanelState === "" && !vless.nativeRuntimeRefreshing; text: root.textFor("native.refreshFailed"); textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeActionRunning && root.nativeTransitionKind === "" && !vless.nativeMetadataBusy; text: root.textFor("native.pending"); textFormat: Text.PlainText; color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeOutcomeUnknown; text: root.textFor("native.unknownOutcome"); textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeActionCode !== ""; text: vless.nativeActionCode ? root.textFor("error." + vless.nativeActionCode) : ""; textFormat: Text.PlainText; color: vless.nativeActionCode === "dns_pair_required" ? root.foreground : root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeImportBusy; text: root.textFor("native.importBusy"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeImportCode !== ""; text: vless.nativeImportCode ? root.nativeImportErrorText() : ""; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          Button {
            id: nativeRecoveryDisconnect
            visible: vless.nativeCanTargetedStop || vless.nativeStopAttempt !== null || recoveryStop
            readonly property bool recoveryStop: vless.nativeCanStop
              && ["", "starting", "reconnecting"].indexOf(root.nativeTransitionKind) >= 0
              && !vless.nativeMetadataBusy && root.nativeView.state !== "disconnected" && !root.nativeView.connected
            text: root.textFor(vless.nativeCanTargetedStop || vless.nativeStopAttempt !== null ? "action.stop_connecting" : "action.disconnect")
            focusable: true
            bordered: true
            enabled: !root.modalInputActive && !vless.nativeOutcomeUnknown
              && (vless.nativeCanTargetedStop || recoveryStop)
            onClicked: if (enabled) vless.requestNativeAction("disconnect", "", "")
          }
          PlainText {
            Layout.fillWidth: true
            visible: vless.nativeStopAttempt !== null
            text: visible ? root.textFor("native.stop." + vless.nativeStopAttempt.state) : ""
            textFormat: Text.PlainText
            color: vless.nativeStopAttempt && vless.nativeStopAttempt.state === "unknown" ? root.urgent : root.foreground
            font.family: root.fontFamily
            font.pixelSize: Style.font.body
            wrapMode: Text.Wrap
          }
          PlainText {
            Layout.fillWidth: true
            visible: nativeRecoveryDisconnect.visible && root.nativeView.state === "failed"
            text: root.textFor("native.connection.retry_after_disconnect")
            textFormat: Text.PlainText
            color: root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.Wrap
          }
          PanelSectionHeader { Layout.fillWidth: true; visible: root.page === "settings"; text: root.textFor("settings.connections"); foreground: root.foreground; fontFamily: root.fontFamily }
          // Primary connection controls stay on the main page, like the
          // reference frontend. Settings reuses this same action surface.
          RowLayout {
            id: nativeModeButtons
            visible: root.page === "main" || root.page === "settings"
            opacity: root.runtimePanelState !== "" ? 0.45 : 1
            Layout.fillWidth: true
            spacing: Style.space(6)
            Button { id: nativeGlobal; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.nativeModeLabel("global"); foreground: root.nativeView.modeConfirmed && root.nativeView.mode === "global" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanAct && root.nativeView.mode !== "global"; onClicked: vless.requestNativeAction("mode", "", "global") }
            Button { id: nativeRule; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.nativeModeLabel("rule"); foreground: root.nativeView.modeConfirmed && root.nativeView.mode === "rule" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanAct && (root.nativeView.mode !== "rule" || vless.nativeSnapshot.routing.storedPreset === ""); onClicked: root.requestRoutingMode("rule") }
            Button { id: nativeDirect; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.nativeModeLabel("direct"); foreground: root.nativeView.modeConfirmed && root.nativeView.mode === "direct" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanAct && root.nativeView.mode !== "direct"; onClicked: vless.requestNativeAction("mode", "", "direct") }
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "settings"; text: root.textFor("native.settings.modeHelp"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          SettingsActionRow {
            id: nativeRoutingPresetSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.routing_profile_label")
            description: root.runtimePanelState !== "" ? root.runtimeDataUnavailableText() : vless.nativeSnapshot && vless.nativeSnapshot.routing.storedPreset !== ""
              ? root.textFor("settings.routing_selected", {name: root.routingPresetCountryText(vless.routingPresetById(vless.nativeSnapshot.routing.storedPreset))})
              : root.textFor("settings.routing_choose")
            actionText: root.textFor("common.configure")
            actionEnabled: vless.nativeCanAct
            onAction: {
              root.nativeRoutingPresetSwitchMode = false
              routingPresetPrompt.openWith(vless.nativeSnapshot ? vless.nativeSnapshot.routing.storedPreset : "")
            }
          }
          ColumnLayout {
            Layout.fillWidth: true
            visible: root.page === "settings"
            spacing: Style.space(6)
            PlainText { Layout.fillWidth: true; text: root.textFor("dns.title"); color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            PlainText {
              Layout.fillWidth: true
              text: !vless.nativeFactsCurrent || !vless.nativeSnapshot.dns || vless.nativeSnapshot.dns.source === "unavailable" ? root.textFor("dns.unavailable")
                : vless.nativeSnapshot.dns.source === "custom" ? root.textFor("dns.custom")
                : vless.nativeSnapshot.desired.connected || vless.nativeSnapshot.lastKnownActual !== "disconnected"
                  ? root.textFor("dns.disconnect_first") : root.textFor("dns.next_connection")
              color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap
            }
            RowLayout {
              Layout.fillWidth: true
              spacing: Style.space(6)
              Button { id: nativeDnsDefault; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.textFor("dns.preset-default"); foreground: vless.nativeFactsCurrent && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.source === "bundled" && vless.nativeSnapshot.dns.preset === "preset-default" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanSaveDns && vless.nativeSnapshot.dns.preset !== "preset-default"; onClicked: vless.requestNativeDns("preset-default") }
              Button { id: nativeDnsGoogle; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.textFor("dns.google"); foreground: vless.nativeFactsCurrent && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.source === "bundled" && vless.nativeSnapshot.dns.preset === "google" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanSaveDns && vless.nativeSnapshot.dns.preset !== "google"; onClicked: vless.requestNativeDns("google") }
              Button { id: nativeDnsCloudflare; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.textFor("dns.cloudflare"); foreground: vless.nativeFactsCurrent && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.source === "bundled" && vless.nativeSnapshot.dns.preset === "cloudflare" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanSaveDns && vless.nativeSnapshot.dns.preset !== "cloudflare"; onClicked: vless.requestNativeDns("cloudflare") }
            }
          }
          ColumnLayout {
            id: recordedTrafficSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            spacing: Style.space(6)
            PlainText { Layout.fillWidth: true; text: root.textFor("stats.title"); font.family: root.fontFamily; font.pixelSize: Style.font.body; color: root.foreground; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; text: root.textFor("stats.scope"); font.family: root.fontFamily; font.pixelSize: Style.font.caption; color: root.dim; wrapMode: Text.Wrap }
            PlainText {
              Layout.fillWidth: true
              text: vless.nativeStatisticsPending !== null ? root.textFor("stats.saving")
                : vless._nativeStatisticsRead !== null && !vless.nativeStatisticsCurrent ? root.textFor("stats.checking")
                : !vless.nativeStatisticsCurrent ? root.textFor("stats.unavailable")
                : root.textFor(vless.nativeStatisticsFact.enabled ? "stats.enabled" : "stats.disabled")
              font.family: root.fontFamily; font.pixelSize: Style.font.body; color: root.foreground; wrapMode: Text.Wrap
            }
            PlainText { Layout.fillWidth: true; visible: vless.nativeStatisticsCurrent && vless.nativeStatisticsFact.since > 0; text: visible ? root.textFor("stats.since", {date:NativeSnapshot.statisticsSince(vless.nativeStatisticsFact.since)}) : ""; font.family: root.fontFamily; font.pixelSize: Style.font.caption; color: root.dim; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; visible: vless.nativeStatisticsCurrent; text: visible ? root.textFor("stats.received", {bytes:NativeSnapshot.statisticsBytes(vless.nativeStatisticsFact.received, root.uiLocale)}) : ""; font.family: root.fontFamily; font.pixelSize: Style.font.body; color: root.foreground; wrapMode: Text.WrapAnywhere }
            PlainText { Layout.fillWidth: true; visible: vless.nativeStatisticsCurrent; text: visible ? root.textFor("stats.sent", {bytes:NativeSnapshot.statisticsBytes(vless.nativeStatisticsFact.sent, root.uiLocale)}) : ""; font.family: root.fontFamily; font.pixelSize: Style.font.body; color: root.foreground; wrapMode: Text.WrapAnywhere }
            PlainText { Layout.fillWidth: true; visible: vless.nativeStatisticsCurrent && vless.nativeStatisticsFact.partial; text: root.textFor(vless.nativeStatisticsFact && vless.nativeStatisticsFact.overflow ? "stats.overflow" : "stats.partial"); font.family: root.fontFamily; font.pixelSize: Style.font.caption; color: root.dim; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; visible: !!vless.nativeSnapshot && (vless.nativeSnapshot.desired.connected || vless.nativeSnapshot.lastKnownActual !== "disconnected") && vless.nativeStatisticsCurrent; text: root.textFor("stats.disconnect_first"); font.family: root.fontFamily; font.pixelSize: Style.font.caption; color: root.dim; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; visible: vless.nativeStatisticsError !== ""; text: visible ? root.textFor(vless.nativeStatisticsError) : ""; font.family: root.fontFamily; font.pixelSize: Style.font.caption; color: root.urgent; wrapMode: Text.Wrap }
            Button { id: nativeStatisticsToggle; Layout.fillWidth: true; text: root.textFor(vless.nativeStatisticsFact && vless.nativeStatisticsFact.enabled ? "stats.disable" : "stats.enable"); foreground: Commons.Color.accent; bordered: true; focusable: true; enabled: vless.nativeCanSaveStatistics; onClicked: { root.statisticsResetRevision = -1; vless.requestNativeStatistics(vless.nativeStatisticsFact.enabled ? "off" : "on", vless.nativeStatisticsFact.revision) } }
            Button { id: nativeStatisticsCheck; Layout.fillWidth: true; text: root.textFor("stats.check"); bordered: true; focusable: true; enabled: vless.nativeStatisticsEligible && vless.nativeStatisticsPending === null && vless._nativeStatisticsRead === null; onClicked: vless.readNativeStatistics(true) }
            Button { id: nativeStatisticsReviewReset; Layout.fillWidth: true; text: root.textFor("stats.reset_review"); bordered: true; focusable: true; enabled: vless.nativeCanSaveStatistics && vless.nativeStatisticsFact.since > 0; onClicked: { root.statisticsResetRevision = vless.nativeStatisticsFact.revision; root.statisticsResetInstance = vless.nativeSnapshot.instanceId; root.statisticsResetSince = vless.nativeStatisticsFact.since; nativeStatisticsCancelReset.forceActiveFocus() } }
            ColumnLayout {
              id: nativeStatisticsResetReview
              Layout.fillWidth: true
              visible: root.statisticsResetRevision >= 0 && vless.nativeStatisticsCurrent && vless.nativeSnapshot !== null && vless.nativeSnapshot.instanceId === root.statisticsResetInstance && vless.nativeStatisticsFact.revision === root.statisticsResetRevision && vless.nativeStatisticsFact.since === root.statisticsResetSince
              Keys.onEscapePressed: function(event) { root.statisticsResetRevision = -1; nativeStatisticsReviewReset.forceActiveFocus(); event.accepted = true }
              PlainText { Layout.fillWidth: true; text: root.textFor("stats.reset_notice"); font.family: root.fontFamily; font.pixelSize: Style.font.body; color: root.foreground; wrapMode: Text.Wrap }
              Button { id: nativeStatisticsCancelReset; Layout.fillWidth: true; text: root.textFor("common.cancel"); bordered: true; focusable: true; onClicked: { root.statisticsResetRevision = -1; nativeStatisticsReviewReset.forceActiveFocus() } }
              Button { id: nativeStatisticsConfirmReset; Layout.fillWidth: true; text: root.textFor("stats.reset"); foreground: root.urgent; bordered: true; focusable: true; enabled: vless.nativeCanSaveStatistics && vless.nativeStatisticsFact.revision === root.statisticsResetRevision; onClicked: { var revision = root.statisticsResetRevision; root.statisticsResetRevision = -1; vless.requestNativeStatistics("reset", revision); nativeStatisticsReviewReset.forceActiveFocus() } }
            }
          }
          SettingsActionRow {
            id: nativeRoutingToolsSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.routing_tools")
            description: root.runtimePanelState !== "" ? root.runtimeDataUnavailableText() : root.textFor("settings.routing_tools_description", {count: root.localizedCount("custom_rule", vless.nativeSnapshot ? vless.nativeSnapshot.routing.customRuleCount : 0)})
            actionText: root.textFor("common.open")
            onAction: root.openRoutingTools()
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "settings" && vless.nativeRoutingErrorCode !== ""; text: root.textFor(vless.nativeRoutingErrorCode); color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          SettingsActionRow { id: nativeProvidersRefresh; Layout.fillWidth: true; visible: root.page === "settings"; title: root.textFor("settings.remote_rules"); description: root.nativeProviderUpdateDescription(); actionText: root.textFor("common.refresh"); actionEnabled: vless.nativeCanAct && !vless.nativeBatchBusy; onAction: vless.refreshRuleProviders() }
          SettingsActionRow { id: nativeSubscriptionsSetting; Layout.fillWidth: true; visible: root.page === "settings"; title: root.textFor("settings.subscriptions"); description: root.runtimePanelState !== "" ? root.runtimeDataUnavailableText() : root.localizedCount("provider", root.nativeView.subscriptions.length); actionText: root.textFor("common.open"); onAction: root.openSubscriptions() }
          PanelSectionHeader { Layout.fillWidth: true; visible: root.page === "settings"; text: root.textFor("settings.setup_startup"); foreground: root.foreground; fontFamily: root.fontFamily }
          SettingsActionRow {
            id: nativeCoreSetupRow
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.mihomo_core")
            description: root.nativeCoreSetupDescription()
            actionText: root.textFor("native.setup.check_facts")
            actionEnabled: !vless.nativeCoreSetupBusy
            onAction: vless.refreshNativeCoreSetup()
          }
          SettingsActionRow {
            id: nativeOnboardingSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.setup_assistant")
            description: root.textFor("settings.setup_description")
            actionText: root.textFor("common.open")
            actionEnabled: vless.nativeSnapshot !== null && !vless.nativeSnapshotFailed && !vless.nativePending
            onAction: root.openOnboarding(1)
          }
          SettingsActionRow {
            id: nativeAppStartupRow
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("native.startup.app_title")
            description: root.textFor(vless.nativeAppStartupState === "loading" ? "common.loading"
              : "native.startup.app_" + vless.nativeAppStartupState) + "\n" + root.textFor(
                vless.nativeAppStartupState === "off" ? "native.startup.app_enable_help" : "native.startup.app_scope")
            actionText: root.textFor("native.setup.check_facts")
            actionEnabled: vless.nativeAppStartupCanRead
            onAction: vless.refreshNativeAppStartup()
          }
          SettingsActionRow {
            id: nativeStartupSummaryRow
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("native.startup.vpn_title")
            description: root.nativeStartupSummaryText() + "\n" + root.textFor(vless.nativeStartupAvailable ? "native.startup.configure_scope" : "native.startup.scope")
            actionVisible: vless.nativeStartupAvailable
            actionText: root.textFor("common.edit")
            actionEnabled: vless.nativeStartupAvailable
            onAction: startupPrompt.openWith(vless.nativeSnapshot.startup)
          }
          SettingsActionRow {
            id: nativeHelpersRefresh
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("native.helpers.title")
            description: root.textFor(vless.nativeDesktopLoading ? "common.loading" : vless.nativeDesktopCapabilities ? "native.helpers.scope" : "native.helpers.unavailable")
            actionText: root.textFor("native.setup.check_facts")
            actionEnabled: !vless.nativeDesktopLoading
            onAction: vless.refreshNativeDesktopCapabilities()
          }
          SettingsActionRow {
            id: nativeFileImportRow
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.file_import")
            description: !vless.nativeDesktopCapabilities ? root.textFor("native.helpers.unavailable") : vless.nativeDesktopCapabilities.filePicker
              ? root.textFor("settings.file_picker_provider", {provider:vless.nativeDesktopCapabilities.filePicker}) : root.textFor("settings.file_picker_missing")
            actionVisible: !!vless.nativeDesktopCapabilities && !vless.nativeDesktopCapabilities.filePicker
            actionText: root.textFor(vless.nativeDesktopCapabilities && vless.nativeDesktopCapabilities.filePicker ? "common.ready" : "common.copy_command")
            actionEnabled: !!vless.nativeDesktopCapabilities && !vless.nativeDesktopCapabilities.filePicker && vless.nativeDesktopCapabilities.clipboardWriteAvailable && !vless.copying
            onAction: vless.copyText(root.filePickerInstallCommand)
          }
          SettingsActionRow {
            id: nativeProfileEditorRow
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.profile_editor")
            description: root.textFor(!vless.nativeDesktopCapabilities ? "native.helpers.unavailable" : vless.nativeDesktopCapabilities.configEditorAvailable ? "settings.profile_editor_ready" : "settings.profile_editor_missing")
            actionVisible: !!vless.nativeDesktopCapabilities && !vless.nativeDesktopCapabilities.configEditorAvailable
            actionText: root.textFor(vless.nativeDesktopCapabilities && vless.nativeDesktopCapabilities.configEditorAvailable ? "common.ready" : "common.copy_command")
            actionEnabled: !!vless.nativeDesktopCapabilities && !vless.nativeDesktopCapabilities.configEditorAvailable && vless.nativeDesktopCapabilities.clipboardWriteAvailable && !vless.copying
            onAction: vless.copyText(root.profileEditorInstallCommand)
          }
          SettingsActionRow {
            id: nativeQrExportRow
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.qr_export")
            description: root.textFor(!vless.nativeDesktopCapabilities ? "native.helpers.unavailable" : vless.nativeDesktopCapabilities.qrEncoderAvailable ? "settings.qr_export_ready" : "settings.qr_export_missing")
            actionVisible: !!vless.nativeDesktopCapabilities && !vless.nativeDesktopCapabilities.qrEncoderAvailable
            actionText: root.textFor(vless.nativeDesktopCapabilities && vless.nativeDesktopCapabilities.qrEncoderAvailable ? "common.ready" : "common.copy_command")
            actionEnabled: !!vless.nativeDesktopCapabilities && !vless.nativeDesktopCapabilities.qrEncoderAvailable && vless.nativeDesktopCapabilities.clipboardWriteAvailable && !vless.copying
            onAction: vless.copyText(root.qrEncoderInstallCommand)
          }
          ColumnLayout {
            id: nativeTrafficSection
            Layout.fillWidth: true
            visible: root.page === "main" && root.nativeTransitionKind !== "disconnect"
              && root.nativeTransitionKind !== "stopping"
              && vless.nativeSnapshot !== null && vless.nativeSnapshot.desired.connected
            spacing: Style.space(8)
            PanelSectionHeader { Layout.fillWidth: true; text: root.textFor("traffic.native_title"); foreground: root.foreground; fontFamily: root.fontFamily }
            PlainText { Layout.fillWidth: true; visible: root.nativeTransitionKind !== "" || !vless.nativeTrafficFresh; text: root.textFor(root.nativeTransitionKind !== "" ? "native.progress.traffic" : "traffic.native_unavailable"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
            GridLayout {
              Layout.fillWidth: true
              visible: vless.nativeTrafficFresh && root.nativeTransitionKind === ""
              columns: 2
              columnSpacing: Style.space(12)
              rowSpacing: Style.space(8)
              DetailPair { Layout.fillWidth: true; label: root.textFor("metric.receiving"); value: vless.nativeTrafficValue("rxRate", true) }
              DetailPair { Layout.fillWidth: true; label: root.textFor("metric.sending"); value: vless.nativeTrafficValue("txRate", true) }
              DetailPair { Layout.fillWidth: true; label: root.textFor("metric.downloaded"); value: vless.nativeTrafficValue("rx", false) }
              DetailPair { Layout.fillWidth: true; label: root.textFor("metric.uploaded"); value: vless.nativeTrafficValue("tx", false) }
            }
            Sparkline {
              Layout.fillWidth: true
              Layout.preferredHeight: Style.space(42)
              visible: vless.nativeTrafficFresh && root.nativeTransitionKind === "" && vless.nativeRxHistory.length > 1
              rxValues: vless.nativeRxHistory
              txValues: vless.nativeTxHistory
              rxColor: root.trafficRxColor
              txColor: root.trafficTxColor
              guideColor: Util.alpha(root.foreground, 0.16)
            }
            PlainText { Layout.fillWidth: true; visible: root.showMainLatencySection && vless.nativeTrafficFresh; text: root.textFor("traffic.native_note"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          }
          ColumnLayout {
            id: nativeConnectionTestSection
            visible: root.showMainConnectionTest && root.page === "main" && root.nativeView.connected
            Layout.fillWidth: true
            spacing: Style.space(8)
            PanelSectionHeader { Layout.fillWidth: true; text: root.textFor("native.test.title"); foreground: root.foreground; fontFamily: root.fontFamily }
            RowLayout {
              Layout.fillWidth: true
              spacing: Style.space(8)
              PlainText {
                Layout.fillWidth: true
                Layout.minimumWidth: 0
                text: root.textFor("native.test." + (vless.nativeTestStatus || "idle"), {ms:vless.nativeTestResult ? vless.nativeTestResult.elapsedMs : 0})
                color: root.foreground
                font.family: root.fontFamily; font.pixelSize: Style.font.body
                wrapMode: Text.Wrap
              }
              Button { id: nativeTestButton; readonly property Item focusScrollItem: nativeConnectionTestSection; text: root.textFor(vless.nativeTestProcess ? "common.loading" : "native.test.action"); bordered: true; focusable: true; enabled: vless.nativeCanAct && vless.nativeTestProcess === null; Keys.onPressed: function(event) { root.handlePanelControlKey(event) }; onClicked: vless.startNativeConnectionTest() }
            }
            PlainText { Layout.fillWidth: true; text: root.textFor("native.test.scope"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
            PlainText {
              visible: !!vless.nativeTestResult && vless.nativeTestResult.https && vless.showExitIp
              Layout.fillWidth: true
              text: root.textFor("settings.observed_exit_ip") + ": " + (vless.nativeTestResult ? vless.nativeTestResult.observedIp : "")
              color: root.dim
              font.family: root.fontFamily; font.pixelSize: Style.font.caption
              wrapMode: Text.Wrap
            }
          }
          ColumnLayout {
            id: nativeLatencySection
            visible: root.showMainLatencySection && root.page === "main" && root.nativeTransitionKind !== "disconnect"
              && root.nativeTransitionKind !== "stopping"
              && vless.nativeSnapshot !== null && vless.nativeSnapshot.desired.connected
            Layout.fillWidth: true
            spacing: Style.space(8)
            RowLayout {
              Layout.fillWidth: true
              spacing: Style.space(8)
              PanelSectionHeader { Layout.fillWidth: true; text: root.textFor("native.ping.title"); foreground: root.foreground; fontFamily: root.fontFamily }
              Button { id: nativePingTest; readonly property Item focusScrollItem: nativeLatencySection; text: root.textFor("native.ping.test"); focusable: true; bordered: true; enabled: vless.nativePingEligible; Keys.onPressed: function(event) { root.handlePanelControlKey(event) }; onClicked: vless.testNativePing() }
            }
            GridLayout {
              Layout.fillWidth: true
              columns: 2
              columnSpacing: Style.space(12)
              DetailPair {
                Layout.fillWidth: true
                label: root.textFor("metric.ping")
                value: !vless.nativePingFresh ? "--" : vless.nativePingSummary.latency === null
                  ? root.textFor("native.ping.timeout") : root.textFor("native.ping.milliseconds", {ms:Number(vless.nativePingSummary.latency).toLocaleString(Qt.locale(root.uiLocale), "f", vless.nativePingSummary.latency > 0 && vless.nativePingSummary.latency < 10 ? 1 : 0)})
              }
              DetailPair { Layout.fillWidth: true; label: root.textFor("metric.packet_loss"); value: vless.nativePingFresh ? String(vless.nativePingSummary.loss) + "%" : "--" }
            }
            PlainText { Layout.fillWidth: true; text: root.textFor("native.ping." + (vless.nativePingStatus || "unavailable")); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          }
          PanelSectionHeader { Layout.fillWidth: true; visible: root.page === "settings"; text: root.textFor("settings.diagnostics_privacy"); foreground: root.foreground; fontFamily: root.fontFamily }
          SettingsActionRow { id: nativeDiagnosticsSetting; Layout.fillWidth: true; visible: root.page === "settings"; title: root.textFor("settings.live_diagnostics"); description: root.textFor("settings.live_diagnostics_description"); actionText: root.textFor("common.open"); onAction: root.openAdvancedDiagnostics() }
          SettingsActionRow {
            id: nativeHelpSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("help.title")
            description: root.textFor("help.settings_description")
            actionText: root.textFor("common.open")
            onAction: root.openHelp("help", nativeHelpSetting.focusTarget)
          }
          BorderSurface {
            id: nativeSupportSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            implicitHeight: nativeSupportContent.implicitHeight + Style.space(20)
            color: "transparent"
            borderSpec: Border.flat(Util.alpha(root.foreground, 0.28), Style.normalBorderWidth)
            radius: Style.cornerRadius
            readonly property Item focusTarget: nativeSupportCopy
            readonly property Item exportFocusTarget: nativeSupportSave
            ColumnLayout {
              id: nativeSupportContent
              anchors.centerIn: parent
              width: parent.width - Style.space(20)
              spacing: Style.space(8)
              PlainText { Layout.fillWidth: true; text: root.textFor("native.support.title"); color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.WordWrap }
              PlainText { Layout.fillWidth: true; text: root.textFor("native.support.scope"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.WordWrap }
              RowLayout {
                Layout.fillWidth: true
                spacing: Style.space(8)
                Item { Layout.fillWidth: true }
                Button { id: nativeSupportCopy; readonly property Item focusScrollItem: nativeSupportSetting; text: root.textFor("native.support.copy"); bordered: true; focusable: true; fontFamily: root.fontFamily; enabled: vless.nativeFactsCurrent && !vless.nativeSupportBusy && !vless.copying; Keys.onPressed: function(event) { root.handlePanelControlKey(event) }; onClicked: vless.copyNativeConfigurationReport() }
                Button { id: nativeSupportSave; readonly property Item focusScrollItem: nativeSupportSetting; text: root.textFor("native.support.save"); bordered: true; focusable: true; fontFamily: root.fontFamily; enabled: vless.nativeCanAct && vless.nativeFileExportProcess === null; Keys.onPressed: function(event) { root.handlePanelControlKey(event) }; onClicked: root.requestReportExport() }
              }
            }
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "settings" && vless.nativeSupportStatus !== ""; text: vless.nativeSupportStatus !== "" ? root.textFor("native.support." + vless.nativeSupportStatus) : ""; color: vless.nativeSupportStatus === "failed" ? root.urgent : root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          SettingsActionRow {
            id: nativeExitIpSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("settings.observed_exit_ip")
            description: root.textFor("settings.exit_ip_description")
            actionText: root.textFor(vless.showExitIp ? "common.on" : "common.off")
            onAction: root.setWidgetSetting("showExitIp", !vless.showExitIp, true)
          }
          PanelSectionHeader { Layout.fillWidth: true; visible: root.page === "settings"; text: root.textFor("settings.application"); foreground: root.foreground; fontFamily: root.fontFamily }
          SettingsActionRow {
            id: nativeQuitSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("native.quit.title")
            description: root.textFor(vless.nativeQuitFailed ? "native.quit.failed" : "native.quit.description")
            actionText: root.textFor(vless.nativeQuitting ? "native.quit.running" : "native.quit.action")
            actionEnabled: vless.nativeCanStop && !vless.nativeEditorRunning && !vless.nativeImportBusy
            onAction: root.quitConfirmation = true
          }
          SettingsActionRow {
            id: nativeRemoveSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            title: root.textFor("remove.title")
            description: root.textFor("remove.description")
            actionText: root.textFor("remove.entry")
            onAction: root.openRemoval(nativeRemoveSetting.focusTarget)
          }
          PlainText {
            id: nativeReleaseCredit
            Layout.fillWidth: true
            visible: root.page === "settings" && root.releaseCredit !== ""
            text: root.releaseCredit
            textFormat: Text.PlainText
            color: root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.Wrap
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "subscriptions"; text: root.textFor("native.subscription.help"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          Flow {
            id: nativeSubscriptionActions
            visible: root.page === "subscriptions"
            Layout.fillWidth: true
            spacing: Style.space(8)
            Button { id: nativeSubscriptionAdd; visible: root.page === "subscriptions"; text: root.textFor("common.add"); focusable: true; bordered: true; enabled: vless.nativeCanAct && !vless.nativeSubscriptionLoading && !vless.nativeSubscriptionDraft; onClicked: root.addSubscription() }
            Button { id: nativeSubscriptionRefreshAll; visible: root.page === "subscriptions" && root.nativeView.subscriptions.length > 0; text: root.textFor("native.subscriptions.update_all"); focusable: true; bordered: true; enabled: vless.nativeCanAct && !vless.nativeBatchBusy && root.nativeView.subscriptions.length > 0; onClicked: vless.refreshAllSubscriptions() }
          }
          ColumnLayout {
            Layout.fillWidth: true
            visible: vless.nativeBatchJob !== null
            PlainText { Layout.fillWidth: true; text: vless.nativeBatchJob ? root.textFor(vless.nativeBatchJob.kind === "probe" ? "action.test" : "native.batch." + vless.nativeBatchJob.kind) + " · " + root.textFor("native.batch." + (vless.nativeBatchUnknown ? "unknown" : vless.nativeBatchJob.state)) : ""; color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; text: vless.nativeBatchJob ? root.textFor("native.batch.progress", {completed:vless.nativeBatchJob.completed,total:vless.nativeBatchJob.total}) : ""; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body }
            PlainText { Layout.fillWidth: true; visible: vless.nativeBatchJob !== null && vless.nativeBatchJob.importSummary !== undefined && !vless.nativeBatchUnknown; text: visible ? I18n.importSummary(vless.nativeBatchJob.importSummary, root.uiLocale) : ""; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; visible: vless.nativeBatchJob !== null && vless.nativeBatchJob.importReasons !== undefined && !vless.nativeBatchUnknown; text: visible ? I18n.importReasons(vless.nativeBatchJob.importReasons, root.uiLocale, true) : ""; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; visible: vless.nativeBatchErrorCode !== "" || (vless.nativeBatchJob !== null && vless.nativeBatchJob.errorCode !== ""); text: root.textFor(vless.nativeBatchErrorCode !== "" ? vless.nativeBatchErrorCode : "error." + (vless.nativeBatchJob ? vless.nativeBatchJob.errorCode : "capability_unavailable")); color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            Flow {
              Layout.fillWidth: true
              spacing: Style.space(8)
              Button { id: nativeBatchCheck; visible: vless.nativeBatchUnknown; text: root.textFor("native.batch.check"); focusable: true; bordered: true; enabled: !vless.nativeBatchRequestRunning; onClicked: vless.retryNativeBatch() }
              Button { id: nativeBatchCancel; visible: vless.nativeBatchBusy; text: root.textFor("common.cancel"); focusable: true; bordered: true; enabled: !vless.nativeBatchRequestRunning && vless.nativeBatchJob !== null && vless.nativeBatchJob.cancellable && !vless.nativeBatchJob.cancelRequested; onClicked: vless.cancelNativeBatch() }
              Button { id: nativeBatchDismiss; visible: !vless.nativeBatchBusy; text: root.textFor("common.close"); focusable: true; bordered: true; onClicked: vless.dismissNativeBatch() }
              Button { id: nativeBatchAbandon; visible: vless.nativeBatchAbandonable; text: root.textFor("native.acceptState"); focusable: true; bordered: true; onClicked: vless.abandonNativeBatch() }
            }
          }
          PlainText { Layout.fillWidth: true; visible: vless.nativeSubscriptionCode !== "" && !(root.page === "main" && vless.nativeSubscriptionCode === "saved" && vless.nativeSubscriptionStatusId !== ""); text: root.nativeSubscriptionResultText(); color: vless.nativeSubscriptionCode === "unknown" ? root.urgent : root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: root.nativeMetadataAction.indexOf("subscription-") === 0 && !(root.page === "main" && root.nativeMetadataTargetId !== ""); text: root.nativeMetadataText; textFormat: Text.PlainText; color: Commons.Color.accent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: root.page === "subscriptions" && root.nativeView.subscriptions.length === 0; text: root.nativeEmptySubscriptionsText(); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          Repeater {
            id: nativeSubscriptions
            model: root.page === "subscriptions" ? nativeSubscriptionModel : null
            delegate: ColumnLayout {
              id: nativeSubscriptionRow
              required property string rowJson
              readonly property var modelData: JSON.parse(rowJson)
              property var focusTargets: [nativeSubscriptionOpen.focusTarget]
              Layout.fillWidth: true
              SettingsActionRow {
                id: nativeSubscriptionOpen
                Layout.fillWidth: true
                title: nativeSubscriptionRow.modelData.name
                description: root.localizedCount("managed_profile", nativeSubscriptionRow.modelData.profileCount) + " · " + root.subscriptionAge(nativeSubscriptionRow.modelData.updatedAt)
                actionText: root.textFor("common.open")
                onAction: root.browseNativeSubscription(nativeSubscriptionRow.modelData.id)
              }
            }
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "subscription" && root.nativeSubscription !== null; text: root.nativeSubscription ? root.localizedCount("managed_profile", root.nativeSubscription.profileCount) + " · " + root.subscriptionAge(root.nativeSubscription.updatedAt) : ""; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          Flow {
            visible: root.page === "subscription" && root.nativeSubscription !== null
            Layout.fillWidth: true
            spacing: Style.space(8)
            Button { id: nativeSubscriptionTest; text: root.textFor("native.probe.test"); focusable: true; bordered: true; enabled: vless.nativeCanAct && !vless.nativeBatchBusy && !vless.nativeBatchRequestRunning && root.nativeSubscription !== null && root.nativeView.profiles.some(function(p) { return p.subscriptionId === root.nativeSubscriptionId && !p.missing && !p.compatibilityIssue }); onClicked: vless.startNativeBatch("probe", root.nativeSubscriptionId) }
            Button { id: nativeSubscriptionSort; text: root.textFor("native.probe.sort") + (root.subscriptionSortMode(root.nativeSubscriptionId) === "pingDesc" ? " ↓" : " ↑"); focusable: true; bordered: true; enabled: root.nativeView.profiles.some(function(p) { return p.subscriptionId === root.nativeSubscriptionId && vless.probeResult(p.id) !== null }); onClicked: root.sortNativeProbeResults() }
            Button { id: nativeSubscriptionRefresh; text: root.textFor("common.refresh"); focusable: true; bordered: true; enabled: vless.nativeCanAct && !vless.nativeBatchBusy && root.nativeSubscription !== null; onClicked: vless.startNativeBatch("subscriptions", root.nativeSubscriptionId) }
            Button { id: nativeSubscriptionUsage; text: root.textFor("usage.check"); focusable: true; bordered: true; enabled: vless.nativeSubscriptionUsageEligible && !vless.nativeSubscriptionUsageBusy && root.nativeSubscription !== null; opacity: enabled ? 1 : 0.45; onClicked: root.openNativeUsage() }
            Button { id: nativeSubscriptionEdit; text: root.textFor("common.edit"); focusable: true; bordered: true; enabled: vless.nativeCanAct && root.nativeSubscription !== null && !vless.nativeSubscriptionLoading && !vless.nativeSubscriptionDraft; onClicked: root.editSubscription(root.nativeSubscription) }
            Button { id: nativeSubscriptionDelete; text: root.textFor("common.delete"); focusable: true; bordered: true; enabled: vless.nativeCanAct && root.nativeSubscription !== null; onClicked: root.requestNativeSubscriptionDelete(root.nativeSubscription) }
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "subscription" && root.nativeSubscription !== null; text: root.textFor("native.probe.scope"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          RowLayout {
            visible: root.page === "main"
            Layout.fillWidth: true
            spacing: Style.space(6)
            PlainText { Layout.fillWidth: true; Layout.alignment: Qt.AlignVCenter; text: root.textFor("profiles.title"); color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body }
            OmaNavigationButton { id: nativeSubscriptionsButton; iconText: "󰒍"; tooltipText: root.textFor("settings.subscriptions"); focusable: true; Layout.alignment: Qt.AlignVCenter; onClicked: root.openSubscriptions() }
            OmaNavigationButton { id: nativeImportEntry; iconText: "+"; tooltipText: root.textFor("import.entry.title"); focusable: true; Layout.alignment: Qt.AlignVCenter; enabled: vless.nativeCanAct && !vless.nativeImportBusy; onClicked: importEntryPrompt.open() }
            OmaNavigationButton { id: nativeImportClipboard; iconText: "󰅍"; tooltipText: root.textFor("native.importClipboard"); focusable: true; Layout.alignment: Qt.AlignVCenter; enabled: vless.nativeCanAct && !vless.nativeImportBusy; onClicked: vless.startNativeImport("clipboard") }
            OmaNavigationButton { id: nativeImportFile; iconText: "󰉓"; tooltipText: root.textFor("native.importFile"); focusable: true; Layout.alignment: Qt.AlignVCenter; enabled: vless.nativeCanAct && !vless.nativeImportBusy; onClicked: { root.close(); vless.startNativeImport("file") } }
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "main" && root.nativeMetadataAction.indexOf("profile-") === 0; text: root.nativeMetadataText; textFormat: Text.PlainText; color: Commons.Color.accent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: (root.page === "main" || root.page === "subscription") && vless.nativeMetadataErrorCode !== "" && vless.nativeMetadataErrorAction.indexOf("profile-") === 0; text: vless.nativeMetadataErrorCode ? root.textFor("error." + vless.nativeMetadataErrorCode) : ""; textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeEditorCode !== ""; text: vless.nativeEditorCode ? root.textFor("native.editor." + vless.nativeEditorCode) : ""; textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeEditorDraft !== null; text: root.textFor("native.editor.privateDraft"); textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          Flow {
            visible: vless.nativeEditorDraft !== null
            Layout.fillWidth: true
            spacing: Style.space(6)
            Button { id: nativeEditorReopen; visible: vless.nativeEditorDraft !== null; text: root.textFor("native.editor.reopen"); focusable: true; bordered: true; enabled: !vless.nativeEditorRunning && !vless.nativePending; onClicked: { if (vless.reopenNativeEditor()) root.close() } }
            Button { id: nativeEditorDiscard; visible: vless.nativeEditorDraft !== null; text: root.textFor("native.editor.discard"); focusable: true; bordered: true; enabled: !vless.nativeEditorRunning && !vless.nativePending && !vless.nativeActionRunning; onClicked: vless.discardNativeEditor() }
          }
          Button { id: nativeReconcile; visible: vless.nativeOutcomeUnknown && (!vless.nativeStopAttempt || vless.nativeStopAttempt.state === "accepted"); text: root.textFor("native.reconcile"); focusable: true; bordered: true; enabled: !vless.nativeActionRunning; onClicked: vless.reconcileNativeAction() }
          Button { id: nativeAcceptState; visible: vless.nativeOutcomeUnknown; text: root.textFor("native.acceptState"); focusable: true; bordered: true; enabled: vless.nativeFactsCurrent && !vless.nativeActionRunning; onClicked: vless.acceptRefreshedNativeState() }
          BorderSurface {
            id: nativeProfilesFrame
            Layout.fillWidth: true
            visible: root.page === "main" || root.page === "subscription"
            implicitHeight: nativeProfilesContent.implicitHeight + Style.space(20)
            color: "transparent"
            radius: 0
            borderSpec: Border.flat(Util.alpha(root.foreground, 0.38), Style.normalBorderWidth)
            ColumnLayout {
              id: nativeProfilesContent
              x: Style.space(10)
              y: Style.space(10)
              width: Math.max(0, nativeProfilesFrame.width - Style.space(20))
              spacing: Style.space(8)
              ProtocolFilter {
                id: nativeProtocolChoices
                Layout.fillWidth: true
                locale: root.uiLocale
                protocols: root.nativeProtocolOptions
                value: root.nativeProtocolFilter
                canFilter: root.runtimePanelState === ""
                canReset: root.nativeFiltersActive()
                onChosen: function(protocol) { root.setNativeProtocolFilter(protocol) }
                onResetRequested: {
                  root.resetNativeFilters()
                  nativeSearch.forceActiveFocus()
                }
                onControlKey: function(event) { root.handlePanelControlKey(event) }
                onSearchFocusRequested: {
                  if (nativeSearch.visible && nativeSearch.enabled) nativeSearch.forceActiveFocus()
                  else keyCatcher.forceActiveFocus()
                }
              }
              PlainText {
                Layout.fillWidth: true
                visible: root.nativeFiltersActive() && text !== ""
                text: root.nativeFilterSummary()
                textFormat: Text.PlainText
                color: root.dim
                font.family: root.fontFamily
                font.pixelSize: Style.font.caption
                wrapMode: Text.Wrap
              }
              SafeTextField {
                id: nativeSearch
                locale: root.uiLocale
                Layout.fillWidth: true
                visible: root.page === "main" || root.page === "subscription"
                maximumLength: 128
                enabled: root.runtimePanelState === ""
                opacity: enabled ? 1 : 0.45
                placeholderText: root.textFor("profiles.search")
                text: root.profileFilter
                color: root.foreground
                placeholderTextColor: root.dim
                font.family: root.fontFamily
                selectByMouse: true
                onTextChanged: { root.profileFilter = text; root.nativeCursor = -1 }
                Keys.onPressed: function(event) {
                  if (event.key === Qt.Key_Tab || event.key === Qt.Key_Backtab) {
                    root.focusPanelControl((event.modifiers & Qt.ShiftModifier) || event.key === Qt.Key_Backtab ? -1 : 1)
                    event.accepted = true
                  }
                }
                Keys.onEscapePressed: function(event) {
                  if (!root.collapseNativeProtocolChooser()) { root.profileFilter = ""; keyCatcher.forceActiveFocus() }
                  event.accepted = true
                }
              }
              PlainText { Layout.fillWidth: true; visible: (root.page === "main" || root.page === "subscription") && root.nativeRows.length === 0; text: root.nativeEmptyProfilesText(); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
              Repeater {
                id: nativeProfiles
                model: root.page === "main" || root.page === "subscription" ? nativeProfileModel : null
                delegate: ColumnLayout {
                  id: nativeRow
                  required property int index
                  required property string rowJson
                  readonly property var modelData: JSON.parse(rowJson)
                  readonly property bool isProfile: modelData.kind === "profile"
                  readonly property var profile: isProfile ? modelData.profile : null
                  readonly property bool selected: isProfile && root.nativeSelectedProfile === profile.id
                  readonly property var record: isProfile ? root.nativeRecord(profile) : null
                  readonly property bool connected: isProfile && root.nativeView.connected && profile.id === root.nativeView.activeId
                  property var focusTargets: isProfile ? [nativeChoose, rowConnect, rowDetailsRefresh] : [nativeGroup, nativeGroupRefresh]
                  Layout.fillWidth: true
                  spacing: Style.space(4)
                  RowLayout {
                    visible: !nativeRow.isProfile
                    Layout.fillWidth: true
                    PanelActionButton {
                      id: nativeGroup
                      size: Style.space(24)
                      foreground: root.nativeCursor === nativeRow.index ? Commons.Color.accent : root.foreground
                      iconText: nativeRow.isProfile ? "" : nativeRow.modelData.expanded ? "󰅀" : "󰅂"
                      focusable: true
                      property bool pointerHovered: false
                      onHovered: function(isHovered) { pointerHovered = isHovered }
                      onClicked: root.toggleNativeSubscription(nativeRow.modelData.subscription.id)
                      // The shared action tooltip is single-line. Keep the full
                      // translated explanation within this row, also on focus.
                      PanelToolTip {
                        id: nativeGroupHint
                        visible: nativeGroup.pointerHovered || nativeGroup.activeFocus
                        text: root.nativeSubscriptionToggleTooltip(nativeRow.modelData)
                        fontFamily: root.fontFamily
                        x: 0
                        width: Math.min(implicitWidth, nativeRow.width)
                        Binding { target: nativeGroupHint.contentItem; property: "wrapMode"; value: Text.Wrap }
                      }
                    }
                    PlainText { Layout.fillWidth: true; Layout.minimumWidth: 0; text: nativeRow.isProfile ? "" : nativeRow.modelData.subscription.name; textFormat: Text.PlainText; color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body; elide: Text.ElideRight
                      MouseArea { anchors.fill: parent; onClicked: root.toggleNativeSubscription(nativeRow.modelData.subscription.id) }
                    }
                    PlainText { text: nativeRow.isProfile ? "" : String(nativeRow.modelData.count); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body }
                    PlainText { visible: !nativeRow.isProfile && root.nativeActiveProfile !== null && root.nativeActiveProfile.subscriptionId === nativeRow.modelData.subscription.id; text: root.textFor("native.profile.connected"); color: Commons.Color.accent; font.family: root.fontFamily; font.pixelSize: Style.font.caption }
                    PanelActionButton {
                      id: nativeGroupRefresh
                      size: Style.space(24)
                      iconText: "󰑓"
                      tooltipText: root.textFor("subscriptions.refresh_servers")
                      foreground: root.foreground
                      hoverColor: Commons.Color.accent
                      focusable: true
                      enabled: !nativeRow.isProfile && vless.nativeCanAct && !vless.nativeBatchBusy
                      onClicked: if (enabled) vless.startNativeBatch("subscriptions", nativeRow.modelData.subscription.id)
                    }
                  }
                  PlainText {
                    Layout.fillWidth: true
                    visible: text !== ""
                    text: !nativeRow.isProfile ? root.nativeSubscriptionCompatibilityText(nativeRow.modelData.subscription.id) : ""
                    textFormat: Text.PlainText
                    color: root.dim
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.caption
                    wrapMode: Text.Wrap
                  }
                  PlainText {
                    Layout.fillWidth: true
                    visible: !nativeRow.isProfile && (
                      (root.nativeMetadataAction === "subscription-refresh" && root.nativeMetadataTargetId === nativeRow.modelData.subscription.id)
                      || (vless.nativeSubscriptionStatusId === nativeRow.modelData.subscription.id
                        && ["saved", "refreshFailed", "fetchFailed"].indexOf(vless.nativeSubscriptionCode) >= 0))
                    text: !nativeRow.isProfile && nativeRow.modelData.subscription && root.nativeMetadataAction === "subscription-refresh" && root.nativeMetadataTargetId === nativeRow.modelData.subscription.id
                      ? root.nativeMetadataText : root.nativeSubscriptionResultText()
                    textFormat: Text.PlainText
                    color: root.dim
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.caption
                    wrapMode: Text.Wrap
                  }
                  RowLayout {
                    id: nativeProfileIdentityRow
                    visible: nativeRow.isProfile
                    Layout.fillWidth: true
                    Button {
                      id: nativeChoose
                      Layout.fillWidth: true
                      Layout.minimumWidth: 0
                      implicitWidth: 0
                      implicitHeight: rowConnect.implicitHeight
                      selected: nativeRow.selected
                      tooltipText: root.textFor("native.profile.selectActions")
                      focusable: true
                      enabled: nativeRow.isProfile
                      onClicked: { root.setNativeCursor(nativeRow.index) }
                      PlainText {
                        anchors.fill: parent
                        anchors.leftMargin: Style.space(8)
                        anchors.rightMargin: Style.space(8)
                        verticalAlignment: Text.AlignVCenter
                        text: nativeRow.isProfile ? nativeRow.profile.name : ""
                        textFormat: Text.PlainText
                        color: nativeRow.connected ? Commons.Color.accent : root.foreground
                        font.family: root.fontFamily
                        font.pixelSize: Style.font.body
                        elide: Text.ElideRight
                      }
                    }
                    Button { id: rowConnect; text: root.textFor(nativeRow.connected ? "action.disconnect" : "action.connect"); bordered: true; focusable: true; enabled: nativeRow.isProfile && (nativeRow.connected ? vless.nativeCanStop : (vless.nativeCanAct && !nativeRow.profile.missing && !nativeRow.profile.compatibilityIssue && !root.coreComponentMissing && (root.nativeView.connected || root.nativeView.state === "disconnected"))); onClicked: root.nativeActivateProfile(nativeRow.profile.id) }
                  }
                  PlainText { Layout.fillWidth: true; visible: text !== ""; text: nativeRow.isProfile && nativeRow.profile.compatibilityIssue ? root.textFor("subscription.compatibility." + nativeRow.profile.compatibilityIssue) : ""; textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
                  PlainText { Layout.fillWidth: true; visible: nativeRow.isProfile && nativeRow.profile.missing; text: root.textFor("subscription.refresh.not_confirmed"); textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
                  PlainText { Layout.fillWidth: true; visible: nativeRow.isProfile && vless.probeResult(nativeRow.profile.id) !== null; text: nativeRow.isProfile ? root.nativeProbeLabel(nativeRow.profile.id) : ""; textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
                  PlainText { Layout.fillWidth: true; visible: nativeRow.isProfile && ["wireguard", "amneziawg"].indexOf(nativeRow.profile.protocol) >= 0; text: root.textFor("import.managed_scope"); textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
                  ColumnLayout {
                    Layout.fillWidth: true
                    visible: nativeRow.selected && root.nativeExpandedDetailsId === nativeRow.profile.id
                    RowLayout {
                      Layout.fillWidth: true
                      PlainText { Layout.fillWidth: true; text: root.textFor("native.details.private"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
                      OmaNavigationButton { id: rowDetailsRefresh; iconText: "󰑓"; tooltipText: root.textFor("common.refresh"); focusable: true; enabled: vless.nativeCanAct && !vless.nativeProfileDetailsBusy; onClicked: vless.refreshNativeProfileDetails() }
                    }
                    PlainText { Layout.fillWidth: true; visible: vless.nativeProfileDetailsStatus !== ""; text: vless.nativeProfileDetailsStatus !== "" ? root.textFor("native.details." + vless.nativeProfileDetailsStatus) : ""; color: vless.nativeProfileDetailsStatus === "failed" ? root.urgent : root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
                    GridLayout {
                      Layout.fillWidth: true
                      columns: 1
                      visible: vless.nativeProfileDetails !== null
                      rowSpacing: Style.spacing.labelGap
                      DetailPair { label: root.textFor("metric.server"); value: vless.nativeProfileDetails ? vless.nativeProfileDetails.server : "--" }
                      DetailPair { label: root.textFor("import.protocol"); value: vless.nativeProfileDetails ? vless.nativeProfileDetails.protocol : "--" }
                      DetailPair { label: root.textFor("metric.transport"); value: vless.nativeProfileDetails ? vless.nativeProfileDetails.transport + " / " + vless.nativeProfileDetails.security : "--" }
                      DetailPair { label: "SNI"; value: vless.nativeProfileDetails ? root.detailText(vless.nativeProfileDetails.sni) : "--" }
                    }
                  }
                }
              }
            } // nativeProfilesContent
          } // nativeProfilesFrame
          RequiredComponents {
            id: nativeRequiredComponents
            Layout.fillWidth: true
            visible: root.page === "main" && setupPage.needsAttention && root.runtimePanelState === ""
            locale: root.uiLocale; facts: setupPage.facts; busy: setupPage.busy; effectBlocked: setupPage.nativeEffectBlocked; terminalOpened: setupPage.terminalOpened
            onInstallRequested: function(action, returnFocus) { setupPage.install(action, returnFocus) }
            onCheckRequested: setupPage.check()
            onTerminalClosed: setupPage.acknowledgeTerminalClosed()
            onGuideRequested: function(returnFocus) { setupPage.guide(returnFocus) }
          }
        }
      }

      // One fixed action dock, outside the scrolling profile list. Selection
      // changes its target, never its position or the connected profile.
      BorderSurface {
        id: nativeProfileActions
        Keys.onPressed: function(event) { root.handleNativeNavigationKey(event) }
        visible: !root.bootstrapRequired && vless.nativeOwner && (root.page === "main" || root.page === "subscription")
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.rightMargin: root.scrollGutter
        anchors.bottom: nativeAppFooter.visible ? nativeAppFooter.top : parent.bottom
        anchors.bottomMargin: nativeAppFooter.visible ? Style.space(12) : 0
        height: nativeProfileActionsContent.implicitHeight + Style.space(20)
        color: "transparent"
        radius: 0
        borderSpec: Border.flat(Util.alpha(root.foreground, 0.38), Style.normalBorderWidth)
        readonly property var record: root.nativeActionProfile ? root.nativeRecord(root.nativeActionProfile) : null
        readonly property bool canAct: vless.nativeCanAct && record !== null
        ColumnLayout {
          id: nativeProfileActionsContent
          x: Style.space(10); y: Style.space(10)
          width: Math.max(0, parent.width - Style.space(20))
          spacing: Style.space(6)
          PlainText {
            Layout.fillWidth: true
            text: root.nativeActionProfile ? root.textFor("native.profile.actionsFor", {name:root.nativeActionProfile.name}) : root.textFor("native.profile.chooseActions")
            textFormat: Text.PlainText
            elide: Text.ElideRight
            color: root.nativeActionProfile ? root.foreground : root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.body
          }
          PlainText {
            Layout.fillWidth: true
            visible: root.nativeQrRefusalCode !== ""
            text: visible ? root.textFor(root.nativeQrRefusalCode) : ""
            textFormat: Text.PlainText
            color: root.urgent
            font.family: root.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.Wrap
          }
          RowLayout {
            Layout.fillWidth: true
            spacing: Style.space(8)
            OmaNavigationButton { id: rowPin; iconText: root.nativeActionProfile && root.nativeActionProfile.favorite ? "󰓎" : "󰓒"; tooltipText: root.textFor(root.nativeActionProfile && root.nativeActionProfile.favorite ? "native.unpin" : "native.pin"); focusable: true; enabled: nativeProfileActions.canAct; onClicked: vless.toggleFavorite(nativeProfileActions.record) }
            OmaNavigationButton { id: rowRename; iconText: "󰑕"; tooltipText: root.textFor("common.rename"); focusable: true; enabled: !!vless.nativeLocalProfile(nativeProfileActions.record); onClicked: root.requestRename(nativeProfileActions.record) }
            OmaNavigationButton { id: rowEdit; iconText: "󰏫"; tooltipText: root.textFor("native.editor.open"); focusable: true; enabled: !!vless.nativeLocalProfile(nativeProfileActions.record) && vless.nativeEditorDraft === null && !vless.nativeEditorRunning; onClicked: { if (root.handOffToEditor(nativeProfileActions.record)) root.close() } }
            OmaNavigationButton { id: rowQr; readonly property string refusal: vless.nativeQrRefusal(nativeProfileActions.record); iconText: "󰐲"; tooltipText: root.textFor(refusal === "native.main.qr_native_unavailable" ? refusal : "native.main.qr"); focusable: true; enabled: refusal === ""; onClicked: root.nativeQrRefusalCode = vless.showQr(nativeProfileActions.record) }
            OmaNavigationButton { id: rowExport; iconText: "󰈔"; tooltipText: root.textFor("native.fileExport.title"); focusable: true; enabled: nativeProfileActions.canAct && vless.nativeFileExportProcess === null; onClicked: root.requestFileExport(nativeProfileActions.record) }
            OmaNavigationButton { id: rowDetails; iconText: "󰋽"; tooltipText: root.textFor("native.details.open"); focusable: true; enabled: nativeProfileActions.canAct && !root.nativeActionProfile.compatibilityIssue; onClicked: root.toggleNativeProfileDetails() }
            Item { Layout.fillWidth: true }
            OmaNavigationButton { id: rowDelete; iconText: "󰆴"; tooltipText: root.textFor("common.delete"); focusable: true; enabled: nativeProfileActions.canAct && !nativeProfileActions.record.managed; onClicked: root.requestDelete(nativeProfileActions.record) }
          }
        }
      }

      // Global navigation, not an action on the selected profile. Keep it
      // below the fixed management dock and outside profile-list scrolling.
      ColumnLayout {
        id: nativeAppFooter
        visible: !root.bootstrapRequired && vless.nativeOwner && root.page === "main"
        anchors.left: parent.left
        anchors.right: parent.right
        anchors.rightMargin: root.scrollGutter
        anchors.bottom: parent.bottom
        spacing: Style.space(6)
        RowLayout {
          Layout.fillWidth: true
          spacing: Style.space(8)
          Button {
            id: nativeOpenAppButton
            Layout.fillWidth: true
            text: root.textFor("native.app.open")
            tooltipText: root.textFor("native.app.scope")
            fontFamily: root.fontFamily
            bordered: true
            focusable: true
            enabled: root.runtimePanelState === "" && vless.nativeAppAvailable && !vless.nativeAppChecking && !vless.nativeAppOpening
            opacity: enabled ? 1 : 0.45
            Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
            onClicked: { if (vless.openNativeApp()) root.close() }
          }
          Button {
            id: nativeAppRefresh
            visible: !vless.nativeAppAvailable && !vless.nativeAppChecking
            text: root.textFor("common.refresh")
            fontFamily: root.fontFamily
            bordered: true
            focusable: true
            enabled: !vless.nativeAppOpening
            Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
            onClicked: vless.refreshNativeAppAvailability()
          }
        }
        PlainText {
          Layout.fillWidth: true
          visible: vless.nativeAppLaunchFailed || !vless.nativeAppAvailable
          text: root.textFor(vless.nativeAppLaunchFailed ? "native.app.failed"
            : vless.nativeAppChecking ? "common.loading" : "native.app.unavailable")
          color: vless.nativeAppLaunchFailed ? root.urgent : root.dim
          font.family: root.fontFamily
          font.pixelSize: Style.font.caption
          wrapMode: Text.Wrap
        }
      }

      AdvancedDiagnostics {
        id: advancedDiagnosticsPage
        nativeLocalSummary: vless.nativeOwner ? root.nativeLocalStatus() : ""
        nativeSetupSummary: vless.nativeOwner && vless.nativeCoreSetupFacts !== null
          ? root.nativeCoreSetupDescription() + "\n" + root.textFor("native.core.tun." + vless.nativeCoreSetupFacts.tunDevice)
            + "\n" + root.textFor("native.core.capabilities." + vless.nativeCoreSetupFacts.fileNetworkCapabilities) : ""
        anchors.fill: parent
        visible: !root.bootstrapRequired && root.page === "diagnostics"
        service: vless
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        locale: root.uiLocale
        onBackRequested: root.closeAdvancedDiagnostics()
        onRefreshRequested: vless.refreshAdvancedDiagnostics()
        onRefreshProvidersRequested: if (!vless.nativeOwner) vless.refreshRuleProviders()
      }

      Flickable {
        id: panelFlick
        visible: !root.bootstrapRequired && !vless.nativeOwner && root.page === "main"
        anchors.fill: parent
        contentWidth: width
        contentHeight: column.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.VerticalFlick
        interactive: contentHeight > height && !root.modalInputActive
        ScrollBar.vertical: OmaScrollBar {
          policy: root.modalInputActive ? ScrollBar.AlwaysOff : ScrollBar.AsNeeded
        }

        Column {
          id: column
          width: Math.max(0, panelFlick.width - root.scrollGutter)
          spacing: Style.space(12)

          Item {
            id: header
            width: parent.width
            implicitHeight: hero.implicitHeight
            // Exposed for the hero's trailingControl, whose `root` resolves to
            // PanelHero (not this Panel) — reach panel state via `header`.
            readonly property bool ringVisible: root.headerHasCursor
            readonly property real controlHeight: Math.max(Style.space(32),
              Style.font.icon + Style.spacing.sm * 2,
              Style.font.body + Style.spacing.controlPaddingY * 2)

            // Only keyboard navigation owns the persistent header cursor.
            // A pointer already gives each control its own hover state; making
            // every hero action select the header as well caused the power
            // switch's outer cursor ring to light up while the pointer was on
            // Settings, QR or Test. Besides looking like a joined hover state,
            // that left the ring behind while crossing between controls.
            function clearKeyboardCursorOnHover(isHovered) {
              if (isHovered) root.cursorActive = false
            }

            PanelHero {
              id: hero
              width: parent.width
              title: "OmaVLESS"
              // PanelHero uses stock Text/AutoText for its metadata line.
              // Keep provider-controlled profile names inert at this sink too,
              // even though Service already normalizes its public model.
              meta: vless.active
                ? root.safeTooltip(root.textFor("status.connected_named",
                    { names: vless.activeNames.join(", ") }), 220)
                : root.textFor("status.disconnected")
              foreground: root.foreground
              fontFamily: root.fontFamily
              iconOpacity: vless.active ? 1.0 : 0.5
              // At display size the protected-link detail remains legible.
              iconComponent: Component {
                PlainText {
                  text: root.heroStatusIcon
                  color: vless.lastError !== "" ? root.urgent : root.iconColor
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.display
                }
              }

              // The switch stays last, hard against the trailing edge — the
              // detail grid below aligns to its track, and anything parked to
              // its right would break that.
              trailingControl: Component {
                Row {
                  spacing: Style.space(4)

                  // Keep uptime on the same optical centerline as the QR,
                  // Test and power controls. PanelHero's built-in detail pill
                  // belongs to the title row and therefore sits visibly high
                  // when the hero also has a second metadata line.
                  BorderSurface {
                    visible: vless.active && vless.uptimeSeconds > 0
                    width: uptimeText.implicitWidth + Style.space(10)
                    height: header.controlHeight
                    anchors.verticalCenter: parent.verticalCenter
                    color: "transparent"
                    borderSpec: Border.controlSpec("normal", hero.foreground, Commons.Color.accent)
                    radius: Style.cornerRadius

                    PlainText {
                      id: uptimeText
                      anchors.centerIn: parent
                      text: root.formatUptime(vless.uptimeSeconds)
                      color: root.dim
                      font.family: root.fontFamily
                      font.pixelSize: Style.font.body
                      font.bold: true
                    }
                  }

                  OmaNavigationButton {
                    size: header.controlHeight
                    iconText: "󰒓"
                    tooltipText: root.textFor("tooltip.settings")
                    anchors.verticalCenter: parent.verticalCenter
                    foreground: hero.foreground
                    bordered: true
                    fontFamily: hero.fontFamily
                    enabled: !vless.busy && !vless.editing && !vless.importSourceBusy
                    onHovered: function(on) { header.clearKeyboardCursorOnHover(on) }
                    onClicked: root.openSettings()
                  }

                  // The QR of the tunnel you are on, without going to its row
                  // first. Only while something is up: with nothing connected
                  // it would have no subject.
                  OmaNavigationButton {
                    size: header.controlHeight
                    iconText: "󰐲"
                    tooltipText: root.safeTooltip(root.textFor("tooltip.show_qr",
                      { name: vless.primaryName }), 180)
                    visible: vless.active && vless.supports("qr")
                    anchors.verticalCenter: parent.verticalCenter
                    // Full brightness at rest, like every other hero control:
                    // dimming until hover is for the row actions, which are
                    // many and would otherwise shout over the list. This one
                    // is alone beside the switch and reads as disabled when
                    // it is merely unhovered. Hover/focus use the shared role.
                    foreground: hero.foreground
                    bordered: true
                    fontFamily: hero.fontFamily
                    enabled: !vless.busy && !vless.editing && !vless.importSourceBusy
                    onHovered: function(on) { header.clearKeyboardCursorOnHover(on) }
                    onClicked: vless.showQr(vless.primaryProfile)
                  }

                  // A deliberate, one-shot sample of the same live TUN path
                  // shown in the detail grid. It sits between the QR action
                  // and power switch, preserving the switch's edge alignment.
                  Button {
                    height: header.controlHeight
                    text: root.textFor("action.test")
                    iconText: vless.testingConnection ? "󰑓" : ""
                    iconSpinning: vless.testingConnection
                    tooltipText: root.safeTooltip(vless.testingConnection
                      ? root.textFor("tooltip.testing_active_tunnel")
                      : root.textFor("tooltip.test_active_tunnel", { target: vless.pingHost }), 180)
                    visible: vless.active && vless.supports("connectionTest")
                    anchors.verticalCenter: parent.verticalCenter
                    bordered: true
                    foreground: hero.foreground
                    fontFamily: hero.fontFamily
                    fontSize: Style.font.bodySmall
                    enabled: !vless.testingConnection && !vless.busy
                      && !vless.editing && !vless.importSourceBusy
                      && vless.primaryDevice !== "" && vless.pingHost !== ""
                    onHovered: function(on) { header.clearKeyboardCursorOnHover(on) }
                    onClicked: vless.testActiveConnection()
                  }

                  ToggleSwitch {
                    id: powerSwitch
                    visible: vless.profiles.length > 0
                    anchors.verticalCenter: parent.verticalCenter
                    checked: vless.active
                    busy: vless.busy
                    hasCursor: header.ringVisible
                    // Keep the native track/knob, without an extra hover box.
                    // Reserve a stable hit area and show keyboard selection
                    // through the switch color instead of an outer rectangle.
                    cursorRing: false
                    width: trackWidth + Style.space(12)
                    height: header.controlHeight
                    foreground: header.ringVisible ? Commons.Color.accent : hero.foreground
                    onHovered: function(on) { header.clearKeyboardCursorOnHover(on) }
                    onToggled: vless.toggle()

                    PanelToolTip {
                      visible: powerSwitch.containsMouse
                      text: root.safeTooltip(root.toggleHint, 120)
                      fontFamily: hero.fontFamily
                    }
                  }
                }
              }
            }
          }

          RowLayout {
            visible: vless.actionStatus !== "" || vless.lastError !== ""
            width: parent.width
            spacing: Style.space(6)

            PlainText {
              Layout.fillWidth: true
              text: vless.actionStatus !== "" ? vless.actionStatus : root.visibleErrorText()
              color: vless.lastError !== "" && vless.actionStatus === "" ? root.urgent : root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
              wrapMode: Text.WordWrap
            }

            PanelActionButton {
              visible: root.desktopHelperRecoveryActive() && vless.actionStatus === ""
              iconText: "󰅍"
              tooltipText: root.textFor("common.copy_command")
              foreground: root.urgent
              hoverColor: root.foreground
              fontFamily: root.fontFamily
              Layout.alignment: Qt.AlignTop
              onClicked: vless.copyText(root.profileEditorInstallCommand)
            }

            PanelActionButton {
              visible: vless.messageDismissible
              iconText: "󰅖"
              tooltipText: root.textFor("tooltip.dismiss_message")
              foreground: vless.lastError !== "" ? root.urgent : root.dim
              hoverColor: root.foreground
              fontFamily: root.fontFamily
              Layout.alignment: Qt.AlignTop
              onClicked: vless.clearMessage()
            }
          }

          BorderSurface {
            visible: vless.supports("conflictDetection") && vless.hasRoutingConflict
            width: parent.width
            implicitHeight: conflictRow.implicitHeight + Style.space(12)
            color: "transparent"
            borderSpec: Border.flat(Util.alpha(root.foreground, 0.34), Style.normalBorderWidth)
            radius: 0

            RowLayout {
              id: conflictRow
              anchors.fill: parent
              anchors.margins: Style.space(6)
              spacing: Style.space(8)

              PlainText {
                text: "󰀦"
                color: root.foreground
                font.family: root.fontFamily
                font.pixelSize: Style.font.body
              }
              PlainText {
                Layout.fillWidth: true
                text: root.textFor("warning.full_tunnel_conflict",
                  { summary: vless.conflictSummary })
                color: root.dim
                font.family: root.fontFamily
                font.pixelSize: Style.font.bodySmall
                wrapMode: Text.WordWrap
              }
            }
          }

          // Mode and policy are separate facts. A plain "Rule" badge used to
          // imply smart split routing even when the template only exempted the
          // LAN and sent every public destination to the VPN. Keep the source
          // and the human outcome together, visible before connection too.
          Column {
            visible: vless.supports("routingModes")
            width: parent.width
            spacing: Style.space(8)

            RowLayout {
              width: parent.width
              spacing: Style.space(10)

              PanelSectionHeader {
                text: vless.active
                  ? root.textFor("routing.active") : root.textFor("routing.on_connect")
                foreground: root.foreground
                fontFamily: root.fontFamily
              }

              PlainText {
                Layout.fillWidth: true
                text: root.routingTitleText()
                color: vless.routingUnavailable ? root.urgent : root.foreground
                font.family: root.fontFamily
                font.pixelSize: Style.font.bodySmall
                horizontalAlignment: Text.AlignRight
                elide: Text.ElideRight
              }
            }

            Row {
              id: routingModeButtons
              width: parent.width
              spacing: Style.space(6)

              Repeater {
                model: [
                  { label: root.textFor("mode.full_vpn"), mode: "global" },
                  { label: root.textFor("mode.routing"), mode: "rule" },
                  { label: root.textFor("mode.direct"), mode: "direct" }
                ]

                BorderSurface {
                  required property var modelData

                  readonly property bool selected: vless.routing.mode === modelData.mode
                  readonly property bool available: !vless.busy && !vless.routingUnavailable

                  width: (routingModeButtons.width - routingModeButtons.spacing * 2) / 3
                  height: Style.space(34)
                  color: selected ? Util.alpha(Commons.Color.foreground, 0.08) : "transparent"
                  borderSpec: Border.flat(selected
                    ? Commons.Color.accent
                    : Util.alpha(root.foreground, available ? 0.38 : 0.18),
                    Style.normalBorderWidth)
                  radius: 0

                  PlainText {
                    anchors.centerIn: parent
                    text: modelData.label
                    color: selected
                      ? Commons.Color.accent
                      : (available ? root.foreground : root.dim)
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.caption
                  }

                  MouseArea {
                    anchors.fill: parent
                    enabled: parent.available && !parent.selected
                    hoverEnabled: enabled
                    cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
                    onClicked: root.requestRoutingMode(parent.modelData.mode)
                  }
                }
              }
            }

            PlainText {
              width: parent.width
              text: root.routingSummaryText()
              color: vless.routingUnavailable ? root.urgent : root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
              wrapMode: Text.WordWrap
            }
          }

          // What the tunnel is doing, in the shape the network panel uses for
          // the same job. Rates and totals come from the TUN interface counters,
          // the address and endpoint from the profile — nothing here needs a
          // privilege the widget does not already have. Only the first active
          // tunnel is described: one endpoint and one ping cannot stand for
          // two, and the rows below keep their own traffic lines.
          Column {
            visible: vless.active && vless.supports("liveTraffic")
            // Short of the full width by the hero switch's padded hit area:
            // its item is flush with the edge, while the visible track is not.
            // Optical alignment beats geometric here — the numbers and the
            // track are what the eye lines up.
            width: parent.width - Style.space(6)
            spacing: Style.spacing.labelGap

            // Says which tunnel the grid picked when several are active.
            PlainText {
              visible: text !== ""
              width: parent.width
              text: vless.activeNames.length > 1
                ? root.textFor("profile.showing", { name: vless.primaryName }) : ""
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
              elide: Text.ElideRight
              bottomPadding: Style.spacing.labelGap
            }

            // Two columns of pairs, not four columns of cells: a four-column
            // grid sizes every column to its own widest value, and one long
            // endpoint then makes the right half visibly wider than the left.
            // Each pair takes exactly half instead, whatever is in it.
            GridLayout {
              width: parent.width
              columns: 2
              columnSpacing: Style.space(14)
              rowSpacing: Style.spacing.labelGap

              // The whole row goes when the probe is off — a permanent pair of
              // dashes would suggest a measurement that failed rather than one
              // nobody asked for. GridLayout skips invisible items, so the
              // rows below close the gap.
              DetailPair {
                visible: vless.pingHost !== ""
                label: root.textFor("metric.ping")
                value: vless.fmtPing(vless.pingLatency)
                valueColor: root.foreground
              }
              DetailPair {
                visible: vless.pingHost !== ""
                label: root.textFor("metric.packet_loss")
                value: vless.fmtLoss(vless.pingLoss)
                valueColor: root.foreground
              }

              // "--" until a rate has actually been measured: the first
              // sample of a session has no interval behind it, and printing
              // its zero would claim an idle tunnel on no evidence.
              DetailPair {
                label: root.textFor("metric.receiving")
                value: vless.trafficRate(vless.primaryDevice, "rxRate")
              }
              DetailPair {
                label: root.textFor("metric.sending")
                value: vless.trafficRate(vless.primaryDevice, "txRate")
              }

              // Session totals from the Mihomo TUN interface.
              DetailPair {
                label: root.textFor("metric.downloaded")
                value: vless.trafficTotal(vless.primaryDevice, "rx")
              }
              DetailPair {
                label: root.textFor("metric.uploaded")
                value: vless.trafficTotal(vless.primaryDevice, "tx")
              }

              DetailPair {
                label: root.textFor("metric.tun_address")
                value: root.detailText(vless.detail("address"))
                tooltipText: root.textFor("tooltip.copy_tunnel_address")
              }
              DetailPair {
                label: root.textFor("metric.server")
                value: root.detailText(vless.detail("server"))
                tooltipText: root.textFor("tooltip.copy_endpoint")
              }

              // Copyable like the two above, and for the same reason: a route
              // list is exactly what a user pastes into the next config.
              DetailPair {
                label: root.textFor("metric.transport")
                value: root.detailText(vless.detail("transport"))
                tooltipText: root.textFor("tooltip.copy_transport_security")
              }
              DetailPair {
                label: "SNI"
                value: root.detailText(vless.detail("sni"))
                tooltipText: root.textFor("tooltip.copy_server_name")
              }

              DetailPair {
                visible: vless.supports("exitIp")
                label: root.textFor("metric.exit_ip")
                value: vless.exitIpFetching ? "Checking…"
                  : (vless.exitIp !== "" ? vless.exitIp : "--")
                tooltipText: vless.exitIp !== ""
                  ? root.textFor("tooltip.copy_exit_ip") : ""
              }
            }

            PlainText {
              visible: vless.supports("exitIp") && vless.exitIp !== ""
              width: parent.width
              text: root.textFor("metric.exit_ip_note")
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
              wrapMode: Text.WordWrap
            }

            Column {
              visible: vless.supports("trafficHistory")
                && (vless.rxHistory.length > 1 || vless.txHistory.length > 1)
              width: parent.width
              spacing: Style.space(10)

              RowLayout {
                width: parent.width
                PlainText {
                  text: root.textFor("traffic.last_seconds",
                    { seconds: vless.historyMaxPoints * 2 })
                  color: root.dim
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                }
                Item { Layout.fillWidth: true }
                PlainText {
                  text: "↓ " + vless.trafficRate(vless.primaryDevice, "rxRate")
                  color: root.trafficRxColor
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                  font.bold: true
                }
                PlainText {
                  text: "↑ " + vless.trafficRate(vless.primaryDevice, "txRate")
                  color: root.trafficTxColor
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                  font.bold: true
                }
              }

              Sparkline {
                width: parent.width
                height: Style.space(42)
                rxValues: vless.rxHistory
                txValues: vless.txHistory
                rxColor: root.trafficRxColor
                txColor: root.trafficTxColor
                guideColor: Util.alpha(root.foreground, 0.16)
              }
            }
          }

          PanelSeparator {
            foreground: root.foreground
          }

          Column {
            width: parent.width
            spacing: Style.space(10)

            Item {
              width: parent.width
              implicitHeight: Math.max(sectionLabel.implicitHeight, importActions.implicitHeight)

              PanelSectionHeader {
                id: sectionLabel
                anchors.left: parent.left
                anchors.verticalCenter: parent.verticalCenter
                text: root.textFor("profiles.title")
                foreground: root.foreground
                fontFamily: root.fontFamily
              }

              Row {
                id: importActions
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                spacing: Style.space(2)

                Button {
                  id: subscriptionsButton
                  text: root.textFor("subscriptions.open")
                  visible: vless.supports("subscriptions")
                  tooltipText: root.textFor("tooltip.manage_subscriptions")
                  bordered: true
                  foreground: root.foreground
                  fontFamily: root.fontFamily
                  enabled: !vless.busy && !vless.importSourceBusy && !vless.editing
                  focusable: true
                  Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
                  onHovered: function(on) { if (on) root.cursorActive = false }
                  onClicked: root.openSubscriptions()
                }

                // These two are not cursor targets, but they are the one thing
                // close enough to the first row that a fast pointer can reach
                // them without ever crossing the sink below. Drop the cursor
                // here too, or that row stays lit while the pointer is here.
                PanelActionButton {
                  id: fileImportButton
                  iconText: "󰐕"
                  tooltipText: vless.filePicker.available
                    ? root.textFor("tooltip.import_file")
                    : root.textFor("tooltip.import_file_unavailable")
                  foreground: root.dim
                  hoverColor: root.foreground
                  fontFamily: root.fontFamily
                  size: subscriptionsButton.implicitHeight
                  anchors.verticalCenter: parent.verticalCenter
                  enabled: !vless.busy && !vless.importSourceBusy && !vless.editing
                  focusable: true
                  Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
                  onHovered: function(on) { if (on) root.cursorActive = false }
                  onClicked: vless.pickConfigFile()
                }

                PanelActionButton {
                  id: clipboardImportButton
                  iconText: "󰅌"
                  tooltipText: root.textFor("tooltip.import_clipboard")
                  foreground: root.dim
                  hoverColor: root.foreground
                  fontFamily: root.fontFamily
                  size: subscriptionsButton.implicitHeight
                  anchors.verticalCenter: parent.verticalCenter
                  enabled: !vless.busy && !vless.importSourceBusy && !vless.editing
                  focusable: true
                  Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
                  onHovered: function(on) { if (on) root.cursorActive = false }
                  onClicked: vless.pasteConfig()
                }
              }
            }

            SubscriptionStatusRow {
              width: parent.width
            }

            SafeTextField {
              id: profileSearch
              locale: root.uiLocale
              maximumLength: 128
              visible: root.profileSearchVisible()
              width: parent.width
              placeholderText: root.textFor("profiles.search")
              text: root.profileFilter
              color: root.foreground
              placeholderTextColor: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.bodySmall
              selectByMouse: true
              leftPadding: Style.space(10)
              rightPadding: Style.space(10)
              onTextChanged: root.profileFilter = text
              Keys.onPressed: function(event) {
                if (event.key === Qt.Key_Tab || event.key === Qt.Key_Backtab) {
                  root.focusPanelControl((event.modifiers & Qt.ShiftModifier)
                    || event.key === Qt.Key_Backtab ? -1 : 1)
                  event.accepted = true
                }
              }
              Keys.onEscapePressed: function(event) {
                root.dismissProfileSearch()
                event.accepted = true
              }
              background: Rectangle {
                color: profileSearch.activeFocus
                  ? Util.alpha(root.foreground, 0.06) : "transparent"
                border.color: profileSearch.activeFocus
                  ? Commons.Color.accent : Util.alpha(root.foreground, 0.38)
                border.width: Style.normalBorderWidth
                radius: 0
              }
            }

            PlainText {
              visible: vless.profiles.length === 0
              width: parent.width
              text: root.textFor("profiles.empty")
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.body
              wrapMode: Text.WrapAnywhere
              horizontalAlignment: Text.AlignHCenter
            }

            PlainText {
              visible: vless.profiles.length > 0 && root.profileRows.length === 0
                && root.profileFilter.trim() !== ""
              width: parent.width
              text: root.textFor("profiles.no_match", { query: root.profileFilter.trim() })
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.body
              wrapMode: Text.WordWrap
              horizontalAlignment: Text.AlignHCenter
            }

            Column {
              id: configColumn
              visible: root.profileRows.length > 0
              width: parent.width
              spacing: Style.space(6)

              Repeater {
                id: configRepeater
                model: root.profileRows
                Item {
                  required property var modelData
                  required property int index
                  width: configColumn.width
                  implicitHeight: modelData.kind === "subscription"
                    ? groupRow.implicitHeight
                    : (modelData.kind === "subscription-sort"
                      ? sortRow.implicitHeight : profileRow.implicitHeight)

                  SubscriptionGroupRow {
                    id: groupRow
                    visible: parent.modelData.kind === "subscription"
                    width: parent.width
                    subscription: visible ? parent.modelData.subscription : null
                    profiles: visible ? parent.modelData.profiles : []
                    rowIndex: parent.index
                  }

                  SubscriptionSortRow {
                    id: sortRow
                    visible: parent.modelData.kind === "subscription-sort"
                    width: parent.width
                    subscription: visible ? parent.modelData.subscription : null
                    rowIndex: parent.index
                  }

                  ConfigRow {
                    id: profileRow
                    visible: parent.modelData.kind === "profile"
                    width: parent.width
                    profile: visible ? parent.modelData.profile : null
                    nested: visible && parent.modelData.nested === true
                    rowIndex: parent.index
                  }
                }
              }
            }

            Item {
              width: 1
              height: Style.space(8)
            }
          }
        }
      }

      Flickable {
        id: settingsFlick
        anchors.fill: parent
        visible: !root.bootstrapRequired && !vless.nativeOwner && root.page === "settings"
        contentWidth: width
        contentHeight: settingsColumn.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.VerticalFlick
        interactive: contentHeight > height && !root.modalInputActive
        ScrollBar.vertical: OmaScrollBar {
          policy: root.modalInputActive ? ScrollBar.AlwaysOff : ScrollBar.AsNeeded
        }

        Column {
          id: settingsColumn
          width: Math.max(0, settingsFlick.width - root.scrollGutter)
          spacing: Style.space(12)

          RowLayout {
            width: parent.width
            spacing: Style.space(8)

            OmaNavigationButton {
              id: settingsBackButton
              iconText: "󰁍"
              tooltipText: root.textFor("tooltip.back_profiles")
              foreground: root.foreground
              hoverColor: Commons.Color.accent
              fontFamily: root.fontFamily
              focusable: true
              Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
              onClicked: root.closeSettings()
            }

            ColumnLayout {
              Layout.fillWidth: true
              spacing: 0
              PlainText {
                Layout.fillWidth: true
                text: root.textFor("settings.title")
                color: root.foreground
                font.family: root.fontFamily
                font.pixelSize: Style.font.title
              }
              PlainText {
                Layout.fillWidth: true
                text: root.textFor("settings.subtitle")
                color: root.dim
                font.family: root.fontFamily
                font.pixelSize: Style.font.caption
              }
            }
          }

          PlainText {
            visible: vless.actionStatus !== "" || vless.lastError !== ""
            width: parent.width
            text: vless.actionStatus !== "" ? vless.actionStatus : root.visibleErrorText()
            color: vless.lastError !== "" && vless.actionStatus === "" ? root.urgent : root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.bodySmall
            wrapMode: Text.WordWrap
          }

          PanelSeparator { foreground: root.foreground }

          PanelSectionHeader {
            text: root.textFor("settings.appearance")
            foreground: root.foreground
            fontFamily: root.fontFamily
          }

          SettingsActionRow {
            id: settingsLanguageRow
            title: root.textFor("settings.language")
            description: root.textFor("settings.language_description")
            actionText: root.languageSettingLabel()
            onAction: root.cycleLanguageSetting()
          }

          SettingsActionRow {
            id: settingsThroughputRow
            title: root.textFor("settings.bar_throughput")
            description: root.textFor("settings.bar_throughput_description")
            actionText: vless.showBarThroughput
              ? root.textFor("common.on") : root.textFor("common.off")
            onAction: root.setWidgetSetting("showBarThroughput", !vless.showBarThroughput, true)
          }

          PanelSeparator { foreground: root.foreground }

          PanelSectionHeader {
            text: root.textFor("settings.setup_startup")
            foreground: root.foreground
            fontFamily: root.fontFamily
          }

          SettingsActionRow {
            id: settingsCoreRow
            title: root.textFor("settings.mihomo_core")
            description: root.textFor(!vless.coreSetup.installed
                ? "settings.core_missing" : (vless.coreSetup.tunReady
                  ? "settings.core_ready" : "settings.core_tun_required"))
              + (vless.coreSetup.path !== "" ? " · " + vless.coreSetup.path : "")
            actionText: vless.coreSetup.tunReady
              ? root.textFor("common.ready") : root.textFor("common.setup")
            onAction: root.openOnboarding(1)
          }

          SettingsActionRow {
            id: settingsFileImportRow
            title: root.textFor("settings.file_import")
            description: vless.filePicker.available
              ? (vless.filePicker.provider === "gtk4"
                ? root.textFor("settings.file_picker_system")
                : root.textFor("settings.file_picker_provider",
                    { provider: vless.filePicker.provider }))
              : root.textFor("settings.file_picker_missing")
            actionText: vless.filePicker.available
              ? root.textFor("common.ready") : root.textFor("common.copy_command")
            actionEnabled: !vless.filePicker.available
            onAction: vless.copyText(root.filePickerInstallCommand)
          }

          SettingsActionRow {
            id: settingsProfileEditorRow
            title: root.textFor("settings.profile_editor")
            description: vless.desktopHelpers.configEditorAvailable
              ? root.textFor("settings.profile_editor_ready")
              : root.textFor("settings.profile_editor_missing")
            actionText: vless.desktopHelpers.configEditorAvailable
              ? root.textFor("common.ready") : root.textFor("common.copy_command")
            actionEnabled: !vless.desktopHelpers.configEditorAvailable
            onAction: vless.copyText(root.profileEditorInstallCommand)
          }

          SettingsActionRow {
            id: settingsQrExportRow
            title: root.textFor("settings.qr_export")
            description: vless.desktopHelpers.qrEncoderAvailable
              ? root.textFor("settings.qr_export_ready")
              : root.textFor("settings.qr_export_missing")
            actionText: vless.desktopHelpers.qrEncoderAvailable
              ? root.textFor("common.ready") : root.textFor("common.copy_command")
            actionEnabled: !vless.desktopHelpers.qrEncoderAvailable
            onAction: vless.copyText(root.qrEncoderInstallCommand)
          }

          SettingsActionRow {
            id: settingsStartupRow
            title: root.textFor("settings.start_at_login")
            description: root.startupSummaryText()
            actionText: root.textFor("common.configure")
            onAction: startupPrompt.openWith(vless.startup)
          }

          PanelSeparator { foreground: root.foreground }

          PanelSectionHeader {
            text: root.textFor("settings.routing_profile")
            foreground: root.foreground
            fontFamily: root.fontFamily
          }

          PlainText {
            width: parent.width
            text: !vless.routingPresetConfigured
              ? root.textFor("settings.routing_choose")
              : (vless.activeRoutingPreset
                ? root.textFor("settings.routing_selected", { name: vless.routingPresetName })
                : root.textFor("settings.routing_current", { name: root.routingSourceText() }))
            color: root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.WordWrap
          }

          Repeater {
            model: vless.routingPresets

            BorderSurface {
              id: routingPresetCard
              required property var modelData
              readonly property bool selected: vless.routingPresetConfigured
                && vless.routing.preset === modelData.id

              width: settingsColumn.width
              height: routingPresetContent.implicitHeight + Style.space(18)
              color: selected ? Util.alpha(Commons.Color.foreground, 0.08) : "transparent"
              borderSpec: Border.flat(selected ? Commons.Color.accent : Util.alpha(root.foreground, 0.30),
                Style.normalBorderWidth)
              radius: Style.cornerRadius

              Column {
                id: routingPresetContent
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                anchors.leftMargin: Style.space(10)
                anchors.rightMargin: Style.space(10)
                spacing: Style.space(5)

                RowLayout {
                  width: parent.width
                  spacing: Style.space(8)

                  PlainText {
                    Layout.fillWidth: true
                    text: root.routingPresetCountryText(routingPresetCard.modelData)
                      + " · " + routingPresetCard.modelData.name
                    color: routingPresetCard.selected ? Commons.Color.accent : root.foreground
                    font.family: root.fontFamily
                    font.pixelSize: Style.font.body
                    font.bold: true
                    elide: Text.ElideRight
                  }

                  Button {
                    text: routingPresetCard.selected
                      ? root.textFor("common.selected") : root.textFor("common.use")
                    bordered: true
                    enabled: !routingPresetCard.selected && !vless.busy
                    foreground: enabled ? root.foreground : root.dim
                    fontFamily: root.fontFamily
                    onClicked: vless.useRoutingPreset(routingPresetCard.modelData.id, true)
                  }
                }

                PlainText {
                  width: parent.width
                  text: root.routingPresetSummaryText(routingPresetCard.modelData)
                  color: root.dim
                  font.family: root.fontFamily
                  font.pixelSize: Style.font.caption
                  wrapMode: Text.WordWrap
                }

                Button {
                  text: root.textFor("settings.source", { source: routingPresetCard.modelData.source })
                  tooltipText: root.textFor("settings.open_source")
                  bordered: false
                  foreground: root.dim
                  fontFamily: root.fontFamily
                  fontSize: Style.font.caption
                  onClicked: Qt.openUrlExternally(routingPresetCard.modelData.sourceUrl)
                }
              }
            }
          }

          SettingsActionRow {
            id: settingsRoutingToolsRow
            title: root.textFor("settings.routing_tools")
            description: root.textFor("settings.routing_tools_description", {
              count: root.localizedCount("custom_rule", vless.routing.customRuleCount)
            })
            actionText: root.textFor("common.open")
            onAction: root.openRoutingTools()
          }

          SettingsActionRow {
            id: settingsRuleRefreshRow
            title: root.textFor("settings.remote_rules")
            description: vless.routing.rulesUpdatedAt > 0
              ? root.subscriptionAge(vless.routing.rulesUpdatedAt)
              : root.textFor("settings.rules_automatic")
            actionText: vless.busy
              ? root.textFor("common.updating") : root.textFor("common.refresh")
            actionEnabled: vless.routing.ruleUpdateAvailable && !vless.busy
            onAction: vless.refreshRuleProviders()
          }

          PanelSeparator { foreground: root.foreground }

          PanelSectionHeader {
            text: root.textFor("settings.connections")
            foreground: root.foreground
            fontFamily: root.fontFamily
          }

          SettingsActionRow {
            id: settingsSubscriptionsRow
            title: root.textFor("settings.subscriptions")
            description: root.localizedCount("provider", vless.subscriptions.length)
              + " · " + (vless.latestSubscriptionUpdatedAt > 0
                ? root.subscriptionAge(vless.latestSubscriptionUpdatedAt).toLowerCase()
                : root.textFor("age.never"))
            actionText: root.textFor("common.manage")
            onAction: root.openSubscriptions()
          }

          SettingsActionRow {
            title: root.textFor("settings.monitoring")
            description: root.textFor("settings.monitoring_description", {
              open: vless.refreshIntervalSec,
              background: Math.max(30, vless.refreshIntervalSec),
              host: vless.pingHost !== "" ? vless.pingHost : root.textFor("common.off")
            })
            actionText: root.textFor("common.configured")
            actionEnabled: false
          }

          PanelSeparator { foreground: root.foreground }

          PanelSectionHeader {
            text: root.textFor("settings.diagnostics_privacy")
            foreground: root.foreground
            fontFamily: root.fontFamily
          }

          SettingsActionRow {
            id: settingsDiagnosticsRow
            title: root.textFor("settings.live_diagnostics")
            description: root.textFor("settings.live_diagnostics_description")
            actionText: root.textFor("common.open")
            actionEnabled: !vless.busy
            onAction: root.openAdvancedDiagnostics()
          }

          SettingsActionRow {
            id: settingsDiagnosticsExportRow
            title: root.textFor("settings.safe_diagnostics")
            description: vless.diagnosticsStatus !== ""
              ? vless.diagnosticsStatus
              : root.textFor("settings.safe_diagnostics_private")
            actionText: vless.diagnosticsExporting
              ? root.textFor("common.exporting") : root.textFor("common.export")
            actionEnabled: !vless.diagnosticsExporting && !vless.busy
            onAction: vless.exportDiagnostics()
          }

          SettingsActionRow {
            id: settingsExitIpRow
            title: root.textFor("settings.observed_exit_ip")
            description: root.textFor("settings.exit_ip_description")
            actionText: vless.showExitIp
              ? root.textFor("common.on") : root.textFor("common.off")
            onAction: root.setWidgetSetting("showExitIp", !vless.showExitIp, true)
          }

          Item { width: 1; height: Style.space(8) }
        }
      }

      Flickable {
        id: subscriptionsFlick
        anchors.fill: parent
        visible: !root.bootstrapRequired && !vless.nativeOwner && root.page === "subscriptions"
        contentWidth: width
        contentHeight: subscriptionsColumn.implicitHeight
        clip: true
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.VerticalFlick
        interactive: contentHeight > height && !root.modalInputActive
        ScrollBar.vertical: OmaScrollBar {
          policy: root.modalInputActive ? ScrollBar.AlwaysOff : ScrollBar.AsNeeded
        }

        Column {
          id: subscriptionsColumn
          width: Math.max(0, subscriptionsFlick.width - root.scrollGutter)
          spacing: Style.space(12)

          RowLayout {
            width: parent.width
            spacing: Style.space(8)

            OmaNavigationButton {
              id: subscriptionBackButton
              iconText: "󰁍"
              tooltipText: root.textFor("tooltip.back_profiles")
              foreground: root.foreground
              hoverColor: Commons.Color.accent
              fontFamily: root.fontFamily
              focusable: true
              Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
              onClicked: root.closeSubscriptions()
            }

            ColumnLayout {
              Layout.fillWidth: true
              spacing: 0
              PlainText {
                Layout.fillWidth: true
                text: root.textFor("subscriptions.title")
                color: root.foreground
                font.family: root.fontFamily
                font.pixelSize: Style.font.title
              }
              PlainText {
                Layout.fillWidth: true
                text: root.localizedCount("provider", vless.subscriptions.length)
                  + " · " + root.localizedCount("managed_profile", vless.managedProfileCount)
                color: root.dim
                font.family: root.fontFamily
                font.pixelSize: Style.font.caption
              }
            }

            OmaNavigationButton {
              id: subscriptionRefreshButton
              iconText: "󰑓"
              tooltipText: root.textFor("tooltip.update_all_subscriptions")
              foreground: root.foreground
              fontFamily: root.fontFamily
              enabled: !vless.busy && !vless.probingProfiles && vless.subscriptions.length > 0
              focusable: true
              Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
              onClicked: vless.refreshAllSubscriptions()
            }

            Button {
              id: subscriptionAddButton
              text: root.textFor("subscriptions.add")
              tooltipText: root.textFor("tooltip.add_subscription")
              bordered: true
              foreground: root.foreground
              fontFamily: root.fontFamily
              enabled: !vless.busy && !vless.probingProfiles && !vless.subscriptionEditorLoading
              focusable: true
              Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
              onClicked: root.addSubscription()
            }
          }

          PlainText {
            width: parent.width
            text: root.textFor("subscriptions.help")
            color: root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.caption
            wrapMode: Text.WordWrap
          }

          SubscriptionStatusRow {
            width: parent.width
          }

          PanelSeparator { foreground: root.foreground }

          PlainText {
            visible: vless.subscriptions.length === 0
            width: parent.width
            text: root.textFor("subscriptions.empty")
            color: root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.body
            wrapMode: Text.WordWrap
            horizontalAlignment: Text.AlignHCenter
            topPadding: Style.space(18)
          }

          Column {
            width: parent.width
            visible: vless.subscriptions.length > 0
            spacing: Style.space(6)
          Repeater {
            id: subscriptionsRepeater
              model: vless.subscriptions
              SubscriptionRow {
                required property var modelData
                required property int index
                width: parent.width
                subscription: modelData
                rowIndex: index
              }
            }
          }

          Item {
            width: 1
            height: Style.space(8)
          }
        }
      }

      OnboardingWizard {
        id: onboardingWizard
        anchors.fill: parent
        nativeContext: vless.nativeOwner
        nativeCoreFacts: vless.nativeCoreSetupFacts
        firstRun: vless.nativeOwner && vless.nativeSnapshot !== null && !vless.nativeSnapshot.onboardingComplete
        nativeDesktopFacts: vless.nativeDesktopCapabilities
        nativeDesktopLoading: vless.nativeDesktopLoading
        nativeCoreDescription: root.nativeCoreSetupDescription()
        nativeSetupFacts: setupPage.facts
        nativeSetupBusy: setupPage.busy
        nativeSetupTerminalOpened: setupPage.terminalOpened
        nativeCoreFailed: vless.nativeCoreSetupStatus === "failed"
        nativeCanContinue: vless.nativeCanAct
        routingSavePending: root.nativeOnboardingPresetPending !== ""
        routingSaveUnknown: vless.nativeOutcomeUnknown
        completionPending: root.nativeOnboardingCompletionPending !== null && !root.nativeOnboardingCompletionUnconfirmed
        nativeStatus: vless.nativeOutcomeUnknown ? root.textFor("native.unknownOutcome")
          : vless.nativeActionCode !== "" ? root.textFor("error." + vless.nativeActionCode)
          : vless.nativeMetadataErrorCode !== "" ? root.textFor("error." + vless.nativeMetadataErrorCode)
          : root.nativeOnboardingCompletionUnconfirmed ? root.textFor("onboarding.finish_unconfirmed")
          : vless.nativeImportCode !== "" ? root.nativeImportErrorText() : ""
        coreSetup: vless.coreSetup
        filePicker: vless.filePicker
        presets: vless.routingPresets
        profiles: vless.nativeOwner ? root.nativeView.profiles : vless.profiles
        routingPreset: vless.nativeOwner ? (vless.nativeSnapshot ? vless.nativeSnapshot.routing.storedPreset : "") : vless.routingPresetConfigured ? vless.routing.preset : ""
        busy: vless.nativeOwner ? vless.nativeActionRunning || vless.nativeImportBusy || vless.nativeCoreSetupBusy : vless.busy || vless.importSourceBusy
        installCommand: root.mihomoInstallCommand
        capabilityCommand: root.mihomoCapabilityCommand
        verifyCommand: root.mihomoVerifyCommand
        locale: root.uiLocale
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        onCopyCommand: function(command) { vless.copyText(command) }
        onRefreshRequested: {
          vless.refresh()
          setupPage.check()
          if (vless.nativeOwner) { vless.refreshNativeCoreSetup(); vless.refreshNativeDesktopCapabilities() }
        }
        onSetupGuideRequested: function(returnFocus) { root.openHelp("install", returnFocus) }
        onComponentSetupRequested: root.reviewComponentSetup()
        onRemoveRequested: function(control) { root.openRemoval(control) }
        onPresetChosen: function(preset) { root.chooseOnboardingPreset(preset) }
        onPasteRequested: { if (vless.nativeOwner) vless.startNativeImport("clipboard"); else vless.pasteConfig() }
        onFileRequested: { if (vless.nativeOwner) vless.startNativeImport("file"); else vless.pickConfigFile() }
        onFinishRequested: root.finishOnboarding()
        onCanceled: root.dismissOnboarding()
      }

      SubscriptionUsagePrompt {
        id: subscriptionUsagePrompt
        anchors.fill: parent
        z: 20
        locale: root.uiLocale
        targetName: visible && root.nativeSubscription && root.nativeSubscription.id === root.nativeUsageTargetId ? root.nativeSubscription.name : ""
        status: root.nativeUsageQueued ? "loading" : vless.nativeSubscriptionUsageStatus
        usage: visible ? vless.nativeSubscriptionUsage : null
        requestEnabled: visible && !root.nativeUsageQueued && vless.nativeSubscriptionUsageEligible
          && !vless.nativeSubscriptionUsageBusy && root.nativeSubscription !== null
        onRequested: root.requestNativeUsage()
        onCanceled: root.closeNativeUsage()
      }

      HelpPrompt {
        id: helpPrompt
        anchors.fill: parent
        z: 20
        locale: root.uiLocale
        onGuideRequested: function(section) { Qt.openUrlExternally(GuideLinks.guideUrl(root.uiLocale, root.releaseManifest ? root.releaseManifest.version : "", section)) }
        onIssueRequested: Qt.openUrlExternally("https://github.com/k-kostin/omavless/issues/new")
        onCanceled: root.closeHelp()
      }

      RemoveReview {
        id: removeReview
        anchors.fill: parent
        z: 30
        locale: root.uiLocale
        nativeEffectBlocked: vless.nativeActionRunning || vless.nativePending !== null
          || vless.nativeOutcomeUnknown || vless.nativeQuitting || vless.nativeImportBusy
          || vless.nativeBatchBusy || vless.nativeBatchUnknown || vless.nativeBatchRequestRunning
          || vless.nativeEditorRunning || vless.nativeFileExportProcess !== null
          || vless.nativeQrExportProcess !== null
        setupBusy: setupPage.busy
        setupTerminalOpened: setupPage.terminalOpened
        onCanceled: root.closeRemoval()
        onTerminalRequested: root.close()
        onRecheckRequested: { setupPage.check(); vless.refresh() }
      }

      StartupPrompt {
        id: startupPrompt
        anchors.fill: parent
        nativeContext: vless.nativeOwner
        applicationStartup: vless.nativeAppStartupState
        profiles: vless.nativeOwner ? root.nativeView.profiles.filter(function(p) { return !p.missing && !p.compatibilityIssue }).map(function(p) { return root.nativeRecord(p) }) : vless.profiles
        startup: vless.nativeOwner ? (vless.nativeSnapshot ? vless.nativeSnapshot.startup : {}) : vless.startup
        routingAvailable: vless.nativeOwner ? !!(vless.nativeSnapshot && vless.nativeSnapshot.routing.storedPreset !== "") : vless.routingPresetConfigured
        coreReady: vless.nativeOwner ? vless.nativeStartupAvailable : vless.coreSetup.tunReady
        busy: vless.nativeOwner ? !vless.nativeStartupAvailable : vless.busy
        locale: root.uiLocale
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        onConfirmed: function(enabled, target, profileId, mode) {
          root.saveStartup(enabled, target, profileId, mode)
        }
        onSetupRequested: {
          startupPrompt.dismiss()
          root.openOnboarding(1)
        }
        onCanceled: {
          dismiss()
          Qt.callLater(function() {
            if (root.opened && root.page === "settings" && nativeStartupSummaryRow.focusTarget
                && nativeStartupSummaryRow.focusTarget.enabled)
              nativeStartupSummaryRow.focusTarget.forceActiveFocus()
            else keyCatcher.forceActiveFocus()
          })
        }
      }

      RoutingToolsPrompt {
        id: routingToolsPrompt
        anchors.fill: parent
        rules: vless.customRules
        result: vless.routeCheckResult
        loading: vless.routingToolsLoading || vless.routeChecking
        busy: vless.busy || vless.routingToolsLoading || vless.routeChecking || (vless.nativeOwner && !vless.nativeCanAct)
        refreshAvailable: !vless.nativeOwner && vless.routing.ruleUpdateAvailable
        rulesUpdatedLabel: vless.routing.rulesUpdatedAt > 0
          ? root.subscriptionAge(vless.routing.rulesUpdatedAt)
          : root.textFor("settings.rules_automatic")
        statusText: vless.nativeOwner ? (vless.nativeRoutingBusy ? root.textFor("native.pending") : "") : vless.routingToolStatus
        errorText: vless.nativeOwner ? (vless.nativeRoutingErrorCode !== "" ? root.textFor(vless.nativeRoutingErrorCode) : "") : vless.routingToolError
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        locale: root.uiLocale
        onAddRule: function(kind, action, value) {
          if (!vless.addCustomRule(kind, action, value)) return
          var operationId = vless.nativeOwner ? vless.nativePending.operationId : ""
          routingToolsPrompt.trackRule(operationId, kind, action, value)
        }
        onDeleteRule: function(rule) { vless.deleteCustomRule(rule) }
        onCheckRoute: function(value) { vless.checkRoute(value) }
        onRefreshRules: vless.refreshRuleProviders()
        onCanceled: root.closeRoutingTools()
      }

      RoutingPresetPrompt {
        id: routingPresetPrompt
        anchors.fill: parent
        presets: vless.routingPresets
        accepted: selectedPreset !== "" && !vless.busy && (!vless.nativeOwner || (vless.nativeCanAct && !vless.nativeOutcomeUnknown))
        foreground: root.foreground
        dim: root.dim
        fontFamily: root.fontFamily
        locale: root.uiLocale
        onConfirmed: function(preset) { root.applyFirstRoutingPreset(preset) }
        onCanceled: {
          root.nativeRoutingPresetSwitchMode = false
          dismiss()
          Qt.callLater(function() { keyCatcher.forceActiveFocus() })
        }
      }

      ImportEntryPrompt {
        id: importEntryPrompt
        anchors.fill: parent
        locale: root.uiLocale
        available: vless.nativeCanAct && !vless.nativeImportBusy
        onSubmitted: function(value) {
          if (vless.startNativeImportText(value)) dismiss()
        }
        onCanceled: { dismiss(); keyCatcher.forceActiveFocus() }
      }

      BundleImportPrompt {
        id: bundleImportPrompt
        anchors.fill: parent
        locale: root.uiLocale
        counts: vless.nativeBundlePreview
        available: vless.nativeCanAct && !vless.nativeImportBusy
        errorText: vless.nativeImportCode !== "" ? root.nativeImportErrorText() : ""
        onConfirmed: { if (vless.confirmNativeBundle()) { dismiss(); keyCatcher.forceActiveFocus() } }
        onCanceled: root.cancelImport()
      }

      // Backend-parsed, redacted profile preview shared by file and clipboard
      // import. Subscription results route to the masked prompt below.
      ImportPreviewPrompt {
        id: importDialog
        anchors.fill: parent
        title: root.importSourceLabel
        preview: vless.importPreview
        hint: root.importHintText
        accepted: root.importAccepted
        locale: root.uiLocale
        confirmLabel: root.importReplaces
          ? root.textFor("common.replace") : root.textFor("common.import")
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        onConfirmed: root.confirmImport()
        onCanceled: root.cancelImport()
      }

      SubscriptionPrompt {
        id: subscriptionPrompt
        anchors.fill: parent
        locale: root.uiLocale
        hint: root.subscriptionHint
        accepted: root.subscriptionAccepted
        loading: vless.nativeOwner ? vless.nativeActionRunning : root.editingSubscription !== null && vless.subscriptionEditorLoading
        error: vless.nativeOwner ? root.nativeSubscriptionStale || (vless.nativeSubscriptionCode !== "" && vless.nativeSubscriptionCode !== "saved") : vless.subscriptionError !== ""
        draftActionLabel: root.nativeSubscriptionStale ? root.textFor("native.subscription.keep_edits")
          : root.nativeSubscriptionCanRestore ? root.textFor("native.subscription.restore_edits") : ""
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        onConfirmed: root.confirmSubscription()
        onDraftAction: root.recoverNativeSubscriptionEdits()
        onCanceled: {
          if (vless.nativeOwner) vless.cancelNativeSubscription()
          root.editingSubscription = null
          root.subscriptionImportFile = ""
          dismiss()
          keyCatcher.forceActiveFocus()
        }
      }

      // One pencil, two targets: the chooser splits "edit" into the config
      // text (zenity round-trip) and the display name (rename prompt).
      // Keyboard users never see it — e and n go straight to either.
      Item {
        id: editChooser
        anchors.fill: parent
        visible: root.pendingEdit !== null

        property int selectedIndex: 1
        readonly property var choices: [
          { label: root.textFor("common.cancel"), kind: "" },
          { label: root.textFor("edit.config"), kind: "config" },
          { label: root.textFor("edit.name"), kind: "name" }
        ]

        onVisibleChanged: {
          if (visible) {
            selectedIndex = 1
            editChooser.forceActiveFocus()
          } else {
            // Harmless when a choice closed the panel: reopening puts the
            // focus back on the key catcher anyway.
            keyCatcher.forceActiveFocus()
          }
        }
        Keys.onPressed: function(event) {
          if (event.key === Qt.Key_Escape) root.pendingEdit = null
          else if (event.key === Qt.Key_Left || event.key === Qt.Key_Backtab)
            selectedIndex = (selectedIndex + choices.length - 1) % choices.length
          else if (event.key === Qt.Key_Right || event.key === Qt.Key_Tab)
            selectedIndex = (selectedIndex + 1) % choices.length
          else if (event.key === Qt.Key_Return || event.key === Qt.Key_Enter)
            root.confirmEdit(choices[selectedIndex].kind)
          else if (event.key === Qt.Key_E || event.key === Qt.Key_C) root.confirmEdit("config")
          else if (event.key === Qt.Key_N) root.confirmEdit("name")
          else return
          event.accepted = true
        }

        Rectangle {
          anchors.fill: parent
          color: Util.alpha(Commons.Color.background, 0.7)

          MouseArea { anchors.fill: parent; onClicked: root.pendingEdit = null }

          BorderSurface {
            id: editCard
            width: Math.min(parent.width - Style.space(32), Style.space(340))
            height: editCard.contentTopInset + editCard.contentBottomInset
              + editMessage.implicitHeight + Style.space(20) + Style.space(34)
            anchors.centerIn: parent
            color: Commons.Color.background
            borderSpec: Border.flat(Commons.Color.accent, Style.normalBorderWidth)
            padding: Style.space(18)
            radius: Style.cornerRadius

            MouseArea { anchors.fill: parent; onClicked: {} }

            Item {
              anchors.fill: parent
              anchors.topMargin: editCard.contentTopInset
              anchors.rightMargin: editCard.contentRightInset
              anchors.bottomMargin: editCard.contentBottomInset
              anchors.leftMargin: editCard.contentLeftInset

              PlainText {
                id: editMessage
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.top: parent.top
                text: root.textFor("edit.profile_question",
                  { name: root.pendingEdit ? root.pendingEdit.name : "" })
                color: root.foreground
                font.family: root.fontFamily
                font.pixelSize: Style.font.title
                wrapMode: Text.WordWrap
              }

              Row {
                id: editButtonsRow
                anchors.left: parent.left
                anchors.right: parent.right
                anchors.bottom: parent.bottom
                spacing: Style.space(10)

                Repeater {
                  model: editChooser.choices

                  BorderSurface {
                    required property int index
                    required property var modelData

                    readonly property bool selected: editChooser.selectedIndex === index

                    // Three equal shares of the card, not the fixed 88 the
                    // two-button ConfirmDialog gets away with — three of
                    // those overflow this card's width.
                    width: (editButtonsRow.width - Style.space(10) * 2) / 3
                    height: Style.space(34)
                    color: selected ? Util.alpha(Commons.Color.foreground, 0.08) : "transparent"
                    borderSpec: Border.flat(selected
                      ? Commons.Color.accent
                      : Util.alpha(root.foreground, 0.38), Style.normalBorderWidth)
                    radius: 0

                    PlainText {
                      anchors.centerIn: parent
                      text: modelData.label
                      color: selected ? Commons.Color.accent : root.foreground
                      font.family: root.fontFamily
                      font.pixelSize: Style.font.caption
                    }

                    MouseArea {
                      anchors.fill: parent
                      hoverEnabled: true
                      cursorShape: Qt.PointingHandCursor
                      onEntered: editChooser.selectedIndex = index
                      onClicked: root.confirmEdit(modelData.kind)
                    }
                  }
                }
              }
            }
          }
        }
      }

      ConfirmDialog {
        id: powerTargetDialog
        anchors.fill: parent
        opened: root.nativePendingPowerTarget !== null
        message: root.safeTooltip(root.textFor("native.power.confirm",
          {name:root.nativePendingPowerTarget ? root.nativePendingPowerTarget.name : ""}), 240)
        cancelText: root.textFor("common.cancel")
        confirmText: root.textFor("action.connect")
        foreground: root.foreground
        fontFamily: root.fontFamily
        Keys.onPressed: function(event) { event.accepted = powerTargetDialog.handleKey(event) }
        onOpenedChanged: {
          if (opened) {
            selectedIndex = 0
            Qt.callLater(function() { if (opened) forceActiveFocus() })
          } else if (root.opened) {
            if (root.nativePowerControl && root.nativePowerControl.enabled)
              root.nativePowerControl.forceActiveFocus()
            else keyCatcher.forceActiveFocus()
          }
        }
        onCanceled: root.nativePendingPowerTarget = null
        onConfirmed: root.confirmNativePowerTarget()
      }

      ConfirmDialog {
        id: quitDialog
        anchors.fill: parent
        opened: root.quitConfirmation
        message: root.safeTooltip(root.textFor("native.quit.confirmation"), 512)
        cancelText: root.textFor("common.cancel")
        confirmText: root.textFor("native.quit.action")
        foreground: root.foreground
        fontFamily: root.fontFamily
        Keys.onPressed: function(event) { event.accepted = quitDialog.handleKey(event) }
        onOpenedChanged: {
          if (opened) { selectedIndex = 0; forceActiveFocus() }
          else keyCatcher.forceActiveFocus()
        }
        onCanceled: root.quitConfirmation = false
        onConfirmed: {
          root.quitConfirmation = false
          vless.quitNativeApplication()
        }
      }

      ConfirmDialog {
        id: deleteDialog
        anchors.fill: parent
        opened: root.pendingDelete !== null
        // ConfirmDialog is a shared Omarchy control whose message uses an
        // AutoText-capable Text item. Keep imported metadata inert at this
        // final sink even though Service already normalizes public names.
        message: root.safeTooltip(root.textFor("delete.profile_confirmation",
          { name: root.pendingDelete ? root.pendingDelete.name : "" }), 180)
        cancelText: root.textFor("common.cancel")
        confirmText: root.textFor("common.delete")
        foreground: root.foreground
        fontFamily: root.fontFamily
        Keys.onPressed: function(event) { event.accepted = deleteDialog.handleKey(event) }
        onOpenedChanged: {
          if (opened) {
            selectedIndex = 0
            forceActiveFocus()
          } else {
            keyCatcher.forceActiveFocus()
          }
        }
        onCanceled: root.pendingDelete = null
        onConfirmed: {
          var profile = root.pendingDelete
          root.pendingDelete = null
          vless.deleteConfig(profile)
        }
      }

      ConfirmDialog {
        id: subscriptionDeleteDialog
        anchors.fill: parent
        opened: root.pendingSubscriptionDelete !== null
        message: root.safeTooltip(root.textFor("delete.subscription_confirmation",
          { name: root.pendingSubscriptionDelete ? root.pendingSubscriptionDelete.name : "" }), 220)
        cancelText: root.textFor("common.cancel")
        confirmText: root.textFor("common.remove")
        foreground: root.foreground
        fontFamily: root.fontFamily
        Keys.onPressed: function(event) { event.accepted = subscriptionDeleteDialog.handleKey(event) }
        onOpenedChanged: {
          if (opened) {
            selectedIndex = 0
            forceActiveFocus()
          } else keyCatcher.forceActiveFocus()
        }
        onCanceled: root.pendingSubscriptionDelete = null
        onConfirmed: {
          var subscription = root.pendingSubscriptionDelete
          root.pendingSubscriptionDelete = null
          if (vless.nativeOwner) {
            if (subscription) vless.requestNativeSubscriptionAction("subscription-delete", subscription.id, "", "", subscription)
          } else vless.deleteSubscription(subscription)
        }
      }
    }
  }

  // Screen-centred, not panel-bound: a profile URI makes a far denser
  // code than the popup can show at a scannable size. Closing it deletes
  // the PNG in XDG_RUNTIME_DIR.
  QrWindow {
    id: qrWindow
    anchorItem: button
    open: vless.qrVisible
    name: vless.qrName
    path: vless.qrPath
    dataUri: vless.qrDataUri
    loading: vless.qrLoading
    errorCode: vless.qrErrorCode
    locale: root.uiLocale
    foreground: root.foreground
    dim: root.dim
    urgent: root.urgent
    fontFamily: root.fontFamily
    onCloseRequested: vless.closeQr()
    onCopyInstallCommandRequested: vless.copyText(root.qrEncoderInstallCommand)
  }

  // Screen-centred like the QR, and for the same reason: the popup is pinned
  // under its bar icon, so a prompt inside it opens in a corner with a field
  // squeezed to the column's width. Opening it closes the panel; closing it
  // leaves the panel closed.
  RenameWindow {
    id: renameWindow
    anchorItem: button
    open: root.pendingRename !== null
    title: root.textFor("rename.title",
      { name: root.pendingRename ? root.pendingRename.name : "" })
    placeholder: root.textFor("import.profile_name")
    hint: root.renameHint
    accepted: root.renameAccepted
    confirmLabel: root.textFor("common.rename")
    locale: root.uiLocale
    foreground: root.foreground
    dim: root.dim
    urgent: root.urgent
    fontFamily: root.fontFamily
    onConfirmed: root.confirmRename()
    onCanceled: root.cancelRename()
  }

  // Every cell in the grid holds its place from the moment the tunnel comes
  // up, so a value that is not in yet reads as "--" rather than collapsing
  // the row and shoving the list below it around.
  function detailText(value) {
    var text = String(value || "")
    return text === "" ? "--" : text
  }

  component InfoLabel: PlainText {
    color: root.foreground
    opacity: 0.6
    font.family: root.fontFamily
    font.pixelSize: Style.font.bodySmall
  }

  component SubscriptionStatusRow: RowLayout {
    visible: vless.subscriptionStatus !== "" || vless.subscriptionError !== ""
    spacing: Style.space(6)

    PlainText {
      Layout.fillWidth: true
      text: root.subscriptionMessageText()
      color: vless.subscriptionError !== "" ? root.urgent : root.foreground
      font.family: root.fontFamily
      font.pixelSize: Style.font.bodySmall
      wrapMode: Text.WordWrap
    }

    PanelActionButton {
      visible: !vless.probingProfiles
      iconText: "󰅖"
      tooltipText: root.textFor("tooltip.dismiss_message")
      foreground: vless.subscriptionError !== "" ? root.urgent : root.dim
      hoverColor: root.foreground
      fontFamily: root.fontFamily
      Layout.alignment: Qt.AlignTop
      onClicked: vless.clearSubscriptionMessage()
    }
  }

  component SettingsActionRow: BorderSurface {
    id: settingRow

    property string title: ""
    property string description: ""
    property string actionText: ""
    property bool actionEnabled: true
    property bool actionVisible: true
    readonly property Item focusTarget: actionButton
    signal action()

    width: settingsColumn.width
    implicitHeight: settingContent.implicitHeight + Style.space(16)
    height: implicitHeight
    color: "transparent"
    borderSpec: Border.flat(Util.alpha(root.foreground, 0.28), Style.normalBorderWidth)
    radius: Style.cornerRadius

    RowLayout {
      id: settingContent
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.leftMargin: Style.space(10)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(10)

      ColumnLayout {
        Layout.fillWidth: true
        spacing: Style.space(2)
        PlainText {
          Layout.fillWidth: true
          text: settingRow.title
          wrapMode: Text.WordWrap
          color: root.foreground
          font.family: root.fontFamily
          font.pixelSize: Style.font.body
        }
        PlainText {
          Layout.fillWidth: true
          text: settingRow.description
          color: root.dim
          font.family: root.fontFamily
          font.pixelSize: Style.font.caption
          wrapMode: Text.WordWrap
        }
      }

      Button {
        id: actionButton
        readonly property Item focusScrollItem: settingRow
        visible: settingRow.actionVisible
        text: settingRow.actionText
        bordered: true
        enabled: settingRow.actionEnabled
        focusable: settingRow.actionEnabled && settingRow.actionVisible
        Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
        foreground: enabled ? root.foreground : root.dim
        fontFamily: root.fontFamily
        onClicked: settingRow.action()
      }
    }
  }

  // Label left, value hard against the right edge of its half. The label
  // keeps its natural width and the value takes the rest, so a long endpoint
  // elides inside its own half instead of stealing width from the half next
  // to it.
  component DetailPair: Item {
    id: pair

    property string label: ""
    property string value: ""
    property color valueColor: root.foreground
    // A tooltip is what marks a value as worth copying — the ones that are
    // are exactly the ones a user retypes elsewhere.
    property string tooltipText: ""
    readonly property bool copyable: tooltipText !== "" && value !== "--"

    // Equal preferred widths plus fillWidth is what makes the halves match:
    // ask for nothing, and the layout hands both cells the same share.
    Layout.fillWidth: true
    Layout.preferredWidth: 0
    implicitHeight: Math.max(pairLabel.implicitHeight, pairValue.implicitHeight)

    InfoLabel {
      id: pairLabel
      anchors.left: parent.left
      anchors.verticalCenter: parent.verticalCenter
      text: pair.label
    }

    PlainText {
      id: pairValue
      anchors.left: pairLabel.right
      anchors.leftMargin: Style.space(8)
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      text: pair.value
      color: pair.valueColor
      font.family: root.fontFamily
      font.pixelSize: Style.font.bodySmall
      horizontalAlignment: Text.AlignRight
      elide: Text.ElideRight

      MouseArea {
        id: valueMouse
        anchors.fill: parent
        enabled: pair.copyable && !vless.copying
        hoverEnabled: enabled
        cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
        onClicked: root.copyToClipboard(pair.value)
      }

      // An elided value is unreadable, and these are the ones worth reading —
      // so the tooltip carries the whole string when the cell could not.
      PanelToolTip {
        visible: valueMouse.enabled && valueMouse.containsMouse
        text: root.safeTooltip(pairValue.truncated
          ? pair.value + " · " + pair.tooltipText : pair.tooltipText, 512)
        fontFamily: root.fontFamily
      }
    }
  }

  component SubscriptionGroupRow: CursorSurface {
    id: groupRow
    property var subscription: null
    property var profiles: []
    property int rowIndex: 0
    readonly property bool expanded: subscription
      && (root.profileFilter.trim() !== ""
        || root.expandedSubscriptions[subscription.uuid] === true)
    readonly property var activeProfile: subscription
      ? root.activeSubscriptionProfile(subscription.uuid) : null
    readonly property var probeSummary: subscription
      ? root.subscriptionProbeSummary(subscription.uuid)
      : ({ tested: 0, unavailable: 0, unresolved: 0 })

    hasCursor: root.cursorActive && root.focusSection === "configs"
      && root.configIndex === rowIndex
    current: activeProfile !== null
    bordered: true
    foreground: root.foreground
    implicitHeight: groupContent.implicitHeight + Style.spacing.rowPaddingX

    MouseArea {
      id: groupMouse
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: Qt.PointingHandCursor
      onEntered: root.setConfigCursor(groupRow.rowIndex)
      onClicked: if (groupRow.subscription)
        root.toggleSubscriptionGroup(groupRow.subscription.uuid)
    }

    RowLayout {
      id: groupContent
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.leftMargin: Style.space(10)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(8)

      PlainText {
        text: groupRow.expanded ? "󰅀" : "󰅂"
        color: root.dim
        font.family: root.fontFamily
        font.pixelSize: Style.font.icon
        Layout.alignment: Qt.AlignVCenter
      }

      PlainText {
        text: groupRow.current ? "󰄬" : "󰌷"
        color: groupRow.current ? root.foreground : root.dim
        font.family: root.fontFamily
        font.pixelSize: Style.font.icon
        Layout.alignment: Qt.AlignVCenter
      }

      ColumnLayout {
        Layout.fillWidth: true
        spacing: Style.space(1)
        PlainText {
          id: groupTitle
          Layout.fillWidth: true
          text: groupRow.subscription ? groupRow.subscription.name : ""
          color: root.foreground
          font.family: root.fontFamily
          font.pixelSize: Style.font.body
          elide: Text.ElideRight
        }
        PlainText {
          id: groupSummary
          Layout.fillWidth: true
          text: {
            if (!groupRow.subscription) return ""
            var line = root.localizedCount("server", groupRow.profiles.length)
            var pinned = root.favoriteCount(groupRow.profiles)
            if (pinned > 0) line += " · " + root.plural(pinned, "pinned", "pinned")
            if (groupRow.activeProfile) line += " · connected: " + groupRow.activeProfile.name
            if (groupRow.probeSummary.tested > 0) {
              var age = root.probeAge(groupRow.subscription.uuid)
              line += age === "" ? " · tested" : " · " + age
              var available = groupRow.probeSummary.tested
                - groupRow.probeSummary.unavailable - groupRow.probeSummary.unresolved
              line += " · " + available + " available"
              if (groupRow.probeSummary.unavailable > 0)
                line += " · " + groupRow.probeSummary.unavailable + " unavailable"
              if (groupRow.probeSummary.unresolved > 0)
                line += " · " + groupRow.probeSummary.unresolved + " DNS failed"
            }
            return line
          }
          // A few unreachable provider nodes are routine availability data,
          // not a broken plugin. Fatal probe/config errors still use the
          // dedicated urgent message and bar state.
          color: root.dim
          font.family: root.fontFamily
          font.pixelSize: Style.font.caption
          elide: Text.ElideRight
        }
      }

      Button {
        readonly property bool testing: vless.probingSubscriptionUuid
          === (groupRow.subscription ? groupRow.subscription.uuid : "")
        text: testing ? root.textFor("common.cancel") : root.textFor("action.test")
        iconText: testing ? "󰑓" : ""
        iconSpinning: testing
        tooltipText: testing
          ? root.textFor("tooltip.cancel_server_test")
          : root.textFor("tooltip.test_all_servers")
        bordered: true
        foreground: root.foreground
        fontFamily: root.fontFamily
        enabled: groupRow.subscription && groupRow.profiles.length > 0 && !vless.busy
          && (!vless.probingProfiles || testing)
        onClicked: root.toggleSubscriptionProbe(groupRow.subscription)
      }
    }

    PanelToolTip {
      visible: groupMouse.containsMouse && (groupTitle.truncated || groupSummary.truncated)
      text: root.safeTooltip(groupTitle.text + "\n" + groupSummary.text, 320)
      fontFamily: root.fontFamily
    }
  }

  component SubscriptionServerRow: CursorSurface {
    id: serverRow
    property var profile: null
    readonly property var probe: vless.probeResult(profile ? profile.uuid : "")
    hasCursor: profile !== null && root.hoveredSubscriptionServerUuid === profile.uuid
    current: profile !== null && profile.active === true
    bordered: true
    foreground: root.foreground
    implicitHeight: serverContent.implicitHeight + Style.space(10)

    MouseArea {
      id: serverMouse
      anchors.fill: parent
      enabled: !vless.busy && serverRow.profile !== null
      hoverEnabled: enabled
      cursorShape: enabled ? Qt.PointingHandCursor : Qt.ArrowCursor
      onEntered: {
        root.cursorActive = false
        root.hoveredSubscriptionServerUuid = serverRow.profile ? serverRow.profile.uuid : ""
      }
      onExited: if (root.hoveredSubscriptionServerUuid
          === (serverRow.profile ? serverRow.profile.uuid : ""))
        root.hoveredSubscriptionServerUuid = ""
      onClicked: root.activateConfig(serverRow.profile)
    }

    RowLayout {
      id: serverContent
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.leftMargin: Style.space(30)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(8)

      PlainText {
        text: serverRow.profile && serverRow.profile.active ? "󰄬" : "󰌘"
        color: serverRow.profile && serverRow.profile.active ? root.foreground : root.dim
        font.family: root.fontFamily
        font.pixelSize: Style.font.icon
      }
      ColumnLayout {
        Layout.fillWidth: true
        spacing: Style.space(1)
        PlainText {
          Layout.fillWidth: true
          text: serverRow.profile ? serverRow.profile.name : ""
          color: root.foreground
          font.family: root.fontFamily
          font.pixelSize: Style.font.bodySmall
          elide: Text.ElideRight
        }
        PlainText {
          Layout.fillWidth: true
          text: serverRow.profile && serverRow.profile.active
            ? root.textFor("profiles.click_disconnect") : root.textFor("profiles.click_connect")
          color: root.dim
          font.family: root.fontFamily
          font.pixelSize: Style.font.caption
          elide: Text.ElideRight
        }
      }
      PlainText {
        visible: serverRow.probe !== null
        text: serverRow.probe === null ? "" : (serverRow.probe.reachable
          ? serverRow.probe.latencyMs + " ms"
          : (serverRow.probe.resolved ? "Unavailable" : "DNS failed"))
        color: root.dim
        font.family: root.fontFamily
        font.pixelSize: Style.font.caption
      }
      PanelActionButton {
        iconText: serverRow.profile && serverRow.profile.favorite ? "󰓎" : "󰓒"
        tooltipText: root.safeTooltip(root.textFor(
          serverRow.profile && serverRow.profile.favorite
            ? "tooltip.unpin_profile" : "tooltip.pin_profile",
          { name: serverRow.profile ? serverRow.profile.name : "" }), 160)
        foreground: serverRow.profile && serverRow.profile.favorite ? Commons.Color.accent : root.dim
        hoverColor: Commons.Color.accent
        fontFamily: root.fontFamily
        enabled: !vless.busy && serverRow.profile !== null
        visible: serverRow.hasCursor || (serverRow.profile && serverRow.profile.favorite)
        onClicked: vless.toggleFavorite(serverRow.profile)
      }
    }
  }

  component SubscriptionSortRow: CursorSurface {
    id: sortRow
    property var subscription: null
    property int rowIndex: -1
    readonly property string subscriptionUuid: subscription ? subscription.uuid : ""
    readonly property string sortMode: root.subscriptionSortMode(subscriptionUuid)
    readonly property int testedCount: root.subscriptionProbeSummary(subscriptionUuid).tested

    hasCursor: root.cursorActive && root.focusSection === "configs"
      && root.configIndex === rowIndex
    current: sortMode !== "default"
    foreground: root.foreground
    // RowLayout's implicit height is not propagated while it is fully
    // anchored inside a Column child on every Qt 6 build Omarchy ships.
    // Give the compact toolbar a token-sized row so it cannot collapse to 0.
    implicitHeight: Style.space(38)

    RowLayout {
      id: sortContent
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.leftMargin: Style.space(30)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(8)

      PlainText {
        Layout.fillWidth: true
        text: sortRow.testedCount > 0
          ? root.textFor("profiles.failed_last")
          : root.textFor("profiles.run_test_sort")
        color: root.dim
        font.family: root.fontFamily
        font.pixelSize: Style.font.caption
        elide: Text.ElideRight
      }

      Button {
        text: sortRow.sortMode === "pingAsc" ? "Ping ↑"
          : (sortRow.sortMode === "pingDesc" ? "Ping ↓" : root.textFor("profiles.sort_ping"))
        bordered: true
        tooltipText: sortRow.sortMode === "default"
          ? root.textFor("tooltip.sort_fastest")
          : root.textFor("tooltip.reverse_latency")
        foreground: root.foreground
        fontFamily: root.fontFamily
        enabled: sortRow.subscription !== null && sortRow.testedCount > 0
          && !vless.probingProfiles
        onClicked: root.cycleSubscriptionPingSort(sortRow.subscriptionUuid)
      }
    }
  }

  component SubscriptionRow: CursorSurface {
    id: subscriptionRow
    property var subscription: null
    property int rowIndex: 0
    readonly property bool expanded: subscription
      && root.expandedSubscriptions[subscription.uuid] === true
    readonly property var profiles: subscription
      ? root.subscriptionProfiles(subscription.uuid) : []
    readonly property var probeSummary: subscription
      ? root.subscriptionProbeSummary(subscription.uuid)
      : ({ tested: 0, unavailable: 0, unresolved: 0 })

    implicitHeight: subscriptionColumn.implicitHeight + Style.space(12)
    hasCursor: root.cursorActive && root.page === "subscriptions"
      && root.subscriptionIndex === rowIndex
    current: root.activeSubscriptionProfile(subscription ? subscription.uuid : "") !== null
    bordered: true
    foreground: root.foreground

    Column {
      id: subscriptionColumn
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      spacing: Style.space(4)

      Item {
        width: parent.width
        implicitHeight: subscriptionContent.implicitHeight

        MouseArea {
          id: subscriptionMouse
          anchors.fill: parent
          hoverEnabled: true
          cursorShape: Qt.PointingHandCursor
          onEntered: root.setSubscriptionCursor(subscriptionRow.rowIndex)
          onClicked: if (subscriptionRow.subscription)
            root.toggleSubscriptionGroup(subscriptionRow.subscription.uuid)
        }

        RowLayout {
          id: subscriptionContent
          anchors.left: parent.left
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          anchors.leftMargin: Style.space(10)
          anchors.rightMargin: Style.space(8)
          spacing: Style.space(8)

          PlainText {
            text: subscriptionRow.expanded ? "󰅀" : "󰅂"
            color: root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.icon
          }
          PlainText {
            text: subscriptionRow.subscription && subscriptionRow.subscription.staleCount > 0 ? "󰀦" : "󰌷"
            color: root.dim
            font.family: root.fontFamily
            font.pixelSize: Style.font.icon
          }
          ColumnLayout {
            Layout.fillWidth: true
            spacing: Style.space(1)
            PlainText {
              id: subscriptionTitle
              Layout.fillWidth: true
              text: subscriptionRow.subscription ? subscriptionRow.subscription.name : ""
              color: root.foreground
              font.family: root.fontFamily
              font.pixelSize: Style.font.body
              elide: Text.ElideRight
            }
            PlainText {
              id: subscriptionSummary
              Layout.fillWidth: true
              text: {
                if (!subscriptionRow.subscription) return ""
                var line = root.localizedCount("server", subscriptionRow.profiles.length) + " · "
                  + root.subscriptionAge(subscriptionRow.subscription.updatedAt)
                if (subscriptionRow.probeSummary.tested > 0) {
                  var age = root.probeAge(subscriptionRow.subscription.uuid)
                  line += age === "" ? " · tested" : " · " + age
                  var available = subscriptionRow.probeSummary.tested
                    - subscriptionRow.probeSummary.unavailable
                    - subscriptionRow.probeSummary.unresolved
                  line += " · " + available + " available"
                  if (subscriptionRow.probeSummary.unavailable > 0)
                    line += " · " + subscriptionRow.probeSummary.unavailable + " unavailable"
                  if (subscriptionRow.probeSummary.unresolved > 0)
                    line += " · " + subscriptionRow.probeSummary.unresolved + " DNS failed"
                }
                if (subscriptionRow.subscription.staleCount > 0)
                  line += " · " + root.plural(subscriptionRow.subscription.staleCount,
                    "stale profile", "stale profiles")
                return line
              }
              color: root.dim
              font.family: root.fontFamily
              font.pixelSize: Style.font.caption
              elide: Text.ElideRight
            }
          }

          Button {
            readonly property bool testing: vless.probingSubscriptionUuid
              === (subscriptionRow.subscription ? subscriptionRow.subscription.uuid : "")
            text: testing ? root.textFor("common.cancel") : root.textFor("action.test")
            iconText: testing ? "󰑓" : ""
            iconSpinning: testing
            tooltipText: testing
              ? root.textFor("tooltip.cancel_server_test")
              : root.textFor("tooltip.test_all_servers")
            bordered: true
            foreground: root.foreground
            fontFamily: root.fontFamily
            enabled: subscriptionRow.subscription && subscriptionRow.profiles.length > 0
              && !vless.busy && (!vless.probingProfiles || testing)
            onClicked: root.toggleSubscriptionProbe(subscriptionRow.subscription)
          }
          PanelActionButton {
            iconText: "󰏫"
            tooltipText: root.textFor("tooltip.edit_subscription")
            foreground: root.dim
            hoverColor: root.foreground
            fontFamily: root.fontFamily
            enabled: !vless.busy && !vless.probingProfiles && !vless.subscriptionEditorLoading
            onClicked: root.editSubscription(subscriptionRow.subscription)
          }
          PanelActionButton {
            iconText: "󰑓"
            tooltipText: root.textFor("tooltip.update_subscription")
            foreground: root.dim
            hoverColor: root.foreground
            fontFamily: root.fontFamily
            enabled: !vless.busy && !vless.probingProfiles
            onClicked: vless.refreshSubscription(subscriptionRow.subscription)
          }
          PanelActionButton {
            iconText: "󰆴"
            tooltipText: root.textFor("tooltip.remove_subscription")
            foreground: root.dim
            hoverColor: root.urgent
            fontFamily: root.fontFamily
            enabled: !vless.busy && !vless.probingProfiles
            onClicked: root.pendingSubscriptionDelete = subscriptionRow.subscription
          }
        }

        PanelToolTip {
          visible: subscriptionMouse.containsMouse
            && (subscriptionTitle.truncated || subscriptionSummary.truncated)
          text: root.safeTooltip(
            subscriptionTitle.text + "\n" + subscriptionSummary.text, 320)
          fontFamily: root.fontFamily
        }
      }

      Column {
        visible: subscriptionRow.expanded
        width: parent.width
        spacing: Style.space(2)
        SubscriptionSortRow {
          width: parent.width
          subscription: subscriptionRow.subscription
        }
        Repeater {
          model: subscriptionRow.profiles
          SubscriptionServerRow {
            required property var modelData
            width: subscriptionColumn.width
            profile: modelData
          }
        }
      }
    }
  }

  component ConfigRow: CursorSurface {
    id: configRow
    // {uuid, name, active} — the row keeps the whole profile so its actions
    // hit exactly this profile even when names collide.
    property var profile: null
    property int rowIndex: 0
    property bool nested: false
    readonly property bool connected: profile ? profile.active === true : false

    hasCursor: root.cursorActive && root.focusSection === "configs" && root.configIndex === rowIndex
    current: connected
    bordered: true
    foreground: root.foreground

    implicitHeight: rowContent.implicitHeight + Style.spacing.rowPaddingX

    MouseArea {
      anchors.fill: parent
      hoverEnabled: true
      cursorShape: vless.busy ? Qt.ArrowCursor : Qt.PointingHandCursor
      onEntered: root.setConfigCursor(configRow.rowIndex)
      onClicked: root.activateConfig(configRow.profile)
    }

    RowLayout {
      anchors.left: parent.left
      anchors.right: parent.right
      anchors.verticalCenter: parent.verticalCenter
      anchors.leftMargin: configRow.nested ? Style.space(32) : Style.space(10)
      anchors.rightMargin: Style.space(10)
      spacing: Style.space(8)

      PlainText {
        text: configRow.connected ? "󰄬" : "󰌘"
        color: configRow.connected ? root.foreground : root.dim
        font.family: root.fontFamily
        font.pixelSize: Style.font.icon
        Layout.alignment: Qt.AlignVCenter
      }

      ColumnLayout {
        id: rowContent
        Layout.fillWidth: true
        spacing: Style.space(1)

        PlainText {
          Layout.fillWidth: true
          text: configRow.profile ? configRow.profile.name : ""
          color: root.foreground
          font.family: root.fontFamily
          font.pixelSize: Style.font.body
          elide: Text.ElideRight
        }

        PlainText {
          Layout.fillWidth: true
          // The grid above carries the primary tunnel's numbers in full, so
          // this row states what it is instead of repeating them. Only a
          // second active tunnel — which the grid does not describe, and
          // which nothing in this widget can bring up — keeps a traffic
          // line of its own.
          text: {
            if (configRow.profile && configRow.profile.missing)
              return "Removed from " + configRow.profile.sourceName + " · disconnect to clean up"
            var source = configRow.profile && configRow.profile.managed && !configRow.nested
              ? configRow.profile.sourceName + " · " : ""
            if (!configRow.connected) return source + root.textFor("profiles.click_connect")
            if (configRow.profile && configRow.profile.uuid === vless.primaryUuid)
              return source + root.textFor("profiles.click_disconnect")
            var line = vless.trafficLine(configRow.profile ? configRow.profile.ifname : "")
            return source + (line !== "" ? line : root.textFor("profiles.click_disconnect"))
          }
          color: root.dim
          font.family: root.fontFamily
          font.pixelSize: Style.font.caption
          elide: Text.ElideRight
        }
      }

      PlainText {
        visible: configRow.nested && root.probeLabel(configRow.profile ? configRow.profile.uuid : "") !== ""
        text: root.probeLabel(configRow.profile ? configRow.profile.uuid : "")
        color: root.dim
        font.family: root.fontFamily
        font.pixelSize: Style.font.caption
        Layout.alignment: Qt.AlignVCenter
      }

      PanelActionButton {
        iconText: configRow.profile && configRow.profile.favorite ? "󰓎" : "󰓒"
        tooltipText: root.safeTooltip(root.textFor(
          configRow.profile && configRow.profile.favorite
            ? "tooltip.unpin_profile" : "tooltip.pin_profile",
          { name: configRow.profile ? configRow.profile.name : "" }), 160)
        foreground: configRow.profile && configRow.profile.favorite ? Commons.Color.accent : root.dim
        hoverColor: Commons.Color.accent
        fontFamily: root.fontFamily
        enabled: !vless.busy && !vless.editing && !vless.importSourceBusy
        visible: configRow.hasCursor || (configRow.profile && configRow.profile.favorite)
        Layout.alignment: Qt.AlignVCenter
        onClicked: vless.toggleFavorite(configRow.profile)
      }

      PanelActionButton {
        iconText: "󰏫"
        tooltipText: root.safeTooltip(root.textFor("tooltip.edit_profile",
          { name: configRow.profile ? configRow.profile.name : "" }), 180)
        foreground: root.dim
        hoverColor: root.foreground
        fontFamily: root.fontFamily
        enabled: !vless.busy && !vless.editing && !vless.importSourceBusy
        visible: configRow.hasCursor && configRow.profile && !configRow.profile.managed
        Layout.alignment: Qt.AlignVCenter
        onClicked: root.requestEdit(configRow.profile)
      }

      PanelActionButton {
        iconText: "󰐲"
        tooltipText: root.safeTooltip(root.textFor("tooltip.show_qr",
          { name: configRow.profile ? configRow.profile.name : "" }), 180)
        foreground: root.dim
        hoverColor: root.foreground
        fontFamily: root.fontFamily
        enabled: !vless.busy && !vless.editing && !vless.importSourceBusy
        visible: configRow.hasCursor
        Layout.alignment: Qt.AlignVCenter
        onClicked: vless.showQr(configRow.profile)
      }

      PanelActionButton {
        iconText: "󰆴"
        tooltipText: root.safeTooltip(root.textFor("tooltip.delete_profile",
          { name: configRow.profile ? configRow.profile.name : "" }), 160)
        foreground: root.dim
        hoverColor: root.urgent
        fontFamily: root.fontFamily
        enabled: !vless.busy && !vless.editing && !vless.importSourceBusy
        visible: configRow.hasCursor && configRow.profile && !configRow.profile.managed
        Layout.alignment: Qt.AlignVCenter
        onClicked: root.requestDelete(configRow.profile)
      }
    }
  }
}
