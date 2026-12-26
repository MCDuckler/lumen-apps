//! Slideshows: a selection of photos as an MP4. Every photo with its edit on a frame of the
//! video's size, then ffmpeg: cuts or one kind of transition, and a song if there is one.

use crate::http::{bad, download, ok, strings, Res, Rq};
use crate::jobs::Job;
use crate::{codec, App};
use axum::response::Response;
use image::imageops;
use serde_json::{json, Value};
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// Our name → ffmpeg's.
const TRANSITIONS: [(&str, &str); 4] = [("crossfade", "fade"), ("dissolve", "dissolve"), ("wipeleft", "wipeleft"), ("slideleft", "slideleft")];
/// Every photo is an input of its own for a transition; more than this many get cuts.
const MAX_TRANSITIONS: usize = 200;

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

pub fn r_can(_: &Arc<App>, _: Rq) -> Res<Response> {
    let names: Vec<&str> = std::iter::once("none").chain(TRANSITIONS.map(|t| t.0)).collect();
    ok(json!({"available": have_ffmpeg(), "transitions": names, "fits": ["contain", "blur", "cover"]}))
}

struct Show {
    seconds: f64,
    fps: i64,
    w: usize,
    h: usize,
    fit: String,
    /// ffmpeg's name
    transition: Option<&'static str>,
    overlap: f64,
    audio: Option<PathBuf>,
}

pub fn r_start(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let b = rq.json()?;
    let mut ids = strings(&b, "photo_ids", 2000)?;
    let num = |k: &str, d: f64, lo: f64, hi: f64| match &b[k] {
        Value::Null => Ok(d),
        v => match v.as_f64().filter(|n| (lo..=hi).contains(n)) {
            Some(n) => Ok(n),
            None => bad(422, format!("{k} must be between {lo} and {hi}")),
        },
    };
    let seconds = num("seconds_per_photo", 3.0, 0.2, 60.0)?;
    let (w, h) = (num("width", 1920.0, 320.0, 4096.0)? as usize, num("height", 1080.0, 320.0, 4096.0)? as usize);
    if w % 2 + h % 2 > 0 {
        return bad(422, "width and height must be even");
    }
    let fit = b["fit"].as_str().unwrap_or("contain");
    let wanted = b["transition"].as_str().unwrap_or("none");
    let transition = TRANSITIONS.iter().find(|t| t.0 == wanted).map(|t| t.1);
    if !["contain", "blur", "cover"].contains(&fit) || (transition.is_none() && wanted != "none") {
        return bad(422, "unknown fit or transition");
    }
    if !have_ffmpeg() {
        return bad(503, "slideshows need ffmpeg: install it with your system's software manager");
    }
    let audio = b["audio"].as_str().filter(|a| !a.is_empty()).map(PathBuf::from);
    if let Some(a) = &audio {
        let sound = Command::new("ffprobe").args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"]).arg(a).output();
        if !a.is_absolute() || !sound.is_ok_and(|o| o.stdout.starts_with(b"audio")) {
            return bad(422, "that file has no sound in it");
        }
    }
    // By date unless the client's order (an album's, a board's) is wanted.
    if b["order"] != "given" {
        let mut v: Vec<(String, String)> = Vec::new();
        for i in &ids {
            if let Ok(p) = app.photo(i) {
                v.push((p.capture_dt.unwrap_or_default(), i.clone()));
            }
        }
        v.sort_by(|a, b| a.0.cmp(&b.0));
        ids = v.into_iter().map(|x| x.1).collect();
    }
    let many = ids.len() > MAX_TRANSITIONS && transition.is_some();
    let show = Show {
        seconds,
        fps: num("fps", 30.0, 10.0, 60.0)? as i64,
        w,
        h,
        fit: fit.into(),
        transition: transition.filter(|_| !many),
        overlap: num("transition_seconds", 0.5, 0.05, 10.0)?.min(seconds * 0.8),
        audio,
    };
    let note = many.then(|| format!("cuts instead of transitions: more than {MAX_TRANSITIONS} photos"));
    let init = json!({"phase": "frames", "done": 0, "total": ids.len(), "ok": 0, "errored": 0, "encode_pct": 0, "note": note});
    let a = app.clone();
    let job = app.jobs.start("slideshow", init, move |job| {
        let dir = a.cfg.sub("slideshows").join(&job.id);
        std::fs::create_dir_all(&dir)?;
        let r = make(&a, job, &show, &ids, &dir);
        for f in std::fs::read_dir(&dir)?.flatten().filter(|f| f.file_name() != "slideshow.mp4" || r.is_err() || job.stopped()) {
            let _ = std::fs::remove_file(f.path());
        }
        r
    });
    ok(job.view())
}

fn make(app: &App, job: &Job, s: &Show, ids: &[String], dir: &Path) -> Res<()> {
    let mut frames = Vec::new();
    for id in ids {
        if job.stopped() {
            return Ok(());
        }
        match frame(app, s, id) {
            Ok(jpg) => {
                let f = dir.join(format!("f{:05}.jpg", frames.len()));
                std::fs::write(&f, jpg)?;
                frames.push(f);
                job.add("ok", 1);
            }
            Err(e) => {
                eprintln!("engine: slideshow: {id}: {e}");
                job.add("errored", 1);
            }
        }
        job.add("done", 1);
    }
    if frames.is_empty() {
        return bad(422, "none of these photos could be drawn");
    }
    job.set(json!({"phase": "encoding"}));
    let n = frames.len() as f64;
    let transition = s.transition.filter(|_| frames.len() > 1);
    let total = if transition.is_some() { n * s.seconds - (n - 1.0) * s.overlap } else { n * s.seconds };

    let mut c = Command::new("ffmpeg");
    c.args(["-hide_banner", "-nostdin", "-y"]);
    let (mut graph, inputs);
    if let Some(name) = transition {
        for f in &frames {
            c.args(["-loop", "1", "-framerate", &s.fps.to_string(), "-t", &format!("{:.4}", s.seconds), "-i"]).arg(f);
        }
        inputs = frames.len();
        graph = (0..inputs).map(|i| format!("[{i}:v]settb=AVTB,fps={},scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setsar=1[v{i}];", s.fps)).collect::<String>();
        let mut last = "v0".to_string();
        for i in 1..inputs {
            graph += &format!("[{last}][v{i}]xfade=transition={name}:duration={:.4}:offset={:.4}[x{i}];", s.overlap, i as f64 * (s.seconds - s.overlap));
            last = format!("x{i}");
        }
        graph += &format!("[{last}]null[v]");
    } else {
        // The last one twice: its duration counts only when something follows.
        let mut list: String = frames.iter().filter_map(|f| Some(format!("file '{}'\nduration {:.4}\n", f.file_name()?.to_str()?, s.seconds))).collect();
        list += &format!("file 'f{:05}.jpg'\n", frames.len() - 1);
        std::fs::write(dir.join("frames.txt"), list)?;
        c.args(["-f", "concat", "-safe", "0", "-i"]).arg(dir.join("frames.txt"));
        inputs = 1;
        graph = format!("[0:v]fps={},scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setsar=1[v]", s.fps);
    }
    if let Some(a) = &s.audio {
        // Repeated when it is shorter than the pictures, faded out at the end.
        let fade = total.min(3.0);
        c.args(["-stream_loop", "-1", "-i"]).arg(a);
        graph += &format!(";[{inputs}:a:0]atrim=0:{total:.4},asetpts=N/SR/TB,afade=t=out:st={:.4}:d={fade:.4},aformat=sample_rates=48000:channel_layouts=stereo[a]", total - fade);
    }
    c.args(["-filter_complex", &graph, "-map", "[v]"]);
    if s.audio.is_some() {
        c.args(["-map", "[a]", "-c:a", "aac", "-b:a", "192k"]);
    }
    c.args(["-c:v", "libx264", "-preset", "medium", "-crf", "20", "-pix_fmt", "yuv420p", "-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-movflags", "+faststart", "-t", &format!("{total:.4}"), "-progress", "pipe:1", "-nostats"]);
    let out = dir.join("slideshow.mp4");
    let mut p = c.arg(&out).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (stdout, stderr) = (p.stdout.take(), p.stderr.take());
    let errors = std::thread::spawn(move || {
        let mut t = String::new();
        let _ = stderr.map(|mut e| e.read_to_string(&mut t));
        t
    });
    for l in stdout.into_iter().flat_map(|o| std::io::BufReader::new(o).lines()).map_while(Result::ok) {
        if job.stopped() {
            let _ = p.kill();
            break;
        }
        if let Some(us) = l.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) {
            job.set(json!({"encode_pct": (us / total / 1e4).clamp(0.0, 99.0) as i64}));
        }
    }
    let status = p.wait()?;
    let errors = errors.join().unwrap_or_default();
    if job.stopped() {
        return Ok(());
    }
    if !status.success() {
        let tail: Vec<&str> = errors.lines().rev().take(4).collect();
        return bad(500, format!("ffmpeg: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | ")));
    }
    job.set(json!({"phase": "done", "encode_pct": 100, "duration_seconds": total, "size": out.metadata()?.len(), "video_url": format!("/api/slideshow/jobs/{}/video", job.id)}));
    Ok(())
}

/// One photo on a frame of the video's size.
fn frame(app: &App, s: &Show, id: &str) -> Res<Vec<u8>> {
    let p = app.photo(id)?;
    let long = s.w.max(s.h);
    let i = if long > 2048 { codec::decode_bytes(&crate::publish::picture(app, id, &crate::edits::get(app, id)?.map_or_else(crate::recipe::default, |e| e.recipe))?.0)? } else { codec::decode_bytes(&app.current_preview(&p, long)?)? };
    let (w, h) = (s.w as f64, s.h as f64);
    let (iw, ih) = (i.w as f64, i.h as f64);
    // Filling the frame: cut to its shape first.
    let filled = |i: codec::Rgb| {
        let k = (w / iw).max(h / ih);
        let (cw, ch) = (((w / k).round() as u32).clamp(1, i.w as u32), ((h / k).round() as u32).clamp(1, i.h as u32));
        let img = image::RgbImage::from_raw(i.w as u32, i.h as u32, i.px).expect("sizes fit");
        let c = imageops::crop_imm(&img, (img.width() - cw) / 2, (img.height() - ch) / 2, cw, ch).to_image();
        codec::Rgb { w: cw as usize, h: ch as usize, px: c.into_raw() }.sized(s.w, s.h)
    };
    if s.fit == "cover" {
        return Ok(codec::jpeg(&filled(i), 94, false)?);
    }
    let k = (w / iw).min(h / ih);
    let (fw, fh) = (((iw * k).round() as usize).clamp(1, s.w), ((ih * k).round() as usize).clamp(1, s.h));
    let mut back = if s.fit == "blur" && (fw, fh) != (s.w, s.h) {
        // Blurred small: the same look for a fraction of the work.
        let small = filled(codec::Rgb { w: i.w, h: i.h, px: i.px.clone() }).sized(s.w / 8, s.h / 8);
        let img = image::RgbImage::from_raw(small.w as u32, small.h as u32, small.px).expect("sizes fit");
        let b = imageops::resize(&imageops::blur(&img, (s.w as f32 / 320.0).max(1.0)), s.w as u32, s.h as u32, imageops::FilterType::Triangle);
        b.into_raw().into_iter().map(|v| (v as f32 * 0.65) as u8).collect()
    } else {
        vec![0; s.w * s.h * 3]
    };
    let front = i.sized(fw, fh);
    let (x, y) = ((s.w - fw) / 2, (s.h - fh) / 2);
    for (r, row) in front.px.chunks_exact(fw * 3).enumerate() {
        let at = ((y + r) * s.w + x) * 3;
        back[at..at + fw * 3].copy_from_slice(row);
    }
    Ok(codec::jpeg(&codec::Rgb { w: s.w, h: s.h, px: back }, 94, false)?)
}

pub fn r_job(app: &Arc<App>, rq: Rq) -> Res<Response> {
    ok(app.jobs.get("slideshow", rq.p("id"))?.view())
}
pub fn r_cancel(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let j = app.jobs.get("slideshow", rq.p("id"))?;
    j.cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
    ok(j.view())
}
pub fn r_video(app: &Arc<App>, rq: Rq) -> Res<Response> {
    let j = app.jobs.get("slideshow", rq.p("id"))?;
    if j.view()["state"] != "done" {
        return bad(404, "not finished");
    }
    download(std::fs::read(app.cfg.sub("slideshows").join(&j.id).join("slideshow.mp4"))?, "video/mp4", "slideshow.mp4")
}

/// Videos of earlier runs: nobody can ask for them any more.
pub fn clean_up(app: &App) {
    let _ = std::fs::remove_dir_all(app.cfg.cache_dir.join("slideshows"));
}
