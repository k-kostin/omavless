// SPDX-License-Identifier: MIT
// Presentation of validated native metadata. No mutation or lifecycle ownership.
function sameCatalogRows(a, b) {
  if (a === b) return true
  if (a.length !== b.length) return false
  for (var i = 0; i < a.length; i++) {
    if (a[i] === b[i]) continue
    var keys = Object.keys(a[i])
    if (keys.length !== Object.keys(b[i]).length) return false
    for (var j = 0; j < keys.length; j++) {
      var key = keys[j]
      if (!Object.prototype.hasOwnProperty.call(b[i], key) || a[i][key] !== b[i][key]) return false
    }
  }
  return true
}

function catalog(snapshot, previous) {
  var profiles = snapshot ? snapshot.profiles : []
  var subscriptions = snapshot ? snapshot.subscriptions : []
  if (profiles.length > 256) profiles = profiles.slice(0, 256)
  if (subscriptions.length > 64) subscriptions = subscriptions.slice(0, 64)
  if (previous && sameCatalogRows(profiles, previous.profiles)
      && sameCatalogRows(subscriptions, previous.subscriptions)) return previous
  return {profiles:profiles, subscriptions:subscriptions}
}

function project(snapshot, observation, failed, pending, outcomeUnknown) {
  var result = {state:"unavailable", connected:false, activeId:"", mode:"rule",
    modeConfirmed:false, lastProfileId:""}
  if (!snapshot) return result
  result.lastProfileId = snapshot.lastProfileId
  result.mode = snapshot.desired.mode
  if (failed || !observation || observation.availability !== "observed"
      || observation.instanceId !== snapshot.instanceId
      || observation.revision !== snapshot.revision
      || observation.lastKnownActual !== snapshot.lastKnownActual
      || observation.desired.generation !== snapshot.desired.generation
      || observation.desired.connected !== snapshot.desired.connected
      || observation.desired.mode !== snapshot.desired.mode) return result
  var facts = observation.facts
  if (!facts) return result
  // The visible inventory stays truthful: only the explicitly attributed
  // disposable no-TUN child is separate from the one requested tunnel core.
  var auxiliary = facts.ownedAuxiliaryMihomoCount === undefined ? 0 : facts.ownedAuxiliaryMihomoCount
  if ([0, 1].indexOf(auxiliary) < 0 || auxiliary > facts.visibleMihomoCount) return result
  var tunnelCores = facts.visibleMihomoCount - auxiliary
  // New runtimes retain whole-host facts but scope lifecycle to configured
  // device names. Old runtime responses keep their conservative total check.
  var tunnelCount = facts.managedTunCount === undefined ? facts.visibleTunCount : facts.managedTunCount
  if (typeof tunnelCount !== "number" || !isFinite(tunnelCount)
      || Math.floor(tunnelCount) !== tunnelCount || tunnelCount < 0
      || tunnelCount > facts.visibleTunCount) return result
  result.state = snapshot.lastKnownActual
  if (result.state === "connected") {
    result.connected = snapshot.desired.connected && facts.ownedCoreRunning
      && facts.desiredProfileMatchesOwned && facts.ownedControllerConfigVerified
      && tunnelCores === 1 && tunnelCount === 1
    if (result.connected) result.activeId = snapshot.desired.profileId
    else result.state = "unavailable"
  } else if (result.state === "disconnected"
      && (snapshot.desired.connected || facts.ownedCoreRunning
          || tunnelCores !== 0 || tunnelCount !== 0)) {
    result.state = "unavailable"
  }
  // Desired mode remains available for an explicit future action, but must not
  // look applied during a mutation, recovery, stale read or unknown outcome.
  // Confirmation is local ownership/configuration evidence, NOT DNS/route or
  // internet verification; disconnected confirmation is a saved preference.
  result.modeConfirmed = !pending && outcomeUnknown !== true
    && ((result.state === "connected" && result.connected) || result.state === "disconnected")
  return result
}

// Selection belongs to the editor/cursor, never to connection identity.
function activeProfile(view, profiles) {
  if (!view || !view.connected || view.state !== "connected" || !view.activeId) return null
  return profiles.find(function(profile) { return profile.id === view.activeId }) || null
}

// Update a Qt ListModel by unique record key. Replacing the list recreates its
// delegates, including the focused control.
function reconcileRows(model, rows, keyFor) {
  var keys = rows.map(keyFor)
  var retained = Object.create(null)
  keys.forEach(function(key) { retained[key] = true })

  var previous = Object.create(null)
  var stale = []
  // Fenwick tree of unplaced old rows. Their relative order never changes;
  // the tree counts how many still precede a retained row in that suffix.
  var remaining = [0]
  for (var old = 0; old < model.count; old++) {
    var record = model.get(old)
    if (!retained[record.rowKey]) {
      stale.push(old)
      continue
    }
    var position = remaining.length
    previous[record.rowKey] = {position:position, value:record.rowJson}
    remaining.push(position & -position)
  }
  for (var removed = stale.length - 1; removed >= 0; removed--) model.remove(stale[removed])

  for (var i = 0; i < rows.length; i++) {
    var key = keys[i]
    var value = JSON.stringify(rows[i])
    var known = previous[key]
    if (!known) {
      model.insert(i, {rowKey:key, rowJson:value})
      continue
    }
    var earlier = 0
    for (var prefix = known.position - 1; prefix > 0; prefix -= prefix & -prefix) earlier += remaining[prefix]
    if (earlier > 0) model.move(i + earlier, i, 1)
    if (known.value !== value) model.setProperty(i, "rowJson", value)
    for (var index = known.position; index < remaining.length; index += index & -index) remaining[index]--
  }
}

function promptTab(event, controls, scroll, nestedScroll) {
  if (event.key !== Qt.Key_Tab && event.key !== Qt.Key_Backtab) return
  event.accepted = true
  var targets = controls.filter(function(item) { return item && item.visible && item.enabled })
  if (targets.length === 0) return
  var backward = event.key === Qt.Key_Backtab || (event.modifiers & Qt.ShiftModifier)
  var index = targets.findIndex(function(item) { return item.activeFocus })
  var next = index < 0 ? (backward ? targets.length - 1 : 0)
    : (index + (backward ? -1 : 1) + targets.length) % targets.length
  var target = targets[next]
  target.forceActiveFocus(backward ? Qt.BacktabFocusReason : Qt.TabFocusReason)
  if (nestedScroll) revealPromptControl(nestedScroll, target)
  revealPromptControl(scroll, target)
}

function revealPromptControl(scroll, target) {
  var ancestor = target.parent
  while (ancestor && ancestor !== scroll.contentItem) ancestor = ancestor.parent
  if (!ancestor) return
  var top = target.mapToItem(scroll.contentItem, 0, 0).y
  var bottom = top + target.height
  var maximum = Math.max(0, scroll.contentHeight - scroll.height)
  if (top < scroll.contentY) scroll.contentY = Math.max(0, top)
  else if (bottom > scroll.contentY + scroll.height)
    scroll.contentY = Math.min(maximum, bottom - scroll.height)
}

// Options come from the current list scope BEFORE search/filtering. Never
// advertise a protocol merely because the application supports importing it.
function availableProtocols(profiles) {
  var present = (profiles || []).slice(0,256).map(function(p) { return p.protocol })
  return ["vless", "trojan", "hysteria2", "tuic", "wireguard", "amneziawg"].filter(function(protocol) {
    return present.indexOf(protocol) >= 0
  })
}

function filtered(profiles, query, protocol) {
  var needle = typeof query === "string" ? query.slice(0,128).toLowerCase() : ""
  return (profiles || []).slice(0,256).filter(function(p) {
    return (!protocol || p.protocol === protocol)
      && p.name.toLowerCase().indexOf(needle) !== -1
  }).sort(function(a,b) {
    return Number(b.favorite) - Number(a.favorite)
  })
}

// Input is already filtered and ordered. Keep that order within each group.
function groupRows(profiles, subscriptions, expandedById, filtering) {
  var rows = []
  var groups = Object.create(null)
  function append(profile) { rows.push({kind:"profile", profile:profile}) }
  profiles.forEach(function(profile) {
    var id = profile.subscriptionId
    if (id === "") return append(profile)
    if (!groups[id]) groups[id] = []
    groups[id].push(profile)
  })
  subscriptions.forEach(function(subscription) {
    var children = groups[subscription.id] || []
    if (filtering && children.length === 0) return
    var expanded = filtering || expandedById[subscription.id] === true
    rows.push({kind:"subscription", subscription:subscription, expanded:expanded, count:children.length})
    if (expanded) children.forEach(append)
  })
  return rows
}

// Public shell IPC reads only already-parsed UI caches. Never start a helper,
// copy private rows/identifiers, or turn a cached observation into live proof.
function ipc(snapshot, observation, failed, pending, outcomeUnknown) {
  function count(value, maximum) {
    return typeof value === "number" && isFinite(value) && Math.floor(value) === value
      && value >= 0 && value <= maximum
  }
  var modes = ["rule", "global", "direct"]
  var states = ["disconnected", "starting", "connected", "reconnecting", "stopping", "failed", "manualRecoveryRequired"]
  var metadata = !!(snapshot && !failed && snapshot.desired
    && typeof snapshot.desired.connected === "boolean"
    && modes.indexOf(snapshot.desired.mode) >= 0
    && states.indexOf(snapshot.lastKnownActual) >= 0
    && Array.isArray(snapshot.profiles) && snapshot.profiles.length <= 256
    && Array.isArray(snapshot.subscriptions) && snapshot.subscriptions.length <= 64)
  var busy = pending !== null && pending !== undefined && pending !== false
  var unknown = outcomeUnknown === true
  var coherent = !!(metadata && observation && observation.desired
    && observation.availability === "observed"
    && observation.instanceId === snapshot.instanceId
    && observation.revision === snapshot.revision
    && observation.lastKnownActual === snapshot.lastKnownActual
    && observation.desired.generation === snapshot.desired.generation
    && observation.desired.connected === snapshot.desired.connected
    && observation.desired.mode === snapshot.desired.mode)
  var facts = coherent ? observation.facts : null
  var auxiliary = facts && facts.ownedAuxiliaryMihomoCount !== undefined ? facts.ownedAuxiliaryMihomoCount : 0
  var observed = !!(facts && !busy && !unknown
    && typeof facts.ownedCoreRunning === "boolean"
    && typeof facts.desiredProfileMatchesOwned === "boolean"
    && typeof facts.ownedControllerConfigVerified === "boolean"
    && count(facts.visibleMihomoCount, 64) && count(facts.visibleTunCount, 8)
    && count(auxiliary, 1) && auxiliary <= facts.visibleMihomoCount)
  var state = "unavailable"
  if (observed) {
    try { state = project(snapshot, observation, false).state } catch (_) { observed = false }
    if (states.indexOf(state) < 0) state = "unavailable"
  }
  var manual = metadata && snapshot.lastKnownActual === "manualRecoveryRequired"
  if (manual) state = "manualRecoveryRequired"
  else if (unknown) state = "outcomeUnknown"
  else if (busy) state = "pending"
  var mode = metadata ? snapshot.desired.mode : "unavailable"
  var d = {schemaVersion:1, scope:"cached_native_ipc", metadataAvailable:metadata,
    observationAvailable:observed, state:state, desiredMode:mode,
    desiredState:metadata ? snapshot.desired.connected ? "connected" : "disconnected" : "unavailable",
    pending:busy, outcomeUnknown:unknown, manualRecoveryRequired:manual,
    profiles:metadata ? snapshot.profiles.length : null,
    subscriptions:metadata ? snapshot.subscriptions.length : null,
    visibleMihomoCount:observed ? facts.visibleMihomoCount : null,
    ownedAuxiliaryMihomoCount:observed ? auxiliary : null,
    visibleTunCount:observed ? facts.visibleTunCount : null,
    ownedCoreRunning:observed ? facts.ownedCoreRunning : null,
    controllerConfigVerified:observed ? facts.ownedControllerConfigVerified : null,
    liveHealthVerified:false, routesVerified:false, dnsVerified:false, internetVerified:false}
  var labels = {disconnected:"disconnected", starting:"starting", connected:"connected",
    reconnecting:"reconnecting", stopping:"stopping", failed:"failed",
    manualRecoveryRequired:"manual recovery required", outcomeUnknown:"action outcome unknown",
    pending:"action pending", unavailable:"unavailable"}
  var modeLabels = {rule:"Routing", global:"Full VPN", direct:"Direct", unavailable:"unavailable"}
  return {status:"VPN cached state: " + labels[state] + " (not live health verification)",
    routing:"Cached desired mode: " + modeLabels[mode] + "; effective routes not verified",
    details:(observed ? "Cached local observation: Mihomo " + d.visibleMihomoCount
      + " (auxiliary " + d.ownedAuxiliaryMihomoCount + "), TUN " + d.visibleTunCount
      : "Cached local observation unavailable") + "; DNS and internet not verified",
    diagnostics:d}
}
