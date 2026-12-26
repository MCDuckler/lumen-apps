# lumen-apps

Lumen's own apps on GPUI (Zed's GPU UI toolkit), styled like macOS Tahoe with glass used
sparingly: solid windows and content, a floating sidebar pane, glass only for menus and floating
controls. The apps draw their own traffic lights; Lumen rounds the corners and draws the shadow.

- `files/`: lumen-files, a Finder-style file browser.
- `settings/`: lumen-settings, the desktop's settings.
- `photos/`: [Photoshopper3000](photos/README.md), a photo library and RAW editor for any Linux
  desktop, with `engine/` (its library engine), `render/` (its image processing) and `gallery/`
  (its web gallery site).

Build: `cargo build --release` (rust-toolchain.toml pins Rust 1.100, which GPUI needs).
Install: `./install.sh` (binaries in ~/.local/bin, launcher entries with absolute paths, icons).
