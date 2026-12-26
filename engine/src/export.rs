//! Exporting many photos at once: finished JPEGs a client then fetches, one by one or zipped.

use crate::http::{bad, file, ok, strings, Res, Rq, NO_STORE};
use crate::{edits, photos, recipe, App};
use axum::response::Response;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Arc;

pub fn r_start(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let ids = strings(&b, "photo_ids", 20000)?;
    let within = |k: &str, lo: i64, hi: i64| match &b[k] {
        Value::Null => Ok(None),
        v => match v.as_i64().filter(|n| (lo..=hi).contains(n)) {
            Some(n) => Ok(Some(n)),
            None => bad(422, format!("{k} must be between {lo} and {hi}")),
        },
    };
    // For this export only; the saved recipes keep theirs.
    let (le, quality) = (within("long_edge", 256, 16384)?, within("quality", 50, 100)?);
    let only_edited = b["only_edited"] != false;
    let zip = b["zip"] != false;
    let init = json!({"done": 0, "total": ids.len(), "ok": 0, "skipped": 0, "errored": 0, "only_edited": only_edited, "as_zip": zip});
    let a = app.clone();
    let job = app.jobs.start("export", init, move |job| {
        let dir = a.cfg.sub("exports").join(&job.id);
        std::fs::create_dir_all(&dir)?;
        let mut used = HashSet::new();
        let mut files = Vec::new();
        for id in &ids {
            if job.stopped() {
                break;
            }
            match one(&a, id, only_edited, le, quality) {
                Ok(Some((stem, data))) => {
                    let mut n = 1;
                    let mut name = format!("{stem}-edit.jpg");
                    // Two folders may each have a DSC0001.
                    while !used.insert(name.clone()) {
                        n += 1;
                        name = format!("{stem}-edit-{n}.jpg");
                    }
                    std::fs::write(dir.join(&name), &data)?;
                    files.push(json!({"name": name, "url": format!("/api/batch_render/jobs/{}/files/{name}", job.id), "size": data.len()}));
                    job.add("ok", 1);
                }
                Ok(None) => job.add("skipped", 1),
                Err(e) => {
                    eprintln!("engine: export of {id}: {e}");
                    job.add("errored", 1);
                }
            }
            job.add("done", 1);
        }
        if zip && !files.is_empty() {
            let to = dir.join("photos.zip");
            let names: Vec<String> = files.iter().filter_map(|f| f["name"].as_str().map(str::to_string)).collect();
            zip_stored(&to, &dir, &names)?;
            job.set(json!({"download_url": format!("/api/batch_render/jobs/{}/download", job.id), "zip_size": to.metadata()?.len()}));
        } else {
            job.set(json!({"files": files}));
        }
        Ok(())
    });
    ok(job.view())
}

fn one(app: &App, id: &str, only_edited: bool, le: Option<i64>, quality: Option<i64>) -> Res<Option<(String, Vec<u8>)>> {
    let p = match app.photo(id) {
        Ok(p) if p.kind != "video" => p,
        Ok(_) => return Ok(None),
        Err(e) if e.status == 404 => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut r = match edits::get(app, id)? {
        Some(e) => e.recipe,
        None if only_edited => return Ok(None),
        None => recipe::default(),
    };
    for (k, v) in [("long_edge", le), ("quality", quality)] {
        if let Some(v) = v {
            r["export"][k] = json!(v);
        }
    }
    let data = if le.or(quality).is_some() { app.render_full(&p, &r)? } else { app.rendered(&p, &r)? }.0;
    Ok(Some((photos::stem(&p.path), data)))
}

pub fn r_job(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.jobs.get("export", rq.p("id"))?.view())
}
pub fn r_cancel(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let j = app.jobs.get("export", rq.p("id"))?;
    j.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
    ok(j.view())
}
pub fn r_file(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let j = app.jobs.get("export", rq.p("id"))?;
    // Only names the job made.
    let v = j.view();
    let Some(n) = v["files"].as_array().into_iter().flatten().find_map(|f| f["name"].as_str().filter(|n| *n == rq.p("name"))) else { return bad(404, "file not found") };
    file(&app.cfg.sub("exports").join(&j.id).join(n), "image/jpeg", NO_STORE)
}
pub fn r_zip(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let j = app.jobs.get("export", rq.p("id"))?;
    if j.view()["zip_size"].is_null() {
        return bad(404, "zip not ready");
    }
    file(&app.cfg.sub("exports").join(&j.id).join("photos.zip"), "application/zip", NO_STORE)
}

/// Exports of earlier runs: nobody can ask for them any more.
pub fn clean_up(app: &App) {
    let _ = std::fs::remove_dir_all(app.cfg.cache_dir.join("exports"));
}

/// A ZIP without compression (JPEGs don't get smaller). Sizes stay below 4 GB per file.
fn zip_stored(to: &std::path::Path, dir: &std::path::Path, names: &[String]) -> Res<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(to)?);
    let (mut index, mut at) = (Vec::new(), 0u64);
    for n in names {
        let d = std::fs::read(dir.join(n))?;
        let mut crc = png_crc(&d).to_le_bytes().to_vec();
        crc.extend((d.len() as u32).to_le_bytes());
        crc.extend((d.len() as u32).to_le_bytes());
        // version, UTF-8 names, stored, time and date (1980-01-01)
        let mut head = vec![20, 0, 0, 8, 0, 0, 0, 0, 33, 0];
        head.extend(&crc);
        head.extend((n.len() as u16).to_le_bytes());
        head.extend([0, 0]);
        if at > u32::MAX as u64 {
            return bad(413, "too many photos for one ZIP: export them as files");
        }
        index.extend(b"PK\x01\x02\x14\x00");
        index.extend(&head);
        index.extend([0; 10]);
        index.extend((at as u32).to_le_bytes());
        index.extend(n.as_bytes());
        f.write_all(b"PK\x03\x04")?;
        f.write_all(&head)?;
        f.write_all(n.as_bytes())?;
        f.write_all(&d)?;
        at += (4 + head.len() + n.len() + d.len()) as u64;
    }
    if at > u32::MAX as u64 || names.len() > u16::MAX as usize {
        return bad(413, "too many photos for one ZIP: export them as files");
    }
    let n = (names.len() as u16).to_le_bytes();
    f.write_all(&index)?;
    f.write_all(b"PK\x05\x06\0\0\0\0")?;
    f.write_all(&n)?;
    f.write_all(&n)?;
    f.write_all(&(index.len() as u32).to_le_bytes())?;
    f.write_all(&(at as u32).to_le_bytes())?;
    f.write_all(&[0, 0])?;
    f.flush()?;
    Ok(())
}

fn png_crc(d: &[u8]) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|i| (0..8).fold(i as u32, |c, _| if c & 1 == 1 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 }));
    !d.iter().fold(!0u32, |c, b| table[((c ^ *b as u32) & 255) as usize] ^ (c >> 8))
}

#[cfg(test)]
mod tests {
    #[test]
    fn crc() {
        assert_eq!(super::png_crc(b"123456789"), 0xCBF4_3926);
    }
}
