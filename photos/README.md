# Photoshopper3000

A photo library and RAW editor for Linux. It reads the folders you already have, keeps your
originals untouched, and works without an account or a cloud.

![The library](docs/library.webp)
![The editor](docs/editor.webp)

- **Library:** years, months, days, albums, ratings, favourites, search, duplicates. Moved files
  keep their edits.
- **Editor:** exposure, curves, colour, crop, lens correction, HaldCLUT looks, and a physical
  film simulation (negative, print, grain).
- **AI denoise** for RAW files, on your own computer.
- **Import** from SD cards, with a check that every file arrived before you clear the card.
- **Boards**, **slideshow videos** and print frames.
- **Web galleries** on your own Cloudflare account ([how to set it up](../gallery/README.md)).
- **iPhone app:** pair it under Settings › Phone.

## Install

**AppImage** (Ubuntu 24.04, Debian 13, Fedora 40, Arch or newer): download it from the
[releases](https://github.com/MCDuckler/lumen-apps/releases), then

```sh
chmod +x Photoshopper3000-*.AppImage
./Photoshopper3000-*.AppImage
```

**Arch:** `packaging/aur/PKGBUILD` builds a package from the release.

You need a graphics driver with Vulkan. Also useful:

| Package | For |
|---|---|
| `ffmpeg` | videos, HEIC photos, slideshows |
| `wl-clipboard` (Wayland) or `xclip` (X11) | copying photos to other apps |

## Where things are

| What | Where |
|---|---|
| Library (edits, albums, ratings) | `~/.local/share/photoshopper3000/library.db` |
| Settings and keys | `~/.config/photoshopper3000/engine.json` |
| Thumbnails and previews (can be deleted) | `~/.cache/photoshopper3000/` |
| Your own looks (HaldCLUT PNG) | `~/.local/share/photoshopper3000/luts/` |
| Log | `~/.local/state/photoshopper3000/engine.log` |

**Back up `library.db`**: your edits are in there, not in the photos.

Two programs belong together: the window, and `photoshopper-engine`, which holds the library. The
window starts the engine. It stays while a phone or a gallery needs it, and leaves by itself
otherwise.

## Privacy

The engine answers only programs on your computer, until you allow phones on your network under
Settings › Phone. Then it asks for the token in the pairing code; the connection itself is not
encrypted, so use it on networks you trust. The app goes online for three things only: galleries
you publish, the denoise model the first time you use it, and links you open.

## Build

Needs the Rust version in `rust-toolchain.toml`, LibRaw 0.21+, lensfun 0.3.2+, and the headers of
Wayland, X11 (xcb, xkbcommon) and fontconfig.

```sh
cargo build --release -p lumen-photos -p photoshopper-engine
target/release/lumen-photos
```

`engine/tests/run.sh WORK_DIR` with four RAW files checks the engine, `packaging/build.sh OUT_DIR`
makes the AppImage.

## Licence

GPL-3.0-or-later. Film profiles and looks: CC BY-SA 4.0. See [NOTICE](../NOTICE.md).
Photos in the screenshots: [raw.pixls.us](https://raw.pixls.us), CC0.
