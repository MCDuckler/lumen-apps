//! lumen-ui: what every Lumen app shares, so they all look and behave the same.
//!
//! macOS Tahoe style with glass used sparingly: solid window and content, a floating sidebar
//! pane, soft toolbar capsules; glass is for menus and floating controls only. Apps draw their
//! own traffic lights (client-side decorations); Lumen rounds the corners and draws the shadow.
//!
//! - [`menu`]: context menus on Lumen glass (native popups).
//! - [`theme`]: palette and metrics.
//! - [`chrome`]: the window frame: root, sidebar pane, toolbar, status bar, traffic lights.
//! - [`controls`]: capsules, capsule buttons, symbols, icons, placeholders.
//! - [`glass`]: real Lumen glass for controls (toolbar capsules), drawn over the app.
//! - [`input`]: a one-line text field.
//! - [`list`]: list rows with Finder selection, column headers.
//! - [`icons`]: the user's icon theme, and the asset source that serves its files.
//! - [`app`]: starting an app and opening its window.
//! - [`fonts`]: the bundled app font (Inter).

pub mod app;
pub mod chrome;
pub mod clipboard;
pub mod controls;
mod edit;
pub mod fonts;
pub mod glass;
pub mod icons;
pub mod input;
pub mod interact;
pub mod scroll;
pub mod list;
pub mod menu;
pub mod theme;
