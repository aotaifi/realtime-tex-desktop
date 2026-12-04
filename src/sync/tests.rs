// The sync against a repository on this disk that plays Overleaf, with a second clone for the
// co-author. No network: git is told never to use https.
use super::git::Git;
use super::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

const ID: &str = "0123456789abcdef01234567";
const PAPER: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";

struct Desk {
    dir: PathBuf,
    git: Git,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Desk {
    /// Overleaf’s repository, the co-author’s clone and nothing of ours yet.
    fn empty() -> Self {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sync-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let d = Self::at(dir);
        d.overleaf_at(&d.dir.join("overleaf.git").display().to_string());
        d.raw(
            &d.dir,
            &["init", "-q", "--bare", "-b", "master", "overleaf.git"],
        );
        d.raw(&d.dir, &["clone", "-q", "overleaf.git", "theirs"]);
        d
    }

    fn at(dir: PathBuf) -> Self {
        let mut git = Git::find().unwrap();
        git.helper = format!("store --file={}", dir.join("tokens").display());
        for (k, v) in [
            ("GIT_CONFIG_GLOBAL", dir.join("config")),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("HOME", dir.clone()),
        ] {
            git.env.push((k.into(), v.display().to_string()));
        }
        Self { dir, git }
    }

    /// Both have a clone with a paper in it.
    fn new() -> Self {
        let d = Self::empty();
        d.they_write("main.tex", PAPER);
        d.they_send();
        clone(
            &d.git,
            &format!("https://www.overleaf.com/project/{ID}"),
            &d.mine(),
        )
        .unwrap();
        d
    }

    fn overleaf_at(&self, url: &str) {
        let config = format!(
            "[protocol \"https\"]\nallow = never\n[url \"{url}\"]\ninsteadOf = https://git@git.overleaf.com/{ID}\n"
        );
        std::fs::write(self.dir.join("config"), config).unwrap();
    }

    fn mine(&self) -> PathBuf {
        self.dir.join("mine")
    }

    fn raw(&self, dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .args(args)
            .current_dir(dir)
            .envs(self.git.env.iter().map(|(k, v)| (k, v)))
            .env("GIT_AUTHOR_NAME", "Co-author")
            .env("GIT_AUTHOR_EMAIL", "co@author.invalid")
            .env("GIT_COMMITTER_NAME", "Co-author")
            .env("GIT_COMMITTER_EMAIL", "co@author.invalid")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned();
        assert!(o.status.success(), "git {args:?}: {out}");
        out
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let file = self.mine().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.mine().join(name)).unwrap()
    }

    fn they_write(&self, name: &str, text: impl AsRef<[u8]>) {
        let file = self.dir.join("theirs").join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn they_send(&self) {
        let theirs = self.dir.join("theirs");
        self.raw(&theirs, &["add", "-A"]);
        self.raw(&theirs, &["commit", "-qm", "theirs"]);
        self.raw(&theirs, &["push", "-q", "origin", "HEAD:master"]);
    }

    /// The co-author’s clone brought to what Overleaf has.
    fn they_look(&self) {
        self.raw(
            &self.dir.join("theirs"),
            &["pull", "-q", "--ff-only", "origin", "master"],
        );
    }

    fn on_overleaf(&self, name: &str) -> String {
        self.raw(
            &self.dir.join("overleaf.git"),
            &["show", &format!("master:{name}")],
        )
    }

    fn files_on_overleaf(&self) -> Vec<String> {
        let args = [
            "-c",
            "core.quotePath=false",
            "ls-tree",
            "-r",
            "--name-only",
            "master",
        ];
        let all = self.raw(&self.dir.join("overleaf.git"), &args);
        all.lines().map(String::from).collect()
    }

    fn sync(&self, answers: &[(Question, Choice)]) -> Round {
        sync(&self.git, &self.mine(), answers)
    }

    /// A sync that must end with both having the same.
    fn synced(&self, answers: &[(Question, Choice)]) -> Round {
        let r = self.sync(answers);
        assert_eq!(r.state, State::Synced);
        let ours = self.raw(&self.mine(), &["rev-parse", "HEAD"]);
        assert_eq!(
            ours,
            self.raw(&self.dir.join("overleaf.git"), &["rev-parse", "master"])
        );
        r
    }

    fn asked(&self, answers: &[(Question, Choice)]) -> Vec<Question> {
        match self.sync(answers).state {
            State::Clash(q) => q,
            s => panic!("{s:?}"),
        }
    }
}

/// `f` done once, at the step called `name`.
fn once(
    name: &'static str,
    f: impl FnOnce() + Send + 'static,
) -> Option<Box<dyn Fn(&str) + Send + Sync>> {
    let f = Mutex::new(Some(f));
    Some(Box::new(move |step| {
        if step == name
            && let Some(f) = f.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            f()
        }
    }))
}

#[test]
fn different_lines() {
    let d = Desk::new();
    let r = d.synced(&[]);
    assert!(r.received.is_empty() && !r.sent);
    d.write("main.tex", PAPER.replace("two", "two mine"));
    let r = d.synced(&[]);
    assert!(r.received.is_empty() && r.sent);
    d.they_write("main.tex", PAPER.replace("seven", "seven theirs"));
    let theirs = d.dir.join("theirs");
    d.raw(&theirs, &["add", "-A"]);
    d.raw(&theirs, &["commit", "-qm", "x"]);
    d.raw(
        &theirs,
        &["pull", "-q", "--no-rebase", "--no-edit", "origin", "master"],
    );
    d.raw(&theirs, &["push", "-q", "origin", "HEAD:master"]);
    d.write(
        "main.tex",
        PAPER
            .replace("two", "two mine")
            .replace("four", "four mine"),
    );
    let r = d.synced(&[]);
    assert_eq!((r.received, r.sent), (vec!["main.tex".to_string()], true));
    let all = PAPER
        .replace("two", "two mine")
        .replace("seven", "seven theirs")
        .replace("four", "four mine");
    assert_eq!(d.read("main.tex"), all);
    assert_eq!(d.on_overleaf("main.tex"), all);
}

#[test]
fn same_lines_and_each_choice() {
    for (choice, want) in [
        (Choice::Mine, "four mine\n"),
        (Choice::Theirs, "four theirs\n"),
        (Choice::Both, "four mine\nfour theirs\n"),
    ] {
        let d = Desk::new();
        d.write("main.tex", PAPER.replace("four", "four mine"));
        d.they_write(
            "main.tex",
            PAPER.replace("four", "four theirs").replace("eight", "8"),
        );
        d.they_send();
        let q = d.asked(&[]);
        let What::Lines(c) = &q[0].what else { panic!() };
        assert_eq!((q.len(), &*q[0].path, c.line), (1, "main.tex", 3));
        assert_eq!(
            (&*c.base, &*c.mine, &*c.theirs),
            ("four\n", "four mine\n", "four theirs\n")
        );
        // nothing touched, nothing sent, nothing half done
        assert_eq!(d.read("main.tex"), PAPER.replace("four", "four mine"));
        assert!(!d.on_overleaf("main.tex").contains("mine"));
        assert_eq!(d.raw(&d.mine(), &["status", "--porcelain"]), "");
        d.synced(&[(q[0].clone(), choice)]);
        let all = PAPER.replace("four\n", want).replace("eight", "8");
        assert_eq!(d.read("main.tex"), all);
        assert_eq!(d.on_overleaf("main.tex"), all);
    }
}

/// An answer counts only for the clash it was given for.
#[test]
fn a_changed_clash_is_asked_again() {
    let d = Desk::new();
    d.write(
        "main.tex",
        PAPER.replace("two", "two mine").replace("six", "six mine"),
    );
    d.they_write(
        "main.tex",
        PAPER
            .replace("two", "two theirs")
            .replace("six", "six theirs"),
    );
    d.they_send();
    let q = d.asked(&[]);
    assert_eq!(q.len(), 2);
    let mut answers: Vec<_> = q.into_iter().map(|q| (q, Choice::Mine)).collect();
    // another line above: the same clash. Another word in the second: not the same
    d.they_write(
        "main.tex",
        format!(
            "zero\n{}",
            PAPER
                .replace("two", "two theirs")
                .replace("six", "six newer")
        ),
    );
    d.they_send();
    let q = d.asked(&answers);
    let What::Lines(c) = &q[0].what else { panic!() };
    assert_eq!((q.len(), &*c.theirs), (1, "six newer\n"));
    answers.push((q[0].clone(), Choice::Theirs));
    d.synced(&answers);
    assert_eq!(
        d.read("main.tex"),
        format!(
            "zero\n{}",
            PAPER.replace("two", "two mine").replace("six", "six newer")
        )
    );
}

#[test]
fn deleted_paragraph_against_an_edit_in_it() {
    let d = Desk::new();
    d.write("main.tex", PAPER.replace("three\nfour\nfive\n", ""));
    d.they_write("main.tex", PAPER.replace("four", "four with a new thought"));
    d.they_send();
    let q = d.asked(&[]);
    let What::Lines(c) = &q[0].what else { panic!() };
    assert!(c.mine.is_empty() && c.theirs.contains("new thought"));
    d.synced(&[(q[0].clone(), Choice::Theirs)]);
    assert!(
        d.read("main.tex")
            .contains("three\nfour with a new thought\nfive\n")
    );
}

#[test]
fn renamed_file_against_an_edit_in_it() {
    let d = Desk::new();
    std::fs::rename(d.mine().join("main.tex"), d.mine().join("paper.tex")).unwrap();
    d.they_write("main.tex", PAPER.replace("four", "four theirs"));
    d.they_send();
    d.synced(&[]);
    assert_eq!(d.read("paper.tex"), PAPER.replace("four", "four theirs"));
    assert_eq!(d.files_on_overleaf(), ["paper.tex"]);
    // the other way round, with a clash in it
    d.they_look();
    d.raw(&d.dir.join("theirs"), &["mv", "paper.tex", "new.tex"]);
    d.they_write(
        "new.tex",
        PAPER
            .replace("four", "four theirs")
            .replace("six", "six theirs"),
    );
    d.they_send();
    d.write(
        "paper.tex",
        PAPER
            .replace("four", "four theirs")
            .replace("six", "six mine"),
    );
    let q = d.asked(&[]);
    assert_eq!((q.len(), &*q[0].path), (1, "new.tex"));
    d.synced(&[(q[0].clone(), Choice::Both)]);
    assert!(d.read("new.tex").contains("six mine\nsix theirs\n"));
    assert!(!d.mine().join("paper.tex").exists());
}

/// Renamed differently on both sides, with edits to the same line: each file keeps its own words.
#[test]
fn renamed_on_both_sides() {
    let d = Desk::new();
    std::fs::remove_file(d.mine().join("main.tex")).unwrap();
    d.write("a.tex", PAPER.replace("four", "four mine"));
    d.raw(&d.dir.join("theirs"), &["mv", "main.tex", "b.tex"]);
    d.they_write("b.tex", PAPER.replace("four", "four theirs"));
    d.they_send();
    d.synced(&[]);
    assert_eq!(d.read("a.tex"), PAPER.replace("four", "four mine"));
    assert_eq!(d.read("b.tex"), PAPER.replace("four", "four theirs"));
}

/// The same, where one side’s new name is a folder on the other.
#[test]
fn renamed_to_a_file_and_a_folder() {
    let d = Desk::new();
    std::fs::remove_file(d.mine().join("main.tex")).unwrap();
    d.write("a", PAPER.replace("four", "four mine"));
    d.write("a.tex", PAPER.replace("four", "four mine"));
    d.synced(&[]);
    d.they_look();
    std::fs::remove_file(d.mine().join("a.tex")).unwrap();
    d.write("b.tex/c.tex", PAPER.replace("four", "four mine again"));
    d.raw(&d.dir.join("theirs"), &["mv", "a.tex", "b.tex"]);
    d.they_write("b.tex", PAPER.replace("four", "four theirs"));
    d.they_send();
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("b.tex/c.tex")));
    std::fs::rename(d.mine().join("b.tex"), d.mine().join("b")).unwrap();
    d.synced(&[]);
    assert!(d.on_overleaf("b/c.tex").contains("four mine again"));
    assert!(d.read("b.tex").contains("four theirs"));
}

#[test]
fn renamed_on_both_sides_and_not_edited() {
    let d = Desk::new();
    std::fs::rename(d.mine().join("main.tex"), d.mine().join("a.tex")).unwrap();
    d.raw(&d.dir.join("theirs"), &["mv", "main.tex", "b.tex"]);
    d.they_send();
    d.synced(&[]);
    assert_eq!(d.files_on_overleaf(), ["a.tex", "b.tex"]);
}

/// `main.tex` renamed and edited on both sides, and more beside it.
fn rename_both(d: &Desk) {
    std::fs::remove_file(d.mine().join("main.tex")).unwrap();
    d.write("a.tex", PAPER.replace("four", "four mine"));
    d.raw(&d.dir.join("theirs"), &["mv", "main.tex", "b.tex"]);
    d.they_write("b.tex", PAPER.replace("four", "four theirs"));
}

#[test]
fn renamed_beside_a_second_copy() {
    let d = Desk::new();
    d.they_write("fig.png", b"\0old");
    d.they_write("fig (Overleaf).png", b"\0old second");
    d.they_send();
    d.synced(&[]);
    rename_both(&d);
    d.write("fig.png", b"\0mine");
    std::fs::remove_file(d.mine().join("fig (Overleaf).png")).unwrap();
    d.they_write("fig.png", b"\0theirs");
    d.they_write("fig (Overleaf).png", b"\0second, new");
    d.they_send();
    let q = d.asked(&[]);
    d.synced(&q.into_iter().map(|q| (q, Choice::Both)).collect::<Vec<_>>());
    let all = d.files_on_overleaf();
    let texts: Vec<_> = all.iter().map(|f| d.on_overleaf(f)).collect();
    for t in ["\0mine", "\0theirs", "\0second, new"] {
        assert!(texts.iter().any(|x| x == t), "{t:?} is lost: {all:?}");
    }
}

/// A Mac’s disk has no such names.
#[cfg(target_os = "linux")]
#[test]
fn renamed_beside_names_not_in_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let d = Desk::new();
    rename_both(&d);
    for n in [b"caf\xe9.tex", b"caf\xe8.tex"] {
        let name = std::ffi::OsStr::from_bytes(n);
        std::fs::write(d.dir.join("theirs").join(name), "words\n").unwrap();
    }
    d.they_send();
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("UTF-8")));
    assert_eq!(d.files_on_overleaf().len(), 3);
}

#[test]
fn renamed_beside_a_repository_against_a_file() {
    let d = Desk::new();
    rename_both(&d);
    d.write("sub.tex", "my words\n");
    let theirs = d.dir.join("theirs");
    d.raw(&theirs, &["add", "-A"]);
    let info = format!("160000,{},sub.tex", "1".repeat(40));
    d.raw(&theirs, &["update-index", "--add", "--cacheinfo", &info]);
    d.raw(&theirs, &["commit", "-qm", "theirs"]);
    d.raw(&theirs, &["push", "-q", "origin", "HEAD:master"]);
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("sub.tex")));
    assert_eq!(d.read("sub.tex"), "my words\n");
}

#[test]
fn whole_files() {
    for choice in [Choice::Mine, Choice::Theirs, Choice::Both] {
        let d = Desk::new();
        d.they_write("figs/a b.png", b"\0old");
        d.they_write("notes.tex", "notes\n");
        d.they_write("gone.tex", "words\n");
        d.they_send();
        d.synced(&[]);
        d.write("figs/a b.png", b"\0mine");
        std::fs::remove_file(d.mine().join("notes.tex")).unwrap();
        d.write("gone.tex", "words of mine\n");
        d.they_write("figs/a b.png", b"\0theirs");
        d.they_write("notes.tex", "notes theirs\n");
        std::fs::remove_file(d.dir.join("theirs/gone.tex")).unwrap();
        d.they_send();
        let q = d.asked(&[]);
        let file = |mine: Option<&[u8]>, theirs: Option<&[u8]>| What::File {
            mine: mine.map(Vec::from),
            theirs: theirs.map(Vec::from),
        };
        assert_eq!(q[0].what, file(Some(b"\0mine"), Some(b"\0theirs")));
        assert_eq!(q[1].what, file(Some(b"words of mine\n"), None));
        assert_eq!(q[2].what, file(None, Some(b"notes theirs\n")));
        d.synced(&q.into_iter().map(|q| (q, choice)).collect::<Vec<_>>());
        let have = d.files_on_overleaf();
        let want: &[&str] = match choice {
            Choice::Mine => &["figs/a b.png", "gone.tex", "main.tex"],
            Choice::Theirs => &["figs/a b.png", "main.tex", "notes.tex"],
            Choice::Both => &[
                "figs/a b (Overleaf).png",
                "figs/a b.png",
                "gone.tex",
                "main.tex",
                "notes.tex",
            ],
        };
        assert_eq!(have, want);
        let png = d.read("figs/a b.png");
        assert_eq!(
            png,
            if choice == Choice::Theirs {
                "\0theirs"
            } else {
                "\0mine"
            }
        );
    }
}

#[test]
fn offline_and_back() {
    let d = Desk::new();
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    d.overleaf_at(&format!("http://git@{closed}/x"));
    d.write("main.tex", PAPER.replace("two", "two mine"));
    assert_eq!(d.sync(&[]).state, State::Offline);
    // a name that doesn’t resolve (too long to be looked up anywhere)
    d.overleaf_at(&format!("http://git@{}/x", "a".repeat(70)));
    d.write("main.tex", PAPER.replace("two", "two mine again"));
    assert_eq!(d.sync(&[]).state, State::Offline);
    d.they_write("main.tex", PAPER.replace("six", "six theirs"));
    d.they_send();
    d.overleaf_at(&d.dir.join("overleaf.git").display().to_string());
    d.synced(&[]);
    assert_eq!(
        d.read("main.tex"),
        PAPER
            .replace("two", "two mine again")
            .replace("six", "six theirs")
    );
}

/// A server that gives every request the same answer; its address.
fn server(answer: &'static str) -> String {
    use std::io::{BufRead, BufReader, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://git@{}/x", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let lines = BufReader::new(&s).lines().map_while(Result::ok);
            let _ = lines.take_while(|l| !l.is_empty()).count();
            let end = "Content-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = write!(&s, "HTTP/1.1 {answer}\r\n{end}");
        }
    });
    url
}

/// What a server’s refusals become, with git’s real words for them.
#[test]
fn refusals() {
    let mut d = Desk::new();
    let ask = |d: &Desk, answer| {
        d.overleaf_at(&server(answer));
        d.sync(&[]).state
    };
    let login = "401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"";
    assert_eq!(ask(&d, "429 Too Many Requests"), State::TooManyRequests);
    assert_eq!(ask(&d, login), State::NoToken);
    assert!(matches!(ask(&d, "403 Forbidden"), State::TokenRefused(_)));
    assert!(matches!(ask(&d, "500 Oops"), State::Later(_)));
    assert!(matches!(ask(&d, "503 Busy"), State::Later(_)));
    let git = "200 OK\r\nContent-Type: application/x-git-upload-pack-advertisement";
    let cut = format!("{git}\r\nContent-Length: 9000\r\n\r\n001e# service=git-upload-pack\n0000");
    assert_eq!(ask(&d, cut.leak()), State::Offline);
    let page = "200 OK\r\nContent-Type: text/html\r\nContent-Length: 5\r\n\r\nlogin";
    assert_eq!(ask(&d, page), State::Offline);
    // with a token, which the server doesn’t take
    let helper = "[ \"$1\" = get ] && echo username=git && echo password=SECRET\n:\n";
    d.write("../helper", helper);
    d.git.helper = format!("!sh {}", d.dir.join("helper").display());
    let State::TokenRefused(why) = ask(&d, login) else {
        panic!()
    };
    assert!(!why.contains("SECRET"), "{why}");
}

#[test]
fn token() {
    let d = Desk::empty();
    assert!(d.git.store_token("two words").is_err());
    d.git.store_token(" SECRET\n").unwrap();
    d.git.store_token("NEWER").unwrap();
    let kept = std::fs::read_to_string(d.dir.join("tokens")).unwrap();
    assert_eq!(kept, "https://git:NEWER@git.overleaf.com\n");
    d.git.forget_token();
    assert_eq!(std::fs::read_to_string(d.dir.join("tokens")).unwrap(), "");
}

#[test]
fn co_author_faster_than_our_push() {
    let mut d = Desk::new();
    d.write("main.tex", PAPER.replace("two", "two mine"));
    d.they_write("main.tex", PAPER.replace("six", "six theirs"));
    let (theirs, env) = (d.dir.join("theirs"), d.git.env.clone());
    d.git.at_step = once("merged", move || {
        let all = "git -c user.name=x -c user.email=x@x.invalid commit -qam x && git push -q origin HEAD:master";
        let s = Command::new("sh")
            .args(["-c", all])
            .current_dir(theirs)
            .envs(env)
            .status();
        assert!(s.unwrap().success());
    });
    let r = d.synced(&[]);
    assert_eq!((r.received.len(), r.sent), (1, true));
    assert_eq!(
        d.on_overleaf("main.tex"),
        PAPER
            .replace("two", "two mine")
            .replace("six", "six theirs")
    );
}

#[test]
fn file_changed_on_disk_during_the_sync() {
    let mut d = Desk::new();
    d.they_write("main.tex", PAPER.replace("six", "six theirs"));
    d.they_write("new.tex", "theirs\n");
    d.they_send();
    let mine = d.mine();
    d.git.at_step = once("merged", move || {
        std::fs::write(mine.join("main.tex"), PAPER.replace("two", "two mine")).unwrap();
        std::fs::write(mine.join("new.tex"), "theirs\n").unwrap();
    });
    d.synced(&[]);
    assert_eq!(
        d.read("main.tex"),
        PAPER
            .replace("two", "two mine")
            .replace("six", "six theirs")
    );
}

/// The end of a file taken away during the sync looks like a file git had only begun to write.
#[test]
fn file_cut_short_by_the_user_during_the_sync() {
    let mut d = Desk::new();
    d.they_write("main.tex", format!("{PAPER}nine\n"));
    d.they_send();
    let file = d.mine().join("main.tex");
    d.git.at_step = once("merged", move || {
        std::fs::write(file, "one\ntwo\n").unwrap()
    });
    assert!(matches!(d.sync(&[]).state, State::Clash(_)));
    assert_eq!(d.read("main.tex"), "one\ntwo\n");
}

/// The sync ended at each of its steps: the next one carries on, with all the words.
#[test]
fn killed_between_steps() {
    for step in ["committed", "fetched", "merged", "written", "received"] {
        let mut d = Desk::new();
        d.write("main.tex", PAPER.replace("two", "two mine"));
        d.they_write("main.tex", PAPER.replace("six", "six theirs"));
        d.they_send();
        d.git.at_step = once(step, || std::panic::resume_unwind(Box::new(())));
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.sync(&[])));
        assert!(killed.is_err());
        d.write("main.tex", d.read("main.tex").replace("four", "four more"));
        d.synced(&[]);
        let all = PAPER
            .replace("two", "two mine")
            .replace("six", "six theirs");
        assert_eq!(d.on_overleaf("main.tex"), all.replace("four", "four more"));
    }
}

/// A sync killed while it wrote the files: one is there, one is taken away, one not begun.
#[test]
fn killed_while_writing_files() {
    let d = Desk::new();
    for f in ["a.tex", "b.tex", "c.tex"] {
        d.they_write(f, PAPER);
    }
    d.they_send();
    d.synced(&[]);
    let new = PAPER.replace("six", "six theirs");
    for f in ["a.tex", "b.tex", "c.tex", "d.tex"] {
        d.they_write(f, &new);
    }
    d.they_send();
    let from = d.raw(&d.mine(), &["rev-parse", "HEAD"]);
    d.raw(&d.mine(), &["fetch", "-q"]);
    let to = d.raw(&d.mine(), &["rev-parse", "origin/master"]);
    let note = format!("{} {}", from.trim(), to.trim());
    d.write(".git/realtime-tex/forward", note);
    d.write("a.tex", &new);
    d.write(".git/realtime-tex/old/b.tex", PAPER);
    std::fs::remove_file(d.mine().join("b.tex")).unwrap();
    // meanwhile the co-author takes it back: not to be taken for an edit of ours
    for f in ["a.tex", "b.tex", "c.tex"] {
        d.they_write(f, PAPER);
    }
    d.they_send();
    d.write("c.tex", PAPER.replace("one", "one mine"));
    d.synced(&[]);
    assert_eq!(d.on_overleaf("a.tex"), PAPER);
    assert_eq!(d.on_overleaf("b.tex"), PAPER);
    assert_eq!(d.on_overleaf("c.tex"), PAPER.replace("one", "one mine"));
    assert_eq!(d.read("d.tex"), new);
}

/// A whole other process syncing, killed at any time, with the git it started (as when the
/// computer goes off) or without it.
#[cfg(target_os = "linux")]
#[test]
fn killed_at_any_time() {
    let d = Desk::new();
    let files: Vec<String> = (0..40).map(|n| format!("chapter {n}.tex")).collect();
    let long = PAPER.repeat(300);
    for f in &files {
        d.they_write(f, &long);
    }
    d.they_send();
    d.synced(&[]);
    let (mut mine, mut theirs) = (String::new(), String::new());
    for n in 0..12 {
        mine += &format!("m{n}\n");
        theirs += &format!("t{n}\n");
        d.write(
            &files[0],
            format!("{mine}{long}{theirs}").replace(&format!("t{n}\n"), ""),
        );
        for f in &files {
            let top = if *f == files[0] {
                mine.replace(&format!("m{n}\n"), "")
            } else {
                String::new()
            };
            d.they_write(f, format!("{top}{long}{theirs}"));
        }
        d.they_send();
        let mut app = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "a_sync_to_kill"])
            .env("SYNC_TEST_DIR", &d.dir)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        let wait = std::time::Duration::from_micros(if n % 2 == 0 {
            // while git writes the files, which takes a moment only
            let note = d.mine().join(".git/realtime-tex/forward");
            while !note.exists() && start.elapsed().as_secs() < 5 {}
            3000 + 800 * n
        } else {
            30_000 * n
        });
        std::thread::sleep(wait);
        app.kill().unwrap();
        app.wait().unwrap();
        // the git programs at work in this test’s folder
        for p in std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter(|_| n % 6 != 5)
        {
            if std::fs::read_link(p.path().join("cwd")).is_ok_and(|c| c.starts_with(d.mine())) {
                let pid = p.file_name().into_string().unwrap();
                let _ = Command::new("kill").args(["-KILL", &pid]).status();
            }
        }
        d.synced(&[]);
        assert_eq!(
            d.on_overleaf(&files[0]),
            format!("{mine}{long}{theirs}"),
            "{n}"
        );
        for f in &files[1..] {
            assert_eq!(d.read(f), format!("{long}{theirs}"), "{n}");
        }
        assert_eq!(d.files_on_overleaf().len(), files.len() + 1);
        d.they_look();
    }
}

/// The process `killed_at_any_time` starts.
#[test]
#[ignore]
fn a_sync_to_kill() {
    if let Some(dir) = std::env::var_os("SYNC_TEST_DIR") {
        let d = std::mem::ManuallyDrop::new(Desk::at(dir.into()));
        d.sync(&[]);
    }
}

/// A server that takes the connection and then says nothing.
#[test]
fn no_answer() {
    use super::git::Input;
    let d = Desk::empty();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/x", l.local_addr().unwrap());
    let start = std::time::Instant::now();
    let limit = std::time::Duration::from_millis(500);
    let r = d
        .git
        .run(&d.dir, &["ls-remote", &url], Input::Nothing, limit);
    assert!(matches!(r, Err(State::Later(_))));
    assert!(start.elapsed().as_secs() < 10);
}

/// The lock of a git at work is left alone, one that a killed git left isn’t in the way for ever.
#[test]
fn locks_of_other_gits() {
    let d = Desk::new();
    d.write("main.tex", "x\n");
    // a commit waiting for its message has the lock
    let mut git = Command::new("git")
        .args(["-c", "user.name=x", "-c", "user.email=x@x.invalid"])
        .args(["commit", "main.tex"])
        .current_dir(d.mine())
        .envs(d.git.env.iter().map(|(k, v)| (k, v)))
        .env("GIT_EDITOR", "sleep 60; false")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let lock = d.mine().join(".git/index.lock");
    while !lock.exists() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(matches!(d.sync(&[]).state, State::Later(_)));
    assert!(lock.exists());
    git.kill().unwrap();
    git.wait().unwrap();
    assert!(lock.exists());
    d.synced(&[]);
    assert!(!lock.exists());
}

#[test]
fn unfinished_merge_and_other_branch() {
    let d = Desk::new();
    d.raw(&d.mine(), &["switch", "-qc", "other"]);
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("switch master")));
    d.raw(&d.mine(), &["switch", "-q", "master"]);
    let unfinished =
        || matches!(d.sync(&[]).state, State::Failed(e) if e.contains("isn’t finished"));
    d.write(".git/MERGE_HEAD", "x");
    assert!(unfinished());
    std::fs::remove_file(d.mine().join(".git/MERGE_HEAD")).unwrap();
    // put away, and back over something newer: conflict marks in the file
    d.write("main.tex", "put away\n");
    d.raw(&d.mine(), &["stash", "-q"]);
    d.write("main.tex", "newer\n");
    d.synced(&[]);
    let pop = Command::new("git")
        .args(["stash", "pop"])
        .current_dir(d.mine())
        .output();
    assert!(!pop.unwrap().status.success() && d.read("main.tex").contains("<<<<"));
    assert!(unfinished());
    assert_eq!(d.on_overleaf("main.tex"), "newer\n");
}

#[test]
fn two_windows_at_once() {
    let d = Desk::new();
    d.write("main.tex", PAPER.replace("two", "two mine"));
    std::thread::scope(|s| {
        let all: Vec<_> = (0..2).map(|_| s.spawn(|| d.sync(&[]))).collect();
        let sent = all.into_iter().map(|t| t.join().unwrap());
        let sent: Vec<bool> = sent
            .map(|r| {
                assert_eq!(r.state, State::Synced);
                r.sent
            })
            .collect();
        assert_eq!(sent.iter().filter(|s| **s).count(), 1);
    });
}

#[test]
fn what_is_sent() {
    let mut d = Desk::new();
    let document = "\\documentclass{article}\n";
    let send = [
        (".latexmkrc", ""),
        ("data.txt", ""),
        ("figs/Schrödinger bild.png", ""),
        ("figs/main.pdf", ""),
        ("plot.pdf", ""),
        ("plot.tex", "\\documentclass[a]{standalone}"),
        ("reply.pdf", ""),
        ("shown.pdf", ""),
        ("shown.tex", document),
        (
            "typeset.tex",
            "\\documentclass{article}\\includegraphics[width=1cm]{shown}",
        ),
    ];
    let held = [
        ".env",
        "ignored.txt",
        "key.pem",
        "my password.txt",
        "notes.docx",
        "token.txt",
    ];
    let quiet = [
        "#main.tex#",
        ".DS_Store",
        ".vscode/settings.json",
        "build/typeset.log",
        "build/typeset.pdf",
        "figs/x.aux",
        "typeset-blx.bib",
        "typeset.bbl",
        "typeset.log",
        "typeset.pdf",
        "typeset.tex.bak",
        "typeset.tex.mine",
    ];
    for f in held.iter().chain(&quiet) {
        d.write(f, "PRIVATE");
    }
    for (f, text) in send {
        d.write(f, text);
    }
    // what the user ignores everywhere, and what they only marked for a commit
    d.write("../ignore", "ignored.txt\n");
    let ignore = d.dir.join("ignore").display().to_string();
    d.git.env.push(("GIT_CONFIG_COUNT".into(), "1".into()));
    d.git
        .env
        .push(("GIT_CONFIG_KEY_0".into(), "core.excludesFile".into()));
    d.git.env.push(("GIT_CONFIG_VALUE_0".into(), ignore));
    d.raw(&d.mine(), &["add", "-f", ".env"]);
    let r = d.synced(&[]);
    let mut want: Vec<_> = send.iter().map(|s| s.0).chain(["main.tex"]).collect();
    want.sort();
    let mut have = d.files_on_overleaf();
    have.sort();
    assert_eq!(have, want);
    let mut have = r.held;
    have.sort();
    assert_eq!(have, held);
    // a link, a repository in the folder, and a Mac’s other spelling of a name
    d.raw(&d.mine(), &["init", "-q", "other repository"]);
    std::os::unix::fs::symlink("/etc/hosts", d.mine().join("link.tex")).unwrap();
    let bild = d.mine().join("figs/Schrödinger bild.png");
    let other = d.mine().join("figs/Schro\u{308}dinger bild.png");
    if cfg!(target_os = "macos") {
        // one file there, whichever way it is spelled
        std::fs::rename(bild, other).unwrap();
    } else {
        std::fs::hard_link(bild, other).unwrap();
    }
    let r = d.synced(&[]);
    assert!(!r.sent && r.held.contains(&"link.tex".into()));
    // no name of this machine’s user went along
    let args = ["log", "-1", "--format=%an %ae %cn %ce", "master"];
    let who = d.raw(&d.dir.join("overleaf.git"), &args);
    let us = "Realtime Tex Desktop sync@realtime-tex-desktop.invalid";
    assert_eq!(who.trim(), format!("{us} {us}"));
}

/// Overleaf has no Git LFS: a file that LFS would replace with a pointer goes as it is.
#[test]
fn no_lfs() {
    let d = Desk::new();
    d.raw(&d.mine(), &["config", "filter.lfs.clean", "echo pointer"]);
    d.raw(&d.mine(), &["config", "filter.lfs.required", "true"]);
    d.write(".gitattributes", "*.png filter=lfs\n");
    d.write("a.png", "picture");
    d.synced(&[]);
    assert_eq!(d.on_overleaf("a.png"), "picture");
}

/// A co-author puts a file on Overleaf that is here as one that isn’t sent.
#[test]
fn files_in_the_way() {
    let d = Desk::new();
    d.write("main.aux", "mine");
    d.write(".env", "PRIVATE");
    d.synced(&[]);
    d.they_write("main.aux", "theirs");
    d.they_send();
    d.synced(&[]);
    assert_eq!(d.read("main.aux"), "theirs");
    d.they_write(".env", "example");
    d.they_send();
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("“.env”")));
    assert_eq!(d.read(".env"), "PRIVATE");
    std::fs::rename(d.mine().join(".env"), d.mine().join("local.env")).unwrap();
    d.synced(&[]);
    let all = d.raw(&d.dir.join("overleaf.git"), &["log", "-p", "master"]);
    assert!(!all.contains("PRIVATE"));
    // in a commit the user made: theirs to take out again
    d.raw(&d.mine(), &["add", "-f", "local.env"]);
    d.raw(
        &d.mine(),
        &[
            "-c",
            "user.name=x",
            "-c",
            "user.email=x",
            "commit",
            "-qm",
            "x",
        ],
    );
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("password")));
    let all = d.raw(&d.dir.join("overleaf.git"), &["log", "-p", "master"]);
    assert!(!all.contains("PRIVATE"));
}

/// Another program saves at the moment the received files are written.
#[test]
fn saved_while_files_are_written() {
    for (n, size) in [0, 1, 5, 5, 20, 20].into_iter().enumerate() {
        let d = Desk::new();
        d.they_write("main.tex", PAPER.replace("six", "six theirs"));
        d.they_write("fig.pdf", vec![b'x'; size * 1_000_000]);
        d.they_send();
        let (fig, file) = (d.mine().join("fig.pdf"), d.mine().join("main.tex"));
        std::thread::scope(|s| {
            s.spawn(|| {
                while !fig.exists() {}
                std::thread::sleep(std::time::Duration::from_micros(150 * n as u64));
                std::fs::write(file, PAPER.replace("two", "two mine")).unwrap();
            });
            d.sync(&[]);
        });
        // with the old text in mind it may also have saved over theirs: then that is its edit
        d.sync(&[]);
        assert!(d.on_overleaf("main.tex").contains("two mine"), "{n}");
    }
    // after the last look, before the first file
    let mut d = Desk::new();
    d.they_write("main.tex", PAPER.replace("six", "six theirs"));
    d.they_write("other.tex", "theirs");
    d.they_send();
    let mine = d.mine();
    d.git.at_step = once("writing", move || {
        std::fs::write(mine.join("main.tex"), PAPER.replace("two", "two mine")).unwrap();
        std::fs::write(mine.join("other.tex"), "mine").unwrap();
    });
    d.synced(&[]);
    d.synced(&[]);
    let both = PAPER
        .replace("six", "six theirs")
        .replace("two", "two mine");
    assert_eq!(d.on_overleaf("main.tex"), both);
    assert_eq!(d.on_overleaf("other.tex"), "mine\ntheirs");
}

/// A program has the file open while it is replaced, and writes into the one moved aside: that text
/// is kept, and changes nothing else.
#[test]
fn written_into_the_old_file() {
    use std::io::Write;
    let mut d = Desk::new();
    let theirs = PAPER.replace("six", "six theirs");
    d.they_write("main.tex", &theirs);
    d.they_send();
    let open = std::fs::File::options()
        .write(true)
        .open(d.mine().join("main.tex"));
    let mut open = open.unwrap();
    let late = PAPER.replace("two", "two mine");
    let text = late.clone();
    d.git.at_step = once("written", move || {
        open.set_len(0).unwrap();
        open.write_all(text.as_bytes()).unwrap();
    });
    d.synced(&[]);
    d.synced(&[]);
    assert_eq!(d.on_overleaf("main.tex"), theirs);
    assert_eq!(d.read(".git/realtime-tex/kept/main.tex"), late);
}

#[test]
fn half_written_files_wait() {
    let d = Desk::new();
    let long = PAPER.repeat(100);
    d.write("main.tex", &long);
    d.synced(&[]);
    // emptied, and not yet filled again
    d.write("main.tex", "");
    assert!(matches!(d.sync(&[]).state, State::Later(_)));
    d.write("main.tex", &long[..1000]);
    assert!(matches!(d.sync(&[]).state, State::Later(_)));
    assert_eq!(d.on_overleaf("main.tex"), long);
    // meant so: it has been that way for a while
    let file = std::fs::File::options()
        .append(true)
        .open(d.mine().join("main.tex"));
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    file.unwrap().set_modified(then).unwrap();
    d.synced(&[]);
    assert_eq!(d.on_overleaf("main.tex"), long[..1000]);
    // written bit by bit
    std::thread::scope(|s| {
        s.spawn(|| {
            use std::io::Write;
            let mut f = std::fs::File::create(d.mine().join("new.tex")).unwrap();
            for _ in 0..20 {
                f.write_all(b"line\n").unwrap();
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        d.sync(&[]);
    });
    d.synced(&[]);
    let all = d.raw(
        &d.dir.join("overleaf.git"),
        &["log", "--format=%h", "master", "--", "new.tex"],
    );
    assert_eq!(all.lines().count(), 1);
}

/// The user’s own git at work while the sync waits for Overleaf.
#[test]
fn branch_or_merge_during_the_sync() {
    for what in ["switch -q private", "merge private"] {
        let mut d = Desk::new();
        let me = ["-c", "user.name=x", "-c", "user.email=x@x.invalid"];
        d.raw(&d.mine(), &["switch", "-qc", "private"]);
        d.write("main.tex", PAPER.replace("two", "PRIVATE"));
        d.raw(&d.mine(), &[&me[..], &["commit", "-qam", "x"]].concat());
        d.raw(&d.mine(), &["switch", "-q", "master"]);
        d.write("main.tex", PAPER.replace("two", "two mine"));
        d.synced(&[]);
        d.they_look();
        d.they_write("other.tex", "x");
        d.they_send();
        d.write("new.tex", "new\n");
        let (mine, env) = (d.mine(), d.git.env.clone());
        d.git.at_step = once("fetched", move || {
            let args = me.into_iter().chain(what.split(' '));
            let _ = Command::new("git")
                .args(args)
                .current_dir(mine)
                .envs(env)
                .output();
        });
        assert!(matches!(d.sync(&[]).state, State::Failed(_)), "{what}");
        assert_eq!(d.on_overleaf("main.tex"), PAPER.replace("two", "two mine"));
    }
}

#[test]
fn conflict_marks_are_not_sent() {
    let d = Desk::new();
    let marks = "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n";
    d.write("main.tex", format!("{PAPER}{marks}"));
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("conflict marks")));
    d.raw(
        &d.mine(),
        &[
            "-c",
            "user.name=x",
            "-c",
            "user.email=x",
            "commit",
            "-qam",
            "x",
        ],
    );
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("conflict marks")));
    assert_eq!(d.on_overleaf("main.tex"), PAPER);
    d.write("main.tex", PAPER.replace("two", "two mine"));
    d.synced(&[]);
}

#[test]
fn links_in_place_of_files() {
    use std::os::unix::fs::symlink;
    let d = Desk::new();
    d.they_write("fig.pdf", "fig");
    d.they_write("figs/a.png", "a");
    d.they_send();
    d.synced(&[]);
    let (mine, out) = (d.mine(), d.dir.join("analysis"));
    std::fs::create_dir(&out).unwrap();
    for (name, f) in [("fig.pdf", "fig.pdf"), ("figs", "figs/a.png")] {
        std::fs::rename(mine.join(name), out.join(name)).unwrap();
        symlink(out.join(name), mine.join(name)).unwrap();
        assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("link")));
        assert!(d.files_on_overleaf().contains(&f.to_string()));
        std::fs::remove_file(mine.join(name)).unwrap();
        std::fs::rename(out.join(name), mine.join(name)).unwrap();
        d.synced(&[]);
    }
    // a folder of theirs where a link is here: nothing is written through it
    symlink(&out, mine.join("more")).unwrap();
    d.they_write("more/b.png", "b");
    d.they_send();
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("link")));
    assert!(!out.join("b.png").exists());
}

/// Received only in part, and then taken back by the co-author.
#[test]
fn a_folder_that_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let d = Desk::new();
    d.they_write("a.tex", PAPER);
    d.they_write("sub/b.tex", PAPER);
    d.they_send();
    d.synced(&[]);
    let allow = |mode| {
        let all = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(d.mine().join("sub"), all).unwrap()
    };
    allow(0o555);
    for text in [PAPER.replace("five\n", ""), PAPER.to_string()] {
        d.they_write("a.tex", &text);
        d.they_write("sub/b.tex", &text);
        d.they_send();
        assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("sub/b.tex")));
    }
    allow(0o755);
    d.synced(&[]);
    assert_eq!(d.on_overleaf("a.tex"), PAPER);
    assert_eq!(d.read("a.tex"), PAPER);
}

#[test]
fn token_in_the_link() {
    let d = Desk::new();
    let url = format!("https://git:SECRET@git.overleaf.com/{ID}");
    d.raw(&d.mine(), &["config", "remote.origin.url", &url]);
    d.write("main.tex", PAPER.replace("two", "two mine"));
    d.synced(&[]);
    assert!(!d.read(".git/config").contains("SECRET"));
    let kept = std::fs::read_to_string(d.dir.join("tokens")).unwrap();
    assert_eq!(kept, "https://git:SECRET@git.overleaf.com\n");
}

#[test]
fn names_that_differ_in_capitals() {
    let d = Desk::new();
    d.raw(&d.mine(), &["config", "core.ignorecase", "true"]);
    // put into the commit by name: a Mac’s disk can’t hold both
    let theirs = d.dir.join("theirs");
    d.they_write("Fig.png", "1");
    d.raw(&theirs, &["add", "Fig.png"]);
    let id = d.raw(&theirs, &["rev-parse", ":main.tex"]);
    let info = format!("100644,{},fig.png", id.trim());
    d.raw(&theirs, &["update-index", "--add", "--cacheinfo", &info]);
    d.raw(&theirs, &["commit", "-qm", "theirs"]);
    d.raw(&theirs, &["push", "-q", "origin", "HEAD:master"]);
    assert!(matches!(d.sync(&[]).state, State::Failed(e) if e.contains("capitals")));
    d.raw(&theirs, &["rm", "-q", "--cached", "fig.png"]);
    d.they_write("other.png", "2");
    d.they_send();
    d.synced(&[]);
}

#[test]
fn nothing_sent_from_an_emptied_folder() {
    let d = Desk::new();
    std::fs::remove_file(d.mine().join("main.tex")).unwrap();
    assert!(matches!(d.sync(&[]).state, State::Failed(_)));
    assert_eq!(d.on_overleaf("main.tex"), PAPER);
}

#[test]
fn clone_only_into_an_empty_folder() {
    let d = Desk::new();
    let url = format!("git clone https://git@git.overleaf.com/{ID} x");
    assert!(matches!(
        clone(&d.git, &url, &d.mine()),
        Err(State::Failed(_))
    ));
    let new = d.dir.join("a folder/näw");
    std::fs::create_dir_all(&new).unwrap();
    clone(&d.git, &url, &new).unwrap();
    assert!(is_project(&d.git, &new) && !is_project(&d.git, &d.dir));
    d.overleaf_at("/nowhere");
    assert!(clone(&d.git, &url, &d.dir.join("b")).is_err());
    let left = std::fs::read_dir(&d.dir).unwrap().flatten();
    assert!(
        left.into_iter()
            .all(|e| !e.file_name().to_string_lossy().contains("overleaf-"))
    );
    // a folder of another kind is never committed or sent
    let r = sync(&d.git, &d.dir.join("theirs"), &[]);
    assert!(matches!(r.state, State::Failed(_)));
}

/// Both sides add words only they have in random places and take lines away: every word is in the
/// result or in a clash.
#[test]
fn no_word_is_lost() {
    for seed in 0..10 {
        let d = Desk::new();
        let mut random = merge::tests::Random(seed);
        let base = merge::tests::text(&mut random);
        d.they_write("main.tex", &base);
        d.they_send();
        d.synced(&[]);
        let (mine, my_words) = merge::tests::edited(&base, "m", &mut random);
        let (theirs, their_words) = merge::tests::edited(&base, "t", &mut random);
        d.write("main.tex", &mine);
        d.they_write("main.tex", format!("{theirs}% sent\n"));
        d.they_send();
        let r = d.sync(&[]);
        let mut shown = String::new();
        if let State::Clash(q) = &r.state {
            for q in q {
                let What::Lines(c) = &q.what else { panic!() };
                shown += &format!("{}\n{}\n", c.mine, c.theirs);
            }
            let both: Vec<_> = q.iter().map(|q| (q.clone(), Choice::Both)).collect();
            d.synced(&both);
        }
        let all = d.on_overleaf("main.tex");
        let has = |t: &str, w: &str| t.split_whitespace().any(|x| x == w);
        for w in my_words.iter().chain(&their_words) {
            assert!(has(&all, w), "seed {seed}: {w} is lost");
        }
        for w in my_words
            .iter()
            .filter(|_| matches!(r.state, State::Clash(_)))
        {
            assert!(
                has(&shown, w) || has(&all, w),
                "seed {seed}: {w} isn’t shown"
            );
        }
    }
}

/// A real project (one to throw away), with the token git's helper keeps:
/// `RTD_OVERLEAF=https://www.overleaf.com/project/… RTD_FOLDER=/new/folder cargo test --release
/// a_real_project -- --ignored --nocapture` (RTD_HELPER: another credential helper). Clones it the first time, then syncs.
#[test]
#[ignore]
fn a_real_project() {
    let link = std::env::var("RTD_OVERLEAF").unwrap();
    let folder = PathBuf::from(std::env::var("RTD_FOLDER").unwrap());
    let mut git = Git::find().unwrap();
    if let Ok(helper) = std::env::var("RTD_HELPER") {
        git.helper = helper;
    }
    if !folder.exists() {
        clone(&git, &link, &folder).unwrap();
    }
    let t = std::time::Instant::now();
    let round = sync(&git, &folder, &[]);
    println!("{round:?} in {:?}", t.elapsed());
}
