# Third-party notices

lumen-apps is GPL-3.0-or-later (see LICENSE). It builds on GPUI (Zed Industries, Apache-2.0) and
on lumen crates from https://github.com/MCDuckler/lumen.

## Photoshopper3000

| Part | From | Licence |
|---|---|---|
| Film simulation (`render/src/film`) and its profiles (`render/data/film`) | [spektrafilm](https://github.com/andreavolpato/spektrafilm) by Andrea Volpato; ported to Rust, profiles converted | GPL-3.0 (code), CC BY-SA 4.0 (profiles) |
| Film looks (`film-looks.tar.zst`, part of the AppImage) | [RawTherapee Film Simulation Collection](https://rawpedia.rawtherapee.com/Film_Simulation) by Pat David, Pavlov Dmitry, Michael Ezra and others; scaled down | CC BY-SA 4.0 |
| Denoise model (downloaded on first use) | [RawForge](https://github.com/rymuelle/RawForge) by Ryan Mueller | MIT |
| Icons (`ui/assets/symbols`, some) | [Lucide](https://lucide.dev) | ISC |
| Inter | [The Inter Project Authors](https://github.com/rsms/inter) | OFL 1.1 (`engine/assets/Inter-LICENSE.txt`) |
| DejaVu Sans Mono | [DejaVu Fonts](https://dejavu-fonts.github.io) | `render/assets/DejaVu-LICENSE.txt` |

The AppImage also contains LibRaw (LGPL-2.1 or CDDL-1.0), lensfun (LGPL-3.0; its database CC
BY-SA 3.0), ONNX Runtime (MIT), Little CMS (MIT), libjpeg-turbo, GLib, PCRE2, libgomp, xkbcommon
and XCB. Their licence texts are in `usr/share/licenses`.

Film stock names are trademarks of their owners and only describe what a look imitates.
