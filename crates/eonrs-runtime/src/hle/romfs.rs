//! Build a RomFS level-3 image (the view `fs` gives a title for archive 3) from an
//! extracted `romfs/` directory, so the game's own `nn::fs` RomFS reader can mount it.

use std::path::Path;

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
    data: Vec<u8>,
    off: u32,
    data_off: u64,
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn padded(len_bytes: usize) -> usize {
    (len_bytes + 3) & !3
}

/// Build the level-3 image from every file under `root`.
pub fn build_level3(root: &Path) -> std::io::Result<Vec<u8>> {
    let mut dirs = vec![Dir { name: vec![], parent: 0, dirs: vec![], files: vec![], off: 0 }];
    let mut files: Vec<File> = Vec::new();
    fn walk(path: &Path, me: usize, dirs: &mut Vec<Dir>, files: &mut Vec<File>) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(path)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = utf16(&e.file_name().to_string_lossy());
            if e.file_type()?.is_dir() {
                let id = dirs.len();
                dirs.push(Dir { name, parent: me, dirs: vec![], files: vec![], off: 0 });
                dirs[me].dirs.push(id);
                walk(&e.path(), id, dirs, files)?;
            } else {
                let id = files.len();
                files.push(File { name, parent: me, data: std::fs::read(e.path())?, off: 0, data_off: 0 });
                dirs[me].files.push(id);
            }
        }
        Ok(())
    }
    walk(root, 0, &mut dirs, &mut files)?;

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
        data += f.data.len() as u64;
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
        meta_f.extend_from_slice(&(f.data.len() as u64).to_le_bytes());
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
    let mut out = Vec::with_capacity(data_off as usize + data as usize);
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
    for f in &files {
        out.resize(data_off as usize + f.data_off as usize, 0);
        out.extend_from_slice(&f.data);
    }
    Ok(out)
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
        std::fs::remove_dir_all(dir).ok();
    }
}
