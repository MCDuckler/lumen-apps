//! Archives: compress a selection, extract one (Finder's rules), list one for Quick Look.
//! libarchive's bsdtar does nearly every format; 7z and unrar step in where it can't (newer
//! RAR, some 7z methods). Blocking; the app runs these on the background executor.

use crate::ops::{free_name, split_ext};
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Formats Compress offers: menu label and file suffix (bsdtar picks the format from it).
pub const FORMATS: [(&str, &str); 5] = [("ZIP", ".zip"), ("TAR.GZ", ".tar.gz"), ("TAR.XZ", ".tar.xz"), ("TAR.ZST", ".tar.zst"), ("7Z", ".7z")];

/// Multi-file archives by name (lower case): these extract into a folder.
fn is_container(name: &str) -> bool {
    const EXT: [&str; 22] = [
        ".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".tar.bz2", ".tbz", ".tbz2", ".tar.lz4", ".tar.lz", ".tar.lzma", ".7z",
        ".rar", ".cpio", ".iso", ".xar", ".cab", ".lha", ".lzh",
    ];
    EXT.iter().any(|e| name.ends_with(e))
}

/// Archives that open into their own app rather than being unpacked on double-click (a .jar
/// runs, an .epub reads), though Extract still works on them.
fn is_zip_based(name: &str) -> bool {
    [".jar", ".apk", ".xpi", ".cbz", ".cbr", ".cb7", ".deb", ".rpm", ".epub", ".whl", ".crx", ".appimage"].iter().any(|e| name.ends_with(e))
}

/// One compressed file (not a tar): decompressing gives the file back.
fn single(name: &str) -> Option<(&'static str, &'static [&'static str])> {
    let n = name;
    if is_container(n) {
        return None;
    }
    Some(match () {
        _ if n.ends_with(".gz") => (".gz", &["gzip", "-dc"]),
        _ if n.ends_with(".xz") => (".xz", &["xz", "-dc"]),
        _ if n.ends_with(".zst") => (".zst", &["zstd", "-dcq"]),
        _ if n.ends_with(".bz2") => (".bz2", &["bzip2", "-dc"]),
        _ if n.ends_with(".lz4") => (".lz4", &["lz4", "-dc"]),
        _ if n.ends_with(".lzma") => (".lzma", &["xz", "--format=lzma", "-dc"]),
        _ => return None,
    })
}

fn lower_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Something Extract can unpack.
pub fn can_extract(p: &Path) -> bool {
    let n = lower_name(p);
    is_container(&n) || is_zip_based(&n) || single(&n).is_some()
}

/// Opening it means unpacking it (Finder and Nautilus do this on double-click).
pub fn opens_by_extracting(p: &Path) -> bool {
    let n = lower_name(p);
    (is_container(&n) && !n.ends_with(".iso")) || single(&n).is_some()
}

fn err(msg: impl Into<String>) -> io::Error {
    io::Error::other(msg.into())
}

/// The last useful line a tool printed (its error).
fn tool_error(out: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&out.stderr);
    text.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("failed").to_string()
}

fn has(tool: &str) -> bool {
    Command::new(tool).arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
}

/// The archive's name without its archive suffix ("photos.tar.gz" → "photos").
pub fn stem(p: &Path) -> String {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let lower = name.to_lowercase();
    for e in [".tgz", ".txz", ".tzst", ".tbz2", ".tbz"] {
        if lower.ends_with(e) {
            return name[..name.len() - e.len()].to_string();
        }
    }
    split_ext(&name).0.to_string()
}

/// Unpacks `archive` into `dest`, Finder style: one top-level item lands as itself, several go
/// into a folder named after the archive; names that are taken get " 2". Returns what it made.
pub fn extract(archive: &Path, dest: &Path) -> io::Result<PathBuf> {
    let name = lower_name(archive);
    if let Some((suffix, cmd)) = single(&name) {
        let file_name = archive.file_name().unwrap().to_string_lossy();
        let out_name = &file_name[..file_name.len() - suffix.len()];
        let to = free_name(dest, if out_name.is_empty() { "extracted" } else { out_name });
        let file = std::fs::File::create(&to)?;
        let out = Command::new(cmd[0]).args(&cmd[1..]).arg(archive).stdout(file).stderr(Stdio::piped()).output();
        match out {
            Ok(o) if o.status.success() => return Ok(to),
            Ok(o) => {
                let _ = std::fs::remove_file(&to);
                return Err(err(format!("Couldn't decompress: {}", tool_error(&o))));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&to);
                return Err(err(format!("{} is not installed ({e})", cmd[0])));
            }
        }
    }
    // Unpack into a hidden scratch folder beside the result, then move into place.
    let tmp = free_name(dest, &format!(".{}.extracting", stem(archive)));
    std::fs::create_dir(&tmp)?;
    let result = unpack(archive, &tmp).and_then(|()| settle(archive, &tmp, dest));
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Runs the unpacker into `into`: bsdtar, then 7z / unrar for what it can't read.
fn unpack(archive: &Path, into: &Path) -> io::Result<()> {
    // bsdtar refuses absolute paths and ".." without -P, so entries stay inside `into`.
    let bsd = Command::new("bsdtar").arg("-xf").arg(archive).arg("-C").arg(into).output();
    let bsd_err = match bsd {
        Ok(o) if o.status.success() => return Ok(()),
        Ok(o) => tool_error(&o),
        Err(e) => format!("bsdtar missing ({e})"),
    };
    if bsd_err.to_lowercase().contains("passphrase") || bsd_err.to_lowercase().contains("encrypt") {
        return Err(err(format!("“{}” is password protected", archive.file_name().unwrap().to_string_lossy())));
    }
    // Partial output from the failed try goes before the next one.
    clear(into);
    let name = lower_name(archive);
    let tries: Vec<Vec<std::ffi::OsString>> = {
        let mut t = Vec::new();
        if name.ends_with(".rar") && has("unrar") {
            t.push(vec!["unrar".into(), "x".into(), "-o-".into(), "-p-".into(), "-idq".into(), archive.into(), format!("{}/", into.display()).into()]);
        }
        for z in ["7z", "7za", "7zz"] {
            if has(z) {
                t.push(vec![z.into(), "x".into(), "-y".into(), "-p".into(), "-bd".into(), format!("-o{}", into.display()).into(), "--".into(), archive.into()]);
                break;
            }
        }
        t
    };
    for args in tries {
        match Command::new(&args[0]).args(&args[1..]).stdin(Stdio::null()).output() {
            Ok(o) if o.status.success() => return Ok(()),
            Ok(o) => {
                let e = tool_error(&o);
                if e.to_lowercase().contains("password") {
                    return Err(err(format!("“{}” is password protected", archive.file_name().unwrap().to_string_lossy())));
                }
                clear(into);
            }
            Err(_) => {}
        }
    }
    Err(err(format!("Couldn't extract: {bsd_err}")))
}

fn clear(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let _ = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        }
    }
}

/// Moves the unpacked items from `tmp` to `dest`.
fn settle(archive: &Path, tmp: &Path, dest: &Path) -> io::Result<PathBuf> {
    let items: Vec<PathBuf> = std::fs::read_dir(tmp)?.flatten().map(|e| e.path()).collect();
    match items.as_slice() {
        [] => Err(err("The archive is empty")),
        [one] => {
            let name = one.file_name().unwrap().to_string_lossy().to_string();
            let to = free_name(dest, &name);
            std::fs::rename(one, &to)?;
            Ok(to)
        }
        _ => {
            let to = free_name(dest, &stem(archive));
            std::fs::rename(tmp, &to)?;
            // `tmp` is gone now (renamed); recreate so the caller's cleanup is a no-op.
            let _ = std::fs::create_dir(tmp);
            Ok(to)
        }
    }
}

/// Packs `paths` into a new archive in `dest`: "name.zip" for one item, "Archive.zip" for
/// several (Finder). `suffix` from FORMATS.
pub fn compress(paths: &[PathBuf], dest: &Path, suffix: &str) -> io::Result<PathBuf> {
    let base = match paths {
        [one] => one.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Archive".into()),
        _ => "Archive".into(),
    };
    let to = free_name(dest, &format!("{base}{suffix}"));
    // Each item relative to its own folder (search results can come from several); -C works
    // per following name in bsdtar's create mode.
    let mut cmd = Command::new("bsdtar");
    // Write to a hidden name first, so a half-written archive never shows as the result.
    let part = to.with_file_name(format!(".{}.part", to.file_name().unwrap().to_string_lossy()));
    cmd.arg("-a").arg("-cf").arg(&part);
    for p in paths {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { continue };
        // No "--" (it would end -C too): a leading "./" keeps "-name" from reading as a flag.
        let arg = if name.to_string_lossy().starts_with('-') { Path::new(".").join(name) } else { PathBuf::from(name) };
        cmd.arg("-C").arg(dir).arg(arg);
    }
    let out = cmd.output().map_err(|e| err(format!("bsdtar missing ({e})")))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&part);
        return Err(err(format!("Couldn't compress: {}", tool_error(&out))));
    }
    std::fs::rename(&part, &to)?;
    Ok(to)
}

/// For Quick Look: the archive's listing (first `max` lines), "size  name".
pub fn listing(p: &Path, max: usize) -> Option<String> {
    let name = lower_name(p);
    if single(&name).is_some() {
        return None;
    }
    let out = Command::new("bsdtar").arg("-tvf").arg(p).stdin(Stdio::null()).output().ok().filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines: Vec<String> = Vec::new();
    let mut total = 0usize;
    for l in text.lines() {
        total += 1;
        if lines.len() < max {
            // bsdtar -tv: mode links owner group size month day time name…
            let f: Vec<&str> = l.split_whitespace().collect();
            let line = if f.len() >= 9 {
                let size: u64 = f[4].parse().unwrap_or(0);
                let pos = nth_field_start(l, 8);
                format!("{:>9}  {}", if f[0].starts_with('d') { "—".to_string() } else { human(size) }, &l[pos..])
            } else {
                l.to_string()
            };
            lines.push(line);
        }
    }
    if total > max {
        lines.push(format!("… and {} more", total - max));
    }
    Some(format!("{total} item{}\n\n{}", if total == 1 { "" } else { "s" }, lines.join("\n")))
}

/// Byte offset where whitespace-separated field `n` (0-based) starts.
fn nth_field_start(l: &str, n: usize) -> usize {
    let mut field = 0;
    let mut in_ws = true;
    for (i, c) in l.char_indices() {
        if c.is_whitespace() {
            in_ws = true;
        } else if in_ws {
            if field == n {
                return i;
            }
            field += 1;
            in_ws = false;
        }
    }
    l.len()
}

fn human(b: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1000. && u < units.len() - 1 {
        v /= 1000.;
        u += 1;
    }
    if u == 0 { format!("{b} B") } else { format!("{v:.1} {}", units[u]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumen-archive-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn kinds() {
        assert!(opens_by_extracting(Path::new("a.zip")));
        assert!(opens_by_extracting(Path::new("a.TAR.GZ")));
        assert!(opens_by_extracting(Path::new("notes.txt.gz")));
        assert!(!opens_by_extracting(Path::new("game.jar")));
        assert!(can_extract(Path::new("game.jar")));
        assert!(!can_extract(Path::new("photo.jpg")));
        assert_eq!(stem(Path::new("/x/photos.tar.gz")), "photos");
        assert_eq!(stem(Path::new("/x/photos.tgz")), "photos");
        assert_eq!(stem(Path::new("/x/a.zip")), "a");
    }

    #[test]
    fn round_trip_every_format() {
        let d = tmp("rt");
        std::fs::create_dir(d.join("folder")).unwrap();
        std::fs::write(d.join("folder/a.txt"), "hello").unwrap();
        std::fs::write(d.join("b.txt"), "world").unwrap();
        for (_, suffix) in FORMATS {
            // one folder → "folder.zip" → extracts as "folder 2" (folder is taken)
            let one = compress(&[d.join("folder")], &d, suffix).unwrap();
            assert_eq!(one.file_name().unwrap().to_string_lossy(), format!("folder{suffix}"));
            let back = extract(&one, &d).unwrap();
            assert_eq!(back, d.join("folder 2"));
            assert_eq!(std::fs::read_to_string(back.join("a.txt")).unwrap(), "hello");
            std::fs::remove_dir_all(&back).unwrap();
            // two items → "Archive.ext" → extracts into folder "Archive"
            let two = compress(&[d.join("folder"), d.join("b.txt")], &d, suffix).unwrap();
            assert!(two.file_name().unwrap().to_string_lossy().starts_with("Archive"));
            let back = extract(&two, &d).unwrap();
            assert_eq!(back, d.join("Archive"));
            assert_eq!(std::fs::read_to_string(back.join("b.txt")).unwrap(), "world");
            assert!(listing(&two, 10).unwrap().contains("b.txt"));
            std::fs::remove_dir_all(&back).unwrap();
            std::fs::remove_file(&one).unwrap();
            std::fs::remove_file(&two).unwrap();
        }
        // no scratch folders left behind
        assert!(std::fs::read_dir(&d).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with('.')));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn single_file_gz() {
        let d = tmp("gz");
        std::fs::write(d.join("notes.txt"), "abc").unwrap();
        Command::new("gzip").arg("-k").arg(d.join("notes.txt")).status().unwrap();
        let back = extract(&d.join("notes.txt.gz"), &d).unwrap();
        assert_eq!(back, d.join("notes 2.txt"));
        assert_eq!(std::fs::read_to_string(back).unwrap(), "abc");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn traversal_stays_inside() {
        // An archive with "../escape.txt": bsdtar must not write outside the target.
        let d = tmp("trav");
        let inner = d.join("inner");
        std::fs::create_dir(&inner).unwrap();
        std::fs::write(d.join("escape.txt"), "x").unwrap();
        let st = Command::new("bsdtar").arg("-cf").arg(d.join("bad.tar")).arg("-C").arg(&inner).arg("-P").arg("../escape.txt").status().unwrap();
        assert!(st.success());
        std::fs::remove_file(d.join("escape.txt")).unwrap();
        let out = d.join("out");
        std::fs::create_dir(&out).unwrap();
        let _ = extract(&d.join("bad.tar"), &out);
        assert!(!d.join("escape.txt").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
