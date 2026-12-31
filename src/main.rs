//! The Fileflux binary: `fileflux [PATH]` opens the explorer window and
//! `fileflux IMAGE...` the image viewer.

mod explorer;
mod gui;
mod theme;
mod ui_automation;
mod viewer;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use fileflux::cli::{self, CliError, Command, Target};
use fileflux::core::child;
use fileflux::core::{admin, owner_helper};
use fileflux::dbus;

/// Exit status for a command line that cannot be honored.
const USAGE_ERROR: u8 = 2;

fn main() -> ExitCode {
    // Before any thread exists (Linux only): the Vulkan loader reads its driver
    // variables while it initialises, so the boot GPU's driver is chosen by
    // replacing this process with itself and one extra variable, never by
    // changing this process's environment. It must stay the first statement.
    #[cfg(target_os = "linux")]
    gpui_linux::select_vulkan_driver();

    match launch() {
        Ok(Launch::Window {
            paths,
            new_instance,
            inherited,
        }) => {
            // A root instance opens with the invoking user's HOME and XDG
            // directories, so its settings, favorites, session and Trash
            // are the user's and not root's own. An environment cannot
            // change in place (the crate denies `unsafe`), so this may
            // replace the process once more before the window opens and
            // before the start path resolves: `~` names the invoking
            // user's home, not root's.
            if let Some(code) = reexec_with_inherited_env(&inherited) {
                return code;
            }
            let (target, forward) = match open_targets(&paths) {
                Ok(targets) => targets,
                Err(error) => return usage_error(&error),
            };
            gui::init_logging();
            // Only the explorer is a single instance; a viewer launch stays
            // its own process, as before.
            // `--new-instance` and any root process stay out of it: the
            // administrator instance never forwards to or claims the
            // user's name.
            let claims = admin::claims_session_name(new_instance, owner_helper::is_root());
            let desktop = match &target {
                Target::Explorer(_) if claims => {
                    match dbus::claim(&dbus::Endpoint::Session, &forward) {
                        dbus::Role::Primary(primary) => Some(primary),
                        dbus::Role::Forwarded => return ExitCode::SUCCESS,
                        dbus::Role::Standalone => None,
                    }
                }
                Target::Explorer(_) | Target::Viewer(_) => None,
            };
            gui::open(target, desktop)
        }
        Ok(Launch::Done) => ExitCode::SUCCESS,
        Err(error) => usage_error(&error),
    }
}

/// Reports a command line that cannot be honored, pointing at the help.
fn usage_error(error: &CliError) -> ExitCode {
    eprintln!("fileflux: {error}");
    if error.suggests_help() {
        eprintln!("Try 'fileflux --help' for more information.");
    }
    ExitCode::from(USAGE_ERROR)
}

/// What the binary does after reading its command line.
enum Launch {
    /// Open the explorer or the viewer on `paths`, which resolve after the
    /// inherited environment is applied: a `~` is the invoking user's.
    Window {
        paths: Vec<PathBuf>,
        /// `--new-instance`: never forward to or claim the running one.
        new_instance: bool,
        /// Each `--inherit-env NAME=VALUE`: the invoking user's directories
        /// a root instance is opened with.
        inherited: Vec<(String, OsString)>,
    },
    /// Help or version was printed; no window opens.
    Done,
}

/// Resolves the command line's paths against the (inherited) `HOME` and
/// the current folder into what to open and what a running instance is
/// handed instead.
fn open_targets(paths: &[PathBuf]) -> Result<(Target, Vec<PathBuf>), CliError> {
    let home = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let resolved = cli::resolve(paths, std::env::current_dir, home.as_deref())?;
    for note in &resolved.notes {
        eprintln!("fileflux: {note}");
    }
    let forward = paths
        .iter()
        .map(|path| cli::absolute_path(path, std::env::current_dir, home.as_deref()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((resolved.target, forward))
}

/// As root, applies the invoking user's directories before the window
/// opens. The entries that differ from this process's environment are
/// handed to a re-run of this executable, with the same command line, and
/// this process ends with the re-run's exit code. The re-run keeps the
/// `--inherit-env` pairs, sees its environment already matching them and
/// does not re-run again — so a carried value (a custom `HOME`, say) is
/// never replaced by the one `/etc/passwd` names. A terminal launch
/// (`sudo fileflux`, `pkexec fileflux`) carries no pairs: the invoking
/// user's home comes from `PKEXEC_UID` or `SUDO_UID` through `/etc/passwd`.
/// `None` means no change was needed — or the re-run could not start, and
/// a warning was printed — and the window opens with the environment this
/// process already has.
fn reexec_with_inherited_env(inherited: &[(String, OsString)]) -> Option<ExitCode> {
    if !owner_helper::is_root() {
        return None;
    }
    // Reading passwd may fail on an odd system: then only carried entries
    // are applied.
    let passwd = std::fs::read_to_string("/etc/passwd").ok();
    let changes =
        admin::root_env_changes(inherited, |name| std::env::var_os(name), passwd.as_deref());
    if changes.is_empty() {
        return None;
    }
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("fileflux: could not find the running executable to re-run it");
        return None;
    };
    let mut rerun = child::command(exe);
    rerun.args(std::env::args_os().skip(1));
    for (name, value) in &changes {
        rerun.env(name, value);
    }
    let mut rerun = match rerun.spawn() {
        Ok(rerun) => rerun,
        Err(error) => {
            eprintln!(
                "fileflux: could not re-run with the invoking user's directories, \
                 opening with the current environment instead: {error}"
            );
            return None;
        }
    };
    match rerun.wait() {
        Ok(status) => Some(ExitCode::from(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        )),
        Err(error) => {
            eprintln!(
                "fileflux: could not wait for the re-run with the invoking \
                 user's directories: {error}"
            );
            None
        }
    }
}

fn launch() -> Result<Launch, CliError> {
    let (command, flags) = cli::parse_invocation(std::env::args_os().skip(1))?;
    match command {
        Command::Help => {
            print!("{}", cli::USAGE);
            Ok(Launch::Done)
        }
        Command::Version => {
            println!("fileflux {}", env!("CARGO_PKG_VERSION"));
            Ok(Launch::Done)
        }
        Command::Open(paths) => Ok(Launch::Window {
            paths,
            new_instance: flags.new_instance,
            inherited: flags.inherited,
        }),
    }
}
