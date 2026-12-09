# HoldMic for Omarchy

Push-to-talk and a mute toggle for your microphone, in the Omarchy bar. Pure
QML: no background binary, no packages, no group changes, no downloads.

```sh
omarchy plugin add https://github.com/stovness/holdmic-omarchy --enable
```

That is the whole setup. The widget lands in the right section; `omarchy plugin
add` warns before cloning and places it disabled-first like any third-party
plugin, and `--enable` puts it on the bar in one step.

## Using it

- **Left click** opens a small card to set the push-to-talk and toggle keys,
  switch mode and mute target. Right click does nothing.
- Click a shortcut row, then press a key or a mouse side button. Esc cancels.
  The chord is saved into `shell.json` and bound at once. If another Hyprland
  bind already uses it, the row says so and nothing is saved.
- The microphone changes from the shortcut (or the toggle key), never from a
  click on the icon.
- The icon is a dimmed mic-off while muted, an accent mic in a soft pill while
  the input is open, with a thin level line under it while it hears something.
  A small red dot means the push-to-talk key could not be registered; left
  click still opens the card.

The tooltip says state, mode and key, for example `Muted · hold Mouse 5 to talk`.

## Push-to-talk

The plugin registers the keys with Hyprland when it loads, so they work right
after enablement. Defaults: push-to-talk on **mouse:276** (the second side
button, "Mouse 5"), nothing else.

| Setting     | Default       | Meaning |
|-------------|---------------|---------|
| `key`       | `mouse:276`   | Key or mouse button. Mouse buttons are `mouse:272` (left) through `mouse:276`. Any Hyprland keysym works too, e.g. `F9` or `XF86AudioMicMute`. |
| `modifiers` | empty         | `SUPER`, `ALT`, `CTRL`, `SHIFT`, alone or combined with `+`. |
| `mode`      | `pushToTalk`  | `pushToTalk` mutes while idle and opens the mic while held. `pushToMute` is the reverse: live until held. `toggle` makes the key a plain mute toggle. |
| `muteTarget`| `allInputs`   | `allInputs` or `defaultInput`. |
| `consumeKey`| `true`        | When false, the key still reaches the focused app while it drives push-to-talk. |
| `toggleKey` | empty         | Optional second key that toggles mute in push-to-talk and push-to-mute modes. |
| `releaseDelayMs` | `0`      | How long the microphone stays as the release left it, in milliseconds (0 to 2000). Push-to-talk stays open, push-to-mute stays muted. A press during the delay cancels it, so quick presses do not blip. Toggle mode ignores it. |

The card's **Release delay** field sets the delay without a file edit. The
microphone is still shown live while a push-to-talk delay is running, and the
pending mute always fires: a re-press cancels it cleanly, a settings change
keeps the pending mute alive, and a plugin teardown mutes immediately rather
than leaving the mic open.

Set the keys from the card's shortcut rows, or inline on the widget's entry in
`~/.config/omarchy/shell.json`, which is where the card writes them. A captured
mouse shortcut uses the middle, back or forward button (`mouse:274`,
`mouse:275`, `mouse:276`); left and right click are refused so the icon cannot
become a second mute button. For example:

```sh
omarchy bar set uk.stov.holdmic key F9
omarchy bar set uk.stov.holdmic modifiers SUPER
omarchy bar set uk.stov.holdmic mode pushToTalk
```

In push-to-talk mode the service mutes on load, so the microphone is never open
while idle. Re-registration follows a Hyprland config reload and any settings
change; the old key is unbound first, and disabling or removing the plugin
unbinds everything.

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

`defaultInput` changes only the default source and is cheaper. The service
tracks which nodes it changed, so a push-to-mute release restores exactly those
and leaves a microphone you muted yourself alone. Push-to-talk deliberately
opens every input while held, because holding the key is the request to talk.

## Level line

While the input is open, a thin line under the mic follows the loudest input.
It runs one Quickshell peak monitor per input it can meter: physical ALSA, USB
and Bluetooth microphones. They are created and destroyed with the live state,
so nothing captures while muted.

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

Removing the plugin unbinds its keys, so Hyprland keeps nothing behind.

The full HoldMic desktop app still exists for non-Omarchy systems, with tray
icon, shortcut editor and the same push-to-talk modes.

## Licence

MIT. See LICENSE.
