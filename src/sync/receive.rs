// The folder’s files brought from one commit to another. Other programs may save in the folder at
// any moment, so a file is never written over: it is moved aside in one step, looked at, and the
// new one put in its place only if nothing is there. A save that fell in between is merged in.
// Cut short, it is finished by the next sync before anything else: half of it committed would
// look like the user’s own edits.
use super::git::{HERE, Input, say};
use super::merge::{Choice, Piece, build, merge};
use super::round::{Folder, failed};
use super::{State, files};
use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Result as Io, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What is at a path.
#[derive(Clone, PartialEq)]
struct Content {
    link: bool,
    bytes: Vec<u8>,
}

impl Folder<'_> {
    /// The files (and git) brought from commit `from` to `to`. Nothing is touched when one of
    /// them has changed, or when something else is in the way.
    pub(super) fn forward(&self, from: &str, to: &str) -> Result<(), State> {
        let _ = fs::remove_file(self.ours.join("forward"));
        self.unpack(from, to)?;
        self.check(&self.unpacked()?)?;
        let note = format!("{from} {to}");
        fs::write(self.ours.join("forward"), note).map_err(failed)?;
        self.git.step("writing");
        self.finish().map(|_| ())
    }

    /// A `forward` begun, here or by a sync that was cut short, done to its end. The files.
    pub(super) fn finish(&self) -> Result<Vec<String>, State> {
        let note = self.ours.join("forward");
        let Ok(text) = fs::read_to_string(&note) else {
            return Ok(vec![]);
        };
        let branch = format!("refs/heads/{}", self.branch);
        let mut paths = vec![];
        if let Some((from, to)) = text.split_once(' ')
            && self.ask(&["rev-parse", &branch])? == from
        {
            if !self.ours.join("new").exists() {
                self.unpack(from, to)?;
            }
            paths = self.unpacked()?;
            for p in &paths {
                // the app’s own saves wait for one file only
                let _writing = super::writing();
                let done = self.replace(p);
                done.map_err(|e| State::Failed(format!("“{p}” can’t be written: {e}")))?;
            }
            self.git.step("written");
            self.index(to)?;
            self.write(&["update-ref", "-m", "sync", &branch, to, from])?;
        }
        fs::remove_file(&note).map_err(failed)?;
        // A program that had a file open when it was moved aside may still write there: the files
        // moved aside stay until the next time.
        let (old, kept) = (self.ours.join("old"), self.ours.join("kept"));
        if old.exists() {
            let _ = fs::remove_dir_all(&kept);
            let _ = fs::rename(&old, &kept);
        }
        for d in ["was", "new", "old"] {
            let _ = fs::remove_dir_all(self.ours.join(d));
        }
        Ok(paths)
    }

    /// git’s list of the files made to say `commit`. The files aren’t touched.
    pub(super) fn index(&self, commit: &str) -> Result<(), State> {
        self.write(&["read-tree", "-i", "-m", commit])?;
        // how it sees that they are the same; not its business when one isn’t
        let _ = self.write(&["update-index", "-q", "--refresh"]);
        Ok(())
    }

    /// The files that differ between two commits, from each of them, in folders of ours.
    fn unpack(&self, from: &str, to: &str) -> Result<(), State> {
        for d in ["was", "new", "old"] {
            let _ = fs::remove_dir_all(self.ours.join(d));
        }
        let (a, b) = (self.tree(from)?, self.tree(to)?);
        for (dir, commit, tree, other) in [("was", from, &a, &b), ("new", to, &b, &a)] {
            let list = tree.iter().filter(|(p, v)| other.get(*p) != Some(v));
            let list: String = list.map(|(p, _)| format!("{p}\0")).collect();
            fs::create_dir_all(self.ours.join(dir)).map_err(failed)?;
            self.with_index(&["read-tree", commit], Input::Nothing)?;
            let prefix = format!("--prefix=.git/realtime-tex/{dir}/");
            let args = ["checkout-index", "--force", "-z", "--stdin", &prefix];
            self.with_index(&args, Input::Bytes(list.as_bytes()))?;
        }
        Ok(())
    }

    /// Their names, those that go away first: a folder may take the place of a file.
    fn unpacked(&self) -> Result<Vec<String>, State> {
        let (was, new) = (self.ours.join("was"), self.ours.join("new"));
        let all = files_in(&was).and_then(|mut w| {
            w.extend(files_in(&new)?);
            Ok(w)
        });
        let all: BTreeSet<String> = all.map_err(failed)?.into_iter().collect();
        let (stay, go): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| there(&new.join(p)));
        Ok([go, stay].concat())
    }

    /// Whether every file is as the last commit has it, and every new one finds its place free.
    fn check(&self, paths: &[String]) -> Result<(), State> {
        let new = self.ours.join("new");
        let goes = |p: &String| paths.contains(p) && !there(&new.join(p));
        for p in paths {
            let disk = self.root.join(p);
            if !goes(p) {
                let above: Vec<&Path> = Path::new(p).ancestors().skip(1).collect();
                for a in above.iter().filter(|a| !a.as_os_str().is_empty()) {
                    let m = fs::symlink_metadata(self.root.join(a));
                    if m.as_ref().is_ok_and(|m| m.is_symlink()) {
                        return Err(linked(&a.to_string_lossy()));
                    }
                    if m.is_ok_and(|m| m.is_file()) && !goes(&a.to_string_lossy().into_owned()) {
                        return Err(in_the_way(&a.to_string_lossy()));
                    }
                }
                if fs::symlink_metadata(&disk).is_ok_and(|m| m.is_dir()) {
                    let inside = files_in(&disk).map_err(failed)?;
                    if !inside.iter().all(|f| goes(&format!("{p}/{f}"))) {
                        return Err(in_the_way(p));
                    }
                    continue;
                }
            }
            let Some(now) = content(&disk).map_err(failed)? else {
                continue;
            };
            let was_path = self.ours.join("was").join(p);
            let was = content(&was_path).map_err(failed)?;
            if was.as_ref() == Some(&now)
                || content(&new.join(p)).map_err(failed)? == Some(now.clone())
            {
                continue;
            }
            match was {
                // the same to git, which may change line ends
                Some(_) if self.same(p, &now.bytes)? => {}
                Some(_) => return Err(State::Later(format!("“{p}” changed while syncing"))),
                // LaTeX makes it anew
                None if files::made(p) || self.output.borrow().contains(p) => {}
                None => return Err(in_the_way(p)),
            }
            // this is what is known of it
            if let Some(dir) = was_path.parent() {
                fs::create_dir_all(dir).map_err(failed)?;
            }
            fs::write(&was_path, &now.bytes).map_err(failed)?;
        }
        Ok(())
    }

    /// Whether `bytes` in the file `path` are what the last commit has.
    fn same(&self, path: &str, bytes: &[u8]) -> Result<bool, State> {
        let name = format!("--path={path}");
        let args = ["hash-object", &name, "--stdin"];
        let o = self.git.run(self.root, &args, Input::Bytes(bytes), HERE)?;
        let old = self.run(&["rev-parse", &format!("HEAD:{path}")])?;
        Ok(o.code == 0 && o.out == old.out)
    }

    fn replace(&self, path: &str) -> Io<()> {
        let at = |dir: &str| self.ours.join(dir).join(path);
        let (disk, old) = (self.root.join(path), at("old"));
        let (was, mut new) = (content(&at("was"))?, content(&at("new"))?);
        if there(&old) {
            if there(&disk) {
                // done before; what it says now is the user’s
                return Ok(());
            }
        } else {
            let now = content(&disk)?;
            if now == new {
                return Ok(());
            }
            if now.is_some() {
                aside(&disk, &old)?;
            }
        }
        loop {
            // what was there: the last commit’s text, or one saved a moment ago
            if let Some(mine) = steady(&old, &was)?
                && Some(&mine) != was.as_ref()
            {
                new = Some(self.both(path, &was, mine, new)?);
            }
            let Some(text) = &new else {
                break;
            };
            match self.place(text, &at("new"), &disk) {
                // another save, in this very moment
                Err(e) if e.kind() == ErrorKind::AlreadyExists => aside(&disk, &old)?,
                done => return done,
            }
        }
        // a folder left empty goes too, as git does it
        let mut dir = disk.parent();
        while let Some(d) = dir.filter(|d| *d != self.root && fs::remove_dir(d).is_ok()) {
            dir = d.parent();
        }
        Ok(())
    }

    /// A file saved while the new one came: merged, and where the two changed the same lines,
    /// both versions, for there is nobody to ask now.
    fn both(
        &self,
        path: &str,
        was: &Option<Content>,
        mine: Content,
        new: Option<Content>,
    ) -> Io<Content> {
        let Some(new) = new else {
            return Ok(mine);
        };
        let base = was.as_ref().map_or(&[][..], |w| &w.bytes);
        if let [Some(b), Some(m), Some(t)] = [base, &mine.bytes, &new.bytes].map(text)
            && !mine.link
            && !new.link
        {
            let pieces = merge(b, m, t);
            let clashes = pieces.iter().filter(|p| matches!(p, Piece::Clash(_)));
            let choices = vec![Choice::Both; clashes.count()];
            if let Some(s) = build(&pieces, &choices) {
                let bytes = s.into_bytes();
                return Ok(Content { link: false, bytes });
            }
        }
        // a picture: theirs beside it
        let name = (1..).map(|n| files::second_name(path, n));
        let free = name.map(|n| self.root.join(n)).find(|p| !there(p));
        if let Some(free) = free {
            self.place(&new, Path::new(""), &free)?;
        }
        Ok(mine)
    }

    /// A new file, never in place of another, and whole at once; `like` has its permissions.
    fn place(&self, text: &Content, like: &Path, disk: &Path) -> Io<()> {
        if let Some(dir) = disk.parent() {
            fs::create_dir_all(dir)?;
        }
        #[cfg(unix)]
        if text.link {
            let to: &std::ffi::OsStr = std::os::unix::ffi::OsStrExt::from_bytes(&text.bytes[..]);
            return std::os::unix::fs::symlink(to, disk);
        }
        let part = self.ours.join("part");
        let _ = fs::remove_file(&part);
        fs::write(&part, &text.bytes)?;
        if let Ok(m) = fs::metadata(like) {
            fs::set_permissions(&part, m.permissions())?;
        }
        let done = match fs::hard_link(&part, disk) {
            // a disk without hard links
            Err(e) if e.kind() != ErrorKind::AlreadyExists => fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(disk)
                .and_then(|mut f| f.write_all(&text.bytes)),
            done => done,
        };
        let _ = fs::remove_file(&part);
        done
    }

    /// git with a list of files of its own, beside the user’s.
    pub(super) fn with_index(&self, args: &[&str], input: Input) -> Result<String, State> {
        let env = [("GIT_INDEX_FILE", Path::new(".git/realtime-tex/index"))];
        let o = self.git.run_with(self.root, args, input, HERE, &env)?;
        if o.code == 0 {
            Ok(String::from_utf8_lossy(&o.out).trim().to_string())
        } else {
            Err(say(&o.err))
        }
    }
}

pub(super) fn linked(path: &str) -> State {
    State::Failed(format!(
        "“{path}” here is a link to something outside the project, which Overleaf can’t hold. Put the files themselves there"
    ))
}

fn in_the_way(path: &str) -> State {
    State::Failed(format!(
        "“{path}” is new on Overleaf, and what has that name here isn’t sent. Move it or give it another name"
    ))
}

fn text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|s| !s.contains('\0'))
}

/// Whether a file is there, not a folder.
fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| !m.is_dir())
}

fn content(path: &Path) -> Io<Option<Content>> {
    let gone =
        |e: &std::io::Error| matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
    let link = match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => return Ok(None),
        Ok(m) => m.is_symlink(),
        Err(e) if gone(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let bytes = if link {
        Ok(fs::read_link(path)?.into_os_string().into_encoded_bytes())
    } else {
        fs::read(path)
    };
    match bytes {
        Ok(bytes) => Ok(Some(Content { link, bytes })),
        Err(e) if gone(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A file just moved aside. Unless it says what it did before, a program may still be writing it.
fn steady(path: &Path, was: &Option<Content>) -> Io<Option<Content>> {
    let mut now = content(path)?;
    for _ in 0..20 {
        if now.is_none() || now == *was {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        let next = content(path)?;
        let still = next == now && next.as_ref().is_some_and(|c| !c.bytes.is_empty());
        now = next;
        if still {
            break;
        }
    }
    Ok(now)
}

fn aside(disk: &Path, old: &Path) -> Io<()> {
    if disk.is_dir() {
        return Err(std::io::Error::other("a folder is in its place"));
    }
    if let Some(dir) = old.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::rename(disk, old)
}

/// The files in a folder and in those in it, relative to it.
fn files_in(dir: &Path) -> Io<Vec<String>> {
    let (mut out, mut dirs) = (vec![], vec![PathBuf::new()]);
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(dir.join(&d))? {
            let e = e?;
            let path = d.join(e.file_name());
            if e.file_type()?.is_dir() {
                dirs.push(path);
            } else {
                let parts: Vec<_> = path.iter().map(|p| p.to_string_lossy()).collect();
                out.push(parts.join("/"));
            }
        }
    }
    Ok(out)
}
