//! The snapshot check of the game's database files (`lmdbcheck.rs`), on hand-built files.

use crate::lmdbcheck::LmdbFile;
use std::path::{Path, PathBuf};

const PAGE: usize = 4096;
const NONE: u32 = u32::MAX;

pub(crate) fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bhpc-backup-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub(crate) enum Entry {
    Plain(u32),
    Big(u32),
    Sub(u32),
}

/// A database file built page by page.
pub(crate) struct Pages(Vec<Vec<u8>>);

impl Pages {
    pub(crate) fn new(count: u32) -> Self {
        let mut pages = Pages((0..count).map(|_| vec![0; PAGE]).collect());
        for no in 0..count {
            pages = pages.poke32(no, 0, no);
        }
        pages
    }

    /// A small whole database: a branch root over two leaves, a large value on two pages, two sub-databases (one
    /// empty, one with a fixed-size leaf) and a free list, committed as transaction `txn`.
    pub(crate) fn sample(txn: u32) -> Self {
        Pages::new(9)
            .meta(0, txn, 8, 2)
            .meta(1, txn - 1, NONE, NONE)
            .branch(2, &[3, 4])
            .leaf(3, &[Entry::Plain(10), Entry::Big(5)])
            .large(5, 2)
            .leaf(4, &[Entry::Sub(7), Entry::Sub(NONE)])
            .poke32(7, 4, 0x0022_0000)
            .leaf(8, &[Entry::Plain(4)])
    }

    pub(crate) fn poke16(mut self, page: u32, at: usize, value: u16) -> Self {
        self.0[page as usize][at..at + 2].copy_from_slice(&value.to_le_bytes());
        self
    }

    pub(crate) fn poke32(mut self, page: u32, at: usize, value: u32) -> Self {
        self.0[page as usize][at..at + 4].copy_from_slice(&value.to_le_bytes());
        self
    }

    pub(crate) fn meta(self, slot: u32, txn: u32, free_root: u32, main_root: u32) -> Self {
        let last = self.0.len() as u32 - 1;
        self.poke16(slot, 6, 0x08)
            .poke32(slot, 12, 0xBEEF_C0DE)
            .poke32(slot, 16, 1)
            .poke32(slot, 28, PAGE as u32)
            .poke32(slot, 52, free_root)
            .poke32(slot, 80, main_root)
            .poke32(slot, 84, last)
            .poke32(slot, 88, txn)
    }

    fn nodes(mut self, no: u32, flags: u16, nodes: &[Vec<u8>]) -> Self {
        let mut upper = PAGE;
        for (i, node) in nodes.iter().enumerate() {
            upper -= node.len() + node.len() % 2;
            self.0[no as usize][upper..upper + node.len()].copy_from_slice(node);
            self = self.poke16(no, 12 + 2 * i, upper as u16);
        }
        self.poke16(no, 6, flags).poke16(no, 8, (12 + 2 * nodes.len()) as u16).poke16(no, 10, upper as u16)
    }

    fn node(size: u32, kind: u16, data: &[u8]) -> Vec<u8> {
        let mut node = Vec::new();
        node.extend((size as u16).to_le_bytes());
        node.extend(((size >> 16) as u16).to_le_bytes());
        node.extend(kind.to_le_bytes());
        node.extend(2u16.to_le_bytes());
        node.extend(b"k:");
        node.extend(data);
        node
    }

    pub(crate) fn branch(self, no: u32, children: &[u32]) -> Self {
        let nodes: Vec<_> = children.iter().map(|child| Self::node(*child, 0, &[])).collect();
        self.nodes(no, 0x01, &nodes)
    }

    pub(crate) fn leaf(self, no: u32, entries: &[Entry]) -> Self {
        let nodes: Vec<_> = entries
            .iter()
            .map(|entry| match entry {
                Entry::Plain(len) => Self::node(*len, 0, &vec![7; *len as usize]),
                Entry::Big(first) => Self::node(6000, 0x01, &first.to_le_bytes()),
                Entry::Sub(root) => {
                    let mut record = vec![0; 28];
                    record[24..].copy_from_slice(&root.to_le_bytes());
                    Self::node(28, 0x02, &record)
                }
            })
            .collect();
        self.nodes(no, 0x02, &nodes)
    }

    pub(crate) fn large(self, no: u32, count: u32) -> Self {
        self.poke16(no, 6, 0x04).poke32(no, 8, count)
    }

    pub(crate) fn write(&self, path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, self.0.concat()).unwrap();
    }
}

fn verdict(dir: &Path, pages: &Pages) -> Result<(), String> {
    let file = dir.join("data.mdb");
    pages.write(&file);
    LmdbFile::open(&file)?.check()
}

#[test]
fn a_whole_snapshot_passes_and_its_stamp_follows_the_commits() {
    let dir = scratch("whole");
    assert_eq!(verdict(&dir, &Pages::sample(5)), Ok(()));
    let first = LmdbFile::stamp_of(&dir.join("data.mdb")).unwrap();
    assert_eq!(first.len(), 2 * PAGE);
    assert_eq!(LmdbFile::stamp_of(&dir.join("data.mdb")).unwrap(), first);
    Pages::sample(6).write(&dir.join("data.mdb"));
    assert_ne!(LmdbFile::stamp_of(&dir.join("data.mdb")).unwrap(), first);
    assert_eq!(verdict(&dir, &Pages::new(2).meta(0, 1, NONE, NONE)), Ok(()), "an empty database is whole");
}

#[test]
fn the_newer_valid_meta_page_decides() {
    let dir = scratch("meta");
    let stale_broken = Pages::sample(5).meta(1, 4, 8, 99);
    assert_eq!(verdict(&dir, &stale_broken), Ok(()), "the older snapshot is not read");
    let newer_broken = Pages::sample(5).meta(1, 6, 8, 99);
    assert_eq!(verdict(&dir, &newer_broken), Err("page 99 lies outside the file".to_string()));
    let newer_unreadable = Pages::sample(5).meta(1, 6, 8, 99).poke32(1, 12, 0);
    assert_eq!(verdict(&dir, &newer_unreadable), Ok(()), "a meta page without the magic number is ignored");
    let none = Pages::sample(5).poke32(0, 16, 2).poke32(1, 12, 0);
    assert_eq!(verdict(&dir, &none), Err("no valid meta page".to_string()));
}

#[test]
fn damage_is_named() {
    let dir = scratch("damage");
    let node = 4096 - 12;
    let cases = [
        (Pages::sample(5).branch(2, &[3, 3]), "page 3 is used twice"),
        (Pages::sample(5).branch(2, &[3, 4, 9]), "page 9 lies outside the file"),
        (Pages::sample(5).poke32(3, 0, 77), "page 3 carries the number 77"),
        (Pages::sample(5).poke16(3, 6, 0), "page 3 is not a tree page"),
        (Pages::sample(5).poke16(3, 8, 5), "page 3 is not a tree page"),
        (Pages::sample(5).poke16(4, 8, 4097), "page 4 is not a tree page"),
        (Pages::sample(5).poke16(3, 12, 20), "page 3 has an entry outside itself"),
        (Pages::sample(5).poke16(8, node, 60000), "page 8 has an entry outside itself"),
        (Pages::sample(5).poke16(5, 6, 0), "page 5 is not a large-value page"),
        (Pages::sample(5).large(5, 0), "page 5 is not a large-value page"),
        (Pages::sample(5).large(5, 3), "page 7 is used twice"),
        (Pages::sample(5).large(5, u32::MAX), "page 7 is used twice"),
        (Pages::sample(5).leaf(8, &[Entry::Big(6)]).large(6, u32::MAX), "page 6 is used twice"),
        (Pages::sample(5).leaf(8, &[Entry::Big(8)]), "page 8 is used twice"),
    ];
    for (pages, expected) in cases {
        assert_eq!(verdict(&dir, &pages), Err(expected.to_string()));
    }
    let far = Pages::new(9).meta(0, 5, NONE, 2).leaf(2, &[Entry::Big(8)]).large(8, u32::MAX);
    assert_eq!(verdict(&dir, &far), Err("page 9 lies outside the file".to_string()));
}

#[test]
fn files_that_are_not_databases_are_refused() {
    let dir = scratch("refused");
    let file = dir.join("data.mdb");
    assert!(LmdbFile::open(&file).is_err(), "no file");
    assert!(LmdbFile::stamp_of(&file).is_err());
    std::fs::write(&file, b"short").unwrap();
    assert!(LmdbFile::open(&file).is_err(), "no header");
    std::fs::write(&file, vec![0; 64]).unwrap();
    assert_eq!(LmdbFile::open(&file).err(), Some("not an LMDB data file (page size 0)".to_string()));
    let mut cut = vec![0; 64];
    cut[28..32].copy_from_slice(&4096u32.to_le_bytes());
    std::fs::write(&file, &cut).unwrap();
    assert!(LmdbFile::stamp_of(&file).is_err(), "the meta pages are cut off");
    assert!(LmdbFile::open(&file).unwrap().check().is_err());
    Pages::sample(5).write(&file);
    let whole = std::fs::read(&file).unwrap();
    std::fs::write(&file, &whole[..5 * PAGE]).unwrap();
    assert_eq!(LmdbFile::open(&file).unwrap().check(), Err("page 7 lies outside the file".to_string()));
}
