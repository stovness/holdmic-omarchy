# HoldMic for Omarchy

Push-to-talk or toggle for your microphone, in the Omarchy bar. Pure QML: no
background binary, no packages, no group changes, no downloads.

```sh
omarchy plugin add https://github.com/stovness/holdmic-omarchy --enable
```

That is the whole setup. The widget lands in the right section; `omarchy plugin
add` warns before cloning and places it disabled-first like any third-party
plugin, and `--enable` puts it on the bar in one step.

## Using it

- **Left click** opens a small card to set the mode, the key, the mute target,
  the sounds and the release delay. Right click does nothing.
- Click the shortcut row, then press a key or a mouse side button. Esc cancels.
  The chord is saved into `shell.json` and bound at once. If another Hyprland
  bind already uses it, the row says so and nothing is saved.
- Hold the key to talk. The microphone is open only while held (plus any release
  delay), and muted otherwise, never from a click on the icon. Or set the card's
  mode to Toggle and each press flips the microphone live/muted instead.
- The card can also play a short sound when the microphone opens and another
  when it closes, picked from Click, Blip, Chime, Pop and Beep, with its own
  volume. Picking one plays it once. Both are off by default, and they play only
  when you press the key, not when HoldMic re-mutes something on its own. Sounds
  go through `pw-play`, which comes with PipeWire.
- The icon is a dimmed mic-off while muted, an accent mic in a soft pill while
  it is open, with a thin level line under it while it hears something. A small
  red dot means the push-to-talk key could not be registered; left click still
  opens the card.

In Toggle mode with All inputs, a mic that appears while the toggle is on
follows it and opens; a mic that was already there keeps its own mute,
including one you set yourself. With Default input, switching the default
while toggled on mutes the previous default, and the new default keeps its
own mute unless HoldMic was the one that muted it.

Editing `shell.json` in place while Toggle is on turns Toggle off and mutes the mic.

The tooltip says state and key, for example `Push to talk` over
`Muted · hold Mouse 5 to talk`.

## Push-to-talk

The plugin registers the key with Hyprland when it loads, so it works right
after enablement. Default: **mouse:276** (the second side button, "Mouse 5").

| Setting     | Default       | Meaning |
|-------------|---------------|---------|
| `mode`      | `pushToTalk`  | `pushToTalk` or `toggle`. Both use the same key. |
| `key`       | `mouse:276`   | Key or mouse button. Mouse buttons are `mouse:272` (left) through `mouse:276`. Any Hyprland keysym works too, e.g. `F9` or `XF86AudioMicMute`. |
| `modifiers` | empty         | `SUPER`, `ALT`, `CTRL`, `SHIFT`, alone or combined with `+`. |
| `muteTarget`| `allInputs`   | `allInputs` or `defaultInput`. |
| `consumeKey`| `true`        | When false, the key still reaches the focused app while it drives push-to-talk. |
| `releaseDelayMs` | `0`      | How long the microphone stays open after the release, in milliseconds (0 to 2000). A press during the delay cancels it, so quick presses do not blip. |
| `soundOn`   | `none`        | Sound when the microphone opens: `none`, `click`, `blip`, `chime`, `pop` or `beep`. |
| `soundOff`  | `none`        | Sound when the microphone closes, same choices. |
| `soundVolume` | `60`        | Sound volume, 0 to 100. |

Set the key from the card's shortcut row, or inline on the widget's entry in
`~/.config/omarchy/shell.json`, which is where the card writes it. A captured
mouse shortcut uses the middle, back or forward button (`mouse:274`,
`mouse:275`, `mouse:276`); left and right click are refused so the icon cannot
become a second mute button. For example:

```sh
omarchy bar set uk.stov.holdmic key F9
omarchy bar set uk.stov.holdmic modifiers SUPER
omarchy bar set uk.stov.holdmic releaseDelayMs 250
```

The microphone is kept muted whenever the key is not held and no release delay
is pending, and in toggle mode whenever it is toggled off. If something unmutes a target input from outside, or a new input
appears, HoldMic notices (PipeWire mute changes and `pactl subscribe` source
events, coalesced briefly), mutes it again, confirms the change and retries
with backoff if the command fails. The source subscription keeps retrying with
a backoff capped at 30 s if PipeWire goes away; a failed source listing retries
at 2, 4, 8, 16, then 30 s, and a successful listing resets that. A source
that keeps being unmuted gets a warning in the journal and its own growing
backoff, so a newly appeared input is still muted while another one is held
back; it stays shown live, so the widget never lies about it.

Old configs that still carry `toggleKey` are cleaned up on first load: a
HoldMic-signed bind on it is unbound and the key dropped, while a user bind on
the same chord is left alone. An old `mode` value that is neither `pushToTalk`
nor `toggle` (for example `pushToMute`) loads as push to talk.

Re-registration follows a Hyprland config reload and any settings change; the
old key is unbound first, and disabling or removing the plugin unbinds
everything. The release half is registered locked, so a session lock after the
press still releases the microphone.

The plugin owns the chord it is given. A bind on the same chord is replaced
while HoldMic is enabled, and unbinding takes the whole chord with it, the way
Hyprland's own `unbind` does; pick a chord nothing else uses.

If `hyprctl` is unavailable, or Hyprland drops the bind, the widget still opens
its card, the tooltip says why push-to-talk is off, and the red dot marks it.

## All inputs

`muteTarget` defaults to **All inputs**. It changes every non-monitor
`Audio/Source` node, virtual and physical. That closes the hole where muting the
virtual source (a filter chain in front of the USB mic, say) leaves the hardware
mic open to an app that selects a device by name.

`defaultInput` changes only the default source and is cheaper. Holding the key
deliberately opens every input in the target, because holding the key is the
request to talk; the release covers the inputs that were opened even if the
target changed in between.

## Level line

While the key is held, a thin line under the mic follows the loudest input. It
runs one Quickshell peak monitor per input it can meter: physical ALSA, USB and
Bluetooth microphones. They are created and destroyed with the held state, so
nothing captures while muted.

A virtual filter-chain source such as `hushmic_source` cannot be metered by
Quickshell; it is skipped silently. Its physical feed is metered directly, so
the line still moves when you talk into the mic behind it. With no meterable
input at all the line stays hidden and the live pill still shows.

The monitors are Quickshell streams named `quickshell-peak-monitor`, the name
the shell already treats as its own level meter rather than an app recording
from the microphone, so the built-in Microphone widget does not light up.

## Update and remove

```sh
omarchy plugin update uk.stov.holdmic
omarchy plugin remove uk.stov.holdmic
```

Removing the plugin unbinds its key, so Hyprland keeps nothing behind.

The full HoldMic desktop app still exists for non-Omarchy systems, with tray
icon and shortcut editor.

## Licence

MIT. See LICENSE.
