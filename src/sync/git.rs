// The `git` program: found, run so that it can never ask a question or hang, and its messages put
// into what the window can say. Also where the Overleaf access token is kept.
use super::State;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub const HOST: &str = "git.overleaf.com";

/// `git merge-tree --write-tree` came with this version.
const OLDEST: (u32, u32) = (2, 38);

/// How long git may take: here, with the network, and for a whole project the first time.
pub(super) const HERE: Duration = Duration::from_secs(60);
pub(super) const ONLINE: Duration = Duration::from_secs(600);
pub(super) const CLONE: Duration = Duration::from_secs(1800);

/// Set over the user’s own settings, which may do things a sync in the background must not: ask
/// for a signing key, run hooks, change line ends.
const SETTINGS: &[&str] = &[
    "core.askPass=",
    "core.autocrlf=false",
    "core.fileMode=false",
    "core.fsmonitor=false",
    "core.hooksPath=/dev/null",
    // macOS takes accents apart in file names; Overleaf has them whole
    "core.precomposeUnicode=true",
    "core.quotePath=false",
    "core.safecrlf=false",
    "color.ui=false",
    "commit.gpgSign=false",
    "fetch.recurseSubmodules=false",
    "submodule.recurse=false",
    "push.followTags=false",
    "push.gpgSign=false",
    "merge.directoryRenames=false",
    "merge.verifySignatures=false",
    // Overleaf has no Git LFS: files go as they are
    "filter.lfs.clean=",
    "filter.lfs.smudge=",
    "filter.lfs.process=",
    "filter.lfs.required=false",
    // a minute without a byte is no connection
    "http.lowSpeedLimit=1",
    "http.lowSpeedTime=60",
    // first no helper at all, so that only ours is asked
    "credential.helper=",
];

pub struct Git {
    program: PathBuf,
    /// The git credential helper that keeps the token.
    pub helper: String,
    /// Environment for tests, and what they do between the steps of a sync.
    #[cfg(test)]
    pub env: Vec<(String, String)>,
    #[cfg(test)]
    pub at_step: Option<Box<dyn Fn(&str) + Send + Sync>>,
}

pub(super) enum Input<'a> {
    Nothing,
    Bytes(&'a [u8]),
    /// The folder’s lock: held until this git ends, even when the app is gone before.
    Lock(&'a File),
}

pub(super) struct Out {
    pub code: i32,
    pub out: Vec<u8>,
    pub err: String,
}

impl Git {
    /// The git on this machine, or in plain words what is missing.
    pub fn find() -> Result<Self, String> {
        let mut old = None;
        for program in candidates() {
            let git = Self::at(program);
            let Ok(o) = git.run(Path::new("."), &["version"], Input::Nothing, HERE) else {
                continue;
            };
            let text = String::from_utf8_lossy(&o.out).trim().to_string();
            match version(&text) {
                Some(v) if v >= OLDEST => return Ok(git),
                Some(_) => old = Some(text),
                None => {}
            }
        }
        let install = if cfg!(target_os = "macos") {
            "run “xcode-select --install” in the Terminal"
        } else {
            "install it from git-scm.com"
        };
        Err(match old {
            Some(v) => format!(
                "Syncing with Overleaf needs git {}.{} or newer, and this is {v}: {install}",
                OLDEST.0, OLDEST.1
            ),
            None => format!("Syncing with Overleaf needs git: {install}"),
        })
    }

    fn at(program: PathBuf) -> Self {
        Self {
            program,
            helper: if cfg!(target_os = "macos") {
                "osxkeychain"
            } else if cfg!(windows) {
                "manager"
            } else {
                "cache --timeout=604800"
            }
            .to_string(),
            #[cfg(test)]
            env: vec![],
            #[cfg(test)]
            at_step: None,
        }
    }

    /// A step of a sync reached: tests change things here, or end the sync.
    pub(super) fn step(&self, _name: &str) {
        #[cfg(test)]
        if let Some(f) = &self.at_step {
            f(_name);
        }
    }

    /// Run git in `dir`, ended when it takes longer than `limit`. An error is only that it didn’t
    /// run to its end; what it answered is in `Out`.
    pub(super) fn run(
        &self,
        dir: &Path,
        args: &[&str],
        input: Input,
        limit: Duration,
    ) -> Result<Out, State> {
        self.run_with(dir, args, input, limit, &[])
    }

    pub(super) fn run_with(
        &self,
        dir: &Path,
        args: &[&str],
        input: Input,
        limit: Duration,
        env: &[(&str, &Path)],
    ) -> Result<Out, State> {
        let mut cmd = Command::new(&self.program);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        // no console window
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
        // nothing from a git this app may have been started by
        for (k, _) in std::env::vars_os() {
            let name = k.to_string_lossy();
            if name.starts_with("GIT_") && !name.starts_with("GIT_SSL") {
                cmd.env_remove(&k);
            }
        }
        for s in SETTINGS {
            cmd.args(["-c", s]);
        }
        cmd.args(["-c", &format!("credential.helper={}", self.helper)]);
        cmd.args(args)
            .current_dir(dir)
            // no questions: not in a terminal, not in a window
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("GCM_INTERACTIVE", "never")
            // file names as they are, and the messages `say` knows
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("LC_ALL", "C")
            .env_remove("LANGUAGE")
            .envs(env.iter().copied())
            .stdin(match input {
                Input::Nothing => Stdio::null(),
                Input::Bytes(_) => Stdio::piped(),
                Input::Lock(f) => f.try_clone().map_err(failed)?.into(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(test)]
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        let mut child = cmd
            .spawn()
            .map_err(|e| State::Failed(format!("git didn’t run: {e}")))?;
        if let (Input::Bytes(b), Some(mut stdin)) = (input, child.stdin.take()) {
            let b = b.to_vec();
            std::thread::spawn(move || stdin.write_all(&b));
        }
        let out = reader(child.stdout.take());
        let err = reader(child.stderr.take());
        let end = Instant::now() + limit;
        let mut pause = Duration::from_millis(1);
        let status = loop {
            if let Some(s) = child.try_wait().map_err(failed)? {
                break s;
            }
            if Instant::now() > end {
                stop(&mut child);
                return Err(if limit > HERE {
                    State::Offline
                } else {
                    State::Later("git took too long".into())
                });
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(20));
        };
        let all = |r: Receiver<Vec<u8>>| {
            r.recv_timeout(Duration::from_secs(10))
                .map_err(|_| State::Later("git’s answer didn’t end".into()))
        };
        // ended from outside: a file it read was cut short, say
        let Some(code) = status.code() else {
            return Err(State::Later("git was interrupted".into()));
        };
        Ok(Out {
            code,
            out: all(out)?,
            err: String::from_utf8_lossy(&all(err)?).into_owned(),
        })
    }

    /// The access token kept for later. It goes to git on its standard input only.
    pub fn store_token(&self, token: &str) -> Result<(), String> {
        let token = token.trim();
        if token.is_empty() || token.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return Err("That isn’t an access token: it should be one word. Overleaf shows it in Account Settings › Git Integration".into());
        }
        // an older one would stay beside it
        self.forget_token();
        self.keep("https", HOST, token)
    }

    /// A token found in a link kept, unless there is one already.
    pub(super) fn take_token(&self, scheme: &str, host: &str, token: &str) -> Result<(), String> {
        let kept = self.credential("fill", scheme, host, "");
        if kept.lines().any(|l| l.starts_with("password=")) {
            return Ok(());
        }
        self.keep(scheme, host, token)
    }

    fn keep(&self, scheme: &str, host: &str, token: &str) -> Result<(), String> {
        self.credential("approve", scheme, host, &format!("password={token}\n"));
        // git doesn’t say when the helper failed: asked for it back
        let kept = self.credential("fill", scheme, host, "");
        if kept
            .lines()
            .any(|l| l.strip_prefix("password=") == Some(token))
        {
            return Ok(());
        }
        Err(if cfg!(target_os = "macos") {
            "The Keychain didn’t keep the access token"
        } else {
            "The access token couldn’t be kept"
        }
        .into())
    }

    /// The token removed (Overleaf refused it, or the user signs out).
    pub fn forget_token(&self) {
        self.credential("reject", "https", HOST, "");
    }

    fn credential(&self, action: &str, scheme: &str, host: &str, more: &str) -> String {
        let text = format!("protocol={scheme}\nhost={host}\nusername=git\n{more}\n");
        let input = Input::Bytes(text.as_bytes());
        self.run(Path::new("."), &["credential", action], input, HERE)
            .map(|o| String::from_utf8_lossy(&o.out).into_owned())
            .unwrap_or_default()
    }
}

fn failed(e: std::io::Error) -> State {
    State::Failed(e.to_string())
}

/// Whether a git runs in the folder `root`, of this app or of anyone’s. Not knowing counts as yes.
pub(super) fn at_work(root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return true;
    };
    if cfg!(target_os = "linux") {
        let all = std::fs::read_dir("/proc").into_iter().flatten().flatten();
        return all.map(|p| p.path()).any(|p| {
            std::fs::read_to_string(p.join("comm")).is_ok_and(|c| c.starts_with("git"))
                && std::fs::read_link(p.join("cwd")).is_ok_and(|c| c.starts_with(&root))
        });
    }
    // the folders the running gits are in, each on a line after an “n”
    let o = Command::new("/usr/sbin/lsof")
        .args(["-a", "-d", "cwd", "-c", "git", "-Fn"])
        .stdin(Stdio::null())
        .output();
    o.map_or(true, |o| {
        let all = String::from_utf8_lossy(&o.stdout);
        let mut dirs = all.lines().filter_map(|l| l.strip_prefix('n'));
        dirs.any(|d| Path::new(d).starts_with(&root))
    })
}

/// Where git may be. On a Mac the app has no shell’s PATH, and Apple’s /usr/bin/git only opens an
/// install window when the developer tools are missing.
fn candidates() -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return vec!["git".into()];
    }
    let tools = Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let apple = tools.is_ok_and(|s| s.success()).then_some("/usr/bin/git");
    apple
        .into_iter()
        .chain([
            "/opt/homebrew/bin/git",
            "/usr/local/bin/git",
            "/opt/local/bin/git",
        ])
        .map(PathBuf::from)
        .collect()
}

/// The two first numbers of `git version 2.39.5 (Apple Git-154)`.
fn version(text: &str) -> Option<(u32, u32)> {
    let mut n = text.strip_prefix("git version ")?.split('.');
    Some((n.next()?.parse().ok()?, n.next()?.parse().ok()?))
}

fn reader(from: Option<impl Read + Send + 'static>) -> Receiver<Vec<u8>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut all = vec![];
        if let Some(mut from) = from {
            let _ = from.read_to_end(&mut all);
        }
        let _ = tx.send(all);
    });
    rx
}

/// git ended with what it started: asked first, so that it takes its lock files away.
fn stop(child: &mut std::process::Child) {
    #[cfg(unix)]
    for signal in ["-TERM", "-KILL"] {
        let _ = Command::new("/bin/kill")
            .args([signal, "--", &format!("-{}", child.id())])
            .stderr(Stdio::null())
            .status();
        for _ in 0..20 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// What git’s message means for the user.
///
/// Seen from git itself in the tests: no connection, one cut off, a login page in between, no
/// token, a refused one (401, 403), too many requests (429) and a broken server (5xx). Not tested,
/// because only Overleaf’s server sends it: its own wording of those.
pub(super) fn say(err: &str) -> State {
    let has = |words: &[&str]| words.iter().any(|w| err.to_lowercase().contains(w));
    if has(&[
        "returned error: 429",
        "http 429",
        "too many requests",
        "rate limit",
        "rate-limit",
    ]) {
        State::TooManyRequests
    } else if has(&[
        "terminal prompts disabled",
        "could not read username",
        "could not read password",
    ]) {
        State::NoToken
    } else if has(&[
        "authentication failed",
        "returned error: 401",
        "returned error: 403",
        "http 401",
        "http 403",
        "access denied",
    ]) {
        State::TokenRefused(words(err))
    } else if has(&[
        "could not resolve",
        "couldn't resolve",
        "failed to connect",
        "couldn't connect",
        "could not connect",
        "connection refused",
        "connection reset",
        "connection timed out",
        "operation timed out",
        "timeout was reached",
        "operation too slow",
        "network is unreachable",
        "no route to host",
        "empty reply from server",
        "recv failure",
        "send failure",
        "early eof",
        "rpc failed; curl",
        "unexpected disconnect",
        "unexpected eof",
        "hung up unexpectedly",
        "transfer closed",
        // a hotel’s login page in place of Overleaf
        "couldn't find remote ref",
    ]) {
        State::Offline
    } else if has(&["returned error: 5", "http 5", "internal server error"]) {
        State::Later("Overleaf can’t answer at the moment".into())
    } else {
        State::Failed(words(err))
    }
}

/// git’s own words, without its hints and without any password in a link.
fn words(err: &str) -> String {
    let lines = err
        .lines()
        .filter(|l| !l.starts_with("hint:") && !l.trim().is_empty());
    let mut rest = lines.collect::<Vec<_>>().join("\n");
    let mut out = String::new();
    while let Some(at) = rest.find("://") {
        out += &rest[..at + 3];
        rest = rest.split_off(at + 3);
        let end = rest
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(rest.len());
        if let Some(user) = rest[..end].rfind('@') {
            rest = rest.split_off(user + 1);
        }
    }
    out + &rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(version("git version 2.39.5 (Apple Git-154)"), Some((2, 39)));
        assert_eq!(version("git version 2.52.0"), Some((2, 52)));
        assert_eq!(version("xcode-select: note: no developer tools"), None);
    }

    #[test]
    fn no_password_in_words() {
        let err =
            "fatal: unable to access 'https://git:SECRET@host/x': no\nhint: do this\nhttps://a@b/c";
        assert_eq!(
            words(err),
            "fatal: unable to access 'https://host/x': no\nhttps://b/c"
        );
        assert_eq!(words("https://git:SECRET@"), "https://");
    }
}
