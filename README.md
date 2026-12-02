# esptoolgen

Takes an ESP-IDF build (a folder or a CI zip) and turns it into one HTML file.
Open that file in Chrome or Edge, plug in the board, click Flash. The person
flashing doesn't need Python, esptool or anything else installed.

## Usage

```
esptoolgen radio-tester.zip
esptoolgen ./build -o flasher.html --title "Radio Tester v1.0.1"
esptoolgen radio-tester.zip --bundle
```

The first one writes `radio-tester.html` in the current folder.

By default the page loads its JavaScript (esptool-js and xterm.js) from a CDN,
so it needs internet. Use `--bundle` if it has to work offline. The libraries
are then downloaded once, cached in `~/.cache/esptoolgen`, and put inside the
HTML file.

## What it needs

A folder or `.zip` with a `flasher_args.json` in it. ESP-IDF writes this file
into `build/` on every build. It doesn't have to be at the top: the tool looks
up to 4 folders deep in a folder, and anywhere in a zip. If there's more than
one, it uses the least deeply nested.

Everything listed under `flash_files` goes into the page: bootloader, partition
table, app, otadata, and anything else. Images are gzipped first and the
browser unpacks them when the page opens, which makes the page about 40%
smaller. Mostly empty images like filesystem partitions shrink to almost
nothing. Use `--no-compress` to turn this off. Chip type, flash settings and reset
modes come from the same file. The project name and version come from the app
image itself.

## The page

- Connect: puts the chip into its bootloader. Warns you if it's the wrong chip.
- Flash: checks every image's SHA-256, writes them, then has the chip check
  them back (MD5). Refuses to start if any image is corrupt. Can reset and open the serial monitor when it's done.
- Erase: wipes the whole flash. Asks first.
- Serial monitor: a terminal at the baud rate you pick. You can type into it
  and save the log. Reconnects by itself if the board drops off USB after a
  reset.

Chrome and Edge only. Firefox and Safari don't support Web Serial. Open the
file straight from disk, or host it over HTTPS. Plain HTTP won't work, except
on localhost.

## Options

| Option | Default | What it does |
|---|---|---|
| `-o`, `--output` | `<name>.html` | Where to write the page |
| `-t`, `--title` | project and version from the app | Page title |
| `-b`, `--bundle` | off | Put the JavaScript libraries inside the page |
| `--baud` | 921600 | Default flashing speed |
| `--monitor-baud` | 115200 | Default serial monitor speed |
| `--chip` | from `flasher_args.json` | Force a chip type, e.g. `esp32s3` |
| `--esptool-js`, `--xterm-js`, `--xterm-fit-js`, `--xterm-css` | jsDelivr URLs | Use a different URL, or a local file (local files always go inside the page) |
| `--no-cache` | off | Download the libraries again instead of using the cache |
| `--no-compress` | off | Store images uncompressed. Bigger page |

## Getting the binary

CI builds it for Linux x86_64, Linux arm64 and macOS on Apple Silicon. Grab it
from the latest pipeline's artifacts on GitLab, or the latest workflow run on
GitHub. Each binary comes with a `.sha256` file.

Linux needs glibc 2.30 or newer (Ubuntu 20.04, Debian 11 or later).

On a Mac, a file downloaded through a browser gets blocked the first time you
run it. Clear that with:

```
xattr -d com.apple.quarantine esptoolgen-aarch64-macos
chmod +x esptoolgen-aarch64-macos
```

There's no Windows or Intel Mac build.

## Building it yourself

Needs Rust 1.95 or newer.

```
cargo build --release
```

The binary ends up in `target/release/esptoolgen`.

CI (`.gitlab-ci.yml` and `.github/workflows/ci.yml`) runs `cargo fmt --check`,
clippy and the tests, then cross-builds all three binaries on one Linux machine
using Zig. GitHub then runs each binary on a real machine of that type (x86_64
Linux, arm64 Linux, Apple Silicon Mac) against a small test bundle.
