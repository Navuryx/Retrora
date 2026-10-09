use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::plan::{self, Folders, Options, UninstallEntry};
use crate::system;

pub type Report<'a> = &'a mut dyn FnMut(f32, String);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub notes: Vec<String>,
    pub launched: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RemoveData {
    pub settings: bool,
    pub builds: bool,
}

pub fn payload_size(payload: &[(&str, &[u8])]) -> u64 {
    payload.iter().map(|(_, bytes)| bytes.len() as u64).sum()
}

pub fn copy_files(dir: &Path, files: &[(&str, &[u8])], report: Report) -> Result<(), String> {
    let total = payload_size(files).max(1) as f32;
    let mut done = 0u64;
    for (name, bytes) in files {
        if !plan::is_plain_file_name(name) {
            return Err(format!("Setup refused to write the file name {name:?}."));
        }
        let message = format!("Copying {name}");
        report(done as f32 / total, message.clone());
        system::write_file(&dir.join(name), bytes, &mut |step| {
            done += step;
            report(done as f32 / total, message.clone());
        })?;
    }
    Ok(())
}

pub fn remove_files(dir: &Path, names: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    for name in names.iter().filter(|n| plan::is_plain_file_name(n)) {
        let path = dir.join(name);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => problems.push(format!("Could not remove {}: {e}", path.display())),
        }
    }
    problems
}

fn remove_links(links: &[PathBuf]) -> Vec<String> {
    let mut problems = Vec::new();
    for link in links {
        match fs::remove_file(link) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => problems.push(format!("Could not remove the shortcut {}: {e}", link.display())),
        }
    }
    problems
}

fn today() -> String {
    plan::install_date(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
}

pub fn install(options: &Options, folders: &Folders, payload: &[(&str, &[u8])], version: &str, report: Report) -> Result<Outcome, String> {
    if payload.is_empty() {
        return Err("This copy of Retrora Setup was built without the Retrora files. Download RetroraSetup.exe again from retrora.org.".into());
    }
    plan::check_install_dir(&options.dir, folders)?;
    let dir = &options.dir;
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}. Choose a folder you can write to.", dir.display()))?;

    let registered_here = system::read_install_location().is_some_and(|p| plan::same_path(&p, dir));
    let previous_files = if registered_here { system::read_list(plan::FILES_VALUE).unwrap_or_default() } else { Vec::new() };
    let previous_links: Vec<PathBuf> = system::read_list(plan::SHORTCUTS_VALUE).unwrap_or_default().into_iter().map(PathBuf::from).collect();

    let setup_target = dir.join(plan::SETUP_EXE);
    let me = std::env::current_exe().map_err(|e| format!("Could not find Retrora Setup itself: {e}"))?;
    let setup_bytes = if plan::same_path(&me, &setup_target) {
        None
    } else {
        Some(fs::read(&me).map_err(|e| format!("Could not read {}: {e}", me.display()))?)
    };

    let mut files: Vec<(&str, &[u8])> = payload.to_vec();
    if let Some(bytes) = &setup_bytes {
        files.push((plan::SETUP_EXE, bytes.as_slice()));
    }
    let size_bytes = payload_size(&files);
    copy_files(dir, &files, &mut |fraction, message| report(fraction * 0.9, message))?;

    let mut notes = Vec::new();
    let names = plan::installed_file_names(&payload.iter().map(|(n, _)| *n).collect::<Vec<_>>());
    notes.extend(remove_files(dir, &plan::stale_files(&previous_files, &names)));

    report(0.92, "Creating shortcuts".into());
    let planned = plan::plan_shortcuts(options, folders);
    notes.extend(remove_links(&plan::shortcuts_to_remove(&previous_links, &planned)));
    let mut created = Vec::new();
    for shortcut in &planned {
        match system::create_shortcut(shortcut) {
            Ok(()) => created.push(shortcut.link.clone()),
            Err(e) => notes.push(e),
        }
    }

    report(0.97, "Registering Retrora in Installed apps".into());
    let entry = UninstallEntry { dir, version, size_bytes, date: today(), files: names, shortcuts: created };
    system::write_uninstall_entry(&plan::uninstall_values(&entry))?;

    let mut launched = false;
    if options.launch_when_done {
        match system::launch(&dir.join(plan::LAUNCHER_EXE), dir) {
            Ok(()) => launched = true,
            Err(e) => notes.push(e),
        }
    }
    report(1.0, "Finishing up".into());
    Ok(Outcome { notes, launched })
}

pub fn uninstall(dir: &Path, folders: &Folders, remove: RemoveData, report: Report) -> Result<Outcome, String> {
    let registered = system::read_install_location();
    let registered_here = registered.as_ref().is_none_or(|p| plan::same_path(p, dir));
    let recorded_files = if registered_here { system::read_list(plan::FILES_VALUE) } else { None };
    let links: Vec<PathBuf> = match registered_here.then(|| system::read_list(plan::SHORTCUTS_VALUE)).flatten() {
        Some(list) => list.into_iter().map(PathBuf::from).collect(),
        None => plan::standard_shortcut_links(folders)
            .into_iter()
            .filter(|link| registered.is_none() && link.is_file())
            .collect(),
    };

    let mut notes = Vec::new();
    report(0.1, "Removing shortcuts".into());
    notes.extend(remove_links(&plan::shortcuts_to_remove(&links, &[])));

    report(0.3, "Removing Retrora's files".into());
    let names = plan::files_to_remove(recorded_files.as_deref());
    let mut problems = remove_files(dir, &names);
    for _ in 0..20 {
        if problems.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        problems = remove_files(dir, &names);
    }
    notes.extend(problems);
    match fs::remove_dir(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => notes.push(format!("Kept {} because it still holds other files.", dir.display())),
    }

    report(0.6, "Removing Retrora from Installed apps".into());
    if registered_here {
        system::remove_uninstall_entry()?;
    }

    let mut wipe = Vec::new();
    if remove.settings {
        wipe.extend(folders.settings_dir());
    }
    if remove.builds {
        wipe.extend(folders.builds_dir());
    }
    for folder in wipe {
        report(0.8, format!("Deleting {}", folder.display()));
        let named_retrora = folder.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(plan::APP_NAME));
        if !named_retrora {
            continue;
        }
        match fs::remove_dir_all(&folder) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => notes.push(format!("Could not delete {}: {e}", folder.display())),
        }
    }
    report(1.0, "Finishing up".into());
    Ok(Outcome { notes, launched: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("retrora-setup-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn files_are_copied_with_progress_and_replace_older_copies() {
        let dir = scratch("copy");
        fs::write(dir.join("Retrora.exe"), b"old").unwrap();
        let big = vec![7u8; 600 * 1024];
        let files: Vec<(&str, &[u8])> = vec![("Retrora.exe", b"MZnew"), ("retrora-helper.dll", &big)];
        let mut seen = Vec::new();
        copy_files(&dir, &files, &mut |fraction, _| seen.push(fraction)).unwrap();
        assert_eq!(fs::read(dir.join("Retrora.exe")).unwrap(), b"MZnew");
        assert_eq!(fs::read(dir.join("retrora-helper.dll")).unwrap().len(), big.len());
        assert!(!dir.join("Retrora.exe.partial").exists());
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
        assert!((seen.last().copied().unwrap() - 1.0).abs() < 1e-6);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_path_like_name_is_never_written() {
        let dir = scratch("refuse");
        let files: Vec<(&str, &[u8])> = vec![(r"..\escape.exe", b"x")];
        assert!(copy_files(&dir, &files, &mut |_, _| {}).is_err());
        assert!(!dir.parent().unwrap().join("escape.exe").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn removing_files_leaves_everything_else_alone() {
        let dir = scratch("remove");
        fs::write(dir.join("Retrora.exe"), b"x").unwrap();
        fs::write(dir.join("my-notes.txt"), b"keep").unwrap();
        let problems = remove_files(&dir, &plan::files_to_remove(Some(&["Retrora.exe".to_string(), r"..\x".to_string()])));
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!dir.join("Retrora.exe").exists());
        assert!(dir.join("my-notes.txt").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
