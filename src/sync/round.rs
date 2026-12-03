// One sync of a folder: what changed here committed, what is new on Overleaf fetched, the two
// merged without touching the files, the folder brought forward, and the result sent.
use super::git::{self, Git, HERE, HOST, Input, ONLINE, Out, say};
use super::merge::{Choice, Piece, build, merge};
use super::receive::linked;
use super::{Question, Round, State, What, files};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{File, Metadata, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often a sync starts again because a file or Overleaf changed while it ran.
const TRIES: usize = 5;

/// How long a file must have been left alone before it is sent.
const MOMENT: Duration = Duration::from_millis(300);

/// How long one that suddenly lost most of its text waits: it may be half written.
const DOUBT: Duration = Duration::from_secs(10);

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
/// Best called before a project’s files are opened, also offline: after a crash it first
/// finishes the files it was writing.
pub fn sync(git: &Git, root: &Path, answers: &[(Question, Choice)]) -> Round {
    let mut round = Round {
        received: vec![],
        added: vec![],
        held: vec![],
        sent: false,
        state: State::Synced,
    };
    let done = Folder::open(git, root).and_then(|f| f.sync(answers, &mut round));
    if let Err(state) = done {
        round.state = state;
    }
    round.received.sort();
    round.received.dedup();
    round
}

pub(super) struct Folder<'a> {
    pub git: &'a Git,
    pub root: &'a Path,
    /// Our own folder in `.git`.
    pub ours: PathBuf,
    lock: File,
    /// Settings for commits.
    who: Vec<&'static str>,
    /// Overleaf’s branch.
    pub branch: String,
    /// The files here that LaTeX made and that aren’t sent.
    pub output: RefCell<HashSet<String>>,
}

/// A file in a commit: its mode and the id of its text.
pub(super) type Version = (String, String);

/// What git couldn’t merge: for each path the file in base, mine and theirs.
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
            output: RefCell::default(),
        };
        f.clean_locks();
        f.hide_token()?;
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
        let branch = format!("refs/heads/{}", self.branch);
        let theirs_ref = format!("refs/remotes/origin/{}", self.branch);
        let mut fetch = true;
        let mut why = State::Synced;
        for n in 0..TRIES {
            if n > 0 {
                std::thread::sleep(Duration::from_millis(100 << n));
                self.clean_locks();
            }
            self.check_branch()?;
            // a file that came and went, or the user’s own git at work: looked at again
            let mine = match self.finish().and_then(|received| {
                round.received.extend(received);
                self.commit(round)
            }) {
                Ok(id) => id,
                Err(e) => {
                    why = e;
                    continue;
                }
            };
            self.git.step("committed");
            if fetch {
                let spec = format!("+refs/heads/{}:{theirs_ref}", self.branch);
                self.online(&["fetch", "--quiet", "--no-tags", "origin", &spec])?;
                fetch = false;
                self.git.step("fetched");
            }
            let theirs = self.ask(&["rev-parse", &theirs_ref])?;
            let count = format!("{mine}...{theirs}");
            let count = self.ask(&["rev-list", "--left-right", "--count", &count])?;
            let new = match count.split_once('\t') {
                Some((_, "0")) => mine.clone(),
                Some(("0", _)) => theirs.clone(),
                _ => self.combine(&mine, &theirs, answers)?,
            };
            self.git.step("merged");
            // the user’s own git may have done something since
            self.check_branch()?;
            if self.ask(&["rev-parse", &branch])? != mine {
                why = State::Later("Something else was committed in this folder".into());
                continue;
            }
            if new != mine {
                let tree = self.tree(&new)?;
                check_capitals(self.git, self.root, tree.keys())?;
                let old = self.tree(&mine)?;
                if let Err(e) = self.forward(&mine, &new) {
                    why = e;
                    continue;
                }
                let added = tree.keys().filter(|p| !old.contains_key(*p));
                round.added.extend(added.cloned());
                let names = old
                    .keys()
                    .chain(tree.keys().filter(|p| !old.contains_key(*p)));
                let changed = names.filter(|p| old.get(*p) != tree.get(*p));
                round.received.extend(changed.cloned());
                self.git.step("received");
            }
            if new != theirs {
                self.check_branch()?;
                self.check_sent(&theirs, &new)?;
                if !self.push(&new)? {
                    // a co-author was faster
                    fetch = true;
                    why = State::Later("Overleaf changed while sending".into());
                    continue;
                }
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
    fn check_branch(&self) -> Result<(), State> {
        let going = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
        ];
        // files with conflict marks in them, also from a `git stash pop`
        let marked = !names_of(self.run(&["ls-files", "-z", "--unmerged"])?)?.is_empty();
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

    /// What changed here committed, from texts read once and looked at: git isn’t let read the
    /// files, which may change under it. The commit.
    fn commit(&self, round: &mut Round) -> Result<String, State> {
        files::exclude(&self.root.join(".git")).map_err(failed)?;
        let branch = format!("refs/heads/{}", self.branch);
        let head = self.ask(&["rev-parse", &branch])?;
        let tree = self.tree(&head)?;
        check_capitals(self.git, self.root, tree.keys())?;

        // what may have changed, and what is new
        let ls = |args: &[&str]| names_of(self.run(&[args, &["-z"]].concat())?);
        let changed = ls(&["diff-index", "--name-only", "--no-renames", &head])?;
        let mut listed = !changed.is_empty();
        let (mut changed, mut new): (Vec<_>, Vec<_>) =
            changed.into_iter().partition(|p| tree.contains_key(p));
        new.extend(ls(&["ls-files", "--others", "--exclude-standard"])?);
        let ignored = ["--others", "--ignored", "--exclude-standard", "--directory"];
        let ignored = ls(&[&["ls-files"], &ignored[..]].concat())?;
        let tracked: Vec<&String> = tree.keys().collect();
        let sorted = files::sort(self.root, &new, &ignored, &tracked);
        round.held = sorted.held;
        self.output.replace(sorted.output);
        changed.extend(sorted.send);

        let mut gone = vec![];
        let mut read = vec![];
        for p in changed {
            let old = tree.get(&p);
            let mode = old.map_or("100644", |v| &v.0);
            // a submodule: not ours
            if mode == "160000" {
                continue;
            }
            let above = Path::new(&p).ancestors().skip(1);
            let link = above.filter(|a| !a.as_os_str().is_empty()).find(|a| {
                std::fs::symlink_metadata(self.root.join(a)).is_ok_and(|m| m.is_symlink())
            });
            if let Some(a) = link {
                return Err(linked(&a.to_string_lossy()));
            }
            let file = self.root.join(&p);
            let meta = std::fs::symlink_metadata(&file)
                .ok()
                .filter(|m| !m.is_dir());
            let Some(meta) = meta else {
                gone.push(p);
                continue;
            };
            if meta.is_symlink() != (mode == "120000") {
                return Err(linked(&p));
            }
            if meta.is_symlink() {
                continue;
            }
            let bytes = std::fs::read(&file);
            let bytes = bytes.map_err(|e| State::Failed(format!("“{p}” can’t be read: {e}")))?;
            read.push((p, meta, bytes));
        }
        // a disk not there, or files moved away by hand: not something to do to a co-author
        if read.is_empty() && !gone.is_empty() && gone.len() == tree.len() {
            return Err(State::Failed(
                "All files of this project are gone from the folder, so nothing was sent".into(),
            ));
        }
        self.git.step("read");

        // left alone for a moment?
        let young = read.iter().map(|(_, m, _)| age(m)).min();
        let wait = if gone.is_empty() {
            young
        } else {
            Some(Duration::ZERO)
        };
        std::thread::sleep(MOMENT.saturating_sub(wait.unwrap_or(MOMENT)));
        let now = |p: &String| std::fs::symlink_metadata(self.root.join(p)).ok();
        let moved = read.iter().find(|(p, m, b)| {
            !now(p).is_some_and(|n| stamp(&n) == stamp(m) && n.len() == b.len() as u64)
        });
        let back = gone.iter().find(|p| now(p).is_some_and(|m| !m.is_dir()));
        if let Some(p) = moved.map(|m| &m.0).or(back) {
            return Err(State::Later(format!("“{p}” is being written")));
        }

        let mut settled: Vec<(String, Option<Version>)> = vec![];
        settled.extend(gone.into_iter().map(|p| (p, None)));
        for (p, meta, bytes) in &read {
            let old = tree.get(p);
            let name = format!("--path={p}");
            let id = self.store(&["hash-object", "-w", &name, "--stdin"], bytes)?;
            if old.is_some_and(|o| o.1 == id) {
                continue;
            }
            let before = old.map(|o| self.blob(o)).transpose()?.unwrap_or_default();
            let cut = bytes.is_empty() || (before.len() > 500 && bytes.len() * 2 < before.len());
            if cut && !before.is_empty() && age(meta) < DOUBT {
                return Err(State::Later(format!(
                    "“{p}” just lost most of its text. It is sent if it stays that way"
                )));
            }
            if marked(bytes) && !marked(&before) {
                return Err(marks(p));
            }
            let mode = old.map_or("100644", |o| &o.0).to_string();
            settled.push((p.clone(), Some((mode, id))));
        }
        let mut commit = head.clone();
        if !settled.is_empty() {
            let tree = self.put(&head, &settled)?;
            let args = ["commit-tree", "-p", &head, "-m", "Edits", &tree];
            commit = self.ask(&[&self.who[..], &args].concat())?;
            listed = true;
            self.check_branch()?;
            // only if nothing else was committed meanwhile
            self.write(&["update-ref", "-m", "sync", &branch, &commit, &head])?;
        }
        if listed {
            self.index(&commit)?;
        }
        Ok(commit)
    }

    /// What is about to be sent, also in commits the user made: no conflict marks, no passwords.
    fn check_sent(&self, theirs: &str, new: &str) -> Result<(), State> {
        let marked = |commit: &str| -> Result<HashSet<String>, State> {
            let what = ["-e", "^<<<<<<< ", "-e", "^>>>>>>> ", commit];
            let args = ["grep", "-I", "-l", "-z", "--all-match"];
            let o = self.run(&[args, what].concat())?;
            let all = names(&o.out).into_iter();
            let all = all.filter_map(|n| Some(n.split_once(':')?.1.to_string()));
            // 1: none
            if o.code > 1 {
                Err(say(&o.err))
            } else {
                Ok(all.collect())
            }
        };
        let now = marked(new)?;
        if !now.is_empty()
            && let Some(p) = now.difference(&marked(theirs)?).next()
        {
            return Err(marks(p));
        }
        let range = format!("{theirs}..{new}");
        let args = [
            "log",
            "--format=",
            "--name-only",
            "--diff-filter=A",
            "-z",
            &range,
        ];
        let added = names_of(self.run(&args)?)?;
        match added.iter().find(|p| files::private(p.trim())) {
            Some(p) => Err(State::Failed(format!(
                "“{}” is in a commit made here, and may hold a password. Take it out of the commit, then sync again",
                p.trim()
            ))),
            None => Ok(()),
        }
    }

    /// A commit with both sides’ changes, made without touching the files; or the questions that
    /// are open.
    fn combine(
        &self,
        mine: &str,
        theirs: &str,
        answers: &[(Question, Choice)],
    ) -> Result<String, State> {
        let (mut tree, mut conflicts) = self.merge_trees(mine, theirs)?;
        // For some renames git offers files of its own making, with conflict marks in them: then
        // a renamed file is one deleted and one new.
        if !conflicts.is_empty() {
            let (m, t) = (self.tree(mine)?, self.tree(theirs)?);
            let real = |v: &Option<Version>, all: &BTreeMap<String, Version>| {
                let known = |v: &Version| all.values().any(|a| a.1 == v.1);
                v.as_ref().is_none_or(known)
            };
            if !conflicts
                .values()
                .all(|[_, x, y]| real(x, &m) && real(y, &t))
            {
                (tree, conflicts) = self.merge_by_name(mine, theirs, &m, &t)?;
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
                // both renamed it: the new files are in the tree
                _ if mine.is_none() && theirs.is_none() => vec![],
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
                let id = self.store(&["hash-object", "-w", "--stdin"], text.as_bytes())?;
                settled.push((path.clone(), Some((mode(m, t), id))));
                continue;
            }
            let keep = match (choices.first(), mine, theirs) {
                // not asked: LaTeX makes it anew
                (None | Some(Choice::Theirs), _, t) => t,
                (Some(Choice::Both), None, t) => t,
                (Some(Choice::Both), Some(_), Some(t)) => {
                    let have = self.tree(&tree)?;
                    let name = (1..).map(|n| files::second_name(path, n));
                    let name = name.into_iter().find(|n| !have.contains_key(n));
                    settled.push((name.unwrap_or_default(), Some(t.clone())));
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
    fn merge_trees(&self, mine: &str, theirs: &str) -> Result<(String, Conflicts), State> {
        let args = [
            "merge-tree",
            "--write-tree",
            "--no-messages",
            "-z",
            mine,
            theirs,
        ];
        let o = self.run(&[&["-c", "merge.renames=true"][..], &args].concat())?;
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

    /// The same without looking for renames. Before 2.50 git has no way to ask for that: its
    /// `merge.renames=false` does nothing, and Macs come with such a git.
    fn merge_by_name(
        &self,
        mine: &str,
        theirs: &str,
        m: &BTreeMap<String, Version>,
        t: &BTreeMap<String, Version>,
    ) -> Result<(String, Conflicts), State> {
        let bases = self.ask(&["merge-base", "--all", mine, theirs])?;
        let mut bases = bases.lines();
        let mut base = self.tree(bases.next().unwrap_or_default())?;
        // where several don’t agree there is none: asked about, rather than taken from one side
        for other in bases {
            let other = self.tree(other)?;
            base.retain(|p, v| other.get(p) == Some(v));
        }
        let (mut settled, mut conflicts) = (vec![], Conflicts::new());
        let mut left = BTreeSet::new();
        let all: BTreeSet<&String> = base.keys().chain(m.keys()).chain(t.keys()).collect();
        for p in all {
            // read with letters missing, it can’t be written back
            if p.contains('\u{fffd}') {
                return Err(State::Failed(format!(
                    "The name of “{p}” isn’t in UTF-8. Rename it in Overleaf"
                )));
            }
            let [b, x, y] = [&base, m, t].map(|all| all.get(p));
            let now = if x == y || y == b {
                x
            } else if x == b {
                settled.push((p.clone(), y.cloned()));
                y
            } else {
                // a linked repository has no text to show
                if [x, y].into_iter().flatten().any(|v| v.0 == "160000") {
                    return Err(linked(p));
                }
                // as git does it: the tree has the file, whoever has it
                if x.is_none() {
                    settled.push((p.clone(), y.cloned()));
                }
                conflicts.insert(p.clone(), [b, x, y].map(|v| v.cloned()));
                x.or(y)
            };
            if now.is_some() {
                left.insert(p.as_str());
            }
        }
        // git would put one in place of the other
        let in_file = |p: &&&str| p.match_indices('/').any(|(i, _)| left.contains(&p[..i]));
        if let Some(p) = left.iter().find(in_file) {
            return Err(State::Failed(format!(
                "“{p}” is in a folder that is a file on the other side. Rename one of them, here or in Overleaf"
            )));
        }
        let tree = self.ask(&["rev-parse", &format!("{mine}^{{tree}}")])?;
        Ok((self.put(&tree, &settled)?, conflicts))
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
        self.with_index(&["read-tree", tree], Input::Nothing)?;
        let args = ["update-index", "-z", "--index-info"];
        self.with_index(&args, Input::Bytes(list.as_bytes()))?;
        self.with_index(&["write-tree"], Input::Nothing)
    }

    /// The files of a commit.
    pub(super) fn tree(&self, commit: &str) -> Result<BTreeMap<String, Version>, State> {
        let all = names_of(self.run(&["ls-tree", "-r", "-z", commit])?)?;
        let file = |l: &String| {
            let (info, path) = l.split_once('\t')?;
            let mut info = info.split(' ');
            let version = (info.next()?.to_string(), info.nth(1)?.to_string());
            Some((path.to_string(), version))
        };
        Ok(all.iter().filter_map(file).collect())
    }

    /// Commit `id` sent. False when Overleaf has something newer.
    fn push(&self, id: &str) -> Result<bool, State> {
        let spec = format!("{id}:refs/heads/{}", self.branch);
        let args = ["push", "--porcelain", "origin", &spec];
        let o = self.git.run(self.root, &args, Input::Nothing, ONLINE)?;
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

    fn store(&self, args: &[&str], bytes: &[u8]) -> Result<String, State> {
        answered(self.git.run(self.root, args, Input::Bytes(bytes), HERE)?)
    }

    pub(super) fn run(&self, args: &[&str]) -> Result<Out, State> {
        self.git.run(self.root, args, Input::Nothing, HERE)
    }

    /// What git answers, which must work.
    pub(super) fn ask(&self, args: &[&str]) -> Result<String, State> {
        answered(self.run(args)?)
    }

    /// A command that changes the folder’s git: no other sync starts before it ends.
    pub(super) fn write(&self, args: &[&str]) -> Result<(), State> {
        let lock = Input::Lock(&self.lock);
        answered(self.git.run(self.root, args, lock, HERE)?).map(|_| ())
    }

    fn online(&self, args: &[&str]) -> Result<(), State> {
        answered(self.git.run(self.root, args, Input::Nothing, ONLINE)?).map(|_| ())
    }

    /// The lock files a git left that was killed, taken away: the next would refuse to work for
    /// ever. Never while a git is at work in this folder, and not a new one: other programs take
    /// the same locks for a moment.
    fn clean_locks(&self) {
        let found = || {
            let (mut out, mut dirs) = (vec![], vec![self.root.join(".git")]);
            while let Some(dir) = dirs.pop() {
                for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = e.path();
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        if !path.ends_with("objects") {
                            dirs.push(path);
                        }
                    } else if path.extension().is_some_and(|x| x == "lock")
                        && let Ok(m) = e.metadata()
                    {
                        out.push((path, stamp(&m)));
                    }
                }
            }
            out
        };
        let before = found();
        if before.is_empty() || git::at_work(self.root) {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
        let now = found();
        if !git::at_work(self.root) {
            for (path, _) in before.iter().filter(|l| now.contains(l)) {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    /// A token in the folder’s own link would show in the list of running programs: it is kept
    /// where tokens are, and the link is left without it.
    fn hide_token(&self) -> Result<(), State> {
        for key in ["remote.origin.url", "remote.origin.pushurl"] {
            let url = text(&self.run(&["config", "--local", "--get", key])?);
            let Some((scheme, rest)) = url.split_once("://") else {
                continue;
            };
            let (place, path) = rest.split_once('/').unwrap_or((rest, ""));
            let Some((user, host)) = place.rsplit_once('@') else {
                continue;
            };
            let token = match user.split_once(':') {
                Some((_, token)) => token,
                None if user.starts_with("olp_") => user,
                None => continue,
            };
            if !token.is_empty() {
                self.git
                    .take_token(scheme, host, token)
                    .map_err(State::Failed)?;
            }
            let url = format!("{scheme}://git@{host}/{path}");
            self.write(&["config", "--local", "--replace-all", key, &url])?;
        }
        Ok(())
    }
}

pub(super) fn failed(e: std::io::Error) -> State {
    State::Failed(e.to_string())
}

fn answered(o: Out) -> Result<String, State> {
    if o.code == 0 {
        Ok(text(&o))
    } else {
        Err(say(&o.err))
    }
}

/// What changes when a file is written.
fn stamp(m: &Metadata) -> (Option<std::time::SystemTime>, u64) {
    (m.modified().ok(), m.len())
}

/// How long ago a file was written.
fn age(m: &Metadata) -> Duration {
    let age = m.modified().ok().and_then(|t| t.elapsed().ok());
    age.unwrap_or_default()
}

/// Whether a text has git’s conflict marks in it.
fn marked(text: &[u8]) -> bool {
    let has = |mark: &[u8]| text.split(|b| *b == b'\n').any(|l| l.starts_with(mark));
    has(b"<<<<<<< ") && has(b">>>>>>> ")
}

fn marks(path: &str) -> State {
    State::Failed(format!(
        "“{path}” has git’s conflict marks in it (“<<<<<<<”). Choose the text to keep, then sync again"
    ))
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
pub(super) fn check_capitals<'p>(
    git: &Git,
    root: &Path,
    paths: impl Iterator<Item = &'p String>,
) -> Result<(), State> {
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
