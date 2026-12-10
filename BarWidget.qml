pragma ComponentBehavior: Bound

import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Services.Pipewire
import Quickshell.Wayland
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "HoldMicModel.js" as Model

// HoldMic in the Omarchy bar: a muted mic-off glyph at rest, an accent mic in a
// soft pill while the input is open, a thin level line under it while it hears
// something, and a small warning dot when the push-to-talk key could not be
// registered. Left click opens the small settings card; the push-to-talk key
// is the only thing that changes the microphone, never a click on the icon.
//
// Everything visual is the host's own: BarIconButton for the slot, sizing,
// hover, press and tooltip; the Nerd Font mic glyph the built-in Microphone
// widget uses; Commons.Color and Style for every colour and measurement. The
// widget has the same footprint in all three states, so its neighbours never
// move.
BarWidget {
  id: root

  moduleName: Model.PLUGIN_ID
  property bool opened: false

  // The shell creates the service when the plugin loads and shares it here.
  readonly property var service: bar && bar.shell && typeof bar.shell.serviceFor === "function"
    ? bar.shell.serviceFor(root.moduleName) : null
  readonly property var localSettings: Model.normalize(root.settings)

  readonly property string muteTarget: root.service ? root.service.muteTarget : root.localSettings.muteTarget
  readonly property bool hasKey: root.service ? root.service.hasKey : root.localSettings.hasKey
  readonly property int releaseDelay: root.service ? root.service.releaseDelayMs : root.localSettings.releaseDelayMs
  readonly property string keyLabel: root.service ? root.service.keyLabel : Model.keyLabel(root.localSettings.chord)
  readonly property bool held: root.service ? root.service.held === true : false
  readonly property bool pttUnavailable: root.service ? root.service.bindsOk === false : false
  readonly property string pttProblem: root.service ? String(root.service.bindError || "") : ""
  readonly property string muteProblem: root.service ? String(root.service.lastError || "") : ""

  // The default input, read the way the built-in Microphone widget reads it: a
  // virtual source is untyped, so its mute comes from UntypedInput (wpctl).
  readonly property var source: Pipewire.defaultAudioSource
  readonly property bool viaWpctl: UntypedInput.active
  readonly property bool defaultMuted: root.viaWpctl
    ? (!UntypedInput.known || UntypedInput.muted)
    : (root.source && root.source.audio ? root.source.audio.muted : true)
  readonly property bool defaultKnown: root.source
    ? (root.viaWpctl ? UntypedInput.known : !!root.source.audio)
    : false
  // name -> muted for sources Quickshell cannot type, from the service's last
  // pactl listing.
  readonly property var sourceStates: root.service && root.service.sourceStates
    ? root.service.sourceStates : ({})

  // Every target input with its state. A typed node carries it; the default
  // uses UntypedInput; another untyped source uses the service's listing. An
  // unread state counts as live, so the icon never claims muted while a mic
  // might be open.
  readonly property var inputRows: {
    var nodes = Pipewire.nodes ? Pipewire.nodes.values : []
    var states = root.sourceStates || ({})
    var defaultName = root.source ? String(root.source.name || "") : ""
    var rows = []
    var seen = []
    for (var i = 0; i < nodes.length; i++) {
      var node = nodes[i]
      if (!node || node.isStream || node.isSink) continue
      var name = String(node.name || "")
      if (name === "" || Model.isMonitorSourceName(name)) continue
      var muted = false
      var known = false
      if (node.audio) {
        muted = node.audio.muted === true
        known = true
      } else if (root.source && name === defaultName) {
        muted = root.defaultKnown ? root.defaultMuted : false
        known = true
      } else if (Model.isUntypedSourceNode(node)
          || Object.prototype.hasOwnProperty.call(states, name)) {
        // A source Quickshell cannot type, or one pactl already named. A
        // missing or null state is unconfirmed: count it as live.
        muted = Object.prototype.hasOwnProperty.call(states, name)
          ? states[name] === true : false
        known = true
      }
      if (!known) continue
      seen.push(name)
      rows.push({ id: node.id, name: name, muted: muted, monitor: false })
    }
    if (root.source && root.source.id > 0 && seen.indexOf(defaultName) === -1)
      rows.push({
        id: root.source.id,
        name: defaultName,
        muted: root.defaultKnown ? root.defaultMuted : false,
        monitor: false
      })
    return rows
  }
  readonly property var defaultRow: root.source ? ({
    id: root.source.id,
    name: String(root.source.name || ""),
    muted: root.defaultKnown ? root.defaultMuted : false
  }) : null
  readonly property bool muted: root.service && root.service.entryReady
    ? root.service.targetMuted
    : Model.targetMuted(root.inputRows, root.muteTarget, root.defaultRow)
  readonly property bool live: !root.muted

  readonly property color barForeground: bar ? bar.barForeground : Commons.Color.foreground
  readonly property color accent: Commons.Color.accent
  readonly property color urgent: Commons.Color.urgent
  readonly property color popupText: Commons.Color.popups.text
  readonly property color popupDim: Qt.rgba(root.popupText.r, root.popupText.g, root.popupText.b, 0.62)
  readonly property string family: bar && bar.fontFamily ? bar.fontFamily : Style.font.family
  // The at-rest mic is the bar's own ink, held back so live reads at a glance.
  readonly property color mutedInk: Qt.rgba(
    root.barForeground.r, root.barForeground.g, root.barForeground.b, 0.58)

  readonly property string glyph: root.muted ? "󰍭" : "󰍬"
  readonly property string stateWord: root.held ? "HELD" : (root.muted ? "MUTED" : "LIVE")
  readonly property color stateColor: root.held || root.live ? root.accent : root.popupText

  // ---- tooltip ------------------------------------------------------------

  readonly property string shortProblem: root.pttProblem.length > 56
    ? root.pttProblem.slice(0, 53) + "..." : root.pttProblem

  // Two short lines: push to talk, then the state with the key. The icon is
  // not a mute button: only the shortcut changes the microphone.
  readonly property string tooltipText: {
    if (root.pttUnavailable)
      return "Push to talk\nPTT off: " + (root.shortProblem || "shortcut not registered")
        + " · left click for settings"
    if (root.held) return "Push to talk\nLive · listening"
    if (!root.hasKey)
      return "Push to talk\n" + (root.muted ? "Muted" : "Live") + " · no shortcut set"
    if (root.live) return "Push to talk\nLive · listening"
    return "Push to talk\nMuted · hold " + root.keyLabel + " to talk"
  }

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  function close() {
    if (root.capturing !== "") root.cancelCapture()
    opened = false
  }

  // If the card is closed by anything else while a shortcut is being
  // captured, put the old binds back.
  onOpenedChanged: if (!root.opened && root.capturing !== "") root.cancelCapture()

  // The spin box owns its value while the user edits it, so reassert it when
  // the setting changes from anywhere else (`omarchy bar set`, another card).
  onSettingsChanged: if (releaseField) releaseField.field.value = root.releaseDelay

  // Writes settings back through the shell, which persists the whole entry.
  function setSettings(next) {
    if (!root.bar || !root.bar.shell || typeof root.bar.shell.updateEntryInline !== "function") return
    root.bar.shell.updateEntryInline(root.moduleName, next)
  }

  function setSetting(name, value) {
    var next = Model.merged(root.settings)
    next[name] = value
    root.setSettings(next)
  }

  // ---- shortcut capture ---------------------------------------------------
  //
  // The card is a KeyboardPanel, so it can take keyboard focus the way the
  // shipped panels do. While capturing, the service removes the live binds so
  // the key being pressed cannot fire push-to-talk, and a full-screen
  // click-through overlay turns the next mouse button into a shortcut too.

  property string capturing: ""      // "" | "key"
  property bool checking: false
  property string captureMessage: ""
  property string pendingKey: ""
  property string pendingModifiers: ""
  property string pendingChord: ""

  function beginCapture(kind) {
    if (root.checking || root.capturing !== "") return
    root.capturing = kind
    root.captureMessage = ""
    if (root.service && typeof root.service.pauseBinds === "function") root.service.pauseBinds()
    Qt.callLater(function() { if (root.opened) keyCatcher.forceActiveFocus() })
  }

  function cancelCapture() {
    if (root.capturing === "" && !root.checking) return
    checkTimeout.stop()
    root.capturing = ""
    root.checking = false
    root.captureMessage = ""
    root.pendingKey = ""
    root.pendingModifiers = ""
    root.pendingChord = ""
    if (root.service && typeof root.service.resumeBinds === "function") root.service.resumeBinds()
  }

  function handleCaptureKey(event) {
    if (root.capturing === "") {
      if (event.key === Qt.Key_Escape) {
        root.close()
        event.accepted = true
      }
      return
    }
    if (event.key === Qt.Key_Escape) {
      root.cancelCapture()
      event.accepted = true
      return
    }
    if (root.checking) {
      event.accepted = true
      return
    }
    if (Model.isModifierKey(event.key)) {
      event.accepted = true
      return
    }
    var captured = Model.captureChord(event.key,
      (event.modifiers & Qt.ShiftModifier) !== 0,
      (event.modifiers & Qt.ControlModifier) !== 0,
      (event.modifiers & Qt.AltModifier) !== 0,
      (event.modifiers & Qt.MetaModifier) !== 0)
    event.accepted = true
    if (!captured) {
      root.captureMessage = "That key cannot be used"
      return
    }
    root.checkCapture(captured.key, captured.modifiers, captured.chord)
  }

  function handleCaptureMouse(button) {
    if (root.capturing === "" || root.checking) return
    var key = ""
    if (button === Qt.MiddleButton) key = "mouse:274"
    else if (button === Qt.BackButton) key = "mouse:275"
    else if (button === Qt.ForwardButton) key = "mouse:276"
    if (key === "") {
      root.captureMessage = "Use the middle, back or forward button"
      return
    }
    root.checkCapture(key, "", key)
  }

  function checkCapture(key, modifiers, chord) {
    if (conflictProcess.running) {
      root.captureMessage = "Still checking the last shortcut"
      return
    }
    root.pendingKey = key
    root.pendingModifiers = modifiers
    root.pendingChord = chord
    root.captureMessage = ""
    root.checking = true
    conflictProcess.command = ["hyprctl", "-j", "binds"]
    conflictProcess.running = true
    checkTimeout.restart()
  }

  function finishConflict(text) {
    if (!root.checking) return
    checkTimeout.stop()
    root.checking = false
    var conflict = Model.bindConflict(text, root.pendingChord)
    if (conflict) {
      root.captureMessage = "Already bound: " + conflict.label
      return
    }
    var next = Model.merged(root.settings)
    next.key = root.pendingKey
    next.modifiers = root.pendingModifiers
    root.capturing = ""
    root.captureMessage = ""
    root.pendingKey = ""
    root.pendingModifiers = ""
    root.pendingChord = ""
    root.setSettings(next)
    if (root.service && typeof root.service.resumeBinds === "function") root.service.resumeBinds()
  }

  Timer {
    id: checkTimeout
    interval: 2000
    repeat: false
    onTriggered: if (root.checking) root.finishConflict("")
  }

  Process {
    id: conflictProcess
    command: ["hyprctl", "-j", "binds"]
    running: false
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: root.finishConflict(text)
    }
    onExited: function(exitCode) {
      if (exitCode !== 0) root.finishConflict("")
    }
  }

  // ---- level --------------------------------------------------------------
  //
  // One peak monitor per typed input while live, so the line follows whichever
  // microphone is loudest, not just the default source. A virtual filter-chain
  // source is untyped and cannot be metered; the physical mic feeding it is
  // metered directly. Device nodes are tracked so PwNode.audio is readable for
  // the filter; only the typed ones become monitors.
  //
  // Quickshell names every peak monitor stream "quickshell-peak-monitor", and
  // AudioNodes.isShellLevelMeter treats that name as the shell's own meter,
  // not an app using the mic, so the built-in Microphone widget stays quiet.

  property real level: 0
  // The highest mapped peak seen since the last 16 ms tick.
  property real peakNow: 0

  readonly property var deviceNodes: {
    var nodes = Pipewire.nodes ? Pipewire.nodes.values : []
    var out = []
    for (var i = 0; i < nodes.length; i++) {
      var node = nodes[i]
      if (!node || node.isStream || node.isSink) continue
      out.push(node)
    }
    return out
  }

  readonly property var monitorNames: {
    var out = []
    for (var i = 0; i < root.deviceNodes.length; i++) {
      var node = root.deviceNodes[i]
      if (Model.isMeterableNode(node)) out.push(String(node.name || ""))
    }
    return out
  }

  // Resolve by name rather than handing a PwNode to the model: PipeWire deletes
  // nodes outright and a QObject held in a model can dangle while the delegate
  // is built (the same reason the audio panel models primitive rows).
  function nodeFor(name) {
    var wanted = String(name || "")
    for (var i = 0; i < root.deviceNodes.length; i++) {
      var node = root.deviceNodes[i]
      if (node && String(node.name || "") === wanted) return node
    }
    return null
  }

  function notePeak(peak) {
    var value = Model.peakLevel(peak)
    if (value > root.peakNow) root.peakNow = value
  }

  onLiveChanged: if (!root.live) {
    root.level = 0
    root.peakNow = 0
  }
  onHeldChanged: if (!root.held) {
    root.level = 0
    root.peakNow = 0
  }

  PwObjectTracker { objects: root.deviceNodes }

  // Metering is a hold-only activity; streams plus a 60 fps timer while the
  // mic is idle would keep it awake forever. Destroyed when not held.
  Instantiator {
    model: root.monitorNames
    active: root.live && root.held
    delegate: PwNodePeakMonitor {
      required property var modelData
      node: root.nodeFor(String(modelData))
      enabled: root.live && root.held
      onPeakChanged: root.notePeak(peak)
    }
  }

  // Fast attack from the peak itself, a 150 ms linear fall, 60 fps while held.
  Timer {
    interval: 16
    repeat: true
    running: root.live && root.held && root.monitorNames.length > 0
    onTriggered: {
      root.level = Math.max(root.peakNow, root.level - 16 / 150)
      root.peakNow = 0
    }
  }

  // ---- bar slot -----------------------------------------------------------

  Rectangle {
    id: pill
    z: -1
    anchors.centerIn: button
    width: Math.min(button.width, Style.bar.iconCanvas + Style.space(9))
    height: Math.min(button.height, Style.bar.iconCanvas + Style.space(8))
    radius: Style.cornerRadius
    color: Qt.rgba(root.accent.r, root.accent.g, root.accent.b, 0.16)
    opacity: root.live ? 1 : 0

    Behavior on opacity {
      NumberAnimation { duration: Style.duration(120); easing.type: Easing.OutCubic }
    }

    Rectangle {
      id: levelBar
      visible: root.live && root.monitorNames.length > 0 && root.level > 0.02
      anchors.left: parent.left
      anchors.bottom: parent.bottom
      anchors.leftMargin: Style.space(2)
      anchors.bottomMargin: Style.space(2)
      height: 2
      radius: 1
      width: Math.max(1, (parent.width - Style.space(4)) * root.level)
      color: root.accent
    }
  }

  BarIconButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.glyph
    active: root.live
    activeColor: root.accent
    foreground: root.muted ? root.mutedInk : root.barForeground
    tooltipText: root.tooltipText

    // Left click is the settings card. Right click is left unhandled: the
    // icon is not a mute button any more.
    onPressed: function(mouseButton) {
      if (mouseButton === Qt.LeftButton) root.opened = !root.opened
    }
  }

  // PTT is off, not the widget: a dot, not a different glyph.
  Rectangle {
    id: badge
    width: Style.space(4)
    height: width
    radius: width / 2
    color: root.urgent
    opacity: root.pttUnavailable ? 1 : 0
    anchors.right: button.right
    anchors.top: button.top
    anchors.rightMargin: Style.space(2)
    anchors.topMargin: Style.space(2)

    Behavior on opacity {
      NumberAnimation { duration: Style.duration(120); easing.type: Easing.OutCubic }
    }
  }

  // ---- settings card ------------------------------------------------------

  KeyboardPanel {
    id: popup
    anchorItem: button
    bar: root.bar
    owner: root
    open: root.opened
    // KeyboardPanel primes layer-shell focus; this is the item inside the
    // card that receives the key presses.
    focusTarget: keyCatcher
    contentWidth: popup.fittedContentWidth(Style.space(300))
    contentHeight: popup.fittedContentHeight(card.implicitHeight, Style.space(520))

    Item {
      id: keyCatcher
      width: 0
      height: 0
      focus: true
      Keys.priority: Keys.BeforeItem
      Keys.onPressed: function(event) { root.handleCaptureKey(event) }
    }

    Column {
      id: card
      // The controls are inert while a shortcut is being captured; the
      // key catcher above and the full-screen overlay handle the input.
      enabled: root.capturing === "" && !root.checking
      width: parent ? parent.width : Style.space(300)
      spacing: Style.space(4)

      // Header: the same glyph and the state.
      Item {
        width: parent.width
        implicitHeight: Math.max(mark.implicitHeight, header.implicitHeight) + Style.space(6)

        Text {
          id: mark
          anchors.left: parent.left
          anchors.verticalCenter: parent.verticalCenter
          text: root.glyph
          textFormat: Text.PlainText
          color: root.stateColor
          font.family: root.family
          font.pixelSize: Style.font.heading
        }

        Column {
          id: header
          anchors.left: mark.right
          anchors.leftMargin: Style.space(8)
          anchors.right: parent.right
          anchors.verticalCenter: parent.verticalCenter
          spacing: Style.space(1)

          Text {
            width: parent.width
            text: "HoldMic"
            textFormat: Text.PlainText
            color: root.popupText
            font.family: root.family
            font.pixelSize: Style.font.title
            font.bold: true
          }

          Text {
            width: parent.width
            text: root.stateWord + " · Push to talk"
            textFormat: Text.PlainText
            color: root.stateColor
            font.family: root.family
            font.pixelSize: Style.font.caption
            font.bold: true
            font.letterSpacing: 0.8
          }
        }
      }

      PanelSeparator { foreground: root.popupText }

      PanelSectionHeader {
        text: "Shortcuts"
        foreground: root.popupText
        fontFamily: root.family
      }

      Button {
        width: parent.width
        leftAlign: true
        bordered: true
        text: root.capturing === "key"
          ? "Push to talk: press a key..."
          : "Push to talk: " + (root.keyLabel !== "" ? root.keyLabel : "not set")
        foreground: root.popupText
        background: "transparent"
        accent: root.accent
        fontFamily: root.family
        fontSize: Style.font.bodySmall
        onClicked: root.beginCapture("key")
      }

      Text {
        width: parent.width
        visible: root.capturing !== ""
        text: "Press a key or mouse button. Esc cancels."
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
        color: root.popupDim
        font.family: root.family
        font.pixelSize: Style.font.caption
      }

      Text {
        width: parent.width
        visible: root.captureMessage !== ""
        text: root.captureMessage
        textFormat: Text.PlainText
        wrapMode: Text.WordWrap
        color: root.urgent
        font.family: root.family
        font.pixelSize: Style.font.caption
      }

      PanelSeparator { foreground: root.popupText }

      PanelSectionHeader {
        text: "Mute target"
        foreground: root.popupText
        fontFamily: root.family
        topPadding: Math.ceil(fontSize * 0.15) + Style.space(4)
      }

      ButtonGroup {
        width: parent.width
        options: [
          { value: "allInputs", label: "All inputs" },
          { value: "defaultInput", label: "Default" }
        ]
        value: root.muteTarget
        foreground: root.popupText
        background: "transparent"
        accent: root.accent
        fontFamily: root.family
        fontSize: Style.font.bodySmall
        onChanged: function(value) { root.setSetting("muteTarget", value) }
      }

      PanelSectionHeader {
        text: "Release delay"
        foreground: root.popupText
        fontFamily: root.family
        topPadding: Math.ceil(fontSize * 0.15) + Style.space(4)
      }

      NumberField {
        id: releaseField
        label: "Milliseconds after release"
        from: 0
        to: Model.RELEASE_DELAY_MAX
        stepSize: 50
        value: root.releaseDelay
        foreground: root.popupText
        accent: root.accent
        fontFamily: root.family
        fontSize: Style.font.bodySmall
        onModified: function(value) { root.setSetting("releaseDelayMs", value) }
      }

      PanelSeparator { foreground: root.popupText }

      Column {
        width: parent.width
        spacing: Style.space(1)
        topPadding: Style.space(4)

        Text {
          width: parent.width
          text: root.hasKey ? "Hold " + root.keyLabel + " to talk" : "No shortcut set"
          textFormat: Text.PlainText
          wrapMode: Text.WordWrap
          color: root.popupDim
          font.family: root.family
          font.pixelSize: Style.font.bodySmall
        }

        Text {
          width: parent.width
          visible: root.pttUnavailable
          text: "Shortcut unavailable: " + (root.pttProblem || "not registered")
          textFormat: Text.PlainText
          wrapMode: Text.WordWrap
          color: root.urgent
          font.family: root.family
          font.pixelSize: Style.font.bodySmall
        }

        Text {
          width: parent.width
          visible: root.muteProblem !== ""
          text: root.muteProblem
          textFormat: Text.PlainText
          wrapMode: Text.WordWrap
          color: root.urgent
          font.family: root.family
          font.pixelSize: Style.font.bodySmall
        }

        Text {
          width: parent.width
          text: root.muteTarget === "allInputs"
            ? "Every input, including virtual sources, so a device picked by name cannot stay open."
            : "Only the default input."
          textFormat: Text.PlainText
          wrapMode: Text.WordWrap
          color: root.popupDim
          font.family: root.family
          font.pixelSize: Style.font.caption
        }
      }
    }
  }

  Component.onDestruction: {
    // A destroyed widget must not leave the service with binds paused.
    if ((root.capturing !== "" || root.checking)
        && root.service && typeof root.service.resumeBinds === "function")
      root.service.resumeBinds()
  }

  // While capturing, a click-through surface over the whole output turns the
  // next mouse button into a shortcut. It takes no keyboard focus: the panel
  // keeps it, so Esc still reaches the key catcher.
  PanelWindow {
    id: captureOverlay
    visible: root.capturing !== ""
    screen: popup.screen
    anchors {
      top: true
      bottom: true
      left: true
      right: true
    }
    color: "transparent"
    exclusionMode: ExclusionMode.Ignore
    WlrLayershell.namespace: "omarchy-holdmic-capture"
    WlrLayershell.layer: WlrLayer.Overlay
    WlrLayershell.keyboardFocus: WlrKeyboardFocus.None

    MouseArea {
      anchors.fill: parent
      acceptedButtons: Qt.AllButtons
      onPressed: function(mouse) { root.handleCaptureMouse(mouse.button) }
    }
  }
}
