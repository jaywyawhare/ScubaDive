use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

/// Returns the folder for notes, saved tasks and settings.
pub fn folder() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("SCUBADIVE_HOME") {
        return Ok(path.into());
    }
    let home = std::env::home_dir().context("no home folder; set SCUBADIVE_HOME")?;
    Ok(home.join(".scubadive"))
}

/// Returns the file with what the user wants every task to know.
pub fn file() -> Result<PathBuf> {
    Ok(folder()?.join("notes.txt"))
}

/// Returns the file of a task saved under a name.
fn routine(folder: &Path, name: &str) -> Result<PathBuf> {
    let simple = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    ensure!(
        !name.is_empty() && name.chars().all(simple),
        "use letters, digits, - and _ in the name"
    );
    Ok(folder.join("routines").join(format!("{name}.txt")))
}

pub fn save_routine(folder: &Path, name: &str, task: &str) -> Result<()> {
    let file = routine(folder, name)?;
    fs::create_dir_all(folder.join("routines"))?;
    Ok(fs::write(file, task.trim())?)
}

/// Turns `@name` into the task saved under that name.
pub fn expand(folder: &Path, task: &str) -> Result<String> {
    let Some(name) = task.trim().strip_prefix('@') else {
        return Ok(task.to_owned());
    };
    let saved = read(&routine(folder, name)?)?;
    ensure!(!saved.is_empty(), "no saved task is called {name:?}");
    Ok(saved)
}

pub fn routines(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder.join("routines")).into_iter().flatten();
    let name = |f: fs::DirEntry| Some(f.path().file_stem()?.to_str()?.to_owned());
    let mut names: Vec<_> = files.flatten().filter_map(name).collect();
    names.sort();
    names
}

pub fn read(file: &Path) -> Result<String> {
    match fs::read_to_string(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        notes => Ok(notes
            .with_context(|| format!("could not read {}", file.display()))?
            .trim()
            .to_owned()),
    }
}

pub fn add(file: &Path, note: &str) -> Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(file)?;
    writeln!(file, "{}", note.trim())?;
    Ok(())
}

/// Adds the notes to a task.
pub fn with_task(task: &str, notes: &str) -> String {
    if notes.is_empty() {
        return task.to_owned();
    }
    format!("{task}\n\nThe user's notes, for every task:\n{notes}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_tasks_are_found_by_name_only() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        save_routine(folder, "standup", "Open my calendar\n").unwrap();
        assert_eq!(expand(folder, "@standup").unwrap(), "Open my calendar");
        assert_eq!(expand(folder, "mail @sam").unwrap(), "mail @sam");
        assert_eq!(routines(folder), ["standup"]);
        assert!(expand(folder, "@other").is_err());
        for bad in ["../notes", "a/b", ""] {
            assert!(save_routine(folder, bad, "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn notes_reach_the_task() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("new").join("notes.txt");
        assert_eq!(with_task("Do it", &read(&file).unwrap()), "Do it");
        add(&file, " I use Firefox\n").unwrap();
        add(&file, "Call me Sam").unwrap();
        let task = with_task("Do it", &read(&file).unwrap());
        assert!(task.starts_with("Do it\n"));
        assert!(task.ends_with("I use Firefox\nCall me Sam"));
    }
}
