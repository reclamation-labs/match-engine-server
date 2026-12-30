//! The few file operations the store needs, behind a trait so that tests can
//! stop them at any point or lose what was not flushed.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

/// One folder of files. A call that returns an error may have done part of its
/// work.
pub trait Disk: Send {
    fn names(&mut self) -> io::Result<Vec<String>>;
    fn read(&mut self, name: &str) -> io::Result<Vec<u8>>;
    /// Add bytes to the end of a file, and create it if there is none.
    fn append(&mut self, name: &str, bytes: &[u8]) -> io::Result<()>;
    /// Wait until the contents of a file are on the disk.
    fn sync(&mut self, name: &str) -> io::Result<()>;
    /// Wait until names that were added, changed or removed are on the disk.
    fn sync_folder(&mut self) -> io::Result<()>;
    fn truncate(&mut self, name: &str, bytes: u64) -> io::Result<()>;
    /// Give a file another name, replacing a file that has it.
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()>;
    fn remove(&mut self, name: &str) -> io::Result<()>;
}

/// A real folder.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    /// The file written last, kept open.
    open: Option<(String, File)>,
}

impl Folder {
    pub fn new(path: PathBuf) -> Self {
        Self { path, open: None }
    }

    fn file(&mut self, name: &str) -> io::Result<&mut File> {
        let current = match self.open.take() {
            Some((open, file)) if open == name => (open, file),
            _ => {
                let file = OpenOptions::new()
                    .append(true)
                    .create(true)
                    .open(self.path.join(name))?;
                (name.to_string(), file)
            }
        };
        Ok(&mut self.open.insert(current).1)
    }

    fn close(&mut self, name: &str) {
        self.open.take_if(|(open, _)| open == name);
    }
}

impl Disk for Folder {
    fn names(&mut self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&self.path)? {
            // A name that is not UTF-8 is not one of ours.
            if let Ok(name) = entry?.file_name().into_string() {
                names.push(name);
            }
        }
        Ok(names)
    }

    fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.path.join(name))
    }

    fn append(&mut self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.file(name)?.write_all(bytes)
    }

    fn sync(&mut self, name: &str) -> io::Result<()> {
        self.file(name)?.sync_all()
    }

    fn sync_folder(&mut self) -> io::Result<()> {
        let mut options = OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_FLAG_BACKUP_SEMANTICS is how Windows opens a folder, and
            // flushing needs the right to write.
            options.write(true).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        options.read(true);
        options.open(&self.path)?.sync_all()
    }

    fn truncate(&mut self, name: &str, bytes: u64) -> io::Result<()> {
        self.close(name);
        let file = OpenOptions::new().write(true).open(self.path.join(name))?;
        file.set_len(bytes)?;
        file.sync_all()
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.close(from);
        self.close(to);
        let (from, to) = (self.path.join(from), self.path.join(to));
        while_in_use(|_| std::fs::rename(&from, &to))
    }

    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.close(name);
        std::fs::remove_file(self.path.join(name))
    }
}

/// How often, and how far apart, a file in use is tried again.
const TRIES: u32 = 20;
const BETWEEN_TRIES: Duration = Duration::from_millis(50);

/// Do something again for up to a second while another program holds the file.
/// Virus scanners and backup programs do that on Windows for a moment, right
/// after a file was written. Any other failure counts at once. The action gets
/// the number of the try, from 1.
fn while_in_use<T>(mut action: impl FnMut(u32) -> io::Result<T>) -> io::Result<T> {
    let mut number = 1;
    loop {
        match action(number) {
            Err(error) if is_in_use(&error) && number < TRIES => {
                std::thread::sleep(BETWEEN_TRIES);
                number += 1;
            }
            result => return result,
        }
    }
}

/// Windows says "access denied", "sharing violation" or "lock violation".
/// Other systems let files be renamed whoever has them open.
fn is_in_use(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(all(test, windows))]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    #[test]
    fn m5_a_file_that_is_held_for_a_moment_is_renamed_all_the_same() {
        let path = std::env::temp_dir().join(format!("mes-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let (from, to) = (path.join("a"), path.join("b"));
        std::fs::write(&from, "new").unwrap();
        // Nobody else may touch it, as with a scanner.
        let hold = || OpenOptions::new().read(true).share_mode(0).open(&from).ok();
        let mut held = hold();
        assert!(held.is_some());
        while_in_use(|number| {
            if number == 3 {
                held = None;
            }
            std::fs::rename(&from, &to)
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");

        // Not forever, and not for other failures.
        std::fs::write(&from, "newer").unwrap();
        let held = hold();
        let mut folder = Folder::new(path.clone());
        assert!(is_in_use(&folder.rename("a", "b").unwrap_err()));
        drop(held);
        let mut tries = 0;
        let error = while_in_use(|number| {
            tries = number;
            std::fs::rename(path.join("none"), &to)
        });
        assert!(error.is_err());
        assert_eq!(tries, 1);
        std::fs::remove_dir_all(&path).unwrap();
    }
}
