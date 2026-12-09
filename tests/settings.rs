//! The settings and session files: the TOML round trip, tolerant loading,
//! atomic saving, session restore and the command-line decision. Every test
//! works in a fresh directory under the system temp directory and never
//! touches the user's real config or state directories.

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use fileflux::core::Location;
use fileflux::core::settings::{
    ArrangementPrefs, CategoryPref, DatePref, SESSION_VERSION, SETTINGS_VERSION, SaveOutcome,
    Session, SessionSplit, SessionTab, Settings, SizePref, SortDirPref, SortKeyPref, ViewMode,
    launch_uses_session, load_session, load_settings, merge_settings, restore_fallback,
    restore_session, save_session, save_session_ordered, save_settings, save_settings_ordered,
    session_path, settings_path,
};

/// A scratch directory removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fileflux-settings-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).expect("scratch directory is created");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn now() -> SystemTime {
    // 2026-11-18T12:00:00Z
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_794_657_600)
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("directory reads")
        .map(|entry| {
            entry
                .expect("entry reads")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

fn busy_arrangement() -> ArrangementPrefs {
    ArrangementPrefs {
        sort_key: SortKeyPref::Modified,
        sort_dir: SortDirPref::Descending,
        folders_first: false,
        natural: false,
        hide_hidden: true,
        kinds: vec![CategoryPref::Images, CategoryPref::Code],
        modified: Some(DatePref::Last7Days),
        size: Some(SizePref::From1To100Mb),
    }
}

#[test]
fn settings_round_trip_keeps_every_preference_and_a_non_utf8_favorite() {
    let scratch = Scratch::new("roundtrip");
    let path = scratch.path().join("fileflux/settings.toml");
    let non_utf8 = PathBuf::from(OsString::from_vec(b"/data/caf\xe9 \xff".to_vec()));

    let mut settings = Settings::default();
    settings.preferences.view = ViewMode::List;
    settings.preferences.arrangement = busy_arrangement();
    settings.preferences.sidebar_width = 333;
    settings.preferences.details_width = 411;
    settings.preferences.sidebar_collapsed = true;
    settings.preferences.details_open = false;
    settings.preferences.window_width = 1111;
    settings.preferences.window_height = 777;
    settings.favorites = vec![
        PathBuf::from("/home/u/Projects"),
        non_utf8.clone(),
        PathBuf::from("/srv/with \"quotes\" and \\ backslash"),
    ];

    save_settings(&path, &settings).expect("settings save");
    let loaded = load_settings(&path, now());

    assert_eq!(loaded.notice, None);
    assert!(loaded.writable);
    assert_eq!(loaded.value, settings);
    assert_eq!(loaded.value.favorites[1], non_utf8);
}

#[test]
fn session_round_trip_keeps_tabs_views_arrangements_and_the_active_index() {
    let scratch = Scratch::new("session-roundtrip");
    let path = scratch.path().join("session.toml");
    let non_utf8 = PathBuf::from(OsString::from_vec(b"/tmp/\xfe\xfe".to_vec()));
    let session = Session {
        version: SESSION_VERSION,
        active: 2,
        tabs: vec![
            SessionTab::directory(
                PathBuf::from("/home/u"),
                ViewMode::Grid,
                ArrangementPrefs::default(),
            ),
            SessionTab::directory(non_utf8, ViewMode::List, busy_arrangement()),
            SessionTab::trash(ViewMode::List, ArrangementPrefs::default()),
            SessionTab::recent(ViewMode::Grid, ArrangementPrefs::default()),
        ],
        split: None,
    };

    save_session(&path, &session).expect("session saves");
    let loaded = load_session(&path, now());

    assert_eq!(loaded.notice, None);
    assert_eq!(loaded.value, session);
}

#[test]
fn session_round_trip_keeps_the_split_and_both_panes_tabs() {
    let scratch = Scratch::new("session-split");
    let path = scratch.path().join("session.toml");
    let session = Session {
        version: SESSION_VERSION,
        active: 1,
        tabs: vec![tab(Path::new("/left/a")), tab(Path::new("/left/b"))],
        split: Some(SessionSplit {
            shown: true,
            focused: true,
            active: 2,
            tabs: vec![
                tab(Path::new("/right/a")),
                SessionTab::trash(ViewMode::Grid, ArrangementPrefs::default()),
                SessionTab::recent(ViewMode::List, busy_arrangement()),
            ],
        }),
    };

    save_session(&path, &session).expect("session saves");
    let loaded = load_session(&path, now());

    assert_eq!(loaded.notice, None);
    assert_eq!(loaded.value, session);
}

#[test]
fn a_session_without_a_split_writes_no_split_key() {
    let scratch = Scratch::new("session-nosplit");
    let path = scratch.path().join("session.toml");
    let session = Session {
        version: SESSION_VERSION,
        active: 0,
        tabs: vec![tab(Path::new("/only"))],
        split: None,
    };
    save_session(&path, &session).expect("session saves");
    let text = std::fs::read_to_string(&path).expect("file reads");
    assert!(!text.contains("split"), "{text}");
}

#[test]
fn a_version_two_file_without_split_data_loads_as_a_single_pane() {
    let scratch = Scratch::new("session-v2-plain");
    let path = scratch.path().join("session.toml");
    std::fs::write(
        &path,
        "version = 2\nactive = 1\n\n[[tabs]]\npath = \"/a\"\n\n[[tabs]]\npath = \"/b\"\n",
    )
    .expect("file writes");
    let loaded = load_session(&path, now());
    assert_eq!(loaded.notice, None);
    assert!(!loaded.migrated, "no migration for a plain v2 file");
    assert_eq!(loaded.value.version, 2);
    assert_eq!(loaded.value.split, None);
    let restored = restore_session(&loaded.value, None);
    assert_eq!(restored.tabs.len(), 2);
    assert_eq!(restored.active, 1);
    assert_eq!(restored.split, None);
}

#[test]
fn restore_brings_back_the_split_with_clamped_indexes() {
    let session = Session {
        version: SESSION_VERSION,
        active: 0,
        tabs: vec![tab(Path::new("/l"))],
        split: Some(SessionSplit {
            shown: true,
            focused: true,
            active: 9,
            tabs: vec![tab(Path::new("/r1")), tab(Path::new("relative"))],
        }),
    };
    let restored = restore_session(&session, Some(Path::new("/home/u")));
    let split = restored.split.expect("the split is restored");
    assert!(split.shown);
    assert!(split.focused);
    assert_eq!(split.active, 1, "clamped to the last tab of the pane");
    assert_eq!(
        split.tabs[0].location,
        Location::Directory(PathBuf::from("/r1"))
    );
    assert_eq!(
        split.tabs[1].location,
        Location::Directory(PathBuf::from("/home/u"))
    );
    assert_eq!(
        split.tabs[1].fell_back_from,
        Some(PathBuf::from("relative"))
    );
}

#[test]
fn a_split_without_tabs_restores_as_a_single_pane_and_a_hidden_one_stays_parked() {
    let empty = Session {
        version: SESSION_VERSION,
        active: 0,
        tabs: vec![tab(Path::new("/l"))],
        split: Some(SessionSplit {
            shown: true,
            focused: true,
            active: 0,
            tabs: Vec::new(),
        }),
    };
    assert_eq!(restore_session(&empty, None).split, None);

    let parked = Session {
        split: Some(SessionSplit {
            shown: false,
            focused: true,
            active: 0,
            tabs: vec![tab(Path::new("/r"))],
        }),
        ..empty
    };
    let split = restore_session(&parked, None)
        .split
        .expect("parked tabs stay");
    assert!(!split.shown);
    assert!(!split.focused, "a hidden pane cannot hold the focus");
}

#[test]
fn a_missing_file_loads_defaults_quietly_and_stays_writable() {
    let scratch = Scratch::new("missing");
    let loaded = load_settings(&scratch.path().join("settings.toml"), now());
    assert_eq!(loaded.value, Settings::default());
    assert_eq!(loaded.notice, None);
    assert!(loaded.writable);
    let loaded = load_session(&scratch.path().join("session.toml"), now());
    assert_eq!(loaded.value, Session::default());
    assert_eq!(loaded.notice, None);
}

#[test]
fn missing_keys_take_their_defaults_and_unknown_keys_are_ignored() {
    let scratch = Scratch::new("tolerant");
    let path = scratch.path().join("settings.toml");
    std::fs::write(
        &path,
        "version = 1\n\
         future_top_level = \"ignored\"\n\
         [preferences]\n\
         default_view = \"list\"\n\
         surprise = 7\n\
         [preferences.arrangement]\n\
         hide_hidden = true\n\
         [elsewhere]\n\
         x = 1\n",
    )
    .expect("fixture writes");

    let loaded = load_settings(&path, now());

    assert_eq!(loaded.notice, None);
    assert!(loaded.writable);
    let defaults = Settings::default();
    assert_eq!(loaded.value.preferences.view, ViewMode::List);
    assert!(loaded.value.preferences.arrangement.hide_hidden);
    assert_eq!(
        loaded.value.preferences.arrangement.sort_key,
        defaults.preferences.arrangement.sort_key
    );
    assert!(loaded.value.preferences.arrangement.folders_first);
    assert_eq!(
        loaded.value.preferences.sidebar_width,
        defaults.preferences.sidebar_width
    );
    assert_eq!(loaded.value.favorites, defaults.favorites);
    assert_eq!(loaded.value.version, SETTINGS_VERSION);
}

#[test]
fn an_empty_file_is_all_defaults() {
    let scratch = Scratch::new("empty");
    let path = scratch.path().join("settings.toml");
    std::fs::write(&path, "").expect("fixture writes");
    let loaded = load_settings(&path, now());
    assert_eq!(loaded.value, Settings::default());
    assert_eq!(loaded.notice, None);
}

#[test]
fn a_newer_version_loads_defaults_with_a_notice_and_is_never_overwritten() {
    let scratch = Scratch::new("newer");
    let path = scratch.path().join("settings.toml");
    let original = format!(
        "version = {}\nfavorites = [\"/kept\"]\n[preferences]\nnew_shape = [1, 2]\n",
        SETTINGS_VERSION + 1
    );
    std::fs::write(&path, &original).expect("fixture writes");

    let loaded = load_settings(&path, now());

    assert_eq!(loaded.value, Settings::default());
    assert!(!loaded.writable, "a newer file must not be overwritten");
    let notice = loaded.notice.expect("a notice is produced");
    assert!(notice.contains("newer"), "{notice}");
    assert!(notice.contains("settings.toml"), "{notice}");
    assert_eq!(
        std::fs::read_to_string(&path).expect("file reads"),
        original
    );
    assert_eq!(entries(scratch.path()), ["settings.toml"], "no aside copy");
}

#[test]
fn a_corrupt_file_loads_defaults_and_is_kept_aside_before_any_write() {
    let scratch = Scratch::new("corrupt");
    let path = scratch.path().join("settings.toml");
    std::fs::write(&path, "version = [[[ this is not toml").expect("fixture writes");

    let loaded = load_settings(&path, now());

    assert_eq!(loaded.value, Settings::default());
    assert!(loaded.writable);
    assert!(
        loaded.heal,
        "a kept-aside file is rewritten by the next save"
    );
    let notice = loaded.notice.expect("a notice is produced");
    assert!(
        notice.starts_with("Settings file was invalid; using defaults (kept as settings.toml.bad-"),
        "{notice}"
    );
    let aside: Vec<String> = entries(scratch.path())
        .into_iter()
        .filter(|name| name.starts_with("settings.toml.bad-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert!(notice.contains(&aside[0]), "{notice} names {aside:?}");
    assert_eq!(
        std::fs::read_to_string(scratch.path().join(&aside[0])).expect("aside reads"),
        "version = [[[ this is not toml"
    );

    // A later save replaces the original; the aside copy survives.
    save_settings(&path, &Settings::default()).expect("settings save");
    assert_eq!(
        std::fs::read_to_string(scratch.path().join(&aside[0])).expect("aside reads"),
        "version = [[[ this is not toml"
    );
    assert_eq!(load_settings(&path, now()).notice, None);
}

#[test]
fn wrongly_typed_values_count_as_corrupt_and_non_utf8_bytes_too() {
    let scratch = Scratch::new("types");
    let path = scratch.path().join("settings.toml");
    std::fs::write(
        &path,
        "version = 1\n[preferences]\nsidebar_width = \"wide\"\n",
    )
    .expect("fixture writes");
    let loaded = load_settings(&path, now());
    assert_eq!(loaded.value, Settings::default());
    assert!(loaded.notice.is_some());

    let session = scratch.path().join("session.toml");
    std::fs::write(&session, [0xff, 0xfe, 0x00]).expect("fixture writes");
    let loaded = load_session(&session, now());
    assert_eq!(loaded.value, Session::default());
    let notice = loaded.notice.expect("a notice is produced");
    assert!(notice.starts_with("Session file was invalid"), "{notice}");
    assert!(
        entries(scratch.path())
            .iter()
            .any(|name| name.starts_with("session.toml.bad-"))
    );
}

#[test]
fn saving_creates_directories_leaves_no_temporary_file_and_replaces_the_old_one() {
    let scratch = Scratch::new("atomic");
    let dir = scratch.path().join("a/b/fileflux");
    let path = dir.join("settings.toml");

    save_settings(&path, &Settings::default()).expect("first save");
    assert_eq!(entries(&dir), ["settings.toml"]);

    let mut changed = Settings::default();
    changed.favorites.push(PathBuf::from("/x"));
    save_settings(&path, &changed).expect("second save");
    assert_eq!(entries(&dir), ["settings.toml"]);
    assert_eq!(load_settings(&path, now()).value, changed);
}

#[test]
fn a_failed_save_reports_the_error_and_keeps_the_old_file() {
    let scratch = Scratch::new("failed-save");
    let path = scratch.path().join("settings.toml");
    save_settings(&path, &Settings::default()).expect("first save");
    let before = std::fs::read(&path).expect("file reads");

    // A directory where the file's parent should be makes the write fail.
    let blocked = path.join("nested/settings.toml");
    assert!(save_settings(&blocked, &Settings::default()).is_err());
    assert_eq!(std::fs::read(&path).expect("file reads"), before);
    assert_eq!(entries(scratch.path()), ["settings.toml"]);
}

#[test]
fn saved_files_are_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new("mode");
    let path = scratch.path().join("settings.toml");
    save_settings(&path, &Settings::default()).expect("settings save");
    let mode = std::fs::metadata(&path)
        .expect("metadata reads")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn paths_follow_the_xdg_variables_and_fall_back_to_home() {
    let home = OsString::from("/home/u");
    let xdg = OsString::from("/xdg/config");
    assert_eq!(
        settings_path(Some(&home), Some(&xdg)),
        Some(PathBuf::from("/xdg/config/fileflux/settings.toml"))
    );
    assert_eq!(
        settings_path(Some(&home), None),
        Some(PathBuf::from("/home/u/.config/fileflux/settings.toml"))
    );
    assert_eq!(
        settings_path(Some(&home), Some(&OsString::from("relative"))),
        Some(PathBuf::from("/home/u/.config/fileflux/settings.toml"))
    );
    assert_eq!(
        settings_path(Some(&home), Some(&OsString::new())),
        Some(PathBuf::from("/home/u/.config/fileflux/settings.toml"))
    );
    assert_eq!(settings_path(None, None), None);
    assert_eq!(
        settings_path(None, Some(&xdg)),
        Some(PathBuf::from("/xdg/config/fileflux/settings.toml"))
    );
    let state = OsString::from("/xdg/state");
    assert_eq!(
        session_path(Some(&home), Some(&state)),
        Some(PathBuf::from("/xdg/state/fileflux/session.toml"))
    );
    assert_eq!(
        session_path(Some(&home), None),
        Some(PathBuf::from("/home/u/.local/state/fileflux/session.toml"))
    );
}

fn tab(path: &Path) -> SessionTab {
    SessionTab::directory(
        path.to_path_buf(),
        ViewMode::List,
        ArrangementPrefs::default(),
    )
}

#[test]
fn restore_opens_every_saved_tab_in_order_without_touching_the_filesystem() {
    let session = Session {
        version: SESSION_VERSION,
        active: 1,
        tabs: vec![
            tab(Path::new("/fx-nonexistent/a")),
            tab(Path::new("/fx-nonexistent/gone/deeper/still")),
            SessionTab::trash(ViewMode::Grid, ArrangementPrefs::default()),
            SessionTab::recent(ViewMode::List, ArrangementPrefs::default()),
        ],
        split: None,
    };
    let restored = restore_session(&session, Some(Path::new("/home/u")));

    assert_eq!(restored.active, 1);
    let locations: Vec<Location> = restored
        .tabs
        .iter()
        .map(|tab| tab.location.clone())
        .collect();
    assert_eq!(
        locations,
        [
            Location::Directory(PathBuf::from("/fx-nonexistent/a")),
            Location::Directory(PathBuf::from("/fx-nonexistent/gone/deeper/still")),
            Location::Trash,
            Location::Recent,
        ]
    );
    assert!(restored.tabs.iter().all(|tab| tab.fell_back_from.is_none()));
    assert_eq!(restored.tabs[1].view, ViewMode::List);
}

#[test]
fn restore_replaces_only_a_relative_path_and_clamps_the_active_index() {
    let session = Session {
        version: SESSION_VERSION,
        active: 9,
        tabs: vec![tab(Path::new("/abs")), tab(Path::new("relative"))],
        split: None,
    };
    let restored = restore_session(&session, Some(Path::new("/home/u")));
    assert_eq!(restored.active, 1, "clamped to the last tab");
    assert_eq!(
        restored.tabs[0].location,
        Location::Directory(PathBuf::from("/abs"))
    );
    assert_eq!(
        restored.tabs[1].location,
        Location::Directory(PathBuf::from("/home/u"))
    );
    assert_eq!(
        restored.tabs[1].fell_back_from,
        Some(PathBuf::from("relative"))
    );
    let restored = restore_session(&session, None);
    assert_eq!(
        restored.tabs[1].location,
        Location::Directory(PathBuf::from("/"))
    );
}

#[test]
fn the_fallback_is_the_nearest_existing_ancestor_then_home_then_root() {
    let existing = [Path::new("/"), Path::new("/fx")];
    let is_dir = |path: &Path| existing.contains(&path);
    assert_eq!(
        restore_fallback(
            Path::new("/fx/gone/deeper"),
            Some(Path::new("/home/u")),
            is_dir
        ),
        PathBuf::from("/fx")
    );
    // The folder itself is never its own fallback.
    assert_eq!(
        restore_fallback(Path::new("/fx"), Some(Path::new("/home/u")), is_dir),
        PathBuf::from("/")
    );
    assert_eq!(
        restore_fallback(Path::new("/a/b"), Some(Path::new("/home/u")), |_| false),
        PathBuf::from("/home/u")
    );
    assert_eq!(
        restore_fallback(Path::new("/a/b"), None, |_| false),
        PathBuf::from("/")
    );
}

#[test]
fn an_empty_session_restores_nothing() {
    let restored = restore_session(&Session::default(), None);
    assert!(restored.tabs.is_empty());
    assert_eq!(restored.active, 0);
}

#[test]
fn a_command_line_path_wins_over_the_session() {
    assert!(launch_uses_session(None));
    assert!(!launch_uses_session(Some(Path::new("/some/dir"))));
}

#[test]
fn preferences_are_clamped_to_sane_values() {
    let mut settings = Settings::default();
    settings.preferences.sidebar_width = 5;
    settings.preferences.window_width = 0;
    settings.preferences.window_height = u32::MAX;
    let prefs = settings.preferences.sanitized();
    assert!(prefs.sidebar_width >= 200);
    assert!(prefs.window_width >= 480);
    assert!(prefs.window_height <= 16_384);
}

#[test]
fn a_corrupt_file_whose_copy_fails_is_not_writable_and_stays_untouched() {
    use std::os::unix::fs::PermissionsExt as _;
    let scratch = Scratch::new("aside-fails");
    let path = scratch.path().join("settings.toml");
    std::fs::write(&path, "version = [[[ the only copy").expect("fixture writes");
    // No room for `settings.toml.bad-*` beside it.
    std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o500))
        .expect("permissions set");
    let probe_writes = std::fs::write(scratch.path().join("probe"), "").is_ok();

    let loaded = load_settings(&path, now());
    std::fs::set_permissions(scratch.path(), std::fs::Permissions::from_mode(0o700))
        .expect("permissions restored");
    if probe_writes {
        return; // running as root: a read-only directory proves nothing
    }

    assert_eq!(loaded.value, Settings::default());
    assert!(!loaded.writable, "the unparseable file is the only copy");
    assert!(!loaded.heal);
    let notice = loaded.notice.expect("a notice is produced");
    assert!(notice.contains("could not keep a copy"), "{notice}");
    assert_eq!(
        std::fs::read_to_string(&path).expect("file reads"),
        "version = [[[ the only copy"
    );
}

#[test]
fn a_planted_symlink_at_a_predictable_temporary_name_is_never_followed() {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new("tmp-symlink");
    let victim = scratch.path().join("victim");
    std::fs::write(&victim, "precious").expect("victim writes");
    let path = scratch.path().join("settings.toml");
    symlink(&victim, scratch.path().join("settings.toml.tmp")).expect("symlink creates");

    save_settings(&path, &Settings::default()).expect("save succeeds");

    assert_eq!(
        std::fs::read_to_string(&victim).expect("victim reads"),
        "precious"
    );
    assert_eq!(load_settings(&path, now()).notice, None);
    assert!(
        std::fs::symlink_metadata(scratch.path().join("settings.toml.tmp"))
            .expect("the planted link is left alone")
            .file_type()
            .is_symlink()
    );
}

#[test]
fn a_stale_generation_never_overwrites_a_newer_write() {
    let scratch = Scratch::new("generations");
    let path = scratch.path().join("settings.toml");
    let with = |favorite: &str| Settings {
        favorites: vec![PathBuf::from(favorite)],
        ..Settings::default()
    };

    assert_eq!(
        save_settings_ordered(&path, &with("/newer"), None, 5).expect("newer saves"),
        SaveOutcome::Written
    );
    assert_eq!(
        save_settings_ordered(&path, &with("/older"), None, 4).expect("older is skipped"),
        SaveOutcome::Superseded
    );
    assert_eq!(
        load_settings(&path, now()).value.favorites,
        [PathBuf::from("/newer")]
    );
    // The same applies to the session, and a newer generation still writes.
    let session = |active| Session {
        active,
        tabs: vec![SessionTab::default(), SessionTab::default()],
        ..Session::default()
    };
    let session_file = scratch.path().join("session.toml");
    assert_eq!(
        save_session_ordered(&session_file, &session(1), 7).expect("saves"),
        SaveOutcome::Written
    );
    assert_eq!(
        save_session_ordered(&session_file, &session(0), 6).expect("skipped"),
        SaveOutcome::Superseded
    );
    assert_eq!(load_session(&session_file, now()).value.active, 1);
    assert_eq!(
        save_settings_ordered(&path, &with("/latest"), None, 6).expect("saves"),
        SaveOutcome::Written
    );
    assert_eq!(
        load_settings(&path, now()).value.favorites,
        [PathBuf::from("/latest")]
    );
}

#[test]
fn a_symlinked_file_is_written_through_and_stays_a_symlink() {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new("symlink");
    let dotfiles = scratch.path().join("dotfiles");
    std::fs::create_dir_all(&dotfiles).expect("dir creates");
    let target = dotfiles.join("settings.toml");
    let link = scratch.path().join("config/settings.toml");
    std::fs::create_dir_all(link.parent().expect("has a parent")).expect("dir creates");
    // A relative link, as dotfile managers make them; the target does not
    // exist yet (a dangling link).
    symlink("../dotfiles/settings.toml", &link).expect("symlink creates");

    let mut settings = Settings::default();
    settings.favorites.push(PathBuf::from("/kept"));
    save_settings(&link, &settings).expect("first save");
    settings.favorites.push(PathBuf::from("/more"));
    save_settings(&link, &settings).expect("second save");

    assert!(
        std::fs::symlink_metadata(&link)
            .expect("link stats")
            .file_type()
            .is_symlink(),
        "the symlink is not replaced by a regular file"
    );
    assert_eq!(load_settings(&target, now()).value, settings);
    assert_eq!(load_settings(&link, now()).value, settings);
    assert_eq!(entries(&dotfiles), ["settings.toml"], "no temporary left");
    assert_eq!(
        entries(link.parent().expect("has a parent")),
        ["settings.toml"]
    );
}

#[test]
fn a_symlink_to_an_unwritable_target_fails_the_save_and_changes_nothing() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let scratch = Scratch::new("symlink-readonly");
    let store = scratch.path().join("store");
    std::fs::create_dir_all(&store).expect("dir creates");
    let target = store.join("settings.toml");
    std::fs::write(&target, "version = 1\n").expect("target writes");
    let link = scratch.path().join("settings.toml");
    symlink(&target, &link).expect("symlink creates");
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o500))
        .expect("permissions set");
    let probe_writes = std::fs::write(store.join("probe"), "").is_ok();

    let saved = save_settings(&link, &Settings::default());
    std::fs::set_permissions(&store, std::fs::Permissions::from_mode(0o700))
        .expect("permissions restored");
    if probe_writes {
        return; // running as root
    }

    assert!(
        saved.is_err(),
        "the save reports a failure instead of replacing the link"
    );
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("link stats")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_to_string(&target).expect("target reads"),
        "version = 1\n"
    );
    assert_eq!(entries(&store), ["settings.toml"]);
}

fn favorites_of(paths: &[&str]) -> Settings {
    Settings {
        favorites: paths.iter().map(PathBuf::from).collect(),
        ..Settings::default()
    }
}

fn paths(settings: &Settings) -> Vec<&str> {
    settings
        .favorites
        .iter()
        .map(|path| path.to_str().expect("utf-8"))
        .collect()
}

#[test]
fn favorites_added_by_another_instance_are_merged_as_a_union() {
    let base = favorites_of(&["/a"]);
    let mut ours = favorites_of(&["/a", "/ours"]);
    ours.preferences.sidebar_width = 400;
    let mut disk = favorites_of(&["/a", "/theirs"]);
    disk.preferences.sidebar_width = 250;

    let merged = merge_settings(&base, &ours, &disk);

    assert_eq!(paths(&merged), ["/a", "/theirs", "/ours"]);
    assert_eq!(
        merged.preferences.sidebar_width, 400,
        "every other field: the last writer wins"
    );
}

#[test]
fn a_favorite_removed_by_either_instance_stays_removed() {
    let base = favorites_of(&["/a", "/b", "/c"]);
    let ours = favorites_of(&["/a", "/c"]); // we removed /b
    let disk = favorites_of(&["/a", "/b"]); // they removed /c
    assert_eq!(paths(&merge_settings(&base, &ours, &disk)), ["/a"]);
}

#[test]
fn saving_merges_what_another_instance_wrote_since_we_loaded() {
    let scratch = Scratch::new("cross-process");
    let path = scratch.path().join("settings.toml");
    let loaded = favorites_of(&["/a"]);
    save_settings(&path, &loaded).expect("initial file");
    // A different process (not this one's registry) rewrites the file.
    std::fs::write(&path, "version = 1\nfavorites = [\"/a\", \"/theirs\"]\n")
        .expect("other instance writes");

    let ours = favorites_of(&["/a", "/ours"]);
    // A fresh path registry entry would be needed to use `base`; the same
    // path was written by this process, so its last write is the base.
    save_settings_ordered(&path, &ours, Some(&loaded), 1).expect("saves");

    assert_eq!(
        paths(&load_settings(&path, now()).value),
        ["/a", "/theirs", "/ours"]
    );
}

#[test]
fn saving_never_overwrites_a_file_that_became_invalid_or_newer() {
    let scratch = Scratch::new("changed-under-us");
    let base = favorites_of(&["/a"]);
    for (name, content) in [
        ("broken", "version = [[[ oops"),
        ("newer", "version = 99\nfavorites = [\"/x\"]\n"),
    ] {
        let path = scratch.path().join(format!("{name}.toml"));
        std::fs::write(&path, content).expect("fixture writes");
        let saved = save_settings_ordered(&path, &favorites_of(&["/a", "/b"]), Some(&base), 1);
        assert!(saved.is_err(), "{name}");
        assert_eq!(
            std::fs::read_to_string(&path).expect("file reads"),
            content,
            "{name}"
        );
    }
    assert_eq!(entries(scratch.path()), ["broken.toml", "newer.toml"]);
}

#[test]
fn healing_overwrites_an_invalid_file_without_a_base() {
    let scratch = Scratch::new("heal-write");
    let path = scratch.path().join("settings.toml");
    std::fs::write(&path, "version = [[[ oops").expect("fixture writes");
    save_settings_ordered(&path, &favorites_of(&["/a"]), None, 1).expect("heals");
    assert_eq!(paths(&load_settings(&path, now()).value), ["/a"]);
}

#[test]
fn the_details_width_defaults_and_is_clamped() {
    let defaults = Settings::default().preferences;
    assert_eq!(defaults.details_width, 300);
    assert_eq!(defaults.sidebar_width, 290);

    let mut settings = Settings::default();
    settings.preferences.details_width = 5;
    assert_eq!(settings.preferences.clone().sanitized().details_width, 240);
    settings.preferences.details_width = 90_000;
    assert_eq!(settings.preferences.sanitized().details_width, 600);
}

#[test]
fn a_file_without_the_details_width_loads_and_unknown_keys_are_ignored() {
    let scratch = Scratch::new("details-width");
    let path = scratch.path().join("settings.toml");
    std::fs::write(
        &path,
        "version = 1\n[preferences]\nsidebar_width = 333\nfuture_key = true\n",
    )
    .expect("fixture writes");
    let loaded = load_settings(&path, now());
    assert_eq!(loaded.notice, None);
    assert_eq!(loaded.value.preferences.sidebar_width, 333);
    assert_eq!(loaded.value.preferences.details_width, 300);

    std::fs::write(&path, "version = 1\n[preferences]\ndetails_width = 420\n")
        .expect("fixture writes");
    let loaded = load_settings(&path, now());
    assert_eq!(loaded.value.preferences.details_width, 420);
}

// --- defaults and their migration ----------------------------------------------

#[test]
fn the_new_defaults_are_modified_descending_with_hidden_files_hidden() {
    let defaults = ArrangementPrefs::default();
    assert_eq!(defaults.sort_key, SortKeyPref::Modified);
    assert_eq!(defaults.sort_dir, SortDirPref::Descending);
    assert!(defaults.folders_first, "folders stay first");
    assert!(defaults.hide_hidden, "hidden files are hidden by default");
    assert_eq!(SETTINGS_VERSION, 2);
    assert_eq!(SESSION_VERSION, 2);
}

fn load_text(name: &str, text: &str) -> Settings {
    let scratch = Scratch::new(name);
    let path = scratch.path().join("settings.toml");
    std::fs::write(&path, text).expect("fixture writes");
    let loaded = load_settings(&path, now());
    assert_eq!(loaded.notice, None);
    assert!(loaded.writable);
    loaded.value
}

#[test]
fn a_version_1_file_holding_the_old_defaults_gets_the_new_ones() {
    let settings = load_text(
        "migrate-old-defaults",
        "version = 1\n[preferences.arrangement]\nsort_key = \"name\"\nsort_dir = \"ascending\"\n\
         hide_hidden = false\nfolders_first = true\nnatural = true\n",
    );
    let arrangement = settings.preferences.arrangement;
    assert_eq!(arrangement.sort_key, SortKeyPref::Modified);
    assert_eq!(arrangement.sort_dir, SortDirPref::Descending);
    assert!(arrangement.hide_hidden);
    assert_eq!(settings.version, SETTINGS_VERSION);
}

#[test]
fn a_version_1_file_keeps_every_other_saved_choice() {
    // Name descending is a choice, not the old default: it stays. The two
    // defaults move independently, so hide_hidden=false still becomes true.
    let settings = load_text(
        "migrate-keeps-choices",
        "version = 1\n[preferences.arrangement]\nsort_key = \"name\"\nsort_dir = \"descending\"\n\
         hide_hidden = false\nfolders_first = false\n",
    );
    let arrangement = settings.preferences.arrangement;
    assert_eq!(arrangement.sort_key, SortKeyPref::Name);
    assert_eq!(arrangement.sort_dir, SortDirPref::Descending);
    assert!(!arrangement.folders_first, "other fields are untouched");
    assert!(arrangement.hide_hidden);

    let settings = load_text(
        "migrate-keeps-size",
        "version = 1\n[preferences.arrangement]\nsort_key = \"size\"\nsort_dir = \"ascending\"\n\
         hide_hidden = true\n",
    );
    let arrangement = settings.preferences.arrangement;
    assert_eq!(arrangement.sort_key, SortKeyPref::Size);
    assert_eq!(arrangement.sort_dir, SortDirPref::Ascending);
    assert!(arrangement.hide_hidden);

    // A lone sort_dir = "descending" means Name descending in version 1.
    let settings = load_text(
        "migrate-lone-direction",
        "version = 1\n[preferences.arrangement]\nsort_dir = \"descending\"\n",
    );
    let arrangement = settings.preferences.arrangement;
    assert_eq!(arrangement.sort_key, SortKeyPref::Name);
    assert_eq!(arrangement.sort_dir, SortDirPref::Descending);
}

#[test]
fn a_version_2_file_is_never_migrated() {
    let settings = load_text(
        "migrate-current",
        "version = 2\n[preferences.arrangement]\nsort_key = \"name\"\nsort_dir = \"ascending\"\n\
         hide_hidden = false\n",
    );
    let arrangement = settings.preferences.arrangement;
    assert_eq!(arrangement.sort_key, SortKeyPref::Name);
    assert_eq!(arrangement.sort_dir, SortDirPref::Ascending);
    assert!(!arrangement.hide_hidden, "a current explicit choice stays");
}

#[test]
fn a_session_of_version_1_migrates_each_tab_the_same_way() {
    let scratch = Scratch::new("migrate-session");
    let path = scratch.path().join("session.toml");
    std::fs::write(
        &path,
        "version = 1\nactive = 0\n\
         [[tabs]]\npath = \"/a\"\n[tabs.arrangement]\nsort_key = \"name\"\nsort_dir = \"ascending\"\nhide_hidden = false\n\
         [[tabs]]\npath = \"/b\"\n[tabs.arrangement]\nsort_key = \"type\"\nsort_dir = \"ascending\"\nhide_hidden = false\n",
    )
    .expect("fixture writes");
    let loaded = load_session(&path, now());
    assert_eq!(loaded.notice, None);
    let first = &loaded.value.tabs[0].arrangement;
    assert_eq!(first.sort_key, SortKeyPref::Modified);
    assert_eq!(first.sort_dir, SortDirPref::Descending);
    assert!(first.hide_hidden);
    let second = &loaded.value.tabs[1].arrangement;
    assert_eq!(second.sort_key, SortKeyPref::Type);
    assert_eq!(second.sort_dir, SortDirPref::Ascending);
    assert!(second.hide_hidden, "hide_hidden=false was the old default");
    assert_eq!(loaded.value.version, SESSION_VERSION);

    std::fs::write(
        &path,
        "version = 2\nactive = 0\n[[tabs]]\npath = \"/a\"\n[tabs.arrangement]\nsort_key = \"name\"\n\
         sort_dir = \"ascending\"\nhide_hidden = false\n",
    )
    .expect("fixture writes");
    let current = load_session(&path, now()).value.tabs[0].arrangement.clone();
    assert_eq!(current.sort_key, SortKeyPref::Name);
    assert!(!current.hide_hidden);
}

#[test]
fn a_migrated_file_is_marked_so_it_is_rewritten_and_a_newer_one_still_is_not() {
    let scratch = Scratch::new("migrate-marked");
    let path = scratch.path().join("settings.toml");
    std::fs::write(&path, "version = 1\n").expect("fixture writes");
    let loaded = load_settings(&path, now());
    assert!(loaded.migrated);
    assert!(loaded.writable);

    std::fs::write(&path, "version = 2\n").expect("fixture writes");
    assert!(!load_settings(&path, now()).migrated);

    std::fs::write(&path, "version = 3\n").expect("fixture writes");
    let newer = load_settings(&path, now());
    assert!(!newer.migrated);
    assert!(!newer.writable);
    assert_eq!(newer.value, Settings::default());
}

#[test]
fn legacy_favorites_load_from_a_version_1_file_and_are_not_written_when_empty() {
    let settings = load_text(
        "legacy-favorites",
        "version = 1\nfavorites = [\"/a\", \"/b\"]\n",
    );
    assert_eq!(paths(&settings), ["/a", "/b"]);

    let scratch = Scratch::new("legacy-empty");
    let path = scratch.path().join("settings.toml");
    save_settings(&path, &Settings::default()).expect("saves");
    let text = std::fs::read_to_string(&path).expect("reads");
    assert!(!text.contains("favorites"), "{text}");
    assert!(text.contains("version = 2"), "{text}");
}

#[test]
fn a_version_1_arrangement_with_unknown_sort_names_is_invalid_and_set_aside() {
    let cases = [
        (
            "sort_key = \"bogus\"\nsort_dir = \"ascending\"",
            "unknown-key",
        ),
        (
            "sort_key = \"name\"\nsort_dir = \"sideways\"",
            "unknown-dir",
        ),
    ];
    for (arrangement, tag) in cases {
        let text = format!("version = 1\n[preferences.arrangement]\n{arrangement}\n");
        let scratch = Scratch::new(&format!("migrate-invalid-{tag}"));
        let path = scratch.path().join("settings.toml");
        std::fs::write(&path, &text).expect("fixture writes");

        let loaded = load_settings(&path, now());

        assert_eq!(loaded.value, Settings::default(), "{tag}");
        assert!(loaded.heal, "{tag}: the invalid file is rewritten later");
        assert!(!loaded.migrated, "{tag}");
        let notice = loaded.notice.expect("a notice is produced");
        assert!(
            notice.starts_with(
                "Settings file was invalid; using defaults (kept as settings.toml.bad-"
            ),
            "{tag}: {notice}"
        );
        let aside: Vec<String> = entries(scratch.path())
            .into_iter()
            .filter(|name| name.starts_with("settings.toml.bad-"))
            .collect();
        assert_eq!(aside.len(), 1, "{tag}: {aside:?}");
        assert_eq!(
            std::fs::read_to_string(scratch.path().join(&aside[0])).expect("aside reads"),
            text,
            "{tag}: the original is kept byte for byte"
        );
    }

    // A session tab is held to the same domain.
    let scratch = Scratch::new("migrate-invalid-session");
    let path = scratch.path().join("session.toml");
    std::fs::write(
        &path,
        "version = 1\n[[tabs]]\nkind = \"directory\"\npath = \"/a\"\n[tabs.arrangement]\nsort_key = \"bogus\"\n",
    )
    .expect("fixture writes");
    let loaded = load_session(&path, now());
    assert_eq!(loaded.value, Session::default());
    assert!(loaded.heal);
}

#[test]
fn a_non_string_sort_value_in_a_version_1_file_resets_only_the_arrangement() {
    let cases = [
        ("sort_key = 5\nsort_dir = \"descending\"", "number-key"),
        ("sort_key = \"size\"\nsort_dir = true", "bool-dir"),
        ("sort_key = [\"name\"]", "array-key"),
        ("sort_dir = 3", "lone-number-dir"),
    ];
    for (sort, tag) in cases {
        let text = format!(
            "version = 1\nfavorites = [\"/srv/a\"]\n[preferences]\nsidebar_width = 333\n\
             default_view = \"list\"\n[preferences.arrangement]\n{sort}\nfolders_first = false\n"
        );
        let scratch = Scratch::new(&format!("migrate-nonstring-{tag}"));
        let path = scratch.path().join("settings.toml");
        std::fs::write(&path, &text).expect("fixture writes");

        let loaded = load_settings(&path, now());

        let preferences = &loaded.value.preferences;
        let defaults = ArrangementPrefs::default();
        assert_eq!(preferences.arrangement.sort_key, defaults.sort_key, "{tag}");
        assert_eq!(preferences.arrangement.sort_dir, defaults.sort_dir, "{tag}");
        assert!(!preferences.arrangement.folders_first, "{tag}: kept");
        assert_eq!(preferences.sidebar_width, 333, "{tag}: other choices kept");
        assert_eq!(preferences.view, ViewMode::List, "{tag}");
        assert_eq!(loaded.value.favorites, [PathBuf::from("/srv/a")], "{tag}");
        assert!(loaded.writable, "{tag}");
        assert!(loaded.migrated, "{tag}: rewritten on the next save");
        assert!(!loaded.heal, "{tag}: the file is not set aside");
        let notice = loaded.notice.expect("the invalid-settings notice shows");
        assert!(
            notice.starts_with("Settings file was invalid"),
            "{tag}: {notice}"
        );
        let aside = entries(scratch.path())
            .into_iter()
            .filter(|name| name.contains(".bad-"))
            .count();
        assert_eq!(aside, 0, "{tag}: nothing is set aside");
        assert_eq!(
            std::fs::read_to_string(&path).expect("reads"),
            text,
            "{tag}"
        );
    }

    // A session tab: only that tab's arrangement is reset.
    let scratch = Scratch::new("migrate-nonstring-session");
    let path = scratch.path().join("session.toml");
    std::fs::write(
        &path,
        "version = 1\nactive = 1\n[[tabs]]\nkind = \"directory\"\npath = \"/a\"\n\
         [tabs.arrangement]\nsort_key = 7\n[[tabs]]\nkind = \"directory\"\npath = \"/b\"\n",
    )
    .expect("fixture writes");
    let loaded = load_session(&path, now());
    assert_eq!(loaded.value.tabs.len(), 2);
    assert_eq!(loaded.value.active, 1);
    assert_eq!(
        loaded.value.tabs[0].arrangement.sort_key,
        ArrangementPrefs::default().sort_key
    );
    assert!(!loaded.heal);
    assert!(
        loaded
            .notice
            .expect("a notice")
            .starts_with("Session file was invalid")
    );
}

fn load_text_with_notice(name: &str, text: &str) -> Settings {
    let scratch = Scratch::new(name);
    let path = scratch.path().join("settings.toml");
    std::fs::write(&path, text).expect("fixture writes");
    let loaded = load_settings(&path, now());
    assert!(loaded.notice.is_some(), "the reset is reported");
    loaded.value
}

#[test]
fn resetting_an_invalid_sort_still_migrates_the_hidden_files_default() {
    // The version 1 default showed hidden files; a saved `false` moves to the
    // new default even when the sort of the same arrangement had to be reset.
    let settings = load_text_with_notice(
        "migrate-nonstring-hidden",
        "version = 1\n[preferences.arrangement]\nsort_key = 5\nhide_hidden = false\n\
         folders_first = false\n",
    );
    let arrangement = settings.preferences.arrangement;
    assert!(
        arrangement.hide_hidden,
        "hide_hidden = false still migrates"
    );
    assert!(!arrangement.folders_first, "other choices are kept");
    assert_eq!(arrangement.sort_key, ArrangementPrefs::default().sort_key);
    assert_eq!(arrangement.sort_dir, ArrangementPrefs::default().sort_dir);
}

// --- the type scale and the collapsed sidebar sections ------------------------

use fileflux::core::sidebar_sections::{CollapsedSections, SidebarSection};
use fileflux::core::type_scale::{ScaleRole, TypeScale};

/// A settings.toml written before the type scale and the collapsed sections
/// existed loads without a notice, with the defaults, and keeps its own keys.
#[test]
fn an_old_settings_file_loads_the_default_scale_and_sections() {
    let scratch = Scratch::new("old-type-scale");
    let path = scratch.path().join("settings.toml");
    std::fs::write(
        &path,
        "version = 2\n[preferences]\nsidebar_width = 300\nsidebar_collapsed = true\n",
    )
    .expect("fixture writes");

    let loaded = load_settings(&path, now());

    assert_eq!(loaded.notice, None);
    assert!(!loaded.migrated, "no migration for a new optional key");
    let preferences = loaded.value.preferences;
    assert_eq!(preferences.sidebar_width, 300);
    assert!(preferences.sidebar_collapsed);
    assert_eq!(preferences.type_scale, TypeScale::default());
    assert_eq!(preferences.collapsed_sections, CollapsedSections::default());
    assert!(
        preferences
            .collapsed_sections
            .is_collapsed(SidebarSection::Unmounted)
    );
    assert!(
        !preferences
            .collapsed_sections
            .is_collapsed(SidebarSection::Network)
    );
}

/// A scale with only some keys keeps those and defaults the rest.
#[test]
fn a_partial_type_scale_takes_the_defaults_for_the_missing_keys() {
    let scratch = Scratch::new("partial-type-scale");
    let path = scratch.path().join("settings.toml");
    std::fs::write(
        &path,
        "version = 2\n[preferences.type_scale]\nrow = 15.0\nglobal_percent = 110\n",
    )
    .expect("fixture writes");

    let scale = load_settings(&path, now()).value.preferences.type_scale;

    assert_eq!(scale.row, 15.0);
    assert_eq!(scale.global_percent, 110);
    assert_eq!(scale.header, TypeScale::default().header);
    assert_eq!(scale.mono, TypeScale::default().mono);
}

/// The scale and the folded sections survive a save and a load, and an
/// empty list (everything expanded, Unmounted included) is not read as the
/// missing-key default.
#[test]
fn the_type_scale_and_collapsed_sections_round_trip() {
    let scratch = Scratch::new("scale-roundtrip");
    let path = scratch.path().join("fileflux/settings.toml");

    let mut settings = Settings::default();
    settings.preferences.type_scale = TypeScale {
        global_percent: 105,
        row: 15.0,
        header: 11.0,
        caption: 12.5,
        mono: 13.0,
    };
    let mut sections = CollapsedSections::default();
    sections.toggle(SidebarSection::Favorites);
    sections.toggle(SidebarSection::Devices);
    settings.preferences.collapsed_sections = sections.clone();
    save_settings(&path, &settings).expect("settings save");

    let loaded = load_settings(&path, now());
    assert_eq!(loaded.notice, None);
    assert_eq!(loaded.value, settings);
    assert!(
        loaded
            .value
            .preferences
            .collapsed_sections
            .is_collapsed(SidebarSection::Devices)
    );

    // Everything expanded is saved as an empty list and stays expanded.
    settings.preferences.collapsed_sections = CollapsedSections::none();
    save_settings(&path, &settings).expect("settings save");
    let reloaded = load_settings(&path, now()).value.preferences;
    assert_eq!(reloaded.collapsed_sections, CollapsedSections::none());
    assert!(
        !reloaded
            .collapsed_sections
            .is_collapsed(SidebarSection::Unmounted)
    );
}

/// A hand-edited scale outside its ranges is clamped by the same step that
/// clamps the panel widths.
#[test]
fn a_hand_edited_scale_is_clamped_when_the_preferences_are_sanitized() {
    let scratch = Scratch::new("wild-type-scale");
    let path = scratch.path().join("settings.toml");
    std::fs::write(
        &path,
        "version = 2\n[preferences.type_scale]\nglobal_percent = 900\nrow = 0.5\nheader = nan\n",
    )
    .expect("fixture writes");

    let scale = load_settings(&path, now())
        .value
        .preferences
        .sanitized()
        .type_scale;

    assert_eq!(scale.global_percent, 120);
    assert_eq!(scale.row, 11.0);
    assert_eq!(
        scale.header,
        TypeScale::default().header,
        "nan is the default"
    );
}

/// What the Settings sliders write survives a save and a load exactly, one
/// role at a time and through the reset actions, and each saved file stays
/// readable by the loader without a notice.
#[test]
fn values_edited_in_settings_round_trip_and_the_resets_are_saved() {
    let scratch = Scratch::new("edited-type-scale");
    let path = scratch.path().join("fileflux/settings.toml");
    let saved = |scale: TypeScale| {
        let mut settings = Settings::default();
        settings.preferences.type_scale = scale;
        save_settings(&path, &settings).expect("settings save");
        let loaded = load_settings(&path, now());
        assert_eq!(loaded.notice, None);
        loaded.value.preferences.type_scale
    };

    let edited = TypeScale::default()
        .with(ScaleRole::Global, 110.0)
        .with(ScaleRole::Row, 15.5)
        .with(ScaleRole::Header, 11.5)
        .with(ScaleRole::Caption, 14.0)
        .with(ScaleRole::Mono, 13.5);
    assert_eq!(saved(edited), edited);
    assert_eq!(
        saved(edited.reset(ScaleRole::Row)).row,
        14.0,
        "a reset is what the next launch loads"
    );
    assert_eq!(saved(edited.reset_all()), TypeScale::default());
    assert_eq!(saved(edited.use_bolt()), TypeScale::BOLT);
}

/// A file the Settings screen wrote and a user edited by hand still loads:
/// the values are read as written and clamped by the sanitizing step.
#[test]
fn bolts_sizes_written_to_the_file_are_inside_the_clamps() {
    let scratch = Scratch::new("bolt-type-scale");
    let path = scratch.path().join("settings.toml");
    std::fs::write(
        &path,
        "version = 2\n[preferences.type_scale]\nglobal_percent = 100\nrow = 13.0\nheader = 11.0\ncaption = 12.0\nmono = 12.0\n",
    )
    .expect("fixture writes");
    let preferences = load_settings(&path, now()).value.preferences.sanitized();
    assert_eq!(preferences.type_scale, TypeScale::BOLT);
}
