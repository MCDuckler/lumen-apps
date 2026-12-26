//! The iPhone app: changes made while it was offline, and the set of photos it keeps in the
//! phone's own library.

use crate::db::now;
use crate::http::{bad, bytes, ok, strings, Error, Res, Rq, NO_STORE};
use crate::{albums, codec, edits, events, publish, recipe, App};
use axum::response::Response;
use rusqlite::params;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

// ------------------------------------------------------------------ offline changes

/// Applies a client's queued changes, each only where nothing newer happened since. One result
/// per change; a bad one doesn't stop the rest.
pub fn r_ops(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let ops = b["ops"].as_array().filter(|o| (1..=2000).contains(&o.len())).ok_or_else(|| Error::new(422, "ops: a list of 1 to 2000 changes is required"))?;
    let origin = rq.origin();
    let mut out = Vec::new();
    for o in ops {
        let mut r = json!({"client_op_id": o["client_op_id"], "op": o["op"], "applied": false});
        match op(app, o, origin.as_deref()) {
            Ok(v) => v.as_object().into_iter().flatten().for_each(|(k, v)| r[k] = v.clone()),
            Err(e) if e.status >= 500 => return Err(e), // ours, not the change's: the client tries again
            Err(e) => r["error"] = e.detail,
        }
        out.push(r);
    }
    app.publisher.kick();
    ok(json!({"results": out, "head": events::head(app)?}))
}

fn op(app: &App, o: &Value, origin: Option<&str>) -> Res<Value> {
    let Some(ts) = o["ts"].as_f64() else { return bad(422, "ts required") };
    // A phone whose clock is ahead must not win against every later change.
    let ts = ts.min(now());
    let one = o["photo_id"].as_str().map(str::to_string);
    let ids: Vec<String> = match o["photo_ids"].as_array() {
        Some(a) if !a.is_empty() => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => one.clone().into_iter().collect(),
    };
    if ids.is_empty() {
        return bad(422, "photo_id(s) required");
    }
    let photo = || one.clone().ok_or_else(|| Error::new(422, "photo_id required"));
    match o["op"].as_str().unwrap_or("") {
        "rating" => {
            let Some(n) = o["rating"].as_i64().filter(|r| (-1..=5).contains(r)) else { return bad(422, "rating between -1 and 5 required") };
            let done = app.set_ratings(&ids, n, Some(ts), true)?;
            if done > 0 {
                events::record_many(app, "rating", &ids, None, json!({"rating": n}), origin)?;
            }
            Ok(json!({"applied": done > 0, "skipped": ids.len() - done}))
        }
        "flag" => {
            let (f, h) = (o["favorite"].as_bool(), o["hidden"].as_bool());
            if f.or(h).is_none() {
                return bad(422, "favorite or hidden required");
            }
            let done = app.set_flags(&ids, f, h, Some(ts), true)?;
            let mut p = json!({});
            for (k, v) in [("favorite", f), ("hidden", h)] {
                if let Some(v) = v {
                    p[k] = json!(v);
                }
            }
            if !done.is_empty() {
                events::record_many(app, "flag", &done, None, p, origin)?;
            }
            Ok(json!({"applied": !done.is_empty(), "skipped": ids.len() - done.len()}))
        }
        "edit" => {
            let id = photo()?;
            edits::editable(app, &id)?;
            let r = recipe::normalize(&o["recipe"])?;
            // A preset deleted meanwhile: the edit counts all the same.
            let preset = match o["preset_id"].as_i64() {
                Some(p) if app.db.conn()?.prepare("SELECT 1 FROM presets WHERE id=?")?.exists([p])? => Some(p),
                _ => None,
            };
            let at = edits::put(&*app.db.conn()?, &id, &r, preset, Some(ts), true)?;
            if let Some(t) = at {
                events::record_many(app, "edit", &[id.clone()], None, json!({"preset_id": preset, "updated_at": t}), origin)?;
                app.thumbs.soon(&id);
            }
            Ok(json!({"applied": at.is_some()}))
        }
        "edit_delete" => {
            let id = photo()?;
            let n = app.db.conn()?.execute("DELETE FROM saved_edits WHERE photo_id=? AND updated_at < ?", params![id, ts])?;
            if n > 0 {
                events::record_many(app, "edit_delete", &[id.clone()], None, json!({}), origin)?;
                app.thumbs.soon(&id);
            }
            Ok(json!({"applied": n > 0}))
        }
        k @ ("album_add" | "album_remove") => {
            let Some(a) = o["album_id"].as_i64() else { return bad(422, "album_id required") };
            let n = if k == "album_add" { albums::add(app, a, &ids, origin)? } else { albums::remove(app, a, &ids, origin)? };
            Ok(json!({"applied": true, "count": n}))
        }
        _ => bad(422, "unknown change"),
    }
}

// ------------------------------------------------------------------ the phone's set

fn fresh(app: &App, id: &str, hash: &str) -> bool {
    let d = app.cfg.sub("renders");
    d.join(format!("{id}.jpg")).is_file() && std::fs::read(d.join(format!("{id}.json"))).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).is_some_and(|m| m["recipe_hash"] == hash)
}

/// Every photo the phone should hold, with the hash of its current look; the phone compares
/// that with what it has.
pub fn r_set(app: &Arc<App>, _: Rq) -> Res<Response> {
    type S = (String, String, f64, Option<String>, bool);
    let v: Vec<S> = app
        .db
        .conn()?
        .prepare("SELECT s.photo_id, s.variant, s.added_at, e.recipe_json, p.missing_since IS NOT NULL OR p.deleted_at IS NOT NULL FROM sync_items s JOIN photos p ON p.id=s.photo_id LEFT JOIN saved_edits e ON e.photo_id=p.id WHERE p.kind != 'video' ORDER BY COALESCE(p.capture_dt,''), p.filename")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<Result<_, _>>()?;
    let plain = recipe::default();
    let mut out = Vec::new();
    for (id, variant, at, edit, gone) in v {
        let r = edit.and_then(|j| recipe::normalize(&serde_json::from_str(&j).ok()?).ok());
        let r = r.as_ref().unwrap_or(&plain);
        let hash = recipe::hash(r);
        let i = app.item(&id)?;
        out.push(json!({
            "id": id, "variant": variant, "added_at": at, "filename": i["filename"], "capture_dt": i["capture_dt"], "rating": i["rating"].as_i64().unwrap_or(0), "w": i["w"], "h": i["h"],
            "edited_at": i["edited_at"], "recipe_hash": hash, "rendered": fresh(app, &id, &hash), "available": !gone || publish::drawable(app, &id, r), "full_available": !gone,
        }));
    }
    ok(json!({"head": events::head(app)?, "count": out.len(), "items": out}))
}

pub fn r_add(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let ids = strings(&b, "photo_ids", 20000)?;
    let variant = if b["variant"] == "web" { "web" } else { "full" };
    let mut n = 0;
    {
        let mut c = app.db.conn()?;
        let tx = c.transaction()?;
        for i in &ids {
            n += tx.execute("INSERT INTO sync_items(photo_id, variant, added_at) SELECT id, ?, ? FROM photos WHERE id=? AND kind != 'video' ON CONFLICT(photo_id) DO UPDATE SET variant=excluded.variant", params![variant, now(), i])?;
        }
        tx.commit()?;
    }
    events::record_many(app, "sync_add", &ids, None, json!({"variant": variant}), rq.origin().as_deref())?;
    prepare(app)?;
    ok(json!({"added": n, "variant": variant}))
}

pub fn r_remove(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let ids = strings(&rq.json()?, "photo_ids", 20000)?;
    let mut n = 0;
    {
        let mut c = app.db.conn()?;
        let tx = c.transaction()?;
        for i in &ids {
            n += tx.execute("DELETE FROM sync_items WHERE photo_id=?", [i])?;
        }
        tx.commit()?;
    }
    events::record_many(app, "sync_remove", &ids, None, json!({}), rq.origin().as_deref())?;
    ok(json!({"removed": n}))
}

/// Renders what the phone will ask for next, so its downloads don't wait. One run at a time;
/// photos added meanwhile are picked up by the same one.
fn prepare(app: &Arc<App>) -> Res<usize> {
    let ids: Vec<String> = app.db.conn()?.prepare("SELECT photo_id FROM sync_items ORDER BY added_at")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    if app.jobs.last("prepare").is_some_and(|j| !j.over()) {
        return Ok(ids.len());
    }
    let a = app.clone();
    let todo = ids.clone();
    app.jobs.start("prepare", json!({"total": todo.len(), "done": 0}), move |job| {
        for id in todo {
            let r = edits::get(&a, &id)?.map_or_else(recipe::default, |e| e.recipe);
            if !fresh(&a, &id, &recipe::hash(&r)) {
                if let Err(e) = publish::picture(&a, &id, &r) {
                    eprintln!("engine: preparing {id} for the phone: {e}");
                }
            }
            job.add("done", 1);
        }
        Ok(())
    });
    Ok(ids.len())
}
pub fn r_prepare(app: &Arc<App>, _: Rq) -> Res<Response> {
    ok(json!({"queued": prepare(app)?}))
}

// ------------------------------------------------------------------ a finished photo for the phone

fn attr(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#x27;")
}

/// The packet the phone reads back to know its photos again after a reinstall. Nothing from
/// the camera goes in but the date.
fn tag(id: &str, hash: &str, variant: &str, taken: Option<&str>, file: &str) -> Vec<u8> {
    let mut a = format!(r#"photoshopper:id="{}" photoshopper:hash="{}" photoshopper:variant="{variant}""#, attr(id), attr(hash));
    if let Some(t) = taken.filter(|t| t.len() >= 19 && t.is_ascii()) {
        a += &format!(r#" xmp:CreateDate="{}-{}-{}T{}""#, &t[..4], &t[5..7], &t[8..10], attr(&t[11..19]));
    }
    a += &format!(r#" photoshopper:filename="{}""#, attr(file));
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:photoshopper=\"https://photoshopper3000.duckduck.dance/ns/1.0/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" {a}/></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    )
    .into_bytes()
}

/// Puts an XMP packet into a JPEG: after the start, and after the JFIF header if there is one.
fn embed(jpeg: Vec<u8>, packet: &[u8]) -> Vec<u8> {
    let head = b"http://ns.adobe.com/xap/1.0/\0";
    let n = head.len() + packet.len() + 2;
    if !jpeg.starts_with(b"\xff\xd8") || n > 0xFFFF || jpeg.len() < 6 {
        return jpeg;
    }
    let at = if jpeg[2..4] == [0xff, 0xe0] { 4 + u16::from_be_bytes([jpeg[4], jpeg[5]]) as usize } else { 2 };
    let mut out = Vec::with_capacity(jpeg.len() + n + 2);
    out.extend(&jpeg[..at]);
    out.extend([0xff, 0xe1]);
    out.extend((n as u16).to_be_bytes());
    out.extend(head);
    out.extend(packet);
    out.extend(&jpeg[at..]);
    out
}

pub fn r_export(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let id = rq.p("id");
    let p = app.photo(id)?;
    if p.kind == "video" {
        return bad(422, "not for videos");
    }
    let r = edits::get(app, id)?.map_or_else(recipe::default, |e| e.recipe);
    let hash = recipe::hash(&r);
    if rq.q("hash").is_some_and(|h| h != hash) {
        return bad(409, format!("recipe changed: now {hash}"));
    }
    let (mut data, preview) = publish::picture(app, id, &r)?;
    let web = preview || rq.q("variant") == Some("web");
    let mut i = codec::decode_bytes(&data)?;
    if web && !preview {
        i = i.fit(2048);
        data = codec::jpeg_export(&i, 92)?;
    }
    let variant = if web { "web" } else { "full" };
    let file = Path::new(&p.path).file_name().unwrap_or_default().to_string_lossy().to_string();
    let data = embed(data, &tag(id, &hash, variant, p.capture_dt.as_deref(), &file));
    let mut out = bytes(data, "image/jpeg", NO_STORE)?;
    for (k, v) in [("x-recipe-hash", hash), ("x-variant", variant.into()), ("x-width", i.w.to_string()), ("x-height", i.h.to_string()), ("x-capture-dt", p.capture_dt.unwrap_or_default())] {
        if let Ok(v) = v.parse() {
            out.headers_mut().insert(k, v);
        }
    }
    Ok(out)
}
