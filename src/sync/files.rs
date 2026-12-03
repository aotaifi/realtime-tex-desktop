// Which files of a folder belong to the project on Overleaf, and which stay on this machine.
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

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

/// Ends LaTeX uses too, but that also name other files (data, a figure’s log): made by LaTeX only
/// when a .tex file has the same name.
const MADE_WITH_TEX: &[&str] = &["bbl", "dvi", "idx", "ind", "log", "out", "ps"];

/// Other programs’ spare copies, and the text this app keeps beside a file (`save_closing`).
const COPIES: &[&str] = &["~", ".swp", ".mine"];

/// Hidden files Overleaf uses. Others (settings of tools, passwords) aren’t sent.
const HIDDEN: &[&str] = &[".latexmkrc", ".gitignore", ".gitattributes"];

/// A file nobody wrote: theirs will do when it differs.
pub(super) fn made(path: &str) -> bool {
    MADE.iter().any(|e| path.ends_with(e))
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

/// The files of `new` (what git doesn’t follow yet) that belong to the project, next to the ones
/// it has.
pub(super) fn to_send(root: &Path, new: &[String], tracked: &[String]) -> Vec<String> {
    let all = || tracked.iter().chain(new);
    let stems: HashSet<&str> = all().filter_map(|p| p.strip_suffix(".tex")).collect();
    let names: HashSet<&str> = stems.iter().map(|s| name(s)).collect();
    let mut accents = None;
    new.iter()
        .filter(|p| {
            // a folder here is another git repository; � a name that isn’t text
            if p.ends_with('/') || p.contains('\u{fffd}') {
                return false;
            }
            if p.split('/')
                .any(|n| n.starts_with('.') && !HIDDEN.contains(&n))
            {
                return false;
            }
            // `paper.pdf` beside `paper.tex`, at the top
            if p.strip_suffix(".pdf")
                .is_some_and(|s| !s.contains('/') && stems.contains(s))
            {
                return false;
            }
            let made = name(p).rsplit_once('.');
            if made.is_some_and(|(s, e)| MADE_WITH_TEX.contains(&e) && names.contains(s)) {
                return false;
            }
            let meta = std::fs::symlink_metadata(root.join(p));
            // a link leads to a file only this machine has
            if meta.as_ref().is_ok_and(|m| m.is_symlink()) {
                return false;
            }
            // the same file under another spelling of its accents
            p.is_ascii()
                || !accents
                    .get_or_insert_with(|| {
                        let t = tracked.iter().filter(|t| !t.is_ascii());
                        t.filter_map(|t| id(&root.join(t))).collect::<HashSet<_>>()
                    })
                    .contains(&id(&root.join(p)).unwrap_or_default())
        })
        .cloned()
        .collect()
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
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
pub(super) fn same_but_capitals(paths: &[String]) -> Option<(String, String)> {
    let mut seen = std::collections::HashMap::new();
    paths.iter().find_map(|p| {
        let other = seen.insert(p.to_lowercase(), p)?;
        Some((other.clone(), p.clone()))
    })
}
