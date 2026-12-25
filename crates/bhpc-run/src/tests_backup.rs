//! World backups (`backup.rs`) and their command line (`backupcli.rs`), on hand-built worlds.

use crate::backup::{every_from_args, BackupLoop, Outcome, WorldBackups};
use crate::backupcli::{Cli, USAGE};
use crate::tests_lmdbcheck::{scratch, Pages};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const WORLD: &str = "saves/w1";

struct Data {
    root: PathBuf,
}

impl Data {
    /// A data directory with one world (database, lock table, a map tile, an empty folder) and the world list.
    fn new(tag: &str) -> Self {
        let data = Data { root: scratch(tag) };
        data.commit(WORLD, 5);
        Pages::sample(3).write(&data.live().join("game_db/data.mdb"));
        std::fs::write(data.live().join(WORLD).join("world_db/lock.mdb"), b"lock").unwrap();
        std::fs::create_dir_all(data.live().join(WORLD).join("map/default")).unwrap();
        std::fs::create_dir_all(data.live().join(WORLD).join("map/empty")).unwrap();
        std::fs::write(data.live().join(WORLD).join("map/default/1_1.png"), b"tile").unwrap();
        std::fs::create_dir_all(data.live().join("saves/w1.restoring")).unwrap();
        std::fs::write(data.live().join("saves/notes"), b"not a world").unwrap();
        data
    }

    fn live(&self) -> PathBuf {
        self.root.join("home/Library/Application Support")
    }

    fn store(&self) -> PathBuf {
        self.root.join("backups")
    }

    fn database(&self, unit: &str) -> PathBuf {
        self.live().join(unit).join("world_db/data.mdb")
    }

    fn commit(&self, unit: &str, txn: u32) {
        Pages::sample(txn).write(&self.database(unit));
    }

    fn backups(&self) -> WorldBackups {
        WorldBackups::for_data(&bhpc_vfs::DataDirs::new(&self.root)).with_patience(3, Duration::from_millis(1))
    }

    fn kept(&self, file: &str) -> Vec<u8> {
        std::fs::read(self.store().join(file)).unwrap_or_default()
    }

    fn cli(&self, words: &[&str]) -> (u8, String, String) {
        let mut args: Vec<String> = words.iter().map(|w| w.to_string()).collect();
        args.extend(["--data-dir".to_string(), self.root.display().to_string()]);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = Cli::run(&args, &mut out, &mut err);
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }
}

fn saved(unit: &str) -> (String, Result<Outcome, String>) {
    (unit.to_string(), Ok(Outcome::Saved))
}

fn unchanged(unit: &str) -> (String, Result<Outcome, String>) {
    (unit.to_string(), Ok(Outcome::Unchanged))
}

#[test]
fn the_option_gives_the_interval() {
    let args = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(every_from_args(&args(&["--backup-minutes", "5"])), Some(Duration::from_secs(300)));
    assert_eq!(every_from_args(&args(&["--backup-minutes", "0"])), None);
    assert_eq!(every_from_args(&args(&["--backup-minutes", "soon"])), None);
    assert_eq!(every_from_args(&args(&["--backup-minutes"])), None);
    assert_eq!(every_from_args(&args(&["--apk", "x"])), None);
}

#[test]
fn a_round_copies_what_changed_and_keeps_one_copy() {
    let data = Data::new("round");
    let backups = data.backups();
    assert_eq!(backups.store(), data.store());
    assert_eq!(backups.run(), vec![saved("game_db"), saved(WORLD)]);
    assert_eq!(data.kept("saves/w1/world_db/data.mdb"), std::fs::read(data.database(WORLD)).unwrap());
    assert_eq!(data.kept("saves/w1/map/default/1_1.png"), b"tile");
    assert!(data.store().join("saves/w1/map/empty").is_dir(), "empty folders are kept");
    assert!(!data.store().join("saves/w1/world_db/lock.mdb").exists(), "the lock table is the game's own");
    assert!(!data.store().join("saves/w1.restoring").exists() && !data.store().join("saves/notes").exists());

    assert_eq!(backups.run(), vec![unchanged("game_db"), unchanged(WORLD)]);
    data.commit(WORLD, 6);
    data.commit("saves/w2", 2);
    assert_eq!(backups.run(), vec![unchanged("game_db"), saved(WORLD), saved("saves/w2")]);
    assert_eq!(data.kept("saves/w1/world_db/data.mdb"), std::fs::read(data.database(WORLD)).unwrap());
    let names: Vec<_> =
        std::fs::read_dir(data.store().join("saves")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(names.len(), 2, "one copy for each world: {names:?}");
    backups.report();
}

#[test]
fn a_damaged_world_never_replaces_its_good_copy() {
    let data = Data::new("damaged");
    let backups = data.backups();
    backups.run();
    let good = data.kept("saves/w1/world_db/data.mdb");
    Pages::sample(7).branch(2, &[3, 3]).write(&data.database(WORLD));
    let outcome = backups.run().pop().unwrap().1;
    assert_eq!(outcome, Err("the world's database is damaged: page 3 is used twice".to_string()));
    assert_eq!(data.kept("saves/w1/world_db/data.mdb"), good);
    assert!(!data.store().join("saves/w1.new").exists(), "the refused copy is gone");
    backups.report();

    std::fs::write(data.database(WORLD), b"junk").unwrap();
    assert!(backups.run().pop().unwrap().1.is_err(), "not a database at all");
    assert_eq!(data.kept("saves/w1/world_db/data.mdb"), good);

    std::fs::remove_file(data.database(WORLD)).unwrap();
    assert_eq!(backups.run().pop().unwrap(), saved(WORLD), "a folder without a database is copied as it is");
    assert_eq!(backups.run().pop().unwrap(), saved(WORLD));
}

#[test]
fn a_round_that_was_cut_short_is_tidied_up() {
    let data = Data::new("cut");
    let backups = data.backups();
    backups.run();
    let store = data.store().join("saves");
    std::fs::create_dir_all(store.join("w1.new/half")).unwrap();
    std::fs::rename(store.join("w1"), store.join("w1.old")).unwrap();
    assert_eq!(
        backups.run().pop().unwrap(),
        unchanged(WORLD),
        "the copy that was being replaced is the kept one again"
    );
    assert!(store.join("w1").is_dir() && !store.join("w1.new").exists() && !store.join("w1.old").exists());

    std::fs::create_dir_all(store.join("w1.old")).unwrap();
    data.commit(WORLD, 9);
    assert_eq!(backups.run().pop().unwrap(), saved(WORLD));
    assert!(!store.join("w1.old").exists());
}

#[test]
fn a_world_that_is_being_saved_is_copied_again() {
    let data = Data::new("busy");
    let impatient = data.backups().with_patience(0, Duration::ZERO);
    let outcome = impatient.run().pop().unwrap().1;
    assert_eq!(outcome, Err("the world was saved again during every try to copy it".to_string()));

    let (file, stop, begun) =
        (data.database(WORLD), Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let committer = {
        let (file, stop, begun) = (file.clone(), stop.clone(), begun.clone());
        std::thread::spawn(move || {
            let mut database = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
            let mut txn = 10u32;
            while !stop.load(Ordering::SeqCst) {
                database.seek(SeekFrom::Start(88)).unwrap();
                database.write_all(&txn.to_le_bytes()).unwrap();
                txn += 1;
                begun.store(true, Ordering::SeqCst);
            }
        })
    };
    while !begun.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
    let busy = data.backups().with_patience(1, Duration::from_micros(50));
    let refused = Err("the world was saved again during every try to copy it".to_string());
    let noticed = (0..100_000).any(|_| busy.run().pop().unwrap().1 == refused);
    stop.store(true, Ordering::SeqCst);
    committer.join().unwrap();
    assert!(noticed, "a commit during the copy went unnoticed");
    assert!(data.backups().run().pop().unwrap().1.is_ok());
    assert_eq!(data.kept("saves/w1/world_db/data.mdb"), std::fs::read(&file).unwrap());
}

#[test]
fn a_backup_is_put_back() {
    let data = Data::new("restore");
    let backups = data.backups();
    backups.run();
    let good = std::fs::read(data.database(WORLD)).unwrap();
    data.commit(WORLD, 8);
    let changed = std::fs::read(data.database(WORLD)).unwrap();

    let replaced = backups.restore("w1").unwrap().unwrap();
    assert_eq!(replaced, data.store().join("saves/w1.replaced"));
    assert_eq!(std::fs::read(data.database(WORLD)).unwrap(), good);
    assert_eq!(std::fs::read(replaced.join("world_db/data.mdb")).unwrap(), changed);
    assert!(!data.live().join(WORLD).join("world_db/lock.mdb").exists(), "the game makes a new lock table");
    assert!(data.live().join(WORLD).join("map/empty").is_dir());

    std::fs::remove_dir_all(data.live().join(WORLD)).unwrap();
    assert_eq!(backups.restore(WORLD), Ok(None), "a deleted world comes back");
    assert_eq!(std::fs::read(data.database(WORLD)).unwrap(), good);
    assert_eq!(backups.restore(WORLD).map(|r| r.is_some()), Ok(true), "the last replaced world makes room");

    let missing = backups.restore("w9").unwrap_err();
    assert_eq!(missing, "there is no backup named w9 (kept: game_db, saves/w1)");
    Pages::sample(7).branch(2, &[3, 3]).write(&data.store().join("saves/w1/world_db/data.mdb"));
    assert!(backups.restore("w1").unwrap_err().contains("damaged"), "a copy that rotted is not put back");
    assert_eq!(std::fs::read(data.database(WORLD)).unwrap(), good);
    assert!(!data.live().join("saves/w1.restoring").exists());
}

#[test]
fn the_kept_copies_are_listed() {
    let data = Data::new("list");
    let backups = data.backups();
    assert_eq!(backups.list(), vec![]);
    backups.run();
    let kept = backups.list();
    assert_eq!(kept.iter().map(|k| k.unit.as_str()).collect::<Vec<_>>(), ["game_db", WORLD]);
    assert_eq!(kept[1].bytes, 9 * 4096 + 4);
    assert!(kept[1].age.is_some_and(|age| age < Duration::from_secs(60)));
}

#[test]
fn the_loop_backs_up_while_it_runs_and_once_more_at_the_end() {
    let data = Data::new("loop");
    let running = BackupLoop::start(data.backups(), Duration::from_millis(5));
    let made = |file: &Path| {
        (0..400).any(|_| {
            file.exists() || {
                std::thread::sleep(Duration::from_millis(5));
                false
            }
        })
    };
    assert!(made(&data.store().join("saves/w1/world_db/data.mdb")), "no backup after two seconds");
    running.finish();

    let idle = BackupLoop::start(data.backups(), Duration::from_secs(3600));
    data.commit(WORLD, 12);
    idle.finish();
    assert_eq!(data.kept("saves/w1/world_db/data.mdb"), std::fs::read(data.database(WORLD)).unwrap());
}

#[test]
fn the_command_line_lists_makes_and_restores() {
    let data = Data::new("cli");
    let (code, out, _) = data.cli(&[]);
    assert_eq!((code, out.starts_with("no backups yet in ")), (0, true), "{out}");
    assert_eq!(data.cli(&["now"]), (0, "game_db: saved\nsaves/w1: saved\n".to_string(), String::new()));
    assert_eq!(data.cli(&["now"]).1, "game_db: already up to date\nsaves/w1: already up to date\n");
    let (code, out, _) = data.cli(&[]);
    assert_eq!(code, 0);
    assert!(out.contains("game_db  0.0 MB  saved 0 s ago") && out.contains("saves/w1  0.0 MB  saved "), "{out}");

    data.commit(WORLD, 8);
    let (code, out, _) = data.cli(&["restore", "w1"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("restored w1; the world it replaced is in ") && out.contains("w1.replaced"), "{out}");
    std::fs::remove_dir_all(data.live().join(WORLD)).unwrap();
    assert_eq!(data.cli(&["restore", "w1"]), (0, "restored w1\n".to_string(), String::new()));

    let (code, _, err) = data.cli(&["restore", "nope"]);
    assert_eq!((code, err.starts_with("bhpc-run backups: there is no backup named nope")), (1, true), "{err}");
    std::fs::write(data.database(WORLD), b"junk").unwrap();
    let (code, out, err) = data.cli(&["now"]);
    assert_eq!((code, out.as_str()), (1, "game_db: already up to date\n"));
    assert!(err.starts_with("saves/w1: no new backup: "), "{err}");

    for wrong in [&["restore"][..], &["forget"][..]] {
        assert_eq!(data.cli(wrong), (2, String::new(), format!("{USAGE}\n")));
    }
}

#[test]
fn ages_read_well() {
    let data = Data::new("ages");
    data.backups().run();
    let old = |secs: u64| {
        let made = std::time::SystemTime::now() - Duration::from_secs(secs);
        std::fs::File::open(data.store().join("game_db")).unwrap().set_modified(made).unwrap();
        data.cli(&[]).1.lines().next().unwrap().rsplit("saved ").next().unwrap().to_string()
    };
    assert_eq!(old(600), "10 min ago");
    assert_eq!(old(3 * 3600 + 5), "3 h ago");
    assert_eq!(old(4 * 86400 + 5), "4 days ago");
    let ahead = std::time::SystemTime::now() + Duration::from_secs(3600);
    std::fs::File::open(data.store().join("game_db")).unwrap().set_modified(ahead).unwrap();
    assert!(data.cli(&[]).1.contains("game_db  0.0 MB  saved at an unknown time"));
}
