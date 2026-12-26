//! Letting phones in: off until the user turns it on. Then the engine listens on the local
//! network too, for whoever has the token from the QR code, and announces itself there.

use crate::config::File;
use crate::http::{bytes, ok, Res, Rq, NO_STORE};
use crate::{codec, App};
use axum::response::Response;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::sync::{Arc, RwLock};

pub struct Access {
    /// Listening on the network now?
    pub open: tokio::sync::watch::Sender<bool>,
    pub token: RwLock<Option<String>>,
}

impl Access {
    pub fn new(open: bool, token: Option<String>) -> Access {
        // Never open without a token to ask for.
        Access { open: tokio::sync::watch::Sender::new(open && token.is_some()), token: RwLock::new(token) }
    }
}

/// This computer's address on the local network. Nothing is sent: a UDP "connection" only
/// makes the system choose the way out.
fn address() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(a) if !a.is_loopback() && !a.is_unspecified() => Some(a),
        _ => None,
    }
}

fn pairing(app: &App) -> Option<(String, String)> {
    let url = format!("http://{}:{}", address()?, app.cfg.port);
    let token = app.phone.token.read().unwrap().clone()?;
    Some((url.clone(), format!("photoedit://pair?url={}&token={token}", url.replace(':', "%3A").replace('/', "%2F"))))
}

fn status(app: &App) -> Value {
    let on = *app.phone.open.borrow();
    let p = pairing(app).filter(|_| on);
    json!({"enabled": on, "url": p.as_ref().map(|p| &p.0), "pair": p.as_ref().map(|p| &p.1)})
}
pub fn r_status(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(status(app))
}

/// `{enabled, new_token}`: a new token locks out every phone paired so far.
pub fn r_save(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let mut t = app.phone.token.write().unwrap();
    if b["new_token"] == true || t.as_ref().is_none_or(|t| t.len() < 16) {
        let mut r = [0u8; 24];
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut r)?;
        *t = Some(r.iter().map(|b| format!("{b:02x}")).collect());
    }
    let on = b["enabled"].as_bool().unwrap_or(*app.phone.open.borrow());
    let mut f = File::load(&app.cfg.file);
    (f.lan, f.token) = (on, t.clone());
    f.save(&app.cfg.file)?;
    drop(t);
    app.phone.open.send_replace(on);
    ok(status(app))
}

pub fn r_qr(app: &Arc<App>, _: Rq) -> Res<Response> {
    match pairing(app).filter(|_| *app.phone.open.borrow()) {
        Some((_, p)) => bytes(qr(&p)?, "image/png", NO_STORE),
        None => crate::http::bad(409, "turn on phone access first, and connect to a network"),
    }
}

/// A QR code as PNG, eight pixels a module.
pub fn qr(text: &str) -> Result<Vec<u8>, String> {
    let c = qrcode::QrCode::new(text).map_err(|e| e.to_string())?;
    let (n, m) = (c.width(), 8);
    let v = c.to_colors();
    let w = (n + 4) * m;
    let dark = |x: usize, y: usize| (2..n + 2).contains(&x) && (2..n + 2).contains(&y) && v[(y - 2) * n + x - 2] == qrcode::Color::Dark;
    let px: Vec<u16> = (0..w * w).flat_map(|i| [if dark(i % w / m, i / w / m) { 0 } else { 65535 }; 3]).collect();
    codec::png16(w, w, &px, false, true)
}

/// Announces the engine as `_photoedit._tcp` while phones may connect.
pub fn announce(app: &App) -> Option<mdns_sd::ServiceDaemon> {
    let d = mdns_sd::ServiceDaemon::new().ok()?;
    let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
    let host = host.trim().split('.').next().filter(|h| !h.is_empty()).unwrap_or("photoshopper3000").to_string();
    let ip = IpAddr::V4(address()?);
    let i = mdns_sd::ServiceInfo::new("_photoedit._tcp.local.", &format!("Photoshopper3000 on {host}"), &format!("{host}-p3k.local."), ip, app.cfg.port, &[("path", "/api/health")][..]).ok()?;
    d.register(i).ok()?;
    Some(d)
}
