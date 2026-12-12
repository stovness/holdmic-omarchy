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
  // The last applied settings. Kept when the entry disappears, so the
  // service does not fall back to the defaults and mute with no widget.
  property var config: Model.normalize({})
  property bool entryReady: false
  readonly property string mode: config.mode
  readonly property string muteTarget: config.muteTarget
  readonly property bool consumeKey: config.consumeKey
  readonly property int releaseDelayMs: config.releaseDelayMs
  readonly property string keyLabel: Model.keyLabel(config.chord)
  readonly property bool hasKey: config.hasKey

  function findBarEntry() {
    var bar = root.shell && root.shell.barConfig ? root.shell.barConfig : null
    var layout = bar && bar.layout ? bar.layout : null
    if (!layout) return null
    var sections = ["left", "centerBegin", "center", "centerEnd", "tray", "right"]
    for (var s = 0; s < sections.length; s++) {
      var list = layout[sections[s]]
      if (!list || !list.length) continue
      for (var i = 0; i < list.length; i++) {
        var entry = list[i]
        if (entry && String(entry.id || "") === Model.PLUGIN_ID) return entry
      }
    }
    return null
  }

  // ---- state --------------------------------------------------------------

  property bool held: false
  // Toggle mode: true while the key has been pressed an odd number of times.
  // It starts, and always ends, false (muted); a settings change, a mode or
  // key change, a Hyprland reload and teardown all clear it.
  property bool toggleOn: false
  // Push-to-talk: a release that is still being honoured. True through the
  // release delay and until the release mute is confirmed (or has failed), so
  // the widget can keep saying HELD while the microphone really is open.
  property bool releasePending: false
  readonly property bool releasing: root.releasePending && !root.held
    && root.mode !== "toggle" && !root.tearingDown
  // False when the key could not be registered, so the widget can say why.
  property bool bindsOk: true
  property string bindError: ""
  property string lastError: ""
  // The chords currently registered, so a settings change can unbind them.
  property string boundChord: ""
  // Chords an earlier cycle tried to remove but could not verify; every new
  // cycle unbinds them again (L3).
  property var pendingUnbind: []
  // Legacy toggle-key cleanup (L-B): the chord, and the one-shot binds read.
  property string legacyToggleChord: ""
  property bool legacyCleanupDone: false
  property string legacyBindsOutput: ""
  property bool legacyBindsStreamDone: false
  property int legacyBindsExitCode: -2
  // The toggle session's book: the identity snapshot taken at the press, the
  // ids opened since, and whether the toggle-on open has run. Every decision
  // that changes it lives in HoldMicModel.js.
  property var book: Model.emptyBook()
  // The default input last acted on, so a default change can mute the former
  // one. It only advances once that change has been handled.
  property int knownDefaultId: 0
  property string knownDefaultName: ""
  property int enforceAttempt: 0
  // Consecutive failed pactl listings; drives the capped listing backoff (L-A).
  property int listFailures: 0
  // Re-mute loop bookkeeping: how often each input was found live while idle,
  // when we warned about it, and how long to hold off before trying again.
  property var remuteCounts: ({})
  property var remuteWarned: ({})
  // Per input name: epoch ms until the next idle re-mute may run for it (NB-4).
  property var remuteHolds: ({})
  // Epoch ms of an orphan pttUp, so a press delivered after its release is
  // recognised as a finished tap and does not open the mic (L1).
  property real orphanUpAt: 0
  // Monotonic intent counter. Bumped on every press, release, settings change
  // and teardown; every deferred action captures it and is dropped if it is no
  // longer current.
  property int intentGeneration: 0
  // The settings key of the last real change; shell.barConfig is re-emitted
  // with equivalent contents all the time, and that must not bump intent.
  property string appliedSettingsKey: ""
  property bool tearingDown: false
  property real releaseDeadline: 0
  property int releaseGeneration: 0
  // "release" while the mute that follows a release may still sound. Cleared
  // by a settings change, a new press and teardown.
  property string releaseSound: ""
  property int retryGeneration: 0
  property int setterGeneration: 0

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

  // The same target-set state the widget shows: typed nodes from PipeWire,
  // the default from UntypedInput, other untyped audio sources from the last
  // confirmed pactl listing, and an unread one counted live.
  readonly property var defaultRow: root.defaultSource ? ({
    id: root.defaultSource.id,
    name: String(root.defaultSource.name || ""),
    muted: root.defaultKnown ? root.defaultMuted : false
  }) : null

  readonly property var inputRows: {
    var rows = []
    var states = root.sourceStates || ({})
    var defName = root.defaultSource ? String(root.defaultSource.name || "") : ""
    var seen = []
    for (var i = 0; i < root.deviceNodes.length; i++) {
      var node = root.deviceNodes[i]
      if (!node || node.isStream || node.isSink) continue
      var name = String(node.name || "")
      if (name === "" || Model.isMonitorSourceName(name)) continue
      if (node.audio) {
        rows.push({ id: node.id, name: name, muted: node.audio.muted === true, monitor: false })
        seen.push(name)
        continue
      }
      if (root.defaultSource && name === defName) {
        rows.push({
          id: node.id, name: name,
          muted: root.defaultKnown ? root.defaultMuted : false, monitor: false
        })
        seen.push(name)
        continue
      }
      // The pactl listing is the membership source, so a node with no audio
      // object and no usable type is still a real input when the listing
      // names it. Only audio ids are ever published, so no driver row.
      var known = Object.prototype.hasOwnProperty.call(states, name)
      if (!Model.isUntypedSourceNode(node) && !known) continue
      rows.push({
        id: node.id, name: name,
        muted: known ? states[name] === true : false,
        monitor: false
      })
      seen.push(name)
    }
    if (root.defaultSource && root.defaultSource.id > 0 && seen.indexOf(defName) === -1)
      rows.push({
        id: root.defaultSource.id, name: defName,
        muted: root.defaultKnown ? root.defaultMuted : false, monitor: false
      })
    return rows
  }

  readonly property bool targetMuted: Model.targetMuted(root.inputRows, root.muteTarget, root.defaultRow)
  // The live target ids. Unlike targetMuted this changes when one live input is
  // replaced by another, so an outside unmute is never missed (L2).
  readonly property string liveKey: Model.liveIdsKey(
    Model.targetRows(root.inputRows, root.muteTarget, root.defaultRow))

  // ---- bind registration --------------------------------------------------

  // Settings are only known once the host hands over a bar entry for this
  // widget. Without one, keep the last applied config and stay off the mic.
  property bool settingsReady: false

  Component.onCompleted: {
    root.refreshEntry()
    sourceEvents.running = true
  }
  onShellChanged: root.refreshEntry()
  onEntryChanged: root.refreshEntry()

  function refreshEntry() {
    if (root.tearingDown) return
    var entry = root.findBarEntry()
    if (!entry) {
      if (!root.entryReady) return
      root.entryReady = false
      root.settingsReady = false
      root.bindPaused = false
      bindPauseTimer.stop()
      // The widget is gone; mute safely before the binds disappear (N-L1).
      root.bumpIntent()
      root.held = false
      root.toggleOn = false
      releaseTimer.stop()
      root.releaseSound = ""
      root.requestReleaseMute()
      root.unbindNow()
      return
    }
    if (!root.entryReady) {
      root.entryReady = true
      root.settingsReady = true
      root.config = Model.normalize(entry)
      root.appliedSettingsKey = Model.settingsKey(entry)
      // L-B: a toggle-key bind from an older build is unbound only when the
      // binds list shows a HoldMic bind on it, then the key is dropped.
      root.legacyToggleChord = Model.legacyToggleChord(entry)
      if (root.legacyToggleChord !== "" && !root.legacyCleanupDone)
        root.startLegacyCleanup()
      root.bindPaused = false
      root.requestBinds(0)
      root.enforceIdle()
      return
    }
    root.applyEntry(entry)
  }

  // One settings path, used by the barConfig handler above and by the widget.
  // The shell only refreshes a service's barConfig in syncPluginApis(), not
  // when updateEntryInline() persists shell.json, so a card click reaches the
  // service here first. The settings key folds the equivalent re-emissions
  // that follow (the config storm).
  function applyEntry(entry) {
    if (root.tearingDown || !root.settingsReady) return
    if (!entry || typeof entry !== "object") return
    var key = Model.settingsKey(entry)
    if (key === root.appliedSettingsKey) {
      // A sound choice is not a new intent: it must not mute the microphone.
      // Keep the service's copy current so the next transition plays it.
      if (Model.soundKey(entry) !== Model.soundKey(root.config))
        root.config = Model.normalize(entry)
      return
    }
    root.config = Model.normalize(entry)
    root.appliedSettingsKey = key
    root.handleIntentChange()
    root.requestBinds(150)
    root.enforceIdle()
  }

  // One whole-script timeout, then a second run after an orphaned wpctl could
  // have landed (M4/N-M4). The second sleep outlasts the 2 s per-id timeout.
  function execTeardownMute(script) {
    Quickshell.execDetached(["timeout", "-s", "KILL", "3", "sh", "-c", script])
    Quickshell.execDetached(["timeout", "-s", "KILL", "6", "sh", "-c",
      "sleep 2.5; " + script])
  }

  // Detached unbind of chords that must not survive the current state. The
  // chords stay in pendingUnbind so a later cycle tries again (N-L4).
  function unbindDetached(chords) {
    root.rememberPending(chords)
    var script = Model.unbindScript(chords)
    if (script !== "") Quickshell.execDetached(["hyprctl", "eval", script])
  }

  function unbindNow() {
    root.unbindDetached([root.boundChord, root.config.chord, root.evalChord])
    root.boundChord = ""
  }

  // L-B: read the binds once. The legacy chord is unbound only if it carries
  // a HoldMic-signed bind; then toggleKey is dropped through merged.
  function startLegacyCleanup() {
    if (root.tearingDown || root.legacyCleanupDone || legacyBindsProcess.running) return
    root.legacyBindsOutput = ""
    root.legacyBindsStreamDone = false
    root.legacyBindsExitCode = -2
    legacyBindsProcess.running = true
  }

  function finishLegacyCleanup() {
    if (root.tearingDown || root.legacyCleanupDone) return
    if (!root.legacyBindsStreamDone || root.legacyBindsExitCode === -2) return
    if (root.legacyBindsExitCode !== 0) return
    root.legacyCleanupDone = true
    var legacy = root.legacyToggleChord
    if (legacy !== ""
        && Model.normalizeChord(legacy) !== Model.normalizeChord(root.config.chord)
        && Model.bindHasHoldMic(root.legacyBindsOutput, legacy)) {
      // One-shot: do not add it to pendingUnbind, or every later cycle would
      // remove a user bind the user puts on that chord after the upgrade.
      var legacyUnbind = Model.unbindScript([legacy])
      if (legacyUnbind !== "") Quickshell.execDetached(["hyprctl", "eval", legacyUnbind])
    }
    root.dropLegacyToggleKey()
  }

  function dropLegacyToggleKey() {
    if (!root.settingsReady) return
    var entry = root.findBarEntry()
    if (!entry) return
    if (!root.shell || typeof root.shell.updateEntryInline !== "function") return
    root.shell.updateEntryInline(Model.PLUGIN_ID, Model.merged(entry))
  }

  Process {
    id: legacyBindsProcess
    command: ["timeout", "3", "hyprctl", "-j", "binds"]
    running: false
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        root.legacyBindsOutput = text
        root.legacyBindsStreamDone = true
        root.finishLegacyCleanup()
      }
    }
    onExited: function(exitCode) {
      root.legacyBindsExitCode = exitCode
      root.finishLegacyCleanup()
    }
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
  property bool bindTimedOut: false
  property int bindFailures: 0
  property string lastLoggedChord: ""

  function requestBinds(delay) {
    if (root.tearingDown) return
    root.bindWanted = true
    if (root.bindPaused || root.bindRunning) return
    bindDebounce.interval = delay === undefined ? 150 : delay
    bindDebounce.restart()
  }

  function startBinds() {
    if (root.tearingDown) return
    bindDebounce.stop()
    if (!root.settingsReady || root.bindRunning || root.bindPaused) return
    // A rebind removes the release half; a held key would lose its release.
    root.rebindIntent()
    root.bindTimedOut = false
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
    // A retried attempt also replaces the release half; do not strand a hold.
    root.rebindIntent()
    root.bindAttempts += 1
    var script = Model.bindScript({
      chord: root.config.chord,
      oldChord: root.boundChord,
      unbindMore: root.pendingUnbind,
      consumeKey: root.consumeKey,
      mode: root.mode
    })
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
    root.bindTimedOut = false
    bindEvalTimeout.restart()
    root.evalVerify = verify === true
    root.evalChord = root.config.chord
    root.evalMode = root.mode
    root.evalOutput = ""
    root.evalError = ""
    evalProcess.command = ["hyprctl", "eval", script]
    evalProcess.running = true
  }

  property bool evalVerify: false
  property string evalChord: ""
  property string evalMode: "pushToTalk"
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
      bindEvalTimeout.stop()
      if (root.tearingDown || root.bindTimedOut) return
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
    if (root.tearingDown || !root.bindRunning) return
    if (bindsProcess.running) {
      // The previous read has not been reaped yet; retry rather than latch.
      root.verifyAttempts += 1
      if (root.verifyAttempts > 4) {
        root.bindFailed("Hyprland's bind list is still busy")
        return
      }
      verifyTimer.interval = 160
      verifyTimer.restart()
      return
    }
    root.bindTimedOut = false
    bindBindsTimeout.restart()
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
    // The chord and the description both matter: a bind left by the other
    // mode on another chord is not proof that this registration worked (L3).
    var wanted = root.evalMode === "toggle"
      ? "HoldMic toggle (press)" : "HoldMic push-to-talk (press)"
    var ipc = Model.PLUGIN_ID + " pttDown"
    return Model.bindPresentJson(root.bindsOutput, root.evalChord, wanted, ipc)
  }

  function finishBindsCheck() {
    bindBindsTimeout.stop()
    if (root.tearingDown || root.bindTimedOut) return
    if (!root.settingsReady) {
      // The entry vanished between the eval landing and this check; the bind
      // has no owner now, so unbind it here too (NB-3). Both stream and exit
      // callbacks can land: only the first may unbind (NB-A).
      if (root.bindsChecked) return
      root.bindsChecked = true
      root.unbindDetached([root.evalChord])
      root.finishBindCycle()
      return
    }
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
    if (!root.settingsReady) {
      // The entry vanished while this eval was landing; remove it now.
      root.unbindDetached([root.evalChord])
      root.finishBindCycle()
      return
    }
    if (root.bindPaused) {
      root.rememberPending([root.evalChord])
      root.finishBindCycle()
      return
    }
    // Superseded by a different chord or mode: let the queued cycle log that
    // one instead of this stale registration.
    if (root.bindWanted
        && (root.config.chord !== root.evalChord || root.mode !== root.evalMode)) {
      root.rememberPending([root.evalChord])
      root.finishBindCycle()
      return
    }
    root.boundChord = root.evalChord
    root.pendingUnbind = []
    root.bindsOk = true
    root.bindError = ""
    root.bindFailures = 0
    if (root.lastLoggedChord !== root.evalChord) {
      console.info("HoldMic: shortcut registered: " + root.evalChord)
      root.lastLoggedChord = root.evalChord
    }
    root.finishBindCycle()
  }

  function bindCleared() {
    if (root.bindPaused) {
      root.rememberPending([root.boundChord, root.evalChord])
      root.finishBindCycle()
      return
    }
    root.boundChord = ""
    root.pendingUnbind = []
    root.bindsOk = true
    root.bindError = ""
    root.bindFailures = 0
    root.lastLoggedChord = ""
    root.finishBindCycle()
  }

  function bindFailed(message) {
    root.rememberPending([root.evalChord])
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
    console.warn("HoldMic: could not register the shortcut: " + message)
    root.bindFailures += 1
    if (root.bindFailures <= 3) bindRetry.restart()
    root.finishBindCycle()
  }

  function rememberPending(chords) {
    var list = Array.isArray(chords) ? chords : [chords]
    for (var i = 0; i < list.length; i++) {
      var chord = String(list[i] || "")
      if (chord === "" || root.pendingUnbind.indexOf(chord) !== -1) continue
      var next = root.pendingUnbind.slice()
      next.push(chord)
      root.pendingUnbind = next
    }
  }

  function finishBindCycle() {
    verifyTimer.stop()
    bindEvalTimeout.stop()
    bindBindsTimeout.stop()
    root.bindRunning = false
    if (root.bindPaused) {
      // A bind that landed while the capture was starting must not survive it.
      root.bindWanted = false
      root.rememberPending([root.boundChord, root.evalChord])
      var pausedScript = Model.unbindScript([root.boundChord, root.evalChord])
      if (pausedScript !== "") Quickshell.execDetached(["hyprctl", "eval", pausedScript])
      root.boundChord = ""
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
    // The release half is about to disappear; a held key is muted first.
    root.rebindIntent()
    root.bindPaused = true
    bindPauseTimer.restart()
    root.bindWanted = false
    bindDebounce.stop()
    verifyTimer.stop()
    root.rememberPending([root.boundChord, root.config.chord])
    var script = Model.unbindScript([root.boundChord, root.config.chord])
    if (script !== "") Quickshell.execDetached(["hyprctl", "eval", script])
    root.boundChord = ""
  }

  function resumeBinds() {
    bindPauseTimer.stop()
    root.bindPaused = false
    root.requestBinds(200)
  }

  // A capture that is never cancelled (its widget was destroyed) must not
  // leave binds paused forever.
  Timer {
    id: bindPauseTimer
    interval: 30000
    repeat: false
    onTriggered: {
      if (root.tearingDown || !root.bindPaused) return
      console.warn("HoldMic: shortcut capture did not resume binds; resuming")
      root.resumeBinds()
    }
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

  // hyprctl can hang; a stuck eval or binds read must not latch the cycle.
  Timer {
    id: bindEvalTimeout
    interval: 4000
    repeat: false
    onTriggered: {
      if (root.tearingDown || root.bindTimedOut) return
      root.bindTimedOut = true
      evalProcess.running = false
      console.warn("HoldMic: hyprctl eval timed out")
      root.bindFailed("hyprctl timed out")
    }
  }

  Timer {
    id: bindBindsTimeout
    interval: 4000
    repeat: false
    onTriggered: {
      if (root.tearingDown || root.bindTimedOut) return
      root.bindTimedOut = true
      bindsProcess.running = false
      console.warn("HoldMic: hyprctl binds timed out")
      root.bindFailed("hyprctl timed out")
    }
  }

  // A config reload rebuilds every bind from the files, so ours are gone.
  // Wait for it to settle before registering again.
  Connections {
    target: Hyprland
    function onRawEvent(event) {
      if (!event || event.name !== "configreloaded") return
      if (!root.settingsReady) return
      root.rebindIntent()
      root.rememberPending([root.boundChord])
      root.boundChord = ""
        root.requestBinds(250)
      root.enforceIdle()
    }
  }

  // A settings or config change is a new intent. A held key would never see
  // its release, so mute now; a pending release keeps the time it had left.
  // A toggle-on never survives: every settings change, mode switch, key
  // change and reload ends muted.
  function handleIntentChange() {
    root.bumpIntent()
    enforceRetryTimer.stop()
    // A held-back idle check must not delay the new intent's re-mute (L3).
    idleCheckTimer.stop()
    root.nodeRefreshQueued = false
    root.enforceAttempt = 0
    root.remuteCounts = ({})
    root.remuteWarned = ({})
    root.remuteHolds = ({})
    var wasToggledOn = root.toggleOn
    root.toggleOn = false
    // A pending release belongs to the transition the old settings had; the
    // mute it causes is not the user's release any more, so it stays silent.
    root.releaseSound = ""
    if (root.mode === "toggle") root.releasePending = false
    if (root.held) {
      root.held = false
      root.releasePending = true
      root.requestReleaseMute()
    } else if (releaseTimer.running) {
      root.startRelease(Math.max(0, root.releaseDeadline - Date.now()))
    } else if (wasToggledOn) {
      // A toggle that was on must close everything it opened before the new
      // target can hide them (M2).
      root.closeMute("")
    }
  }

  // A device appeared or went while we are idle: a new input must not be left
  // open, and it bypasses any backoff hold on another input (NB-4). A mute
  // change on an existing input reaches the liveKey handler below. While
  // toggle is on, a genuinely new input follows that state and is opened.
  property bool nodeRefreshQueued: false
  onDeviceNodesChanged: {
    root.scheduleIdleCheck(true)
    root.hotplugOpen()
  }
  // A default change is separate: with the default as target the former one
  // is no longer the target and is muted, while the new one only follows the
  // toggle if it is a new device.
  onDefaultSourceChanged: {
    root.scheduleIdleCheck(true)
    root.hotplugDefaultChange()
  }
  onDefaultKnownChanged: root.scheduleIdleCheck()
  // Any change in the set of live target ids, even while the target stays
  // live, re-arms the strict idle check (L2). A change to fully muted needs
  // none; reading liveKey itself avoids the targetMuted evaluation order.
  onLiveKeyChanged: if (root.liveKey !== "") root.scheduleIdleCheck()

  function liveTargetNames() {
    var rows = Model.targetRows(root.inputRows, root.muteTarget, root.defaultRow)
    var names = []
    for (var i = 0; i < rows.length; i++)
      if (rows[i] && rows[i].muted !== true) names.push(String(rows[i].name || ""))
    return names
  }

  function scheduleIdleCheck(bypass) {
    var wait = bypass === true
      ? 150
      : Model.nextRemuteWait(root.liveTargetNames(), root.remuteHolds, Date.now())
    if (root.nodeRefreshQueued) {
      // A shorter wait (a press reset the counters, or a hotplug bypassed a
      // hold) must replace an armed longer one (L3).
      if (wait < idleCheckTimer.interval) {
        idleCheckTimer.interval = wait
        idleCheckTimer.restart()
      }
      return
    }
    root.nodeRefreshQueued = true
    idleCheckTimer.interval = wait
    idleCheckTimer.restart()
  }

  Timer {
    id: idleCheckTimer
    interval: 150
    repeat: false
    onTriggered: {
      if (root.tearingDown) return
      root.nodeRefreshQueued = false
      root.refreshSourceStates()
      root.enforceIdle()
    }
  }

  // Reset the re-mute counters once the idle state has stayed muted.
  Timer {
    id: remuteResetTimer
    interval: 30000
    repeat: true
    running: root.settingsReady && root.targetMuted && !root.held && !releaseTimer.running
    onTriggered: {
      if (root.tearingDown) return
      root.remuteCounts = ({})
      root.remuteWarned = ({})
      root.remuteHolds = ({})
    }
  }

  function noteRemute(ids) {
    var counts = ({})
    var warned = ({})
    var holds = ({})
    for (var k in root.remuteCounts) counts[k] = root.remuteCounts[k]
    for (var w in root.remuteWarned) warned[w] = root.remuteWarned[w]
    for (var h in root.remuteHolds) holds[h] = root.remuteHolds[h]
    var now = Date.now()
    for (var i = 0; i < ids.length; i++) {
      var name = root.entryNames[ids[i]]
      if (!name) continue
      var count = (counts[name] || 0) + 1
      counts[name] = count
      if (Model.remuteShouldWarn(count) && !warned[name]) {
        warned[name] = true
        console.warn("HoldMic: " + name + " keeps being unmuted while idle; backing off")
      }
      var backoff = Model.remuteBackoffMs(count)
      if (backoff > 0) holds[name] = now + backoff
    }
    root.remuteCounts = counts
    root.remuteWarned = warned
    root.remuteHolds = holds
  }

  function remuteHeld(name) {
    var until = root.remuteHolds[String(name || "")] || 0
    return until > Date.now()
  }

  // The last pactl listing as membership. On the real shell a non-default
  // source node can carry no audio object and no usable type, so the listing
  // is the only source that sees every real source. Monitors are dropped
  // inside the model.
  function sourceListing() {
    var out = []
    var states = root.sourceStates || ({})
    for (var name in states)
      out.push({ name: String(name), muted: states[name] === true })
    return out
  }

  // The one audio input list: listing sources, typed or untyped audio nodes,
  // and the default, without monitors, drivers, video or MIDI.
  function currentInputEntries() {
    return Model.audioInputs(root.sourceListing(), root.deviceNodes,
      root.defaultSource, root.defaultKnown ? root.defaultMuted : false)
  }

  // Node liveness for the opened record. This is deliberately broader than
  // the input list: it only proves an opened id still belongs to its node, so
  // a listing that shrank can never turn a live opened input into a leak.
  function liveNodeEntries() {
    return Model.liveNodes(root.deviceNodes, root.defaultSource)
  }

  function defaultId() {
    var current = root.defaultSource
    return current && current.id > 0 ? Number(current.id) : 0
  }

  function noteCurrentDefault() {
    var current = root.defaultSource
    if (!current || !(current.id > 0)) return
    root.knownDefaultId = Number(current.id)
    root.knownDefaultName = String(current.name || "")
  }

  // The one close path: Toggle off, a push-to-talk release, a settings or mode
  // change while toggled on, and teardown. The model prunes the record to ids
  // that are still the same live node and returns the target plus the opened
  // ids that remain.
  function closePlan() {
    var plan = Model.bookClose(root.book, root.currentInputEntries(),
      root.liveNodeEntries(), root.muteTarget, root.defaultId())
    root.book = plan.book
    return plan.ids
  }

  function closeMute(sound) {
    root.enqueue({ kind: "ids", ids: root.closePlan(), muted: true,
      retry: false, sound: sound })
  }

  // A device appeared or went. While toggle is on, a genuinely new input
  // follows the toggle (all-input target only); every input that was already
  // there, or that shares a name with one, keeps its mute. The model extends
  // the snapshot whatever the target, so a mic seen during the session cannot
  // be unmuted by a later default change (M1).
  function hotplugOpen() {
    if (root.tearingDown || !root.settingsReady) return
    var plan = Model.bookAfterDevice(root.book, root.currentInputEntries(),
      root.liveNodeEntries(), root.mode, root.toggleOn, root.muteTarget)
    root.book = plan.book
    if (plan.openIds.length === 0) return
    root.enqueue({ kind: "ids", ids: plan.openIds, muted: false, retry: false })
  }

  // The default source changed. With the default as target the former default
  // is muted and stays in the record until that mute confirms; a new default
  // that is already live joins the record, while a muted one keeps its mute.
  // With every input as target this is an ordinary device change. A transient
  // null default advances nothing (L6).
  function hotplugDefaultChange() {
    if (root.tearingDown) return
    var current = root.defaultSource
    var newId = current && current.id > 0 ? Number(current.id) : 0
    var newName = current ? String(current.name || "") : ""
    if (!(newId > 0)) return
    var oldId = root.knownDefaultId
    var oldName = root.knownDefaultName
    root.knownDefaultId = newId
    root.knownDefaultName = newName
    if (!root.settingsReady) return
    var plan = Model.bookAfterDefault(root.book, root.currentInputEntries(),
      root.liveNodeEntries(), oldId, oldName, newId, root.mode, root.toggleOn,
      root.muteTarget)
    root.book = plan.book
    if (plan.muteIds.length > 0) {
      root.cancelUnmuteRetry(plan.muteIds)
      root.enqueue({ kind: "ids", ids: plan.muteIds, muted: true,
        retry: false, force: true, park: plan.parkMute === true })
    }
    if (plan.openIds.length > 0)
      root.enqueue({ kind: "ids", ids: plan.openIds, muted: false, retry: false })
  }

  // A pending unmute retry for an input that is about to be muted would undo
  // that mute a moment later. Drop only those ids: other failed opens keep
  // their retry (L7).
  function cancelUnmuteRetry(ids) {
    if (root.retryMuted !== false) return
    var drop = Model.unionIds(ids, [])
    var left = Model.withoutIds(root.retryIds, drop)
    root.retryIds = left
    if (left.length === 0) setterRetryTimer.stop()
    var queue = []
    for (var q = 0; q < root.actionQueue.length; q++) {
      var action = root.actionQueue[q]
      if (action.kind === "ids" && action.retry === true && action.muted === false) {
        action.ids = Model.withoutIds(action.ids, drop)
        if (action.ids.length === 0) continue
      }
      queue.push(action)
    }
    root.actionQueue = queue
  }

  function enforceIdle(retry) {
    if (root.tearingDown || !root.settingsReady) return
    if (retry !== true) root.enforceAttempt = 0
    // Strict idle: muted whenever push-to-talk is not held and no release
    // delay is pending, or whenever toggle is off. A live target input (from
    // outside or hotplug) needs a mute.
    if (!Model.idleMuteNeeded(root.mode, root.toggleOn, root.held,
        releaseTimer.running, root.targetMuted)) return
    if (root.enforceQueued) return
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
  // One idle-enforcement action at a time; a burst of device changes folds
  // into the action already queued.
  property bool enforceQueued: false
  // name -> muted for every non-monitor source, from the last pactl list.
  // The widget uses it for sources Quickshell cannot type.
  property var sourceStates: ({})
  // id -> name from the last input listing, so an action can update the
  // untyped sources' published state without another listing.
  property var entryNames: ({})

  // Push-to-talk held: open every input, not just the ones this plugin muted.
  // The press is the transition the open sound belongs to.
  function requestOpen() {
    var generation = root.intentGeneration
    // List first: a node-only list can collapse to the default on the real
    // shell. A release or a new intent while the listing runs drops the open;
    // the release mute still closes what it can see.
    root.listSources(function() {
      if (root.tearingDown || root.mode === "toggle" || !root.held) return
      if (!root.intentCurrent(generation)) return
      var entries = root.currentInputEntries()
      var ids = Model.toggleOpenIds(entries, root.muteTarget, root.defaultId())
      root.book = Model.bookOpen(root.book, entries, ids)
      root.enqueue({ kind: "ids", ids: ids, muted: false, retry: false, sound: "press" })
    })
  }

  function bumpIntent() {
    root.intentGeneration += 1
  }

  // A pure rebind replaces the release half; a held push-to-talk key must be
  // muted first (N-L8). A toggle-on must not survive a rebind either, since
  // the bind it belongs to is about to be replaced.
  function rebindIntent() {
    if (root.held) root.handleIntentChange()
    else if (root.toggleOn) root.handleIntentChange()
  }

  function intentCurrent(generation) {
    return Model.intentValid(generation, root.intentGeneration, root.tearingDown)
  }

  function safeMuteAction(action) {
    return Model.safeMuteAction(root.mode, root.toggleOn, root.held,
      releaseTimer.running, action.kind, action.muted === true)
  }

  // A queued toggle action must still be the current intent and match the
  // state it was created for. This is re-checked after the listing too.
  function toggleActionCurrent(action) {
    return Model.toggleActionValid(root.mode, root.toggleOn, action.on === true,
      action.generation, root.intentGeneration, root.tearingDown)
  }

  function enqueue(action) {
    if (root.tearingDown) return
    action.generation = root.intentGeneration
    root.actionQueue.push(action)
    root.runQueue()
  }

  function runQueue() {
    if (root.tearingDown || root.busy || root.actionQueue.length === 0) return
    var action = root.actionQueue.shift()
    if (action.kind === "toggle") {
      if (!root.toggleActionCurrent(action)) {
        root.finishAction()
        return
      }
      root.busy = true
      root.applyToggle(action)
      return
    }
    if (!root.intentCurrent(action.generation)) {
      // A stale safe-state mute is still the right outcome: push-to-talk is
      // idle, so let it run rather than lose the mute to an unrelated bump.
      if (!root.safeMuteAction(action)) {
        if (action.kind === "enforce") {
          root.enforceQueued = false
          root.enforceIdle()
        }
        root.finishAction()
        return
      }
    }
    root.busy = true
    if (action.kind === "enforce") {
      root.enforceQueued = false
      if (root.muteTarget === "defaultInput") {
        var source = root.defaultSource
        if (!source || !(source.id > 0) || (root.defaultKnown && root.defaultMuted)) {
          root.finishAction()
          return
        }
        if (root.remuteHeld(String(source.name || ""))) {
          // This input is in its own backoff; check again when it expires.
          root.scheduleIdleCheck()
          root.finishAction()
          return
        }
        if (String(source.name || "") !== "") {
          var known = ({})
          for (var k in root.entryNames) known[k] = root.entryNames[k]
          known[source.id] = String(source.name || "")
          root.entryNames = known
        }
        root.noteRemute([source.id])
        root.setMute([source.id], true)
        return
      }
      root.listSources(function(sources) {
        if (!root.intentCurrent(action.generation) && !root.safeMuteAction(action)) {
          root.finishAction()
          return
        }
        root.applyEnforce(sources)
      })
      return
    }
    if (action.kind === "ids") {
      root.setMute(action.ids, action.muted, action.retry === true, action.sound,
        action.force === true, action.park === true)
      return
    }
    // An action this build does not know must not wedge the queue.
    root.finishAction()
  }

  function finishAction() {
    if (root.tearingDown) return
    root.busy = false
    root.runQueue()
    // The release is over once its mutes have all confirmed (or failed).
    // Anything still live then reads LIVE, which is the honest answer.
    if (!root.busy && root.actionQueue.length === 0) root.releasePending = false
  }

  // A toggle press is one intent: open every target while toggled on, close
  // every target while toggled off. On lists first: the listing is the
  // membership source, and the press snapshot is re-taken once it returns so
  // every real source is known and opened. Off uses the one close path.
  function applyToggle(action) {
    if (action.on === true) {
      root.listSources(function() {
        if (!root.toggleActionCurrent(action)) {
          root.finishAction()
          return
        }
        var entries = root.currentInputEntries()
        root.book = Model.bookTogglePress(root.book, entries)
        var ids = Model.toggleOpenIds(entries, root.muteTarget, root.defaultId())
        root.book = Model.bookOpen(root.book, entries, ids)
        if (ids.length === 0) {
          root.book = Model.bookMarkReady(root.book)
          root.hotplugOpen()
          root.finishAction()
          return
        }
        root.setMute(ids, false, false, action.sound)
      })
      return
    }
    var ids = root.closePlan()
    if (ids.length === 0) {
      root.finishAction()
      return
    }
    root.setMute(ids, true, false, action.sound)
  }

  // The last check before a mute is issued. A released key with a delay
  // pending owns the mute, push-to-talk is open while held, and toggle is
  // open while on; none of those may be muted by an idle action queued earlier.
  function mutedActionAllowed() {
    return Model.muteAllowed(root.mode, root.toggleOn, root.held, releaseTimer.running)
  }

  // Enforcement uses the fresh listing for membership and mute state; the
  // model drops monitors and anything the listing does not name that is not a
  // typed or untyped audio node.
  function inputEntries(sources) {
    var entries = Model.audioInputs(sources, root.deviceNodes, root.defaultSource,
      root.defaultKnown ? root.defaultMuted : false)
    var names = ({})
    for (var i = 0; i < entries.length; i++) names[entries[i].id] = entries[i].name
    root.entryNames = names
    return entries
  }

  // Push-to-talk idle: the one close path mutes the inputs the press opened
  // plus the current target. The trigger is passed only by a real release, so
  // a settings-change mute stays silent.
  function requestReleaseMute(trigger) {
    root.closeMute(trigger === "release" ? "release" : "")
  }

  // Idle in push-to-talk with allInputs: mute whichever target inputs are
  // live, including one that just appeared.
  function applyEnforce(sources) {
    // The list is asynchronous: a press or a release can land
    // while it runs. Re-check before muting.
    if (!root.mutedActionAllowed()) {
      root.finishAction()
      return
    }
    var entries = root.inputEntries(sources)
    var listFailed = root.pactlLastExitCode !== 0
    if (listFailed) root.scheduleListRetry()
    var ids = Model.mutableByHold(
      Model.inputsToMute(entries, "allInputs", root.defaultRow),
      root.entryNames, root.remuteHolds, Date.now())
    if (ids.length === 0) {
      // A pending hold is retried at its expiry; a failed listing has its own
      // backoff. With neither, do not loop every 150 ms (L-A).
      var wait = Model.nextRemuteWait(root.liveTargetNames(), root.remuteHolds, Date.now())
      if (!listFailed && wait > 150) root.scheduleIdleCheck()
      root.finishAction()
      return
    }
    root.noteRemute(ids)
    root.setMute(ids, true)
  }

  // Every mute path converges here. The sound trigger rides along so a
  // confirmed transition can play once it is real.
  function setMute(ids, muted, isRetry, sound, force, park) {
    // Drop one that is no longer allowed
    // instead of muting a held or release-pending microphone. An unmute has
    // the opposite rule: it may only run while the key is still held, so a
    // queued open or a late retry cannot reopen a released mic.
    if (muted === false && !Model.unmuteAllowed(root.mode, root.toggleOn, root.held)) {
      root.finishAction()
      return
    }
    // A forced former-default mute must not land on the input that is the
    // default again by the time it runs (a flap A to B to A, L6).
    if (force === true) {
      ids = Model.forceMuteIds(ids, root.defaultId(), root.toggleOn)
      if (ids.length === 0) {
        root.finishAction()
        return
      }
    }
    // A former default's mute is not the user's target any more, so it is
    // allowed while toggle is still on (force).
    if (muted === true && force !== true && !root.mutedActionAllowed()) {
      root.finishAction()
      return
    }
    var script = Model.muteScript(ids, muted)
    if (script === "") {
      root.finishAction()
      return
    }
    root.setterGeneration = root.intentGeneration
    root.setterSound = String(sound || "")
    root.setterIds = Array.isArray(ids) ? ids.slice() : []
    root.setterMuted = muted === true
    root.setterRetry = isRetry === true
    root.setterForce = force === true
    root.setterPark = park === true
    root.setterHandled = false
    root.setterStreamDone = false
    root.setterExited = false
    root.setterExitCode = -1
    root.setterOutput = ""
    root.setterError = ""
    // One timeout around the whole set: a stalled wpctl cannot leave the
    // script (or its children) running past it (M4).
    setterProcess.command = ["timeout", "-s", "KILL", "3", "sh", "-c", script]
    setterProcess.running = true
    setterTimeout.restart()
  }

  property var setterIds: []
  property string setterSound: ""
  property bool setterMuted: true
  property bool setterRetry: false
  property bool setterForce: false
  property bool setterPark: false
  property bool setterHandled: true
  property bool setterStreamDone: false
  property bool setterExited: false
  property int setterExitCode: -1
  property string setterOutput: ""
  property string setterError: ""
  property var retryIds: []
  property bool retryMuted: true
  property bool retryForce: false
  property bool retryPark: false
  property string retrySound: ""

  // Only untyped sources are published here; a typed node's live audio.muted
  // is the truth and must not be shadowed by a copy.
  function untypedNames(ids) {
    var names = ({})
    for (var i = 0; i < ids.length; i++) {
      var id = ids[i]
      var name = root.entryNames[id]
      if (!name && root.book.openedNames) name = root.book.openedNames[id]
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
    if (root.setterHandled || root.tearingDown) return
    root.setterHandled = true
    setterTimeout.stop()
    // Copy everything the retry needs before finishing the action: startBinds
    // and the next queued action overwrite these fields (L4).
    var exitCode = root.setterExitCode
    var ids = root.setterIds.slice()
    var muted = root.setterMuted
    var wasRetry = root.setterRetry
    var wasForced = root.setterForce
    var wasParked = root.setterPark
    var generation = root.setterGeneration
    var sound = root.setterSound
    var result = Model.parseMuteResults(root.setterOutput, ids)
    var entries = root.currentInputEntries()
    var live = root.liveNodeEntries()
    var settle = Model.settleEntries(entries, root.book, live)
    // Only a real audio input can be a real failure. An id whose node has gone
    // is dropped from the record instead of being reported or retried (M3).
    var failed = Model.failedLiveIds(ids, result, settle)
    var next = Model.applyMuteResults(root.sourceStates, root.untypedNames(ids),
      ids, muted, result)
    if (next !== root.sourceStates) root.sourceStates = next
    // Per id, never all or nothing: confirmed and vanished ids leave the
    // record, failed live ids stay so the next close tries again. Liveness is
    // node based, not the shrunken listing.
    if (muted) root.book = Model.bookAfterMute(root.book, live, ids, result, wasParked)
    else root.book = Model.bookAfterUnmute(root.book, live)
    // The toggle-on open has run: lift the hotplug guard, then open anything
    // that appeared while it was running.
    var wasReady = root.book.ready
    if (root.mode === "toggle" && root.toggleOn) {
      root.book = Model.bookMarkReady(root.book)
      if (wasReady !== true) root.hotplugOpen()
    }
    if (failed.length === 0) {
      if (muted) {
        root.enforceAttempt = 0
        enforceRetryTimer.stop()
      }
      root.lastError = ""
      // Play before finishAction: it clears the release flag the sound
      // decision reads, and starts the next action.
      root.noteConfirmedSound(muted, sound, generation)
      root.finishAction()
      return
    }
    root.lastError = "wpctl could not change the microphone"
    var detail = String(root.setterError || root.setterOutput || "").replace(/\s+/g, " ").trim()
    console.warn("HoldMic: " + root.lastError + " (failed ids " + failed.join(",") + ")"
      + (exitCode !== 0 ? ", exit " + exitCode : "") + (detail ? ": " + detail : ""))
    // Schedule the one retry before finishAction can start the next action.
    if (!wasRetry && failed.length > 0 && root.intentCurrent(generation)) {
      root.retryIds = failed.slice()
      root.retryMuted = muted
      root.retryForce = wasForced
      root.retryPark = wasParked
      root.retrySound = sound
      root.retryGeneration = generation
      setterRetryTimer.restart()
    }
    // A failed idle mute keeps trying the mode's promise.
    if (muted && root.safeMuteRetryState())
      root.scheduleEnforceRetry()
    // Re-read the real states before finishing: an unconfirmed source must
    // never be left published as muted.
    root.listSources(function() { root.finishAction() })
  }

  function safeMuteRetryState() {
    return Model.muteAllowed(root.mode, root.toggleOn, root.held, releaseTimer.running)
  }

  // L-A: a failed listing retries at 2/4/8/16/30 s. It stays capped at 30 s
  // for as long as pactl fails, and a later successful listing resets it.
  function scheduleListRetry() {
    if (root.tearingDown || !root.safeMuteRetryState()) return
    root.listFailures += 1
    enforceRetryTimer.interval = Model.listingBackoffMs(root.listFailures)
    enforceRetryTimer.restart()
  }

  // Bounded backoff: four attempts, then stop and leave lastError for the
  // widget. The next press/settings/device trigger starts a fresh series.
  function scheduleEnforceRetry() {
    if (root.tearingDown || root.enforceAttempt >= 4 || !root.safeMuteRetryState())
      return
    enforceRetryTimer.interval = Model.enforceRetryDelay(root.enforceAttempt)
    root.enforceAttempt += 1
    enforceRetryTimer.restart()
  }

  Timer {
    id: enforceRetryTimer
    repeat: false
    onTriggered: {
      if (root.tearingDown) return
      root.enforceIdle(true)
    }
  }

  Timer {
    id: setterTimeout
    interval: 5000
    repeat: false
    onTriggered: {
      if (root.tearingDown || root.setterHandled) return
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
    onTriggered: {
      // An unmute retry must not reopen after release, independent of whether
      // the generation check would still pass. A mute retry keeps the idle
      // rule.
      if (!Model.retryAllowed(root.mode, root.toggleOn, root.held,
          releaseTimer.running, root.retryMuted)) return
      if (!root.intentCurrent(root.retryGeneration)) return
      root.enqueue({
        kind: "ids",
        ids: root.retryIds,
        muted: root.retryMuted,
        retry: true,
        force: root.retryForce,
        park: root.retryPark,
        sound: root.retrySound
      })
    }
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
  // lets it fire.
  Timer {
    id: releaseTimer
    repeat: false
    onTriggered: {
      if (!root.intentCurrent(root.releaseGeneration)) {
        // A stale delay must not silently skip the safe idle state.
        root.enforceIdle()
        return
      }
      root.requestReleaseMute(root.releaseSound)
    }
  }

  // pactl names every input, including a virtual source Quickshell leaves
  // untyped. Missing or broken pactl falls back to the typed nodes above.
  // One listing at a time. A second caller waits for a fresh listing instead
  // of being handed an empty list while the first is still in flight.
  property var pactlWaiters: []
  property var pactlListCallback: null
  property var pactlParsed: []
  property bool pactlStreamDone: false
  property bool pactlExited: false
  property int pactlExitCode: -2
  property bool pactlHandled: true
  property int pactlLastExitCode: 0

  function listSources(callback) {
    if (root.tearingDown) {
      if (callback) callback([])
      return
    }
    if (!root.pactlHandled) {
      root.pactlWaiters.push(callback)
      return
    }
    root.pactlListCallback = callback
    root.pactlParsed = []
    root.pactlStreamDone = false
    root.pactlExited = false
    root.pactlExitCode = -2
    root.pactlHandled = false
    pactlProcess.running = true
    pactlTimeout.restart()
  }

  function finishPactlIfReady() {
    if (root.pactlHandled || !root.pactlStreamDone || !root.pactlExited) return
    root.finishPactl()
  }

  function finishPactl() {
    if (root.pactlHandled) return
    root.pactlHandled = true
    pactlTimeout.stop()
    pactlProcess.running = false
    var parsed = root.pactlExitCode === 0 ? root.pactlParsed : []
    root.pactlLastExitCode = root.pactlExitCode
    if (root.pactlExitCode === 0) root.listFailures = 0
    // A failed or empty listing must not erase confirmed states; the widget
    // treats a missing state as live, and older nulls stay unknown.
    if (root.pactlExitCode === 0 && parsed.length > 0) {
      var states = ({})
      for (var i = 0; i < parsed.length; i++) {
        var source = parsed[i]
        if (!source || source.monitor || !source.name) continue
        states[source.name] = source.muted === true
      }
      root.sourceStates = states
    }
    root.pactlParsed = []
    if (root.tearingDown) {
      root.pactlListCallback = null
      root.pactlWaiters = []
      return
    }
    var callback = root.pactlListCallback
    root.pactlListCallback = null
    if (callback) callback(parsed)
    if (root.pactlWaiters.length > 0) {
      var next = root.pactlWaiters.shift()
      Qt.callLater(function() { root.listSources(next) })
    }
  }

  Timer {
    id: pactlTimeout
    interval: 3000
    repeat: false
    onTriggered: {
      if (root.tearingDown || root.pactlHandled) return
      pactlProcess.running = false
      root.pactlExited = true
      root.pactlExitCode = -1
      root.pactlStreamDone = true
      console.warn("HoldMic: pactl list sources timed out")
      root.finishPactl()
    }
  }

  Process {
    id: pactlProcess
    command: ["pactl", "list", "sources"]
    // pactl translates its field names; the parser reads the C locale.
    environment: ({ LC_ALL: "C" })
    running: false
    stdout: StdioCollector {
      waitForEnd: true
      onStreamFinished: {
        root.pactlParsed = Model.parsePactlSources(text)
        root.pactlStreamDone = true
        root.finishPactlIfReady()
      }
    }
    onExited: function(exitCode) {
      root.pactlExitCode = exitCode
      root.pactlExited = true
      root.finishPactlIfReady()
    }
  }

  // pactl subscribe keeps untyped source states fresh: an unmute done in
  // pavucontrol or by an app must reach the widget and the strict idle check.
  // It restarts with backoff if pipewire-pulse goes away.
  property real sourceSubscribedAt: 0
  property int sourceEventExits: 0

  function refreshSourceStates() {
    if (root.tearingDown) return
    root.listSources(function() {
      // The listing is the membership source: a source it has just learned
      // about can be opened by the toggle or muted by idle enforcement now,
      // not only on the next event.
      root.hotplugOpen()
      root.enforceIdle()
    })
  }

  Process {
    id: sourceEvents
    command: ["pactl", "subscribe"]
    environment: ({ LC_ALL: "C" })
    onRunningChanged: if (running) root.sourceSubscribedAt = Date.now()
    onExited: {
      if (root.tearingDown) return
      root.sourceEventExits = Date.now() - root.sourceSubscribedAt < 1000
        ? root.sourceEventExits + 1 : 0
      // Keep retrying with a capped backoff; giving up loses outside unmutes
      // for the rest of the session (NB-1).
      sourceResubscribe.interval = Model.resubscribeDelay(root.sourceEventExits)
      sourceResubscribe.restart()
    }
    stdout: SplitParser {
      onRead: function(line) {
        var text = String(line || "")
        if (text.indexOf(" on source #") === -1 && text.indexOf(" on source ") === -1) return
        // A throttle, not a debounce: a steady stream of change events must
        // not keep postponing the refresh (NB-2).
        if (!sourceRefreshTimer.running) sourceRefreshTimer.start()
      }
    }
  }

  Timer {
    id: sourceRefreshTimer
    interval: 150
    repeat: false
    onTriggered: {
      if (root.tearingDown) return
      // The idle check re-lists sources and enforces (N-M5, L2).
      root.scheduleIdleCheck()
    }
  }

  Timer {
    id: sourceResubscribe
    interval: 2000
    repeat: false
    onTriggered: {
      if (root.tearingDown || sourceEvents.running) return
      sourceEvents.running = true
      root.refreshSourceStates()
      root.enforceIdle()
    }
  }

  // ---- sounds -------------------------------------------------------------
  //
  // A sound is a nicety, never part of the microphone path: its own Process,
  // not queued, and a failure only warns once. Which sound, if any, a
  // transition plays is Model.transitionSound's decision; the token keeps one
  // transition to one sound even when its confirmation arrives twice.

  property var soundCommand: []
  property string lastSoundToken: ""
  property bool soundWarned: false
  property bool soundKillExpected: false
  property int soundWaitTicks: 0

  // Called once a set of mutes (or an unmute) is confirmed.
  function noteConfirmedSound(muted, trigger, generation) {
    if (trigger === "") return
    var kind = muted ? "off" : "on"
    // The confirmed state must still be the one the intent wants: a quick tap
    // gets no on sound, and a re-press cancels the off sound.
    if (kind === "on" && !Model.openSoundWanted(root.mode, root.toggleOn, root.held))
      return
    if (kind === "off" && !Model.muteSoundWanted(root.mode, root.toggleOn, root.held))
      return
    var current = Model.intentValid(generation, root.intentGeneration, root.tearingDown)
    var token = kind + ":" + generation
    var id = Model.transitionSound({
      trigger: trigger,
      kind: kind,
      current: current,
      token: token,
      lastToken: root.lastSoundToken,
      soundOn: root.config.soundOn,
      soundOff: root.config.soundOff,
      volume: root.config.soundVolume
    })
    if (!current) return
    root.lastSoundToken = token
    if (id === "") return
    root.playSound(id, kind)
  }

  // The card's preview: the same player at the current volume, with no effect
  // on the transition bookkeeping.
  function previewSound(id, kind) {
    if (root.tearingDown) return
    if (Model.soundVolumeValue(root.config.soundVolume, 0) <= 0) return
    var sound = Model.soundIdValue(id, "none")
    if (sound === "none") return
    root.playSound(sound, kind)
  }

  function playSound(id, kind) {
    var file = Model.soundFile(id, kind)
    if (file === "") return
    var volume = Model.soundVolumeFraction(root.config.soundVolume)
    if (Number(volume) <= 0) return
    // Qt.resolvedUrl makes this an absolute path next to the plugin, whatever
    // the plugin was loaded from.
    var path = Model.fileUrlToPath(String(Qt.resolvedUrl(file)))
    if (path === "") return
    // One sound at a time: a new one stops the one already playing.
    if (soundPlayer.running) {
      root.soundKillExpected = true
      soundPlayer.running = false
    }
    root.soundCommand = ["timeout", "-s", "KILL", "3", "pw-play", "--volume=" + volume, path]
    root.soundWaitTicks = 0
    soundStart.restart()
  }

  Timer {
    id: soundStart
    interval: 30
    repeat: false
    onTriggered: {
      if (root.tearingDown) return
      if (soundPlayer.running) {
        // Not gone yet. Wait a little; after a few tries kill it again rather
        // than loop forever (the timeout would outlive us anyway).
        root.soundWaitTicks += 1
        if (root.soundWaitTicks <= 3) {
          soundStart.restart()
          return
        }
        root.soundKillExpected = true
        soundPlayer.running = false
        soundStart.restart()
        return
      }
      root.soundWaitTicks = 0
      if (!root.soundCommand || root.soundCommand.length === 0) return
      soundPlayer.command = root.soundCommand
      soundPlayer.running = true
    }
  }

  // pw-play is always there on Omarchy. If it is not, or it fails, say so once
  // and keep going: the mute never waits for this.
  Process {
    id: soundPlayer
    command: ["true"]
    environment: ({ LC_ALL: "C" })
    running: false
    onExited: function(exitCode) {
      if (root.soundKillExpected) {
        root.soundKillExpected = false
        return
      }
      if (exitCode === 0 || root.tearingDown || root.soundWarned) return
      root.soundWarned = true
      console.warn("HoldMic: pw-play exited " + exitCode + "; mic sounds stay quiet")
    }
  }

  // ---- IPC ----------------------------------------------------------------
  //
  // ShellIpc rather than a bare IpcHandler: the shell answers it on its own
  // socket, so a bind costs one socat round trip (omarchy-shell's direct path)
  // instead of starting a `qs ipc` client per press.

  function pttDown(_arg) {
    if (!root.settingsReady) return ""
    // Toggle mode uses the same key: the press is the whole gesture.
    if (root.mode === "toggle") return root.togglePress()
    if (root.held) return ""
    // A tap whose release reached the shell first is already over; do not
    // open. The strict idle mute still runs so the mic cannot stay live (L1).
    if (Model.finishedTap(root.orphanUpAt, Date.now())) {
      root.orphanUpAt = 0
      root.bumpIntent()
      idleCheckTimer.stop()
      root.nodeRefreshQueued = false
      // A pending release delay belongs to the press that was already over.
      releaseTimer.stop()
      enforceRetryTimer.stop()
      root.remuteCounts = ({})
      root.remuteWarned = ({})
      root.remuteHolds = ({})
      root.releaseSound = ""
      root.requestReleaseMute()
      return "ok"
    }
    root.orphanUpAt = 0
    // A new intent. Everything queued or deferred before this is stale.
    root.bumpIntent()
    root.releasePending = false
    releaseTimer.stop()
    enforceRetryTimer.stop()
    // A hold-back check armed for the old counters must not delay this press
    // or the re-mute after it (L3).
    idleCheckTimer.stop()
    root.nodeRefreshQueued = false
    root.enforceAttempt = 0
    root.remuteCounts = ({})
    root.remuteWarned = ({})
    root.remuteHolds = ({})
    root.releaseSound = ""
    root.held = true
    root.requestOpen()
    return "ok"
  }

  // Toggle: each press flips the target inputs. The state is set before the
  // action is queued so every later check sees the state it acts on; the
  // action itself re-checks that state and the generation before it runs.
  function togglePress() {
    root.orphanUpAt = 0
    releaseTimer.stop()
    enforceRetryTimer.stop()
    idleCheckTimer.stop()
    root.nodeRefreshQueued = false
    root.enforceAttempt = 0
    root.remuteCounts = ({})
    root.remuteWarned = ({})
    root.remuteHolds = ({})
    root.releasePending = false
    root.bumpIntent()
    var on = Model.toggleNext(root.toggleOn)
    root.toggleOn = on
    // The default at the press is the one a later default change calls the
    // former default.
    root.noteCurrentDefault()
    if (on) {
      // Snapshot now so the hotplug guard closes at once and a mute in the gap
      // is not reopened by a device event (L8). The open re-takes the snapshot
      // after a fresh listing.
      root.book = Model.bookTogglePress(root.book, root.currentInputEntries())
    }
    root.enqueue({ kind: "toggle", on: on, sound: "toggle" })
    return "ok"
  }

  function startRelease(delay) {
    releaseTimer.stop()
    root.releaseDeadline = Date.now() + delay
    root.releaseGeneration = root.intentGeneration
    releaseTimer.interval = delay
    releaseTimer.start()
  }

  function pttUp(_arg) {
    if (!root.settingsReady) return ""
    // A release does nothing in toggle mode: hide the release delay and do
    // not touch the microphone.
    if (!Model.releaseMutes(root.mode)) return "ok"
    if (!root.held) {
      // The release overtook its press. Remember it so a press arriving within
      // the tap window does not open the mic (L1).
      root.orphanUpAt = Date.now()
      return "ok"
    }
    root.orphanUpAt = 0
    // The release is a new intent: an open that has not run yet is stale.
    root.bumpIntent()
    root.held = false
    // Stay HELD in the card until this mute is confirmed.
    root.releasePending = true
    // Remember that this mute is the user's release: only that may sound.
    root.releaseSound = "release"
    var delay = root.releaseDelayMs
    if (delay > 0) root.startRelease(delay)
    else root.requestReleaseMute(root.releaseSound)
    return "ok"
  }

  ShellIpc {
    target: Model.PLUGIN_ID
    function pttDown(arg: string): string { return root.pttDown(arg) }
    function pttUp(arg: string): string { return root.pttUp(arg) }
  }

  // ---- teardown -----------------------------------------------------------

  Component.onDestruction: {
    root.tearingDown = true
    root.toggleOn = false
    root.releasePending = false
    root.bumpIntent()
    releaseTimer.stop()
    enforceRetryTimer.stop()
    setterTimeout.stop()
    setterRetryTimer.stop()
    idleCheckTimer.stop()
    remuteResetTimer.stop()
    bindRetry.stop()
    bindDebounce.stop()
    verifyTimer.stop()
    bindPauseTimer.stop()
    bindEvalTimeout.stop()
    bindBindsTimeout.stop()
    // A child wpctl must not outlive the plugin and reopen a mic later (M4).
    setterProcess.running = false
    pactlProcess.running = false
    legacyBindsProcess.running = false
    soundStart.stop()
    soundPlayer.running = false
    root.releaseSound = ""
    var unbindTeardown = root.pendingUnbind.slice()
    if (root.boundChord !== "") unbindTeardown.push(root.boundChord)
    // A chord whose eval landed but was never verified lives only here.
    if (root.evalChord !== "") unbindTeardown.push(root.evalChord)
    if (root.config.chord !== "") unbindTeardown.push(root.config.chord)
    var unbindScript = Model.unbindScript(unbindTeardown)
    if (unbindScript !== "") Quickshell.execDetached(["hyprctl", "eval", unbindScript])
    // Teardown only touches the mic if the service was managing it, and uses
    // the same close plan as Toggle off and a release (N-M4).
    if (root.settingsReady) {
      var mute = Model.muteScript(root.closePlan(), true)
      if (mute !== "") root.execTeardownMute(mute)
    }
    // The teardown mute has been issued for everything opened; nothing will be
    // reopened afterwards.
    root.book = Model.emptyBook()
    root.knownDefaultId = 0
    root.knownDefaultName = ""
    root.boundChord = ""
  }
}
