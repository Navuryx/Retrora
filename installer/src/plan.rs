use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "Retrora";
pub const PUBLISHER: &str = "Navuryx";
pub const WEBSITE: &str = "https://retrora.org";
pub const LAUNCHER_EXE: &str = "Retrora.exe";
pub const SETUP_EXE: &str = "RetroraSetup.exe";
pub const SHORTCUT_FILE: &str = "Retrora.lnk";
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Retrora";
pub const FILES_VALUE: &str = "RetroraFiles";
pub const SHORTCUTS_VALUE: &str = "RetroraShortcuts";
const LEGACY_FILES: [&str; 2] = [LAUNCHER_EXE, "retrora-helper.dll"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folders {
    pub local_app_data: Option<PathBuf>,
    pub app_data: Option<PathBuf>,
    pub desktop: Option<PathBuf>,
    pub windows: Option<PathBuf>,
}

impl Folders {
    pub fn current() -> Self {
        Folders {
            local_app_data: dirs::data_local_dir(),
            app_data: dirs::data_dir(),
            desktop: dirs::desktop_dir(),
            windows: std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir")).map(PathBuf::from),
        }
    }

    pub fn start_menu_programs(&self) -> Option<PathBuf> {
        self.app_data
            .as_ref()
            .map(|d| d.join("Microsoft").join("Windows").join("Start Menu").join("Programs"))
    }

    pub fn settings_dir(&self) -> Option<PathBuf> {
        self.app_data.as_ref().map(|d| d.join(APP_NAME))
    }

    pub fn builds_dir(&self) -> Option<PathBuf> {
        self.local_app_data.as_ref().map(|d| d.join(APP_NAME))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub dir: PathBuf,
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
    pub launch_when_done: bool,
}

impl Options {
    pub fn new(dir: PathBuf) -> Self {
        Options { dir, desktop_shortcut: true, start_menu_shortcut: true, launch_when_done: true }
    }
}

pub fn default_install_dir(folders: &Folders) -> PathBuf {
    match &folders.local_app_data {
        Some(local) => local.join("Programs").join(APP_NAME),
        None => PathBuf::from(r"C:\Retrora"),
    }
}

pub fn folder_from_pick(picked: &Path) -> PathBuf {
    let named_retrora = picked.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(APP_NAME));
    if named_retrora { picked.to_path_buf() } else { picked.join(APP_NAME) }
}

fn normalized(path: &Path) -> String {
    let text = path.display().to_string().replace('/', "\\").to_ascii_lowercase();
    text.trim_end_matches('\\').to_string()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    normalized(a) == normalized(b)
}

pub fn is_inside(child: &Path, parent: &Path) -> bool {
    let parent = normalized(parent);
    !parent.is_empty() && normalized(child).starts_with(&format!("{parent}\\"))
}

pub fn check_install_dir(dir: &Path, folders: &Folders) -> Result<(), String> {
    let text = dir.display().to_string();
    if text.trim().is_empty() {
        return Err("Choose a folder to install Retrora into.".into());
    }
    if text.trim() != text {
        return Err("The folder path starts or ends with a space.".into());
    }
    if !dir.is_absolute() {
        return Err(r"Use a full folder path, for example C:\Games\Retrora.".into());
    }
    if dir.parent().is_none() || dir.file_name().is_none() {
        return Err("Retrora needs its own folder, not the top of a drive.".into());
    }
    let after_drive = text.get(2..).unwrap_or("");
    if after_drive.chars().any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*' | ':') || c.is_control()) {
        return Err("The folder path has a character Windows does not allow in folder names.".into());
    }
    if let Some(windows) = &folders.windows {
        if same_path(dir, windows) || is_inside(dir, windows) {
            return Err("Retrora cannot be installed inside the Windows folder.".into());
        }
    }
    for data in [folders.settings_dir(), folders.builds_dir()].into_iter().flatten() {
        if same_path(dir, &data) {
            return Err("That folder holds Retrora's settings and game builds. Choose another folder.".into());
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shortcut {
    pub link: PathBuf,
    pub target: PathBuf,
    pub working_dir: PathBuf,
    pub icon: String,
}

pub fn plan_shortcuts(options: &Options, folders: &Folders) -> Vec<Shortcut> {
    let target = options.dir.join(LAUNCHER_EXE);
    let make = |folder: &Path| Shortcut {
        link: folder.join(SHORTCUT_FILE),
        target: target.clone(),
        working_dir: options.dir.clone(),
        icon: format!("{},0", target.display()),
    };
    let mut shortcuts = Vec::new();
    if options.desktop_shortcut {
        if let Some(desktop) = &folders.desktop {
            shortcuts.push(make(desktop));
        }
    }
    if options.start_menu_shortcut {
        if let Some(programs) = folders.start_menu_programs() {
            shortcuts.push(make(&programs));
        }
    }
    shortcuts
}

pub fn standard_shortcut_links(folders: &Folders) -> Vec<PathBuf> {
    [folders.desktop.clone(), folders.start_menu_programs()]
        .into_iter()
        .flatten()
        .map(|folder| folder.join(SHORTCUT_FILE))
        .collect()
}

pub fn shortcuts_to_remove(candidates: &[PathBuf], keep: &[Shortcut]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for link in candidates.iter().cloned() {
        let is_link = link.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        let kept = keep.iter().any(|s| same_path(&s.link, &link));
        let seen = out.iter().any(|o| same_path(o, &link));
        if is_link && !kept && !seen {
            out.push(link);
        }
    }
    out
}

pub fn is_plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.chars().any(|c| matches!(c, '\\' | '/' | ':' | '<' | '>' | '"' | '|' | '?' | '*') || c.is_control())
}

pub fn installed_file_names(payload: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = payload.iter().map(|n| n.to_string()).collect();
    if !names.iter().any(|n| n.eq_ignore_ascii_case(SETUP_EXE)) {
        names.push(SETUP_EXE.to_string());
    }
    names
}

pub fn stale_files(previous: &[String], current: &[String]) -> Vec<String> {
    previous
        .iter()
        .filter(|name| is_plain_file_name(name))
        .filter(|name| !current.iter().any(|c| c.eq_ignore_ascii_case(name)))
        .cloned()
        .collect()
}

pub fn files_to_remove(recorded: Option<&[String]>) -> Vec<String> {
    let mut names: Vec<String> = match recorded {
        Some(list) if !list.is_empty() => list.iter().filter(|n| is_plain_file_name(n)).cloned().collect(),
        _ => LEGACY_FILES.iter().map(|n| n.to_string()).collect(),
    };
    if !names.iter().any(|n| n.eq_ignore_ascii_case(SETUP_EXE)) {
        names.push(SETUP_EXE.to_string());
    }
    names
}

pub fn size_kb(bytes: u64) -> u32 {
    bytes.div_ceil(1024).min(u32::MAX as u64) as u32
}

pub fn install_date(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}{month:02}{day:02}")
}

#[derive(Clone, Debug, PartialEq)]
pub enum RegValue {
    Text(String),
    Number(u32),
    List(Vec<String>),
}

pub struct UninstallEntry<'a> {
    pub dir: &'a Path,
    pub version: &'a str,
    pub size_bytes: u64,
    pub date: String,
    pub files: Vec<String>,
    pub shortcuts: Vec<PathBuf>,
}

pub fn uninstall_values(entry: &UninstallEntry) -> Vec<(&'static str, RegValue)> {
    let dir = entry.dir.display().to_string();
    let setup = entry.dir.join(SETUP_EXE).display().to_string();
    let text = |s: String| RegValue::Text(s);
    vec![
        ("DisplayName", text(APP_NAME.into())),
        ("DisplayVersion", text(entry.version.into())),
        ("Publisher", text(PUBLISHER.into())),
        ("DisplayIcon", text(format!("{},0", entry.dir.join(LAUNCHER_EXE).display()))),
        ("InstallLocation", text(dir)),
        ("UninstallString", text(format!("\"{setup}\" --uninstall"))),
        ("QuietUninstallString", text(format!("\"{setup}\" --uninstall --silent"))),
        ("URLInfoAbout", text(WEBSITE.into())),
        ("InstallDate", text(entry.date.clone())),
        ("EstimatedSize", RegValue::Number(size_kb(entry.size_bytes))),
        ("NoModify", RegValue::Number(1)),
        ("NoRepair", RegValue::Number(1)),
        (FILES_VALUE, RegValue::List(entry.files.clone())),
        (SHORTCUTS_VALUE, RegValue::List(entry.shortcuts.iter().map(|p| p.display().to_string()).collect())),
    ]
}

pub fn needs_relaunch_for_uninstall(current_exe: &Path, install_dir: &Path, relaunched: bool) -> bool {
    !relaunched && (is_inside(current_exe, install_dir) || same_path(current_exe.parent().unwrap_or(current_exe), install_dir))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub uninstall: bool,
    pub silent: bool,
    pub relaunched: bool,
    pub dir: Option<PathBuf>,
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
    pub launch_when_done: bool,
}

impl Default for Args {
    fn default() -> Self {
        Args {
            uninstall: false,
            silent: false,
            relaunched: false,
            dir: None,
            desktop_shortcut: true,
            start_menu_shortcut: true,
            launch_when_done: true,
        }
    }
}

pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.to_ascii_lowercase().as_str() {
            "--uninstall" => parsed.uninstall = true,
            "--silent" => parsed.silent = true,
            "--relaunched" => parsed.relaunched = true,
            "--no-desktop" => parsed.desktop_shortcut = false,
            "--no-start-menu" => parsed.start_menu_shortcut = false,
            "--no-launch" => parsed.launch_when_done = false,
            "--dir" => {
                let value = iter.next().filter(|v| !v.trim().is_empty()).ok_or("--dir needs a folder path after it")?;
                parsed.dir = Some(PathBuf::from(value));
            }
            other => return Err(format!("Unknown option {other}")),
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> Folders {
        Folders {
            local_app_data: Some(PathBuf::from(r"C:\Users\p\AppData\Local")),
            app_data: Some(PathBuf::from(r"C:\Users\p\AppData\Roaming")),
            desktop: Some(PathBuf::from(r"C:\Users\p\Desktop")),
            windows: Some(PathBuf::from(r"C:\Windows")),
        }
    }

    #[test]
    fn the_default_folder_is_per_user_programs() {
        assert_eq!(default_install_dir(&folders()), PathBuf::from(r"C:\Users\p\AppData\Local\Programs\Retrora"));
        assert_eq!(default_install_dir(&Folders::default()), PathBuf::from(r"C:\Retrora"));
    }

    #[test]
    fn a_picked_folder_gets_its_own_retrora_folder() {
        assert_eq!(folder_from_pick(Path::new(r"D:\Games")), PathBuf::from(r"D:\Games\Retrora"));
        assert_eq!(folder_from_pick(Path::new(r"D:\Games\retrora")), PathBuf::from(r"D:\Games\retrora"));
        assert_eq!(folder_from_pick(Path::new(r"D:\")), PathBuf::from(r"D:\Retrora"));
    }

    #[test]
    fn install_folders_are_checked() {
        let f = folders();
        assert!(check_install_dir(Path::new(r"C:\Users\p\AppData\Local\Programs\Retrora"), &f).is_ok());
        assert!(check_install_dir(Path::new(r"D:\Games\Retrora"), &f).is_ok());
        assert!(check_install_dir(Path::new(""), &f).is_err());
        assert!(check_install_dir(Path::new(r"Games\Retrora"), &f).is_err());
        assert!(check_install_dir(Path::new(r"D:\"), &f).is_err());
        assert!(check_install_dir(Path::new(r"D:\Games\Ret?rora"), &f).is_err());
        assert!(check_install_dir(Path::new(r"D:\Games\a:b"), &f).is_err());
        assert!(check_install_dir(Path::new(r" D:\Games\Retrora"), &f).is_err());
        assert!(check_install_dir(Path::new(r"C:\Windows\Retrora"), &f).is_err());
        assert!(check_install_dir(Path::new(r"c:\windows"), &f).is_err());
        assert!(check_install_dir(Path::new(r"C:\Users\p\AppData\Roaming\Retrora"), &f).is_err());
        assert!(check_install_dir(Path::new(r"C:\Users\p\AppData\Local\Retrora\"), &f).is_err());
    }

    #[test]
    fn paths_compare_without_case_or_trailing_slash() {
        assert!(same_path(Path::new(r"C:\A\B\"), Path::new(r"c:/a/b")));
        assert!(is_inside(Path::new(r"C:\A\B\Retrora.exe"), Path::new(r"c:\a\b\")));
        assert!(!is_inside(Path::new(r"C:\A\Bee\Retrora.exe"), Path::new(r"C:\A\B")));
        assert!(!is_inside(Path::new(r"C:\A\B"), Path::new(r"C:\A\B")));
    }

    #[test]
    fn shortcuts_follow_the_checkboxes() {
        let f = folders();
        let mut options = Options::new(PathBuf::from(r"D:\Retrora"));
        let both = plan_shortcuts(&options, &f);
        assert_eq!(both.len(), 2);
        assert_eq!(both[0].link, PathBuf::from(r"C:\Users\p\Desktop\Retrora.lnk"));
        assert_eq!(
            both[1].link,
            PathBuf::from(r"C:\Users\p\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Retrora.lnk")
        );
        assert_eq!(both[0].target, PathBuf::from(r"D:\Retrora\Retrora.exe"));
        assert_eq!(both[0].working_dir, PathBuf::from(r"D:\Retrora"));
        assert_eq!(both[0].icon, r"D:\Retrora\Retrora.exe,0");

        options.desktop_shortcut = false;
        let start_only = plan_shortcuts(&options, &f);
        assert_eq!(start_only.len(), 1);
        assert!(start_only[0].link.display().to_string().contains("Start Menu"));

        options.start_menu_shortcut = false;
        assert!(plan_shortcuts(&options, &f).is_empty());
    }

    #[test]
    fn unticked_shortcuts_are_removed_on_upgrade_and_kept_ones_are_not() {
        let f = folders();
        let mut options = Options::new(PathBuf::from(r"D:\Retrora"));
        options.desktop_shortcut = false;
        let keep = plan_shortcuts(&options, &f);
        let recorded = vec![PathBuf::from(r"C:\Users\p\Desktop\Retrora.lnk"), PathBuf::from(r"C:\Users\p\Desktop\notes.txt")];
        let remove = shortcuts_to_remove(&recorded, &keep);
        assert_eq!(remove, vec![PathBuf::from(r"C:\Users\p\Desktop\Retrora.lnk")]);
        assert!(shortcuts_to_remove(&[], &keep).is_empty());
        let all = shortcuts_to_remove(&standard_shortcut_links(&f), &[]);
        assert_eq!(all.len(), 2);
        assert!(shortcuts_to_remove(&standard_shortcut_links(&f), &plan_shortcuts(&Options::new(PathBuf::from(r"D:\Retrora")), &f)).is_empty());
    }

    #[test]
    fn only_plain_names_are_ever_removed() {
        assert!(is_plain_file_name("Retrora.exe"));
        for bad in ["", ".", "..", r"..\evil.exe", "a/b", r"C:\x", "a*b"] {
            assert!(!is_plain_file_name(bad), "{bad}");
        }
        let recorded = vec!["Retrora.exe".to_string(), r"..\..\Windows\notepad.exe".to_string()];
        assert_eq!(files_to_remove(Some(&recorded)), vec!["Retrora.exe".to_string(), SETUP_EXE.to_string()]);
        assert_eq!(
            files_to_remove(None),
            vec![LAUNCHER_EXE.to_string(), "retrora-helper.dll".to_string(), SETUP_EXE.to_string()]
        );
    }

    #[test]
    fn upgrades_drop_files_the_new_version_no_longer_ships() {
        let previous = vec!["Retrora.exe".to_string(), "old.dll".to_string(), r"..\x".to_string()];
        let current = installed_file_names(&["retrora.exe", "retrora-helper.dll"]);
        assert_eq!(current, vec!["retrora.exe".to_string(), "retrora-helper.dll".to_string(), SETUP_EXE.to_string()]);
        assert_eq!(stale_files(&previous, &current), vec!["old.dll".to_string()]);
    }

    #[test]
    fn sizes_round_up_to_whole_kilobytes() {
        assert_eq!(size_kb(0), 0);
        assert_eq!(size_kb(1), 1);
        assert_eq!(size_kb(1024), 1);
        assert_eq!(size_kb(1025), 2);
        assert_eq!(size_kb(u64::MAX), u32::MAX);
    }

    #[test]
    fn install_dates_are_yyyymmdd() {
        assert_eq!(install_date(0), "19700101");
        assert_eq!(install_date(951_782_400), "20000229");
        assert_eq!(install_date(1_791_590_400), "20261010");
    }

    #[test]
    fn the_uninstall_entry_has_every_value_installed_apps_reads() {
        let dir = PathBuf::from(r"D:\Retrora");
        let entry = UninstallEntry {
            dir: &dir,
            version: "0.1.0",
            size_bytes: 2048,
            date: "20261009".into(),
            files: vec!["Retrora.exe".into(), SETUP_EXE.into()],
            shortcuts: vec![PathBuf::from(r"C:\Users\p\Desktop\Retrora.lnk")],
        };
        let values = uninstall_values(&entry);
        let get = |name: &str| values.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone());
        assert_eq!(get("DisplayName"), Some(RegValue::Text("Retrora".into())));
        assert_eq!(get("Publisher"), Some(RegValue::Text("Navuryx".into())));
        assert_eq!(get("DisplayVersion"), Some(RegValue::Text("0.1.0".into())));
        assert_eq!(get("DisplayIcon"), Some(RegValue::Text(r"D:\Retrora\Retrora.exe,0".into())));
        assert_eq!(get("InstallLocation"), Some(RegValue::Text(r"D:\Retrora".into())));
        assert_eq!(get("UninstallString"), Some(RegValue::Text(r#""D:\Retrora\RetroraSetup.exe" --uninstall"#.into())));
        assert_eq!(get("EstimatedSize"), Some(RegValue::Number(2)));
        assert_eq!(get(FILES_VALUE), Some(RegValue::List(vec!["Retrora.exe".into(), SETUP_EXE.into()])));
        assert_eq!(get(SHORTCUTS_VALUE), Some(RegValue::List(vec![r"C:\Users\p\Desktop\Retrora.lnk".into()])));
        assert!(UNINSTALL_KEY.starts_with(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\"));
    }

    #[test]
    fn the_uninstaller_moves_out_of_the_folder_it_deletes() {
        let dir = Path::new(r"D:\Retrora");
        assert!(needs_relaunch_for_uninstall(Path::new(r"D:\Retrora\RetroraSetup.exe"), dir, false));
        assert!(!needs_relaunch_for_uninstall(Path::new(r"D:\Retrora\RetroraSetup.exe"), dir, true));
        assert!(!needs_relaunch_for_uninstall(Path::new(r"C:\Temp\RetroraUninstall.exe"), dir, false));
    }

    #[test]
    fn arguments_parse() {
        let parse = |a: &[&str]| parse_args(a.iter().map(|s| s.to_string()));
        assert_eq!(parse(&[]).unwrap(), Args::default());
        let silent = parse(&["--silent", "--dir", r"D:\R", "--no-desktop", "--no-start-menu", "--no-launch"]).unwrap();
        assert!(silent.silent && !silent.uninstall);
        assert_eq!(silent.dir, Some(PathBuf::from(r"D:\R")));
        assert!(!silent.desktop_shortcut && !silent.start_menu_shortcut && !silent.launch_when_done);
        let uninstall = parse(&["--UNINSTALL", "--relaunched"]).unwrap();
        assert!(uninstall.uninstall && uninstall.relaunched);
        assert!(parse(&["--dir"]).is_err());
        assert!(parse(&["--bogus"]).is_err());
    }
}
