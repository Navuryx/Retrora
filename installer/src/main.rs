#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("Retrora Setup is a Windows installer.");

mod generated {
    include!(concat!(env!("OUT_DIR"), "/generated.rs"));
}
mod install;
mod plan;
mod system;
#[allow(dead_code)]
#[path = "../../src/theme.rs"]
mod theme;
mod ui;

use std::path::PathBuf;
use std::process::ExitCode;

use plan::{Args, Folders, Options};

fn tell(problem: &str) {
    eprintln!("{problem}");
    rfd::MessageDialog::new()
        .set_title("Retrora Setup")
        .set_description(problem)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

fn options_from(args: &Args, dir: PathBuf) -> Options {
    Options {
        desktop_shortcut: args.desktop_shortcut,
        start_menu_shortcut: args.start_menu_shortcut,
        launch_when_done: args.launch_when_done,
        ..Options::new(dir)
    }
}

fn run_window(app: ui::SetupApp) -> ExitCode {
    match ui::run(app) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tell(&format!("Retrora Setup could not open its window: {e}"));
            ExitCode::FAILURE
        }
    }
}

fn silent_result(result: Result<install::Outcome, String>) -> ExitCode {
    match result {
        Ok(outcome) => {
            for note in outcome.notes {
                eprintln!("{note}");
            }
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("{problem}");
            ExitCode::FAILURE
        }
    }
}

fn uninstall(args: &Args, folders: Folders) -> ExitCode {
    let registered = system::read_install_location();
    let me = std::env::current_exe().ok();
    let dir = args
        .dir
        .clone()
        .or_else(|| registered.clone())
        .or_else(|| me.as_ref().and_then(|m| m.parent().map(PathBuf::from)));
    let Some(dir) = dir else {
        tell("Retrora is not installed for this Windows account.");
        return ExitCode::FAILURE;
    };
    if let Some(me) = &me {
        if plan::needs_relaunch_for_uninstall(me, &dir, args.relaunched) {
            match system::relaunch_from_temp(&dir, args.silent) {
                Ok(()) => return ExitCode::SUCCESS,
                Err(problem) => tell(&problem),
            }
        }
    }
    let code = if args.silent {
        silent_result(install::uninstall(&dir, &folders, install::RemoveData::default(), &mut |_, _| {}))
    } else {
        run_window(ui::SetupApp::new(ui::Mode::Uninstall, options_from(args, dir), folders, registered))
    };
    if args.relaunched {
        if let Some(me) = &me {
            system::delete_after_exit(me);
        }
    }
    code
}

fn main() -> ExitCode {
    let args = match plan::parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(problem) => {
            tell(&format!("{problem}\n\nOptions: --dir <folder>, --no-desktop, --no-start-menu, --no-launch, --silent, --uninstall"));
            return ExitCode::from(2);
        }
    };
    let folders = Folders::current();
    if args.uninstall {
        return uninstall(&args, folders);
    }
    let registered = system::read_install_location();
    let dir = args.dir.clone().or_else(|| registered.clone()).unwrap_or_else(|| plan::default_install_dir(&folders));
    let options = options_from(&args, dir);
    if args.silent {
        return silent_result(install::install(&options, &folders, generated::PAYLOAD, generated::PAYLOAD_VERSION, &mut |_, _| {}));
    }
    run_window(ui::SetupApp::new(ui::Mode::Install, options, folders, registered))
}
