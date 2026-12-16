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
  // The service this view registered with, kept so destruction can deregister
  // even after bar (and with it the service binding) is gone.
  property var registeredService: null
  readonly property var localSettings: Model.normalize(root.settings)

  // The card shows the widget's own settings, which the host refreshes on every
  // shellConfig change. The service's copy only moves in syncPluginApis(), so
  // displaying it would make a click look like it did nothing.
  readonly property string muteTarget: root.localSettings.muteTarget
  readonly property bool hasKey: root.localSettings.hasKey
  readonly property int releaseDelay: root.localSettings.releaseDelayMs
  readonly property string keyLabel: Model.keyLabel(root.localSettings.chord)
  readonly property string mode: root.localSettings.mode
  readonly property string modeLabel: Model.modeLabel(root.mode)
  // Sounds: a separate choice for mic on and mic off, and one volume.
  // The service's config is the effective setting: setSettings updates it in
  // the same call as the card's own edit, so the pickers and the Volume row
  // never lag behind a copy of shell.json the bar has not re-injected yet.
  readonly property var effectiveSounds: root.service && root.service.config
    ? root.service.config : root.localSettings
  readonly property string soundOnValue: root.effectiveSounds.soundOn
  readonly property string soundOffValue: root.effectiveSounds.soundOff
  readonly property int soundVolume: root.effectiveSounds.soundVolume
  readonly property bool soundsEnabled: root.soundOnValue !== "none"
    || root.soundOffValue !== "none"
  // The volume the slider shows. The setting catches up once a drag settles,
  // so the preview plays once, not on every step.
  property int volumeDraft: Model.DEFAULTS.soundVolume
  // The volume the setting held before this card's own edit. The host
  // re-injects its copy of shell.json on a later event, and that copy can
  // still carry the old volume after a save, so the card keeps its own value
  // until a refresh agrees with it. -1 while there is nothing to protect.
  property int volumeBase: -1
  property double volumeBaseAt: 0
  readonly property bool held: root.service ? root.service.held === true : false
  // Push-to-talk: the release delay has passed but the mute is not confirmed
  // yet, so the microphone is genuinely still open. The service owns this.
  readonly property bool releasing: root.service ? root.service.releasing === true : false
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
  // source id -> muted for sources Quickshell cannot type, from the service's
  // last pactl listing. Per source identity, so two same-name sources keep
  // their own state.
  readonly property var sourceStates: root.service && root.service.sourceStates
    ? root.service.sourceStates : ({})
  readonly property var sourceStateNames: root.service && root.service.sourceStateNames
    ? root.service.sourceStateNames : ({})

  // Every target input with its state. A typed node carries it; the default
  // uses UntypedInput; another untyped source uses the service's listing. An
  // unread state counts as live, so the icon never claims muted while a mic
  // might be open.
  readonly property var inputRows: {
    var nodes = Pipewire.nodes ? Pipewire.nodes.values : []
    var states = root.sourceStates || ({})
    var stateNames = root.sourceStateNames || ({})
    var defaultName = root.source ? String(root.source.name || "") : ""
    var defaultId = root.source ? Number(root.source.id) : 0
    var rows = []
    var seenIds = []
    for (var i = 0; i < nodes.length; i++) {
      var node = nodes[i]
      if (!node || node.isStream || node.isSink) continue
      var name = String(node.name || "")
      if (name === "" || Model.isMonitorSourceName(name)) continue
      var muted = false
      var known = false
      var key = String(node.id)
      if (node.audio) {
        muted = node.audio.muted === true
        known = true
      } else if (defaultId > 0 && Number(node.id) === defaultId && defaultName === name) {
        muted = root.defaultKnown ? root.defaultMuted : false
        known = true
      } else if (Model.isUntypedSourceNode(node)
          || (Object.prototype.hasOwnProperty.call(states, key)
            && Model.isListedInputNode(node))) {
        // A source Quickshell cannot type, or an audio input or untyped node
        // pactl already named. A missing or null state is unconfirmed: count
        // it as live. A typed node from another media class (Video, MIDI, a
        // driver) is never admitted by a stale state key. A state recorded
        // for another name (reused id) is stale and counts live.
        muted = Object.prototype.hasOwnProperty.call(states, key)
          && String(stateNames[key] || "") === name
          ? states[key] === true : false
        known = true
      }
      if (!known) continue
      seenIds.push(Number(node.id))
      rows.push({ id: node.id, name: name, muted: muted, monitor: false })
    }
    if (root.source && root.source.id > 0 && seenIds.indexOf(defaultId) === -1)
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
  // The microphone is open now: held, still being released, or confirmed live.
  readonly property bool openNow: Model.openState(root.held, root.releasing, root.muted)

  readonly property color barForeground: bar ? bar.barForeground : Commons.Color.foreground
  readonly property color accent: Commons.Color.accent
  readonly property color urgent: Commons.Color.urgent
  readonly property color popupText: Commons.Color.popups.text
  readonly property color popupDim: Qt.rgba(root.popupText.r, root.popupText.g, root.popupText.b, 0.62)
  readonly property string family: bar && bar.fontFamily ? bar.fontFamily : Style.font.family
  // The at-rest mic is the bar's own ink, held back so live reads at a glance.
  readonly property color mutedInk: Qt.rgba(
    root.barForeground.r, root.barForeground.g, root.barForeground.b, 0.58)

  readonly property string glyph: root.openNow ? "󰍬" : "󰍭"
  // HELD is push-to-talk only, and it covers the release delay and the mute
  // that follows it: the microphone is still open then, so LIVE would flicker.
  readonly property string stateWord: Model.displayState(
    root.mode, root.held, root.releasing, root.muted)
  readonly property color stateColor: root.mode === "toggle"
    ? (root.live ? root.accent : root.popupText)
    : (root.held || root.releasing || root.live ? root.accent : root.popupText)

  // ---- tooltip ------------------------------------------------------------

  readonly property string shortProblem: root.pttProblem.length > 56
    ? root.pttProblem.slice(0, 53) + "..." : root.pttProblem

  // Two short lines: the mode, then the state with the key. The icon is not a
  // mute button: only the shortcut changes the microphone.
  readonly property string tooltipText: {
    if (root.pttUnavailable)
      return root.modeLabel + "\nPTT off: " + (root.shortProblem || "shortcut not registered")
        + " · left click for settings"
    if (root.mode === "toggle") {
      if (!root.hasKey)
        return root.modeLabel + "\n" + (root.muted ? "Muted" : "Live") + " · no shortcut set"
      return root.modeLabel + "\n" + (root.muted ? "Muted" : "Live")
        + " · press " + root.keyLabel + " to toggle"
    }
    if (root.held || root.releasing) return root.modeLabel + "\nLive · listening"
    if (!root.hasKey)
      return root.modeLabel + "\n" + (root.muted ? "Muted" : "Live") + " · no shortcut set"
    if (root.live) return root.modeLabel + "\nLive · listening"
    return root.modeLabel + "\nMuted · hold " + root.keyLabel + " to talk"
  }

  implicitWidth: button.implicitWidth
  implicitHeight: button.implicitHeight

  function close() {
    if (root.capturing !== "") root.cancelCapture()
    opened = false
  }

  // If the card is closed by anything else while a shortcut is being
  // captured, put the old binds back. A volume drag that has not settled yet
  // is saved on the way out, without a preview.
  onOpenedChanged: {
    // The card keeps its content while closed; start at the top next time.
    if (cardScroll) cardScroll.contentY = 0
    if (root.opened) return
    if (root.capturing !== "") root.cancelCapture()
    if (volumeSettle.running) {
      volumeSettle.stop()
      root.setSetting("soundVolume", root.volumeDraft)
    }
  }

  // The spin box owns its value while the user edits it, so reassert it when
  // the setting changes from anywhere else (`omarchy bar set`, another card).
  // The live settings also reach the service here, covering `omarchy bar set`
  // and hand edits, which never pass through setSettings below. On 4.5.0 the
  // shell's own push carries N-1 and this handler hands the fresh N, so the
  // service applies this copy at once (H1).
  //
  // Read the new settings object itself: `localSettings` is a binding, and it
  // has not been re-evaluated yet when this handler runs, so it still holds
  // the previous copy. That stale copy was behind the volume snapping back and
  // the sound pickers losing their choice.
  onSettingsChanged: {
    var fresh = Model.normalize(root.settings)
    if (releaseField) releaseField.field.value = fresh.releaseDelayMs
    root.syncVolume(fresh)
    if (root.service && typeof root.service.applyEntry === "function")
      root.service.applyEntry(root.serviceEntry(fresh))
  }

  // The service counts live views: the bar builds one widget per monitor, and
  // the last one going means the bar no longer hosts HoldMic (L1). bar is
  // injected after this item completes, so registration follows service.
  // The bar may inject `settings` before `service`, so onSettingsChanged had
  // no service to hand the copy to; hand the current one right after the view
  // is counted (H1).
  function registerWithService() {
    if (root.registeredService !== null || !root.service) return
    if (typeof root.service.widgetAlive !== "function") return
    root.registeredService = root.service
    root.service.widgetAlive()
    if (root.settings && typeof root.service.applyEntry === "function")
      root.service.applyEntry(root.serviceEntry(Model.normalize(root.settings)))
  }

  onServiceChanged: root.registerWithService()

  Component.onCompleted: {
    root.volumeDraft = root.soundVolume
    root.registerWithService()
  }

  // ---- volume -------------------------------------------------------------
  //
  // The slider owns the volume while the user holds it. A settings refresh is
  // adopted only when no local edit is in flight and the refresh is not the
  // copy from before the card's own save.

  // A gesture, a click on the track, or the card closing asks for a volume.
  // The setting it replaces is remembered so a late refresh cannot undo it.
  function draftVolume(value) {
    var next = Math.round(value)
    if (next === root.volumeDraft) return
    if (root.volumeBase < 0) {
      root.volumeBase = root.soundVolume
      root.volumeBaseAt = Date.now()
    }
    root.volumeDraft = next
    volumeSettle.restart()
  }

  // True while a refresh still carries the copy from before this card's save.
  // The guard expires so an outside change back to the old value still lands.
  function volumeIsStale(volume) {
    return root.volumeBase >= 0
      && Date.now() - root.volumeBaseAt < 4000
      && volume === root.volumeBase
      && root.volumeBase !== root.volumeDraft
  }

  function syncVolume(fresh) {
    if (!volumeSlider || volumeSlider.dragging || volumeSettle.running) return
    if (root.volumeIsStale(fresh.soundVolume)) return
    root.volumeBase = -1
    root.volumeDraft = fresh.soundVolume
  }

  // What the service is told. A refresh from before the card's save must not
  // carry its old volume into the service: the card's own value wins until
  // the host copy catches up.
  function serviceEntry(fresh) {
    if (!root.volumeIsStale(fresh.soundVolume)) return fresh
    var next = Model.merged(fresh)
    next.soundVolume = root.volumeDraft
    return next
  }

  // ---- sound preview ------------------------------------------------------
  //
  // The card plays what it just picked, at the current volume. The service
  // owns the player; nothing here touches the microphone.

  function previewSound(id, kind) {
    if (!id || id === "none") return
    if (root.service && typeof root.service.previewSound === "function")
      root.service.previewSound(id, kind)
  }

  // The volume preview is the last sound picked: mic on if there is one,
  // otherwise mic off. Read from the service, which setSettings updates at
  // once, so a pick followed by a drag previews the new pick.
  function previewLastSound() {
    var config = root.effectiveSounds
    if (config.soundOn !== "none") root.previewSound(config.soundOn, "on")
    else if (config.soundOff !== "none") root.previewSound(config.soundOff, "off")
  }

  Timer {
    id: volumeSettle
    interval: 300
    repeat: false
    onTriggered: {
      root.setSetting("soundVolume", root.volumeDraft)
      root.previewLastSound()
    }
  }

  // Writes settings back through the shell, which persists the whole entry.
  // updateEntryInline -> persistShellConfig -> pluginsChanged -> syncPluginApis
  // re-injects barConfig, but on 4.5.0 the service's copy of that push lags one
  // write. Hand it this one too: it applies the fresh copy at once, so the
  // pickers, the volume row and the preview never fall back to the previous
  // value (H1).
  function setSettings(next) {
    if (!root.bar || !root.bar.shell || typeof root.bar.shell.updateEntryInline !== "function") return
    root.bar.shell.updateEntryInline(root.moduleName, next)
    if (root.service && typeof root.service.applyEntry === "function")
      root.service.applyEntry(next)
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
    opacity: root.openNow ? 1 : 0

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
    active: root.openNow
    activeColor: root.accent
    foreground: root.openNow ? root.barForeground : root.mutedInk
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
    contentHeight: popup.fittedContentHeight(cardScroll.contentHeight)

    Item {
      id: keyCatcher
      width: 0
      height: 0
      focus: true
      Keys.priority: Keys.BeforeItem
      Keys.onPressed: function(event) { root.handleCaptureKey(event) }
    }

    // The card scrolls when the content is taller than the panel lets it
    // grow: nothing is drawn past the card's own edge.
    Flickable {
      id: cardScroll
      // The controls are inert while a shortcut is being captured; the key
      // catcher above and the full-screen overlay handle the input.
      enabled: root.capturing === "" && !root.checking
      width: parent ? parent.width : Style.space(300)
      height: parent ? parent.height : Style.space(360)
      contentWidth: width
      contentHeight: card.implicitHeight
      clip: true
      boundsBehavior: Flickable.StopAtBounds
      flickableDirection: Flickable.VerticalFlick
      interactive: contentHeight > height

      Column {
        id: card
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
              text: root.stateWord + " · " + root.modeLabel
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
          text: "Mode"
          foreground: root.popupText
          fontFamily: root.family
        }

        ButtonGroup {
          width: parent.width
          options: [
            { value: "pushToTalk", label: "Push to talk" },
            { value: "toggle", label: "Toggle" }
          ]
          value: root.mode
          foreground: root.popupText
          background: "transparent"
          accent: root.accent
          fontFamily: root.family
          fontSize: Style.font.bodySmall
          onChanged: function(value) { root.setSetting("mode", value) }
        }

        PanelSectionHeader {
          text: "Shortcuts"
          foreground: root.popupText
          fontFamily: root.family
          topPadding: Math.ceil(fontSize * 0.15) + Style.space(4)
        }

        Button {
          width: parent.width
          leftAlign: true
          bordered: true
          text: root.capturing === "key"
            ? "Press a key..."
            : root.modeLabel + ": " + (root.keyLabel !== "" ? root.keyLabel : "not set")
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

        PanelSeparator { foreground: root.popupText }

        PanelSectionHeader {
          text: "Sounds"
          foreground: root.popupText
          fontFamily: root.family
          topPadding: Math.ceil(fontSize * 0.15) + Style.space(4)
        }

        Column {
          width: parent.width
          spacing: Style.space(4)

          Dropdown {
            id: soundOnPicker
            width: parent.width
            label: "Mic on"
            options: Model.SOUND_OPTIONS
            foreground: root.popupText
            fontFamily: root.family
            onChanged: function(value) {
              root.setSetting("soundOn", value)
              root.previewSound(value, "on")
            }
          }

          // A Binding survives the Dropdown's own write to `value` and follows
          // the effective setting on every change; an inline `value:` binding
          // does not.
          Binding {
            target: soundOnPicker
            property: "value"
            value: root.soundOnValue
          }

          Dropdown {
            id: soundOffPicker
            width: parent.width
            label: "Mic off"
            options: Model.SOUND_OPTIONS
            foreground: root.popupText
            fontFamily: root.family
            onChanged: function(value) {
              root.setSetting("soundOff", value)
              root.previewSound(value, "off")
            }
          }

          Binding {
            target: soundOffPicker
            property: "value"
            value: root.soundOffValue
          }

          // Volume only matters when a sound is picked, so it stays hidden
          // until one is.
          Column {
            width: parent.width
            spacing: Style.space(2)
            visible: root.soundsEnabled

            Text {
              width: parent.width
              text: "Volume · " + root.volumeDraft + "%"
              textFormat: Text.PlainText
              color: root.popupDim
              font.family: root.family
              font.pixelSize: Style.font.caption
            }

            PanelSlider {
              id: volumeSlider
              width: parent.width
              bar: root.bar
              minimum: 0
              maximum: Model.SOUND_VOLUME_MAX
              step: 1
              integer: true
              value: root.volumeDraft
              // PanelSlider keeps its own liveValue and never writes `value`
              // (4.6.1 and 4.5.0), so this inline binding holds through a
              // drag: value only follows the draft.
              onMoved: function(value) { root.draftVolume(value) }
              onReleased: function(value) { root.draftVolume(value) }
            }
          }
        }

        Column {
          width: parent.width
          spacing: Style.space(4)
          // The release delay belongs to push to talk; the value is kept.
          visible: root.mode !== "toggle"

          PanelSectionHeader {
            text: "Release delay"
            foreground: root.popupText
            fontFamily: root.family
            topPadding: Math.ceil(fontSize * 0.15) + Style.space(4)
          }

          NumberField {
            id: releaseField
            width: parent.width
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
        }

        PanelSeparator { foreground: root.popupText }

        Column {
          width: parent.width
          spacing: Style.space(1)
          topPadding: Style.space(4)

          Text {
            width: parent.width
            text: !root.hasKey ? "No shortcut set"
              : root.mode === "toggle"
                ? "Press " + root.keyLabel + " to toggle"
                : "Hold " + root.keyLabel + " to talk"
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
  }

  Component.onDestruction: {
    // A destroyed widget must not leave the service with binds paused.
    if ((root.capturing !== "" || root.checking)
        && root.service && typeof root.service.resumeBinds === "function")
      root.service.resumeBinds()
    // Tell the service this view is gone. The last live view mutes the
    // microphone and unbinds the key rather than leaving either live with no
    // indicator (L1).
    var registered = root.registeredService
    if (registered && typeof registered.widgetGone === "function")
      registered.widgetGone()
    root.registeredService = null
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
