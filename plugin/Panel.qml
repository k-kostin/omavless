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
  property bool checksExpanded: false
  readonly property bool showMainConnectionTest: checksExpanded
  readonly property bool showMainLatencySection: checksExpanded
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
  readonly property bool bootstrapRequired: componentSetupReview || (setupPage.terminalOpened && !setupPage.nativeEffectBlocked) || (runtimePanelState === "" && SetupState.bootstrapRequired(
    setupPage.facts, vless.nativeOwner, vless.nativeSnapshot !== null
      || !!(vless.nativeObservation && vless.nativeObservation.availability === "observed"),
    vless.nativeActionRunning, vless.nativePending !== null, vless.nativeOutcomeUnknown))
  readonly property bool coreComponentMissing: setupPage.state !== "ready"
  property string page: "main"
  property var helpReturnFocus: null
  property var removalReturnFocus: null
  // Per-provider presentation only; probe data itself remains session-only in
  // Service.qml. Values are "default", "pingAsc" or "pingDesc".
  property var subscriptionSortModes: ({})
  property bool cursorActive: false
  // Pointer hover may move the visual cursor, but only keyboard navigation
  // is allowed to scroll a row into view. This guard distinguishes the two.
  property string profileFilter: ""
  property string nativeProtocolFilter: ""
  // Equal inventories must not rebuild focused Repeater delegates on polls.
  readonly property string nativeProtocolOptionsKey: nativeAvailableProtocols().join(",")
  readonly property var nativeProtocolOptions: nativeProtocolOptionsKey === "" ? [] : nativeProtocolOptionsKey.split(",")
  onNativeProtocolOptionsChanged: reconcileNativeProtocolFilter()
  // Attached scrollbars overlay Flickable content. Reserve a real gutter so
  // latency/status text never sits directly against the thumb.
  readonly property real scrollGutter: Style.space(16)
  // Profile ({uuid, name}) awaiting delete confirmation; non-null opens the
  // dialog. A profile object, not a name — names are not unique.
  property var pendingDelete: null
  property bool quitConfirmation: false
  property var pendingSubscriptionDelete: null
  // Incoming config already parsed into a redacted preview and awaiting a
  // name; "file" | "text" | "" (no prompt open).
  property string importKind: ""
  // Profile ({uuid, name}) awaiting a new display name; non-null while the
  // rename dialog is open.
  property var pendingRename: null
  // Profile whose pencil was clicked — the chooser asks whether to edit
  // the config or the name; keyboard users go straight there with e / n.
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
    || routingToolsPrompt.visible
    || routingPresetPrompt.visible || importDialog.visible || importEntryPrompt.visible || bundleImportPrompt.visible
    || subscriptionPrompt.visible
    || pendingDelete !== null || pendingSubscriptionDelete !== null || quitConfirmation
    || nativePendingPowerTarget !== null

  // A refresh can shrink the store below the discovery threshold. Keep an
  // active query editable, and let keyboard users request search at any size.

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
    var count = nativeCatalog.profiles.filter(function(p) { return p.subscriptionId === id && !!p.compatibilityIssue }).length
    return count > 0 ? textFor("subscription.compatibility.count", {count:count}) : ""
  }
  function nativeImportErrorText() {
    var reasons = I18n.importReasons(vless.imports.errorReasons, root.uiLocale, true)
    return reasons ? textFor("native.importError.profilesRejected") + "\n" + reasons
      : textFor("native.importError." + vless.imports.errorCode)
  }

  function localizedCount(baseKey, count) {
    return I18n.plural(baseKey, count, uiLocale)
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
    checksExpanded = false
    if (startupPrompt && page !== "settings") startupPrompt.dismiss()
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
  readonly property bool nativeCatalogVisible: runtimePanelState === ""
  readonly property bool nativeCatalogAvailable: nativeCatalogVisible
    && !!vless.nativeSnapshot && !vless.nativeSnapshotFailed
  readonly property var nativeCatalog: nativeCatalogVisible ? vless.nativeCatalog : NativePresentation.catalog(null)
  onNativeCatalogChanged: syncNativeSubscriptionRows()
  readonly property var nativeSubscription: nativeCatalog.subscriptions.find(function(s) { return s.id === nativeSubscriptionId }) || null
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
  }
  readonly property string nativeActiveProfileId: nativeView.activeId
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
    var profile = nativeCatalog.profiles.find(function(p) { return p.id === transition.profileId })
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
  readonly property var nativeActiveProfile: NativePresentation.activeProfile(nativeView, nativeCatalog.profiles)
  readonly property var nativeActionProfile: nativeCatalog.profiles.find(function(p) { return p.id === root.nativeSelectedProfile }) || null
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
    if (!nativeSubscriptionModel || !nativeCatalog) return
    NativePresentation.reconcileRows(nativeSubscriptionModel, nativeCatalog.subscriptions, function(row) { return row.id })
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
    var profiles = NativePresentation.filtered(nativeCatalog.profiles, profileFilter, nativeProtocolFilter)
    if (page === "subscription") return sortNativeProbeProfiles(profiles.filter(function(p) {
      return p.subscriptionId === nativeSubscriptionId
    }), nativeSubscriptionId).map(function(p) { return {kind:"profile", profile:p} })
    return NativePresentation.groupRows(profiles, nativeCatalog.subscriptions, nativeExpanded, nativeFiltersActive())
  }

  function nativeFiltersActive() {
    return profileFilter !== "" || nativeProtocolFilter !== ""
  }

  function nativeFilterSummary() {
    if (!nativeCatalogAvailable) return ""
    var all = nativeCatalog.profiles.filter(function(profile) {
      return page !== "subscription" || profile.subscriptionId === nativeSubscriptionId
    })
    if (page === "subscription" && !nativeSubscription) return ""
    var matching = NativePresentation.filtered(all, profileFilter, nativeProtocolFilter)
    return textFor("profiles.filter_count", {matched:matching.length, total:all.length})
  }

  function nativeAvailableProtocols() {
    if (!nativeCatalogAvailable || (page !== "main" && page !== "subscription")
        || (page === "subscription" && !nativeSubscription)) return []
    return NativePresentation.availableProtocols(nativeCatalog.profiles.filter(function(profile) {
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
    if (!nativeCatalogAvailable || (protocol !== "" && (nativeProtocolOptions.length <= 1 || nativeProtocolOptions.indexOf(protocol) < 0))) return false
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
    var activeId = nativeActiveProfileId
    return profiles.slice().sort(function(a, b) {
      if ((a.id === activeId) !== (b.id === activeId)) return a.id === activeId ? -1 : 1
      if (a.favorite !== b.favorite) return a.favorite ? -1 : 1
      var ar = vless.batch.probeResult(a.id), br = vless.batch.probeResult(b.id)
      var aRank = ar && ar.reachable ? 0 : 1, bRank = br && br.reachable ? 0 : 1
      if (aRank !== bRank) return aRank - bRank
      if (aRank === 0 && ar.latencyMs !== br.latencyMs) return mode === "pingDesc" ? br.latencyMs - ar.latencyMs : ar.latencyMs - br.latencyMs
      return a.name < b.name ? -1 : a.name > b.name ? 1 : 0
    })
  }

  function nativeProbeLabel(profileId) {
    var result = vless.batch.probeResult(profileId)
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
    if (!nativeCatalog.subscriptions.some(function(s) { return s.id === id })) return false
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
    var profile = nativeCatalog.profiles.find(function(p) { return p.id === id })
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
    return nativeCatalog.profiles.find(function(profile) { return profile.id === id && !profile.missing && !profile.compatibilityIssue }) || null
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
  readonly property color iconColor: nativeView.connected ? foreground : dim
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
  readonly property string barStatusIcon: runtimePanelState === "appStopped" ? barDisconnectedIcon
    : runtimePanelState === "appStarting" || nativeStatusWaiting ? transitionIcon
    : nativeView.connected ? barConnectedIcon : nativeView.state === "disconnected" ? barDisconnectedIcon : problemIcon
  readonly property string heroStatusIcon: runtimePanelState === "appStopped" ? heroDisconnectedIcon
    : runtimePanelState === "appStarting" || nativeStatusWaiting ? transitionIcon
    : nativeView.connected ? heroConnectedIcon : nativeView.state === "disconnected" ? heroDisconnectedIcon : problemIcon
  readonly property color barIconColor: runtimePanelState === "appStopped" ? Qt.darker(barForeground, 1.55)
    : runtimePanelState === "appStarting" || nativeStatusWaiting ? Commons.Color.accent
    : nativeView.connected ? barForeground : nativeView.state === "disconnected" ? Qt.darker(barForeground, 1.55) : urgent
  readonly property bool panelTabFocusActive: {
    var targets = root.panelTabTargets()
    for (var i = 0; i < targets.length; i++) {
      if (targets[i] && targets[i].activeFocus) return true
    }
    return false
  }
  readonly property string barTooltip: "OmaVLESS · " + (nativeTransitionKind !== ""
    ? nativeTransitionTitle : textFor("native.state." + nativeView.state))
  readonly property string filePickerInstallCommand: "omarchy pkg add zenity"
  readonly property string profileEditorInstallCommand: "omarchy pkg add zenity"
  readonly property string qrEncoderInstallCommand: "omarchy pkg add qrencode"
  // Omarchy's shared tooltip components render AutoText. Keep the safety
  // boundary at the sink as well as in Service's public-data decoder so a
  // future adapter cannot turn provider metadata into rich-text markup.
  function safeTooltip(value, maximum) {
    return vless.plainText(value, maximum === undefined ? 512 : maximum)
  }

  readonly property string importNameClean: importDialog.value.trim()
  readonly property bool importNameValid: vless.isValidName(importNameClean)
  readonly property int importNameCount: importNameValid ? vless.countByName(importNameClean) : 0
  readonly property bool importAccepted: importNameValid && importNameCount === 0
  readonly property string importSourceLabel: importKind === "native-entry" ? textFor("import.profile_title")
    : importKind === "native-file" ? textFor("native.importFile") : textFor("import.from_clipboard")
  readonly property string importHintText: vless.imports.errorCode !== "" ? nativeImportErrorText()
    : !importNameValid ? textFor("rename.invalid_name") : importNameCount > 0
      ? textFor("rename.duplicate", {name:importNameClean}) : textFor("native.importName", {name:importNameClean})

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
    && !!(vless.nativeSnapshot && vless.nativeSnapshot.profiles.some(function(p) {
      return p.name === root.renameClean && (!root.pendingRename || p.id !== root.pendingRename.uuid)
    }))
  readonly property bool renameAccepted: pendingRename !== null && renameNameValid && !renameDuplicate
  readonly property string renameHint: !renameNameValid
    ? textFor("rename.invalid_name")
    : (renameDuplicate
      ? textFor("rename.duplicate", { name: renameClean })
      : textFor("rename.link_unchanged"))

  readonly property string subscriptionNameClean: subscriptionPrompt.nameValue.trim()
  readonly property string subscriptionUrlClean: subscriptionPrompt.urlValue.trim()
  readonly property bool subscriptionNameValid: vless.isValidName(subscriptionNameClean)
  readonly property bool subscriptionUrlValid: /^https?:\/\/[^\s]+$/i.test(subscriptionUrlClean)
  readonly property bool subscriptionAccepted: subscriptionNameValid && subscriptionUrlValid
    && vless.nativeSubscriptionCurrent() && !vless.nativePending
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
  readonly property string subscriptionHint: nativeSubscriptionStale ? textFor("native.subscription.stale")
    : vless.nativeSubscriptionCode !== "" ? nativeSubscriptionResultText() : textFor("native.subscription.private")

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
    nativeSubscriptionId = ""
    profileFilter = ""
    nativeProtocolFilter = ""
    page = "subscriptions"
    nativeFlick.contentY = 0
    return true
  }

  function closeSubscriptions() {
    if (vless.nativeOwner) vless.cancelNativeSubscription()
    page = "main"
    pendingSubscriptionDelete = null
    subscriptionPrompt.dismiss()
  }

  function openSettings() {
    page = "settings"
    nativeFlick.contentY = 0
    vless.refreshNativeDesktopCapabilities()
    return true
  }

  function openOnboarding(step) {
    if (removeReview.visible || removeReview.terminalOpened) return false
    if (!vless.nativeSnapshot || vless.nativeSnapshotFailed || vless.nativePending) return false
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
        && !vless.nativePending && !vless.imports.busy && !importDialog.visible && !importEntryPrompt.visible && !bundleImportPrompt.visible && !subscriptionPrompt.visible)
      openOnboarding(nativeOnboardingCompletionUnconfirmed ? 3 : 1)
  }

  function chooseOnboardingPreset(preset) {
    if (!vless.nativeCanAct || !vless.useRoutingPreset(preset, false)) return false
    nativeOnboardingPresetPending = preset
    return true
  }

  function dismissOnboarding() {
    onboardingDismissed = true
    nativeOnboardingPresetPending = ""
    onboardingWizard.dismiss()
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  function finishOnboarding() {
    if ((nativeOnboardingCompletionPending !== null && !nativeOnboardingCompletionUnconfirmed) || !vless.nativeSnapshot) return
    nativeOnboardingCompletionUnconfirmed = false
    nativeOnboardingCompletionPending = {instanceId:vless.nativeSnapshot.instanceId,
      revision:vless.nativeSnapshot.revision}
    if (!vless.requestNativeAction("onboarding-complete", "", "")) nativeOnboardingCompletionPending = null
    else onboardingCompletionTimeout.restart()
  }

  function markOnboardingCompletionUnconfirmed() {
    if (nativeOnboardingCompletionPending === null) return
    // Bound the local spinner, not the native operation. Preserve its fence
    // for a late confirmed result; unknown/pending still blocks any new action.
    nativeOnboardingCompletionUnconfirmed = true
  }

  function saveStartup(enabled, target, profileId, mode) {
    if (!vless.requestNativeStartup(enabled, target, profileId, mode)) return
    startupPrompt.dismiss()
    Qt.callLater(function() { keyCatcher.forceActiveFocus() })
  }

  function openRoutingTools() {
    routingToolsPrompt.openTools()
    vless.loadCustomRules()
  }

  function nativeProviderUpdateDescription() {
    if (root.runtimePanelState !== "") return root.runtimeDataUnavailableText()
    var job = vless.batch.progress
    if (!job || job.kind !== "providers") return root.textFor("settings.rules_automatic")
    var status = root.textFor("native.batch." + job.state)
      + " · " + root.textFor("native.batch.progress", {completed:job.completed, total:job.total})
    var code = job.errorKey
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
    var targets = page === "settings" ? [nativeSettingsBack, nativeRefresh, nativeAppStartupRow.focusTarget].concat(startupPrompt.focusTargets(), [nativeLanguageRow.focusTarget, nativeThroughputSetting.focusTarget, nativeGlobal, nativeRule, nativeDirect, nativeRoutingPresetSetting.focusTarget, nativeDnsDefault, nativeDnsGoogle, nativeDnsCloudflare], recordedTrafficSetting.focusTargets,
        [nativeRoutingToolsSetting.focusTarget, nativeProvidersRefresh.focusTarget, nativeSubscriptionsSetting.focusTarget, nativeCoreSetupRow.focusTarget, nativeOnboardingSetting.focusTarget, nativeHelpersRefresh.focusTarget, nativeFileImportRow.focusTarget, nativeProfileEditorRow.focusTarget, nativeQrExportRow.focusTarget, nativeDiagnosticsSetting.focusTarget, nativeHelpSetting.focusTarget, nativeSupportSetting.focusTarget, nativeSupportSetting.exportFocusTarget, nativeExitIpSetting.focusTarget, nativeQuitSetting.focusTarget])
      : page === "subscriptions" ? [nativeSettingsBack, nativeRefresh, nativeRecoveryDisconnect, nativeSubscriptionAdd, nativeSubscriptionRefreshAll]
      : page === "subscription" ? [nativeSettingsBack, nativeSubscriptionTest, nativeSubscriptionSort, nativeSubscriptionRefresh, nativeSubscriptionUsage, nativeSubscriptionEdit, nativeSubscriptionDelete, nativeSearch]
      : [nativeSettingsControl, nativePowerControl, nativeGlobal, nativeRule, nativeDirect, nativeSubscriptionsButton, nativeImportEntry, nativeImportClipboard, nativeImportFile, nativeSearch]
    if (page === "settings") targets.push(nativeRemoveSetting.focusTarget)
    targets = targets.concat([nativeBatchCheck, nativeBatchCancel, nativeBatchDismiss, nativeBatchAbandon])
    var searchIndex = targets.indexOf(nativeSearch)
    if (searchIndex >= 0)
      targets = targets.slice(0, searchIndex).concat(nativeProtocolChoices.tabTargets(), targets.slice(searchIndex))
    // Follow the visible order: mode, connection checks, then profiles.
    if (page === "main") targets.splice(5, 0, nativeConnectionChecks)
    if (page === "main" && showMainConnectionTest) targets.splice(6, 0, nativeTestButton)
    if (page === "main" && showMainLatencySection) targets.splice(showMainConnectionTest ? 7 : 6, 0, nativePingTest)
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
    var flick = root.bootstrapRequired ? setupFlick : page === "diagnostics" ? advancedDiagnosticsPage.flickable : nativeFlick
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
    if (!vless.nativeCanAct || vless.nativeOutcomeUnknown || !vless.nativeSnapshot) return false
    if (value === "rule" && vless.nativeSnapshot.routing.storedPreset === "") {
      nativeRoutingPresetSwitchMode = true
      routingPresetPrompt.openWith("")
      return true
    }
    return vless.requestNativeAction("mode", "", value)
  }

  function applyFirstRoutingPreset(preset) {
    var keepMode = !nativeRoutingPresetSwitchMode
    nativeRoutingPresetSwitchMode = false
    routingPresetPrompt.dismiss()
    if (vless.nativeCanAct) vless.useRoutingPreset(preset, keepMode)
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
    return vless.startNativeSubscription("", "", "", "manual")
  }

  function editSubscription(subscription) {
    return subscription ? vless.startNativeSubscription(subscription.id, "", "", "manual") : false
  }

  function confirmSubscription() {
    if (!subscriptionAccepted) return
    var draft = vless.nativeSubscriptionDraft
    if (draft) vless.requestNativeSubscriptionAction(draft.id ? "subscription-update" : "subscription-add",
      draft.id, subscriptionNameClean, subscriptionUrlClean)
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
    var value = vless.batch.probeTime(subscriptionUuid)
    if (value <= 0) return ""
    var seconds = Math.max(0, Math.floor((ageClock - value) / 1000))
    if (seconds < 60) return "tested just now"
    if (seconds < 3600) return "tested " + Math.floor(seconds / 60) + "m ago"
    return "tested " + Math.floor(seconds / 3600) + "h ago"
  }

  function plural(count, singular, pluralForm) {
    return count + " " + (count === 1 ? singular : pluralForm)
  }

  function subscriptionSortMode(subscriptionUuid) {
    var value = subscriptionSortModes[String(subscriptionUuid || "")]
    return value === "pingAsc" || value === "pingDesc" ? value : "default"
  }

  // Rows can re-sort after a connection or latency test, so the cursor tracks
  // the item it was on instead of the numeric slot that item used to occupy.

  function requestDelete(profile) {
    if (!vless.nativeCanAct || !profile || profile.managed) return false
    pendingDelete = profile
    return true
  }

  function beginImport(kind, suggested) {
    importKind = String(kind)
    // A provider filename can come back empty; offer a neutral profile name.
    importDialog.openWith(suggested !== "" ? String(suggested) : vless.suggestName())
  }

  function cancelImport(preserveNative) {
    if (!preserveNative) vless.imports.cancel()
    importKind = ""
    importDialog.dismiss()
    bundleImportPrompt.dismiss()
    keyCatcher.forceActiveFocus()
  }

  function handOffToEditor(profile) {
    if (!vless.startNativeEditor(profile)) return false
    editHandedOff = true
    return true
  }

  // Returns whether the prompt opened, so callers know whether the panel has
  // anything to hand over to.
  function requestRename(profile) {
    if (!vless.nativeLocalProfile(profile)) return false
    pendingRename = profile
    renameWindow.openWith(profile.name)
    close()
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
    vless.requestNativeProfileAction("profile-rename", profile.uuid, name)
    // Native operation results live in the panel, not the closed editor.
    open()
  }

  function confirmImport() {
    if (importAccepted && vless.imports.confirmProfile(importNameClean)) cancelImport()
  }

  function copyToClipboard(value) {
    vless.copyText(value)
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
      if (nativeFlick) nativeFlick.contentY = 0
      vless.refresh()
      Qt.callLater(function() {
        if (removeReview.terminalOpened) { removeReview.openReview(); return }
        keyCatcher.forceActiveFocus()
        root.syncNativeOnboarding()
      })
    }
  }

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
    Component.onDestruction: {
      closeQr()
      // Omarchy has no uninstall hook: `plugin remove` first unloads this QML,
      // then deletes the checkout. The detached guard waits through hot reloads
      // but cleans runtime units after an explicit disable or checkout removal.
      // Discovery may not have completed before unload. This fixed OS wrapper
      // survives checkout removal, is quiet without the optional package, and
      // the Rust command independently checks committed ownership before effects.
      Quickshell.execDetached(["/bin/sh", "-c", "if [ -x /usr/bin/omavless ]; then exec /usr/bin/omavless plugin watch-removal; fi"])
      if (!nativeOwner)
        Quickshell.execDetached(["bash", backendPath, "watch-plugin-removal"])
    }
    settings: root.settings
    panelVisible: root.opened
    nativeRuntimeUnavailable: root.runtimePanelState !== ""
    nativeRoutingToolsVisible: root.opened && routingToolsPrompt.visible
    nativeCoreSetupVisible: root.opened && (root.page === "settings" || onboardingWizard.visible || root.componentSetupReview) && vless.nativeOwner
    nativeStartupSettingsVisible: root.opened && root.page === "settings" && vless.nativeOwner
    nativeStatisticsVisible: root.opened && root.page === "settings" && vless.nativeOwner
    nativeAppStartupVisible: root.opened && root.page === "settings" && vless.nativeOwner
    nativeUsageSubscriptionId: root.opened && root.page === "subscription" && subscriptionUsagePrompt.visible
      && root.nativeUsageTargetId === root.nativeSubscriptionId ? root.nativeUsageTargetId : ""
    nativeDetailsProfileId: root.opened && nativeOwner && nativeCanAct && root.nativeExpandedDetailsId === root.nativeSelectedProfile
      && (root.page === "main" || root.page === "subscription") ? root.nativeExpandedDetailsId : ""
    diagnosticsPageVisible: root.opened && root.page === "diagnostics"
    nativeTrafficMonitoring: vless.nativeOwner && ((root.opened && root.page === "main") || vless.showBarThroughput)
    nativePingMonitoring: root.showMainLatencySection && vless.nativeOwner && root.opened && root.page === "main"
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
      subscriptionPrompt.title = root.textFor(editing ? "native.subscription.edit" : kind === "file" ? "native.subscription.file" : "subscription.add_title")
      subscriptionPrompt.confirmLabel = root.textFor(editing ? "common.save" : "common.add")
      subscriptionPrompt.openWith(name, url)
    }
    function onNativeSubscriptionSaved() {
      if (root.nativeSubscriptionRecovery && root.nativeSubscriptionRecovery.id === vless.nativeSubscriptionStatusId)
        root.nativeSubscriptionRecovery = null
      subscriptionPrompt.dismiss()
    }
    function onNativeRoutingRuleAdded(operationId) {
      routingToolsPrompt.completeRule(operationId)
    }
    function onNativeCatalogChanged() {
      if (!vless.nativeOwner || !vless.nativeSnapshot) return
      if (root.page === "subscription" && !vless.nativeCatalog.subscriptions.some(function(s) { return s.id === root.nativeSubscriptionId })) root.openSubscriptions()
      if (!vless.nativeCatalog.profiles.some(function(p) { return p.id === root.nativeSelectedProfile })) {
        root.nativeSelectedProfile = ""
        // A group is a separate keyboard target. Losing/no profile selection
        // must not clear that still-present group during ordinary polling.
        if (root.nativeCursorTarget && root.nativeCursorTarget.kind === "profile") root.nativeCursor = -1
      }
    }
    function onNativeSnapshotChanged() {
      if (vless.nativeOwner && vless.nativeSnapshot) root.syncNativeOnboarding()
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
      root.pendingRename = null
      root.cursorActive = false
      subscriptionPrompt.dismiss()
      routingPresetPrompt.dismiss()
      startupPrompt.dismiss()
      onboardingWizard.dismiss()
      routingToolsPrompt.dismiss()
      root.cancelImport()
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
    // Cancel, no-change and completed saves are terminal but not failures.
    // Retire the UI-only marker so a later headless editor failure cannot
    // mistake this panel for the caller that needs reopening.
    function onEditFinished() { root.editHandedOff = false }
    function onNativeEditorAttention() {
      root.editHandedOff = false
      if (!root.opened) root.open()
    }
  }

  Connections {
    target: vless.imports
    // File and clipboard previews can finish while the popup is closed.
    function onProfileReady(kind, suggestedName) {
      if (!root.opened) root.open()
      root.beginImport(kind, suggestedName)
    }
    function onBundleReady() {
      if (!root.opened) root.open()
      bundleImportPrompt.open()
    }
    function onErrorCodeChanged() {
      if (vless.nativeOwner && vless.imports.errorCode !== "" && !root.opened) root.open()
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
      var stopping = vless.nativeCanTargetedStop
      if (!root.nativeToggleConnection()) return "error: native action unavailable"
      if (stopping) return "ok: stop request pending"
      return root.nativePendingPowerTarget !== null ? "ok: confirmation required" : "ok"
    }
    function refresh(): string {
      return vless.refresh() ? "ok" : "error: " + vless.actionRejection
    }
    function down(): string {
      var stopping = vless.nativeCanTargetedStop
      if (!vless.requestNativeAction("disconnect", "", "")) return "error: native action unavailable"
      return stopping ? "ok: stop request pending" : "ok"
    }
    function status(): string { return root.nativeIpc.status }
    function routing(): string { return root.nativeIpc.routing }
    // Credential-free support snapshot. Names, ids, endpoints, provider URLs
    // and free-form error strings stay out because they can identify a user
    // even when they do not contain the complete profile credential.
    function diagnostics(): string {
      return JSON.stringify(root.nativeIpc.diagnostics)
    }
    // The connection grid without the panel. Rates and ping only move while
    // something is watching them, so a headless caller sees the totals and
    // the addresses live, and "--" where a sample would have to be paid for.
    function details(): string { return root.nativeIpc.details }
    // Native IPC requests a preview/confirmation, never implicit replacement.
    // (`import` is a JS keyword, hence the longer name.)
    function importConfig(path: string): string {
      return vless.imports.openFile(path) ? "ok: confirmation required" : "error: native import unavailable"
    }
    // Takes a profile name or id; a name shared by several
    // profiles is refused rather than resolved to an arbitrary one.
    function edit(target: string): string {
      var resolved = vless.resolveTarget(target)
      if (!resolved.profile) return "error: " + resolved.error
      return vless.startNativeEditor(resolved.profile) ? "ok" : "error: native editor unavailable"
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
      return vless.requestNativeProfileAction("profile-rename", profile.uuid, value) ? "ok" : "error: native rename unavailable"
    }
    function importPick(): string {
      root.close()
      return vless.imports.openFile() ? "ok" : "error: native import unavailable"
    }
    function importPaste(): string {
      return vless.imports.paste() ? "ok" : "error: native import unavailable"
    }
    // Headless export — no warning dialog: an explicit path in argv is
    // already deliberate in a way a panel click is not. The file lands 0600.
    function exportConfig(target: string, path: string): string {
      var resolved = vless.resolveTarget(target)
      if (!resolved.profile) return "error: " + resolved.error
      if (String(path || "") === "") return "error: no destination path"
      return vless.startNativeFileExport(resolved.profile, path) ? "ok" : "error: " + vless.actionRejection
    }
    // The QR has its own window, so this never touches the panel — a
    // headless caller gets the code centred on screen and nothing else.
    function qr(target: string): string {
      var resolved = vless.resolveTarget(target)
      if (!resolved.profile) return "error: " + resolved.error
      // "ok" has to mean a code is coming: with no panel in the way, the
      // return value is the only thing a headless caller gets back.
      var problem = vless.showNativeQr(resolved.profile)
      return problem === "" ? "ok" : "error: " + root.textFor(problem)
    }
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: vless.showBarThroughput && root.nativeView.connected && vless.barThroughput !== ""
      ? root.barStatusIcon + " " + vless.barThroughput
      : root.barStatusIcon
    slotSize: vless.showBarThroughput && root.nativeView.connected && vless.barThroughput !== "" && !vertical
      ? Style.bar.iconSlot * 4 : Style.bar.iconSlot
    tooltipText: root.safeTooltip(root.barTooltip, 220)
    foreground: root.barIconColor
    onPressed: function(buttonCode) {
      if (buttonCode === Qt.RightButton) {
        if (root.nativeView.connected || vless.nativeCanTargetedStop || root.nativeObservedTransitionStop)
          root.nativeToggleConnection()
        else root.open()
      } else if (buttonCode === Qt.MiddleButton) {
        vless.refresh()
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
      removeReview.visible || helpPrompt.visible || subscriptionUsagePrompt.visible ? Style.space(600) : root.bootstrapRequired ? setupPage.implicitHeight : onboardingWizard.visible ? Style.space(600) : root.page === "diagnostics" ? advancedDiagnosticsPage.implicitHeight : nativeColumn.implicitHeight + (nativeProfileActions.visible ? nativeProfileActions.height + Style.space(12) : 0)
          + (nativeAppFooter.visible ? nativeAppFooter.height + Style.space(12) : 0),
      Style.space(600)
    )

    PanelKeyCatcher {
      id: keyCatcher
      anchors.fill: parent
      blocked: removeReview.visible || helpPrompt.visible || subscriptionUsagePrompt.visible || root.quitConfirmation || root.pendingDelete !== null || root.pendingSubscriptionDelete !== null
        || importDialog.visible || importEntryPrompt.visible || bundleImportPrompt.visible || subscriptionPrompt.visible
        || routingPresetPrompt.visible || onboardingWizard.visible
        || routingToolsPrompt.visible || nativeSearch.activeFocus
        || root.panelTabFocusActive || advancedDiagnosticsPage.keyboardControlActive
      onMoveRequested: function(dx, dy) {
        if (root.bootstrapRequired) root.focusPanelControl(dy < 0 ? -1 : 1)
        else root.moveNativeCursor(dy)
      }
      onActivateRequested: {
        if (root.bootstrapRequired) root.focusPanelControl(1)
        else root.activateNativeCursor()
      }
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
      onTextKey: function(t) {
        if (root.bootstrapRequired) return
        if (root.page === "diagnostics") {
          if (t === "r" || t === "R") vless.refreshNativeDiagnostics()
          else if (t === "/") advancedDiagnosticsPage.resetSearchFocus()
          return
        }
        if (t === "r" || t === "R") vless.refresh()
        else if (t === "g" || t === "G") root.openSettings()
        else if (t === "s" || t === "S") root.openSubscriptions()
        else if (root.page === "main" || root.page === "subscription") {
          if (t === "t" || t === "T") root.nativeToggleConnection()
          else if (t === "/") nativeSearch.forceActiveFocus()
          else if ((t === "q" || t === "Q") && root.nativeSelectedRecord() !== null)
            root.nativeQrRefusalCode = vless.showNativeQr(root.nativeSelectedRecord())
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
        visible: !root.bootstrapRequired && root.page !== "diagnostics"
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
                    Component.onDestruction: if (root && root.nativeSettingsControl === this) root.nativeSettingsControl = null
                    onClicked: root.openSettings()
                  }
                  ToggleSwitch {
                    visible: root.runtimePanelState === ""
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
                    Component.onDestruction: if (root && root.nativePowerControl === this) root.nativePowerControl = null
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
              || (root.nativeView.state === "disconnected" && root.nativeCatalog.profiles.length > 0))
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
          RowLayout {
            Layout.fillWidth: true
            visible: root.page === "main" && root.runtimePanelState !== ""
            spacing: Style.space(8)
            Button {
              id: nativeStartApp
              Layout.fillWidth: true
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
              Layout.fillWidth: true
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
              Layout.fillWidth: true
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
          StartupPrompt {
            id: startupPrompt
            lastProfileId: (vless.nativeSnapshot && vless.nativeSnapshot.lastProfileId) || ""
            Layout.fillWidth: true
            visible: root.page === "settings"
            summary: root.nativeStartupSummaryText()
            applicationStartup: vless.nativeAppStartupState
            profiles: root.nativeCatalog.profiles.filter(function(p) { return !p.missing && !p.compatibilityIssue }).map(function(p) { return root.nativeRecord(p) })
            startup: vless.nativeSnapshot ? vless.nativeSnapshot.startup : {}
            routingAvailable: !!(vless.nativeSnapshot && vless.nativeSnapshot.routing.storedPreset !== "")
            coreReady: vless.nativeStartupAvailable
            busy: !vless.nativeStartupAvailable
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
                if (root.opened && root.page === "settings" && startupPrompt.focusTarget
                    && startupPrompt.focusTarget.enabled)
                  startupPrompt.focusTarget.forceActiveFocus()
                else keyCatcher.forceActiveFocus()
              })
            }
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
          PlainText { Layout.fillWidth: true; visible: vless.nativeSnapshotFailed && !setupPage.needsAttention && root.runtimePanelState === "" && !vless.nativeRuntimeRefreshing; text: root.textFor("native.refreshFailed"); textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeActionRunning && root.nativeTransitionKind === "" && !vless.nativeMetadataBusy; text: root.textFor("native.pending"); textFormat: Text.PlainText; color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeOutcomeUnknown; text: root.textFor("native.unknownOutcome"); textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeActionCode !== ""; text: vless.nativeActionCode ? root.textFor("error." + vless.nativeActionCode) : ""; textFormat: Text.PlainText; color: vless.nativeActionCode === "dns_pair_required" ? root.foreground : root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.imports.busy; text: root.textFor("native.importBusy"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.imports.errorCode !== ""; text: vless.imports.errorCode ? root.nativeImportErrorText() : ""; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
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
            visible: (root.page === "main" && root.runtimePanelState === "") || root.page === "settings"
            opacity: root.runtimePanelState !== "" ? 0.45 : 1
            Layout.fillWidth: true
            spacing: Style.space(6)
            Button { id: nativeGlobal; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.nativeModeLabel("global"); foreground: root.nativeView.modeConfirmed && root.nativeView.mode === "global" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanAct && root.nativeView.mode !== "global"; onClicked: vless.requestNativeAction("mode", "", "global") }
            Button { id: nativeRule; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.nativeModeLabel("rule"); foreground: root.nativeView.modeConfirmed && root.nativeView.mode === "rule" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanAct && !!vless.nativeSnapshot && (root.nativeView.mode !== "rule" || vless.nativeSnapshot.routing.storedPreset === ""); onClicked: root.requestRoutingMode("rule") }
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
              text: !vless.nativeFactsCurrent || !vless.nativeSnapshot || !vless.nativeSnapshot.dns || vless.nativeSnapshot.dns.source === "unavailable" ? root.textFor("dns.unavailable")
                : vless.nativeSnapshot.dns.source === "custom" ? root.textFor("dns.custom")
                : vless.nativeSnapshot.desired.connected || vless.nativeSnapshot.lastKnownActual !== "disconnected"
                  ? root.textFor("dns.disconnect_first") : root.textFor("dns.next_connection")
              color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap
            }
            RowLayout {
              Layout.fillWidth: true
              spacing: Style.space(6)
              Button { id: nativeDnsDefault; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.textFor("dns.preset-default"); foreground: vless.nativeFactsCurrent && vless.nativeSnapshot && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.source === "bundled" && vless.nativeSnapshot.dns.preset === "preset-default" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanSaveDns && vless.nativeSnapshot && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.preset !== "preset-default"; onClicked: vless.requestNativeDns("preset-default") }
              Button { id: nativeDnsGoogle; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.textFor("dns.google"); foreground: vless.nativeFactsCurrent && vless.nativeSnapshot && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.source === "bundled" && vless.nativeSnapshot.dns.preset === "google" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanSaveDns && vless.nativeSnapshot && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.preset !== "google"; onClicked: vless.requestNativeDns("google") }
              Button { id: nativeDnsCloudflare; Layout.fillWidth: true; Layout.preferredWidth: 1; text: root.textFor("dns.cloudflare"); foreground: vless.nativeFactsCurrent && vless.nativeSnapshot && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.source === "bundled" && vless.nativeSnapshot.dns.preset === "cloudflare" ? Commons.Color.accent : root.foreground; focusable: true; bordered: true; enabled: vless.nativeCanSaveDns && vless.nativeSnapshot && vless.nativeSnapshot.dns && vless.nativeSnapshot.dns.preset !== "cloudflare"; onClicked: vless.requestNativeDns("cloudflare") }
            }
          }
          RecordedTrafficSettings {
            id: recordedTrafficSetting
            Layout.fillWidth: true
            visible: root.page === "settings"
            locale: root.uiLocale
            fontFamily: root.fontFamily
            foreground: root.foreground
            dim: root.dim
            urgent: root.urgent
            active: vless.nativeStatistics.eligible
            currentFact: vless.nativeStatistics.currentFact
            reading: vless.nativeStatistics.reading
            saving: vless.nativeStatistics.saving
            error: vless.nativeStatistics.error
            canCheck: vless.nativeStatistics.canCheck
            canSave: vless.nativeStatistics.canSave
            disconnectRequired: !!vless.nativeSnapshot && (vless.nativeSnapshot.desired.connected
              || vless.nativeSnapshot.lastKnownActual !== "disconnected")
            onCheckRequested: vless.nativeStatistics.read(true)
            onChangeRequested: function(action, target) { vless.nativeStatistics.requestChange(action, target) }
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
          SettingsActionRow { id: nativeProvidersRefresh; Layout.fillWidth: true; visible: root.page === "settings"; title: root.textFor("settings.remote_rules"); description: root.nativeProviderUpdateDescription(); actionText: root.textFor("common.refresh"); actionEnabled: vless.batch.canStart; onAction: vless.batch.start("providers") }
          SettingsActionRow { id: nativeSubscriptionsSetting; Layout.fillWidth: true; visible: root.page === "settings"; title: root.textFor("settings.subscriptions"); description: root.runtimePanelState !== "" ? root.runtimeDataUnavailableText() : root.localizedCount("provider", root.nativeCatalog.subscriptions.length); actionText: root.textFor("common.open"); onAction: root.openSubscriptions() }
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
          }
          Button {
            id: nativeConnectionChecks
            Layout.fillWidth: true
            visible: root.page === "main" && root.runtimePanelState === "" && root.nativeView.connected
            text: root.textFor(root.checksExpanded ? "native.checks.hide" : "native.checks.show")
            focusable: true
            bordered: true
            onClicked: root.checksExpanded = !root.checksExpanded
            onVisibleChanged: if (!visible && root) root.checksExpanded = false
            Keys.onPressed: function(event) { root.handlePanelControlKey(event) }
          }
          ColumnLayout {
            id: nativeConnectionTestSection
            visible: root.showMainConnectionTest && root.page === "main" && root.nativeView.connected
            Layout.fillWidth: true
            spacing: Style.space(8)
            PlainText { Layout.fillWidth: true; visible: root.showMainLatencySection && vless.nativeTrafficFresh; text: root.textFor("traffic.native_note"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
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
              Button { id: nativeTestButton; readonly property Item focusScrollItem: nativeConnectionTestSection; text: root.textFor(vless.nativeTestRunning ? "common.loading" : "native.test.action"); bordered: true; focusable: true; enabled: vless.nativeCanAct && !vless.nativeTestRunning; Keys.onPressed: function(event) { root.handlePanelControlKey(event) }; onClicked: vless.startNativeConnectionTest() }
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
            description: root.textFor(vless.nativeQuitFeedback || "native.quit.description")
            actionText: root.textFor(vless.nativeQuitting ? "native.quit.running" : "native.quit.action")
            actionEnabled: vless.nativeCanStop && !vless.nativeEditorRunning && !vless.imports.busy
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
            Button { id: nativeSubscriptionRefreshAll; visible: root.page === "subscriptions" && root.nativeCatalog.subscriptions.length > 0; text: root.textFor("native.subscriptions.update_all"); focusable: true; bordered: true; enabled: vless.batch.canStart && root.nativeCatalog.subscriptions.length > 0; onClicked: vless.batch.start("subscriptions") }
          }
          ColumnLayout {
            id: batchProgress
            readonly property var progress: vless.batch.progress
            Layout.fillWidth: true
            visible: progress !== null
            PlainText { Layout.fillWidth: true; text: batchProgress.progress ? root.textFor(batchProgress.progress.kind === "probe" ? "action.test" : "native.batch." + batchProgress.progress.kind) + " · " + root.textFor("native.batch." + batchProgress.progress.state) : ""; color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; text: batchProgress.progress ? root.textFor("native.batch.progress", batchProgress.progress) : ""; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body }
            PlainText { Layout.fillWidth: true; visible: batchProgress.progress !== null && batchProgress.progress.summary !== undefined; text: visible ? I18n.importSummary(batchProgress.progress.summary, root.uiLocale) : ""; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; visible: batchProgress.progress !== null && batchProgress.progress.reasons !== undefined; text: visible ? I18n.importReasons(batchProgress.progress.reasons, root.uiLocale, true) : ""; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            PlainText { Layout.fillWidth: true; visible: batchProgress.progress !== null && batchProgress.progress.errorKey !== ""; text: visible ? root.textFor(batchProgress.progress.errorKey) : ""; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
            Flow {
              Layout.fillWidth: true
              spacing: Style.space(8)
              Button { id: nativeBatchCheck; visible: batchProgress.progress !== null && batchProgress.progress.showCheck; text: root.textFor("native.batch.check"); focusable: true; bordered: true; enabled: batchProgress.progress !== null && batchProgress.progress.canCheck; onClicked: vless.batch.check() }
              Button { id: nativeBatchCancel; visible: batchProgress.progress !== null && batchProgress.progress.showCancel; text: root.textFor("common.cancel"); focusable: true; bordered: true; enabled: batchProgress.progress !== null && batchProgress.progress.canCancel; onClicked: vless.batch.cancel() }
              Button { id: nativeBatchDismiss; visible: batchProgress.progress !== null && batchProgress.progress.canDismiss; text: root.textFor("common.close"); focusable: true; bordered: true; onClicked: vless.batch.dismiss() }
              Button { id: nativeBatchAbandon; visible: batchProgress.progress !== null && batchProgress.progress.canAbandon; text: root.textFor("native.acceptState"); focusable: true; bordered: true; onClicked: vless.batch.abandon() }
            }
          }
          PlainText { Layout.fillWidth: true; visible: vless.nativeSubscriptionCode !== "" && !(root.page === "main" && vless.nativeSubscriptionCode === "saved" && vless.nativeSubscriptionStatusId !== ""); text: root.nativeSubscriptionResultText(); color: vless.nativeSubscriptionCode === "unknown" ? root.urgent : root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: root.nativeMetadataAction.indexOf("subscription-") === 0 && !(root.page === "main" && root.nativeMetadataTargetId !== ""); text: root.nativeMetadataText; textFormat: Text.PlainText; color: Commons.Color.accent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: root.page === "subscriptions" && root.nativeCatalog.subscriptions.length === 0; text: root.nativeEmptySubscriptionsText(); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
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
            Button { id: nativeSubscriptionTest; text: root.textFor("native.probe.test"); focusable: true; bordered: true; enabled: vless.batch.canStart && root.nativeSubscription !== null && root.nativeCatalog.profiles.some(function(p) { return p.subscriptionId === root.nativeSubscriptionId && !p.missing && !p.compatibilityIssue }); onClicked: vless.batch.start("probe", root.nativeSubscriptionId) }
            Button { id: nativeSubscriptionSort; text: root.textFor("native.probe.sort") + (root.subscriptionSortMode(root.nativeSubscriptionId) === "pingDesc" ? " ↓" : " ↑"); focusable: true; bordered: true; enabled: root.nativeCatalog.profiles.some(function(p) { return p.subscriptionId === root.nativeSubscriptionId && vless.batch.probeResult(p.id) !== null }); onClicked: root.sortNativeProbeResults() }
            Button { id: nativeSubscriptionRefresh; text: root.textFor("common.refresh"); focusable: true; bordered: true; enabled: vless.batch.canStart && root.nativeSubscription !== null; onClicked: vless.batch.start("subscriptions", root.nativeSubscriptionId) }
            Button { id: nativeSubscriptionUsage; text: root.textFor("usage.check"); focusable: true; bordered: true; enabled: vless.nativeSubscriptionUsageEligible && !vless.nativeSubscriptionUsageBusy && root.nativeSubscription !== null; opacity: enabled ? 1 : 0.45; onClicked: root.openNativeUsage() }
            Button { id: nativeSubscriptionEdit; text: root.textFor("common.edit"); focusable: true; bordered: true; enabled: vless.nativeCanAct && root.nativeSubscription !== null && !vless.nativeSubscriptionLoading && !vless.nativeSubscriptionDraft; onClicked: root.editSubscription(root.nativeSubscription) }
            Button { id: nativeSubscriptionDelete; text: root.textFor("common.delete"); focusable: true; bordered: true; enabled: vless.nativeCanAct && root.nativeSubscription !== null; onClicked: root.requestNativeSubscriptionDelete(root.nativeSubscription) }
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "subscription" && root.nativeSubscription !== null; text: root.textFor("native.probe.scope"); color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          RowLayout {
            visible: root.page === "main" && root.runtimePanelState === ""
            Layout.fillWidth: true
            spacing: Style.space(6)
            PlainText { Layout.fillWidth: true; Layout.alignment: Qt.AlignVCenter; text: root.textFor("profiles.title"); color: root.foreground; font.family: root.fontFamily; font.pixelSize: Style.font.body }
            OmaNavigationButton { id: nativeSubscriptionsButton; iconText: "󰒍"; tooltipText: root.textFor("settings.subscriptions"); focusable: true; Layout.alignment: Qt.AlignVCenter; onClicked: root.openSubscriptions() }
            OmaNavigationButton { id: nativeImportEntry; iconText: "+"; tooltipText: root.textFor("import.entry.title"); focusable: true; Layout.alignment: Qt.AlignVCenter; enabled: vless.imports.canStart; onClicked: importEntryPrompt.open() }
            OmaNavigationButton { id: nativeImportClipboard; iconText: "󰅍"; tooltipText: root.textFor("native.importClipboard"); focusable: true; Layout.alignment: Qt.AlignVCenter; enabled: vless.imports.canStart; onClicked: vless.imports.paste() }
            OmaNavigationButton { id: nativeImportFile; iconText: "󰉓"; tooltipText: root.textFor("native.importFile"); focusable: true; Layout.alignment: Qt.AlignVCenter; enabled: vless.imports.canStart; onClicked: { root.close(); vless.imports.openFile() } }
          }
          PlainText { Layout.fillWidth: true; visible: root.page === "main" && root.nativeMetadataAction.indexOf("profile-") === 0; text: root.nativeMetadataText; textFormat: Text.PlainText; color: Commons.Color.accent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: (root.page === "main" || root.page === "subscription") && vless.nativeMetadataErrorCode !== "" && vless.nativeMetadataErrorAction.indexOf("profile-") === 0; text: vless.nativeMetadataErrorCode ? root.textFor("error." + vless.nativeMetadataErrorCode) : ""; textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeEditorCode !== ""; text: vless.nativeEditorCode ? root.textFor("native.editor." + vless.nativeEditorCode) : ""; textFormat: Text.PlainText; color: root.urgent; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          PlainText { Layout.fillWidth: true; visible: vless.nativeEditorHasDraft; text: root.textFor("native.editor.privateDraft"); textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.body; wrapMode: Text.Wrap }
          Flow {
            visible: vless.nativeEditorHasDraft
            Layout.fillWidth: true
            spacing: Style.space(6)
            Button { id: nativeEditorReopen; visible: vless.nativeEditorHasDraft; text: root.textFor("native.editor.reopen"); focusable: true; bordered: true; enabled: !vless.nativeEditorRunning && !vless.nativePending; onClicked: { if (vless.reopenNativeEditor()) root.close() } }
            Button { id: nativeEditorDiscard; visible: vless.nativeEditorHasDraft; text: root.textFor("native.editor.discard"); focusable: true; bordered: true; enabled: !vless.nativeEditorRunning && !vless.nativePending && !vless.nativeActionRunning; onClicked: vless.discardNativeEditor() }
          }
          Button { id: nativeReconcile; visible: vless.nativeOutcomeUnknown && (!vless.nativeStopAttempt || vless.nativeStopAttempt.state === "accepted"); text: root.textFor("native.reconcile"); focusable: true; bordered: true; enabled: !vless.nativeActionRunning; onClicked: vless.reconcileNativeAction() }
          Button { id: nativeAcceptState; visible: vless.nativeOutcomeUnknown; text: root.textFor("native.acceptState"); focusable: true; bordered: true; enabled: vless.nativeFactsCurrent && !vless.nativeActionRunning; onClicked: vless.acceptRefreshedNativeState() }
          BorderSurface {
            id: nativeProfilesFrame
            Layout.fillWidth: true
            visible: (root.page === "main" && root.runtimePanelState === "") || root.page === "subscription"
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
                      enabled: !nativeRow.isProfile && vless.batch.canStart
                      onClicked: if (enabled) vless.batch.start("subscriptions", nativeRow.modelData.subscription.id)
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
                  PlainText { Layout.fillWidth: true; visible: nativeRow.isProfile && vless.batch.probeResult(nativeRow.profile.id) !== null; text: nativeRow.isProfile ? root.nativeProbeLabel(nativeRow.profile.id) : ""; textFormat: Text.PlainText; color: root.dim; font.family: root.fontFamily; font.pixelSize: Style.font.caption; wrapMode: Text.Wrap }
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
        visible: root.runtimePanelState === "" && !root.bootstrapRequired && (root.page === "main" || root.page === "subscription")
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
            OmaNavigationButton { id: rowPin; iconText: root.nativeActionProfile && root.nativeActionProfile.favorite ? "󰓎" : "󰓒"; tooltipText: root.textFor(root.nativeActionProfile && root.nativeActionProfile.favorite ? "native.unpin" : "native.pin"); focusable: true; enabled: nativeProfileActions.canAct; onClicked: vless.requestNativeProfileAction("profile-favorite", nativeProfileActions.record.uuid, !nativeProfileActions.record.favorite) }
            OmaNavigationButton { id: rowRename; iconText: "󰑕"; tooltipText: root.textFor("common.rename"); focusable: true; enabled: !!vless.nativeLocalProfile(nativeProfileActions.record); onClicked: root.requestRename(nativeProfileActions.record) }
            OmaNavigationButton { id: rowEdit; iconText: "󰏫"; tooltipText: root.textFor("native.editor.open"); focusable: true; enabled: !!vless.nativeLocalProfile(nativeProfileActions.record) && !vless.nativeEditorHasDraft && !vless.nativeEditorRunning; onClicked: { if (root.handOffToEditor(nativeProfileActions.record)) root.close() } }
            OmaNavigationButton { id: rowQr; readonly property string refusal: vless.nativeQrRefusal(nativeProfileActions.record); iconText: "󰐲"; tooltipText: root.textFor(refusal === "native.main.qr_native_unavailable" ? refusal : "native.main.qr"); focusable: true; enabled: refusal === ""; onClicked: root.nativeQrRefusalCode = vless.showNativeQr(nativeProfileActions.record) }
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
        visible: root.runtimePanelState === "" && !root.bootstrapRequired && root.page === "main"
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
        loading: vless.advancedDiagnosticsLoading
        errorCode: vless.advancedDiagnosticsErrorCode
        loadedRules: vless.loadedRules
        loadedRuleTotal: vless.loadedRuleTotal
        loadedRulesTruncated: vless.loadedRulesTruncated
        loadedRuleProviders: vless.loadedRuleProviders
        loadedRuleProviderTotal: vless.loadedRuleProviderTotal
        loadedRuleProvidersTruncated: vless.loadedRuleProvidersTruncated
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        locale: root.uiLocale
        onBackRequested: root.closeAdvancedDiagnostics()
        onRefreshRequested: vless.refreshNativeDiagnostics()
      }

      OnboardingWizard {
        id: onboardingWizard
        anchors.fill: parent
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
          : vless.imports.errorCode !== "" ? root.nativeImportErrorText() : ""
        presets: vless.routingPresets
        profiles: root.nativeCatalog.profiles
        routingPreset: vless.nativeSnapshot ? vless.nativeSnapshot.routing.storedPreset : ""
        busy: vless.nativeActionRunning || vless.imports.busy || vless.nativeCoreSetupBusy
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
        onPasteRequested: vless.imports.paste()
        onFileRequested: vless.imports.openFile()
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
          || vless.nativeOutcomeUnknown || vless.nativeQuitting || vless.imports.busy
          || vless.batch.blocksRemoval
          || vless.nativeEditorRunning || vless.nativeFileExportProcess !== null
          || vless.nativeQrExportProcess !== null
        setupBusy: setupPage.busy
        setupTerminalOpened: setupPage.terminalOpened
        onCanceled: root.closeRemoval()
        onTerminalRequested: root.close()
        onRecheckRequested: { setupPage.check(); vless.refresh() }
      }



      RoutingToolsPrompt {
        id: routingToolsPrompt
        anchors.fill: parent
        rules: vless.customRules
        result: vless.routeCheckResult
        loading: vless.routingToolsLoading || vless.routeChecking
        busy: vless.routingToolsLoading || vless.routeChecking || !vless.nativeCanAct
        refreshAvailable: false
        rulesUpdatedLabel: root.textFor("settings.rules_automatic")
        statusText: vless.nativeRoutingBusy ? root.textFor("native.pending") : ""
        errorText: vless.nativeRoutingErrorCode !== "" ? root.textFor(vless.nativeRoutingErrorCode) : ""
        foreground: root.foreground
        dim: root.dim
        urgent: root.urgent
        fontFamily: root.fontFamily
        locale: root.uiLocale
        onAddRule: function(kind, action, value) {
          if (!vless.addCustomRule(kind, action, value)) return
          var operationId = vless.nativePending.operationId
          routingToolsPrompt.trackRule(operationId, kind, action, value)
        }
        onDeleteRule: function(rule) { vless.deleteCustomRule(rule) }
        onCheckRoute: function(value) { vless.checkRoute(value) }
        onRefreshRules: vless.batch.start("providers")
        onCanceled: root.closeRoutingTools()
      }

      RoutingPresetPrompt {
        id: routingPresetPrompt
        anchors.fill: parent
        presets: vless.routingPresets
        accepted: selectedPreset !== "" && vless.nativeCanAct && !vless.nativeOutcomeUnknown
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
        available: vless.imports.canStart
        onSubmitted: function(value) {
          if (vless.imports.previewText(value)) dismiss()
        }
        onCanceled: { dismiss(); keyCatcher.forceActiveFocus() }
      }

      BundleImportPrompt {
        id: bundleImportPrompt
        anchors.fill: parent
        locale: root.uiLocale
        counts: vless.imports.bundle
        available: vless.imports.canStart
        errorText: vless.imports.errorCode !== "" ? root.nativeImportErrorText() : ""
        onConfirmed: { if (vless.imports.confirmBundle()) { dismiss(); keyCatcher.forceActiveFocus() } }
        onCanceled: root.cancelImport()
      }

      // Backend-parsed, redacted profile preview shared by file and clipboard
      // import. Subscription results route to the masked prompt below.
      ImportPreviewPrompt {
        id: importDialog
        anchors.fill: parent
        title: root.importSourceLabel
        preview: vless.imports.profile
        hint: root.importHintText
        accepted: root.importAccepted
        locale: root.uiLocale
        confirmLabel: root.textFor("common.import")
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
        loading: vless.nativeActionRunning
        error: root.nativeSubscriptionStale || (vless.nativeSubscriptionCode !== "" && vless.nativeSubscriptionCode !== "saved")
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
          dismiss()
          keyCatcher.forceActiveFocus()
        }
      }

      // One pencil, two targets: the chooser splits "edit" into the config
      // text (zenity round-trip) and the display name (rename prompt).
      // Keyboard users never see it — e and n go straight to either.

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
          if (profile) vless.requestNativeProfileAction("profile-delete", profile.uuid, null)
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
          if (subscription) vless.requestNativeSubscriptionAction("subscription-delete", subscription.id, "", "", subscription)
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

  component SettingsActionRow: BorderSurface {
    id: settingRow

    property string title: ""
    property string description: ""
    property string actionText: ""
    property bool actionEnabled: true
    property bool actionVisible: true
    readonly property Item focusTarget: actionButton
    signal action()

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

}
