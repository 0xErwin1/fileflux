//! "Open as Administrator": the pure parts. The launch command lines, the
//! environment allowlist, the polkit policy check, the claim-skip decision,
//! the menu offer, the refusals and the exit mapping. pkexec is never run
//! here.

use std::error::Error;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use fileflux::cli::{self, CliError, Command, Flags, INHERIT_ENV_FLAG, INHERITED_ENV_NAMES};
use fileflux::core::Location;
use fileflux::core::admin::{
    self, BANNER, Launch, LaunchError, NEW_INSTANCE_FLAG, Refusal, claims_session_name,
    env_changes, exit_notice, home_in_passwd, inherited_env, invoking_home, launcher_of,
    policy_allows, policy_candidates, refusal, root_env_changes, row_offered, window_title,
};

type TestResult = Result<(), Box<dyn Error>>;

fn os(text: &str) -> OsString {
    OsString::from(text)
}

fn launch(policy_installed: bool, display: Option<&str>, xauthority: Option<&str>) -> Launch {
    Launch {
        pkexec: PathBuf::from("/usr/bin/pkexec"),
        launcher: PathBuf::from("/opt/ff/bin/fileflux"),
        env: PathBuf::from("/usr/bin/env"),
        policy_installed,
        display: display.map(os),
        xauthority: xauthority.map(os),
        inherited: Vec::new(),
    }
}

#[test]
fn with_the_policy_installed_pkexec_runs_the_launcher_with_no_environment() -> TestResult {
    let argv =
        launch(true, Some(":0"), Some("/home/u/.Xauthority")).argv(Path::new("/srv/data"))?;
    assert_eq!(
        argv,
        [
            "/usr/bin/pkexec",
            "/opt/ff/bin/fileflux",
            "--new-instance",
            "--",
            "/srv/data"
        ]
        .map(os)
    );
    Ok(())
}

#[test]
fn without_the_policy_only_display_and_xauthority_are_passed_through_env() -> TestResult {
    let argv = launch(false, Some(":1"), Some("/run/user/1000/xauth_x")).argv(Path::new("/srv"))?;
    assert_eq!(
        argv,
        [
            "/usr/bin/pkexec",
            "/usr/bin/env",
            "DISPLAY=:1",
            "XAUTHORITY=/run/user/1000/xauth_x",
            "/opt/ff/bin/fileflux",
            "--new-instance",
            "--",
            "/srv"
        ]
        .map(os)
    );
    Ok(())
}

#[test]
fn a_missing_or_empty_display_variable_is_skipped() -> TestResult {
    let only_display = launch(false, Some(":0"), None).argv(Path::new("/a"))?;
    assert_eq!(
        only_display,
        [
            "/usr/bin/pkexec",
            "/usr/bin/env",
            "DISPLAY=:0",
            "/opt/ff/bin/fileflux",
            "--new-instance",
            "--",
            "/a"
        ]
        .map(os)
    );
    let none = launch(false, None, Some("")).argv(Path::new("/a"))?;
    assert_eq!(
        none,
        [
            "/usr/bin/pkexec",
            "/usr/bin/env",
            "/opt/ff/bin/fileflux",
            "--new-instance",
            "--",
            "/a"
        ]
        .map(os)
    );
    Ok(())
}

#[test]
fn the_session_bus_wayland_and_runtime_dir_are_never_passed() -> TestResult {
    for policy in [true, false] {
        let argv = launch(policy, Some(":0"), Some("/x")).argv(Path::new("/a"))?;
        let text: Vec<String> = argv
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        for banned in [
            "DBUS_SESSION_BUS_ADDRESS",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
        ] {
            assert!(!text.iter().any(|arg| arg.contains(banned)), "{banned}");
        }
    }
    Ok(())
}

#[test]
fn a_folder_with_spaces_or_a_leading_dash_is_one_argument_after_the_separator() -> TestResult {
    for folder in ["/srv/my docs", "/srv/-rf", "/srv/a;b $(x)"] {
        let argv = launch(true, None, None).argv(Path::new(folder))?;
        assert_eq!(argv.last(), Some(&os(folder)));
        assert_eq!(argv.iter().rev().nth(1), Some(&os("--")));
    }
    // A relative path could be read as an option: refused.
    assert!(launch(true, None, None).argv(Path::new("-rf")).is_err());
    assert!(launch(true, None, None).argv(Path::new("rel")).is_err());
    Ok(())
}

#[test]
fn the_nix_wrapper_name_maps_back_to_the_wrapper() {
    assert_eq!(
        launcher_of(Path::new("/nix/store/x/bin/.fileflux-wrapped")),
        PathBuf::from("/nix/store/x/bin/fileflux")
    );
    assert_eq!(
        launcher_of(Path::new("/nix/store/x/bin/.fileflux-nightly-wrapped")),
        PathBuf::from("/nix/store/x/bin/fileflux-nightly")
    );
    assert_eq!(
        launcher_of(Path::new("/usr/bin/fileflux")),
        PathBuf::from("/usr/bin/fileflux")
    );
}

#[test]
fn the_policy_counts_only_when_it_names_this_launcher_and_allows_the_gui() {
    let policy = |path: &str, gui: &str| {
        format!(
            "<annotate key=\"org.freedesktop.policykit.exec.path\">{path}</annotate>\n\
             <annotate key=\"org.freedesktop.policykit.exec.allow_gui\">{gui}</annotate>"
        )
    };
    let launcher = Path::new("/opt/ff/bin/fileflux");
    assert!(policy_allows(
        &policy("/opt/ff/bin/fileflux", "true"),
        launcher
    ));
    assert!(!policy_allows(
        &policy("/usr/bin/fileflux", "true"),
        launcher
    ));
    assert!(!policy_allows(
        &policy("/opt/ff/bin/fileflux", "false"),
        launcher
    ));
    assert!(!policy_allows("", launcher));
}

#[test]
fn a_channel_launcher_looks_for_its_own_policy_file() {
    let found = policy_candidates(Path::new("/nix/store/x/bin/fileflux-nightly"));
    assert!(!found.is_empty());
    for candidate in &found {
        assert_eq!(
            candidate.file_name().and_then(|name| name.to_str()),
            Some("dev.fileflux.open-as-admin-nightly.policy"),
            "{candidate:?}"
        );
    }
    // The wrapped Nix name and a name that is no channel.
    assert_eq!(
        policy_candidates(Path::new("/x/bin/.fileflux-nightly-wrapped")),
        found
    );
    for plain in ["/x/bin/fileflux", "/x/bin/other", "/x/bin/fileflux-.."] {
        let files: Vec<_> = policy_candidates(Path::new(plain))
            .iter()
            .filter_map(|c| c.file_name().map(ToOwned::to_owned))
            .collect();
        assert!(
            files
                .iter()
                .all(|f| f == "dev.fileflux.open-as-admin.policy"),
            "{plain}: {files:?}"
        );
    }
}

#[test]
fn the_policy_is_looked_for_only_where_polkitd_reads_actions() {
    let found = policy_candidates(Path::new("/nix/store/x/bin/fileflux"));
    assert!(
        found.contains(&PathBuf::from(
            "/usr/share/polkit-1/actions/dev.fileflux.open-as-admin.policy"
        )),
        "{found:?}"
    );
    assert!(
        found.contains(&PathBuf::from(
            "/run/current-system/sw/share/polkit-1/actions/dev.fileflux.open-as-admin.policy"
        )),
        "{found:?}"
    );
    for candidate in &found {
        let text = candidate.to_string_lossy();
        assert!(!text.starts_with("/nix/store"), "{text}");
        assert!(!text.contains(".."), "{text}");
        assert!(!text.contains("/bin/"), "{text}");
        assert!(text.contains("polkit-1/actions"), "{text}");
    }
}

#[test]
fn the_root_title_and_the_banner_text() {
    assert_eq!(
        window_title("Docs — Fileflux", true),
        "Docs — Fileflux (root)"
    );
    assert_eq!(window_title("Docs — Fileflux", false), "Docs — Fileflux");
    assert_eq!(
        BANNER,
        "Running as administrator — changes affect the whole system"
    );
}

#[test]
fn the_single_instance_name_is_claimed_only_by_a_normal_user_launch() {
    assert!(claims_session_name(false, false));
    assert!(!claims_session_name(true, false), "--new-instance");
    assert!(!claims_session_name(false, true), "uid 0");
    assert!(!claims_session_name(true, true));
}

#[test]
fn new_instance_is_a_flag_not_a_path() -> TestResult {
    let args = |list: &[&str]| list.iter().map(|a| os(a)).collect::<Vec<_>>();
    let (command, new_instance) =
        cli::parse_with_flags(args(&[NEW_INSTANCE_FLAG, "--", "/srv/-odd"]))?;
    assert!(new_instance);
    assert_eq!(command, Command::Open(vec![PathBuf::from("/srv/-odd")]));
    let (command, new_instance) = cli::parse_with_flags(args(&["/srv"]))?;
    assert!(!new_instance);
    assert_eq!(command, Command::Open(vec![PathBuf::from("/srv")]));
    assert!(cli::USAGE.contains(NEW_INSTANCE_FLAG));
    // The inherited-environment option is documented too, with every name
    // it accepts.
    assert!(cli::USAGE.contains(INHERIT_ENV_FLAG));
    for name in INHERITED_ENV_NAMES {
        assert!(cli::USAGE.contains(name), "{name}");
    }
    Ok(())
}

#[test]
fn both_launch_paths_carry_the_inherited_directories_before_the_separator() -> TestResult {
    let mut policy = launch(true, Some(":0"), None);
    policy.inherited = vec![
        ("HOME".to_owned(), os("/home/u")),
        ("XDG_CONFIG_HOME".to_owned(), os("/home/u/.config")),
    ];
    assert_eq!(
        policy.argv(Path::new("/srv"))?,
        [
            "/usr/bin/pkexec",
            "/opt/ff/bin/fileflux",
            "--new-instance",
            "--inherit-env",
            "HOME=/home/u",
            "--inherit-env",
            "XDG_CONFIG_HOME=/home/u/.config",
            "--",
            "/srv"
        ]
        .map(os)
    );
    let mut fallback = launch(false, Some(":0"), Some("/x"));
    fallback.inherited = policy.inherited.clone();
    assert_eq!(
        fallback.argv(Path::new("/srv"))?,
        [
            "/usr/bin/pkexec",
            "/usr/bin/env",
            "DISPLAY=:0",
            "XAUTHORITY=/x",
            "/opt/ff/bin/fileflux",
            "--new-instance",
            "--inherit-env",
            "HOME=/home/u",
            "--inherit-env",
            "XDG_CONFIG_HOME=/home/u/.config",
            "--",
            "/srv"
        ]
        .map(os)
    );
    Ok(())
}

#[test]
fn the_carried_directories_parse_back_from_the_command_line() -> TestResult {
    let mut policy = launch(true, None, None);
    policy.inherited = vec![
        ("HOME".to_owned(), os("/home/u")),
        ("XDG_CACHE_HOME".to_owned(), os("/home/u/.cache")),
    ];
    let argv = policy.argv(Path::new("/srv/my docs"))?;
    let (command, flags) = cli::parse_invocation(argv.iter().skip(2).cloned())?;
    assert_eq!(command, Command::Open(vec![PathBuf::from("/srv/my docs")]));
    assert!(flags.new_instance);
    assert_eq!(flags.inherited, policy.inherited);
    Ok(())
}

#[test]
fn inherited_env_keeps_the_fixed_order_and_skips_empty_values() {
    let vars = |name: &str| match name {
        "XDG_CACHE_HOME" => Some(os("")),
        "HOME" => Some(os("/home/u")),
        "XDG_CONFIG_HOME" => Some(os("/home/u/.config")),
        _ => None,
    };
    assert_eq!(
        inherited_env(vars),
        vec![
            ("HOME".to_owned(), os("/home/u")),
            ("XDG_CONFIG_HOME".to_owned(), os("/home/u/.config")),
        ]
    );
    // Nothing set in the environment carries nothing over.
    assert_eq!(inherited_env(|_| None), Vec::new());
}

#[test]
fn env_changes_reports_only_what_the_process_environment_differs_in() {
    let current = |name: &str| match name {
        "HOME" => Some(os("/root")),
        "XDG_CONFIG_HOME" => Some(os("/home/u/.config")),
        _ => None,
    };
    let inherited = vec![
        ("HOME".to_owned(), os("/home/u")),
        ("XDG_CONFIG_HOME".to_owned(), os("/home/u/.config")),
        ("XDG_STATE_HOME".to_owned(), os("/home/u/.local/state")),
    ];
    // A different value and an unset variable are changes; an equal value
    // is not.
    assert_eq!(
        env_changes(&inherited, current),
        vec![
            ("HOME".to_owned(), os("/home/u")),
            ("XDG_STATE_HOME".to_owned(), os("/home/u/.local/state")),
        ]
    );
    let same = |name: &str| match name {
        "HOME" => Some(os("/home/u")),
        "XDG_CONFIG_HOME" => Some(os("/home/u/.config")),
        "XDG_STATE_HOME" => Some(os("/home/u/.local/state")),
        _ => None,
    };
    assert_eq!(env_changes(&inherited, same), Vec::new());
}

#[test]
fn repeated_inherit_env_names_are_refused_and_a_carried_home_converges() {
    let duplicate = |list: &[&str]| list.iter().map(|a| os(a)).collect::<Vec<_>>();
    assert_eq!(
        cli::parse_invocation(duplicate(&[
            "--inherit-env",
            "HOME=/a",
            "--inherit-env",
            "HOME=/b"
        ])),
        Err(CliError::DuplicateInheritEnv("HOME".to_owned()))
    );
    assert_eq!(
        cli::parse_invocation(duplicate(&[
            "--inherit-env",
            "HOME=/a",
            "--inherit-env",
            "HOME=/a"
        ])),
        Err(CliError::DuplicateInheritEnv("HOME".to_owned()))
    );
    // One carried value settles in a single round: the re-run sees its
    // environment already matching and never re-runs again.
    let carried = vec![("HOME".to_owned(), os("/home/u"))];
    let root = |name: &str| (name == "HOME").then(|| os("/root"));
    let changes = root_env_changes(&carried, root, None);
    assert_eq!(changes, carried);
    let inherited_env = |name: &str| (name == "HOME").then(|| os("/home/u"));
    assert_eq!(root_env_changes(&carried, inherited_env, None), Vec::new());
}

#[test]
fn root_env_changes_keeps_a_carried_home_over_the_one_passwd_names() {
    let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                  u:x:1000:1000:U:/home/u:/bin/bash\n";
    // pkexec kept HOME=/root but the launcher carried the user's custom one:
    // the carried value is what gets set, once.
    let carried = vec![("HOME".to_owned(), os("/srv/custom-home"))];
    let pkexec = |name: &str| match name {
        "HOME" => Some(os("/root")),
        "PKEXEC_UID" => Some(os("1000")),
        _ => None,
    };
    assert_eq!(
        root_env_changes(&carried, pkexec, Some(passwd)),
        vec![("HOME".to_owned(), os("/srv/custom-home"))]
    );
    // The re-run sees the carried value already in its environment: no
    // further change, so passwd's home never replaces it.
    let rerun = |name: &str| match name {
        "HOME" => Some(os("/srv/custom-home")),
        "PKEXEC_UID" => Some(os("1000")),
        _ => None,
    };
    assert_eq!(root_env_changes(&carried, rerun, Some(passwd)), Vec::new());
    // A terminal launch carries nothing: the invoking user's home comes
    // from passwd.
    let sudo = |name: &str| match name {
        "HOME" => Some(os("/root")),
        "SUDO_UID" => Some(os("1000")),
        _ => None,
    };
    assert_eq!(
        root_env_changes(&[], sudo, Some(passwd)),
        vec![("HOME".to_owned(), os("/home/u"))]
    );
    // No passwd to read or no elevation uid: nothing to change.
    let plain_root = |name: &str| (name == "HOME").then(|| os("/root"));
    assert_eq!(root_env_changes(&[], plain_root, Some(passwd)), Vec::new());
    assert_eq!(root_env_changes(&[], sudo, None), Vec::new());
}

#[test]
fn invoking_home_reads_the_elevating_uid_from_passwd() {
    let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                  u:x:1000:1000:U:/home/u:/bin/bash\n\
                  other:x:1234:1234:Other:/home/other:/bin/sh\n\
                  svc:x:998:998:::/usr/sbin/nologin\n";
    // pkexec's uid wins over sudo's.
    let both = |name: &str| match name {
        "PKEXEC_UID" => Some(os("1234")),
        "SUDO_UID" => Some(os("1000")),
        _ => None,
    };
    assert_eq!(
        invoking_home(both, passwd),
        Some(("HOME".to_owned(), os("/home/other")))
    );
    let sudo = |name: &str| (name == "SUDO_UID").then(|| os("1000"));
    assert_eq!(
        invoking_home(sudo, passwd),
        Some(("HOME".to_owned(), os("/home/u")))
    );
    // No elevation uid recorded, a non-numeric one, a uid passwd does not
    // know, or an empty home field: no home to inherit.
    assert_eq!(invoking_home(|_| None, passwd), None);
    let malformed = |name: &str| (name == "PKEXEC_UID").then(|| os("admin"));
    assert_eq!(invoking_home(malformed, passwd), None);
    let unknown = |name: &str| (name == "SUDO_UID").then(|| os("42"));
    assert_eq!(invoking_home(unknown, passwd), None);
    let service = |name: &str| (name == "SUDO_UID").then(|| os("998"));
    assert_eq!(invoking_home(service, passwd), None);
}

#[test]
fn home_in_passwd_reads_the_home_field_of_the_uid() {
    let passwd = "root:x:0:0:root:/root:/bin/bash\n\
                  u:x:1000:1000:U:/home/u:/bin/bash\n\
                  svc:x:998:998:::/usr/sbin/nologin\n\
                  broken:x:999:999\n";
    assert_eq!(home_in_passwd(passwd, 0), Some(PathBuf::from("/root")));
    assert_eq!(home_in_passwd(passwd, 1000), Some(PathBuf::from("/home/u")));
    // An empty home field, a malformed line, an unknown uid or an empty
    // table give nothing.
    assert_eq!(home_in_passwd(passwd, 998), None);
    assert_eq!(home_in_passwd(passwd, 999), None);
    assert_eq!(home_in_passwd(passwd, 42), None);
    assert_eq!(home_in_passwd("", 0), None);
}

#[test]
fn parse_invocation_carries_or_refuses_the_inherit_env_pairs() -> TestResult {
    let args = |list: &[&str]| list.iter().map(|a| os(a)).collect::<Vec<_>>();
    let (command, flags) = cli::parse_invocation(args(&[
        "--inherit-env",
        "HOME=/home/u",
        "--new-instance",
        "--inherit-env",
        "XDG_DATA_HOME=/home/u/.local/share",
        "--",
        "/srv/-odd",
    ]))?;
    assert_eq!(command, Command::Open(vec![PathBuf::from("/srv/-odd")]));
    assert_eq!(
        flags,
        Flags {
            new_instance: true,
            inherited: vec![
                ("HOME".to_owned(), os("/home/u")),
                ("XDG_DATA_HOME".to_owned(), os("/home/u/.local/share")),
            ]
        }
    );
    // A name outside the allowlist, no '=', or no NAME=VALUE at all, is
    // refused.
    assert_eq!(
        cli::parse_invocation(args(&["--inherit-env", "PATH=/x"])),
        Err(CliError::InvalidInheritEnv("PATH=/x".to_owned()))
    );
    assert_eq!(
        cli::parse_invocation(args(&["--inherit-env", "HOME"])),
        Err(CliError::InvalidInheritEnv("HOME".to_owned()))
    );
    assert_eq!(
        cli::parse_invocation(args(&["--inherit-env"])),
        Err(CliError::InvalidInheritEnv(INHERIT_ENV_FLAG.to_owned()))
    );
    // The message names every accepted name.
    let message = CliError::InvalidInheritEnv("PATH=/x".to_owned()).to_string();
    for name in INHERITED_ENV_NAMES {
        assert!(message.contains(name), "{message}");
    }
    // After the separator the pair is a path.
    let (command, flags) = cli::parse_invocation(args(&["--", "--inherit-env"]))?;
    assert_eq!(command, Command::Open(vec![PathBuf::from("--inherit-env")]));
    assert_eq!(flags.inherited, Vec::new());
    Ok(())
}

#[test]
fn the_row_is_offered_on_one_folder_or_the_empty_space_of_a_directory_unless_root() {
    let here = Location::Directory(PathBuf::from("/srv"));
    let folder = [(PathBuf::from("/srv/a"), true)];
    let file = [(PathBuf::from("/srv/f"), false)];
    let two = [
        (PathBuf::from("/srv/a"), true),
        (PathBuf::from("/srv/b"), true),
    ];
    assert!(row_offered(false, &here, &folder));
    assert!(row_offered(false, &here, &[]));
    assert!(!row_offered(false, &here, &file));
    assert!(!row_offered(false, &here, &two));
    assert!(!row_offered(true, &here, &folder), "hidden as root");
    assert!(!row_offered(true, &here, &[]), "hidden as root");
    for other in [
        Location::Trash,
        Location::Recent,
        Location::Search {
            root: PathBuf::from("/srv"),
            query: "x".into(),
        },
        Location::Usage {
            root: PathBuf::from("/srv"),
        },
    ] {
        assert!(!row_offered(false, &other, &[]), "{other:?}");
    }
}

#[test]
fn non_local_places_are_refused_with_a_reason() {
    let remote = |path: &Path| path.starts_with("/run/user/1000/gvfs");
    assert_eq!(refusal(&Location::Trash, remote), Some(Refusal::NotAFolder));
    assert_eq!(
        refusal(&Location::Recent, remote),
        Some(Refusal::NotAFolder)
    );
    assert_eq!(
        refusal(
            &Location::Directory(PathBuf::from("/run/user/1000/gvfs/mtp:host=x")),
            remote
        ),
        Some(Refusal::Remote)
    );
    assert_eq!(
        refusal(&Location::Directory(PathBuf::from("/srv")), remote),
        None
    );
    assert!(
        Refusal::Remote
            .to_string()
            .contains("Open as Administrator")
    );
}

#[test]
fn an_exit_notice_is_neutral_about_who_ended() {
    assert_eq!(exit_notice(Some(0)), None);
    assert_eq!(exit_notice(None), None);
    for code in [126, 127, 3] {
        let notice = exit_notice(Some(code)).unwrap_or_default();
        assert!(
            notice.starts_with("The administrator instance could not start"),
            "{notice}"
        );
        assert!(notice.contains(&format!("exit {code}")), "{notice}");
    }
}

#[test]
fn a_launcher_with_an_equals_sign_is_refused_for_the_env_fallback_only() {
    let mut odd = launch(false, Some(":0"), None);
    odd.launcher = PathBuf::from("/opt/a=b/bin/fileflux");
    assert_eq!(
        odd.argv(Path::new("/srv")),
        Err(LaunchError::LauncherHasEquals)
    );
    assert!(LaunchError::LauncherHasEquals.to_string().contains('='));
    odd.policy_installed = true;
    assert!(odd.argv(Path::new("/srv")).is_ok());
}

#[test]
fn a_policy_path_is_compared_as_the_exact_string() {
    let policy = |path: &str| {
        format!(
            "<annotate key=\"org.freedesktop.policykit.exec.path\">{path}</annotate>\
             <annotate key=\"org.freedesktop.policykit.exec.allow_gui\">true</annotate>"
        )
    };
    let launcher = Path::new("/opt/ff/bin/fileflux");
    assert!(!policy_allows(&policy("/opt/ff/bin/./fileflux"), launcher));
    assert!(!policy_allows(&policy("/opt/ff/bin//fileflux"), launcher));
    assert!(!policy_allows(&policy(" /opt/ff/bin/fileflux"), launcher));
    assert!(policy_allows(&policy("/opt/ff/bin/fileflux"), launcher));
}

#[test]
fn only_real_remote_mounts_are_remote_and_local_fuseblk_is_not() {
    let table = b"/dev/sda1 / ext4 rw 0 0\n\
/dev/sdb1 /mnt/ntfs fuseblk rw 0 0\n\
me@host:/ /mnt/remote fuse.sshfs rw 0 0\n\
x /mnt/my\\040share fuse rw 0 0\n\
gvfsd-fuse /run/user/1000/gvfs fuse.gvfsd-fuse rw 0 0\n";
    let remote = |path: &str| admin::remote_in(table, Path::new(path));
    assert!(!remote("/home/me"));
    assert!(!remote("/mnt/ntfs/dir"));
    assert!(remote("/mnt/remote/dir"));
    assert!(remote("/mnt/my share/x"));
    assert!(remote("/run/user/1000/gvfs/mtp:host=x/DCIM"));
}

#[test]
fn launch_errors_say_what_is_missing() {
    assert!(LaunchError::Pkexec.to_string().contains("pkexec"));
    let _ = admin::NEW_INSTANCE_FLAG;
}

/// `nix/binary.nix` rewrites each policy's action id and `exec.path` with
/// `substitute --replace-fail`; a literal that drifts on either side breaks
/// the nightly build or ships an action whose path matches nothing.
#[test]
fn the_nix_substitution_targets_appear_exactly_once_in_the_shipped_policies()
-> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let nix = std::fs::read_to_string(root.join("nix/binary.nix"))?;
    let cases = [
        (
            "packaging/dev.fileflux.owner-helper.policy",
            [
                "id=\"dev.fileflux.change-owner\"",
                "/usr/bin/fileflux-owner-helper",
            ],
        ),
        (
            "packaging/dev.fileflux.open-as-admin.policy",
            ["id=\"dev.fileflux.open-as-admin\"", "/usr/bin/fileflux<"],
        ),
    ];
    for (file, literals) in cases {
        let policy = std::fs::read_to_string(root.join(file))?;
        for literal in literals {
            assert_eq!(policy.matches(literal).count(), 1, "{literal} in {file}");
            let target = literal.trim_end_matches('<');
            assert!(nix.contains(target), "nix/binary.nix substitutes {target}");
        }
    }
    Ok(())
}
