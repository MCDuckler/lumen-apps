//! Photoshopper3000's library engine: the catalog, RAW decoding, thumbnails, edits and
//! everything else behind the app, as an HTTP server on this computer.

mod albums;
mod board_export;
mod boards;
mod bucket;
mod cards;
mod catalog;
mod codec;
mod config;
mod convert;
mod db;
mod denoise;
mod edits;
mod events;
mod export;
mod http;
mod images;
mod import;
mod jobs;
mod looks;
mod media;
mod noise;
mod phone;
mod photos;
mod publish;
mod raw;
mod recipe;
mod slideshow;
mod sync;
mod thumbs;
mod trash;
mod watch;

use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::Router;
use http::h;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{mpsc::Sender, Arc, Mutex, RwLock};

pub struct App {
    pub cfg: config::Config,
    pub db: db::Db,
    pub photos_root: RwLock<Option<PathBuf>>,
    pub events: events::Bus,
    pub thumbs: thumbs::Thumbs,
    pub publisher: publish::Publisher,
    pub phone: phone::Access,
    pub jobs: jobs::Jobs,
    pub imports: import::Imports,
    pub cards: cards::Cards,
    pub denoiser: denoise::Denoiser,
    pub luts: Mutex<Vec<(String, Arc<p3k_render::lut::Lut>)>>,
    /// RAW decodes at once, film renders at preview and at full size.
    pub decodes: images::Slots,
    pub film_small: images::Slots,
    pub film_full: images::Slots,
    pub scanning: Mutex<()>,
    /// Low-priority threads for reading metadata.
    pub background: rayon::ThreadPool,
    watcher: Mutex<Option<Sender<watch::Msg>>>,
    last_request: std::sync::atomic::AtomicU64,
}

impl App {
    fn new(cfg: config::Config) -> Result<App, Box<dyn std::error::Error>> {
        Ok(App {
            db: db::Db::open(&cfg.db_path)?,
            photos_root: RwLock::new(cfg.photos_root.clone()),
            events: events::Bus::new(),
            thumbs: Default::default(),
            publisher: publish::Publisher::new(cfg.galleries.clone()),
            phone: phone::Access::new(cfg.lan, cfg.token.clone()),
            jobs: Default::default(),
            imports: Default::default(),
            cards: Default::default(),
            denoiser: Default::default(),
            luts: Default::default(),
            decodes: images::Slots::new(2),
            film_small: images::Slots::new(3),
            film_full: images::Slots::new(1),
            scanning: Mutex::new(()),
            background: rayon::ThreadPoolBuilder::new().start_handler(|_| thumbs::be_nice()).build()?,
            watcher: Mutex::new(None),
            last_request: (db::now() as u64).into(),
            cfg,
        })
    }

    /// Nobody needs the engine now: no window, no phone, no gallery to keep up, no work left.
    fn idle(&self) -> bool {
        self.last_request.load(std::sync::atomic::Ordering::Relaxed) + 300 < db::now() as u64
            && self.events.listeners() == 0
            && self.jobs.idle()
            && self.thumbs.status()["queued"] == 0
            && self.scanning.try_lock().is_ok()
            && !*self.phone.open.borrow()
            && self.cfg.trusted_hosts.is_empty()
            && !publish::keeps_up(self)
    }

    pub fn rewatch(&self, m: watch::Msg) {
        if let Some(w) = self.watcher.lock().unwrap().as_ref() {
            let _ = w.send(m);
        }
    }
}

fn router(app: Arc<App>) -> Router {
    use {albums as al, boards as bo, edits as ed, looks as lk, photos as ph, import as im, cards as ca, export as ex, convert as co, publish as pu, sync as sy, phone as pn, slideshow as sl, denoise as dn};
    let api = Router::new()
        .route("/health", get(h(ph::health)))
        .route("/quit", post(h(ph::quit)))
        .route("/setup", get(h(ph::setup)).post(h(ph::setup_save)))
        .route("/photos", get(h(ph::list)))
        .route("/photos/count", get(h(ph::count)))
        .route("/photos/ids", get(h(ph::ids)))
        .route("/photos/sections", get(h(ph::sections)))
        .route("/photos/items", get(h(ph::items)))
        .route("/photos/batch", post(h(ph::rate_many)))
        .route("/photos/flags", post(h(ph::flags)))
        .route("/photos/meta", post(h(ph::meta)))
        .route("/photos/dates", post(h(ph::dates)))
        .route("/photos/trash", post(h(ph::trash)))
        .route("/photos/restore", post(h(ph::restore)))
        .route("/photos/delete_now", post(h(ph::delete_now)))
        .route("/photos/boards", post(h(bo::r_of_photos)))
        .route("/photos/{id}", get(h(ph::one)).patch(h(ph::rate_one)))
        .route("/photos/{id}/thumb", get(h(ph::thumb)))
        .route("/photos/{id}/edited_thumb", get(h(ph::edited_thumb)))
        .route("/photos/{id}/preview", get(h(ph::preview)))
        .route("/photos/{id}/edited_preview", get(h(ph::edited_preview)))
        .route("/photos/{id}/base", get(h(ph::base)))
        .route("/photos/{id}/base16", get(h(ph::base16)))
        .route("/photos/{id}/base_linear", get(h(ph::base_linear)))
        .route("/photos/{id}/preview_edit", post(h(ph::preview_edit)))
        .route("/photos/{id}/render", post(h(ph::render)))
        .route("/photos/{id}/prepare", post(h(ph::prepare)))
        .route("/photos/{id}/film_print", post(h(ph::film_print)))
        .route("/photos/{id}/film_tile", get(h(ph::film_tile)))
        .route("/photos/{id}/lut_preview", get(h(ph::lut_preview)))
        .route("/photos/{id}/auto", get(h(ph::auto)))
        .route("/photos/{id}/auto_tone", get(h(ph::auto_tone)))
        .route("/photos/{id}/histogram", get(h(ph::histogram)))
        .route("/photos/{id}/original", get(ph::original))
        .route("/photos/{id}/albums", get(h(al::r_of_photo)))
        .route("/photos/{id}/edit", get(h(ed::r_get)).put(h(ed::r_put)).delete(h(ed::r_delete)))
        .route("/edits", get(h(ed::r_list)))
        .route("/edits/batch", post(h(ed::r_batch)))
        .route("/thumbs", get(h(ph::thumbs)))
        .route("/keywords", get(h(ph::keywords)))
        .route("/scan", post(h(ph::scan)))
        .route("/folders", get(h(ph::folders)))
        .route("/library/summary", get(h(ph::summary)))
        .route("/library/duplicates", get(h(ph::duplicates)))
        .route("/library/roots", get(h(ph::roots)).post(h(ph::root_add)).delete(h(ph::root_remove)))
        .route("/activity", get(h(ph::activity)))
        .route("/changes", get(h(events::changes)))
        .route("/events", get(events::stream))
        .route("/film/catalog", get(h(ph::film_catalog)))
        .route("/film/convert", get(h(co::r_status)).post(h(co::r_start)))
        .route("/film/convert/plan", get(h(co::r_plan)))
        .route("/film/convert/revert", post(h(co::r_revert)))
        .route("/batch_render", post(h(ex::r_start)))
        .route("/batch_render/jobs/{id}", get(h(ex::r_job)))
        .route("/batch_render/jobs/{id}/cancel", post(h(ex::r_cancel)))
        .route("/batch_render/jobs/{id}/download", get(h(ex::r_zip)))
        .route("/batch_render/jobs/{id}/files/{name}", get(h(ex::r_file)))
        .route("/denoise", get(h(dn::r_info)).post(h(dn::r_start)))
        .route("/denoise/jobs/{id}", get(h(dn::r_job)))
        .route("/denoise/jobs/{id}/cancel", post(h(dn::r_cancel)))
        .route("/photos/{id}/denoise", get(h(dn::r_photo)).delete(h(dn::r_delete)))
        .route("/photos/{id}/denoise/preview", post(h(dn::r_preview)))
        .route("/slideshow", get(h(sl::r_can)).post(h(sl::r_start)))
        .route("/slideshow/jobs/{id}", get(h(sl::r_job)))
        .route("/slideshow/jobs/{id}/cancel", post(h(sl::r_cancel)))
        .route("/slideshow/jobs/{id}/video", get(h(sl::r_video)))
        .route("/import", get(h(im::r_list)))
        .route("/import/check", post(h(im::r_check)))
        .route("/import/verify", post(h(im::r_verify)))
        .route("/import/local", post(h(im::r_local)))
        .route("/import/sessions", post(h(im::r_create)))
        .route("/import/sessions/{id}", get(h(im::r_view)))
        .route("/import/sessions/{id}/close", post(h(im::r_close)))
        .route("/import/sessions/{id}/files/{fid}", put(h(im::r_chunk)))
        .route("/import/sessions/{id}/files/{fid}/retry", post(h(im::r_retry)))
        .route("/import/card/{card}", post(h(ca::r_import)))
        .route("/import/card/{card}/clear", post(h(ca::r_clear)))
        .route("/sdcards", get(h(ca::r_list)))
        .route("/sdcards/jobs/{id}", get(h(ca::r_job)))
        .route("/sdcards/{card}/acknowledge", post(h(ca::r_seen)))
        .route("/sdcards/{card}/photos", get(h(ca::r_photos)))
        .route("/sdcards/{card}/photos/{*rest}", get(h(ca::r_thumb)))
        .route("/sdcards/{card}/thumb", get(h(ca::r_thumb)))
        .route("/activity/galleries", get(h(pu::r_changed)))
        .route("/publish/status", get(h(pu::r_status)))
        .route("/publish/check", get(h(pu::r_check)))
        .route("/publish/settings", get(h(pu::r_settings)).put(h(pu::r_settings_save)))
        .route("/publish/targets", get(h(pu::r_list)).post(h(pu::r_create)))
        .route("/publish/targets/{id}", get(h(pu::r_get)).patch(h(pu::r_update)).delete(h(pu::r_delete)))
        .route("/publish/targets/{id}/plan", get(h(pu::r_plan)))
        .route("/publish/targets/{id}/sync", post(h(pu::r_sync)))
        .route("/publish/targets/{id}/refresh_link", post(h(pu::r_move)))
        .route("/publish/targets/{id}/reconcile", post(h(pu::r_reconcile)))
        .route("/publish/targets/{id}/qr.png", get(h(pu::r_qr)))
        .route("/publish/jobs/{id}", get(h(pu::r_job)))
        .route("/ops", post(h(sy::r_ops)))
        .route("/sync/set", get(h(sy::r_set)).post(h(sy::r_add)).delete(h(sy::r_remove)))
        .route("/sync/prepare", post(h(sy::r_prepare)))
        .route("/photos/{id}/export", get(h(sy::r_export)))
        .route("/phone", get(h(pn::r_status)).put(h(pn::r_save)))
        .route("/phone/qr.png", get(h(pn::r_qr)))
        .route("/albums", get(h(al::r_list)).post(h(al::r_create)))
        .route("/albums/{id}", get(h(al::r_get)).patch(h(al::r_change)).delete(h(al::r_delete)))
        .route("/albums/{id}/members", post(h(al::r_add)).delete(h(al::r_remove)))
        .route("/albums/{id}/order", put(h(al::r_order)))
        .route("/albums/{id}/order_mode", put(h(al::r_order_mode)))
        .route("/albums/{id}/board", get(h(bo::r_album)))
        .route("/boards", get(h(bo::r_list)).post(h(bo::r_create)))
        .route("/boards/{id}", get(h(bo::r_get)).patch(h(bo::r_patch)).delete(h(bo::r_delete)))
        .route("/boards/{id}/export", get(h(board_export::r_export)))
        .route("/boards/{id}/ops", post(h(bo::r_ops)))
        .route("/presets", get(h(lk::r_presets)).post(h(lk::r_preset_create)))
        .route("/presets/{id}", axum::routing::patch(h(lk::r_preset_update)).delete(h(lk::r_preset_delete)))
        .route("/presets/{id}/photos", get(h(lk::r_preset_photos)))
        .route("/presets/{id}/apply-linked", post(h(lk::r_preset_apply)))
        .route("/collections", get(h(lk::r_collections)).post(h(lk::r_collection_create)))
        .route("/collections/{id}", axum::routing::patch(h(lk::r_collection_rename)).delete(h(lk::r_collection_delete)))
        .route("/collections/{id}/members", post(h(lk::r_member_add)).delete(h(lk::r_member_remove)))
        .route("/favorites", post(h(lk::r_favorite_add)).delete(h(lk::r_favorite_remove)))
        .route("/luts", get(h(lk::r_luts)))
        .route("/luts/{*name}", get(h(lk::r_lut)))
        .route("/overlays/{kind}", get(h(lk::r_overlays)))
        .route("/overlays/{kind}/{name}", get(h(lk::r_overlay)));
    Router::new().nest("/api", api).layer(DefaultBodyLimit::max(64 << 20)).layer(axum::middleware::from_fn_with_state(app.clone(), guard)).with_state(app)
}

fn local_name(host: &str) -> bool {
    let name = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[') } else { host.split(':').next().unwrap_or("") };
    name == "localhost" || name.ends_with(".local") || name.parse::<IpAddr>().is_ok()
}

/// Who may talk to the engine: programs on this computer; others only with the token, and
/// never about its settings. Web pages never, not even local ones: without this, any site open
/// in a browser could delete photos by posting to 127.0.0.1.
async fn guard(State(app): State<Arc<App>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    app.last_request.store(db::now() as u64, std::sync::atomic::Ordering::Relaxed);
    match allowed(&app, peer, req.uri().path(), req.headers()) {
        Ok(()) => next.run(req).await,
        Err(e) => e.into_response(),
    }
}

fn allowed(app: &App, peer: SocketAddr, path: &str, headers: &axum::http::HeaderMap) -> http::Res<()> {
    let head = |k: &str| headers.get(k).and_then(|v| v.to_str().ok());
    let host = head("host").unwrap_or("");
    let name = host.split(':').next().unwrap_or("");
    let proxied = ["x-forwarded-for", "x-forwarded-host", "forwarded"].iter().any(|h| headers.contains_key(*h));
    let trusted = proxied && app.cfg.trusted_hosts.iter().any(|t| t.eq_ignore_ascii_case(name));
    if headers.contains_key("origin") || head("sec-fetch-site").is_some_and(|s| s != "none") || !(local_name(host) || trusted) {
        return http::bad(403, "not for web pages");
    }
    let here = peer.ip().to_canonical().is_loopback();
    if here && !proxied {
        return Ok(());
    }
    if ["/api/setup", "/api/quit", "/api/phone", "/api/publish/settings", "/api/library/roots"].iter().any(|p| path.starts_with(p)) {
        return http::bad(403, "only on the computer itself");
    }
    if here && trusted {
        return Ok(());
    }
    let given = head("authorization").and_then(|a| a.strip_prefix("Bearer ")).unwrap_or("");
    // Compared by hash: how long it takes says nothing about the token.
    match app.phone.token.read().unwrap().as_deref() {
        Some(t) if t.len() >= 16 && recipe::sha_hex(t.as_bytes()) == recipe::sha_hex(given.as_bytes()) => Ok(()),
        _ => http::bad(401, "pair this device first"),
    }
}

async fn listen(port: u16, open: bool) -> Result<tokio::net::TcpListener, String> {
    let ip: IpAddr = if open { [0, 0, 0, 0].into() } else { [127, 0, 0, 1].into() };
    tokio::net::TcpListener::bind((ip, port)).await.map_err(|e| format!("port {port}: {e}"))
}

/// Pictures are hundreds of megabytes each; glibc would keep them for later. Big blocks go
/// back to the system at once, the small rest every minute.
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: plain libc calls, the first two before any thread exists.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 4 << 20);
        libc::mallopt(libc::M_ARENA_MAX, 8);
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            libc::malloc_trim(0);
        });
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The engine calls itself for work that takes a lot of memory: all of it is back at the end.
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--denoise") {
        noise::child(args.get(2).map_or("", String::as_str));
        return Ok(());
    }
    give_back();
    tokio::runtime::Builder::new_multi_thread().worker_threads(4).max_blocking_threads(64).enable_all().build()?.block_on(run())
}

/// The app's window started this engine.
pub fn from_app() -> bool {
    std::env::var_os("P3K_FROM_APP").is_some()
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = config::Config::load();
    // First of all: a second engine must not touch the database.
    let listener = listen(cfg.port, false).await?;
    let app = Arc::new(App::new(cfg)?);
    eprintln!("engine: http://{} library {}", listener.local_addr()?, app.cfg.db_path.display());
    thumbs::start(&app);
    *app.watcher.lock().unwrap() = Some(watch::start(&app));
    export::clean_up(&app);
    slideshow::clean_up(&app);
    if app.photos_root.read().unwrap().is_some() {
        import::close_old(&app).unwrap_or_else(|e| eprintln!("engine: imports: {e}"));
    }
    cards::start(&app);
    publish::start(&app);
    let a = app.clone();
    std::thread::spawn(move || {
        thumbs::be_nice();
        loop {
            for r in [events::prune(&a), boards::purge_tombstones(&a), import::fingerprint_all(&a)] {
                r.unwrap_or_else(|e| eprintln!("engine: housekeeping: {e}"));
            }
            std::thread::sleep(std::time::Duration::from_secs(600));
        }
    });
    // Started by a window (not by the system): it leaves when it has nothing left to do.
    if from_app() {
        let a = app.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
            if a.idle() {
                std::process::exit(0);
            }
        });
    }
    let port = app.cfg.port;
    let mut open = app.phone.open.subscribe();
    let service = router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let serve = async {
        let mut first = Some(listener);
        loop {
            let want = *open.borrow_and_update();
            let l = match first.take().filter(|_| !want) {
                Some(l) => l,
                None => match listen(port, want).await {
                    Err(e) if want => {
                        eprintln!("engine: {e}");
                        listen(port, false).await?
                    }
                    l => l?,
                },
            };
            let seen = if want { phone::announce(&app) } else { None };
            // Connections that are open stay so; only the door moves.
            tokio::select! {
                _ = std::future::IntoFuture::into_future(axum::serve(l, service.clone())) => {}
                _ = open.changed() => {}
            }
            if let Some(d) = seen {
                let _ = d.shutdown();
            }
        }
        #[allow(unreachable_code)]
        Ok::<(), String>(())
    };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    // Event streams never end by themselves, so there is no waiting for them: every write is
    // a database transaction or an atomic rename.
    tokio::select! {
        r = serve => r?,
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    std::process::exit(0)
}
