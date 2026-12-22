use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

/// Returns the folder for notes, saved tasks and settings.
/// @return `Result<PathBuf>` - its path
pub fn folder() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("SCUBADIVE_HOME") {
        return Ok(path.into());
    }
    let home = std::env::home_dir().context("no home folder; set SCUBADIVE_HOME")?;
    Ok(home.join(".scubadive"))
}

/// Returns the file with what the user wants every task to know.
/// @return `Result<PathBuf>` - its path
pub fn file() -> Result<PathBuf> {
    Ok(folder()?.join("notes.txt"))
}

/// Returns the file of a task saved under a name.
/// @param folder `&Path` - the settings folder
/// @param name `&str` - the task's name
/// @return `Result<PathBuf>` - its path
fn routine(folder: &Path, name: &str) -> Result<PathBuf> {
    let simple = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    ensure!(
        !name.is_empty() && name.chars().all(simple),
        "use letters, digits, - and _ in the name"
    );
    Ok(folder.join("routines").join(format!("{name}.txt")))
}

/// Saves a task under a name.
/// @param folder `&Path` - the settings folder
/// @param name `&str` - its name
/// @param task `&str` - the task
/// @return `Result<()>` - an error if it was not saved
pub fn save_routine(folder: &Path, name: &str, task: &str) -> Result<()> {
    let file = routine(folder, name)?;
    fs::create_dir_all(folder.join("routines"))?;
    Ok(fs::write(file, task.trim())?)
}

/// Turns `@name` into the task saved under that name.
/// @param folder `&Path` - the settings folder
/// @param task `&str` - a task or `@name`
/// @return `Result<String>` - the task
pub fn expand(folder: &Path, task: &str) -> Result<String> {
    let Some(name) = task.trim().strip_prefix('@') else {
        return Ok(task.to_owned());
    };
    let saved = read(&routine(folder, name)?)?;
    ensure!(!saved.is_empty(), "no saved task is called {name:?}");
    Ok(saved)
}

/// Lists the names of saved tasks.
/// @param folder `&Path` - the settings folder
/// @return `Vec<String>` - the sorted names
pub fn routines(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder.join("routines")).into_iter().flatten();
    let name = |f: fs::DirEntry| Some(f.path().file_stem()?.to_str()?.to_owned());
    let mut names: Vec<_> = files.flatten().filter_map(name).collect();
    names.sort();
    names
}

/// Reads a file that may be missing.
/// @param file `&Path` - its path
/// @return `Result<String>` - the trimmed text
pub fn read(file: &Path) -> Result<String> {
    match fs::read_to_string(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        notes => Ok(notes
            .with_context(|| format!("could not read {}", file.display()))?
            .trim()
            .to_owned()),
    }
}

/// Adds a line to the notes.
/// @param file `&Path` - the notes
/// @param note `&str` - the line
/// @return `Result<()>` - an error if it was not saved
pub fn add(file: &Path, note: &str) -> Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(file)?;
    writeln!(file, "{}", note.trim())?;
    Ok(())
}

const BROWSER: &str =
    "mod+l selects the address bar: type a site and press enter. mod+t opens a tab.";
const TIPS: [(&[&str], &str); 8] = [
    (
        &[
            "safari", "chrome", "firefox", "edge", "brave", "arc", "opera",
        ],
        BROWSER,
    ),
    (
        &["finder"],
        "mod+shift+g opens Go to Folder: type a path and press enter. mod+f searches.",
    ),
    (
        &["explorer"],
        "mod+l selects the path bar: type a path and press enter.",
    ),
    (
        &["settings"],
        "The search field at the top of the sidebar finds any setting.",
    ),
    (
        &[
            "terminal",
            "iterm",
            "konsole",
            "alacritty",
            "kitty",
            "wezterm",
        ],
        "Text typed here runs as a command after enter. ctrl+c stops a running command.",
    ),
    (
        &["visual studio code", "code", "cursor"],
        "mod+p opens a file by name. mod+shift+p runs a command.",
    ),
    (&["slack", "discord"], "mod+k jumps to a channel or person."),
    (
        &["notes", "textedit", "notepad", "gedit", "text editor"],
        "mod+n starts a new document.",
    ),
];

/// Returns a built-in tip for the focused app.
/// @param focus `&str` - the focused app, as `Name (pid)`
/// @return `Option<&'static str>` - the tip, if one fits
pub fn tip(focus: &str) -> Option<&'static str> {
    let name = focus
        .rsplit_once(" (")
        .map_or(focus, |(name, _)| name)
        .to_lowercase();
    let fits = |key: &&str| name == *key || name.split([' ', '.', '-']).any(|w| w == *key);
    TIPS.iter()
        .find(|(keys, _)| {
            keys.iter()
                .any(|k| fits(k) || k.contains(' ') && name.contains(k))
        })
        .map(|(_, tip)| *tip)
}

/// Adds the notes to a task.
/// @param task `&str` - the task
/// @param notes `&str` - the notes
/// @return `String` - both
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

    #[test]
    fn common_apps_get_a_tip() {
        assert_eq!(tip("Google Chrome (412)"), Some(BROWSER));
        assert_eq!(tip("firefox"), Some(BROWSER));
        assert!(tip("System Settings (9)").unwrap().contains("search"));
        assert!(tip("Visual Studio Code (3)").unwrap().contains("mod+p"));
        assert_eq!(tip("Notesnook (5)"), None);
        assert_eq!(tip("Barcode (5)"), None);
    }
}
