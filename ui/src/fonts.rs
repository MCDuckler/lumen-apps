//! The app font, bundled: Inter (SIL OFL 1.1, assets/fonts/Inter-LICENSE.txt) in the four
//! weights the apps use, so text looks the same on a system without it (Windows).
use gpui::App;
use std::borrow::Cow;

static INTER: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/Inter-Regular.otf"),
    include_bytes!("../assets/fonts/Inter-Medium.otf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.otf"),
    include_bytes!("../assets/fonts/Inter-Bold.otf"),
];

/// Registers the bundled fonts with GPUI's text system.
pub fn load(cx: &mut App) {
    let fonts = INTER.iter().map(|b| Cow::Borrowed(*b)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("lumen-ui: bundled fonts not loaded: {e}");
    }
}
