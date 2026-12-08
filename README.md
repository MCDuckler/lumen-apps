# lumen-apps

Lumen's own apps on GPUI (Zed's GPU UI toolkit), styled like macOS Tahoe with glass used
sparingly: solid windows and content, a floating sidebar pane, glass only for menus and floating
controls. The apps draw their own traffic lights; Lumen rounds the corners and draws the shadow.

- `files/`: lumen-files, a Finder-style file browser.

Build: `cargo build --release` (rust-toolchain.toml pins Rust 1.100, which GPUI needs).
Install: `install -Dm755 target/release/lumen-files ~/.local/bin/lumen-files` and
`install -Dm644 data/dev.lumen.Files.desktop ~/.local/share/applications/`.
