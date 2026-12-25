//! One spare copy of every world, refreshed while the game runs (`--backup-minutes N`).
//!
//! The copies live in `<data dir>/backups`: `saves/<world>` for each world and `game_db` for the list of worlds,
//! one copy each. A round copies what changed since the last one into a new folder next to the kept copy and swaps
//! the two only when the copy is a whole snapshot, so a world that got damaged never replaces its last good copy,
//! and a round cut short (crash, power loss) leaves the kept copy alone.
//!
//! The game commits to its database about once a second while a world is open. A database file is therefore copied
//! optimistically: when its meta pages are the same before and after the copy, no commit finished in between, and
//! everything the last snapshot uses was not written to (see `lmdbcheck`); otherwise the copy is made again.

use crate::lmdbcheck::{io_text, LmdbFile};
use bhpc_vfs::DataDirs;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

const DATABASE: &str = "data.mdb";
const LOCK_TABLE: &str = "lock.mdb";
const WORLDS: &str = "saves";
const WORLD_LIST: &str = "game_db";
const FRESH: &str = "new";
const OUTGOING: &str = "old";
const INCOMING: &str = "restoring";
const REPLACED: &str = "replaced";

/// `--backup-minutes N`: how often the worlds are backed up; none without the option or with 0.
pub fn every_from_args(args: &[String]) -> Option<Duration> {
    let minutes: u64 = args.iter().position(|a| a == "--backup-minutes").and_then(|i| args.get(i + 1))?.parse().ok()?;
    (minutes > 0).then_some(Duration::from_secs(minutes.saturating_mul(60)))
}

/// The folders and files below one world (or the world list), as paths relative to it.
struct Tree {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

impl Tree {
    fn scan(root: &Path) -> Result<Self, String> {
        let mut tree = Tree { dirs: Vec::new(), files: Vec::new() };
        let mut todo = vec![PathBuf::new()];
        while let Some(dir) = todo.pop() {
            for entry in fs::read_dir(root.join(&dir)).map_err(io_text)?.flatten() {
                let path = dir.join(entry.file_name());
                if entry.path().is_dir() {
                    todo.push(path);
                } else if entry.file_name() != LOCK_TABLE {
                    tree.files.push(path);
                }
            }
            tree.dirs.push(dir);
        }
        Ok(tree)
    }

    fn is_database(file: &Path) -> bool {
        file.file_name().is_some_and(|name| name == DATABASE)
    }

    fn databases(&self) -> Vec<&PathBuf> {
        self.files.iter().filter(|file| Self::is_database(file)).collect()
    }

    fn bytes(&self, root: &Path) -> u64 {
        self.files.iter().map(|file| fs::metadata(root.join(file)).map_or(0, |m| m.len())).sum()
    }
}

/// What a round did with one world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Saved,
    /// The kept copy already is the world's last snapshot.
    Unchanged,
}

/// A kept copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// `saves/<world>` or `game_db`.
    pub unit: String,
    pub bytes: u64,
    /// Time since the copy was made.
    pub age: Option<Duration>,
}

/// The worlds of one data directory and their spare copies.
pub struct WorldBackups {
    live: PathBuf,
    store: PathBuf,
    attempts: u32,
    pause: Duration,
}

impl WorldBackups {
    pub fn new(live: impl Into<PathBuf>, store: impl Into<PathBuf>) -> Self {
        WorldBackups { live: live.into(), store: store.into(), attempts: 5, pause: Duration::from_millis(300) }
    }

    pub fn for_data(dirs: &DataDirs) -> Self {
        Self::new(dirs.home.join("Library").join("Application Support"), dirs.root.join("backups"))
    }

    /// How often a database that keeps changing is copied again, and the pause between two tries.
    pub fn with_patience(mut self, attempts: u32, pause: Duration) -> Self {
        (self.attempts, self.pause) = (attempts, pause);
        self
    }

    pub fn store(&self) -> &Path {
        &self.store
    }

    fn units_in(base: &Path) -> Vec<String> {
        let mut units = Vec::new();
        if base.join(WORLD_LIST).is_dir() {
            units.push(WORLD_LIST.to_string());
        }
        let Ok(worlds) = fs::read_dir(base.join(WORLDS)) else { return units };
        for world in worlds.flatten() {
            let name = world.file_name().to_string_lossy().into_owned();
            if world.path().is_dir() && !name.contains('.') {
                units.push(format!("{WORLDS}/{name}"));
            }
        }
        units.sort();
        units
    }

    /// Backs up every world that changed since its kept copy was made.
    pub fn run(&self) -> Vec<(String, Result<Outcome, String>)> {
        Self::units_in(&self.live)
            .into_iter()
            .map(|unit| (self.back_up(&unit), unit))
            .map(|(r, unit)| (unit, r))
            .collect()
    }

    /// [`WorldBackups::run`], with a log line for every world that was saved or could not be.
    pub fn report(&self) {
        for (unit, outcome) in self.run() {
            match outcome {
                Ok(Outcome::Saved) => eprintln!("[backup] {unit}: saved"),
                Ok(Outcome::Unchanged) => {}
                Err(e) => eprintln!("[backup] {unit}: no new backup: {e}"),
            }
        }
    }

    pub fn list(&self) -> Vec<Kept> {
        let mut kept = Vec::new();
        for unit in Self::units_in(&self.store) {
            let dir = self.store.join(&unit);
            let Ok(tree) = Tree::scan(&dir) else { continue };
            let age = fs::metadata(&dir).and_then(|m| m.modified()).ok().and_then(|made| made.elapsed().ok());
            kept.push(Kept { unit, bytes: tree.bytes(&dir), age });
        }
        kept
    }

    /// Puts the kept copy `name` (`saves/<world>`, `game_db` or just the world's folder name) back in place of the
    /// world. The game must not be running. Returns where the replaced world went: next to the kept copy, as
    /// `<world>.replaced`.
    pub fn restore(&self, name: &str) -> Result<Option<PathBuf>, String> {
        let units = Self::units_in(&self.store);
        let unit = units
            .iter()
            .find(|unit| *unit == name || unit.rsplit('/').next() == Some(name))
            .ok_or_else(|| format!("there is no backup named {name} (kept: {})", units.join(", ")))?;
        let (kept, live) = (self.store.join(unit), self.live.join(unit));
        let (incoming, replaced) = (live.with_extension(INCOMING), kept.with_extension(REPLACED));
        Self::clear(&incoming)?;
        self.copy(&kept, &incoming, &Tree::scan(&kept)?)?;
        Self::clear(&replaced)?;
        let had = live.exists();
        if had {
            fs::rename(&live, &replaced).map_err(io_text)?;
        }
        fs::rename(&incoming, &live).map_err(io_text)?;
        Ok(had.then_some(replaced))
    }

    fn clear(dir: &Path) -> Result<(), String> {
        if dir.exists() {
            fs::remove_dir_all(dir).map_err(io_text)?;
        }
        Ok(())
    }

    /// Finishes or undoes a swap that was cut short, and drops a half-made copy.
    fn settle(kept: &Path, fresh: &Path, outgoing: &Path) -> Result<(), String> {
        Self::clear(fresh)?;
        if outgoing.exists() && !kept.exists() {
            fs::rename(outgoing, kept).map_err(io_text)?;
        }
        Self::clear(outgoing)
    }

    fn back_up(&self, unit: &str) -> Result<Outcome, String> {
        let (source, kept) = (self.live.join(unit), self.store.join(unit));
        let (fresh, outgoing) = (kept.with_extension(FRESH), kept.with_extension(OUTGOING));
        Self::settle(&kept, &fresh, &outgoing)?;
        let tree = Tree::scan(&source)?;
        if Self::same_snapshot(&source, &kept, &tree) {
            return Ok(Outcome::Unchanged);
        }
        self.copy(&source, &fresh, &tree)?;
        if kept.exists() {
            fs::rename(&kept, &outgoing).map_err(io_text)?;
        }
        fs::rename(&fresh, &kept).map_err(io_text)?;
        Self::settle(&kept, &fresh, &outgoing)?;
        Ok(Outcome::Saved)
    }

    fn same_snapshot(source: &Path, kept: &Path, tree: &Tree) -> bool {
        let databases = tree.databases();
        let same = |file: &&PathBuf| {
            let now = LmdbFile::stamp_of(&source.join(file));
            now.is_ok() && now == LmdbFile::stamp_of(&kept.join(file))
        };
        !databases.is_empty() && databases.iter().all(same)
    }

    /// Copies `tree` from `from` to the new folder `to`; nothing stays behind when it fails.
    fn copy(&self, from: &Path, to: &Path, tree: &Tree) -> Result<(), String> {
        let copied = self.copy_into(from, to, tree);
        if copied.is_err() {
            let _ = fs::remove_dir_all(to);
        }
        copied
    }

    fn copy_into(&self, from: &Path, to: &Path, tree: &Tree) -> Result<(), String> {
        for dir in &tree.dirs {
            fs::create_dir_all(to.join(dir)).map_err(io_text)?;
        }
        for file in &tree.files {
            if Tree::is_database(file) {
                self.copy_database(&from.join(file), &to.join(file))?;
            } else {
                fs::copy(from.join(file), to.join(file)).map_err(io_text)?;
            }
        }
        Ok(())
    }

    fn copy_database(&self, from: &Path, to: &Path) -> Result<(), String> {
        for _ in 0..self.attempts {
            let before = LmdbFile::stamp_of(from)?;
            fs::copy(from, to).map_err(io_text)?;
            if LmdbFile::stamp_of(from)? == before {
                return LmdbFile::open(to)?.check().map_err(|e| format!("the world's database is damaged: {e}"));
            }
            std::thread::sleep(self.pause);
        }
        Err("the world was saved again during every try to copy it".to_string())
    }
}

/// The thread that backs the worlds up every so often while the game runs.
pub struct BackupLoop {
    stop: Sender<()>,
    worker: JoinHandle<()>,
}

impl BackupLoop {
    pub fn start(backups: WorldBackups, every: Duration) -> Self {
        let (stop, stopped) = channel();
        let worker = std::thread::spawn(move || {
            let mut last = false;
            while !last {
                last = stopped.recv_timeout(every) != Err(RecvTimeoutError::Timeout);
                backups.report();
            }
        });
        BackupLoop { stop, worker }
    }

    /// Makes one last backup and ends the thread.
    pub fn finish(self) {
        let _ = self.stop.send(());
        let _ = self.worker.join();
    }
}
