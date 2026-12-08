# HoldMic for Omarchy

Install:

```sh
omarchy plugin add https://github.com/stovness/holdmic-omarchy --enable
```

It asks where on the bar to put the widget. The default is the right section.

Click the HoldMic icon and choose Install HoldMic. A terminal opens, asks for your password once, and installs the app.

The app ships in this repo under `app/`. The Install button downloads the release built from it by `scripts/release.sh` and checks it against a pinned SHA256. To build it on your own machine instead, which needs rust plus the GTK 4, libadwaita and libpulse development packages. With rustup, the toolchain pinned in `app/rust-toolchain.toml` is used automatically:

```sh
bash ~/.config/omarchy/plugins/uk.stov.holdmic/bin/install --from-source
```

The installer asks before adding you to the `input` group. HoldMic needs that group to read your keyboard and mouse, and it is permanent access to input devices, so you can say no: the app is installed either way and the shortcut just waits until you add the group yourself.

Razer devices driven by openrazer need the `openrazer` group too. The installer only offers it when you ask:

```sh
bash ~/.config/omarchy/plugins/uk.stov.holdmic/bin/install --openrazer
```

Left click opens the popup. Middle click toggles push-to-talk.

## Move it

```sh
omarchy plugin enable uk.stov.holdmic --section <left|center|right|...>
```

## Update

```sh
omarchy plugin update uk.stov.holdmic
```

## Remove

```sh
~/.config/omarchy/plugins/uk.stov.holdmic/bin/install --uninstall
omarchy plugin remove uk.stov.holdmic
```

## Licence

MIT. See LICENSE.
