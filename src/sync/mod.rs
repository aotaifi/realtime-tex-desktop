// A project folder kept in step with Overleaf through git, with no window of its own. The window
// calls `sync` now and then (from a background thread: it may take minutes) and shows the `State`
// it comes back with.
//
// Nothing is ever forced: no pushed or written text is taken back, no file is written over that
// changed meanwhile, and lines changed on both sides are asked about. All of a sync’s state is in
// git, so one that was cut short is simply done again.
mod clone;
mod files;
mod git;
mod merge;
mod receive;
mod round;
#[cfg(all(test, unix))]
mod tests;

pub use clone::{clone, link};
pub use git::Git;
pub use merge::{Choice, Clash, Piece, build, kept, merge};
pub use round::{is_project, sync};

/// Held while files of a project are written, here and by the window saving: a save looks whether
/// its file changed and then writes it, and git must not change it in between.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn writing() -> std::sync::MutexGuard<'static, ()> {
    WRITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// What one sync did.
#[derive(Debug)]
pub struct Round {
    /// The files that changed in the folder (relative to it), whatever came after.
    pub received: Vec<String>,
    /// Those of them that are new here (a renamed file’s new name, say).
    pub added: Vec<String>,
    /// New files that stay here: of a kind papers don’t have, with a name that says secret, ignored
    /// by git, or links.
    pub held: Vec<String>,
    /// Whether something of ours went to Overleaf.
    pub sent: bool,
    pub state: State,
}

/// How things stand after a sync.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Overleaf and the folder have the same.
    Synced,
    /// No connection: the edits wait here, saved.
    Offline,
    /// Overleaf wants an access token, and none is kept.
    NoToken,
    /// Overleaf refused the token, in its own words.
    TokenRefused(String),
    /// Overleaf asks for fewer syncs: wait longer before the next.
    TooManyRequests,
    /// The user has to choose. Nothing was sent, and the files are as they were.
    Clash(Vec<Question>),
    /// Something was in the way that passes by itself (another window syncing, say).
    Later(String),
    /// Anything else, mostly in git’s own words.
    Failed(String),
}

/// One choice for the user, answered by giving it back to `sync` with a `Choice`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The file, relative to the folder.
    pub path: String,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// Lines both sides changed.
    Lines(Clash),
    /// A whole file (a picture, or one that a side deleted): its bytes, none where it is deleted.
    /// `Choice::Both` keeps the other’s version beside it under a new name.
    File {
        mine: Option<Vec<u8>>,
        theirs: Option<Vec<u8>>,
    },
}
