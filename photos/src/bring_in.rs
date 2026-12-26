//! Bringing photos in: the toolbar's Import menu. Lists the cards the engine found, the ones
//! that are plugged in but not mounted (picking one mounts it), and photos or a folder by hand.

use crate::{api, Photos};
use gpui::{Action, Context, PathPromptOptions, Pixels, Point, Window};
use lumen_ui::menu::Item;
use serde::Deserialize;
use std::process::Command;
use std::time::Duration;

/// Opens the import sheet of a card: its hash and label.
#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = photos, no_json)]
pub struct OpenCard(pub String, pub String);

/// Mounts a drive (device, name), then opens its import sheet.
#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = photos, no_json)]
pub struct MountCard(pub String, pub String);

/// Asks for photos (false) or a folder (true) to import.
#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = photos, no_json)]
pub struct PickImport(pub bool);

/// Plugged in, formatted as cameras do, not mounted: (device, name).
fn unmounted() -> Vec<(String, String)> {
    let Ok(out) = Command::new("lsblk").args(["-J", "-b", "-o", "PATH,SIZE,MOUNTPOINT,LABEL,FSTYPE,HOTPLUG,RM", "-l"]).output() else { return Vec::new() };
    parse(&out.stdout)
}

fn parse(json: &[u8]) -> Vec<(String, String)> {
    let v: serde_json::Value = serde_json::from_slice(json).unwrap_or_default();
    let mut found = Vec::new();
    for d in v["blockdevices"].as_array().into_iter().flatten() {
        let removable = d["hotplug"] == true || d["rm"] == true;
        if !removable || !d["mountpoint"].is_null() || !matches!(d["fstype"].as_str(), Some("exfat" | "vfat")) {
            continue;
        }
        let Some(path) = d["path"].as_str() else { continue };
        let name = match d["label"].as_str().filter(|l| !l.is_empty()) {
            Some(l) => l.to_string(),
            None => format!("{:.0} GB Card", d["size"].as_f64().unwrap_or(0.) / 1e9),
        };
        found.push((path.to_string(), name));
    }
    found
}

/// Mounts `dev`; where it is now.
fn mount(dev: &str) -> Result<String, String> {
    let out = Command::new("udisksctl").args(["mount", "-b", dev]).env("LC_ALL", "C").output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    // "Mounted /dev/x at /run/media/user/Label"
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_once(" at ").map(|(_, p)| p.trim().trim_end_matches('.').to_string()).ok_or_else(|| "no mount point".into())
}

/// Unmounts what is mounted at `at`, so that it can be taken out.
pub fn unmount(at: &str) -> Result<(), String> {
    let dev = Command::new("findmnt").args(["-n", "-o", "SOURCE", "--mountpoint", at]).output().map_err(|e| e.to_string())?;
    let dev = String::from_utf8_lossy(&dev.stdout).trim().to_string();
    if dev.is_empty() {
        return Err("it isn't mounted any more".into());
    }
    let out = Command::new("udisksctl").args(["unmount", "-b", &dev]).env("LC_ALL", "C").output().map_err(|e| e.to_string())?;
    match String::from_utf8_lossy(&out.stderr).trim() {
        _ if out.status.success() => Ok(()),
        e if e.contains("busy") => Err("something is still using it".into()),
        e => Err(e.to_string()),
    }
}

impl Photos {
    pub fn import_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut items: Vec<Item> = self
            .sd_cards
            .iter()
            .map(|(hash, label, new)| {
                let text = match new {
                    Some(n) => format!("{label} ({n} new)"),
                    None => label.clone(),
                };
                Item::new(text, OpenCard(hash.clone(), label.clone()))
            })
            .collect();
        items.extend(unmounted().into_iter().map(|(dev, name)| Item::new(format!("{name} (not mounted)"), MountCard(dev, name))));
        if items.is_empty() {
            items.push(Item::new("No Memory Card Found", crate::ImportCard).enabled(false));
        }
        items.push(Item::Separator);
        items.push(Item::new("Choose Photos…", PickImport(false)));
        items.push(Item::new("Choose Folder…", PickImport(true)));
        lumen_ui::menu::open(window, at, items, cx);
    }

    /// The command: the first card, mounted first if need be, or what to do about none.
    pub fn open_first_card(&mut self, cx: &mut Context<Self>) {
        if let Some((h, l, _)) = self.sd_cards.first().cloned() {
            return self.open_card(h, l, cx);
        }
        match unmounted().into_iter().next() {
            Some((dev, name)) => self.mount_card(dev, name, cx),
            None => self.toast("No memory card found. You can also drop files or folders on the window.", false, cx),
        }
    }

    pub fn mount_card(&mut self, dev: String, name: String, cx: &mut Context<Self>) {
        self.progress(format!("Opening {name}…"), cx);
        cx.spawn(async move |this, cx| {
            let at = cx.background_executor().spawn(async move { mount(&dev) }).await;
            let at = match at {
                Ok(at) => at,
                Err(e) => {
                    let _ = this.update(cx, |t, cx| t.toast(format!("Couldn't open {name}: {e}"), false, cx));
                    return;
                }
            };
            if !std::path::Path::new(&at).join("DCIM").is_dir() {
                let _ = this.update(cx, |t, cx| t.toast(format!("{name} has no camera folder (DCIM). Use Import › Choose Folder…"), false, cx));
                return;
            }
            // The engine names a card by its mount folder and looks for new ones every 3 s.
            let label = at.rsplit('/').next().unwrap_or("").to_string();
            for _ in 0..20 {
                let list = cx.background_executor().spawn(async { api::get("/api/sdcards") }).await;
                let hash = list.ok().and_then(|v| v["items"].as_array()?.iter().find(|c| c["label"] == label.as_str())?["hash"].as_str().map(String::from));
                if let Some(hash) = hash {
                    let _ = this.update(cx, |t, cx| {
                        t.org.toast = None;
                        t.load_cards(cx);
                        t.open_card(hash, label, cx);
                    });
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(500)).await;
            }
            let _ = this.update(cx, |t, cx| t.toast(format!("{name} is mounted, but the library didn't find it"), false, cx));
        })
        .detach();
    }

    pub fn pick_import(&mut self, folder: bool, cx: &mut Context<Self>) {
        let ask = cx.prompt_for_paths(PathPromptOptions { files: !folder, directories: folder, multiple: !folder, prompt: Some("Import".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = ask.await {
                let _ = this.update(cx, |t, cx| t.import_paths(&p, cx));
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unmounted_cards() {
        let j = br#"{"blockdevices":[
            {"path":"/dev/mmcblk0","size":128034708992,"mountpoint":null,"label":null,"fstype":null,"hotplug":true,"rm":false},
            {"path":"/dev/mmcblk0p1","size":128017930240,"mountpoint":null,"label":null,"fstype":"exfat","hotplug":true,"rm":false},
            {"path":"/dev/sda1","size":64000000000,"mountpoint":"/run/media/me/X","label":"X","fstype":"vfat","hotplug":true,"rm":true},
            {"path":"/dev/sdb1","size":64000000000,"mountpoint":null,"label":"SONY","fstype":"exfat","hotplug":true,"rm":true},
            {"path":"/dev/nvme0n1p1","size":2147483648,"mountpoint":null,"label":null,"fstype":"vfat","hotplug":false,"rm":false}]}"#;
        assert_eq!(super::parse(j), [("/dev/mmcblk0p1".to_string(), "128 GB Card".to_string()), ("/dev/sdb1".into(), "SONY".into())]);
    }
}
