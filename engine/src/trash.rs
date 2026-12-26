//! The desktop's trash (freedesktop spec 1.0), so deleted photos show up in every file manager
//! and can be put back there too. Files are renamed, never copied or removed.

use std::fs;
use std::io::{Error, ErrorKind, Result, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

fn home_trash() -> PathBuf {
    dirs::data_dir().unwrap_or_default().join("Trash")
}

/// The home trash on the same filesystem, else `.Trash-$uid` at the top of the file's drive.
fn trash_for(p: &Path) -> Result<PathBuf> {
    let home = home_trash();
    fs::create_dir_all(&home)?;
    let dev = fs::metadata(p)?.dev();
    if fs::metadata(&home)?.dev() == dev {
        return Ok(home);
    }
    let mut top = p.parent().unwrap_or(p);
    while let Some(up) = top.parent().filter(|u| fs::metadata(u).is_ok_and(|m| m.dev() == dev)) {
        top = up;
    }
    // SAFETY: getuid can't fail.
    Ok(top.join(format!(".Trash-{}", unsafe { libc::getuid() })))
}

fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// [original path, file in the trash, its .trashinfo]
pub fn trash(p: &Path) -> Result<[String; 3]> {
    let p = p.canonicalize()?;
    let td = trash_for(&p)?;
    let (files, info) = (td.join("files"), td.join("info"));
    fs::create_dir_all(&files)?;
    fs::create_dir_all(&info)?;
    let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
    let (stem, ext) = name.split_once('.').map_or((name.clone(), String::new()), |(a, b)| (a.to_string(), format!(".{b}")));
    let recorded = if td == home_trash() { p.clone() } else { p.strip_prefix(td.parent().unwrap_or(&td)).unwrap_or(&p).to_path_buf() };
    for n in 1.. {
        let cand = if n == 1 { name.clone() } else { format!("{stem}.{n}{ext}") };
        if files.join(&cand).exists() {
            continue;
        }
        // The info file reserves the name (created exclusively) before the move.
        let inf = info.join(format!("{cand}.trashinfo"));
        let mut f = match fs::File::options().write(true).create_new(true).mode(0o600).open(&inf) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        write!(f, "[Trash Info]\nPath={}\nDeletionDate={}\n", escape(&recorded.to_string_lossy()), chrono::Local::now().format("%Y-%m-%dT%H:%M:%S"))?;
        let dest = files.join(&cand);
        fs::rename(&p, &dest).inspect_err(|_| {
            let _ = fs::remove_file(&inf);
        })?;
        return Ok([p, dest, inf].map(|p| p.to_string_lossy().to_string()));
    }
    unreachable!()
}

/// A photo and its XMP sidecars; nothing moves when the photo itself can't.
pub fn with_sidecars(p: &Path) -> Result<Vec<[String; 3]>> {
    let mut out = vec![trash(p)?];
    let mut with = p.as_os_str().to_os_string();
    with.push(".xmp");
    for s in [PathBuf::from(with), p.with_extension("xmp"), p.with_extension("XMP")] {
        if s.exists() {
            out.extend(trash(&s).ok());
        }
    }
    Ok(out)
}

/// Back where they were; refuses to replace a file that has appeared there since.
pub fn restore(entries: &[[String; 3]]) -> Result<()> {
    for [orig, dest, info] in entries {
        let (o, d) = (Path::new(orig), Path::new(dest));
        if !d.exists() {
            if o.exists() {
                continue; // a file manager put it back already
            }
            return Err(Error::new(ErrorKind::NotFound, format!("{} is no longer in the trash", d.file_name().unwrap_or_default().to_string_lossy())));
        }
        if o.exists() {
            return Err(Error::new(ErrorKind::AlreadyExists, format!("{orig} exists already")));
        }
        if let Some(p) = o.parent() {
            fs::create_dir_all(p)?;
        }
        fs::rename(d, o)?;
        let _ = fs::remove_file(info);
    }
    Ok(())
}
