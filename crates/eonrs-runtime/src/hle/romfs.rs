//! Build a RomFS level-3 image (the view `fs` gives a title for archive 3) from an
//! extracted `romfs/` directory, so the game's own `nn::fs` RomFS reader can mount it.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const NONE: u32 = u32::MAX;

fn hash(parent: u32, name: &[u16]) -> u32 {
    let mut h = parent ^ 123_456_789;
    for &c in name {
        h = h.rotate_right(5) ^ u32::from(c);
    }
    h
}

fn bucket_count(n: usize) -> u32 {
    let mut c = n as u32;
    if c < 3 {
        return 3;
    }
    if c < 19 {
        return c | 1;
    }
    while [2, 3, 5, 7, 11, 13, 17].iter().any(|d| c % d == 0) {
        c += 1;
    }
    c
}

struct Dir {
    name: Vec<u16>,
    parent: usize,
    dirs: Vec<usize>,
    files: Vec<usize>,
    off: u32,
}

struct File {
    name: Vec<u16>,
    parent: usize,
    path: PathBuf,
    size: u64,
    off: u32,
    data_off: u64,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn padded(len_bytes: usize) -> usize {
    (len_bytes + 3) & !3
}

/// A level-3 image whose metadata is held in memory and whose file data is read from the
/// extracted files on demand (the full ORAS RomFS is close to 2 GB).
#[derive(Debug, Default)]
pub struct RomFsImage {
    /// Header, hash tables and metadata: image bytes `0..meta.len()`.
    meta: Vec<u8>,
    /// `(image offset, size, path)`, sorted by offset.
    files: Vec<(u64, u64, PathBuf)>,
    len: u64,
    overlay: Option<PathBuf>,
}

impl RomFsImage {
    /// Index every file under `root`.
    pub fn build(root: &Path) -> std::io::Result<Self> {
        build_image(root, None)
    }

    /// Mount an existing LayeredFS RomFS tree over the extracted title.
    pub fn build_with_overlay(root: &Path, overlay: &Path) -> std::io::Result<Self> {
        build_image(root, Some(overlay))
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn overlay_file_at(&self, offset: u64) -> Option<&Path> {
        let overlay = self.overlay.as_ref()?;
        let index = self.files.partition_point(|(start, size, _)| start + size <= offset);
        let (start, _, file) = self.files.get(index)?;
        if offset < *start {
            return None;
        }
        file.strip_prefix(overlay).ok()
    }

    /// The image bytes `[off, off + len)` (clamped to the image; gaps are zero).
    pub fn read(&self, off: u64, len: usize) -> std::io::Result<Vec<u8>> {
        let end = (off + len as u64).min(self.len);
        let mut out = vec![0u8; end.saturating_sub(off) as usize];
        if out.is_empty() {
            return Ok(out);
        }
        let meta_len = self.meta.len() as u64;
        if off < meta_len {
            let n = (meta_len.min(end) - off) as usize;
            out[..n].copy_from_slice(&self.meta[off as usize..off as usize + n]);
        }
        // First file that ends after `off`.
        let first = self.files.partition_point(|(o, s, _)| o + s <= off);
        for (fo, fs, path) in &self.files[first..] {
            if *fo >= end {
                break;
            }
            let from = off.max(*fo);
            let to = end.min(fo + fs);
            if from >= to {
                continue;
            }
            let mut f = std::fs::File::open(path)?;
            f.seek(SeekFrom::Start(from - fo))?;
            f.read_exact(&mut out[(from - off) as usize..(to - off) as usize])?;
        }
        Ok(out)
    }

    /// Look a `/`-separated path up, returning `(image offset, size)`.
    pub fn lookup(&self, path: &str) -> Option<(u64, u64)> {
        lookup(&self.meta, path)
    }
}

/// Build the whole level-3 image in memory (small trees and tests).
pub fn build_level3(root: &Path) -> std::io::Result<Vec<u8>> {
    let img = build_image(root, None)?;
    img.read(0, img.len as usize)
}

fn build_image(root: &Path, overlay: Option<&Path>) -> std::io::Result<RomFsImage> {
    let mut dirs = vec![Dir { name: vec![], parent: 0, dirs: vec![], files: vec![], off: 0 }];
    let mut files: Vec<File> = Vec::new();
    fn walk(base: Option<&Path>, overlay: Option<&Path>, me: usize, dirs: &mut Vec<Dir>, files: &mut Vec<File>) -> std::io::Result<()> {
        let mut entries = std::collections::BTreeMap::new();
        if let Some(base) = base {
            for entry in std::fs::read_dir(base)? {
                let entry = entry?;
                entries.insert(entry.file_name(), (Some(entry), None));
            }
        }
        if let Some(overlay) = overlay {
            if !std::fs::symlink_metadata(overlay)?.is_dir() {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "RomFS overlay must be a directory"));
            }
            for entry in std::fs::read_dir(overlay)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                if !kind.is_dir() && !kind.is_file() {
                    return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "RomFS overlays require regular files and directories"));
                }
                let name = entry.file_name();
                entries.entry(name).or_default().1 = Some(entry);
            }
        }
        for (base, overlay) in entries.into_values() {
            let e = overlay.as_ref().or(base.as_ref()).expect("indexed entry");
            let name = utf16(&e.file_name().to_string_lossy());
            if e.file_type()?.is_dir() {
                let id = dirs.len();
                dirs.push(Dir { name, parent: me, dirs: vec![], files: vec![], off: 0 });
                dirs[me].dirs.push(id);
                let base = base.as_ref().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path());
                let overlay = overlay.as_ref().map(|entry| entry.path());
                walk(base.as_deref(), overlay.as_deref(), id, dirs, files)?;
            } else {
                let id = files.len();
                let size = e.metadata()?.len();
                files.push(File { name, parent: me, path: e.path(), size, off: 0, data_off: 0 });
                dirs[me].files.push(id);
            }
        }
        Ok(())
    }
    walk(Some(root), overlay, 0, &mut dirs, &mut files)?;

    // Metadata offsets.
    let mut off = 0u32;
    for d in &mut dirs {
        d.off = off;
        off += 0x18 + padded(d.name.len() * 2) as u32;
    }
    let dir_meta_size = off;
    let mut off = 0u32;
    let mut data = 0u64;
    for f in &mut files {
        f.off = off;
        off += 0x20 + padded(f.name.len() * 2) as u32;
        data = (data + 0xF) & !0xF;
        f.data_off = data;
        data += f.size;
    }
    let file_meta_size = off;

    let dir_buckets = bucket_count(dirs.len());
    let file_buckets = bucket_count(files.len());
    let mut dir_hash = vec![NONE; dir_buckets as usize];
    let mut file_hash = vec![NONE; file_buckets as usize];
    let mut dir_next = vec![NONE; dirs.len()];
    let mut file_next = vec![NONE; files.len()];
    for (i, d) in dirs.iter().enumerate() {
        let b = (hash(dirs[d.parent].off, &d.name) % dir_buckets) as usize;
        dir_next[i] = dir_hash[b];
        dir_hash[b] = d.off;
    }
    for (i, f) in files.iter().enumerate() {
        let b = (hash(dirs[f.parent].off, &f.name) % file_buckets) as usize;
        file_next[i] = file_hash[b];
        file_hash[b] = f.off;
    }

    let mut meta_d = Vec::with_capacity(dir_meta_size as usize);
    for (i, d) in dirs.iter().enumerate() {
        let parent = &dirs[d.parent];
        let sib = parent.dirs.iter().position(|&x| x == i).and_then(|p| parent.dirs.get(p + 1)).map_or(NONE, |&s| dirs[s].off);
        let sib = if i == 0 { NONE } else { sib };
        for v in [
            parent.off,
            sib,
            d.dirs.first().map_or(NONE, |&c| dirs[c].off),
            d.files.first().map_or(NONE, |&c| files[c].off),
            dir_next[i],
            (d.name.len() * 2) as u32,
        ] {
            meta_d.extend_from_slice(&v.to_le_bytes());
        }
        for c in &d.name {
            meta_d.extend_from_slice(&c.to_le_bytes());
        }
        meta_d.resize(padded(meta_d.len()), 0);
    }
    let mut meta_f = Vec::with_capacity(file_meta_size as usize);
    for (i, f) in files.iter().enumerate() {
        let parent = &dirs[f.parent];
        let sib = parent.files.iter().position(|&x| x == i).and_then(|p| parent.files.get(p + 1)).map_or(NONE, |&s| files[s].off);
        meta_f.extend_from_slice(&parent.off.to_le_bytes());
        meta_f.extend_from_slice(&sib.to_le_bytes());
        meta_f.extend_from_slice(&f.data_off.to_le_bytes());
        meta_f.extend_from_slice(&f.size.to_le_bytes());
        meta_f.extend_from_slice(&file_next[i].to_le_bytes());
        meta_f.extend_from_slice(&((f.name.len() * 2) as u32).to_le_bytes());
        for c in &f.name {
            meta_f.extend_from_slice(&c.to_le_bytes());
        }
        meta_f.resize(padded(meta_f.len()), 0);
    }

    let header_size = 0x28u32;
    let dir_hash_off = header_size;
    let dir_meta_off = dir_hash_off + dir_buckets * 4;
    let file_hash_off = dir_meta_off + dir_meta_size;
    let file_meta_off = file_hash_off + file_buckets * 4;
    let data_off = (file_meta_off + file_meta_size + 0xF) & !0xF;
    let mut out = Vec::with_capacity(data_off as usize);
    for v in [
        header_size,
        dir_hash_off,
        dir_buckets * 4,
        dir_meta_off,
        dir_meta_size,
        file_hash_off,
        file_buckets * 4,
        file_meta_off,
        file_meta_size,
        data_off,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in &dir_hash {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&meta_d);
    for v in &file_hash {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&meta_f);
    out.resize(data_off as usize, 0);
    let base = u64::from(data_off);
    let files: Vec<(u64, u64, PathBuf)> = files.into_iter().map(|f| (base + f.data_off, f.size, f.path)).collect();
    Ok(RomFsImage { meta: out, files, len: base + data, overlay: overlay.map(Path::to_owned) })
}

/// Look a `/`-separated path up in a level-3 image, returning `(data offset, size)`.
pub fn lookup(img: &[u8], path: &str) -> Option<(u64, u64)> {
    let r = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(img.get(o..o + 4)?.try_into().ok()?)) };
    let (dh, dhs, dm, fh, fhs, fm, data) = (r(4)?, r(8)?, r(12)?, r(20)?, r(24)?, r(28)?, r(36)?);
    let name_eq = |at: usize, len: usize, name: &[u16]| -> bool {
        len == name.len() * 2 && name.iter().enumerate().all(|(i, &c)| img.get(at + 2 * i..at + 2 * i + 2) == Some(&c.to_le_bytes()[..]))
    };
    let mut dir = 0u32;
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    for (pi, part) in parts.iter().enumerate() {
        let name = utf16(part);
        let last = pi + 1 == parts.len();
        if last {
            let mut cur = r(fh as usize + 4 * (hash(dir, &name) % (fhs / 4)) as usize)?;
            while cur != NONE {
                let e = (fm + cur) as usize;
                if r(e)? == dir && name_eq(e + 0x20, r(e + 0x1C)? as usize, &name) {
                    let lo = |o| u64::from(r(o).unwrap_or(0));
                    return Some((u64::from(data) + (lo(e + 8) | lo(e + 12) << 32), lo(e + 16) | lo(e + 20) << 32));
                }
                cur = r(e + 0x18)?;
            }
            return None;
        }
        let mut cur = r(dh as usize + 4 * (hash(dir, &name) % (dhs / 4)) as usize)?;
        loop {
            if cur == NONE {
                return None;
            }
            let e = (dm + cur) as usize;
            if r(e)? == dir && name_eq(e + 0x18, r(e + 0x14)? as usize, &name) {
                dir = cur;
                break;
            }
            cur = r(e + 0x10)?;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn builds_and_finds_files() {
        let dir = std::env::temp_dir().join(format!("eonrs-romfs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/0")).unwrap();
        std::fs::write(dir.join("static.crs"), b"crs!").unwrap();
        std::fs::write(dir.join("a/0/1"), b"garc").unwrap();
        let img = super::build_level3(&dir).unwrap();
        let (off, size) = super::lookup(&img, "/a/0/1").unwrap();
        assert_eq!(&img[off as usize..(off + size) as usize], b"garc");
        let (off, size) = super::lookup(&img, "static.crs").unwrap();
        assert_eq!(&img[off as usize..(off + size) as usize], b"crs!");
        assert!(super::lookup(&img, "/missing").is_none());
        // On-demand reads match the in-memory image, across file boundaries too.
        let lazy = super::RomFsImage::build(&dir).unwrap();
        assert_eq!(lazy.len() as usize, img.len());
        assert_eq!(lazy.file_count(), 2);
        for (o, n) in [(0u64, img.len()), (off.saturating_sub(5), 9), (img.len() as u64 - 3, 10)] {
            assert_eq!(lazy.read(o, n).unwrap(), img[o as usize..(o as usize + n).min(img.len())]);
        }
        let overlay = dir.with_extension("overlay");
        std::fs::create_dir_all(overlay.join("a/0")).unwrap();
        std::fs::create_dir_all(overlay.join("new")).unwrap();
        std::fs::write(overlay.join("a/0/1"), b"replacement").unwrap();
        std::fs::write(overlay.join("new/asset"), b"addition").unwrap();
        let mounted = super::RomFsImage::build_with_overlay(&dir, &overlay).unwrap();
        assert_eq!(mounted.file_count(), 3);
        for (name, expected) in [
            ("a/0/1", &b"replacement"[..]),
            ("new/asset", &b"addition"[..]),
            ("static.crs", &b"crs!"[..]),
        ] {
            let (offset, size) = mounted.lookup(name).unwrap();
            assert_eq!(mounted.read(offset, size as usize).unwrap(), expected);
        }
        assert_eq!(std::fs::read(dir.join("a/0/1")).unwrap(), b"garc");
        let (offset, _) = mounted.lookup("a/0/1").unwrap();
        assert_eq!(mounted.overlay_file_at(offset), Some(std::path::Path::new("a/0/1")));
        std::fs::remove_dir_all(overlay).ok();
        std::fs::remove_dir_all(dir).ok();
    }
}
