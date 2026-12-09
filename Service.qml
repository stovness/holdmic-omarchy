import QtQuick
import Quickshell
import Quickshell.Hyprland
import Quickshell.Io
import Quickshell.Services.Pipewire
import qs.Commons
import "HoldMicModel.js" as Model

// HoldMic as a plugin of its own: no background app, no binary, no install
// step. The service owns the microphone and the Hyprland binds; the bar widget
// is only a view of it.
//
// Binds are registered at runtime with `hyprctl eval`, the way Omarchy changes
// its own Hyprland configuration while the session runs: Hyprland in Omarchy
// 4.0 takes Lua (`hl.bind`, `hl.unbind`), and `hyprctl keyword` is gone. The
// release half copies Omarchy's own hold binds (default/hypr/helpers.lua,
// o.bind_hold) so letting go still fires when the modifier mask changed.
//
// Mute state and node ids come from Quickshell's PipeWire model; pactl names
// the sources it cannot type (a virtual source has no PwNode.audio) and wpctl
// changes every input in one shell. Every action goes through one queue, so a
// release that arrives while a press is still applying cannot land before it.
Item {
  id: root
  visible: false
  width: 0
  height: 0

  // Injected by omarchy-shell for a service plugin.
  property var shell: null
  property var manifest: null

  // ---- settings -----------------------------------------------------------

  // The widget's inline shell.json entry, wherever it sits on the bar.
  readonly property var entry: root.findBarEntry()
  readonly property var config: Model.normalize(root.entry)
  readonly property string mode: config.mode
  readonly property string muteTarget: config.muteTarget
  readonly property bool consumeKey: config.consumeKey
  readonly property int releaseDelayMs: config.releaseDelayMs
  readonly property string keyLabel: Model.keyLabel(config.chord)
  readonly property string toggleLabel: Model.keyLabel(config.toggleChord)
  readonly property bool hasKey: config.hasKey

  function findBarEntry() {
    var bar = root.shell && root.shell.barConfig ? root.shell.barConfig : null
    var layout = bar && bar.layout ? bar.layout : null
    if (!layout) return ({})
    var sections = ["left", "centerBegin", "center", "centerEnd", "tray", "right"]
    for (var s = 0; s < sections.length; s++) {
      var list = layout[sections[s]]
      if (!list || !list.length) continue
      for (var i = 0; i < list.length; i++) {
        var entry = list[i]
        if (entry && String(entry.id || "") === Model.PLUGIN_ID) return entry
      }
    }
    return ({})
  }

  // ---- state --------------------------------------------------------------

  property bool held: false
  // False when the key could not be registered, so the widget can say why.
  property bool bindsOk: true
  property string bindError: ""
  property string lastError: ""
  // The chords currently registered, so a settings change can unbind them.
  property string boundChord: ""
  property string boundToggleChord: ""
  // Node ids muted by a push-to-mute press, to restore only those on release.
  property var mutedByUs: []
  // The ids the last action changed, so teardown can mute without listing
  // every input again.
  property var lastInputIds: []
  // A release delay is running: true when it will mute, false when it will
  // restore (push-to-mute).
  property bool releaseMuted: true

  // The shell's own view of the default input. A virtual source is untyped in
  // Quickshell, so its mute goes through wpctl (UntypedInput), exactly as the
  // built-in Microphone widget does.
  readonly property var defaultSource: Pipewire.defaultAudioSource
  readonly property bool viaWpctl: UntypedInput.active
  readonly property bool defaultMuted: viaWpctl
    ? (!UntypedInput.known || UntypedInput.muted)
    : (root.defaultSource && root.defaultSource.audio ? root.defaultSource.audio.muted : true)
  // Whether the default's mute state has actually been read. Until it has,
  // enforcement treats it as live rather than assuming it is muted.
  readonly property bool defaultKnown: root.defaultSource
    ? (root.viaWpctl ? UntypedInput.known : !!root.defaultSource.audio)
    : false
  // "muted", "live" or "held"; the widget shows held as live.
  readonly property string micState: root.held ? "held" : (root.defaultMuted ? "muted" : "live")

  // Every device node, tracked so its audio properties are readable from here.
  // Streams are not inputs and sinks are not inputs.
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

  function nodeFor(name) {
    var wanted = String(name || "")
    if (wanted === "") return null
    for (var i = 0; i < root.deviceNodes.length; i++) {
      var node = root.deviceNodes[i]
      if (node && String(node.name || "") === wanted) return node
    }
    return null
  }

  PwObjectTracker { objects: root.deviceNodes }

  // ---- bind registration --------------------------------------------------

  // Settings are only known once the host hands over its bar config. Until
  // then the defaults are a guess, so nothing touches the microphone.
  property bool settingsReady: false

  Component.onCompleted: {
    if (root.shell) {
      root.settingsReady = true
      root.enforceIdle()
    }
    root.requestBinds(0)
  }

  onShellChanged: {
    if (!root.shell) return
    root.settingsReady = true
    root.requestBinds(0)
    root.enforceIdle()
  }

  // One registration cycle at a time. A trigger only sets bindWanted; a cycle
  // that is already running notices it when it ends and starts exactly one
  // more. bindDebounce folds a burst of triggers (a config reload and the
  // shell.json reload that follows it) into one cycle, and a cycle waits for
  // Hyprland to settle before reading the bind list back.
  property bool bindWanted: false
  property bool bindRunning: false
  // Set while the card is capturing a shortcut: the old binds are removed so
  // the key being pressed cannot trigger push-to-talk, and no cycle rebinds
  // until the capture ends.
  property bool bindPaused: false
  property int bindAttempts: 0
  property int verifyAttempts: 0
  property int bindFailures: 0
  property string lastLoggedChord: ""
  property string lastLoggedMode: ""

  function requestBinds(delay) {
    root.bindWanted = true
    if (root.bindPaused || root.bindRunning) return
    bindDebounce.interval = delay === undefined ? 150 : delay
    bindDebounce.restart()
  }

  function startBinds() {
    bindDebounce.stop()
    if (!root.settingsReady || root.bindRunning || root.bindPaused) return
    root.bindWanted = false
    root.bindRunning = true
    root.bindAttempts = 0
    root.verifyAttempts = 0
    root.runBindAttempt()
  }

  function runBindAttempt() {
    if (root.bindPaused) {
      root.finishBindCycle()
      return
    }
    root.bindAttempts += 1
    var script = Model.bindScript({
      chord: root.config.chord,
      oldChord: root.boundChord,
      toggleChord: root.config.toggleChord,
      oldToggleChord: root.boundToggleChord,
      mode: root.mode,
      consumeKey: root.consumeKey
    })
    root.boundChord = root.config.chord
    root.boundToggleChord = root.config.toggleChord
    if (!root.hasKey) {
      // No key set: unbind the old chord and register nothing. The card is
      // the way to set one, so this is a normal state, not an error.
      if (script !== "") {
        root.runEval(script, false)
        return
      }
      root.bindCleared()
      return
    }
    if (script === "") {
      root.bindCleared()
      return
    }
    root.runEval(script, true)
  }

  function runEval(script, verify) {
    root.evalVerify = verify === true
    root.evalMode = root.mode
    root.evalChord = root.config.chord
    root.evalToggleChord = root.config.toggleChord
    root.evalOutput = ""
    root.evalError = ""
    evalProcess.command = ["hyprctl", "eval", script]
    evalProcess.running = true
  }

  property bool evalVerify: false
  property string evalMode: "pushToTalk"
  property string evalChord: ""
  property string evalToggleChord: ""
  property string evalOutput: ""
  property string evalError: ""

  function firstLine(text) {
    var line = String(text || "").replace(/^\s+|\s+$/g, "").split(/\r?\n/)[0]
    return line || ""
  }

  Process {
    id: evalProcess
    command: ["hyprctl", "eval", ""]
    running: false
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: root.evalOutput = text
    }
    stderr: StdioCollector {
      waitForEnd: true
      onStreamFinished: root.evalError = text
    }
    onExited: function(exitCode) {
      if (exitCode !== 0) {
        root.bindFailed(root.firstLine(root.evalError) || root.firstLine(root.evalOutput)
          || ("hyprctl exited " + exitCode))
        return
      }
      if (!root.evalVerify) {
        root.bindCleared()
        return
      }
      if (root.bindPaused) {
        root.finishBindCycle()
        return
      }
      // Exit 0 is not proof: ask Hyprland what it kept, once it has settled.
      root.verifyAttempts = 0
      verifyTimer.interval = 120
      verifyTimer.restart()
    }
  }

  // hyprctl binds -j lists every live bind. The description is checked first
  // and the IPC argument second, since older builds may not carry the
  // description through. The read waits for both the collected text and the
  // exit code, whichever arrives last.
  function readBinds() {
    if (!root.bindRunning || bindsProcess.running) return
    root.verifyAttempts += 1
    root.bindsOutput = ""
    root.bindsChecked = false
    root.bindsStreamDone = false
    root.bindsExitCode = -2
    bindsProcess.running = true
  }

  property string bindsOutput: ""
  property bool bindsChecked: false
  property bool bindsStreamDone: false
  property int bindsExitCode: -2

  function bindPresent() {
    var wanted = root.evalMode === "toggle" ? "HoldMic mute toggle" : "HoldMic push-to-talk (press)"
    var ipc = root.evalMode === "toggle" ? Model.PLUGIN_ID + " toggleMute" : Model.PLUGIN_ID + " pttDown"
    var text = String(root.bindsOutput || "")
    return text.indexOf(wanted) !== -1 || text.indexOf(ipc) !== -1
  }

  function finishBindsCheck() {
    if (root.bindsChecked || !root.bindsStreamDone || root.bindsExitCode === -2) return
    root.bindsChecked = true
    if (root.bindPaused) {
      root.finishBindCycle()
      return
    }
    if (root.bindsExitCode === 0 && root.bindPresent()) {
      root.bindSucceeded()
      return
    }
    // A trigger arrived while this cycle was running: the reload it came from
    // may have wiped the bind, and the queued cycle will put it back. Ending
    // quietly keeps a transient miss from flashing an error or the badge.
    if (root.bindWanted) {
      root.finishBindCycle()
      return
    }
    if (root.verifyAttempts < 3) {
      verifyTimer.interval = 160
      verifyTimer.restart()
      return
    }
    if (root.bindAttempts < 2) {
      // The bind table may have been rebuilt after our eval. Register once
      // more before calling it a failure.
      root.runBindAttempt()
      return
    }
    root.bindFailed("Hyprland did not keep the shortcut")
  }

  Process {
    id: bindsProcess
    command: ["hyprctl", "-j", "binds"]
    running: false
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        root.bindsOutput = text
        root.bindsStreamDone = true
        root.finishBindsCheck()
      }
    }
    onExited: function(exitCode) {
      root.bindsExitCode = exitCode
      root.finishBindsCheck()
    }
  }

  function bindSucceeded() {
    if (root.bindPaused) {
      root.finishBindCycle()
      return
    }
    // Superseded by a different chord or mode: let the queued cycle log that
    // one instead of this stale registration.
    if (root.bindWanted
        && (root.config.chord !== root.evalChord || root.mode !== root.evalMode)) {
      root.finishBindCycle()
      return
    }
    root.bindsOk = true
    root.bindError = ""
    root.bindFailures = 0
    if (root.lastLoggedChord !== root.evalChord || root.lastLoggedMode !== root.evalMode) {
      console.info("HoldMic: shortcut registered: " + root.evalChord)
      root.lastLoggedChord = root.evalChord
      root.lastLoggedMode = root.evalMode
    }
    root.finishBindCycle()
  }

  function bindCleared() {
    if (root.bindPaused) {
      root.finishBindCycle()
      return
    }
    root.bindsOk = true
    root.bindError = ""
    root.bindFailures = 0
    root.lastLoggedChord = ""
    root.lastLoggedMode = ""
    root.finishBindCycle()
  }

  function bindFailed(message) {
    if (root.bindPaused) {
      root.finishBindCycle()
      return
    }
    // Superseded: the queued cycle gets its own chance, without an error.
    if (root.bindWanted) {
      root.finishBindCycle()
      return
    }
    root.bindsOk = false
    root.bindError = message
    root.lastLoggedChord = ""
    root.lastLoggedMode = ""
    console.warn("HoldMic: could not register the shortcut: " + message)
    root.bindFailures += 1
    if (root.bindFailures <= 3) bindRetry.restart()
    root.finishBindCycle()
  }

  function finishBindCycle() {
    verifyTimer.stop()
    root.bindRunning = false
    if (root.bindPaused) {
      // A bind that landed while the capture was starting must not survive it.
      root.bindWanted = false
      var pausedScript = Model.unbindScript([
        root.boundChord, root.boundToggleChord, root.evalChord, root.evalToggleChord
      ])
      if (pausedScript !== "") Quickshell.execDetached(["hyprctl", "eval", pausedScript])
      root.boundChord = ""
      root.boundToggleChord = ""
      return
    }
    if (root.bindWanted) {
      bindDebounce.interval = 150
      bindDebounce.restart()
    }
  }

  // Called by the widget when the card starts capturing a shortcut, and when
  // it saves or cancels. The current binds are removed so the captured key
  // cannot fire them.
  function pauseBinds() {
    root.bindPaused = true
    root.bindWanted = false
    bindDebounce.stop()
    verifyTimer.stop()
    var script = Model.unbindScript([
      root.boundChord, root.boundToggleChord, root.config.chord, root.config.toggleChord
    ])
    if (script !== "") Quickshell.execDetached(["hyprctl", "eval", script])
    root.boundChord = ""
    root.boundToggleChord = ""
  }

  function resumeBinds() {
    root.bindPaused = false
    root.requestBinds(200)
  }

  Timer {
    id: bindDebounce
    interval: 150
    repeat: false
    onTriggered: root.startBinds()
  }

  Timer {
    id: verifyTimer
    interval: 120
    repeat: false
    onTriggered: root.readBinds()
  }

  Timer {
    id: bindRetry
    interval: 1000
    repeat: false
    onTriggered: root.requestBinds(0)
  }

  // A config reload rebuilds every bind from the files, so ours are gone.
  // Wait for it to settle before registering again.
  Connections {
    target: Hyprland
    function onRawEvent(event) {
      if (!event || event.name !== "configreloaded") return
      root.held = false
      root.boundChord = ""
      root.boundToggleChord = ""
      root.requestBinds(250)
      root.enforceIdle()
    }
  }

  // Settings changed in shell.json (the card, or `omarchy bar set`). A chord
  // that disappears mid-hold would never see its release, so let go first.
  onConfigChanged: {
    if (root.held) {
      root.held = false
      // The chord can change under a held key, so its release will never
      // arrive. Leave push-to-talk muted rather than open.
      if (root.mode === "pushToMute") root.requestRestore()
      else root.requestMute(false)
    }
    root.requestBinds(150)
    root.enforceIdle()
  }

  // A device appeared or went while we are idle: in push-to-talk mode a new
  // input must not be left open. A mute change on its own is not a trigger, so
  // an explicit click to unmute or the volume keys are not fought.
  property bool nodeRefreshQueued: false
  onDeviceNodesChanged: root.scheduleIdleCheck()

  function scheduleIdleCheck() {
    if (root.nodeRefreshQueued) return
    root.nodeRefreshQueued = true
    idleCheckTimer.restart()
  }

  Timer {
    id: idleCheckTimer
    interval: 200
    repeat: false
    onTriggered: {
      root.nodeRefreshQueued = false
      root.enforceIdle()
    }
  }

  function enforceIdle() {
    if (!root.settingsReady) return
    if (root.mode !== "pushToTalk" || root.held) return
    // The release delay owns the mute until it fires.
    if (releaseTimer.running) return
    if (root.enforceQueued) return
    // Check the whole target set, not just the default: a muted virtual
    // default can hide a live physical mic behind it.
    root.enforceQueued = true
    root.enqueue({ kind: "enforce" })
  }

  // ---- mute actions -------------------------------------------------------
  //
  // One queue. Each action lists the inputs once, changes them in one shell,
  // and only then runs the next: a release that arrives while a press is still
  // applying lands after it, never before.

  property var actionQueue: []
  property bool busy: false
  property var listCallback: null
  // One idle-enforcement action at a time; a burst of device changes folds
  // into the action already queued.
  property bool enforceQueued: false
  // name -> muted for every non-monitor source, from the last pactl list.
  // The widget uses it for sources Quickshell cannot type.
  property var sourceStates: ({})
  // id -> name from the last input listing, so an action can update the
  // untyped sources' published state without another listing.
  property var entryNames: ({})

  function requestMute(record) {
    root.enqueue({ kind: "mute", record: record === true })
  }

  function requestUnmute() {
    root.enqueue({ kind: "unmute" })
  }

  // Push-to-talk held: open every input, not just the ones this plugin muted.
  function requestOpen() {
    root.enqueue({ kind: "open" })
  }

  function requestRestore() {
    root.enqueue({ kind: "restore" })
  }

  function enqueue(action) {
    root.actionQueue.push(action)
    root.runQueue()
  }

  function runQueue() {
    if (root.busy || root.actionQueue.length === 0) return
    var action = root.actionQueue.shift()
    root.busy = true
    if (action.kind === "enforce") {
      root.enforceQueued = false
      // A press or a release delay that arrived after the request owns the
      // microphone now; do not mute it from under them.
      if (root.held || root.mode !== "pushToTalk" || releaseTimer.running) {
        root.finishAction()
        return
      }
      if (root.muteTarget === "defaultInput") {
        var source = root.defaultSource
        if (!source || !(source.id > 0) || (root.defaultKnown && root.defaultMuted)) {
          root.finishAction()
          return
        }
        root.lastInputIds = [source.id]
        root.setMute([source.id], true)
        return
      }
      root.listSources(function(sources) {
        root.applyEnforce(sources)
      })
      return
    }
    if (action.kind === "ids") {
      // Re-check at execution, not just when the retry was scheduled.
      if (action.muted
          && (!root.mutedActionAllowed() || (action.mode && action.mode !== root.mode))) {
        root.finishAction()
        return
      }
      root.setMute(action.ids, action.muted, action.retry === true)
      return
    }
    if (action.kind === "restore") {
      var tracked = root.mutedByUs.slice()
      root.mutedByUs = []
      root.setMute(tracked, false)
      return
    }
    if (root.muteTarget === "defaultInput") {
      root.applyDefaultInput(action)
      return
    }
    root.listSources(function(sources) {
      root.applyAllInputs(sources, action)
    })
  }

  function finishAction() {
    root.busy = false
    root.runQueue()
  }

  // The last check before a mute is issued. A released key with a delay
  // pending owns the mute, and push-to-talk is open while held; neither may
  // be muted by an idle action that was queued earlier.
  function mutedActionAllowed() {
    return Model.muteAllowed(root.mode, root.held, releaseTimer.running)
  }

  function applyDefaultInput(action) {
    var source = root.defaultSource
    if (!source || !(source.id > 0)) {
      root.finishAction()
      return
    }
    // An unread mute state is treated as live, so the press records it and a
    // push-to-mute release restores it.
    if (action.kind === "mute" && action.record
        && !(root.defaultKnown && root.defaultMuted)) root.remember([source.id])
    root.lastInputIds = [source.id]
    if (String(source.name || "") !== "") {
      var known = ({})
      for (var k in root.entryNames) known[k] = root.entryNames[k]
      known[source.id] = String(source.name || "")
      root.entryNames = known
    }
    root.setMute([source.id], action.kind === "mute")
  }

  // [{ id, name, muted }] for every non-monitor input. pactl names them
  // (including virtual sources Quickshell cannot type); the PipeWire model
  // supplies the node id wpctl needs. Typed nodes are added even when pactl
  // has not caught up, so a just-appeared mic is enforced too.
  function inputEntries(sources) {
    var entries = []
    var seen = []
    var list = Array.isArray(sources) ? sources : []
    for (var i = 0; i < list.length; i++) {
      var source = list[i]
      if (!source || source.monitor || !source.name) continue
      var node = root.nodeFor(source.name)
      if (!node || !(node.id > 0) || seen.indexOf(node.id) !== -1) continue
      seen.push(node.id)
      entries.push({
        id: node.id,
        name: String(source.name),
        muted: node.audio ? node.audio.muted === true : source.muted === true
      })
    }
    for (var n = 0; n < root.deviceNodes.length; n++) {
      var typed = root.deviceNodes[n]
      if (!typed || !typed.audio || !(typed.id > 0) || seen.indexOf(typed.id) !== -1) continue
      if (Model.isMonitorSourceName(typed.name)) continue
      seen.push(typed.id)
      entries.push({ id: typed.id, name: String(typed.name || ""), muted: typed.audio.muted === true })
    }
    var current = root.defaultSource
    if (current && current.id > 0 && seen.indexOf(current.id) === -1)
      entries.push({
        id: current.id,
        name: String(current.name || ""),
        muted: root.defaultKnown ? root.defaultMuted : false
      })
    var names = ({})
    for (var e = 0; e < entries.length; e++) names[entries[e].id] = entries[e].name
    root.entryNames = names
    return entries
  }

  function defaultRow() {
    var source = root.defaultSource
    if (!source || !(source.id > 0)) return null
    return {
      id: source.id,
      name: String(source.name || ""),
      muted: root.defaultKnown ? root.defaultMuted : false
    }
  }

  // Idle in push-to-talk with allInputs: mute whichever target inputs are
  // live, including one that just appeared.
  function applyEnforce(sources) {
    // The list is asynchronous: a press, a release or a mode change can land
    // while it runs. Re-check before muting.
    if (root.mode !== "pushToTalk" || !root.mutedActionAllowed()) {
      root.finishAction()
      return
    }
    var entries = root.inputEntries(sources)
    root.lastInputIds = entries.map(function(entry) { return entry.id })
    var ids = Model.inputsToMute(entries, "allInputs", root.defaultRow())
    if (ids.length === 0) {
      root.finishAction()
      return
    }
    root.setMute(ids, true)
  }

  function applyAllInputs(sources, action) {
    var entries = root.inputEntries(sources)
    var ids = []
    var unmuted = []
    for (var i = 0; i < entries.length; i++) {
      ids.push(entries[i].id)
      if (!entries[i].muted) unmuted.push(entries[i].id)
    }
    root.lastInputIds = ids.slice()
    if (action.kind === "mute" && action.record) root.remember(unmuted)
    var change = ids
    if (action.kind === "unmute") {
      // An explicit unmute restores what this plugin muted. Only when it has
      // nothing recorded (push-to-talk idle, or a fresh service) does it open
      // every input, which is what the click asked for.
      if (root.mutedByUs.length > 0) change = root.mutedByUs.slice()
      root.mutedByUs = []
    } else if (action.kind === "open") {
      root.mutedByUs = []
    }
    root.setMute(change, action.kind === "mute")
  }

  function remember(ids) {
    var next = root.mutedByUs.slice()
    for (var i = 0; i < ids.length; i++)
      if (next.indexOf(ids[i]) === -1) next.push(ids[i])
    root.mutedByUs = next
  }

  function setMute(ids, muted, isRetry) {
    // Every mute path converges here; drop one that is no longer allowed
    // instead of muting a held or release-pending microphone.
    if (muted === true && !root.mutedActionAllowed()) {
      root.finishAction()
      return
    }
    var script = Model.muteScript(ids, muted)
    if (script === "") {
      root.finishAction()
      return
    }
    root.setterIds = Array.isArray(ids) ? ids.slice() : []
    root.setterMuted = muted === true
    root.setterRetry = isRetry === true
    root.setterHandled = false
    root.setterStreamDone = false
    root.setterExited = false
    root.setterExitCode = -1
    root.setterOutput = ""
    root.setterError = ""
    setterProcess.command = ["sh", "-c", script]
    setterProcess.running = true
    setterTimeout.restart()
  }

  property var setterIds: []
  property bool setterMuted: true
  property bool setterRetry: false
  property bool setterHandled: true
  property bool setterStreamDone: false
  property bool setterExited: false
  property int setterExitCode: -1
  property string setterOutput: ""
  property string setterError: ""
  property var retryIds: []
  property bool retryMuted: true
  property string retryMode: "pushToTalk"

  // Only untyped sources are published here; a typed node's live audio.muted
  // is the truth and must not be shadowed by a copy.
  function untypedNames(ids) {
    var names = ({})
    for (var i = 0; i < ids.length; i++) {
      var id = ids[i]
      var name = root.entryNames[id]
      if (!name) continue
      var node = root.nodeFor(name)
      if (node && node.audio) continue
      names[id] = name
    }
    return names
  }

  function finishSetterIfReady() {
    if (root.setterHandled || !root.setterStreamDone || !root.setterExited) return
    root.finishSetter()
  }

  function finishSetter() {
    if (root.setterHandled) return
    root.setterHandled = true
    setterTimeout.stop()
    var exitCode = root.setterExitCode
    var ids = root.setterIds.slice()
    var result = Model.parseMuteResults(root.setterOutput, ids)
    var next = Model.applyMuteResults(root.sourceStates, root.untypedNames(ids),
      ids, root.setterMuted, result)
    if (next !== root.sourceStates) root.sourceStates = next
    if (result.failed.length === 0) {
      root.lastError = ""
      root.finishAction()
      return
    }
    root.lastError = "wpctl could not change the microphone"
    var detail = String(root.setterError || root.setterOutput || "").replace(/\s+/g, " ").trim()
    console.warn("HoldMic: " + root.lastError + " (failed ids " + result.failed.join(",") + ")"
      + (exitCode !== 0 ? ", exit " + exitCode : "") + (detail ? ": " + detail : ""))
    // Re-read the real states before finishing: an unconfirmed source must
    // never be left published as muted.
    root.listSources(function() {
      root.finishAction()
      if (!root.setterRetry && result.failed.length > 0) {
        root.retryIds = result.failed.slice()
        root.retryMuted = root.setterMuted
        root.retryMode = root.mode
        setterRetryTimer.restart()
      }
    })
  }

  Timer {
    id: setterTimeout
    interval: 4000
    repeat: false
    onTriggered: {
      if (root.setterHandled) return
      setterProcess.running = false
      root.setterError = "wpctl timed out"
      root.setterExited = true
      root.setterExitCode = -1
      root.setterStreamDone = true
      root.finishSetter()
    }
  }

  Timer {
    id: setterRetryTimer
    interval: 800
    repeat: false
    onTriggered: root.enqueue({
      kind: "ids",
      ids: root.retryIds,
      muted: root.retryMuted,
      mode: root.retryMode,
      retry: true
    })
  }

  Process {
    id: setterProcess
    command: ["sh", "-c", ""]
    running: false
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        root.setterOutput = text
        root.setterStreamDone = true
        root.finishSetterIfReady()
      }
    }
    stderr: StdioCollector {
      waitForEnd: true
      onStreamFinished: root.setterError = text
    }
    onExited: function(exitCode) {
      root.setterExitCode = exitCode
      root.setterExited = true
      root.finishSetterIfReady()
    }
  }

  // One release timer. pttDown stops it, so a re-press during the delay never
  // lets it fire. Toggle mode never starts it.
  Timer {
    id: releaseTimer
    repeat: false
    onTriggered: {
      if (root.releaseMuted) root.requestMute(false)
      else root.requestRestore()
    }
  }

  // pactl names every input, including a virtual source Quickshell leaves
  // untyped. Missing or broken pactl falls back to the typed nodes above.
  function listSources(callback) {
    if (pactlProcess.running) {
      callback([])
      return
    }
    root.listCallback = callback
    root.pactlSources = []
    pactlProcess.running = true
  }

  // Parse where the text is complete. onExited only carries the exit code, so
  // whichever arrives first cannot leave the other empty.
  property var pactlSources: []

  Process {
    id: pactlProcess
    command: ["pactl", "list", "sources"]
    running: false
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        var parsed = Model.parsePactlSources(text)
        var states = ({})
        for (var i = 0; i < parsed.length; i++) {
          var source = parsed[i]
          if (!source || source.monitor || !source.name) continue
          states[source.name] = source.muted === true
        }
        root.sourceStates = states
        root.pactlSources = parsed
      }
    }
    onExited: function(exitCode) {
      var sources = exitCode === 0 ? root.pactlSources : []
      root.pactlSources = []
      var callback = root.listCallback
      root.listCallback = null
      if (callback) callback(sources)
    }
  }

  // ---- IPC ----------------------------------------------------------------
  //
  // ShellIpc rather than a bare IpcHandler: the shell answers it on its own
  // socket, so a bind costs one socat round trip (omarchy-shell's direct path)
  // instead of starting a `qs ipc` client per press.

  function pttDown(_arg) {
    // A new press during the delay keeps the microphone as it is, so quick
    // presses cannot blip it shut between them.
    releaseTimer.stop()
    if (root.mode === "toggle") return root.toggleMute(_arg)
    if (root.held) return "ok"
    root.held = true
    if (root.mode === "pushToMute") root.requestMute(true)
    else root.requestOpen()
    return "ok"
  }

  function startRelease(muted, delay) {
    releaseTimer.stop()
    root.releaseMuted = muted
    releaseTimer.interval = delay
    releaseTimer.start()
  }

  function pttUp(_arg) {
    if (!root.held) return ""
    root.held = false
    var plan = Model.releasePlan(root.mode, root.releaseDelayMs)
    if (plan.action === "none") return ""
    if (plan.delay > 0) {
      root.startRelease(plan.action === "mute", plan.delay)
    } else if (plan.action === "mute") {
      root.requestMute(false)
    } else {
      root.requestRestore()
    }
    return "ok"
  }

  function toggleMute(_arg) {
    if (root.defaultMuted) root.requestUnmute()
    else root.requestMute(true)
    return "ok"
  }

  ShellIpc {
    target: Model.PLUGIN_ID
    function pttDown(arg: string): string { return root.pttDown(arg) }
    function pttUp(arg: string): string { return root.pttUp(arg) }
    function toggleMute(arg: string): string { return root.toggleMute(arg) }
  }

  // ---- teardown -----------------------------------------------------------

  Component.onDestruction: {
    var pendingMute = releaseTimer.running && root.releaseMuted
    releaseTimer.stop()
    setterTimeout.stop()
    setterRetryTimer.stop()
    idleCheckTimer.stop()
    bindRetry.stop()
    if (root.boundChord !== "" || root.boundToggleChord !== "") {
      var script = Model.unbindScript([root.boundChord, root.boundToggleChord])
      if (script !== "") Quickshell.execDetached(["hyprctl", "eval", script])
    }
    if (root.mode === "pushToTalk" || pendingMute) {
      // Teardown in push-to-talk mode (or during its pending release mute)
      // mutes at once: the delay must not outlive the plugin.
      var ids = root.lastInputIds.slice()
      var current = root.defaultSource
      if (current && current.id > 0 && ids.indexOf(current.id) === -1) ids.push(current.id)
      var mute = Model.muteScript(ids, true)
      if (mute !== "") Quickshell.execDetached(["sh", "-c", mute])
    } else if (root.mutedByUs.length > 0) {
      // Do not leave a push-to-mute press muting the microphone for good.
      var restore = Model.muteScript(root.mutedByUs, false)
      if (restore !== "") Quickshell.execDetached(["sh", "-c", restore])
    }
    root.mutedByUs = []
    root.boundChord = ""
    root.boundToggleChord = ""
  }
}
