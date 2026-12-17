//! Keeping unsaved work through a crash, a kill, or a forgotten window.
//!
//! The mechanism (where snapshots live, whose they are, which are abandoned)
//! is the shell's, in `alterion_shell::recovery`. What is Open Project's own
//! is what a snapshot is: the plan written as `.aprj`, and read back the same
//! way to be sure it opens, and to name it by the plan's own name, before it
//! is offered.

use std::path::Path;

use aop_core::{Project, persist};
use alterion_shell::recovery::Snapshot;
pub use alterion_shell::recovery::{INTERVAL_SECONDS, Recovered, clear};

/// A plan as a snapshot.
struct Plan<'a>(&'a Project);

impl Snapshot for Plan<'_> {
    const EXTENSION: &'static str = persist::FILE_EXTENSION;
    const UNTITLED: &'static str = "Untitled plan";

    fn write_to(&self, path: &Path) -> Result<(), String> {
        persist::save(path, self.0).map(|_| ()).map_err(|why| why.to_string())
    }

    fn opens(path: &Path) -> bool {
        persist::open(path).is_ok()
    }

    fn name_of(path: &Path) -> Option<String> {
        persist::open(path).ok().map(|project| project.name)
    }
}

/// Snapshot the plan, remembering where it was saved if it ever was.
pub fn write(project: &Project, origin: Option<&Path>) {
    alterion_shell::recovery::write(&Plan(project), origin);
}

/// Remove this session's snapshot: the work it held is saved or abandoned.
pub fn discard() {
    alterion_shell::recovery::discard::<Plan<'_>>();
}

/// Snapshots left by sessions that are no longer running.
pub fn find_abandoned() -> Vec<Recovered> {
    alterion_shell::recovery::find_abandoned::<Plan<'_>>()
}
