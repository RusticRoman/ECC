use std::fs;
use std::path::{Path, PathBuf};

fn main_repo_of(git_file: &Path, dir: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(git_file).ok()?;
    let gitdir = text
        .lines()
        .find_map(|l| l.strip_prefix("gitdir:"))
        .map(str::trim)?;
    let gitdir = dir.join(gitdir);
    let common = fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = gitdir.join(common.trim()).canonicalize().ok()?;
    common.parent().map(Path::to_path_buf)
}

pub fn project_of(cwd: &Path) -> String {
    let Ok(start) = cwd.canonicalize() else {
        return cwd.to_string_lossy().into_owned();
    };
    for dir in start.ancestors() {
        let git = dir.join(".git");
        match fs::metadata(&git) {
            Ok(m) if m.is_dir() => return dir.to_string_lossy().into_owned(),
            Ok(m) if m.is_file() => {
                let root = main_repo_of(&git, dir).unwrap_or_else(|| dir.to_path_buf());
                return root.to_string_lossy().into_owned();
            }
            _ => {}
        }
    }
    start.to_string_lossy().into_owned()
}
