// SPDX-License-Identifier: MIT
// Copyright (c) 2026 OmaVLESS contributors

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "I18n.js" as I18n
import "NativePresentation.js" as NativePresentation

// Inline draft. Only Save enables a future connection. Turning it off is immediate.
FocusScope {
  id: prompt

  property var profiles: []
  property string lastProfileId: ""
  property var startup: ({ enabled: false, target: "last", profileId: "", mode: "rule" })
  property bool routingAvailable: false
  property bool coreReady: false
  property string applicationStartup: "not_checked"
  property bool busy: false
  property color foreground: Commons.Color.foreground
  property color dim: Qt.darker(foreground, 1.55)
  property color urgent: Commons.Color.urgent
  property string fontFamily: Style.font.family
  property string locale: "en"

  function textFor(key, values) {
    return I18n.translate(key, locale, values || {})
  }

  // Button and tooltip labels come from shared Omarchy controls whose text
  // format may be AutoText. Keep imported profile metadata inert at the sink.
  function safeTooltip(value) {
    return String(value === undefined || value === null ? "" : value)
      .replace(/[\u0000-\u001f\u007f]/g, " ").replace(/\s+/g, " ").trim()
      .substring(0, 80)
      .replace(/&/g, "＆").replace(/</g, "‹").replace(/>/g, "›")
  }

  property bool enabledChoice: false
  property string targetChoice: "last"
  property string profileChoice: ""
  property string modeChoice: "rule"
  readonly property bool targetAvailable: profiles.some(function(profile) {
    return profile.uuid === (prompt.targetChoice === "last" ? prompt.lastProfileId : prompt.profileChoice)
  })
  readonly property bool valid: !enabledChoice || (coreReady && profiles.length > 0
    && targetAvailable
    && (modeChoice !== "rule" || routingAvailable))

  signal confirmed(bool enabled, string target, string profileId, string mode)
  signal canceled()
  signal setupRequested()

  property string summary: ""
  readonly property Item focusTarget: autoConnect
  implicitHeight: body.implicitHeight
  function toggle() {
    if (busy) return
    if (startup.enabled) {
      confirmed(false, startup.target, startup.profileId || "", startup.mode)
    } else if (enabledChoice) {
      dismiss()
    } else openWith(startup)
  }

  function openWith(value) {
    var source = value || ({})
    enabledChoice = true
    targetChoice = source.target === "profile" ? "profile" : "last"
    profileChoice = String(source.profileId || "")
    modeChoice = source.mode === "global" ? "global" : "rule"
    if (!routingAvailable) modeChoice = "global"
  }

  function dismiss() { enabledChoice = false }

  ListModel { id: profileModel }
  onProfilesChanged: {
    var rows = profiles.map(function(profile) { return {uuid:profile.uuid, name:profile.name} })
    NativePresentation.reconcileRows(profileModel, rows, function(row) { return row.uuid })
  }

  function focusTargets() {
    var targets = [autoConnect, configure]
    if (!enabledChoice) return targets
    targets = targets.concat(serverChoice.focusTargets)
    for (var i = 0; i < profileChoices.count; i++) targets.push(profileChoices.itemAt(i))
    return targets.concat(modeChoiceRow.focusTargets, [setupButton, cancelButton, saveButton])
  }

  Keys.onEscapePressed: function(event) {
    event.accepted = enabledChoice
    if (enabledChoice) canceled()
  }
  Column {
    id: body
    width: parent.width
    spacing: Style.space(10)
    RowLayout {
      width: parent.width
      PlainText {
        Layout.fillWidth: true
        text: prompt.textFor("native.startup.vpn_title")
        color: prompt.foreground
        font.family: prompt.fontFamily
        font.pixelSize: Style.font.body
        wrapMode: Text.Wrap
      }
      Button {
        id: configure
        visible: prompt.startup.enabled === true && !prompt.enabledChoice
        text: prompt.textFor("common.configure")
        focusable: true
        enabled: !prompt.busy
        onClicked: prompt.openWith(prompt.startup)
      }
      ToggleSwitch {
        id: autoConnect
        activeFocusOnTab: enabled
        checked: prompt.enabledChoice || prompt.startup.enabled === true
        enabled: !prompt.busy
        opacity: enabled ? 1 : 0.45
        width: trackWidth + Style.space(12)
        Layout.preferredWidth: trackWidth + Style.space(12)
        Layout.preferredHeight: Style.space(32)
        foreground: prompt.foreground
        hasCursor: activeFocus
        onToggled: prompt.toggle()
        Keys.onReturnPressed: prompt.toggle()
        Keys.onSpacePressed: prompt.toggle()
      }
    }
    PlainText {
      width: parent.width
      text: prompt.enabledChoice ? prompt.textFor("native.startup.prompt_help")
        : prompt.summary + (prompt.busy ? " · " + prompt.textFor("native.startup.scope") : "")
      color: prompt.dim
      font.family: prompt.fontFamily
      font.pixelSize: Style.font.caption
      wrapMode: Text.Wrap
    }
    PlainText {
      visible: prompt.enabledChoice && prompt.applicationStartup !== "on"
      width: parent.width
      text: prompt.textFor(prompt.applicationStartup === "off"
        ? "native.startup.app_required_off" : "native.startup.app_required_check")
      textFormat: Text.PlainText
      color: prompt.applicationStartup === "off" ? prompt.urgent : prompt.dim
      font.family: prompt.fontFamily
      font.pixelSize: Style.font.caption
      wrapMode: Text.WordWrap
    }

    Column {
      width: parent.width
      spacing: Style.space(9)
      visible: prompt.enabledChoice

      ChoiceRow {
        id: serverChoice
        label: prompt.textFor("startup_prompt.server")
        leftText: prompt.textFor("startup.last_used")
        rightText: prompt.textFor("common.choose")
        rightSelected: prompt.targetChoice === "profile"
        onLeftChosen: prompt.targetChoice = "last"
        onRightChosen: prompt.targetChoice = "profile"
      }

      BorderSurface {
        visible: prompt.targetChoice === "profile"
        width: parent.width
        height: Math.min(Style.space(190), Math.max(Style.space(52), profileList.contentHeight))
        color: "transparent"
        borderSpec: Border.flat(Util.alpha(prompt.foreground, 0.28), Style.normalBorderWidth)
        radius: Style.cornerRadius

        Flickable {
          id: profileList
          anchors.fill: parent
          anchors.margins: Style.space(5)
          contentWidth: width
          contentHeight: profileColumn.implicitHeight
          clip: true
          boundsBehavior: Flickable.StopAtBounds
          interactive: contentHeight > height
          ScrollBar.vertical: OmaScrollBar { policy: ScrollBar.AsNeeded }

          Column {
            id: profileColumn
            width: Math.max(0, parent.width - Style.space(16))
            spacing: Style.space(3)
            Repeater {
              id: profileChoices
              model: profileModel
              Button {
                required property string rowJson
                readonly property var modelData: JSON.parse(rowJson)
                onActiveFocusChanged: if (activeFocus) NativePresentation.revealPromptControl(profileList, this)
                focusable: true
                Keys.forwardTo: [prompt]
                width: profileColumn.width
                text: prompt.safeTooltip(modelData.name)
                tooltipText: prompt.safeTooltip(modelData.name)
                bordered: prompt.profileChoice === modelData.uuid
                foreground: prompt.profileChoice === modelData.uuid ? Commons.Color.accent : prompt.foreground
                fontFamily: prompt.fontFamily
                onClicked: prompt.profileChoice = modelData.uuid
              }
            }
          }
        }
      }

      PlainText {
        visible: !prompt.targetAvailable
        width: parent.width
        text: prompt.textFor(prompt.profiles.length ? "startup_prompt.choose_profile" : "startup_prompt.profile_required")
        color: prompt.urgent
        font.family: prompt.fontFamily
        font.pixelSize: Style.font.caption
        wrapMode: Text.WordWrap
      }

      ChoiceRow {
        id: modeChoiceRow
        label: prompt.textFor("startup_prompt.mode")
        leftText: prompt.textFor("mode.full_vpn")
        rightText: prompt.textFor("mode.routing")
        rightSelected: prompt.modeChoice === "rule"
        onLeftChosen: prompt.modeChoice = "global"
        onRightChosen: prompt.modeChoice = "rule"
      }

      PlainText {
        visible: prompt.modeChoice === "rule" && !prompt.routingAvailable
        width: parent.width
        text: prompt.textFor("startup_prompt.routing_required")
        color: prompt.urgent
        font.family: prompt.fontFamily
        font.pixelSize: Style.font.caption
        wrapMode: Text.WordWrap
      }

      Button {
        id: setupButton
        visible: !prompt.coreReady
        focusable: true
        Keys.forwardTo: [prompt]
        text: prompt.textFor("startup_prompt.open_mihomo_setup")
        bordered: true
        foreground: prompt.foreground
        fontFamily: prompt.fontFamily
        onClicked: prompt.setupRequested()
      }
    }

    Item {
      width: parent.width
      visible: prompt.enabledChoice
      implicitHeight: actions.implicitHeight
      Row {
        id: actions
        anchors.right: parent.right
        spacing: Style.space(8)
        Button {
          id: cancelButton
          text: prompt.textFor("common.cancel")
          focusable: true
          Keys.forwardTo: [prompt]
          bordered: true
          foreground: prompt.foreground
          fontFamily: prompt.fontFamily
          onClicked: prompt.canceled()
        }
        Button {
          id: saveButton
          text: prompt.textFor("common.save")
          focusable: true
          Keys.forwardTo: [prompt]
          bordered: true
          enabled: prompt.valid && !prompt.busy
          foreground: enabled ? prompt.foreground : prompt.dim
          fontFamily: prompt.fontFamily
          onClicked: prompt.confirmed(
            prompt.enabledChoice, prompt.targetChoice,
            prompt.profileChoice, prompt.modeChoice
          )
        }
      }
    }
  }

  component ChoiceRow: Item {
    id: choiceRow
    property string label: ""
    property string leftText: ""
    property string rightText: ""
    property bool rightSelected: false
    readonly property Item firstControl: leftChoice
    readonly property var focusTargets: [leftChoice, rightChoice]
    readonly property real gap: Style.space(8)
    readonly property bool stacked: choiceLabel.implicitWidth + gap + choices.naturalWidth > width
    signal leftChosen()
    signal rightChosen()
    width: body.width
    implicitHeight: stacked ? choiceLabel.implicitHeight + gap + choices.implicitHeight
      : Math.max(choiceLabel.implicitHeight, choices.implicitHeight)

    PlainText {
      id: choiceLabel
      anchors.left: parent.left
      y: choiceRow.stacked ? 0 : (parent.height - height) / 2
      width: choiceRow.stacked ? parent.width : Math.max(0, parent.width - choices.width - choiceRow.gap)
      text: choiceRow.label
      color: prompt.foreground
      font.family: prompt.fontFamily
      font.pixelSize: Style.font.bodySmall
      wrapMode: Text.WordWrap
    }
    Flow {
      id: choices
      readonly property real naturalWidth: leftChoice.implicitWidth + spacing + rightChoice.implicitWidth
      anchors.right: parent.right
      y: choiceRow.stacked ? choiceLabel.implicitHeight + choiceRow.gap : (parent.height - height) / 2
      width: Math.min(parent.width, naturalWidth)
      spacing: Style.space(5)
      Button {
        id: leftChoice
        width: Math.min(choices.width, implicitWidth)
        text: choiceRow.leftText
        focusable: true
        Keys.forwardTo: [prompt]
        bordered: !choiceRow.rightSelected
        foreground: !choiceRow.rightSelected ? Commons.Color.accent : prompt.dim
        fontFamily: prompt.fontFamily
        onClicked: choiceRow.leftChosen()
      }
      Button {
        id: rightChoice
        width: Math.min(choices.width, implicitWidth)
        text: choiceRow.rightText
        focusable: true
        Keys.forwardTo: [prompt]
        bordered: choiceRow.rightSelected
        foreground: choiceRow.rightSelected ? Commons.Color.accent : prompt.dim
        fontFamily: prompt.fontFamily
        onClicked: choiceRow.rightChosen()
      }
    }
  }
}
