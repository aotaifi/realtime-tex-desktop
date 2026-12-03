// An Overleaf project put in a folder for the first time.
use super::git::{CLONE, Git, HERE, HOST, Input, say};
use super::{State, files};
use std::path::Path;
use std::time::Duration;

/// The address git uses for what the user pasted: the project’s address in the browser, its git
/// address, or the whole `git clone …` line Overleaf shows. Else what is wrong with it.
pub fn link(pasted: &str) -> Result<String, String> {
    let mut words = pasted.split_whitespace();
    let mut url = words.next().unwrap_or_default();
    let mut more = words.next();
    if url == "git" && more == Some("clone") {
        url = words.next().unwrap_or_default();
        // the folder’s name may follow
        more = words.nth(1);
    }
    let git = ["https://git.overleaf.com/", "https://git@git.overleaf.com/"];
    let web = [
        "https://www.overleaf.com/project/",
        "https://overleaf.com/project/",
    ];
    let id = if let Some(id) = git.iter().find_map(|p| url.strip_prefix(p)) {
        id
    } else if let Some(id) = web.iter().find_map(|p| url.strip_prefix(p)) {
        id.split(['?', '#']).next().unwrap_or_default()
    } else if url.contains('@') {
        // maybe with a token in it: not kept, not repeated
        return Err("Paste the link without a name or token in it".into());
    } else if url.contains("overleaf.com") {
        return Err("That Overleaf link isn’t a project’s own address. Open the project in the browser and copy the address from there".into());
    } else {
        return Err(
            "That isn’t an Overleaf link. It looks like https://www.overleaf.com/project/…".into(),
        );
    };
    let id = id.strip_suffix('/').unwrap_or(id);
    if id.len() != 24 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("The project’s number in that link is incomplete: 24 digits and letters are expected after the last “/”".into());
    }
    if more.is_some() {
        return Err("There is more than one link there. Paste only one".into());
    }
    Ok(format!("https://git@{HOST}/{id}"))
}

/// The project at `pasted` put in `folder`, which must be new or empty.
pub fn clone(git: &Git, pasted: &str, folder: &Path) -> Result<(), State> {
    let failed = |e: std::io::Error| State::Failed(format!("{}: {e}", folder.display()));
    let url = link(pasted).map_err(State::Failed)?;
    if folder.exists() && std::fs::read_dir(folder).map_err(failed)?.next().is_some() {
        return Err(State::Failed(format!(
            "{} already has files in it. Choose a new or empty folder",
            folder.display()
        )));
    }
    let (Some(parent), Some(name)) = (folder.parent(), folder.file_name()) else {
        return Err(State::Failed("Choose a folder for the project".into()));
    };
    std::fs::create_dir_all(parent).map_err(failed)?;
    // first in a hidden folder beside it: one cut short is never taken for the project
    let start = format!(".{}.overleaf-", name.to_string_lossy());
    clean_leftovers(parent, &start);
    let part = parent.join(format!("{start}{}", std::process::id()));
    let done = fill(git, &url, parent, &part).and_then(|()| {
        // only an empty folder can be removed
        if folder.exists() {
            std::fs::remove_dir(folder).map_err(failed)?;
        }
        std::fs::rename(&part, folder).map_err(failed)
    });
    if done.is_err() {
        let _ = std::fs::remove_dir_all(&part);
    }
    done
}

fn fill(git: &Git, url: &str, parent: &Path, part: &Path) -> Result<(), State> {
    let to = part.to_string_lossy();
    let args = [
        "clone",
        "--quiet",
        "--origin=origin",
        "--template=",
        "--",
        url,
        &to,
    ];
    let o = git.run(parent, &args, Input::Nothing, CLONE)?;
    if o.code != 0 {
        return Err(say(&o.err));
    }
    let ls = git.run(part, &["ls-files", "-z"], Input::Nothing, HERE)?;
    let paths = super::round::names(&ls.out);
    super::round::check_capitals(git, part, paths.iter())?;
    files::exclude(&part.join(".git")).map_err(|e| State::Failed(e.to_string()))
}

/// What a clone left that was killed: nobody works on it any more after its time limit.
fn clean_leftovers(parent: &Path, start: &str) {
    for e in std::fs::read_dir(parent).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok();
        let old = old.and_then(|t| t.elapsed().ok()).unwrap_or(Duration::ZERO);
        if e.file_name().to_string_lossy().starts_with(start) && old > CLONE * 2 {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::link;

    #[test]
    fn links() {
        let id = "0123456789abcdef01234567";
        let url = format!("https://git@git.overleaf.com/{id}");
        for ok in [
            format!("https://www.overleaf.com/project/{id}"),
            format!("  https://www.overleaf.com/project/{id}/ \n"),
            format!("https://www.overleaf.com/project/{id}?x=1#y"),
            format!("https://git.overleaf.com/{id}"),
            format!("https://git@git.overleaf.com/{id}"),
            format!("git clone https://git@git.overleaf.com/{id}"),
            format!(" git  clone https://git@git.overleaf.com/{id} my-paper "),
        ] {
            assert_eq!(link(&ok), Ok(url.clone()), "{ok}");
        }
        for bad in [
            "".to_string(),
            "git clone".into(),
            "hello".into(),
            format!("https://example.com/project/{id}"),
            format!("https://git.overleaf.com.example.com/{id}"),
            format!("https://git:SECRET@git.overleaf.com/{id}"),
            "https://www.overleaf.com/read/abcdefghijkl".into(),
            "https://www.overleaf.com/project/123".into(),
            format!("https://git.overleaf.com/{id}/../x"),
            format!("https://git.overleaf.com/{id} https://git.overleaf.com/{id}"),
            format!("git clone --upload-pack=x https://git.overleaf.com/{id}"),
            format!("git clone https://git.overleaf.com/{id} a b"),
        ] {
            let why = link(&bad).unwrap_err();
            assert!(!why.contains("SECRET"), "{why}");
        }
    }
}
