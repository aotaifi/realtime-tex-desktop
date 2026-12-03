// Which new files of a folder go to Overleaf by themselves, and which stay on this machine. Files
// that are on Overleaf already are always kept in step.
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

/// The kinds of files a paper is made of.
const PAPER: &[&str] = &[
    "bbx", "bib", "bst", "cbx", "cfg", "clo", "cls", "csv", "dat", "def", "eps", "fd", "ist",
    "jpeg", "jpg", "lbx", "ltx", "md", "pdf", "pgf", "png", "ps", "sty", "svg", "tex", "tikz",
    "tsv", "txt",
];

/// Ends of the names LaTeX (and the Mac) gives to files nobody writes by hand.
const MADE: &[&str] = &[
    ".DS_Store",
    ".acn",
    ".acr",
    ".alg",
    ".aux",
    ".auxlock",
    ".bcf",
    ".blg",
    ".brf",
    ".fdb_latexmk",
    ".fls",
    ".glg",
    ".gls",
    ".ilg",
    ".loa",
    ".lof",
    ".lot",
    ".nav",
    ".run.xml",
    ".snm",
    ".synctex",
    ".synctex(busy)",
    ".synctex.gz",
    ".toc",
    ".vrb",
    ".xdv",
];

/// Ends LaTeX uses too, but that also name other files (data, a program’s log): made by LaTeX only
/// when a .tex file has the same name.
const MADE_WITH_TEX: &[&str] = &[
    "4ct", "bbl", "dvi", "fmt", "glsdefs", "idx", "ind", "ist", "lol", "log", "luc", "maf", "mtc",
    "mtc0", "nlo", "nls", "out", "ps", "pytxcode", "spl", "tdo", "thm", "tuc", "upa", "upb", "xcp",
];

/// Other programs’ spare copies, and the text this app keeps beside a file (`save_closing`).
const COPIES: &[&str] = &[
    "~", ".bak", ".mine", ".orig", ".sav", ".swo", ".swp", ".tmp",
];

/// Parts of names that say what nobody else may read.
const SECRET: &[&str] = &[
    "apikey",
    "api-key",
    "api_key",
    "credential",
    "id_ecdsa",
    "id_ed25519",
    "id_rsa",
    "password",
    "private_key",
    "secret",
    "token",
];

/// A file nobody wrote: theirs will do when it differs.
pub(super) fn made(path: &str) -> bool {
    MADE.iter().any(|e| path.ends_with(e))
}

/// A file with passwords or keys, wherever it comes from.
pub(super) fn private(path: &str) -> bool {
    let name = name(path).to_lowercase();
    let ends = [".env", ".key", ".pem", ".netrc", ".git-credentials"];
    name.starts_with(".env")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || ends.iter().any(|e| name.ends_with(e))
}

/// git told what to leave out, in its own folder: a .gitignore would show up in Overleaf.
pub(super) fn exclude(git_dir: &Path) -> std::io::Result<()> {
    let file = git_dir.join("info/exclude");
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let have: HashSet<&str> = old.lines().collect();
    let new: String = MADE
        .iter()
        .chain(COPIES)
        .map(|e| format!("*{e}\n"))
        .filter(|l| !have.contains(l.trim_end()))
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(git_dir.join("info"))?;
    let start = if old.is_empty() || old.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(format!("{start}{new}").as_bytes())
}

/// New files by what becomes of them.
#[derive(Default)]
pub(super) struct Sorted {
    pub send: Vec<String>,
    /// Not sent, and the user may wonder why.
    pub held: Vec<String>,
    /// Made by LaTeX from the others.
    pub output: HashSet<String>,
}

/// `new` are the files git doesn’t follow yet, `ignored` those it was told to ignore.
pub(super) fn sort(root: &Path, new: &[String], ignored: &[String], tracked: &[&String]) -> Sorted {
    let mut out = Sorted::default();
    let all = || tracked.iter().copied().chain(new);
    let tex: Vec<&str> = all().filter_map(|p| p.strip_suffix(".tex")).collect();
    let names: HashSet<&str> = tex.iter().map(|s| name(s)).collect();
    let folder = |p: &str| p.rsplit_once('/').map(|(d, _)| d.to_string());
    let used: HashSet<String> = tracked.iter().filter_map(|p| folder(p)).collect();
    let mut texts = None;
    let mut outputs = HashMap::new();
    let mut accents = None;
    for (p, ignored) in new
        .iter()
        .map(|p| (p, false))
        .chain(ignored.iter().map(|p| (p, true)))
    {
        let n = name(p);
        let (stem, end) = n.rsplit_once('.').unwrap_or((n, ""));
        let end = end.to_lowercase();
        let hidden_folder = folder(p).is_some_and(|d| d.split('/').any(|d| d.starts_with('.')));
        if made(p)
            || hidden_folder
            || COPIES.iter().any(|e| n.ends_with(e))
            || ["#", ".#", "._", "~$"].iter().any(|s| n.starts_with(s))
            || p.split('/').any(|d| d.starts_with("_minted"))
            || (ignored && p.ends_with('/'))
        {
            continue;
        }
        // what LaTeX and its helpers write beside `paper.tex`
        let of = |end: &str| n.strip_suffix(end).is_some_and(|s| names.contains(s));
        let output = (MADE_WITH_TEX.contains(&&*end) && names.contains(stem) && end != "ps")
            || of("-blx.bib")
            || of("Notes.bib")
            || n.ends_with("-eps-converted-to.pdf")
            || ["comment.cut", "missfont.log", "texput.log"].contains(&n)
            || match folder(p) {
                _ if end != "pdf" && end != "ps" => false,
                // the typeset paper itself
                None => {
                    tex.contains(&stem) && {
                        let texts = texts.get_or_insert_with(|| {
                            let read = |s| std::fs::read(root.join(format!("{s}.tex")));
                            let all = tex.iter().filter_map(|s| Some((*s, read(*s).ok()?)));
                            let all =
                                all.map(|(s, t)| (s, String::from_utf8_lossy(&t).into_owned()));
                            all.collect::<HashMap<_, _>>()
                        });
                        texts.get(stem).is_some_and(|t| is_document(t))
                            && !texts.values().any(|t| shows(t, stem, &end))
                    }
                }
                // a folder LaTeX writes to
                Some(d) => {
                    !used.contains(&d)
                        && *outputs
                            .entry(d)
                            .or_insert_with_key(|d| only_output(&root.join(d), &names))
                }
            };
        if output {
            out.output.insert(p.clone());
            continue;
        }
        let low = p.to_lowercase();
        let secret = private(p)
            || SECRET.iter().any(|s| low.contains(s))
            || ["key", "keys"].contains(&stem.to_lowercase().as_str());
        let kind = PAPER.contains(&&*end) && !n.starts_with('.');
        let kind = kind || n == ".latexmkrc" || n == "latexmkrc";
        // a link leads to a file only this machine has; � is in a name that isn’t text
        let meta = std::fs::symlink_metadata(root.join(p));
        let odd = p.contains('\u{fffd}') || meta.is_ok_and(|m| m.is_symlink());
        if secret || !kind || ignored || odd {
            out.held.push(p.clone());
            continue;
        }
        // the same file as one on Overleaf, under another spelling of its accents
        let known = !p.is_ascii()
            && accents
                .get_or_insert_with(|| {
                    let t = tracked.iter().filter(|t| !t.is_ascii());
                    t.filter_map(|t| id(&root.join(t))).collect::<HashSet<_>>()
                })
                .contains(&id(&root.join(p)).unwrap_or_default());
        if !known {
            out.send.push(p.clone());
        }
    }
    out
}

/// Whether a .tex file makes a document of its own (`standalone` ones are mostly figures).
fn is_document(tex: &str) -> bool {
    tex.lines().any(|l| {
        let class = l.trim_start().strip_prefix("\\documentclass");
        class.is_some_and(|c| !c.contains("{standalone}"))
    })
}

/// Whether a .tex file puts the picture `stem.end` on its pages.
fn shows(tex: &str, stem: &str, end: &str) -> bool {
    tex.split("\\include").skip(1).any(|c| {
        let file = c.split_once('{').and_then(|(_, f)| f.split_once('}'));
        let picture = c.starts_with("graphics") || c.starts_with("pdf");
        picture
            && file.is_some_and(|(f, _)| {
                let f = f.trim().trim_start_matches("./");
                f == stem || f.strip_suffix(end).and_then(|f| f.strip_suffix('.')) == Some(stem)
            })
    })
}

fn only_output(dir: &Path, names: &HashSet<&str>) -> bool {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let all: Vec<String> = all
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let log = |n: &String| {
        let parts = n.rsplit_once('.');
        made(n) || parts.is_some_and(|(s, e)| MADE_WITH_TEX.contains(&e) && names.contains(s))
    };
    let page = |n: &String| n.strip_suffix(".pdf").is_some_and(|s| names.contains(s));
    all.iter().any(log) && all.iter().all(|n| log(n) || page(n))
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `figure.png` as `figure (Overleaf).png`, and with a number after the first.
pub(super) fn second_name(path: &str, n: usize) -> String {
    let dot = path
        .rfind('.')
        .filter(|d| *d > path.rfind('/').map_or(0, |s| s + 1));
    let (stem, end) = path.split_at(dot.unwrap_or(path.len()));
    match n {
        1 => format!("{stem} (Overleaf){end}"),
        n => format!("{stem} (Overleaf {n}){end}"),
    }
}

/// What tells one file on the disk from another.
#[cfg(unix)]
fn id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path).ok()?;
    Some((m.dev(), m.ino()))
}

#[cfg(windows)]
fn id(_: &Path) -> Option<(u64, u64)> {
    None
}

/// Two names that differ only in capitals: most Macs can’t hold both files.
pub(super) fn same_but_capitals<'a>(
    paths: impl Iterator<Item = &'a String>,
) -> Option<(String, String)> {
    let mut seen = HashMap::new();
    paths.into_iter().find_map(|p| {
        let other: &String = seen.insert(p.to_lowercase(), p)?;
        Some((other.clone(), p.clone()))
    })
}
