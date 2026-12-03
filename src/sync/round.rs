// One sync of a folder: what changed here committed, what is new on Overleaf fetched, the two
// merged without touching the files, the folder brought forward, and the result sent.
use super::git::{Git, HERE, HOST, Input, ONLINE, Out, say};
use super::merge::{Choice, Piece, build, merge};
use super::{Question, Round, State, What, files};
use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often a sync starts again because a file or Overleaf changed while it ran.
const TRIES: usize = 5;

/// git’s words when another git is at work.
const LOCKED: &str = ".lock': File exists";

/// Who commits when git has no name for the user. `.invalid` is nobody’s address.
const NAME: &str = "user.name=Realtime Tex Desktop";
const EMAIL: &str = "user.email=sync@realtime-tex-desktop.invalid";

/// Whether `root` is an Overleaf project that `sync` can keep in step.
pub fn is_project(git: &Git, root: &Path) -> bool {
    let ask = ["config", "--local", "--get", "remote.origin.url"];
    root.join(".git").is_dir()
        && git
            .run(root, &ask, Input::Nothing, HERE)
            .is_ok_and(|o| String::from_utf8_lossy(&o.out).contains(&format!("{HOST}/")))
}

/// The folder and Overleaf brought to the same. `answers` are the user’s choices for the clashes
/// seen so far, all of them until it comes back without any: those that still look the same are
/// settled with them, and the others are asked (again).
///
/// Best called before a project’s files are opened, also offline: after a crash of the whole
/// computer it first finishes the files git was writing.
pub fn sync(git: &Git, root: &Path, answers: &[(Question, Choice)]) -> Round {
    let mut round = Round {
        received: vec![],
        sent: false,
        state: State::Synced,
    };
    let done = Folder::open(git, root).and_then(|f| f.sync(answers, &mut round));
    if let Err(state) = done {
        round.state = state;
    }
    round
}

struct Folder<'a> {
    git: &'a Git,
    root: &'a Path,
    /// Our own folder in `.git`.
    ours: PathBuf,
    lock: File,
    /// Settings for commits.
    who: Vec<&'static str>,
    /// Overleaf’s branch.
    branch: String,
}

type Version = (String, String);

/// What git couldn’t merge: for each path the mode and id of the file in base, mine and theirs.
type Conflicts = BTreeMap<String, [Option<Version>; 3]>;

impl<'a> Folder<'a> {
    fn open(git: &'a Git, root: &'a Path) -> Result<Self, State> {
        if !is_project(git, root) {
            return Err(State::Failed(
                "This folder isn’t an Overleaf project".into(),
            ));
        }
        let ours = root.join(".git/realtime-tex");
        std::fs::create_dir_all(&ours).map_err(failed)?;
        let mut f = Self {
            git,
            root,
            lock: lock(&ours.join("lock"))?,
            ours,
            who: vec![],
            branch: String::new(),
        };
        f.clean_locks();
        f.mend()?;
        for (key, setting) in [("user.name", NAME), ("user.email", EMAIL)] {
            if f.run(&["config", "--get", key])?.code != 0 {
                f.who.extend(["-c", setting]);
            }
        }
        let remote = ["symbolic-ref", "--short", "refs/remotes/origin/HEAD"];
        if f.run(&remote)?.code != 0 {
            f.online(&["remote", "set-head", "origin", "--auto"])?;
        }
        let branch = f.ask(&remote)?;
        f.branch = branch.trim_start_matches("origin/").to_string();
        Ok(f)
    }

    fn sync(&self, answers: &[(Question, Choice)], round: &mut Round) -> Result<(), State> {
        self.check_unfinished()?;
        let theirs_ref = format!("refs/remotes/origin/{}", self.branch);
        let mut in_the_way = vec![];
        let mut fetch = true;
        let mut why = State::Synced;
        for n in 0..TRIES {
            if n > 0 {
                std::thread::sleep(Duration::from_millis(100 << n));
            }
            // a file that came and went, or the user’s own git at work: looked at again
            if let Err(e) = self.commit(&in_the_way) {
                why = e;
                continue;
            }
            self.git.step("committed");
            if fetch {
                let spec = format!("+refs/heads/{}:{theirs_ref}", self.branch);
                self.online(&["fetch", "--quiet", "--no-tags", "origin", &spec])?;
                fetch = false;
                self.git.step("fetched");
            }
            let mine = self.ask(&["rev-parse", "HEAD"])?;
            let theirs = self.ask(&["rev-parse", &theirs_ref])?;
            let count = format!("{mine}...{theirs}");
            let count = self.ask(&["rev-list", "--left-right", "--count", &count])?;
            let new = match count.split_once('\t') {
                Some((_, "0")) => mine.clone(),
                Some(("0", _)) => theirs.clone(),
                _ => self.combine(&mine, &theirs, answers)?,
            };
            self.git.step("merged");
            if new != mine {
                let names = ["ls-tree", "-r", "-z", "--name-only", &new];
                check_capitals(self.git, self.root, &names_of(self.run(&names)?)?)?;
                let names = ["diff", "--name-only", "--no-renames", "-z", &mine, &new];
                let changed = names_of(self.run(&names)?)?;
                if let Err(e) = self.forward(&mine, &new) {
                    in_the_way = self.untracked(&mine, &new)?;
                    why = e;
                    continue;
                }
                round.received.extend(changed);
                self.git.step("received");
            }
            if new != theirs && !self.push(&new)? {
                // a co-author was faster
                fetch = true;
                why = State::Later("Overleaf changed while sending".into());
                continue;
            }
            round.sent = new != theirs;
            return Ok(());
        }
        Err(match why {
            State::Failed(e) if e.contains(LOCKED) => {
                State::Later("Another git command is at work in this folder".into())
            }
            e => e,
        })
    }

    /// A merge or a branch the user has going in a terminal is theirs to finish.
    fn check_unfinished(&self) -> Result<(), State> {
        let going = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
        ];
        // files with conflict marks in them, also from a `git stash pop`
        let marked = !self.files(&["--unmerged"])?.is_empty();
        if marked
            || going
                .iter()
                .any(|f| self.root.join(".git").join(f).exists())
        {
            return Err(State::Failed(
                "A git merge or rebase isn’t finished in this folder. Finish or abort it in the terminal, then sync again".into(),
            ));
        }
        let here = self.run(&["symbolic-ref", "--short", "HEAD"])?;
        if text(&here) != self.branch {
            return Err(State::Failed(format!(
                "The folder isn’t on the branch Overleaf has. Run “git switch {}” in the terminal, then sync again",
                self.branch
            )));
        }
        Ok(())
    }

    /// What changed here committed. `more` are files git was told to leave out, but that are on
    /// Overleaf.
    fn commit(&self, more: &[String]) -> Result<(), State> {
        files::exclude(&self.root.join(".git")).map_err(failed)?;
        let tracked = self.files(&[])?;
        check_capitals(self.git, self.root, &tracked)?;
        let new = self.files(&["--others", "--exclude-standard"])?;
        let mut new = files::to_send(self.root, &new, &tracked);
        // a disk not there, or files moved away by hand: not something to do to a co-author
        let gone = self.files(&["--deleted"])?;
        if new.is_empty() && !tracked.is_empty() && gone.len() >= tracked.len() {
            return Err(State::Failed(
                "All files of this project are gone from the folder, so nothing was sent".into(),
            ));
        }
        self.write(&["add", "--update"])?;
        new.extend(more.iter().cloned());
        for some in new.chunks(100) {
            let mut args = vec!["add", "--force", "--"];
            args.extend(some.iter().map(String::as_str));
            self.write(&args)?;
        }
        if self.run(&["diff", "--cached", "--quiet"])?.code != 0 {
            let args = ["commit", "--quiet", "--no-verify", "-m", "Edits"];
            self.write(&[&self.who[..], &args].concat())?;
        }
        Ok(())
    }

    /// A commit with both sides’ changes, made without touching the files; or the questions that
    /// are open.
    fn combine(
        &self,
        mine: &str,
        theirs: &str,
        answers: &[(Question, Choice)],
    ) -> Result<String, State> {
        let (mut tree, mut conflicts) = self.merge_trees("merge.renames=true", mine, theirs)?;
        // For some renames git offers files of its own making, with conflict marks in them: then
        // a renamed file is one deleted and one new.
        let blobs = |commit: &str| -> Result<String, State> {
            self.ask(&["ls-tree", "-r", "--format=%(objectname)", commit])
        };
        if !conflicts.is_empty() {
            let (m, t) = (blobs(mine)?, blobs(theirs)?);
            let real = |v: &Option<Version>, all: &str| {
                v.as_ref().is_none_or(|(_, id)| all.contains(id.as_str()))
            };
            if !conflicts
                .values()
                .all(|[_, x, y]| real(x, &m) && real(y, &t))
            {
                (tree, conflicts) = self.merge_trees("merge.renames=false", mine, theirs)?;
            }
        }
        // every clash, with the pieces of its file
        let mut open = vec![];
        let mut asked = vec![];
        for (path, [base, mine, theirs]) in &conflicts {
            if base.is_none() && (mine.is_none() || theirs.is_none()) {
                // only there on one side, and in the tree already
                continue;
            }
            let pieces = match (mine, theirs) {
                _ if files::made(path) => None,
                (Some(m), Some(t)) if is_file(m) && is_file(t) => {
                    let base = base.as_ref().map(|b| self.blob(b)).transpose()?;
                    let both = [base.unwrap_or_default(), self.blob(m)?, self.blob(t)?];
                    merge_bytes(&both)
                }
                _ => None,
            };
            let questions: Vec<What> = match &pieces {
                _ if files::made(path) => vec![],
                Some(p) => p.iter().filter_map(clash).collect(),
                None => {
                    let get = |v: &Option<Version>| v.as_ref().map(|v| self.blob(v)).transpose();
                    let (mine, theirs) = (get(mine)?, get(theirs)?);
                    vec![What::File { mine, theirs }]
                }
            };
            let questions = questions.into_iter().map(|what| Question {
                path: path.clone(),
                what,
            });
            let first = asked.len();
            asked.extend(questions);
            open.push((path, pieces, first..asked.len()));
        }
        let choices: Vec<Option<Choice>> = (0..asked.len())
            .map(|i| answer(&asked, i, answers))
            .collect();
        if choices.iter().any(Option::is_none) {
            let left = asked.into_iter().zip(choices);
            let left = left.filter(|(_, c)| c.is_none()).map(|(q, _)| q);
            return Err(State::Clash(left.collect()));
        }
        // the merged tree with the settled files put in
        let choices: Vec<Choice> = choices.into_iter().flatten().collect();
        let mut settled: Vec<(String, Option<Version>)> = vec![];
        for (path, pieces, of) in open {
            let [base, mine, theirs] = &conflicts[path];
            let choices = &choices[of];
            let mode = |m: &Version, t: &Version| match base {
                Some(b) if b.0 == m.0 => t.0.clone(),
                _ => m.0.clone(),
            };
            if let (Some(p), Some(m), Some(t)) = (&pieces, mine, theirs) {
                let text = build(p, choices);
                let text = text.ok_or(State::Failed("The choices don’t fit".into()))?;
                let id = self.store(text.as_bytes())?;
                settled.push((path.clone(), Some((mode(m, t), id))));
                continue;
            }
            let keep = match (choices.first(), mine, theirs) {
                // not asked: LaTeX makes it anew
                (None | Some(Choice::Theirs), _, t) => t,
                (Some(Choice::Both), None, t) => t,
                (Some(Choice::Both), Some(_), Some(t)) => {
                    settled.push((self.second_name(&tree, path)?, Some(t.clone())));
                    mine
                }
                (Some(_), m, _) => m,
            };
            settled.push((path.clone(), keep.clone()));
        }
        let tree = self.put(&tree, &settled)?;
        let message = "Merge edits from Overleaf";
        let args = [
            "commit-tree",
            "-p",
            mine,
            "-p",
            theirs,
            "-m",
            message,
            &tree,
        ];
        self.ask(&[&self.who[..], &args].concat())
    }

    /// git’s merge of two commits: its tree, and what it couldn’t settle.
    fn merge_trees(
        &self,
        renames: &str,
        mine: &str,
        theirs: &str,
    ) -> Result<(String, Conflicts), State> {
        let args = [
            "merge-tree",
            "--write-tree",
            "--no-messages",
            "-z",
            mine,
            theirs,
        ];
        let o = self.run(&[&["-c", renames][..], &args].concat())?;
        // 1: there are conflicts
        if !(0..=1).contains(&o.code) {
            return Err(say(&o.err));
        }
        let mut fields = names(&o.out).into_iter();
        let tree = fields.next().unwrap_or_default();
        let mut conflicts = Conflicts::new();
        for f in fields {
            // mode, id, which side, then the path
            let Some((info, path)) = f.split_once('\t') else {
                continue;
            };
            if let [mode, id, side @ ("1" | "2" | "3")] = info.split(' ').collect::<Vec<_>>()[..] {
                let side = (side.as_bytes()[0] - b'1') as usize;
                conflicts.entry(path.to_string()).or_default()[side] =
                    Some((mode.to_string(), id.to_string()));
            }
        }
        Ok((tree, conflicts))
    }

    /// `tree` with files put in or taken out, through an index of its own.
    fn put(&self, tree: &str, files: &[(String, Option<Version>)]) -> Result<String, State> {
        if files.is_empty() {
            return Ok(tree.to_string());
        }
        let mut list = String::new();
        for (path, v) in files {
            list += &match v {
                Some((mode, id)) => format!("{mode} {id}\t{path}\0"),
                None => format!("0 {}\t{path}\0", "0".repeat(tree.len())),
            };
        }
        for old in ["index", "index.lock"] {
            let _ = std::fs::remove_file(self.ours.join(old));
        }
        let run = |args: &[&str], input| {
            let env = [("GIT_INDEX_FILE", Path::new(".git/realtime-tex/index"))];
            let o = self.git.run_with(self.root, args, input, HERE, &env)?;
            if o.code == 0 {
                Ok(text(&o))
            } else {
                Err(say(&o.err))
            }
        };
        run(&["read-tree", tree], Input::Nothing)?;
        let args = ["update-index", "-z", "--index-info"];
        run(&args, Input::Bytes(list.as_bytes()))?;
        run(&["write-tree"], Input::Nothing)
    }

    /// `figure.png` as `figure (Overleaf).png`, or with a number when that is there too.
    fn second_name(&self, tree: &str, path: &str) -> Result<String, State> {
        let have = names_of(self.run(&["ls-tree", "-r", "-z", "--name-only", tree])?)?;
        let dot = path
            .rfind('.')
            .filter(|d| *d > path.rfind('/').map_or(0, |s| s + 1));
        let (stem, end) = path.split_at(dot.unwrap_or(path.len()));
        let name = |n: usize| match n {
            1 => format!("{stem} (Overleaf){end}"),
            n => format!("{stem} (Overleaf {n}){end}"),
        };
        Ok((1..)
            .map(name)
            .find(|p| !have.contains(p))
            .unwrap_or_default())
    }

    /// The folder brought from commit `from` to `to`, by git, which refuses when a file it would
    /// write has changed or is in the way.
    fn forward(&self, from: &str, to: &str) -> Result<(), State> {
        let _writing = super::writing();
        std::fs::write(self.ours.join("forward"), format!("{from} {to}")).map_err(failed)?;
        let done = self.write(&[
            "merge",
            "--quiet",
            "--ff-only",
            "--no-autostash",
            "--no-overwrite-ignore",
            to,
        ]);
        // refused before it wrote anything: the files are the user’s
        let refused = matches!(&done, Err(State::Failed(e))
            if e.to_lowercase().contains("aborting") || e.contains(LOCKED));
        if refused {
            std::fs::remove_file(self.ours.join("forward")).map_err(failed)?;
        }
        self.mend()?;
        done
    }

    /// After a `forward` that was cut short: git writes the files one by one, and one it had only
    /// begun would look like text the user deleted. Those are finished, all others left alone.
    fn mend(&self) -> Result<(), State> {
        let note = self.ours.join("forward");
        let Ok(text) = std::fs::read_to_string(&note) else {
            return Ok(());
        };
        let start = std::fs::metadata(&note).and_then(|m| m.modified());
        // a file written later is the user’s
        let then = |file: &Path| {
            let time = std::fs::metadata(file).and_then(|m| m.modified());
            matches!((&start, time), (Ok(s), Ok(t)) if t <= *s + HERE)
        };
        if let Some((from, to)) = text.split_once(' ')
            && self.ask(&["rev-parse", "HEAD"])? == from
        {
            let args = [
                "diff",
                "--name-only",
                "--no-renames",
                "--diff-filter=AM",
                "-z",
                from,
                to,
            ];
            for path in names_of(self.run(&args)?)? {
                let file = self.root.join(&path);
                let get = |commit: &str| {
                    let name = format!("{commit}:{path}");
                    self.run(&["cat-file", "--filters", &name])
                        .map(|o| (o.code == 0).then_some(o.out))
                };
                let (old, Some(new)) = (get(from)?, get(to)?) else {
                    continue;
                };
                let begun = match std::fs::read(&file) {
                    Ok(now) => {
                        now.len() < new.len()
                            && new.starts_with(&now)
                            && old.as_ref() != Some(&now)
                            && then(&file)
                    }
                    // taken away to be written anew
                    Err(e) => e.kind() == std::io::ErrorKind::NotFound && old.is_some(),
                };
                if begun {
                    let part = self.ours.join("part");
                    std::fs::write(&part, new).map_err(failed)?;
                    if let Some(dir) = file.parent() {
                        std::fs::create_dir_all(dir).map_err(failed)?;
                    }
                    std::fs::rename(&part, &file).map_err(failed)?;
                }
            }
        }
        std::fs::remove_file(&note).map_err(failed)
    }

    /// Files new in `to` that are here already without git following them.
    fn untracked(&self, from: &str, to: &str) -> Result<Vec<String>, State> {
        let args = [
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=A",
            "-z",
            from,
            to,
        ];
        let mut new = names_of(self.run(&args)?)?;
        new.retain(|p| std::fs::symlink_metadata(self.root.join(p)).is_ok_and(|m| !m.is_dir()));
        Ok(new)
    }

    /// Commit `id` sent. False when Overleaf has something newer.
    fn push(&self, id: &str) -> Result<bool, State> {
        let spec = format!("{id}:refs/heads/{}", self.branch);
        let args = ["push", "--porcelain", "origin", &spec];
        let o = self.mark(ONLINE, || {
            self.git.run(self.root, &args, Input::Nothing, ONLINE)
        })?;
        if o.code == 0 {
            return Ok(true);
        }
        // git’s own words, and (not tested) Overleaf’s for the same
        let said = format!("{}\n{}", String::from_utf8_lossy(&o.out), o.err);
        let newer = [
            "[rejected]",
            "fetch first",
            "non-fast-forward",
            "out of date",
            "out-of-date",
            "cannot lock ref",
            "failed to update ref",
        ];
        if newer.iter().any(|w| said.contains(w)) {
            return Ok(false);
        }
        Err(say(&o.err))
    }

    fn blob(&self, v: &Version) -> Result<Vec<u8>, State> {
        let o = self.run(&["cat-file", "blob", &v.1])?;
        if o.code == 0 {
            Ok(o.out)
        } else {
            Err(say(&o.err))
        }
    }

    fn store(&self, bytes: &[u8]) -> Result<String, State> {
        let args = ["hash-object", "-w", "--stdin"];
        let o = self.git.run(self.root, &args, Input::Bytes(bytes), HERE)?;
        if o.code == 0 {
            Ok(text(&o))
        } else {
            Err(say(&o.err))
        }
    }

    fn files(&self, which: &[&str]) -> Result<Vec<String>, State> {
        names_of(self.run(&[&["ls-files", "-z"], which].concat())?)
    }

    fn run(&self, args: &[&str]) -> Result<Out, State> {
        self.git.run(self.root, args, Input::Nothing, HERE)
    }

    /// What git answers, which must work.
    fn ask(&self, args: &[&str]) -> Result<String, State> {
        let o = self.run(args)?;
        if o.code == 0 {
            Ok(text(&o))
        } else {
            Err(say(&o.err))
        }
    }

    /// A command that changes the folder or its git: no other sync starts before it ends.
    fn write(&self, args: &[&str]) -> Result<(), State> {
        let run = || self.git.run(self.root, args, Input::Lock(&self.lock), HERE);
        let o = self.mark(HERE, run)?;
        if o.code == 0 {
            Ok(())
        } else {
            Err(say(&o.err))
        }
    }

    fn online(&self, args: &[&str]) -> Result<(), State> {
        let o = self.mark(ONLINE, || {
            self.git.run(self.root, args, Input::Nothing, ONLINE)
        })?;
        if o.code == 0 {
            Ok(())
        } else {
            Err(say(&o.err))
        }
    }

    /// A git that takes locks, noted while it runs: it may be killed and leave them.
    fn mark(
        &self,
        limit: Duration,
        run: impl FnOnce() -> Result<Out, State>,
    ) -> Result<Out, State> {
        let note = self.ours.join("running");
        std::fs::write(&note, limit.as_secs().to_string()).map_err(failed)?;
        let o = run();
        match o {
            Ok(_) => drop(std::fs::remove_file(note)),
            Err(_) => self.clean_locks(),
        }
        o
    }

    /// The lock files of a git of ours that was killed, taken away: git would refuse to work for
    /// ever. Only those from the time it ran, so not one of the user’s own git.
    fn clean_locks(&self) {
        let note = self.ours.join("running");
        let Ok(limit) = std::fs::read_to_string(&note) else {
            return;
        };
        let start = std::fs::metadata(&note).and_then(|m| m.modified());
        if let (Ok(start), Ok(limit)) = (start, limit.parse()) {
            let mut dirs = vec![self.root.join(".git")];
            while let Some(dir) = dirs.pop() {
                for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = e.path();
                    if path.is_dir() && !path.ends_with("objects") {
                        dirs.push(path);
                    } else if path.extension().is_some_and(|x| x == "lock")
                        && let Ok(made) = e.metadata().and_then(|m| m.modified())
                        // some disks keep whole seconds only
                        && made + Duration::from_secs(2) >= start
                        && made <= start + Duration::from_secs(limit)
                    {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
        }
        let _ = std::fs::remove_file(note);
    }
}

fn failed(e: std::io::Error) -> State {
    State::Failed(e.to_string())
}

/// The folder’s lock, which the system gives free when the app ends, however it ends.
fn lock(path: &Path) -> Result<File, State> {
    let file = File::create(path).map_err(failed)?;
    for _ in 0..50 {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            Err(TryLockError::Error(e)) => return Err(failed(e)),
        }
    }
    Err(State::Later("Another window is syncing this folder".into()))
}

fn text(o: &Out) -> String {
    String::from_utf8_lossy(&o.out).trim().to_string()
}

/// The names in an answer asked for with `-z`.
pub(super) fn names(out: &[u8]) -> Vec<String> {
    let all = String::from_utf8_lossy(out);
    let names = all.split('\0').filter(|n| !n.is_empty());
    names.map(String::from).collect()
}

fn names_of(o: Out) -> Result<Vec<String>, State> {
    if o.code == 0 {
        Ok(names(&o.out))
    } else {
        Err(say(&o.err))
    }
}

/// On a disk that takes `A.png` and `a.png` for one file, two such files can’t both be here, and
/// a commit would send one in place of the other.
pub(super) fn check_capitals(git: &Git, root: &Path, paths: &[String]) -> Result<(), State> {
    let Some((a, b)) = files::same_but_capitals(paths) else {
        return Ok(());
    };
    let ask = ["config", "--type=bool", "--get", "core.ignorecase"];
    if text(&git.run(root, &ask, Input::Nothing, HERE)?) != "true" {
        return Ok(());
    }
    Err(State::Failed(format!(
        "“{a}” and “{b}” differ only in capitals, and this disk can’t hold both. Rename one of them, here or in Overleaf"
    )))
}

fn is_file(v: &Version) -> bool {
    v.0.starts_with("100")
}

/// The merge of three files, when all are text.
fn merge_bytes(all: &[Vec<u8>; 3]) -> Option<Vec<Piece>> {
    let text = |b: &'_ Vec<u8>| !b.contains(&0);
    if !all.iter().all(text) {
        return None;
    }
    let [base, mine, theirs] = all;
    Some(merge(
        std::str::from_utf8(base).ok()?,
        std::str::from_utf8(mine).ok()?,
        std::str::from_utf8(theirs).ok()?,
    ))
}

fn clash(p: &Piece) -> Option<What> {
    match p {
        Piece::Clash(c) => Some(What::Lines(c.clone())),
        Piece::Settled(_) => None,
    }
}

/// The user’s choice for question `i`. Questions that look all the same are answered in order, the
/// last answers counting; with one more of them than answers, it isn’t known which is new.
fn answer(asked: &[Question], i: usize, answers: &[(Question, Choice)]) -> Option<Choice> {
    let same = answers.iter().filter(|(q, _)| *q == asked[i]);
    let same: Vec<Choice> = same.map(|(_, c)| *c).collect();
    let before = asked[..i].iter().filter(|q| **q == asked[i]).count();
    let all = asked.iter().filter(|q| **q == asked[i]).count();
    same.get((same.len() + before).checked_sub(all)?).copied()
}
