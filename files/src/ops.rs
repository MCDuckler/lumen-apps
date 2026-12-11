//! File operations: rename, new folder, copy/move with Finder's name-clash rule, trash.
//! Blocking; the app runs them on the background executor.

use std::{
    io,
    path::{Path, PathBuf},
};

/// A name that is free in `dir`: `name`, else Finder's "stem 2.ext", "stem 3.ext" …
pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first) {
        return first;
    }
    let (stem, ext) = split_ext(name);
    (2..).map(|n| dir.join(format!("{stem} {n}{ext}"))).find(|p| !exists(p)).unwrap()
}

/// "photo.tar.gz" → ("photo", ".tar.gz") for the common double extensions; folders and dot
/// files keep their whole name as the stem.
pub fn split_ext(name: &str) -> (&str, &str) {
    for double in [".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".tar.lz4", ".tar.lz", ".tar.lzma", ".tar.Z"] {
        if name.len() > double.len() && name.ends_with(double) {
            return name.split_at(name.len() - double.len());
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

fn exists(p: &Path) -> bool {
    p.symlink_metadata().is_ok()
}

/// Renames `from` to `new_name` in the same folder.
pub fn rename(from: &Path, new_name: &str) -> io::Result<PathBuf> {
    let name = new_name.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("“{name}” can't be used as a name")));
    }
    let to = from.with_file_name(name);
    if to == from {
        return Ok(to);
    }
    if exists(&to) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("“{name}” is already taken")));
    }
    std::fs::rename(from, &to)?;
    Ok(to)
}

/// Makes "untitled folder" (or "untitled folder 2" …) in `dir`.
pub fn new_folder(dir: &Path) -> io::Result<PathBuf> {
    let p = free_name(dir, "untitled folder");
    std::fs::create_dir(&p)?;
    Ok(p)
}

/// Copies (or moves) each source into `dir`; clashes get a free name. A copy into the folder it
/// came from is a duplicate. Returns the new paths.
pub fn transfer(sources: &[PathBuf], dir: &Path, cut: bool) -> io::Result<Vec<PathBuf>> {
    let mut made = Vec::new();
    for src in sources {
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if cut && src.parent() == Some(dir) {
            continue; // moving into its own folder: nothing to do
        }
        if dir.starts_with(src) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("“{name}” can't go inside itself")));
        }
        let to = free_name(dir, &name);
        if cut {
            if std::fs::rename(src, &to).is_err() {
                // Another file system: copy, then remove the original.
                copy_tree(src, &to)?;
                remove_tree(src)?;
            }
        } else {
            copy_tree(src, &to)?;
        }
        made.push(to);
    }
    Ok(made)
}

fn copy_tree(src: &Path, to: &Path) -> io::Result<()> {
    let meta = src.symlink_metadata()?;
    if meta.file_type().is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(src)?, to)
    } else if meta.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        std::fs::set_permissions(to, meta.permissions())
    } else {
        std::fs::copy(src, to).map(|_| ())
    }
}

fn remove_tree(p: &Path) -> io::Result<()> {
    if p.symlink_metadata()?.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

/// Moves to the trash (gio: the freedesktop trash on every mount).
pub fn trash(paths: &[PathBuf]) -> io::Result<()> {
    let out = std::process::Command::new("gio").arg("trash").arg("--").args(paths).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()))
    }
}

/// Puts trashed items (paths in Trash/files) back where they came from (gio, via trash:// URIs).
pub fn put_back(paths: &[PathBuf]) -> io::Result<()> {
    for p in paths {
        let Some(name) = p.file_name() else { continue };
        let uri = format!("trash:///{}", uri_escape(&name.to_string_lossy()));
        let out = std::process::Command::new("gio").args(["trash", "--restore", &uri]).output()?;
        if !out.status.success() {
            return Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string()));
        }
    }
    Ok(())
}

fn uri_escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn empty_trash() -> io::Result<()> {
    let out = std::process::Command::new("gio").args(["trash", "--empty"]).output()?;
    if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
}

/// Paths from clipboard text: file:// URIs or absolute paths, one per line.
pub fn paths_from_text(text: &str) -> Vec<PathBuf> {
    // One line of shell words ('/a b/c' /d): what Lumen Files and terminals put as text.
    let t = text.trim();
    if !t.contains('\n') && (t.starts_with('\'') || t.contains(" /") || t.contains(" '/")) {
        let words = shell_words(t);
        if !words.is_empty() && words.iter().all(|w| w.starts_with('/')) {
            return words.into_iter().map(PathBuf::from).filter(|p| exists(p)).collect();
        }
    }
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && *l != "copy" && *l != "cut")
        .filter_map(|l| {
            let p = l.strip_prefix("file://").map(crate::model::percent_decode).unwrap_or_else(|| l.to_string());
            p.starts_with('/').then(|| PathBuf::from(p))
        })
        .filter(|p| exists(p))
        .collect()
}

/// Splits shell words: single quotes, double quotes, backslash escapes.
fn shell_words(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut any) = (Vec::new(), String::new(), false);
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                any = true;
                for c in it.by_ref() {
                    if c == '\'' {
                        break;
                    }
                    cur.push(c);
                }
            }
            '"' => {
                any = true;
                while let Some(c) = it.next() {
                    match c {
                        '"' => break,
                        '\\' => cur.extend(it.next()),
                        c => cur.push(c),
                    }
                }
            }
            '\\' => {
                any = true;
                cur.extend(it.next());
            }
            c if c.is_whitespace() => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                any = true;
                cur.push(c);
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_text() {
        assert_eq!(shell_words(r"'/a b/c' /d '/it'\''s'"), ["/a b/c", "/d", "/it's"]);
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumen-files-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names() {
        assert_eq!(split_ext("a.tar.gz"), ("a", ".tar.gz"));
        assert_eq!(split_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_ext("photo.JPG"), ("photo", ".JPG"));
        let d = tmp("names");
        std::fs::write(d.join("a.txt"), "x").unwrap();
        std::fs::write(d.join("a 2.txt"), "x").unwrap();
        assert_eq!(free_name(&d, "a.txt"), d.join("a 3.txt"));
        assert_eq!(new_folder(&d).unwrap(), d.join("untitled folder"));
        assert_eq!(new_folder(&d).unwrap(), d.join("untitled folder 2"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn rename_rules() {
        let d = tmp("rename");
        std::fs::write(d.join("a"), "x").unwrap();
        std::fs::write(d.join("b"), "x").unwrap();
        assert!(rename(&d.join("a"), "b").is_err());
        assert!(rename(&d.join("a"), "x/y").is_err());
        assert_eq!(rename(&d.join("a"), " c ").unwrap(), d.join("c"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn copy_move_duplicate() {
        let d = tmp("copy");
        let (src, dst) = (d.join("src"), d.join("dst"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/f"), "hi").unwrap();
        std::fs::create_dir(&dst).unwrap();
        let made = transfer(&[src.clone()], &dst, false).unwrap();
        assert_eq!(std::fs::read_to_string(made[0].join("sub/f")).unwrap(), "hi");
        // duplicate in place
        let dup = transfer(&[src.clone()], &d, false).unwrap();
        assert_eq!(dup[0], d.join("src 2"));
        // move
        let moved = transfer(&[dup[0].clone()], &dst, true).unwrap();
        assert!(!dup[0].exists() && moved[0] == dst.join("src 2"));
        // into itself
        assert!(transfer(&[src.clone()], &src.join("sub"), false).is_err());
        assert_eq!(paths_from_text(&format!("file://{}\n", src.display())), vec![src.clone()]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
