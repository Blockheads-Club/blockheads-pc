//! Reads just enough of the game's LMDB data files (`data.mdb`, written by the 32-bit guest library) to tell a whole
//! snapshot from a damaged one, without opening the database.
//!
//! LMDB never overwrites a page the last committed snapshot uses: a commit writes new pages and then one of the two
//! meta pages at the start of the file. So the two meta pages name the snapshot ([`LmdbFile::stamp`]), and a snapshot
//! is whole when every page reachable from the newer meta page lies in the file, carries its own number and is
//! reached exactly once ([`LmdbFile::check`]). A database that two programs wrote to at once hands pages out twice
//! and fails that.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const PAGE_HEADER: usize = 12;
const NODE_HEADER: usize = 8;
const MAGIC: u32 = 0xBEEF_C0DE;
const VERSION: u32 = 1;
const NO_PAGE: u32 = u32::MAX;

const BRANCH: u16 = 0x01;
const LEAF: u16 = 0x02;
const OVERFLOW: u16 = 0x04;
const LEAF2: u16 = 0x20;

const BIG_DATA: u16 = 0x01;
const SUB_DATABASE: u16 = 0x02;

const META_MAGIC: usize = 12;
const META_VERSION: usize = 16;
const META_PAGE_SIZE: usize = 28;
const META_FREE_ROOT: usize = 52;
const META_MAIN_ROOT: usize = 80;
const META_LAST_PAGE: usize = 84;
const META_TXN: usize = 88;

const DB_RECORD: usize = 28;
const DB_ROOT: usize = 24;

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

pub(crate) fn io_text(e: std::io::Error) -> String {
    e.to_string()
}

struct Meta {
    free_root: u32,
    main_root: u32,
    last_page: u32,
    txn: u32,
}

/// An LMDB data file on the host.
pub struct LmdbFile {
    file: File,
    len: u64,
    page_size: usize,
}

impl LmdbFile {
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path).map_err(io_text)?;
        let len = file.metadata().map_err(io_text)?.len();
        let mut head = [0u8; META_PAGE_SIZE + 4];
        file.read_exact(&mut head).map_err(io_text)?;
        let page_size = u32_at(&head, META_PAGE_SIZE) as usize;
        if !page_size.is_power_of_two() || !(512..=65536).contains(&page_size) {
            return Err(format!("not an LMDB data file (page size {page_size})"));
        }
        Ok(LmdbFile { file, len, page_size })
    }

    /// The two meta pages: equal stamps mean the same committed snapshot.
    pub fn stamp(&mut self) -> Result<Vec<u8>, String> {
        self.read(0, 2 * self.page_size)
    }

    pub fn stamp_of(path: &Path) -> Result<Vec<u8>, String> {
        Self::open(path)?.stamp()
    }

    /// `Ok` when the newest snapshot is whole.
    pub fn check(&mut self) -> Result<(), String> {
        let meta = self.newest_meta()?;
        let roots = [meta.free_root, meta.main_root].into_iter().filter(|root| *root != NO_PAGE).collect();
        Walk { file: self, last: meta.last_page, seen: HashSet::new(), todo: roots }.run()
    }

    fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; len];
        self.file.seek(SeekFrom::Start(at)).map_err(io_text)?;
        self.file.read_exact(&mut bytes).map_err(io_text)?;
        Ok(bytes)
    }

    fn newest_meta(&mut self) -> Result<Meta, String> {
        let pages = self.stamp()?;
        pages
            .chunks(self.page_size)
            .filter(|page| u32_at(page, META_MAGIC) == MAGIC && u32_at(page, META_VERSION) == VERSION)
            .map(|page| Meta {
                free_root: u32_at(page, META_FREE_ROOT),
                main_root: u32_at(page, META_MAIN_ROOT),
                last_page: u32_at(page, META_LAST_PAGE),
                txn: u32_at(page, META_TXN),
            })
            .max_by_key(|meta| meta.txn)
            .ok_or_else(|| "no valid meta page".to_string())
    }
}

struct Walk<'a> {
    file: &'a mut LmdbFile,
    last: u32,
    seen: HashSet<u32>,
    todo: Vec<u32>,
}

impl Walk<'_> {
    fn run(&mut self) -> Result<(), String> {
        while let Some(no) = self.todo.pop() {
            let page = self.claim(no)?;
            self.tree_page(no, &page)?;
        }
        Ok(())
    }

    fn mark(&mut self, no: u32) -> Result<(), String> {
        let end = (u64::from(no) + 1) * self.file.page_size as u64;
        if no > self.last || end > self.file.len {
            return Err(format!("page {no} lies outside the file"));
        }
        if !self.seen.insert(no) {
            return Err(format!("page {no} is used twice"));
        }
        Ok(())
    }

    fn claim(&mut self, no: u32) -> Result<Vec<u8>, String> {
        self.mark(no)?;
        let page = self.file.read(u64::from(no) * self.file.page_size as u64, self.file.page_size)?;
        if u32_at(&page, 0) != no {
            return Err(format!("page {no} carries the number {}", u32_at(&page, 0)));
        }
        Ok(page)
    }

    fn tree_page(&mut self, no: u32, page: &[u8]) -> Result<(), String> {
        let flags = u16_at(page, 6);
        if flags & LEAF2 != 0 {
            return Ok(());
        }
        let (lower, upper) = (usize::from(u16_at(page, 8)), usize::from(u16_at(page, 10)));
        let in_order = lower >= PAGE_HEADER && lower % 2 == 0 && lower <= upper && upper <= page.len();
        if flags & (BRANCH | LEAF) == 0 || !in_order {
            return Err(format!("page {no} is not a tree page"));
        }
        for slot in (PAGE_HEADER..lower).step_by(2) {
            let at = usize::from(u16_at(page, slot));
            if at < upper || at + NODE_HEADER > page.len() {
                return Err(format!("page {no} has an entry outside itself"));
            }
            let size = u32::from(u16_at(page, at)) | u32::from(u16_at(page, at + 2)) << 16;
            if flags & BRANCH != 0 {
                self.todo.push(size);
            } else {
                self.leaf_entry(no, page, at, size)?;
            }
        }
        Ok(())
    }

    fn leaf_entry(&mut self, no: u32, page: &[u8], at: usize, size: u32) -> Result<(), String> {
        let kind = u16_at(page, at + 4);
        let data = at + NODE_HEADER + usize::from(u16_at(page, at + 6));
        let held = match kind {
            k if k & BIG_DATA != 0 => 4,
            k if k & SUB_DATABASE != 0 => DB_RECORD,
            _ => size as usize,
        };
        if data + held > page.len() {
            return Err(format!("page {no} has an entry outside itself"));
        }
        if kind & BIG_DATA != 0 {
            return self.large_value(u32_at(page, data));
        }
        if kind & SUB_DATABASE != 0 && u32_at(page, data + DB_ROOT) != NO_PAGE {
            self.todo.push(u32_at(page, data + DB_ROOT));
        }
        Ok(())
    }

    fn large_value(&mut self, first: u32) -> Result<(), String> {
        let page = self.claim(first)?;
        let count = u32_at(&page, 8);
        if u16_at(&page, 6) & OVERFLOW == 0 || count == 0 {
            return Err(format!("page {first} is not a large-value page"));
        }
        for extra in 1..count {
            self.mark(first.saturating_add(extra))?;
        }
        Ok(())
    }
}
