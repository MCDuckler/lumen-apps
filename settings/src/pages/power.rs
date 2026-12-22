//! Battery: level, state, health, Energy Mode, charge limit, Low Power on battery.

use super::*;
use crate::widgets::*;
use gpui::{div, prelude::*, AnyElement, Context, Window};
use lumen_status::{cmd, present};

pub fn battery(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let st = s.st.clone();
    let mut col = div().flex().flex_col().child(header(Page::Battery, "Charge, Energy Mode and what keeps the battery healthy."));
    let Some(p) = st.power.clone() else {
        return col.child(note("UPower isn't running.")).into_any_element();
    };
    if p.battery {
        let (ink, _) = present::battery_look(&p);
        let color = match ink {
            present::BatteryInk::Critical => 0xff453a,
            present::BatteryInk::Low => 0xff9f0a,
            present::BatteryInk::Saver => 0xffd60a,
            _ => 0x30d158,
        };
        let mut v = vec![
            div().flex().flex_col().gap(gpui::px(8.)).p(gpui::px(12.)).child(row_sub(format!("{}%", p.percent), present::battery_text(&p), none()).px(gpui::px(0.))).child(meter(p.percent as f32 / 100.0, color)).into_any_element(),
        ];
        if let Some(h) = p.health {
            v.push(row_sub("Battery health", "Full charge now compared with when new", value(format!("{h}%"))).into_any_element());
        }
        v.push(row("Power source", value(if p.on_battery { "Battery" } else { "Power adapter" })).into_any_element());
        col = col.child(rows(v));
    } else {
        col = col.child(rows(vec![row("Power source", value("Power adapter (no battery)")).into_any_element()]));
    }
    if !p.profiles.is_empty() {
        let ids = ["power-saver", "balanced", "performance"];
        let labels = ["Low Power", "Automatic", "High Power"];
        let avail: Vec<usize> = (0..3).filter(|i| p.profiles.iter().any(|x| x == ids[*i])).collect();
        let lbl: Vec<&str> = avail.iter().map(|i| labels[*i]).collect();
        let sel = avail.iter().position(|i| ids[*i] == p.profile).unwrap_or(usize::MAX);
        let mut v = vec![row_sub("Energy Mode", if p.degraded.is_empty() { "Low Power saves battery; High Power is fastest" } else { "High Power is held back (hot or on a lap)" }, div().flex().items_center().gap(gpui::px(6.)).child(state_or(s, "profile", gpui::Empty.into_any_element())).child(seg("profile", &lbl, sel, window, cx, move |t, i, cx| {
            let p = ids[avail[i]];
            t.run("profile", move || cmd::set_profile(p), cx);
        }))).into_any_element()];
        if p.battery {
            v.push(row_sub("Low Power at 20 % on battery", "Switches Energy Mode down when the battery runs low", conf_toggle("auto_saver", true, s, window, cx)).into_any_element());
        }
        col = col.child(section("Energy")).child(rows(v));
    }
    if p.battery {
        let limit = match p.charge_limit {
            Some(l) if l < 100 => format!("Charges up to {l}%"),
            Some(_) => "Charges to 100%".into(),
            None => "Not supported by this battery".into(),
        };
        let v = match p.charge_limit {
            Some(cur) if crate::sys::has_asusctl() => {
                const LIMITS: [u8; 3] = [60, 80, 100];
                let sel = LIMITS.iter().position(|l| *l == cur).unwrap_or(usize::MAX);
                let trail = div().flex().items_center().gap(gpui::px(6.)).child(state_or(s, "charge", gpui::Empty.into_any_element())).child(seg("charge", &["60 %", "80 %", "100 %"], sel, window, cx, |t, i, cx| {
                    let l = LIMITS[i];
                    t.run("charge", move || crate::sys::set_charge_limit(l), cx);
                }));
                vec![row_sub("Charge limit", if sel == usize::MAX { limit } else { "Stopping short of full keeps the battery healthy longer; 100 % before a long trip".into() }, trail).into_any_element()]
            }
            Some(_) => vec![
                row_sub("Charge limit", "Stopping short of full keeps the battery healthy longer", value(limit)).into_any_element(),
                row_sub("Change the limit", "With your laptop vendor's tool (charge_control_end_threshold is root-only)", none()).into_any_element(),
            ],
            None => vec![row_sub("Charge limit", "Stopping short of full keeps the battery healthy longer", value(limit)).into_any_element()],
        };
        col = col.child(section("Battery Health")).child(rows(v));
    }
    if !p.peripherals.is_empty() {
        let v = p.peripherals.iter().map(|d| row_sub(d.name.clone(), d.kind.clone(), value(format!("{}%", d.percent))).into_any_element()).collect();
        col = col.child(section("Devices")).child(rows(v));
    }
    col = col.child(section("Sleep")).child(rows(vec![row_sub("Lock and sleep", "Lock after idle is on the Lock Screen page", button("go-lock", "Lock Screen…", cx, |t, _, cx| t.go(Page::Lock, cx))).into_any_element()]));
    col.into_any_element()
}
