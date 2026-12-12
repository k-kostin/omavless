// SPDX-License-Identifier: MIT
// Opt-in Quickshell fixture. Copy as shell.qml beside the installed Commons
// and Ui imports, then point OMAVLESS_QML_ENTRY at the real StartupPrompt.qml URL.
// Run offscreen with private HOME and runtime directories and an empty PATH.
import QtQuick
import QtQuick.Window
import Quickshell

ShellRoot {
  id: root
  Window {
    id: screen
    width: 720; height: 640; visible: true
    property int step: 0
    property var prompt: null
    property var firstDelegate: null
    property int mutations: 0
    function fail(message) { console.error("M1_STARTUP_FAIL " + message); Qt.exit(41) }
    function profiles(reversed, updateName) {
      var rows = [{uuid:"synthetic-a",name:"Synthetic A"}, {uuid:"synthetic-b",name:updateName ? "Updated B" : "Synthetic B"}]
      for (var i = 2; i < 256; i++) rows.push({uuid:"synthetic-row-" + i,name:"Synthetic row " + i})
      return reversed ? rows.reverse() : rows
    }
    function profileButton(name) {
      return prompt.focusTargets().find(function(button) { return button && button.text === name })
    }
    function saveButton() {
      var controls = prompt.focusTargets()
      return controls[controls.length - 1]
    }
    Timer {
      interval: 100; running: true; repeat: true
      onTriggered: {
        switch (screen.step++) {
        case 0:
          var component = Qt.createComponent(Quickshell.env("OMAVLESS_QML_ENTRY"))
          if (component.status !== Component.Ready) { screen.fail("component " + component.errorString()); return }
          screen.prompt = component.createObject(screen.contentItem,
            {width:screen.width,height:screen.height,profiles:screen.profiles(false,false),coreReady:true,
              applicationStartup:"on",routingAvailable:true})
          if (!screen.prompt) { screen.fail("create"); return }
          screen.prompt.confirmed.connect(function() { screen.mutations++ })
          screen.prompt.openWith({enabled:true,target:"profile",profileId:"synthetic-b",mode:"global"})
          screen.requestActivate()
          break
        case 1:
          screen.firstDelegate = screen.profileButton("Synthetic B")
          if (!screen.firstDelegate || !screen.saveButton().enabled) { screen.fail("initial delegate/admission"); return }
          screen.firstDelegate.forceActiveFocus(Qt.TabFocusReason)
          break
        case 2:
          if (!screen.firstDelegate.activeFocus) { screen.fail("initial actual focus"); return }
          console.log("M1_STARTUP_CONTROL initial delegate focused")
          screen.prompt.profiles = screen.profiles(false,false)
          break
        case 3:
          var same = screen.profileButton("Synthetic B")
          if (same !== screen.firstDelegate || !same.activeFocus) { screen.fail("same-ID new poll replaced delegate or lost focus"); return }
          screen.prompt.profiles = screen.profiles(true,true)
          break
        case 4:
          var moved = screen.profileButton("Updated B")
          if (moved !== screen.firstDelegate) { screen.fail("reorder/label change replaced delegate"); return }
          if (!moved.activeFocus) { screen.fail("reorder/label change lost focus"); return }
          if (screen.prompt.profileChoice !== "synthetic-b") { screen.fail("reorder changed selected ID"); return }
          screen.prompt.profiles = [{uuid:"synthetic-a",name:"Synthetic A"}]
          break
        case 5:
          if (screen.prompt.profileChoice !== "synthetic-b" || screen.prompt.valid || screen.saveButton().enabled || screen.mutations !== 0) {
            screen.fail("removed/ineligible ID still admitted or silently changed or submitted"); return
          }
          screen.prompt.enabledChoice = false
          break
        case 6:
          if (!screen.saveButton().enabled || screen.mutations !== 0) { screen.fail("disable admission"); return }
          console.log("M1_STARTUP_PASS 256 rows, stable delegate/focus, reorder/label, stale ID refusal and disabled admission")
          Qt.exit(0)
        }
      }
    }
  }
}
