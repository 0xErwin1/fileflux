//! The GTK bookmarks file (`$XDG_CONFIG_HOME/gtk-3.0/bookmarks`) as the
//! favorites store: parsing, labels, percent-encoding, the lines Fileflux
//! does not understand, and the atomic, order-preserving writes. Every test
//! works in a fresh directory under the system temp directory and never
//! touches the user's real bookmarks.

#![allow(clippy::expect_used, clippy::indexing_slicing)]

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use fileflux::core::bookmarks::{
    Bookmark, add, add_network, add_observed, bookmarks_path, file_uri, merge, parse, read, remove,
    rename, rename_network, reorder, replace_network,
};
use fileflux::core::network::ServerUri;

/// A scratch directory removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fileflux-bookmarks-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).expect("scratch directory is created");
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("gtk-3.0/bookmarks")
    }

    fn write(&self, text: &[u8]) -> PathBuf {
        let file = self.file();
        std::fs::create_dir_all(file.parent().expect("has a parent")).expect("dir creates");
        std::fs::write(&file, text).expect("fixture writes");
        file
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn favorites(bytes: &[u8]) -> Vec<(PathBuf, Option<String>)> {
    parse(bytes)
        .favorites()
        .into_iter()
        .map(|Bookmark { path, label }| (path, label))
        .collect()
}

fn bytes_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

#[test]
fn the_file_follows_xdg_config_home_and_falls_back_to_home() {
    assert_eq!(
        bookmarks_path(Some("/h".as_ref()), Some("/cfg".as_ref())),
        Some(PathBuf::from("/cfg/gtk-3.0/bookmarks"))
    );
    assert_eq!(
        bookmarks_path(Some("/h".as_ref()), None),
        Some(PathBuf::from("/h/.config/gtk-3.0/bookmarks"))
    );
    assert_eq!(
        bookmarks_path(Some("/h".as_ref()), Some("relative".as_ref())),
        Some(PathBuf::from("/h/.config/gtk-3.0/bookmarks")),
        "a relative XDG variable is ignored"
    );
    assert_eq!(bookmarks_path(None, None), None);
    assert_eq!(bookmarks_path(Some("".as_ref()), None), None);
}

#[test]
fn local_entries_are_favorites_with_their_label_when_present() {
    let text = b"file:///home/u/Projects\nfile:///srv/data Shared data\nfile:///x   \n";
    assert_eq!(
        favorites(text),
        [
            (PathBuf::from("/home/u/Projects"), None),
            (PathBuf::from("/srv/data"), Some("Shared data".to_owned())),
            (PathBuf::from("/x"), None),
        ]
    );
}

#[test]
fn percent_escapes_decode_to_spaces_unicode_and_raw_non_utf8_bytes() {
    let text = b"file:///home/u/My%20Docs\n\
                 file:///home/u/caf%C3%A9%20%E2%82%AC Caf\xc3\xa9\n\
                 file:///data/caf%E9%FF\n\
                 file:///100%25/a%23b\n\
                 file:///broken%zz%4\n";
    assert_eq!(
        favorites(text),
        [
            (PathBuf::from("/home/u/My Docs"), None),
            (
                PathBuf::from("/home/u/caf\u{e9} \u{20ac}"),
                Some("Caf\u{e9}".to_owned())
            ),
            (bytes_path(b"/data/caf\xe9\xff"), None),
            (PathBuf::from("/100%/a#b"), None),
            (PathBuf::from("/broken%zz%4"), None),
        ]
    );
}

#[test]
fn remote_comment_blank_and_relative_lines_are_not_favorites() {
    let text = b"# a comment\n\
                 \n\
                 sftp://host/home/u Server\n\
                 smb://nas/share\n\
                 file://otherhost/srv\n\
                 file://relative\n\
                 file:///kept\n\
                 garbage\n";
    assert_eq!(favorites(text), [(PathBuf::from("/kept"), None)]);
}

#[test]
fn localhost_is_a_local_authority() {
    assert_eq!(
        favorites(b"file://localhost/srv/a\n"),
        [(PathBuf::from("/srv/a"), None)]
    );
}

#[test]
fn crlf_and_a_missing_final_newline_parse_the_same() {
    assert_eq!(
        favorites(b"file:///a Label\r\nfile:///b\r\nfile:///c"),
        [
            (PathBuf::from("/a"), Some("Label".to_owned())),
            (PathBuf::from("/b"), None),
            (PathBuf::from("/c"), None),
        ]
    );
}

#[test]
fn a_missing_file_has_no_favorites_and_an_unreadable_one_is_an_error() {
    let scratch = Scratch::new("missing");
    assert_eq!(read(&scratch.file()).expect("missing is empty"), []);
    // A directory where the file should be cannot be read as a file.
    std::fs::create_dir_all(scratch.file()).expect("dir creates");
    assert!(read(&scratch.file()).is_err());
}

#[test]
fn file_uris_escape_everything_but_unreserved_characters_and_slashes() {
    assert_eq!(
        file_uri(Path::new("/home/u/Projects")),
        "file:///home/u/Projects"
    );
    assert_eq!(
        file_uri(Path::new("/a b/ü#%")),
        "file:///a%20b/%C3%BC%23%25"
    );
    assert_eq!(file_uri(&bytes_path(b"/d/caf\xe9")), "file:///d/caf%E9");
    for path in [
        PathBuf::from("/a b/ü#%?&=+"),
        bytes_path(b"/d/caf\xe9\xff/x y"),
        PathBuf::from("/plain"),
    ] {
        let text = format!("{}\n", file_uri(&path));
        assert_eq!(favorites(text.as_bytes()), [(path, None)]);
    }
}

#[test]
fn adding_appends_one_line_and_keeps_everything_else_byte_for_byte() {
    let scratch = Scratch::new("add");
    let original: &[u8] =
        b"# mine\nfile:///home/u/Docs Documents\nsftp://host/srv Server\n\nsmb://nas/x\n";
    let file = scratch.write(original);

    assert!(add(&file, Path::new("/home/u/New Folder")).expect("adds"));

    let mut expected = original.to_vec();
    expected.extend_from_slice(b"file:///home/u/New%20Folder\n");
    assert_eq!(std::fs::read(&file).expect("reads"), expected);
}

#[test]
fn adding_a_present_folder_changes_nothing_even_with_another_spelling() {
    let scratch = Scratch::new("add-twice");
    let original = b"file:///home/u/Docs Documents\n";
    let file = scratch.write(original);
    assert!(!add(&file, Path::new("/home/u/Docs")).expect("no-op"));
    assert!(!add(&file, Path::new("/home/u/Docs/")).expect("no-op"));
    assert_eq!(std::fs::read(&file).expect("reads"), original);
}

#[test]
fn adding_to_a_missing_file_creates_it_and_its_directory() {
    let scratch = Scratch::new("add-missing");
    let file = scratch.file();
    assert!(add(&file, Path::new("/srv/a")).expect("adds"));
    assert_eq!(std::fs::read(&file).expect("reads"), b"file:///srv/a\n");
    let leftovers: Vec<_> = std::fs::read_dir(file.parent().expect("parent"))
        .expect("reads")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(
        leftovers,
        [OsString::from("bookmarks")],
        "no temporary file"
    );
}

#[test]
fn adding_keeps_crlf_endings_and_terminates_an_unterminated_last_line() {
    let scratch = Scratch::new("add-crlf");
    let file = scratch.write(b"file:///a\r\nfile:///b");
    add(&file, Path::new("/c")).expect("adds");
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a\r\nfile:///b\r\nfile:///c\r\n"
    );

    let scratch = Scratch::new("add-unterminated");
    let file = scratch.write(b"file:///a\nfile:///b");
    add(&file, Path::new("/c")).expect("adds");
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a\nfile:///b\nfile:///c\n"
    );
}

#[test]
fn removing_drops_only_the_matching_lines_and_keeps_order_labels_and_unknown_lines() {
    let scratch = Scratch::new("remove");
    let file = scratch.write(
        b"# top\nfile:///a Alpha\nsftp://h/x Remote\nfile:///b%20c\nfile:///b%20c Again\nfile:///d\n",
    );

    assert!(remove(&file, Path::new("/b c")).expect("removes"));

    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"# top\nfile:///a Alpha\nsftp://h/x Remote\nfile:///d\n"
    );
    assert!(!remove(&file, Path::new("/never-there")).expect("no-op"));
    assert!(!remove(&scratch.0.join("absent/bookmarks"), Path::new("/a")).expect("no-op"));
    assert!(
        !scratch.0.join("absent").exists(),
        "removing creates nothing"
    );
}

#[test]
fn removing_matches_a_non_utf8_path_by_its_bytes() {
    let scratch = Scratch::new("remove-bytes");
    let file = scratch.write(b"file:///d/caf%E9\nfile:///d/caf%C3%A9\n");
    assert!(remove(&file, &bytes_path(b"/d/caf\xe9")).expect("removes"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///d/caf%C3%A9\n"
    );
}

#[test]
fn merging_appends_the_missing_folders_in_order_and_reports_how_many() {
    let scratch = Scratch::new("merge");
    let file = scratch.write(b"file:///b Bee\nsftp://h/x\n");
    let added = merge(
        &file,
        &[
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c d"),
            PathBuf::from("/a"),
        ],
    )
    .expect("merges");
    assert_eq!(added, 2);
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///b Bee\nsftp://h/x\nfile:///a\nfile:///c%20d\n"
    );
    assert_eq!(merge(&file, &[PathBuf::from("/a")]).expect("merges"), 0);
}

#[test]
fn a_write_keeps_the_file_mode() {
    let scratch = Scratch::new("mode");
    let file = scratch.write(b"file:///a\n");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).expect("chmod");
    add(&file, Path::new("/b")).expect("adds");
    let mode = std::fs::metadata(&file).expect("stat").permissions().mode() & 0o7777;
    assert_eq!(mode, 0o640);

    let scratch = Scratch::new("mode-new");
    let file = scratch.file();
    add(&file, Path::new("/b")).expect("adds");
    let mode = std::fs::metadata(&file).expect("stat").permissions().mode() & 0o7777;
    assert_eq!(mode, 0o644, "a new file is world-readable like GTK's");
}

#[test]
fn a_symlinked_file_is_written_through_and_stays_a_symlink() {
    let scratch = Scratch::new("symlink");
    let target = scratch.0.join("dotfiles/bookmarks");
    std::fs::create_dir_all(target.parent().expect("parent")).expect("dir creates");
    std::fs::write(&target, "file:///a\n").expect("fixture writes");
    let link = scratch.file();
    std::fs::create_dir_all(link.parent().expect("parent")).expect("dir creates");
    std::os::unix::fs::symlink(&target, &link).expect("symlink creates");

    add(&link, Path::new("/b")).expect("adds");

    assert!(
        std::fs::symlink_metadata(&link)
            .expect("stat")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read(&target).expect("reads"),
        b"file:///a\nfile:///b\n"
    );
}

#[test]
fn concurrent_adds_never_lose_a_line() {
    let scratch = Scratch::new("concurrent");
    let file = scratch.write(b"");
    std::thread::scope(|scope| {
        for worker in 0..4 {
            let file = &file;
            scope.spawn(move || {
                for index in 0..10 {
                    add(file, Path::new(&format!("/w{worker}/{index}"))).expect("adds");
                }
            });
        }
    });
    assert_eq!(read(&file).expect("reads").len(), 40);
}

#[test]
fn an_external_write_before_the_rename_is_merged_not_overwritten() {
    let scratch = Scratch::new("lost-update");
    let file = scratch.write(b"file:///a\n");
    let mut external = Some(());
    let hook_file = file.clone();
    let added = add_observed(&file, Path::new("/mine"), &mut || {
        if external.take().is_some() {
            std::fs::write(&hook_file, b"file:///a\nsftp://h/x Theirs\n").expect("other writes");
        }
    })
    .expect("adds");
    assert!(added);
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a\nsftp://h/x Theirs\nfile:///mine\n"
    );
    let leftovers = std::fs::read_dir(file.parent().expect("parent"))
        .expect("reads")
        .count();
    assert_eq!(
        leftovers, 1,
        "the abandoned attempt leaves no temporary file"
    );
}

#[test]
fn an_external_write_that_already_added_the_folder_makes_the_add_a_no_op() {
    let scratch = Scratch::new("lost-update-same");
    let file = scratch.write(b"file:///a\n");
    let hook_file = file.clone();
    let mut once = true;
    let added = add_observed(&file, Path::new("/mine"), &mut || {
        if std::mem::take(&mut once) {
            std::fs::write(&hook_file, b"file:///a\nfile:///mine Theirs\n").expect("other writes");
        }
    })
    .expect("adds");
    assert!(!added);
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a\nfile:///mine Theirs\n"
    );
}

#[test]
fn a_file_that_never_stops_changing_is_an_error_and_keeps_the_other_programs_content() {
    let scratch = Scratch::new("lost-update-storm");
    let file = scratch.write(b"");
    let hook_file = file.clone();
    let mut round = 0_u32;
    let result = add_observed(&file, Path::new("/mine"), &mut || {
        round += 1;
        std::fs::write(&hook_file, format!("file:///other{round}\n")).expect("other writes");
    });
    assert!(result.is_err());
    assert!(
        std::fs::read_to_string(&file)
            .expect("reads")
            .starts_with("file:///other")
    );
    let leftovers = std::fs::read_dir(file.parent().expect("parent"))
        .expect("reads")
        .count();
    assert_eq!(leftovers, 1, "no temporary file");
}

#[test]
fn relative_folders_are_rejected_by_add_and_merge_and_nothing_is_written() {
    let scratch = Scratch::new("relative");
    let original = b"file:///a\n";
    let file = scratch.write(original);
    let error = add(&file, Path::new("relative/dir")).expect_err("rejected");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(error.to_string().contains("relative/dir"), "{error}");
    let error = merge(&file, &[PathBuf::from("/ok"), PathBuf::from("rel")]).expect_err("rejected");
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert_eq!(std::fs::read(&file).expect("reads"), original);

    let missing = scratch.0.join("absent/bookmarks");
    assert!(add(&missing, Path::new("")).is_err());
    assert!(!scratch.0.join("absent").exists(), "nothing is created");

    // An absolute folder whose parent is missing is a real change: only the
    // relative one must leave the missing directory alone.
    let nested = scratch.0.join("deeper/absent/bookmarks");
    assert!(add(&nested, Path::new("relative/dir")).is_err());
    assert!(merge(&nested, &[PathBuf::from("/ok"), PathBuf::from("rel")]).is_err());
    assert!(!scratch.0.join("deeper").exists(), "no parent is created");
    assert!(
        add(&nested, Path::new("/abs/dir")).is_ok(),
        "control: creates"
    );
    assert!(nested.exists());
}

// --- rename and reorder ---------------------------------------------------------

fn read_text(file: &Path) -> String {
    String::from_utf8(std::fs::read(file).expect("file reads")).expect("file is UTF-8")
}

#[test]
fn rename_sets_the_label_and_touches_no_other_line() {
    let scratch = Scratch::new("rename-set");
    let text = "# mine\nfile:///a\r\nsftp://h/p Server\nfile:///b Old\nfile:///c\n";
    let file = scratch.write(text.as_bytes());
    assert!(rename(&file, Path::new("/b"), "New name").expect("renames"));
    assert_eq!(
        read_text(&file),
        "# mine\nfile:///a\r\nsftp://h/p Server\nfile:///b New name\nfile:///c\n"
    );
    assert!(rename(&file, Path::new("/a"), "  Home  ").expect("renames"));
    assert_eq!(
        read_text(&file),
        "# mine\nfile:///a Home\r\nsftp://h/p Server\nfile:///b New name\nfile:///c\n",
        "the label is trimmed and the line keeps its own ending"
    );
}

#[test]
fn an_empty_label_restores_the_folder_name() {
    let scratch = Scratch::new("rename-clear");
    let file = scratch.write(b"file:///a Alpha\nfile:///b Beta");
    assert!(rename(&file, Path::new("/b"), "").expect("clears"));
    assert_eq!(read_text(&file), "file:///a Alpha\nfile:///b");
    assert_eq!(
        read(&file).expect("reads")[1],
        Bookmark {
            path: PathBuf::from("/b"),
            label: None
        }
    );
}

#[test]
fn rename_keeps_the_uri_as_written_and_the_missing_final_newline() {
    let scratch = Scratch::new("rename-uri");
    let file = scratch.write(b"file:///My%20Docs\nfile://localhost/x");
    assert!(rename(&file, Path::new("/My Docs"), "Docs").expect("renames"));
    assert!(rename(&file, Path::new("/x"), "X").expect("renames"));
    assert_eq!(
        read_text(&file),
        "file:///My%20Docs Docs\nfile://localhost/x X"
    );
}

#[test]
fn rename_that_changes_nothing_or_finds_nothing_leaves_the_file_alone() {
    let scratch = Scratch::new("rename-noop");
    let file = scratch.write(b"file:///a Alpha\nfile:///b\n");
    let before = std::fs::metadata(&file)
        .expect("metadata")
        .modified()
        .expect("mtime");
    assert!(!rename(&file, Path::new("/a"), "Alpha").expect("same label"));
    assert!(!rename(&file, Path::new("/b"), "").expect("already no label"));
    assert!(!rename(&file, Path::new("/missing"), "X").expect("unknown folder"));
    assert_eq!(read_text(&file), "file:///a Alpha\nfile:///b\n");
    assert_eq!(
        std::fs::metadata(&file)
            .expect("metadata")
            .modified()
            .expect("mtime"),
        before,
        "nothing was written"
    );
    let missing = scratch.0.join("none/bookmarks");
    assert!(!rename(&missing, Path::new("/a"), "X").expect("no file"));
    assert!(!missing.exists(), "nothing is created");
}

#[test]
fn rename_refuses_a_label_that_would_break_the_line_and_changes_nothing() {
    let scratch = Scratch::new("rename-bad");
    let file = scratch.write(b"file:///a\n");
    for label in ["two\nlines", "cr\rhere", "nul\0"] {
        let error = rename(&file, Path::new("/a"), label).expect_err("refused");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{label:?}");
    }
    assert_eq!(read_text(&file), "file:///a\n");
}

#[test]
fn rename_changes_only_the_first_line_of_a_repeated_folder() {
    let scratch = Scratch::new("rename-dup");
    let file = scratch.write(b"file:///a\nfile:///b\nfile:///a Second\n");
    assert!(rename(&file, Path::new("/a"), "First").expect("renames"));
    assert_eq!(
        read_text(&file),
        "file:///a First\nfile:///b\nfile:///a Second\n"
    );
}

const FIVE: &[u8] = b"file:///a\n# note\nfile:///b B\nsftp://h/p Srv\nfile:///c\n";

#[test]
fn reorder_moves_a_favorite_before_another_and_keeps_every_other_line_in_place() {
    let scratch = Scratch::new("reorder-before");
    let file = scratch.write(FIVE);
    assert!(reorder(&file, Path::new("/c"), Some(Path::new("/b"))).expect("moves"));
    assert_eq!(
        read_text(&file),
        "file:///a\n# note\nfile:///c\nfile:///b B\nsftp://h/p Srv\n"
    );
    assert!(reorder(&file, Path::new("/a"), Some(Path::new("/b"))).expect("moves"));
    assert_eq!(
        read_text(&file),
        "# note\nfile:///c\nfile:///a\nfile:///b B\nsftp://h/p Srv\n"
    );
}

#[test]
fn reorder_to_the_end_goes_after_the_last_favorite() {
    let scratch = Scratch::new("reorder-end");
    let file = scratch.write(FIVE);
    assert!(reorder(&file, Path::new("/a"), None).expect("moves"));
    assert_eq!(
        read_text(&file),
        "# note\nfile:///b B\nsftp://h/p Srv\nfile:///c\nfile:///a\n"
    );
}

#[test]
fn reorder_keeps_the_label_and_terminates_a_line_that_stops_being_last() {
    let scratch = Scratch::new("reorder-eol");
    let file = scratch.write(b"file:///a\r\nfile:///b Bee");
    assert!(reorder(&file, Path::new("/b"), Some(Path::new("/a"))).expect("moves"));
    assert_eq!(read_text(&file), "file:///b Bee\r\nfile:///a\r\n");
    assert!(reorder(&file, Path::new("/b"), None).expect("moves"));
    assert_eq!(read_text(&file), "file:///a\r\nfile:///b Bee\r\n");
}

#[test]
fn reorder_that_changes_nothing_leaves_the_file_alone() {
    let scratch = Scratch::new("reorder-noop");
    let file = scratch.write(FIVE);
    let before = std::fs::metadata(&file)
        .expect("metadata")
        .modified()
        .expect("mtime");
    assert!(!reorder(&file, Path::new("/a"), Some(Path::new("/a"))).expect("onto itself"));
    assert!(!reorder(&file, Path::new("/a"), Some(Path::new("/b"))).expect("already before"));
    assert!(!reorder(&file, Path::new("/c"), None).expect("already last"));
    assert!(!reorder(&file, Path::new("/zzz"), None).expect("unknown folder"));
    assert!(!reorder(&file, Path::new("/a"), Some(Path::new("/zzz"))).expect("unknown anchor"));
    assert_eq!(read_text(&file).as_bytes(), FIVE);
    assert_eq!(
        std::fs::metadata(&file)
            .expect("metadata")
            .modified()
            .expect("mtime"),
        before,
        "nothing was written"
    );
}

// --- saving a server as a network bookmark -------------------------------------

fn server(text: &str) -> ServerUri {
    ServerUri::parse(text).expect("a valid test address")
}

#[test]
fn a_server_is_appended_as_one_line_and_every_other_line_stays() {
    let scratch = Scratch::new("add-network");
    let before = b"# mine\nfile:///home/me/Music Music\nsmb://nas/media NAS\nx-special://odd\n";
    let file = scratch.write(before);
    let uri = server("sftp://bob@example.com/srv");
    assert!(add_network(&file, &uri, Some("example.com/srv")).expect("added"));
    let mut expected = before.to_vec();
    expected.extend_from_slice(b"sftp://bob@example.com/srv example.com/srv\n");
    assert_eq!(std::fs::read(&file).expect("reads"), expected);
    let network = parse(&expected).network();
    assert_eq!(network.len(), 2);
    assert_eq!(network[1].uri, uri);
    assert_eq!(network[1].title.as_deref(), Some("example.com/srv"));
}

#[test]
fn a_saved_server_is_not_added_twice_and_nothing_is_written() {
    let scratch = Scratch::new("add-network-twice");
    let file = scratch.write(b"sftp://bob@example.com/srv Mine\n");
    assert!(!add_network(&file, &server("sftp://bob@example.com/srv"), Some("x")).expect("ok"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"sftp://bob@example.com/srv Mine\n"
    );
}

#[test]
fn a_server_is_added_to_a_missing_file_and_after_an_unterminated_last_line() {
    let scratch = Scratch::new("add-network-missing");
    let file = scratch.file();
    assert!(add_network(&file, &server("ftp://h/"), None).expect("created"));
    assert_eq!(std::fs::read(&file).expect("reads"), b"ftp://h/\n");

    let scratch = Scratch::new("add-network-unterminated");
    let file = scratch.write(b"file:///a A");
    assert!(add_network(&file, &server("ftp://h/"), None).expect("added"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a A\nftp://h/\n"
    );
}

#[test]
fn a_label_with_a_line_break_is_dropped_so_the_line_stays_one_line() {
    let scratch = Scratch::new("add-network-label");
    let file = scratch.write(b"");
    assert!(add_network(&file, &server("ftp://h/"), Some("a\nfile:///etc x")).expect("added"));
    assert_eq!(std::fs::read(&file).expect("reads"), b"ftp://h/\n");
}

#[test]
fn a_server_with_its_default_port_spelled_is_the_same_bookmark() {
    let scratch = Scratch::new("add-network-port");
    let file = scratch.write(b"sftp://bob@h:22/srv\n");
    assert!(!add_network(&file, &server("sftp://bob@h/srv"), Some("x")).expect("ok"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"sftp://bob@h:22/srv\n"
    );
    assert!(
        add_network(&file, &server("sftp://bob@h:2222/srv"), None).expect("a real port differs")
    );
}

#[test]
fn a_crlf_file_gets_a_crlf_line() {
    let scratch = Scratch::new("add-network-crlf");
    let file = scratch.write(b"file:///a A\r\nfile:///b B\r\n");
    assert!(add_network(&file, &server("ftp://h/"), Some("H")).expect("added"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a A\r\nfile:///b B\r\nftp://h/ H\r\n"
    );
}

#[test]
fn a_tab_or_a_carriage_return_in_a_label_drops_the_label() {
    for label in ["a\tb", "a\rb"] {
        let scratch = Scratch::new("add-network-ctl");
        let file = scratch.write(b"");
        assert!(add_network(&file, &server("ftp://h/"), Some(label)).expect("added"));
        assert_eq!(
            std::fs::read(&file).expect("reads"),
            b"ftp://h/\n",
            "{label:?}"
        );
    }
}

#[test]
fn a_missing_directory_is_created_like_the_other_adds_or_fails_cleanly() {
    let scratch = Scratch::new("add-network-nodir");
    let file = scratch.file();
    let ours = add_network(&file, &server("ftp://h/"), None);
    let theirs = add(
        &scratch.0.join("other/gtk-3.0/bookmarks"),
        Path::new("/srv/a"),
    );
    assert_eq!(
        ours.is_ok(),
        theirs.is_ok(),
        "same behaviour as add: {ours:?} {theirs:?}"
    );
}

#[test]
fn a_read_only_directory_fails_and_leaves_the_file_alone() {
    let scratch = Scratch::new("add-network-readonly");
    let file = scratch.write(b"file:///a A\n");
    let dir = file.parent().expect("has a parent").to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let result = add_network(&file, &server("ftp://h/"), None);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
    if std::fs::write(dir.join("probe"), b"").is_ok() {
        return; // running as root: permissions do not apply
    }
    assert!(result.is_err());
    assert_eq!(std::fs::read(&file).expect("reads"), b"file:///a A\n");
}

// --- renaming and editing a saved server ---------------------------------------

const LINES: &[u8] = b"# mine\r\nfile:///home/me/Music Music\r\nsftp://bob@h/srv Old\r\nsmb://nas/media\r\nx-special://odd\r\n";

#[test]
fn renaming_a_server_rewrites_only_its_line_and_keeps_every_other_byte() {
    let scratch = Scratch::new("rename-network");
    let file = scratch.write(LINES);
    assert!(rename_network(&file, &server("sftp://bob@h/srv"), "Work").expect("renamed"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"# mine\r\nfile:///home/me/Music Music\r\nsftp://bob@h/srv Work\r\nsmb://nas/media\r\nx-special://odd\r\n"
    );
    assert!(rename_network(&file, &server("smb://nas/media"), "NAS").expect("labelled"));
    let after = std::fs::read(&file).expect("reads");
    assert!(after.ends_with(b"smb://nas/media NAS\r\nx-special://odd\r\n"));
}

#[test]
fn an_empty_label_clears_it_and_the_sidebar_shows_host_and_path() {
    let scratch = Scratch::new("rename-network-empty");
    let file = scratch.write(LINES);
    assert!(rename_network(&file, &server("sftp://bob@h/srv"), "  ").expect("cleared"));
    let bytes = std::fs::read(&file).expect("reads");
    assert!(bytes.windows(22).any(|w| w == b"sftp://bob@h/srv\r\nsmb:"));
    let network = parse(&bytes).network();
    assert_eq!(network[0].title, None);
    assert_eq!(network[0].display_name(), "h/srv");
}

#[test]
fn renaming_to_the_same_label_or_an_unknown_server_writes_nothing() {
    let scratch = Scratch::new("rename-network-noop");
    let file = scratch.write(LINES);
    assert!(!rename_network(&file, &server("sftp://bob@h/srv"), "Old").expect("same"));
    assert!(!rename_network(&file, &server("sftp://ann@h/srv"), "X").expect("unknown"));
    assert_eq!(std::fs::read(&file).expect("reads"), LINES);
}

#[test]
fn a_label_with_a_control_character_is_dropped_like_add_network_does() {
    let scratch = Scratch::new("rename-network-ctl");
    let file = scratch.write(b"sftp://bob@h/srv Old\n");
    assert!(rename_network(&file, &server("sftp://bob@h/srv"), "a\tb").expect("cleared"));
    assert_eq!(std::fs::read(&file).expect("reads"), b"sftp://bob@h/srv\n");
    let file = scratch.write(b"sftp://bob@h/srv Old\n");
    assert!(rename_network(&file, &server("sftp://bob@h/srv"), "a\rb").expect("cleared"));
    assert_eq!(std::fs::read(&file).expect("reads"), b"sftp://bob@h/srv\n");
}

#[test]
fn the_line_of_a_server_spelling_its_default_port_is_renamed_as_written() {
    let scratch = Scratch::new("rename-network-port");
    let file = scratch.write(b"sftp://bob@h:22/srv\n");
    assert!(rename_network(&file, &server("sftp://bob@h/srv"), "W").expect("renamed"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"sftp://bob@h:22/srv W\n"
    );
}

#[test]
fn replacing_a_server_keeps_its_place_and_line_ending() {
    let scratch = Scratch::new("replace-network");
    let file = scratch.write(LINES);
    let changed = replace_network(
        &file,
        &server("sftp://bob@h/srv"),
        &server("sftp://ann@other:2222/data"),
        Some("Data"),
    )
    .expect("replaced");
    assert!(changed);
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"# mine\r\nfile:///home/me/Music Music\r\nsftp://ann@other:2222/data Data\r\nsmb://nas/media\r\nx-special://odd\r\n"
    );
}

#[test]
fn replacing_without_a_label_writes_no_label() {
    let scratch = Scratch::new("replace-network-nolabel");
    let file = scratch.write(b"sftp://bob@h/srv Old\nftp://z/\n");
    assert!(
        replace_network(
            &file,
            &server("sftp://bob@h/srv"),
            &server("sftp://bob@h/new"),
            None
        )
        .expect("replaced")
    );
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"sftp://bob@h/new\nftp://z/\n"
    );
}

#[test]
fn an_edit_that_changes_nothing_writes_nothing() {
    let scratch = Scratch::new("replace-network-noop");
    let file = scratch.write(LINES);
    assert!(
        !replace_network(
            &file,
            &server("sftp://bob@h/srv"),
            &server("sftp://bob@h:22/srv"),
            Some("Old")
        )
        .expect("same")
    );
    assert_eq!(std::fs::read(&file).expect("reads"), LINES);
}

#[test]
fn replacing_a_server_that_is_gone_appends_the_new_one() {
    let scratch = Scratch::new("replace-network-gone");
    let file = scratch.write(b"ftp://z/\n");
    assert!(
        replace_network(
            &file,
            &server("sftp://a@h/"),
            &server("sftp://b@h/"),
            Some("B")
        )
        .expect("appended")
    );
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"ftp://z/\nsftp://b@h/ B\n"
    );
}

#[test]
fn editing_into_a_server_that_is_saved_already_merges_the_two_lines() {
    let scratch = Scratch::new("replace-network-merge");
    let file = scratch.write(b"sftp://a@h/ A\nsftp://b@h/ B\nftp://z/\n");
    assert!(
        replace_network(
            &file,
            &server("sftp://a@h/"),
            &server("sftp://b@h/"),
            Some("X")
        )
        .expect("merged")
    );
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"sftp://b@h/ X\nftp://z/\n"
    );
}

#[test]
fn an_unterminated_last_line_stays_unterminated_when_replaced() {
    let scratch = Scratch::new("replace-network-eof");
    let file = scratch.write(b"file:///a A\nsftp://a@h/ A");
    assert!(
        replace_network(
            &file,
            &server("sftp://a@h/"),
            &server("sftp://a@h/x"),
            Some("A")
        )
        .expect("replaced")
    );
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a A\nsftp://a@h/x A"
    );
}

#[test]
fn editing_into_a_saved_server_keeps_the_typed_name() {
    let scratch = Scratch::new("replace-network-typed-name");
    let file = scratch.write(b"sftp://a@h/ A\nsftp://b@h/ B\nftp://z/\n");
    assert!(
        replace_network(
            &file,
            &server("sftp://a@h/"),
            &server("sftp://b@h/"),
            Some("Mine")
        )
        .expect("merged")
    );
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"sftp://b@h/ Mine\nftp://z/\n"
    );
}

#[test]
fn editing_into_a_saved_server_with_no_name_keeps_its_label() {
    let scratch = Scratch::new("replace-network-keep-label");
    let file = scratch.write(b"sftp://a@h/ A\nsftp://b@h/ B\n");
    assert!(
        replace_network(&file, &server("sftp://a@h/"), &server("sftp://b@h/"), None)
            .expect("merged")
    );
    assert_eq!(std::fs::read(&file).expect("reads"), b"sftp://b@h/ B\n");
}

#[test]
fn a_replace_in_a_read_only_directory_fails_and_leaves_the_file_alone() {
    let scratch = Scratch::new("replace-network-readonly");
    let file = scratch.write(b"sftp://a@h/ A\n");
    let dir = file.parent().expect("has a parent").to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    let result = replace_network(&file, &server("sftp://a@h/"), &server("sftp://b@h/"), None);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod back");
    if std::fs::write(dir.join("probe"), b"").is_ok() {
        return; // running as root: permissions do not apply
    }
    assert!(result.is_err());
    assert_eq!(std::fs::read(&file).expect("reads"), b"sftp://a@h/ A\n");
}

#[test]
fn a_rename_keeps_mixed_endings_and_lines_that_are_not_utf8() {
    let scratch = Scratch::new("rename-network-mixed");
    let before: &[u8] = b"file:///a A\r\nsftp://bob@h/srv Old\n\xff\xfe raw\nftp://z/ Z\r\n";
    let file = scratch.write(before);
    assert!(rename_network(&file, &server("sftp://bob@h/srv"), "New").expect("renamed"));
    assert_eq!(
        std::fs::read(&file).expect("reads"),
        b"file:///a A\r\nsftp://bob@h/srv New\n\xff\xfe raw\nftp://z/ Z\r\n"
    );
}

#[test]
fn renaming_in_a_missing_file_writes_nothing() {
    let scratch = Scratch::new("rename-network-missing");
    let file = scratch.file();
    assert!(!rename_network(&file, &server("sftp://bob@h/srv"), "X").expect("no file"));
    assert!(!file.exists());
}

#[test]
fn del_and_c1_controls_in_a_label_drop_it() {
    for label in ["a\u{7f}b", "a\u{85}b", "a\u{9b}b"] {
        let scratch = Scratch::new("label-controls");
        let file = scratch.write(b"sftp://bob@h/srv Old\n");
        assert!(rename_network(&file, &server("sftp://bob@h/srv"), label).expect("cleared"));
        assert_eq!(
            std::fs::read(&file).expect("reads"),
            b"sftp://bob@h/srv\n",
            "{label:?}"
        );
        let file = scratch.write(b"");
        assert!(add_network(&file, &server("ftp://h/"), Some(label)).expect("added"));
        assert_eq!(
            std::fs::read(&file).expect("reads"),
            b"ftp://h/\n",
            "{label:?}"
        );
    }
}
