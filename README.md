# esptoolgen

Turn an ESP-IDF build / CI firmware package into **one self-contained HTML file** that
flashes the device from Chrome or Edge over Web Serial. No Python and no esptool install needed on the user's machine.

```
esptoolgen ./soulinjector-rev3-v5.2.0            # -> soulinjector-rev3-v5.2.0.html (libs from CDN)
esptoolgen ./firmware-artifact.zip --bundle      # fully offline page, libs inlined
esptoolgen ./build -o flasher.html --title "My Board v1.2" --baud 460800
```

## Input

A directory or `.zip` that contains `flasher_args.json`. The file can be nested up to
4 levels deep, for example `artifact/build/flasher_args.json`. Every entry in `flash_files` is embedded
as base64 along with its SHA-256: bootloader, partition table, app, otadata, storage and any other entries.
The tool also reads these settings from the package:

- flash mode, frequency and size (`flash_settings`, or `write_flash_args`)
- chip, `before` and `after` reset modes (`extra_esptool_args`)
- project name, version, ESP-IDF version and build date (from the app's `esp_app_desc_t`)

## The page

- **Connect / Disconnect / Reset**: enters the ROM bootloader and loads the stub at the selected baud rate.
  The page warns if the chip doesn't match the target.
- **Flash firmware**: re-checks every image's SHA-256 in the browser, writes the selected images
  with compression, verifies each region by MD5 on the device, then optionally resets and opens the monitor.
- **Erase flash**: erases the whole chip, after you confirm.
- **Serial monitor**: an xterm.js console at the chosen baud rate. Typed keys go to the device, and
  you can save the log. If the device re-enumerates after a reset, as native USB and USB-Serial-JTAG
  devices do, the monitor reconnects on its own.

Open the HTML file directly (`file://`), or serve it over HTTPS or localhost. Web Serial needs a secure context.

## Options

| flag | default |
|---|---|
| `-o, --output` | `<package-name>.html` |
| `-t, --title` | `<project> <version>` from the app image |
| `-b, --bundle` | off. When on, the libraries are downloaded once, cached in `~/.cache/esptoolgen` and inlined |
| `--baud` / `--monitor-baud` | 921600 / 115200 |
| `--chip` | from `flasher_args.json` |
| `--esptool-js`, `--xterm-js`, `--xterm-fit-js`, `--xterm-css` | jsDelivr URLs for esptool-js 0.7.1, @xterm/xterm 6.0.0, @xterm/addon-fit 0.11.0. Pass a local file path to inline a vendored copy |
| `--no-cache` | always re-download when bundling |
