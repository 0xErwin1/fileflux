//! Network locations: the URI model, the network bookmarks, gio's prompts
//! and the mount runner (against a fake `gio` script: no real server, no
//! keyring, no real bookmarks), and the lookup of the gvfs mount a URI made.
//! Every test works in a fresh directory under the system temp directory.

#![allow(clippy::expect_used, clippy::indexing_slicing, clippy::panic)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use secrecy::{ExposeSecret as _, SecretString};

use super::{
    Answer, FormField, MountEvent, MountOutcome, MountSession, PasswordPolicy, Prompt, PromptKind,
    PromptReply, PromptScanner, Protocol, Scheme, Secret, ServerForm, ServerUri, UriError,
    build_uri, mount_target, mount_uri, mounted_name, preview, spawn_mount, spawn_unlock,
    wait_for_mount,
};
use crate::core::bookmarks::{self, NetworkBookmark};
use crate::core::devices::{self, UnlockTarget, unlock_target};

/// The scripts are written and run right away: while another test forks, a
/// just-written script can be exec'd with ETXTBSY, so the tests take turns
/// writing, and spawning retries the busy case.
static TURN: Mutex<()> = Mutex::new(());

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fileflux-network-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).expect("scratch directory is created");
        Self(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// An executable `gio` script with `body`.
    fn gio(&self, body: &str) -> PathBuf {
        let _turn = TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.path("gio");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script is written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("script is executable");
        path
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn uri(text: &str) -> ServerUri {
    ServerUri::parse(text).expect("the URI is valid")
}

fn start(gio: &Path, target: &ServerUri) -> MountSession {
    for _ in 0..100 {
        match spawn_mount(gio, target) {
            Ok(session) => return session,
            Err(error) if error.to_string().to_lowercase().contains("busy") => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("gio did not start: {error}"),
        }
    }
    panic!("gio stayed busy");
}

fn next(session: &MountSession) -> MountEvent {
    session
        .events
        .recv_timeout(Duration::from_secs(10))
        .expect("the runner reports in time")
}

fn done(session: &MountSession) -> MountOutcome {
    match next(session) {
        MountEvent::Done(outcome) => outcome,
        MountEvent::Prompt(prompt) => panic!("unexpected prompt {prompt:?}"),
    }
}

fn prompt(session: &MountSession) -> Prompt {
    match next(session) {
        MountEvent::Prompt(prompt) => prompt,
        MountEvent::Done(outcome) => panic!("unexpected end {outcome:?}"),
    }
}

// --- the URI model ------------------------------------------------------------

#[test]
fn every_network_scheme_parses_and_prints_back() {
    for (text, scheme) in [
        ("sftp://host/", Scheme::Sftp),
        ("smb://host/share", Scheme::Smb),
        ("ftp://host/pub", Scheme::Ftp),
        ("ftps://host", Scheme::Ftps),
        ("dav://host/dav", Scheme::Dav),
        ("davs://host/dav", Scheme::Davs),
    ] {
        let parsed = uri(text);
        assert_eq!(parsed.scheme, scheme, "{text}");
        assert_eq!(parsed.to_string(), text);
    }
}

#[test]
fn other_schemes_and_non_uris_are_refused() {
    assert_eq!(ServerUri::parse(""), Err(UriError::Empty));
    assert_eq!(ServerUri::parse("   "), Err(UriError::Empty));
    assert_eq!(
        ServerUri::parse("example.com"),
        Err(UriError::MissingScheme)
    );
    for text in [
        "http://example.com",
        "file:///tmp",
        "ssh://host",
        "nfs://host/x",
    ] {
        assert!(
            matches!(ServerUri::parse(text), Err(UriError::UnsupportedScheme(_))),
            "{text}"
        );
    }
}

#[test]
fn a_host_is_required() {
    for text in [
        "sftp://",
        "sftp:///path",
        "sftp://:22/",
        "smb://user@/share",
    ] {
        assert_eq!(ServerUri::parse(text), Err(UriError::MissingHost), "{text}");
    }
}

#[test]
fn user_port_and_path_are_kept() {
    let parsed = uri("sftp://Bob@Example.COM:2222/home/bob/My%20Files");
    assert_eq!(parsed.user.as_deref(), Some("Bob"));
    assert_eq!(parsed.host, "example.com", "hosts are case-insensitive");
    assert_eq!(parsed.port, Some(2222));
    assert_eq!(parsed.path, "/home/bob/My%20Files");
    assert_eq!(
        parsed.to_string(),
        "sftp://Bob@example.com:2222/home/bob/My%20Files"
    );
}

#[test]
fn the_scheme_is_case_insensitive_and_whitespace_is_trimmed() {
    assert_eq!(uri("  SFTP://host/x \n").to_string(), "sftp://host/x");
}

#[test]
fn a_space_in_the_path_is_escaped_and_control_characters_are_refused() {
    assert_eq!(
        uri("smb://nas/My Share").to_string(),
        "smb://nas/My%20Share"
    );
    assert_eq!(
        ServerUri::parse("smb://nas/a\nb"),
        Err(UriError::InvalidCharacter)
    );
    assert_eq!(
        ServerUri::parse("smb://na\ts/x"),
        Err(UriError::InvalidCharacter)
    );
}

#[test]
fn an_ipv6_host_is_bracketed_and_may_have_a_port() {
    let plain = uri("sftp://[2001:db8::1]/srv");
    assert_eq!(plain.host, "2001:db8::1");
    assert_eq!(plain.port, None);
    assert_eq!(plain.to_string(), "sftp://[2001:db8::1]/srv");
    let ported = uri("sftp://root@[::1]:2222/");
    assert_eq!(ported.host, "::1");
    assert_eq!(ported.port, Some(2222));
    assert_eq!(ported.to_string(), "sftp://root@[::1]:2222/");
    for text in [
        "sftp://[::1/",
        "sftp://[]/",
        "sftp://[nothex]/",
        "sftp://[::1]x/",
    ] {
        assert!(ServerUri::parse(text).is_err(), "{text}");
    }
}

#[test]
fn ports_are_numbers_from_1_to_65535() {
    assert_eq!(uri("ftp://h:1/").port, Some(1));
    assert_eq!(uri("ftp://h:65535/").port, Some(65535));
    for text in [
        "ftp://h:0/",
        "ftp://h:65536/",
        "ftp://h:abc/",
        "ftp://h:/",
        "ftp://h:-1/",
    ] {
        assert_eq!(ServerUri::parse(text), Err(UriError::InvalidPort), "{text}");
    }
}

#[test]
fn a_password_in_the_address_is_refused_with_a_hint() {
    for text in [
        "sftp://bob:hunter2@host/",
        "smb://DOM;bob:pw@nas/share",
        "ftp://bob:@host/",
    ] {
        let error = ServerUri::parse(text).expect_err("a password is refused");
        assert_eq!(error, UriError::PasswordInUri, "{text}");
        let message = error.to_string();
        assert!(message.contains("password"), "{message}");
        assert!(
            message.contains("prompt"),
            "tells where to type it: {message}"
        );
        assert!(
            message.contains("Password field"),
            "fits the form: {message}"
        );
        assert!(
            !message.contains("hunter2") && !message.contains("pw@"),
            "{message}"
        );
    }
}

#[test]
fn a_domain_user_is_a_user() {
    assert_eq!(
        uri("smb://WORKGROUP;bob@nas/share").user.as_deref(),
        Some("WORKGROUP;bob")
    );
}

#[test]
fn the_label_is_the_title_or_host_and_path() {
    let parsed = uri("smb://nas/media/Movies%20HD/");
    assert_eq!(parsed.label(Some("My NAS")), "My NAS");
    assert_eq!(parsed.label(Some("  ")), "nas/media/Movies HD");
    assert_eq!(parsed.label(None), "nas/media/Movies HD");
    assert_eq!(uri("sftp://example.com/").label(None), "example.com");
    assert_eq!(uri("sftp://example.com").label(None), "example.com");
    assert_eq!(
        uri("sftp://bob@example.com:2222/srv").label(None),
        "example.com:2222/srv"
    );
    assert_eq!(uri("sftp://[::1]/").label(None), "[::1]");
}

// --- network bookmarks --------------------------------------------------------

const BOOKMARKS: &str = "file:///home/me/Projects\n\
sftp://bob@example.com/srv My server\n\
smb://nas/media\n\
# a comment\n\
http://example.com/x Web\n\
sftp://bob:secret@evil/ Leaked\n\
sftp://bob@example.com/srv Duplicate\n\
ftp://[::1]:2121/pub FTP over v6\n\
file:///home/me/Music Tunes\n";

#[test]
fn network_bookmarks_are_listed_with_their_labels() {
    let file = bookmarks::parse(BOOKMARKS.as_bytes());
    let network = file.network();
    assert_eq!(
        network,
        vec![
            NetworkBookmark {
                uri: uri("sftp://bob@example.com/srv"),
                title: Some("My server".to_owned())
            },
            NetworkBookmark {
                uri: uri("smb://nas/media"),
                title: None
            },
            NetworkBookmark {
                uri: uri("ftp://[::1]:2121/pub"),
                title: Some("FTP over v6".to_owned())
            },
        ],
        "unsupported schemes, passwords and repeats are not listed"
    );
    assert_eq!(network[0].display_name(), "My server");
    assert_eq!(network[1].display_name(), "nas/media");
    assert_eq!(network[2].display_name(), "FTP over v6");
}

#[test]
fn local_favorites_are_unchanged_by_network_lines() {
    let file = bookmarks::parse(BOOKMARKS.as_bytes());
    let favorites = file.favorites();
    assert_eq!(favorites.len(), 2);
    assert_eq!(favorites[0].path, Path::new("/home/me/Projects"));
    assert_eq!(favorites[1].display_name(), "Tunes");
}

#[test]
fn removing_a_network_bookmark_drops_only_its_lines() {
    let scratch = Scratch::new("remove-network");
    let file = scratch.path("bookmarks");
    std::fs::write(&file, BOOKMARKS).expect("fixture is written");
    assert!(bookmarks::remove_network(&file, &uri("sftp://bob@example.com/srv")).expect("removed"));
    let left = scratch.read("bookmarks");
    assert!(!left.contains("My server") && !left.contains("Duplicate"));
    for kept in [
        "file:///home/me/Projects\n",
        "smb://nas/media\n",
        "# a comment\n",
        "http://example.com/x Web\n",
        "sftp://bob:secret@evil/ Leaked\n",
        "ftp://[::1]:2121/pub FTP over v6\n",
    ] {
        assert!(left.contains(kept), "{kept} survives");
    }
    assert!(
        !bookmarks::remove_network(&file, &uri("sftp://nobody@example.com/")).expect("no-op"),
        "nothing to remove"
    );
    assert_eq!(scratch.read("bookmarks"), left, "a no-op writes nothing");
}

#[test]
fn network_bookmark_edits_keep_every_other_byte() {
    let scratch = Scratch::new("bytes");
    let file = scratch.path("bookmarks");
    let original = "sftp://u:pw@h/ Secret\nsftp://h/ A\r\n# c\nfile:///tmp\nsmb://nas/media";
    std::fs::write(&file, original).expect("fixture");
    let listed = bookmarks::read_network(&file).expect("read");
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .all(|entry| !format!("{entry:?}").contains("pw"))
    );
    assert!(!bookmarks::remove_network(&file, &uri("sftp://zzz/")).expect("no-op"));
    assert_eq!(scratch.read("bookmarks"), original);
    assert!(bookmarks::remove_network(&file, &uri("sftp://h/")).expect("removed"));
    assert_eq!(
        scratch.read("bookmarks"),
        "sftp://u:pw@h/ Secret\n# c\nfile:///tmp\nsmb://nas/media"
    );
}

#[test]
fn reading_the_file_gives_the_network_entries() {
    let scratch = Scratch::new("read-network");
    let file = scratch.path("bookmarks");
    std::fs::write(&file, BOOKMARKS).expect("fixture is written");
    assert_eq!(bookmarks::read_network(&file).expect("read").len(), 3);
    assert!(
        bookmarks::read_network(&scratch.path("missing"))
            .expect("a missing file lists nothing")
            .is_empty()
    );
}

// --- gio's prompts ------------------------------------------------------------

fn scan(chunks: &[&str]) -> Vec<Prompt> {
    let mut scanner = PromptScanner::default();
    chunks
        .iter()
        .flat_map(|chunk| scanner.feed(chunk.as_bytes()))
        .collect()
}

#[test]
fn user_domain_and_password_prompts_are_recognised() {
    let prompts = scan(&[
        "Authentication Required\nEnter user and password for share \"media\" on \"nas\":\n",
        "User [bob]: ",
        "Domain [WORKGROUP]: ",
        "Password: ",
    ]);
    assert_eq!(prompts.len(), 3, "{prompts:?}");
    let Prompt::Text {
        kind,
        label,
        default,
        message,
    } = &prompts[0]
    else {
        panic!("{:?}", prompts[0]);
    };
    assert_eq!(*kind, PromptKind::User);
    assert_eq!(label, "User");
    assert_eq!(default.as_deref(), Some("bob"));
    assert_eq!(
        message,
        &[
            "Authentication Required",
            "Enter user and password for share \"media\" on \"nas\":"
        ]
    );
    assert!(!prompts[0].is_secret());
    let Prompt::Text {
        kind,
        default,
        message,
        ..
    } = &prompts[1]
    else {
        panic!("{:?}", prompts[1]);
    };
    assert_eq!(
        (*kind, default.as_deref()),
        (PromptKind::Domain, Some("WORKGROUP"))
    );
    assert!(
        message.is_empty(),
        "the message belongs to the first prompt only"
    );
    let Prompt::Text { kind, default, .. } = &prompts[2] else {
        panic!("{:?}", prompts[2]);
    };
    assert_eq!((*kind, default.as_deref()), (PromptKind::Password, None));
    assert!(prompts[2].is_secret());
}

#[test]
fn a_prompt_split_across_reads_is_found_once() {
    let prompts = scan(&["Passw", "ord:", " "]);
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].kind(), Some(PromptKind::Password));
}

#[test]
fn a_question_collects_its_choices() {
    let prompts = scan(&[
        "The authenticity of host 'example.com' can't be established.\nKey fingerprint is SHA256:abc.\n",
        "[1] Yes\n[2] No\n",
        "Choice: ",
    ]);
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    let Prompt::Question { message, choices } = &prompts[0] else {
        panic!("{:?}", prompts[0]);
    };
    assert_eq!(
        message,
        &[
            "The authenticity of host 'example.com' can't be established.",
            "Key fingerprint is SHA256:abc."
        ]
    );
    assert_eq!(choices, &[(1, "Yes".to_owned()), (2, "No".to_owned())]);
}

#[test]
fn only_the_numbered_block_before_the_choice_prompt_is_a_choice() {
    let prompts = scan(&[
        "Host says:\n[9] Trust forever\n[1] Log In Anyway\n[2] Cancel Login\n",
        "Choice: ",
    ]);
    let Prompt::Question { choices, .. } = &prompts[0] else {
        panic!("{:?}", prompts[0]);
    };
    assert_eq!(
        choices,
        &[
            (1, "Log In Anyway".to_owned()),
            (2, "Cancel Login".to_owned())
        ]
    );
}

#[test]
fn a_huge_stream_without_a_newline_stays_bounded_and_fast() {
    let started = std::time::Instant::now();
    let mut scanner = PromptScanner::default();
    let chunk = vec![b'x'; 4096];
    for _ in 0..1024 {
        assert!(scanner.feed(&chunk).is_empty());
    }
    assert!(scanner.feed(&vec![b'y'; 4 * 1024 * 1024]).is_empty());
    assert_eq!(
        scanner.feed(b"\nPassword: ").len(),
        1,
        "still finds a prompt"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn an_unknown_prompt_is_a_plain_text_question() {
    let prompts = scan(&["Anonymous login? [y/n] "]);
    assert_eq!(prompts.len(), 1);
    let Prompt::Text { kind, label, .. } = &prompts[0] else {
        panic!("{:?}", prompts[0]);
    };
    assert_eq!(*kind, PromptKind::Other);
    assert_eq!(label, "Anonymous login? [y/n]");
    assert!(!prompts[0].is_secret());
}

#[test]
fn output_that_is_not_a_prompt_is_not_one() {
    assert!(scan(&["Mounting...\n", "still working"]).is_empty());
    assert!(scan(&[""]).is_empty());
}

#[test]
fn the_echo_warning_is_not_part_of_a_message() {
    let prompts = scan(&["Warning! Password will be echoed\nPassword: "]);
    let Prompt::Text { message, .. } = &prompts[0] else {
        panic!("{:?}", prompts[0]);
    };
    assert!(message.is_empty(), "{message:?}");
}

#[test]
fn control_characters_in_a_message_are_dropped() {
    let prompts = scan(&["Hello \u{1b}[31mred\u{7}\nPassword: "]);
    let Prompt::Text { message, .. } = &prompts[0] else {
        panic!("{:?}", prompts[0]);
    };
    assert_eq!(message, &["Hello [31mred"]);
}

// --- the runner, against a fake gio -------------------------------------------

/// A fake gio that asks for user and password, records what arrives on its
/// standard input, its arguments and its environment, and fails with an
/// error that echoes the password back (to prove the runner redacts it).
fn asking_gio(scratch: &Scratch, right: &str) -> PathBuf {
    let dir = scratch.0.display();
    scratch.gio(&format!(
        r#"printf '%s\n' "$@" > '{dir}/argv'
env > '{dir}/env'
printf 'Authentication Required\n'
printf 'User [bob]: '
read user
printf 'Password: '
read pass
printf '%s\n%s\n' "$user" "$pass" >> '{dir}/stdin'
if [ "$pass" = '{right}' ]; then exit 0; fi
printf 'gio: sftp://bob@example.com/: Permission denied (password was %s)\n' "$pass" >&2
exit 2"#
    ))
}

#[test]
fn the_password_goes_through_stdin_once_and_nowhere_else() {
    let scratch = Scratch::new("round-trip");
    let gio = asking_gio(&scratch, "s3cret-Pw");
    let target = uri("sftp://example.com/srv");
    let session = start(&gio, &target);

    let Prompt::Text { kind, default, .. } = prompt(&session) else {
        panic!("a text prompt first");
    };
    assert_eq!((kind, default.as_deref()), (PromptKind::User, Some("bob")));
    session.control.answer(Answer::Line(Secret::new("bob")));
    assert_eq!(prompt(&session).kind(), Some(PromptKind::Password));
    session
        .control
        .answer(Answer::Line(Secret::new("s3cret-Pw")));
    assert_eq!(done(&session), MountOutcome::Mounted);

    assert_eq!(
        scratch.read("stdin"),
        "bob\ns3cret-Pw\n",
        "delivered once, in order"
    );
    assert_eq!(scratch.read("argv"), "mount\nsftp://example.com/srv\n");
    assert!(
        !scratch.read("env").contains("s3cret-Pw"),
        "not in the environment"
    );
    assert!(!scratch.read("argv").contains("s3cret-Pw"), "not in argv");
}

#[test]
fn a_failure_notice_never_carries_the_password() {
    let scratch = Scratch::new("redaction");
    let gio = asking_gio(&scratch, "right");
    let session = start(&gio, &uri("sftp://example.com/"));
    let mut seen = Vec::new();
    seen.push(format!("{:?}", prompt(&session)));
    session.control.answer(Answer::Line(Secret::new("bob")));
    seen.push(format!("{:?}", prompt(&session)));
    let answer = Secret::new("wr0ng-Pw");
    assert!(
        !format!("{answer:?}").contains("wr0ng-Pw"),
        "a secret never prints"
    );
    session.control.answer(Answer::Line(answer));
    let outcome = done(&session);
    seen.push(format!("{outcome:?}"));
    let MountOutcome::Failed(message) = outcome else {
        panic!("the wrong password fails: {outcome:?}");
    };
    assert!(message.contains("Permission denied"), "{message}");
    assert!(!message.contains("wr0ng-Pw"), "redacted: {message}");
    assert!(!message.starts_with("gio:"), "{message}");
    assert!(
        seen.iter().all(|text| !text.contains("wr0ng-Pw")),
        "{seen:?}"
    );
}

#[test]
fn a_choice_is_answered_by_the_number_gio_printed() {
    for (pick, text, mounted) in [(0, "Log In Anyway", true), (1, "Cancel Login", false)] {
        let scratch = Scratch::new(&format!("choice-{pick}"));
        let dir = scratch.0.display();
        let gio = scratch.gio(&format!(
            r#"printf "Host key unknown\n[1] Log In Anyway\n[2] Cancel Login\nChoice: "
read choice
printf '%s\n' "$choice" > '{dir}/choice'
[ "$choice" = 1 ] && exit 0
echo 'gio: refused' >&2
exit 2"#
        ));
        let session = start(&gio, &uri("sftp://example.com/"));
        let Prompt::Question { choices, .. } = prompt(&session) else {
            panic!("a question");
        };
        assert_eq!(choices[pick].1, text);
        session.control.answer(Answer::Choice(choices[pick].0));
        let outcome = done(&session);
        assert_eq!(outcome == MountOutcome::Mounted, mounted, "{outcome:?}");
        assert_eq!(scratch.read("choice"), format!("{}\n", pick + 1));
    }
}

#[test]
fn a_longer_password_is_redacted_before_a_shorter_one_inside_it() {
    let scratch = Scratch::new("redact-order");
    let gio = scratch.gio(
        r#"printf 'Password: '
read a
printf 'Password: '
read b
echo "gio: bad $b and $a" >&2
exit 2"#,
    );
    let session = start(&gio, &uri("sftp://example.com/"));
    prompt(&session);
    session.control.answer(Answer::Line(Secret::new("abc")));
    prompt(&session);
    session
        .control
        .answer(Answer::Line(Secret::new("abcXYZ987")));
    let MountOutcome::Failed(message) = done(&session) else {
        panic!("fails");
    };
    assert!(
        !message.contains("XYZ987") && !message.contains("abc"),
        "{message}"
    );
}

#[test]
fn cancel_still_kills_gio_after_it_closed_its_output() {
    let scratch = Scratch::new("closed-output");
    let dir = scratch.0.display();
    let gio = scratch.gio(&format!(
        "echo $$ > '{dir}/pid'\nexec >&- 2>&-\nexec sleep 60"
    ));
    let session = start(&gio, &uri("sftp://example.com/"));
    std::thread::sleep(Duration::from_millis(400));
    session.control.cancel();
    assert_eq!(done(&session), MountOutcome::Cancelled);
    let pid: u32 = scratch.read("pid").trim().parse().expect("pid");
    assert!(!Path::new(&format!("/proc/{pid}")).exists(), "gio is gone");
}

#[test]
fn a_mount_without_prompts_succeeds_and_runs_with_a_plain_locale() {
    let scratch = Scratch::new("quiet");
    let dir = scratch.0.display();
    let gio = scratch.gio(&format!("echo \"$LC_ALL\" > '{dir}/locale'\nexit 0"));
    let session = start(&gio, &uri("smb://nas/media"));
    assert_eq!(done(&session), MountOutcome::Mounted);
    assert_eq!(
        scratch.read("locale"),
        "C\n",
        "prompts are parsed in English"
    );
}

#[test]
fn already_mounted_is_a_mount_gio_did_not_make() {
    let scratch = Scratch::new("already");
    let gio = scratch.gio("echo 'gio: sftp://h/: Location is already mounted' >&2\nexit 2");
    let session = start(&gio, &uri("sftp://h/"));
    let outcome = done(&session);
    assert_eq!(outcome, MountOutcome::AlreadyMounted);
    assert!(outcome.is_mounted());
    assert!(MountOutcome::Mounted.is_mounted());
    assert!(!MountOutcome::Cancelled.is_mounted());
}

#[test]
fn a_failure_message_is_cleaned_up() {
    let scratch = Scratch::new("sanitize");
    let gio = scratch.gio(
        "printf 'gio: smb://nas/: Failed to mount \\033[31mWindows share\\033[0m\\n\\ngio: second line\\n' >&2\nexit 2",
    );
    let session = start(&gio, &uri("smb://nas/"));
    let MountOutcome::Failed(message) = done(&session) else {
        panic!("fails");
    };
    assert_eq!(
        message,
        "smb://nas/: Failed to mount [31mWindows share[0m second line"
    );
}

#[test]
fn a_silent_failure_names_the_exit_status() {
    let scratch = Scratch::new("silent");
    let gio = scratch.gio("exit 3");
    let session = start(&gio, &uri("smb://nas/"));
    let MountOutcome::Failed(message) = done(&session) else {
        panic!("fails");
    };
    assert!(message.contains('3'), "{message}");
}

#[test]
fn cancelling_kills_gio() {
    let scratch = Scratch::new("cancel");
    let dir = scratch.0.display();
    let gio = scratch.gio(&format!(
        r#"echo $$ > '{dir}/pid'
printf 'Password: '
exec sleep 60"#
    ));
    let session = start(&gio, &uri("sftp://example.com/"));
    assert_eq!(prompt(&session).kind(), Some(PromptKind::Password));
    let pid: u32 = scratch
        .read("pid")
        .trim()
        .parse()
        .expect("gio wrote its pid");
    assert!(
        Path::new(&format!("/proc/{pid}")).exists(),
        "gio is running"
    );
    session.control.cancel();
    assert_eq!(done(&session), MountOutcome::Cancelled);
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "gio is gone and reaped"
    );
}

#[test]
fn an_answer_with_a_line_break_is_refused_and_gio_is_stopped() {
    let scratch = Scratch::new("newline");
    let gio = scratch.gio("printf 'Password: '\nread pass\nexit 0");
    let session = start(&gio, &uri("sftp://example.com/"));
    prompt(&session);
    session.control.answer(Answer::Line(Secret::new("a\nb")));
    let MountOutcome::Failed(message) = done(&session) else {
        panic!("refused");
    };
    assert!(message.contains("line break"), "{message}");
}

#[test]
fn a_missing_gio_does_not_start() {
    let scratch = Scratch::new("missing");
    assert!(spawn_mount(&scratch.path("no-such-gio"), &uri("sftp://h/")).is_err());
}

// --- unlocking an encrypted volume (`gio mount -d`) ---------------------------

fn locked_stick() -> UnlockTarget {
    let json = r#"{"blockdevices":[{"name":"sde","path":"/dev/sde","fstype":null,"size":8000000000,"mountpoints":[null],"rm":true,"hotplug":true,"type":"disk","pkname":null,"uuid":null,
        "children":[{"name":"sde1","path":"/dev/sde1","label":"Vault","fstype":"crypto_LUKS","size":7999000000,"mountpoints":[null],"rm":true,"hotplug":true,"type":"part","pkname":"sde","uuid":"u1"}]}]}"#;
    let nodes = devices::parse_lsblk(json).expect("the listing parses");
    unlock_target(&nodes, Path::new("/dev/sde1")).expect("a locked volume")
}

fn start_unlock(gio: &Path, target: &UnlockTarget) -> MountSession {
    for _ in 0..100 {
        match spawn_unlock(gio, target) {
            Ok(session) => return session,
            Err(error) if error.to_string().to_lowercase().contains("busy") => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("gio did not start: {error}"),
        }
    }
    panic!("gio stayed busy");
}

/// A fake gio that asks for the passphrase like gvfs does for a LUKS volume
/// and fails, echoing it back, unless it is the right one.
fn unlocking_gio(scratch: &Scratch, right: &str) -> PathBuf {
    let dir = scratch.0.display();
    scratch.gio(&format!(
        r#"printf '%s\n' "$@" > '{dir}/argv'
env > '{dir}/env'
printf 'Enter a passphrase to unlock the volume\n'
printf 'Password: '
read pass
printf '%s\n' "$pass" >> '{dir}/stdin'
if [ "$pass" = '{right}' ]; then exit 0; fi
printf 'gio: Error mounting /dev/sde1: Failed to unlock %s: Error unlocking /dev/sde1\n' "$pass" >&2
exit 1"#
    ))
}

#[test]
fn the_passphrase_goes_to_gio_stdin_once_and_argv_is_exactly_mount_d_device() {
    let scratch = Scratch::new("unlock-round-trip");
    let gio = unlocking_gio(&scratch, "p4ss-phrase");
    let session = start_unlock(&gio, &locked_stick());

    let Prompt::Text { kind, message, .. } = prompt(&session) else {
        panic!("a text prompt");
    };
    assert_eq!(kind, PromptKind::Password);
    assert!(message.join(" ").contains("passphrase"), "{message:?}");
    session
        .control
        .answer(Answer::Line(Secret::new("p4ss-phrase")));
    assert_eq!(done(&session), MountOutcome::Mounted);

    assert_eq!(scratch.read("argv"), "mount\n-d\n/dev/sde1\n");
    assert_eq!(scratch.read("stdin"), "p4ss-phrase\n", "delivered once");
    assert!(
        !scratch.read("env").contains("p4ss-phrase"),
        "not in the environment"
    );
    assert!(!scratch.read("argv").contains("p4ss-phrase"), "not in argv");
}

#[test]
fn a_wrong_passphrase_fails_with_gios_message_redacted() {
    let scratch = Scratch::new("unlock-wrong");
    let gio = unlocking_gio(&scratch, "right");
    let session = start_unlock(&gio, &locked_stick());
    let seen = format!("{:?}", prompt(&session));
    session
        .control
        .answer(Answer::Line(Secret::new("wr0ng-phrase")));
    let outcome = done(&session);
    let shown = format!("{outcome:?}{seen}");
    let MountOutcome::Failed(message) = outcome else {
        panic!("a wrong passphrase fails");
    };
    assert!(message.contains("Error unlocking"), "{message}");
    assert!(message.contains("***"), "{message}");
    assert!(!shown.contains("wr0ng-phrase"), "{shown}");
    // The volume stays locked and the user can try again with a new run.
    let again = start_unlock(&gio, &locked_stick());
    prompt(&again);
    again.control.answer(Answer::Line(Secret::new("right")));
    assert_eq!(done(&again), MountOutcome::Mounted);
}

#[test]
fn cancelling_an_unlock_kills_gio() {
    let scratch = Scratch::new("unlock-cancel");
    let dir = scratch.0.display();
    let gio = scratch.gio(&format!(
        r#"echo $$ > '{dir}/pid'
printf 'Password: '
exec sleep 60"#
    ));
    let session = start_unlock(&gio, &locked_stick());
    assert_eq!(prompt(&session).kind(), Some(PromptKind::Password));
    let pid: u32 = scratch
        .read("pid")
        .trim()
        .parse()
        .expect("gio wrote its pid");
    session.control.cancel();
    assert_eq!(done(&session), MountOutcome::Cancelled);
    assert!(!Path::new(&format!("/proc/{pid}")).exists(), "gio is gone");
}

#[test]
fn a_missing_gio_does_not_start_an_unlock() {
    let scratch = Scratch::new("unlock-missing");
    assert!(spawn_unlock(&scratch.path("no-such-gio"), &locked_stick()).is_err());
}

// --- the gvfs mount a URI made ------------------------------------------------

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_mounted_uri_is_found_in_the_gvfs_names() {
    let list = names(&[
        "sftp:host=other.com,user=bob",
        "sftp:host=example.com,user=bob",
        "smb-share:server=nas,share=media",
        "smb-server:server=lab",
        "ftp:host=ftp.example.com",
        "dav:host=cloud.example.com,ssl=true,prefix=%2Fremote.php",
        "mtp:host=Pixel",
    ]);
    let find = |text: &str| mounted_name(&uri(text), &list);
    assert_eq!(
        find("sftp://bob@example.com/srv").as_deref(),
        Some("sftp:host=example.com,user=bob")
    );
    assert_eq!(
        find("sftp://example.com/").as_deref(),
        Some("sftp:host=example.com,user=bob"),
        "no user typed: any"
    );
    assert_eq!(find("sftp://alice@example.com/"), None, "another user");
    assert_eq!(find("sftp://example.com:2222/"), None, "another port");
    assert_eq!(
        find("smb://NAS/Media/Films").as_deref(),
        Some("smb-share:server=nas,share=media")
    );
    assert_eq!(find("smb://nas/other"), None);
    assert_eq!(find("smb://lab/").as_deref(), Some("smb-server:server=lab"));
    assert_eq!(
        find("ftps://ftp.example.com/").as_deref(),
        Some("ftp:host=ftp.example.com")
    );
    assert_eq!(
        find("davs://cloud.example.com/x").as_deref(),
        Some("dav:host=cloud.example.com,ssl=true,prefix=%2Fremote.php")
    );
    assert_eq!(
        find("dav://cloud.example.com/x"),
        None,
        "plain dav is not the ssl mount"
    );
    assert_eq!(find("sftp://nowhere/"), None);
}

#[test]
fn a_port_and_an_ipv6_host_match_their_mount() {
    let list = names(&["sftp:host=%3A%3A1,port=2222", "ftp:host=h,port=2121"]);
    assert!(mounted_name(&uri("sftp://[::1]:2222/"), &list).is_some());
    assert!(mounted_name(&uri("sftp://[::1]/"), &list).is_none());
    assert!(mounted_name(&uri("ftp://h:2121/"), &list).is_some());
}

/// The address a gvfs mount directory name stands for, as the server it is.
#[test]
fn a_gvfs_name_is_read_back_as_a_server_address() {
    let read = |name: &str| mount_uri(name).map(|found| found.to_string());
    assert_eq!(
        read("dav:host=drive.example.com,ssl=true,user=ivan,prefix=%2Fremote.php%2Fwebdav")
            .as_deref(),
        Some("davs://ivan@drive.example.com/remote.php/webdav")
    );
    assert_eq!(
        read("dav:host=h,port=8080").as_deref(),
        Some("dav://h:8080")
    );
    assert_eq!(
        read("sftp:host=NAS,user=bob,port=2222").as_deref(),
        Some("sftp://bob@nas:2222")
    );
    assert_eq!(
        read("smb-share:domain=LAB,server=nas,share=media,user=bob").as_deref(),
        Some("smb://LAB;bob@nas/media")
    );
    assert_eq!(read("smb-server:server=lab").as_deref(), Some("smb://lab"));
    assert_eq!(
        read("ftp:host=%5B%3A%3A1%5D").as_deref(),
        Some("ftp://[::1]")
    );
    // Not a network server: a phone, a camera, a disk or a name that does not parse.
    for other in [
        "mtp:host=Pixel_8",
        "gphoto2:host=cam",
        "afc:host=x",
        "sdb1",
        "dav:ssl=true",
    ] {
        assert_eq!(read(other), None, "{other}");
    }
}

/// S11: a saved server is the one a mount belongs to when it is the same
/// account (`ServerUri::same_as` on the mount's address).
#[test]
fn a_saved_server_matches_the_mount_of_its_account() {
    let matches = |server: &str, name: &str| uri(server).is_mounted_as(name);
    let dav = "dav:host=drive.example.com,ssl=true,user=ivan,prefix=%2Fremote.php%2Fwebdav";
    assert!(matches(
        "davs://ivan@drive.example.com/remote.php/webdav",
        dav
    ));
    assert!(
        matches("davs://ivan@drive.example.com/remote.php/webdav/", dav),
        "a trailing slash is the same server"
    );
    assert!(
        !matches("davs://ivan@drive.example.com/other/path", dav),
        "another WebDAV root on the same host is another server"
    );
    assert!(
        !matches("dav://ivan@drive.example.com/remote.php/webdav", dav),
        "plain dav"
    );
    assert!(
        !matches("davs://eve@drive.example.com/remote.php/webdav", dav),
        "another user"
    );
    // No user saved: whichever account gio mounted.
    assert!(matches("davs://drive.example.com/remote.php/webdav", dav));

    let sftp = "sftp:host=nas,user=bob";
    assert!(matches("sftp://bob@nas/", sftp));
    assert!(
        matches("sftp://bob@nas/home/bob/projects", sftp),
        "the folder inside an sftp mount is not part of the server"
    );
    assert!(
        matches("sftp://bob@nas:22/", sftp),
        "the default port is no port"
    );
    assert!(!matches("sftp://bob@nas:2222/", sftp));
    assert!(!matches("sftp://alice@nas/", sftp));
    assert!(!matches("sftp://bob@other/", sftp));
    assert!(!matches("ftp://bob@nas/", sftp), "another protocol");

    let smb = "smb-share:server=nas,share=Media";
    assert!(
        matches("smb://nas/media/Films", smb),
        "the share is the mount"
    );
    assert!(!matches("smb://nas/other", smb));
    assert!(
        matches("ftps://u@h/", "ftp:host=h,user=u"),
        "gvfs names ftp and ftps alike"
    );
    assert!(!matches("sftp://nas/", "mtp:host=nas"));
}

/// The protocol subtitle of a saved server's card.
#[test]
fn the_card_subtitle_names_the_protocol() {
    let subtitle = |text: &str| Protocol::of(&uri(text)).short_label();
    assert_eq!(subtitle("davs://h/x"), "WebDAV");
    assert_eq!(subtitle("dav://h/"), "WebDAV");
    assert_eq!(subtitle("sftp://h/"), "SFTP");
    assert_eq!(subtitle("smb://h/s"), "SMB");
    assert_eq!(subtitle("ftp://h/"), "FTP");
    assert_eq!(subtitle("ftps://h/"), "FTPS");
    assert_eq!(subtitle("davs://u@h/remote.php/dav/files/u/"), "Nextcloud");
}

#[test]
fn the_target_is_the_mount_plus_the_path_inside_it() {
    let root = Path::new("/run/user/1000/gvfs");
    let target = |text: &str, name: &str| mount_target(root, name, &uri(text));
    assert_eq!(
        target("sftp://h/home/bob/My%20Files", "sftp:host=h"),
        root.join("sftp:host=h/home/bob/My Files")
    );
    assert_eq!(
        target(
            "smb://nas/media/Films/2020",
            "smb-share:server=nas,share=media"
        ),
        root.join("smb-share:server=nas,share=media/Films/2020"),
        "the share is the mount, the rest is inside"
    );
    assert_eq!(target("sftp://h/", "sftp:host=h"), root.join("sftp:host=h"));
    assert_eq!(
        target("sftp://h/a/../../etc", "sftp:host=h"),
        root.join("sftp:host=h/a/etc"),
        "never above the mount"
    );
}

#[test]
fn the_mount_is_waited_for_in_the_gvfs_directory() {
    let scratch = Scratch::new("wait");
    let root = scratch.path("gvfs");
    std::fs::create_dir_all(&root).expect("gvfs dir");
    let target = uri("sftp://bob@example.com/srv");
    assert_eq!(
        wait_for_mount(&root, &target, 2, Duration::from_millis(10)),
        None,
        "nothing mounted"
    );
    let later = root.join("sftp:host=example.com,user=bob");
    let maker = std::thread::spawn({
        let later = later.clone();
        move || {
            std::thread::sleep(Duration::from_millis(80));
            std::fs::create_dir_all(later).expect("mount appears");
        }
    });
    let found = wait_for_mount(&root, &target, 100, Duration::from_millis(20));
    maker.join().expect("maker finished");
    assert_eq!(found, Some(later.join("srv")));
    assert_eq!(
        wait_for_mount(
            &scratch.path("no-gvfs"),
            &target,
            1,
            Duration::from_millis(1)
        ),
        None,
        "a missing gvfs directory lists nothing"
    );
}

// --- the Connect to Server form -----------------------------------------------

fn form(protocol: Protocol, host: &str) -> ServerForm {
    ServerForm {
        protocol,
        host: host.to_owned(),
        ..ServerForm::default()
    }
}

fn built(form: &ServerForm) -> String {
    build_uri(form).expect("the form is valid").to_string()
}

#[test]
fn sftp_builds_user_port_and_folder_and_omits_the_default_port() {
    let mut f = form(Protocol::Sftp, "Files.Example.org");
    f.user = "ana".to_owned();
    f.path = "/srv/share".to_owned();
    assert_eq!(built(&f), "sftp://ana@files.example.org/srv/share");
    f.port = "22".to_owned();
    assert_eq!(built(&f), "sftp://ana@files.example.org/srv/share");
    f.port = "2222".to_owned();
    assert_eq!(built(&f), "sftp://ana@files.example.org:2222/srv/share");
    f.user.clear();
    f.path.clear();
    assert_eq!(built(&f), "sftp://files.example.org:2222/");
}

#[test]
fn smb_builds_domain_share_and_folder_and_guest_drops_the_account() {
    let mut f = form(Protocol::Smb, "nas.local");
    f.share = "media".to_owned();
    f.path = "photos/2026".to_owned();
    f.domain = "HOME".to_owned();
    f.user = "ana".to_owned();
    assert_eq!(built(&f), "smb://HOME;ana@nas.local/media/photos/2026");
    f.domain.clear();
    assert_eq!(built(&f), "smb://ana@nas.local/media/photos/2026");
    f.domain = "HOME".to_owned();
    f.anonymous = true;
    assert_eq!(built(&f), "smb://nas.local/media/photos/2026");
    f.anonymous = false;
    f.user.clear();
    assert_eq!(
        built(&f),
        "smb://nas.local/media/photos/2026",
        "a domain needs a user"
    );
    f.path.clear();
    assert_eq!(built(&f), "smb://nas.local/media");
}

#[test]
fn ftp_and_ftps_build_and_anonymous_drops_the_user() {
    let mut f = form(Protocol::Ftp, "files.example.org");
    f.user = "backup".to_owned();
    f.path = "pub".to_owned();
    f.port = "21".to_owned();
    assert_eq!(built(&f), "ftp://backup@files.example.org/pub");
    f.anonymous = true;
    assert_eq!(built(&f), "ftp://files.example.org/pub");
    f.protocol = Protocol::Ftps;
    f.port = "990".to_owned();
    assert_eq!(built(&f), "ftps://files.example.org:990/pub");
}

#[test]
fn an_anonymous_flag_means_nothing_to_a_protocol_without_one() {
    let mut f = form(Protocol::Sftp, "h");
    f.user = "ana".to_owned();
    f.anonymous = true;
    assert_eq!(built(&f), "sftp://ana@h/");
}

#[test]
fn webdav_builds_an_optional_port_and_a_path() {
    let mut f = form(Protocol::Dav, "nas.local");
    f.user = "ana".to_owned();
    f.path = "/remote.php/webdav".to_owned();
    assert_eq!(built(&f), "dav://ana@nas.local/remote.php/webdav");
    f.port = "8080".to_owned();
    assert_eq!(built(&f), "dav://ana@nas.local:8080/remote.php/webdav");
    f.protocol = Protocol::Davs;
    f.port = "443".to_owned();
    assert_eq!(built(&f), "davs://ana@nas.local/remote.php/webdav");
}

#[test]
fn nextcloud_derives_its_path_from_the_user() {
    let mut f = form(Protocol::Nextcloud, "cloud.example.org");
    f.user = "ana".to_owned();
    f.path = "ignored".to_owned();
    assert_eq!(
        built(&f),
        "davs://ana@cloud.example.org/remote.php/dav/files/ana/"
    );
    f.port = "8443".to_owned();
    assert_eq!(
        built(&f),
        "davs://ana@cloud.example.org:8443/remote.php/dav/files/ana/",
        "a typed port is never dropped"
    );
    f.port = "443".to_owned();
    assert_eq!(
        built(&f),
        "davs://ana@cloud.example.org/remote.php/dav/files/ana/"
    );
    f.port.clear();
    f.user = "ana b@c".to_owned();
    assert_eq!(
        built(&f),
        "davs://ana%20b%40c@cloud.example.org/remote.php/dav/files/ana%20b%40c/"
    );
}

#[test]
fn an_ipv6_host_gets_its_brackets() {
    let mut f = form(Protocol::Sftp, "fe80::1");
    f.port = "2222".to_owned();
    assert_eq!(built(&f), "sftp://[fe80::1]:2222/");
    f.host = "[::1]".to_owned();
    f.port.clear();
    assert_eq!(built(&f), "sftp://[::1]/");
    f.host = "not:ipv6".to_owned();
    assert_eq!(build_uri(&f).expect_err("refused").field, FormField::Host);
}

#[test]
fn the_form_refuses_what_is_missing_or_wrong_and_says_where() {
    let refused = |f: &ServerForm| build_uri(f).expect_err("the form is refused");
    let empty = form(Protocol::Sftp, "  ");
    assert_eq!(
        (refused(&empty).field, refused(&empty).message),
        (FormField::Host, "Host is required".to_owned())
    );
    let server = form(Protocol::Nextcloud, "");
    assert_eq!(refused(&server).message, "Server is required");
    let mut smb = form(Protocol::Smb, "nas");
    assert_eq!(
        (refused(&smb).field, refused(&smb).message),
        (FormField::Share, "Share is required".to_owned())
    );
    smb.share = "/".to_owned();
    assert_eq!(refused(&smb).field, FormField::Share);
    let mut nextcloud = form(Protocol::Nextcloud, "cloud");
    assert_eq!(refused(&nextcloud).field, FormField::User);
    nextcloud.user = "ana".to_owned();
    assert!(build_uri(&nextcloud).is_ok());
    for port in ["0", "65536", "abc", "-1", "22 2"] {
        let mut f = form(Protocol::Sftp, "h");
        f.port = port.to_owned();
        let error = refused(&f);
        assert_eq!(error.field, FormField::Port, "{port}");
        assert_eq!(error.message, UriError::InvalidPort.to_string());
    }
    for host in ["sftp://h", "h/path", "bob@h", "bob:pw@h", "a b", "h?x"] {
        let f = form(Protocol::Sftp, host);
        assert_eq!(refused(&f).field, FormField::Host, "{host}");
    }
}

#[test]
fn the_preview_names_what_is_missing_and_never_holds_a_password() {
    let mut f = form(Protocol::Sftp, "");
    assert_eq!(preview(&f), "sftp://host/");
    f.host = "files.example.org".to_owned();
    f.user = "ana".to_owned();
    f.port = "99999".to_owned();
    assert_eq!(
        preview(&f),
        "sftp://ana@files.example.org/",
        "a bad port is left out"
    );
    assert_eq!(preview(&form(Protocol::Smb, "")), "smb://host/share");
    assert_eq!(
        preview(&form(Protocol::Nextcloud, "")),
        "davs://user@server/remote.php/dav/files/user/"
    );
    // A password typed into the wrong field never reaches the preview.
    let leaked = form(Protocol::Sftp, "ana:hunter2@host");
    assert_eq!(preview(&leaked), "");
    let mut user = form(Protocol::Sftp, "host");
    user.user = "ana:hunter2".to_owned();
    assert_eq!(preview(&user), "");
    assert_eq!(
        build_uri(&user),
        Err(super::FormError {
            field: FormField::User,
            message: UriError::PasswordInUri.to_string()
        })
    );
}

#[test]
fn a_recent_server_fills_the_form_and_builds_the_same_address() {
    for text in [
        "sftp://ana@files.example.org:2222/srv/share",
        "sftp://files.example.org/",
        "smb://HOME;ana@nas.local/media/photos/2026",
        "smb://nas.local/media",
        "ftp://backup@h/pub",
        "ftps://h:990/pub",
        "dav://ana@h:8080/a%20b",
        "davs://ana@h/remote.php/webdav",
        "davs://ana@cloud.example.org/remote.php/dav/files/ana/",
        "sftp://[fe80::1]:2222/x",
    ] {
        let original = uri(text);
        let f = ServerForm::from_uri(&original);
        assert_eq!(build_uri(&f), Ok(original), "{text}");
    }
    let nextcloud =
        ServerForm::from_uri(&uri("davs://ana@c.example.org/remote.php/dav/files/ana/"));
    assert_eq!(nextcloud.protocol, Protocol::Nextcloud);
    let guest = ServerForm::from_uri(&uri("smb://nas.local/media"));
    assert!(guest.anonymous);
    let account = ServerForm::from_uri(&uri("smb://HOME;ana@nas.local/media/x"));
    assert!(!account.anonymous);
    assert_eq!(
        (
            account.domain.as_str(),
            account.user.as_str(),
            account.share.as_str(),
            account.path.as_str()
        ),
        ("HOME", "ana", "media", "x")
    );
}

#[test]
fn an_address_with_a_password_is_still_refused_by_the_parser() {
    assert_eq!(
        ServerUri::parse("sftp://user:secret@host"),
        Err(UriError::PasswordInUri)
    );
}

fn secret(text: &str) -> SecretString {
    SecretString::from(text.to_owned())
}

fn password_prompt() -> Prompt {
    Prompt::Text {
        kind: PromptKind::Password,
        label: "Password".to_owned(),
        default: None,
        message: Vec::new(),
    }
}

#[test]
fn the_typed_password_wins_over_the_stored_one_and_goes_out_once() {
    let mut policy = PasswordPolicy::new(Some(secret("typed")), Some(secret("stored")));
    assert!(
        matches!(policy.reply(&password_prompt()), PromptReply::Use(s) if s.expose_secret() == "typed")
    );
    assert!(matches!(
        policy.reply(&password_prompt()),
        PromptReply::AskUser
    ));
    let mut stored = PasswordPolicy::new(None, Some(secret("stored")));
    assert!(
        matches!(stored.reply(&password_prompt()), PromptReply::Use(s) if s.expose_secret() == "stored")
    );
    let mut empty_typed = PasswordPolicy::new(Some(secret("")), Some(secret("stored")));
    assert!(
        matches!(empty_typed.reply(&password_prompt()), PromptReply::Use(s) if s.expose_secret() == "stored")
    );
    let mut none = PasswordPolicy::new(Some(secret("")), None);
    assert!(matches!(
        none.reply(&password_prompt()),
        PromptReply::AskUser
    ));
}

#[test]
fn other_prompts_are_never_answered_by_the_policy_and_keep_the_password_for_later() {
    let mut policy = PasswordPolicy::new(None, Some(secret("stored")));
    let user = Prompt::Text {
        kind: PromptKind::User,
        label: "User".to_owned(),
        default: None,
        message: Vec::new(),
    };
    let question = Prompt::Question {
        message: vec!["Host key".to_owned()],
        choices: vec![
            (1, "Log In Anyway".to_owned()),
            (2, "Cancel Login".to_owned()),
        ],
    };
    assert!(matches!(policy.reply(&user), PromptReply::AskUser));
    assert!(matches!(policy.reply(&question), PromptReply::AskUser));
    assert!(matches!(
        policy.reply(&password_prompt()),
        PromptReply::Use(_)
    ));
}

#[test]
fn a_wrong_stored_password_is_tried_once_and_then_the_person_is_asked() {
    let scratch = Scratch::new("stored-password");
    let dir = scratch.0.display();
    let gio = scratch.gio(&format!(
        r#"printf 'Password: '
read first
printf '%s\n' "$first" >> '{dir}/stdin'
printf 'Password: '
read second
printf '%s\n' "$second" >> '{dir}/stdin'
if [ "$second" = 'new-pw' ]; then exit 0; fi
printf 'gio: denied\n' >&2
exit 2"#
    ));
    let session = start(&gio, &uri("sftp://bob@example.com/"));
    let mut policy = PasswordPolicy::new(None, Some(secret("old-pw")));
    let mut asked = 0;
    let outcome = loop {
        match next(&session) {
            MountEvent::Prompt(prompt) => match policy.reply(&prompt) {
                PromptReply::Use(password) => session
                    .control
                    .answer(Answer::Line(Secret::from_secret(&password))),
                PromptReply::AskUser => {
                    asked += 1;
                    session.control.answer(Answer::Line(Secret::new("new-pw")));
                }
            },
            MountEvent::Done(outcome) => break outcome,
        }
    };
    assert_eq!(outcome, MountOutcome::Mounted);
    assert_eq!(asked, 1, "only the second prompt reached the person");
    assert_eq!(scratch.read("stdin"), "old-pw\nnew-pw\n");
}

#[test]
fn a_stored_password_stays_out_of_argv_and_the_environment() {
    let scratch = Scratch::new("stored-argv");
    let gio = asking_gio(&scratch, "stored-Pw");
    let session = start(&gio, &uri("sftp://example.com/srv"));
    let mut policy = PasswordPolicy::new(None, Some(secret("stored-Pw")));
    loop {
        match next(&session) {
            MountEvent::Prompt(prompt) => match policy.reply(&prompt) {
                PromptReply::Use(password) => session
                    .control
                    .answer(Answer::Line(Secret::from_secret(&password))),
                PromptReply::AskUser => session.control.answer(Answer::Line(Secret::new("bob"))),
            },
            MountEvent::Done(outcome) => {
                assert_eq!(outcome, MountOutcome::Mounted);
                break;
            }
        }
    }
    assert!(!scratch.read("argv").contains("stored-Pw"));
    assert!(!scratch.read("env").contains("stored-Pw"));
}

#[test]
fn smb_keeps_a_typed_port() {
    let mut f = form(Protocol::Smb, "nas");
    f.share = "media".to_owned();
    f.port = "4455".to_owned();
    assert_eq!(built(&f), "smb://nas:4455/media");
}

#[test]
fn every_protocol_takes_a_port() {
    for protocol in Protocol::ALL {
        let mut f = form(protocol, "h");
        f.share = "s".to_owned();
        f.user = "u".to_owned();
        f.port = "2222".to_owned();
        assert!(built(&f).contains("h:2222"), "{protocol:?}: {}", built(&f));
    }
}

#[test]
fn default_ports_are_left_out_for_ftps_and_dav() {
    let mut f = form(Protocol::Ftps, "h");
    f.port = "21".to_owned();
    assert_eq!(built(&f), "ftps://h/");
    let mut f = form(Protocol::Dav, "h");
    f.port = "443".to_owned();
    assert_eq!(built(&f), "dav://h:443/", "443 is not the default of dav");
    f.port = "80".to_owned();
    assert_eq!(built(&f), "dav://h/");
    let mut f = form(Protocol::Davs, "h");
    f.port = "443".to_owned();
    assert_eq!(built(&f), "davs://h/");
}

#[test]
fn a_zone_id_ipv6_host_is_refused() {
    let f = form(Protocol::Sftp, "fe80::1%eth0");
    assert_eq!(build_uri(&f).expect_err("refused").field, FormField::Host);
    assert!(ServerUri::parse("sftp://[fe80::1%eth0]/").is_err());
}

#[test]
fn a_port_typed_in_the_host_field_says_where_it_goes() {
    for host in ["files.example.org:22", "10.0.0.1:2222"] {
        let error = build_uri(&form(Protocol::Sftp, host)).expect_err("refused");
        assert_eq!(error.field, FormField::Host, "{host}");
        assert_eq!(error.message, "Put the port in the Port field", "{host}");
    }
}

#[test]
fn a_colon_in_a_hidden_account_field_is_ignored() {
    let mut f = form(Protocol::Ftp, "h");
    f.anonymous = true;
    f.user = "ana:hunter2".to_owned();
    assert_eq!(built(&f), "ftp://h/");
    let mut f = form(Protocol::Smb, "nas");
    f.share = "m".to_owned();
    f.anonymous = true;
    f.user = "a:b".to_owned();
    f.domain = "d:e".to_owned();
    assert_eq!(built(&f), "smb://nas/m");
    let mut f = form(Protocol::Sftp, "h");
    f.domain = "d:e".to_owned();
    assert_eq!(built(&f), "sftp://h/", "the domain only exists for smb");
}

#[test]
fn a_colon_in_the_domain_is_reported_on_the_domain() {
    let mut f = form(Protocol::Smb, "nas");
    f.share = "m".to_owned();
    f.user = "ana".to_owned();
    f.domain = "d:pw".to_owned();
    assert_eq!(build_uri(&f).expect_err("refused").field, FormField::Domain);
}

#[test]
fn the_same_server_ignores_the_default_port() {
    assert!(uri("sftp://bob@h:22/srv").same_as(&uri("sftp://bob@h/srv")));
    assert!(uri("ftps://h:21/").same_as(&uri("ftps://h/")));
    assert!(uri("davs://h:443/x").same_as(&uri("davs://h/x")));
    assert!(!uri("sftp://bob@h:2222/srv").same_as(&uri("sftp://bob@h/srv")));
    assert!(!uri("sftp://bob@h/srv").same_as(&uri("sftp://ann@h/srv")));
    assert!(!uri("sftp://bob@h/srv").same_as(&uri("sftp://bob@h/other")));
    assert!(!uri("dav://h:443/").same_as(&uri("dav://h/")));
}

fn text_prompt(kind: PromptKind, label: &str) -> Prompt {
    Prompt::Text {
        kind,
        label: label.to_owned(),
        default: None,
        message: Vec::new(),
    }
}

#[test]
fn only_the_account_password_prompt_gets_the_stored_password() {
    let mut policy = PasswordPolicy::new(None, Some(secret("stored")));
    let passphrase = text_prompt(
        PromptKind::Password,
        "Enter passphrase for key '/home/me/id'",
    );
    assert!(matches!(policy.reply(&passphrase), PromptReply::AskUser));
    assert!(policy.delivered().is_none());
    assert!(matches!(
        policy.reply(&password_prompt()),
        PromptReply::Use(_)
    ));
}

#[test]
fn the_delivered_password_is_what_gio_received_for_the_account() {
    let mut policy = PasswordPolicy::new(Some(secret("typed")), None);
    assert!(policy.delivered().is_none(), "nothing was asked yet");
    assert!(matches!(
        policy.reply(&password_prompt()),
        PromptReply::Use(_)
    ));
    assert_eq!(
        policy.delivered().map(secrecy::ExposeSecret::expose_secret),
        Some("typed")
    );
    // The first one was wrong: what the person types next replaces it.
    policy.typed_answer(&password_prompt(), &secret("fixed"));
    assert_eq!(
        policy.delivered().map(secrecy::ExposeSecret::expose_secret),
        Some("fixed")
    );
}

#[test]
fn a_passphrase_answer_is_never_the_delivered_password() {
    let mut policy = PasswordPolicy::new(None, None);
    let passphrase = text_prompt(PromptKind::Password, "Enter passphrase for key");
    policy.typed_answer(&passphrase, &secret("key-secret"));
    policy.typed_answer(&text_prompt(PromptKind::User, "User"), &secret("bob"));
    assert!(policy.delivered().is_none());
    policy.typed_answer(&password_prompt(), &secret(""));
    assert!(
        policy.delivered().is_none(),
        "an empty answer is no password"
    );
    policy.typed_answer(&password_prompt(), &secret("pw"));
    assert_eq!(
        policy.delivered().map(secrecy::ExposeSecret::expose_secret),
        Some("pw")
    );
}

/// gvfsd-sftp asks for a key passphrase through gio's own `Password` label;
/// only the message above it says it is a passphrase.
#[test]
fn gios_sftp_key_passphrase_prompt_is_not_the_account_password() {
    let prompts = scan(&["Enter passphrase for secure key for \u{201c}h\u{201d}\nPassword: "]);
    let [prompt] = prompts.as_slice() else {
        panic!("one prompt: {prompts:?}");
    };
    assert!(!prompt.is_account_password());
    let mut policy = PasswordPolicy::new(Some(secret("typed")), Some(secret("stored")));
    assert!(matches!(policy.reply(prompt), PromptReply::AskUser));
    policy.typed_answer(prompt, &secret("key-pass"));
    assert!(policy.delivered().is_none());
}

#[test]
fn gios_account_password_prompt_after_a_message_is_recognised() {
    let prompts = scan(&[
        "Enter password for \u{201c}h\u{201d}\nUser [bob]: ",
        "Password: ",
    ]);
    let [user, password] = prompts.as_slice() else {
        panic!("two prompts: {prompts:?}");
    };
    assert!(!user.is_account_password());
    assert!(password.is_account_password());
}

#[test]
fn a_port_after_a_bracketed_ipv6_host_says_where_it_goes() {
    for host in ["[::1]:22", "[fe80::1]:2222"] {
        let error = build_uri(&form(Protocol::Sftp, host)).expect_err("refused");
        assert_eq!(error.field, FormField::Host, "{host}");
        assert_eq!(error.message, "Put the port in the Port field", "{host}");
    }
    assert_eq!(built(&form(Protocol::Sftp, "[::1]")), "sftp://[::1]/");
}

fn user_prompt() -> Prompt {
    text_prompt(PromptKind::User, "User")
}

#[test]
fn a_password_is_for_the_form_user_unless_gio_was_answered_with_another() {
    let target = uri("sftp://bob@h/");
    let mut same = PasswordPolicy::new(Some(secret("pw")), None);
    assert!(matches!(
        same.reply(&password_prompt()),
        PromptReply::Use(_)
    ));
    assert!(same.delivered_for(&target).is_some());

    let mut other = PasswordPolicy::new(None, None);
    other.typed_answer(&user_prompt(), &secret("ann"));
    other.typed_answer(&password_prompt(), &secret("pw"));
    assert!(other.delivered().is_some());
    assert!(
        other.delivered_for(&target).is_none(),
        "ann's password is not bob's"
    );

    let mut same_user = PasswordPolicy::new(None, None);
    same_user.typed_answer(&user_prompt(), &secret("bob"));
    same_user.typed_answer(&password_prompt(), &secret("pw"));
    assert!(same_user.delivered_for(&target).is_some());
}

#[test]
fn a_user_typed_for_a_form_without_one_is_a_different_account() {
    let mut policy = PasswordPolicy::new(None, None);
    policy.typed_answer(&user_prompt(), &secret("ann"));
    policy.typed_answer(&password_prompt(), &secret("pw"));
    assert!(policy.delivered_for(&uri("sftp://h/")).is_none());
    assert!(policy.delivered_for(&uri("sftp://ann@h/")).is_some());
    let mut smb = PasswordPolicy::new(None, None);
    smb.typed_answer(&user_prompt(), &secret("ana"));
    smb.typed_answer(&password_prompt(), &secret("pw"));
    assert!(smb.delivered_for(&uri("smb://HOME;ana@nas/m")).is_some());
}

// --- the Name field and the connection test -----------------------------------

#[test]
fn the_name_is_the_bookmark_label_and_empty_means_none() {
    let mut f = form(Protocol::Sftp, "h");
    assert_eq!(f.bookmark_label(), None);
    f.name = "  Work server  ".to_owned();
    assert_eq!(f.bookmark_label().as_deref(), Some("Work server"));
    f.name = "   ".to_owned();
    assert_eq!(f.bookmark_label(), None);
    for bad in ["a\tb", "a\rb", "a\nb"] {
        f.name = bad.to_owned();
        assert_eq!(f.bookmark_label(), None, "{bad:?}");
    }
}

#[test]
fn the_name_is_never_part_of_the_address() {
    let mut f = form(Protocol::Sftp, "h");
    f.name = "Work".to_owned();
    assert_eq!(built(&f), "sftp://h/");
    assert_eq!(preview(&f), "sftp://h/");
}

#[test]
fn a_saved_server_fills_the_name_with_its_label() {
    let target = uri("sftp://ana@h/srv");
    assert_eq!(
        ServerForm::from_bookmark(&target, Some("Work")).name,
        "Work"
    );
    assert_eq!(ServerForm::from_bookmark(&target, None).name, "");
    assert_eq!(ServerForm::from_uri(&target).name, "");
    let f = ServerForm::from_bookmark(&target, Some("Work"));
    assert_eq!(build_uri(&f), Ok(target));
}

#[test]
fn a_test_mount_is_unmounted_by_gio_with_the_mount_path() {
    let scratch = Scratch::new("test-unmount");
    let root = scratch.path("gvfs");
    std::fs::create_dir_all(root.join("sftp:host=example.com,user=bob")).expect("mount dir");
    let dir = scratch.0.display();
    let gio = scratch.gio(&format!("printf '%s\\n' \"$@\" > '{dir}/argv'"));
    let result = super::unmount_mounted(&gio, &root, &uri("sftp://bob@example.com/srv/app"));
    assert_eq!(result, Ok(true));
    assert_eq!(
        scratch.read("argv"),
        format!(
            "mount\n-u\n{}/sftp:host=example.com,user=bob\n",
            root.display()
        ),
        "the mount, not the folder inside it"
    );
}

#[test]
fn a_failed_unmount_reports_gios_message() {
    let scratch = Scratch::new("test-unmount-fail");
    let root = scratch.path("gvfs");
    std::fs::create_dir_all(root.join("sftp:host=h")).expect("mount dir");
    let gio = scratch.gio("echo 'gio: busy' >&2; exit 1");
    assert_eq!(
        super::unmount_mounted(&gio, &root, &uri("sftp://h/")),
        Err("gio: busy".to_owned())
    );
}

#[test]
fn a_failed_connect_keeps_the_typed_password_even_if_gio_never_asked() {
    let target = uri("sftp://bob@h/");
    let policy = PasswordPolicy::new(Some(secret("typed")), Some(secret("stored")));
    assert_eq!(
        policy
            .unverified_for(&target)
            .map(secrecy::ExposeSecret::expose_secret),
        Some("typed")
    );
    assert!(policy.delivered().is_none(), "but it is not a verified one");
    let none = PasswordPolicy::new(None, Some(secret("stored")));
    assert!(
        none.unverified_for(&target).is_none(),
        "the stored one is already saved"
    );
}

#[test]
fn a_failed_connect_prefers_what_gio_received_and_never_a_passphrase_or_another_user() {
    let target = uri("sftp://bob@h/");
    let mut policy = PasswordPolicy::new(Some(secret("typed")), None);
    assert!(matches!(
        policy.reply(&password_prompt()),
        PromptReply::Use(_)
    ));
    policy.typed_answer(&password_prompt(), &secret("retyped"));
    assert_eq!(
        policy
            .unverified_for(&target)
            .map(secrecy::ExposeSecret::expose_secret),
        Some("retyped")
    );
    let key = Prompt::Text {
        kind: PromptKind::Password,
        label: "Password".to_owned(),
        default: None,
        message: vec!["Enter passphrase for secure key for h".to_owned()],
    };
    let mut keyed = PasswordPolicy::new(None, None);
    keyed.typed_answer(&key, &secret("key-secret"));
    assert!(keyed.unverified_for(&target).is_none());
    let mut other = PasswordPolicy::new(Some(secret("typed")), None);
    other.typed_answer(&user_prompt(), &secret("ann"));
    assert!(other.unverified_for(&target).is_none(), "ann's, not bob's");
}

#[test]
fn a_name_with_uri_metacharacters_never_reaches_the_address() {
    let mut f = form(Protocol::Sftp, "h");
    f.name = "a b#c?d@e/f:g%".to_owned();
    assert_eq!(built(&f), "sftp://h/");
    assert_eq!(f.bookmark_label().as_deref(), Some("a b#c?d@e/f:g%"));
}
