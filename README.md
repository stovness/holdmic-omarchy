# HoldMic for Omarchy

Install:

```sh
omarchy plugin add https://github.com/stovness/holdmic-omarchy --enable
```

It asks where on the bar to put the widget. The default is the right section.

Click the HoldMic icon and choose Install HoldMic. A terminal opens, asks for your password once, and installs the app.

The widget controls the HoldMic app. Its source lives at https://github.com/stovness/holdmic.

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
