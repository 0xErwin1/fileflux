//! Connect to Server and the network bookmarks, on the UI side.
//!
//! "Connect to Server…" (the sidebar's Network section and the empty-space
//! menu) takes a server address and mounts it with `gio mount` (see
//! [`fileflux::core::network`]); gio's questions (user, domain, password, an
//! unknown host key) come back as dialogs of this window, and the answers go
//! to gio's standard input. Once mounted, the gvfs folder opens. A network
//! bookmark of the GTK bookmarks file does the same from its sidebar row.
//!
//! The password: it lives in the dialog's masked field until Enter or
//! Continue, moves from there to gio (a [`Secret`], zeroed when dropped) and
//! the field is emptied at once. It is never logged, shown in a notice or put
//! in argv or the environment. Only one attempt runs at a time.
//!
//! Saved passwords live in the OS keyring (see
//! [`fileflux::core::password_store`]), only for a server saved as a network
//! bookmark. Every keyring call, the probe included, runs on a background
//! thread, never on the UI thread. A saved or typed password answers gio's
//! first Password prompt of an attempt, once ([`PasswordPolicy`]); when gio
//! asks again, the person is asked. Only after the mount succeeds and
//! Remember password was chosen are the server and the password saved.
//!
//! Unlocking an encrypted volume ("Unlock and mount" on a Locked device) is
//! the same attempt with another goal: `gio mount -d <device>` asks for the
//! passphrase through the same masked dialog (the same [`Secret`], redaction
//! and cancel). The passphrase is never kept: no keyring, no cache. On
//! success a fresh `lsblk` listing names the unlocked volume's mount point
//! and the tab opens it; on a wrong passphrase the volume stays Locked and
//! the person can try again.

use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bolt::controls::{Dropdown, DropdownItem, DropdownSelectionChanged, InputEvent, InputState};
use fileflux::core::Location;
use fileflux::core::bookmarks::{self, NetworkBookmark};
use fileflux::core::devices::{
    UnlockTarget, devices, is_unlocked, list_blocks, unlock_target, wait_for_unlocked_mount,
};
use fileflux::core::network::{
    Answer, FormError, FormField, MountEvent, MountOutcome, MountSession, PasswordPolicy, Prompt,
    PromptReply, Protocol, Secret, ServerForm, ServerUri, build_uri, mount_target, mounted_name,
    spawn_mount, spawn_unlock, unmount_mounted, wait_for_mount,
};
use fileflux::core::password_store::{
    Action, EditInput, NoopSecretStore, PasswordOp, SecretStore, apply_edit, apply_to_keyring,
    create_secret_store, edit_plan, failure_notice, forget_password, server_secret_key,
    stored_password,
};
use fileflux::core::places::{Volume, gvfs_root_from_env};
use gpui::{AppContext as _, Context, Entity, Pixels, Point, Window};
use secrecy::{ExposeSecret as _, SecretString};

use super::actions::MenuOn;
use super::connect_form::{Pick, RecentServer, keyring_note, pick_for, placeholders, recent_rows};
use super::devices::MISSING_GIO_UNLOCK;
use super::menu_tree::Shown;
use super::ops::{
    DialogAction, DialogKind, DialogState, MenuCommand, MenuItemSpec, MenuRow, Severity,
};
use super::view::Explorer;

/// What a disabled entry says when `gio` is not installed.
pub(crate) const MISSING_GIO: &str = "Install gio (glib) to connect to servers";

/// How many servers the quick picks of the dialog remember.
const RECENT_MAX: usize = 5;
/// How long the gvfs directory is waited for after gio mounted: the FUSE
/// directory can trail gio's exit by a moment.
const LOOKUP_ATTEMPTS: u32 = 20;
const LOOKUP_DELAY: Duration = Duration::from_millis(250);

/// The open "Connect to Server…" form: its fields, the choices, the last
/// refusal and the servers on the left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConnectDialog {
    /// The protocol dropdown.
    pub(crate) menu: Entity<Dropdown>,
    /// The Name: the label of the saved server.
    pub(crate) name: Entity<InputState>,
    /// The saved server this form edits, when it came from "Edit…".
    pub(crate) editing: Option<Box<NetworkBookmark>>,
    /// The password "Edit…" read from the keyring.
    pub(crate) loaded: Option<LoadedPassword>,
    pub(crate) host: Entity<InputState>,
    pub(crate) port: Entity<InputState>,
    pub(crate) share: Entity<InputState>,
    pub(crate) path: Entity<InputState>,
    pub(crate) domain: Entity<InputState>,
    pub(crate) user: Entity<InputState>,
    /// Masked (until revealed); never part of [`ServerForm`].
    pub(crate) password: Entity<InputState>,
    pub(crate) protocol: Protocol,
    /// "Connect as guest" or "Anonymous".
    pub(crate) anonymous: bool,
    pub(crate) remember: bool,
    /// The person ticked or unticked Remember password themselves.
    pub(crate) remember_touched: bool,
    /// The saved server whose keyring entry was looked up for the form.
    pub(crate) looked_up: Option<Box<ServerUri>>,
    /// The saved server the lookup ticked Remember password for.
    pub(crate) auto_ticked: Option<Box<ServerUri>>,
    pub(crate) reveal: bool,
    /// Why the form was refused, under its field.
    pub(crate) error: Option<FormError>,
    /// The saved servers and this session's, to click.
    pub(crate) recent: Vec<RecentServer>,
}

/// A checkbox of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConnectFlag {
    Anonymous,
    Remember,
}

impl ConnectDialog {
    fn inputs(&self) -> [&Entity<InputState>; 8] {
        [
            &self.name,
            &self.host,
            &self.port,
            &self.share,
            &self.path,
            &self.domain,
            &self.user,
            &self.password,
        ]
    }

    fn owns(&self, input: &Entity<InputState>) -> bool {
        self.inputs().into_iter().any(|own| own == input)
    }

    /// The fields as typed (the password is not one of them).
    pub(crate) fn form(&self, cx: &gpui::App) -> ServerForm {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        ServerForm {
            name: text(&self.name),
            protocol: self.protocol,
            host: text(&self.host),
            port: text(&self.port),
            share: text(&self.share),
            path: text(&self.path),
            domain: text(&self.domain),
            user: text(&self.user),
            anonymous: self.anonymous,
        }
    }
}

/// The open prompt of a running `gio mount`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PromptDialog {
    pub(crate) prompt: Prompt,
    /// The field for a text prompt; a question answers through its buttons.
    pub(crate) input: Option<Entity<InputState>>,
}

/// What an attempt is for.
#[derive(Debug)]
enum Goal {
    /// Mount a server address.
    Connect(ServerUri),
    /// Mount it only to see that it works: nothing is saved or opened.
    Test(ServerUri),
    /// Unlock an encrypted volume of the device listing.
    Unlock(UnlockTarget),
}

/// What Remember password asks for once a connect succeeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Remember {
    /// Not asked (a click on a saved server, an unlock): nothing is saved or
    /// removed.
    Unchanged,
    /// Save the server as a bookmark and the password in the keyring.
    Yes,
    /// Forget the saved password of this server, when there is one.
    No,
}

/// What follows a successful mount.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SavePlan {
    pub(crate) add_bookmark: bool,
    pub(crate) set_password: bool,
    pub(crate) forget_password: bool,
}

/// Whether a bookmark of `bookmarks` is for the account `uri` names: the
/// accounts that share one keyring entry.
fn account_saved(bookmarks: &[NetworkBookmark], uri: &ServerUri) -> bool {
    let key = server_secret_key(uri);
    bookmarks
        .iter()
        .any(|bookmark| server_secret_key(&bookmark.uri) == key)
}

/// Whether removing the bookmark `removed` forgets its account's password:
/// only when no other bookmark of `bookmarks` still uses that account. The
/// removed bookmark itself is left out here, whether or not `bookmarks` still
/// lists it.
fn forgets_on_removal(bookmarks: &[NetworkBookmark], removed: &ServerUri) -> bool {
    let others: Vec<NetworkBookmark> = bookmarks
        .iter()
        .filter(|bookmark| bookmark.uri != *removed)
        .cloned()
        .collect();
    !account_saved(&others, removed)
}

/// What to save after `uri` mounted, given the bookmarks as they are.
pub(crate) fn save_plan(
    remember: Remember,
    bookmarks: &[NetworkBookmark],
    uri: &ServerUri,
    has_password: bool,
) -> SavePlan {
    let (yes, no) = (remember == Remember::Yes, remember == Remember::No);
    SavePlan {
        add_bookmark: yes && !bookmarks.iter().any(|bookmark| bookmark.uri.same_as(uri)),
        set_password: yes && has_password,
        forget_password: no && account_saved(bookmarks, uri),
    }
}

/// What Remember password means for a connect from the form. A server is
/// only forgotten by an explicit untick: a box that was never touched (it
/// starts unticked unless a saved password was found) changes nothing.
pub(crate) fn remember_choice(
    has_account: bool,
    keyring_usable: bool,
    ticked: bool,
    touched: bool,
) -> Remember {
    match (has_account, ticked && keyring_usable, touched && !ticked) {
        (false, ..) => Remember::Unchanged,
        (true, true, _) => Remember::Yes,
        (true, false, true) => Remember::No,
        (true, false, false) => Remember::Unchanged,
    }
}

/// The notice after a connect with Remember password ticked, when the saved
/// server is not what the person might expect. Never holds a password.
pub(crate) fn save_notice(
    label: &str,
    remember: Remember,
    plan: &SavePlan,
    typed_given: bool,
    delivery: Delivery,
    already_mounted: bool,
) -> Option<String> {
    if remember != Remember::Yes {
        return None;
    }
    if already_mounted {
        // The mounted server was not asked for a password: nothing to store.
        return (plan.add_bookmark || typed_given)
            .then(|| format!("Already connected: {label} was saved without its password."));
    }
    match delivery {
        Delivery::Delivered => None,
        Delivery::OtherUser => Some(format!(
            "Saved {label}. You signed in as a different user than the one in the form, \
             so the password was not stored."
        )),
        Delivery::NotAsked => typed_given.then(|| {
            format!("Saved {label}. The server did not ask for a password, so none was stored.")
        }),
    }
}

/// What gio did with the password of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// gio asked for the account's password and received one: it is kept.
    Delivered,
    /// gio never asked for it (a key login, cached authentication).
    NotAsked,
    /// gio's User prompt was answered with another user than the form's, so
    /// the password belongs to another account and is not kept under this one.
    OtherUser,
}

impl Delivery {
    fn of(saving: &Saving) -> Self {
        if saving.delivered.is_some() {
            Self::Delivered
        } else if saving.other_user {
            Self::OtherUser
        } else {
            Self::NotAsked
        }
    }
}

/// What the form's Remember password box does after the form changed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RememberStep {
    /// Untick the box: the lookup ticked it for another server.
    pub(crate) untick: bool,
    /// Read the keyring for the server the form describes now.
    pub(crate) lookup: bool,
}

/// Decides what a change of the form does to Remember password. `remember`
/// ticked and never `touched` means the lookup ticked it, for `auto_for`; the
/// box follows the server of the form (never saving anything for another one
/// unasked) and every newly matching saved server is looked up, `looked_up`
/// being the last one that was.
pub(crate) fn remember_step(
    remember: bool,
    touched: bool,
    auto_for: Option<&ServerUri>,
    looked_up: Option<&ServerUri>,
    now: Option<&ServerUri>,
    saved: bool,
) -> RememberStep {
    let none = RememberStep {
        untick: false,
        lookup: false,
    };
    if touched {
        return none;
    }
    let same = |known: Option<&ServerUri>| matches!((known, now), (Some(known), Some(now)) if known.same_as(now));
    if remember && same(auto_for) {
        return none;
    }
    RememberStep {
        untick: remember,
        lookup: saved && now.is_some() && !same(looked_up),
    }
}

/// Whether a connect reads the keyring before mounting: a saved server and
/// no password typed.
pub(crate) fn needs_lookup(typed: bool, bookmarks: &[NetworkBookmark], uri: &ServerUri) -> bool {
    !typed && bookmarks.iter().any(|bookmark| bookmark.uri.same_as(uri))
}

/// Why a connect starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// Connect and open the folder.
    Connect,
    /// "Test connection": mount, report, unmount; nothing saved or opened.
    Test,
}

/// What the dialog's connection test shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TestStatus {
    Running,
    Works(String),
    /// gio's own message, with every password redacted.
    Failed(String),
}

/// What a finished test does: its status line, and whether the mount it made
/// is undone.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TestFinish {
    pub(crate) status: Option<TestStatus>,
    pub(crate) unmount: bool,
}

/// Decides what a test attempt's end does. A server that was mounted before
/// the test is left mounted; one the test mounted is unmounted again.
pub(crate) fn test_finish(outcome: &MountOutcome, mounted_before: bool, label: &str) -> TestFinish {
    match outcome {
        MountOutcome::Mounted | MountOutcome::AlreadyMounted => TestFinish {
            status: Some(TestStatus::Works(format!("Connection to {label} works"))),
            // gio saying "already mounted" means the test did not mount it.
            unmount: !mounted_before && *outcome == MountOutcome::Mounted,
        },
        MountOutcome::Failed(message) => TestFinish {
            status: Some(TestStatus::Failed(message.clone())),
            unmount: false,
        },
        MountOutcome::Cancelled => TestFinish {
            status: None,
            unmount: false,
        },
    }
}

/// What a failed connect saves: the server (when it is not saved yet), and
/// with Remember password the password as typed, even though no connection
/// verified it. Unticking still forgets a saved account's password.
pub(crate) fn failure_plan(
    remember: Remember,
    bookmarks: &[NetworkBookmark],
    uri: &ServerUri,
    has_password: bool,
) -> SavePlan {
    SavePlan {
        add_bookmark: !bookmarks.iter().any(|bookmark| bookmark.uri.same_as(uri)),
        ..save_plan(remember, bookmarks, uri, has_password)
    }
}

/// The notice for a connect that failed but was saved.
pub(crate) fn failed_connect_notice(label: &str, message: &str) -> String {
    let message = message.trim().trim_end_matches('.');
    format!(
        "Could not connect to {label}: {message}. The server was saved; use Edit\u{2026} to change it."
    )
}

/// The password the edit dialog loaded from the keyring; equal only to
/// itself, so the dialog state stays comparable without comparing secrets.
#[derive(Clone, Debug)]
pub(crate) struct LoadedPassword(pub(crate) Arc<SecretString>);

impl PartialEq for LoadedPassword {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for LoadedPassword {}

/// The form of "Rename…" on a saved server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenameServerDialog {
    pub(crate) uri: ServerUri,
    pub(crate) input: Entity<InputState>,
}

/// What a finished connect saves or forgets.
struct Saving {
    /// What the attempt called the server: the Name, the bookmark's label or
    /// host and path; what a notice names.
    label: String,
    /// The Name of the form: the bookmark's label.
    name: Option<String>,
    /// gio's message when the connect failed.
    failed: Option<String>,
    uri: ServerUri,
    remember: Remember,
    /// The password gio received for the account, if it asked for one.
    delivered: Option<SecretString>,
    /// gio was answered with another user than the form's.
    other_user: bool,
    typed_given: bool,
    already_mounted: bool,
}

/// What the finished attempt saves, from what gio actually asked and received.
fn saving_of(attempt: &Attempt, uri: &ServerUri, already_mounted: bool) -> Saving {
    let delivered = attempt.policy.delivered_for(uri).cloned();
    let other_user = delivered.is_none() && attempt.policy.delivered().is_some();
    Saving {
        label: attempt.label.clone(),
        name: attempt.name.clone(),
        failed: None,
        uri: uri.clone(),
        remember: attempt.remember,
        delivered,
        other_user,
        typed_given: attempt.typed_given,
        already_mounted,
    }
}

/// What a failed attempt saves: the typed password, as typed, only when
/// Remember password is ticked.
fn saving_failed(attempt: &Attempt, uri: &ServerUri, message: &str) -> Saving {
    let delivered = (attempt.remember == Remember::Yes)
        .then(|| attempt.policy.unverified_for(uri).cloned())
        .flatten();
    Saving {
        label: attempt.label.clone(),
        name: attempt.name.clone(),
        failed: Some(message.to_owned()),
        uri: uri.clone(),
        remember: attempt.remember,
        delivered,
        other_user: false,
        typed_given: attempt.typed_given,
        already_mounted: false,
    }
}

/// The label to give an already saved server when a connect carried a Name
/// that differs from the one it has.
pub(crate) fn relabel_for(
    bookmarks: &[NetworkBookmark],
    uri: &ServerUri,
    name: Option<&str>,
) -> Option<String> {
    let name = name?;
    let saved = bookmarks
        .iter()
        .find(|bookmark| bookmark.uri.same_as(uri))?;
    (saved.title.as_deref() != Some(name)).then(|| name.to_owned())
}

/// Runs the writes of an edit: the bookmark line first, and the keyring only
/// when that write did not fail, so a failed write moves no password.
pub(crate) fn edit_job<K>(
    write: impl FnOnce() -> Option<std::io::Result<bool>>,
    keyring: impl FnOnce() -> Option<K>,
) -> (Option<std::io::Result<bool>>, Option<K>) {
    let written = write();
    if matches!(written, Some(Err(_))) {
        return (written, None);
    }
    (written, keyring())
}

/// Answers `prompt` from the typed or stored password when the policy says
/// so; whether it did.
fn auto_answer(attempt: &mut Attempt, prompt: &Prompt) -> bool {
    let PromptReply::Use(password) = attempt.policy.reply(prompt) else {
        return false;
    };
    attempt
        .session
        .control
        .answer(Answer::Line(Secret::from_secret(&password)));
    true
}

/// The one probe of the window's keyring, shared by everything that needs
/// the store while it runs.
#[derive(Default)]
pub(crate) struct ProbeSlot {
    store: Mutex<Option<Arc<dyn SecretStore>>>,
    ready: Condvar,
}

/// The longest a background job waits for the probe; the probe itself is
/// bound to 5 s, so this only covers a probe that died.
const PROBE_WAIT: Duration = Duration::from_secs(30);

impl ProbeSlot {
    fn fill(&self, store: Arc<dyn SecretStore>) {
        *self.store.lock().unwrap_or_else(PoisonError::into_inner) = Some(store);
        self.ready.notify_all();
    }

    /// The probed store. Blocks: background threads only.
    fn wait(&self) -> Arc<dyn SecretStore> {
        self.wait_for(PROBE_WAIT)
    }

    fn wait_for(&self, limit: Duration) -> Arc<dyn SecretStore> {
        let guard = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let (guard, _) = self
            .ready
            .wait_timeout_while(guard, limit, |store| store.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        guard.clone().unwrap_or_else(|| Arc::new(NoopSecretStore))
    }
}

/// What a background job uses to reach the window's keyring.
#[derive(Clone)]
pub(crate) enum StoreHandle {
    Ready(Arc<dyn SecretStore>),
    Probing(Arc<ProbeSlot>),
}

impl StoreHandle {
    /// The store, waiting for the probe when it still runs. Blocks:
    /// background threads only.
    fn wait(&self) -> Arc<dyn SecretStore> {
        match self {
            Self::Ready(store) => Arc::clone(store),
            Self::Probing(slot) => slot.wait(),
        }
    }
}

/// The keyring of the window: probed once, off the UI thread.
#[derive(Default)]
pub(crate) enum Keyring {
    #[default]
    Unprobed,
    Probing(Arc<ProbeSlot>),
    Ready(Arc<dyn SecretStore>),
}

impl std::fmt::Debug for Keyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unprobed => "Keyring::Unprobed",
            Self::Probing(_) => "Keyring::Probing",
            Self::Ready(_) => "Keyring::Ready",
        })
    }
}

impl Keyring {
    /// Whether the keyring keeps passwords; `None` until it was probed.
    pub(crate) fn available(&self) -> Option<bool> {
        match self {
            Self::Ready(store) => Some(store.is_available()),
            _ => None,
        }
    }

    fn store(&self) -> Option<Arc<dyn SecretStore>> {
        match self {
            Self::Ready(store) => Some(Arc::clone(store)),
            _ => None,
        }
    }
}

/// What the form said, as far as it is a valid address.
struct FormRead {
    uri: ServerUri,
    name: Option<String>,
    typed: Option<SecretString>,
    /// The form shows Remember password (not for a guest).
    remember_shown: bool,
}

/// A connect to start: the server, how it opens and what the form said
/// about the password.
pub(crate) struct ConnectRequest {
    pub(crate) uri: ServerUri,
    pub(crate) title: Option<String>,
    pub(crate) shown: Shown,
    /// The password typed in the form, if any.
    pub(crate) typed: Option<SecretString>,
    pub(crate) remember: Remember,
    /// The Name of the form: the label when the server is saved.
    pub(crate) name: Option<String>,
    pub(crate) purpose: Purpose,
}

/// The attempt in progress: its goal, its label and the running gio.
#[derive(Debug)]
struct Attempt {
    goal: Goal,
    label: String,
    /// Which prompt gets a password without asking.
    policy: PasswordPolicy,
    remember: Remember,
    /// The label the bookmark gets when the attempt saves the server.
    name: Option<String>,
    /// A password was typed in the form (it may never be asked for).
    typed_given: bool,
    /// Where the mounted folder opens once the attempt succeeds: a new
    /// background tab when the command came from a Shift+right-click menu.
    shown: Shown,
    session: MountSession,
}

impl Attempt {
    /// The device row the attempt shows "Unlocking…" on, if it unlocks.
    fn working_key(&self) -> &Path {
        match &self.goal {
            Goal::Unlock(target) => target.path(),
            Goal::Connect(_) | Goal::Test(_) => Path::new(""),
        }
    }
}

impl Drop for Attempt {
    /// Closing the window or dropping the attempt never leaves gio waiting
    /// for an answer nobody can give.
    fn drop(&mut self) {
        self.session.control.cancel();
    }
}

/// Network state of the window.
#[derive(Debug, Default)]
pub(crate) struct NetworkHub {
    /// The network entries of the GTK bookmarks file.
    pub(crate) bookmarks: Vec<NetworkBookmark>,
    /// The servers of this session, newest first (addresses, never
    /// passwords); not saved.
    pub(crate) recent: Vec<String>,
    pub(crate) keyring: Keyring,
    attempt: Option<Attempt>,
    /// A connect waiting for the saved password to be read: its id and label.
    pending: Option<(u64, String)>,
    next_pending: u64,
    /// What the dialog's connection test shows.
    pub(crate) test: Option<TestStatus>,
    /// The server a test is unmounting again: nothing connects meanwhile.
    unmounting: Option<String>,
    /// The Connect dialog set aside while gio's question is shown during a
    /// test; it comes back when the question is answered.
    test_stash: Option<ConnectDialog>,
}

impl NetworkHub {
    /// A connect starts waiting for the keyring; its id.
    fn begin_pending(&mut self, label: String) -> u64 {
        self.next_pending += 1;
        self.pending = Some((self.next_pending, label));
        self.next_pending
    }

    /// The keyring answered for connect `id`: whether it is still wanted.
    fn finish_pending(&mut self, id: u64) -> bool {
        let wanted = self.pending.as_ref().map(|(pending, _)| *pending) == Some(id);
        if wanted {
            self.pending = None;
        }
        wanted
    }

    /// Cancels the connect waiting for the keyring; its label.
    fn cancel_pending(&mut self) -> Option<String> {
        self.pending.take().map(|(_, label)| label)
    }
}

impl NetworkHub {
    /// The label of the server being connected to.
    pub(crate) fn connecting(&self) -> Option<&str> {
        self.attempt
            .as_ref()
            .map(|attempt| attempt.label.as_str())
            .or(self.pending.as_ref().map(|(_, label)| label.as_str()))
    }

    /// Whether a connect, a test or the unmount a test started is running.
    pub(crate) fn busy(&self) -> bool {
        self.connecting().is_some() || self.unmounting.is_some()
    }

    /// A test started unmounting what it mounted.
    pub(crate) fn begin_unmount(&mut self, label: String) {
        self.unmounting = Some(label);
    }

    /// The unmount of a test ended.
    pub(crate) fn finish_unmount(&mut self) {
        self.unmounting = None;
    }

    /// Whether the attempt in progress unlocks an encrypted volume.
    pub(crate) fn unlocking(&self) -> bool {
        self.attempt
            .as_ref()
            .is_some_and(|attempt| matches!(attempt.goal, Goal::Unlock(_)))
    }

    /// What the sidebar's cancel row says: "Connecting to X…" or
    /// "Unlocking X…".
    pub(crate) fn status(&self) -> Option<String> {
        let Some(attempt) = self.attempt.as_ref() else {
            let (_, label) = self.pending.as_ref()?;
            return Some(format!("Connecting to {label}\u{2026}"));
        };
        Some(match attempt.goal {
            Goal::Connect(_) => format!("Connecting to {}\u{2026}", attempt.label),
            Goal::Test(_) => format!("Testing {}\u{2026}", attempt.label),
            Goal::Unlock(_) => format!("Unlocking {}\u{2026}", attempt.label),
        })
    }
}

/// Puts `uri` first in `list`, once, keeping at most [`RECENT_MAX`].
pub(crate) fn remember(list: &mut Vec<String>, uri: &ServerUri) {
    let text = uri.to_string();
    list.retain(|known| *known != text);
    list.insert(0, text);
    list.truncate(RECENT_MAX);
}

/// The folder of `uri`'s mount among the mounted `volumes` (the gvfs ones
/// the sidebar already lists), when it is mounted.
pub(crate) fn mounted_path(
    volumes: &[Volume],
    gvfs_root: Option<&Path>,
    uri: &ServerUri,
) -> Option<PathBuf> {
    let root = gvfs_root?;
    // Only real gvfs mounts: a disk labelled like one is not a server.
    let volumes: Vec<&Volume> = volumes
        .iter()
        .filter(|volume| volume.kind.is_gvfs() && volume.path.parent() == Some(root))
        .collect();
    let names: Vec<String> = volumes
        .iter()
        .filter_map(|volume| volume.path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect();
    let name = mounted_name(uri, &names)?;
    Some(mount_target(root, &name, uri))
}

/// The menu of a network bookmark row.
pub(crate) fn bookmark_menu_rows(gio: bool) -> Vec<MenuRow> {
    vec![
        MenuRow::Item(MenuItemSpec {
            enabled: gio,
            ..MenuItemSpec::new(MenuCommand::ConnectBookmark, "Connect")
        }),
        MenuRow::Item(MenuItemSpec::new(MenuCommand::EditBookmark, "Edit\u{2026}")),
        MenuRow::Item(MenuItemSpec::new(
            MenuCommand::RenameBookmark,
            "Rename\u{2026}",
        )),
        MenuRow::Separator,
        MenuRow::Item(MenuItemSpec::new(
            MenuCommand::RemoveBookmark,
            "Remove bookmark",
        )),
    ]
}

/// The "Connect to Server…" rows of the empty-space menu.
pub(crate) fn add_connect_row(rows: &mut Vec<MenuRow>, gio: bool) {
    if !rows.is_empty() {
        rows.push(MenuRow::Separator);
    }
    rows.push(MenuRow::Item(MenuItemSpec {
        enabled: gio,
        ..MenuItemSpec::new(
            MenuCommand::ConnectToServer,
            if gio {
                "Connect to Server\u{2026}"
            } else {
                "Connect to Server\u{2026} (needs gio)"
            },
        )
    }));
}

impl Explorer {
    fn gio(&self) -> Option<PathBuf> {
        self.devices.gio.clone()
    }

    /// A one-line input whose Enter confirms the open dialog of `live`.
    fn network_input(
        &mut self,
        live: fn(&DialogAction, &Entity<InputState>) -> bool,
        setup: impl FnOnce(&mut InputState, &mut Window, &mut Context<InputState>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            setup(&mut input, window, cx);
            input
        });
        cx.subscribe_in(
            &input,
            window,
            move |this, input, event: &InputEvent, window, cx| {
                let current = this
                    .dialogs
                    .current()
                    .is_some_and(|dialog| live(&dialog.action, input));
                if current && matches!(event, InputEvent::PressEnter { .. }) {
                    this.confirm_dialog(window, cx);
                } else if current && matches!(event, InputEvent::Change) {
                    // The address preview follows what is typed, and a form
                    // that matches a saved server looks for its password.
                    this.connect_form_changed(window, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        input
    }

    /// One field of the form: Enter anywhere connects.
    fn connect_input(
        &mut self,
        placeholder: String,
        masked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        self.network_input(
            |action, input| matches!(action, DialogAction::Connect(state) if state.owns(input)),
            move |input, window, cx| {
                input.set_placeholder(placeholder, window, cx);
                if masked {
                    input.set_masked(true, window, cx);
                }
            },
            window,
            cx,
        )
    }

    /// "Connect to Server…": the form, with the saved servers beside it.
    pub(crate) fn connect_to_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.gio().is_none() {
            return self.say(Severity::Info, MISSING_GIO, window, cx);
        }
        if let Some(label) = self.network.connecting() {
            let text = format!("Already connecting to {label}");
            return self.say(Severity::Info, text, window, cx);
        }
        self.open_connect_form(None, window, cx);
    }

    /// The form of "Edit…" on a saved server: filled with the bookmark and,
    /// once read off the UI thread, its password from the keyring.
    pub(crate) fn edit_network_bookmark(
        &mut self,
        bookmark: NetworkBookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_connect_form(Some(bookmark.clone()), window, cx);
        let handle = self.store_handle(window, cx);
        let old = bookmark.uri;
        let lookup = cx.background_executor().spawn({
            let old = old.clone();
            async move { stored_password(handle.wait().as_ref(), &old) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = lookup.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                let Some(dialog) = this.current_connect() else {
                    return;
                };
                if dialog.editing.as_ref().map(|edited| &edited.uri) != Some(&old) {
                    return;
                }
                match found {
                    Ok(Some(password)) => {
                        let text = password.expose_secret().to_owned();
                        dialog
                            .password
                            .update(cx, |input, cx| input.set_value(text, window, cx));
                        this.update_connect(|state| {
                            state.loaded = Some(LoadedPassword(Arc::new(password)));
                            state.remember = true;
                        });
                        cx.notify();
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let text = format!("Could not read the saved password: {error}");
                        this.say(Severity::Warning, text, window, cx);
                    }
                }
            }) {
                log::debug!("the explorer closed before the saved password was read: {closed}");
            }
        })
        .detach();
    }

    /// Opens the form; `editing` is the saved server it edits.
    fn open_connect_form(
        &mut self,
        editing: Option<NetworkBookmark>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.probe_keyring(window, cx);
        self.network.test = None;
        self.network.test_stash = None;
        let protocol = Protocol::default();
        let hints = placeholders(protocol);
        let name = self.connect_input(hints.name.to_owned(), false, window, cx);
        let host = self.connect_input(hints.host.to_owned(), false, window, cx);
        let port = self.connect_input(hints.port, false, window, cx);
        let share = self.connect_input(hints.share.to_owned(), false, window, cx);
        let path = self.connect_input(hints.folder.to_owned(), false, window, cx);
        let domain = self.connect_input(hints.domain.to_owned(), false, window, cx);
        let user = self.connect_input(hints.user.to_owned(), false, window, cx);
        let password = self.connect_input(String::new(), true, window, cx);
        let items = Protocol::ALL
            .iter()
            .map(|protocol| DropdownItem::with_value(protocol.label(), protocol.scheme().as_str()))
            .collect();
        let menu = cx.new(|_cx| {
            Dropdown::new("explorer-connect-protocol")
                .items(items)
                .selected_index(Some(0))
                .aria_label("Protocol")
        });
        cx.subscribe_in(
            &menu,
            window,
            |this, _menu, event: &DropdownSelectionChanged, window, cx| {
                this.set_connect_protocol(event.index, window, cx);
            },
        )
        .detach();
        let form = editing
            .as_ref()
            .map(|bookmark| ServerForm::from_bookmark(&bookmark.uri, bookmark.title.as_deref()));
        let dialog = ConnectDialog {
            menu,
            name: name.clone(),
            editing: editing.map(Box::new),
            loaded: None,
            host: host.clone(),
            port,
            share,
            path,
            domain,
            user,
            password,
            protocol,
            anonymous: false,
            remember: false,
            remember_touched: false,
            looked_up: None,
            auto_ticked: None,
            reveal: false,
            error: None,
            recent: recent_rows(&self.network.bookmarks, &self.network.recent),
        };
        self.offer_dialog(
            DialogState::new(
                DialogKind::Connect,
                &[],
                DialogAction::Connect(Box::new(dialog.clone())),
            ),
            window,
            cx,
        );
        if let Some(form) = form {
            self.fill_connect(&dialog, &form, window, cx);
        }
        cx.defer_in(window, move |_this, window, cx| {
            let first = if dialog.editing.is_some() { name } else { host };
            first.update(cx, |input, cx| input.focus(window, cx));
        });
    }

    fn current_connect(&self) -> Option<ConnectDialog> {
        match self.dialogs.current().map(|dialog| &dialog.action) {
            Some(DialogAction::Connect(dialog)) => Some((**dialog).clone()),
            _ => None,
        }
    }

    fn update_connect(&mut self, change: impl FnOnce(&mut ConnectDialog)) {
        if let Some(DialogState {
            action: DialogAction::Connect(state),
            ..
        }) = self.dialogs.current_mut()
        {
            change(state);
        }
    }

    /// The protocol dropdown picked row `index`: the fields follow it.
    pub(crate) fn set_connect_protocol(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(dialog), Some(protocol)) =
            (self.current_connect(), Protocol::ALL.get(index).copied())
        else {
            return;
        };
        self.update_connect(|state| {
            state.protocol = protocol;
            state.error = None;
            state.anonymous &= protocol.anonymous_label().is_some();
        });
        let hints = placeholders(protocol);
        for (input, hint) in [
            (&dialog.host, hints.host.to_owned()),
            (&dialog.port, hints.port),
            (&dialog.path, hints.folder.to_owned()),
        ] {
            input.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
        cx.notify();
    }

    /// A checkbox of the form.
    pub(crate) fn set_connect_flag(
        &mut self,
        flag: ConnectFlag,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        self.update_connect(|state| match flag {
            ConnectFlag::Anonymous => state.anonymous = value,
            ConnectFlag::Remember => {
                state.remember = value;
                state.remember_touched = true;
            }
        });
        cx.notify();
    }

    /// Show or hide the typed password.
    pub(crate) fn toggle_connect_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.current_connect() else {
            return;
        };
        let reveal = !dialog.reveal;
        self.update_connect(|state| state.reveal = reveal);
        dialog
            .password
            .update(cx, |input, cx| input.set_masked(!reveal, window, cx));
        cx.notify();
    }

    /// Puts `form` in the fields (the password is emptied).
    fn fill_connect(
        &mut self,
        dialog: &ConnectDialog,
        form: &ServerForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = Protocol::ALL
            .iter()
            .position(|protocol| *protocol == form.protocol)
            .unwrap_or_default();
        self.update_connect(|state| {
            state.protocol = form.protocol;
            state.anonymous = form.anonymous;
            state.error = None;
        });
        dialog
            .menu
            .update(cx, |menu, cx| menu.set_selected_index(Some(index), cx));
        let hints = placeholders(form.protocol);
        let values = [
            (&dialog.name, &form.name, hints.name.to_owned()),
            (&dialog.host, &form.host, hints.host.to_owned()),
            (&dialog.port, &form.port, hints.port),
            (&dialog.share, &form.share, hints.share.to_owned()),
            (&dialog.path, &form.path, hints.folder.to_owned()),
            (&dialog.domain, &form.domain, hints.domain.to_owned()),
            (&dialog.user, &form.user, hints.user.to_owned()),
            (&dialog.password, &String::new(), String::new()),
        ];
        for (input, value, hint) in values {
            let value = value.clone();
            input.update(cx, |input, cx| {
                input.set_value(value, window, cx);
                input.set_placeholder(hint, window, cx);
            });
        }
        dialog.host.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// A click on a server of the list: a saved one connects (its saved
    /// password answers gio), one of this session fills the form.
    pub(crate) fn pick_recent_server(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.current_connect() else {
            return;
        };
        let Some(server) = dialog.recent.get(index).cloned() else {
            return;
        };
        if pick_for(&server) == Pick::Connect {
            self.dialogs.close();
            self.dialog_closed(window, cx);
            return self.connect_to(&server.uri, server.title.as_deref(), window, cx);
        }
        self.fill_connect(&dialog, &ServerForm::from_uri(&server.uri), window, cx);
    }

    /// The form as a valid address, or the reason it is not (shown under its
    /// field, which gets the focus). The password field is not emptied.
    fn read_connect_form(
        &mut self,
        dialog: &ConnectDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<FormRead> {
        let form = dialog.form(cx);
        let uri = match build_uri(&form) {
            Ok(uri) => uri,
            Err(error) => {
                let field = match error.field {
                    FormField::Host => &dialog.host,
                    FormField::Port => &dialog.port,
                    FormField::Share => &dialog.share,
                    FormField::User => &dialog.user,
                    FormField::Domain => &dialog.domain,
                };
                field.update(cx, |input, cx| input.focus(window, cx));
                self.update_connect(|state| state.error = Some(error));
                cx.notify();
                return None;
            }
        };
        let layout = crate::explorer::connect_form::layout(form.protocol, form.anonymous);
        let typed = layout
            .password
            .then(|| dialog.password.read(cx).value().to_string())
            .filter(|text| !text.is_empty())
            .map(SecretString::from);
        Some(FormRead {
            uri,
            name: form.bookmark_label(),
            typed,
            remember_shown: layout.remember,
        })
    }

    /// Connect (or Enter): a form that cannot become an address stays open
    /// with the reason under its field; a good one closes and connects. The
    /// typed password moves into the attempt and the field is emptied. On an
    /// edited server this is "Save".
    pub(crate) fn confirm_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.network.busy() {
            return;
        }
        let Some(dialog) = self.current_connect() else {
            return;
        };
        if dialog.editing.is_some() {
            return self.confirm_edit(false, window, cx);
        }
        let Some(read) = self.read_connect_form(&dialog, window, cx) else {
            return;
        };
        dialog
            .password
            .update(cx, |input, cx| input.set_value("", window, cx));
        let (enabled, _) = keyring_note(self.network.keyring.available());
        let remember = remember_choice(
            read.remember_shown,
            enabled,
            dialog.remember,
            dialog.remember_touched,
        );
        self.dialogs.close();
        self.dialog_closed(window, cx);
        let request = ConnectRequest {
            uri: read.uri,
            title: read.name.clone(),
            shown: Shown::Here,
            typed: read.typed,
            remember,
            name: read.name,
            purpose: Purpose::Connect,
        };
        self.connect_request(request, window, cx);
    }

    /// "Test connection": mounts the form's server like Connect, shows the
    /// result in the dialog and unmounts again when the test mounted it.
    /// Nothing is saved and no folder opens.
    pub(crate) fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.network.busy() {
            return;
        }
        let Some(dialog) = self.current_connect() else {
            return;
        };
        let Some(read) = self.read_connect_form(&dialog, window, cx) else {
            return;
        };
        self.update_connect(|state| state.error = None);
        self.network.test = Some(TestStatus::Running);
        let request = ConnectRequest {
            uri: read.uri,
            title: read.name,
            shown: Shown::Here,
            typed: read.typed,
            remember: Remember::Unchanged,
            name: None,
            purpose: Purpose::Test,
        };
        self.connect_request(request, window, cx);
        cx.notify();
    }

    /// "Save" of an edited server (and "Connect" there, which saves first):
    /// replaces the bookmark line in place and moves the password when the
    /// account changed. An edit that changes nothing writes nothing.
    pub(crate) fn confirm_edit(
        &mut self,
        connect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.network.busy() {
            return;
        }
        let Some(dialog) = self.current_connect() else {
            return;
        };
        let Some(old) = dialog.editing.clone() else {
            return;
        };
        let Some(read) = self.read_connect_form(&dialog, window, cx) else {
            return;
        };
        let (enabled, _) = keyring_note(self.network.keyring.available());
        let remember = dialog.remember && enabled && read.remember_shown;
        let touched = dialog.remember_touched;
        let typed_changed = match (&read.typed, &dialog.loaded) {
            (Some(typed), Some(loaded)) => typed.expose_secret() != loaded.0.expose_secret(),
            (Some(_), None) => true,
            (None, _) => false,
        };
        let others: Vec<ServerUri> = self
            .network
            .bookmarks
            .iter()
            .filter(|bookmark| !bookmark.uri.same_as(&old.uri))
            .map(|bookmark| bookmark.uri.clone())
            .collect();
        let plan = edit_plan(&EditInput {
            old: &old.uri,
            new: &read.uri,
            others: &others,
            remember,
            touched: dialog.remember_touched,
            typed: read.typed.is_some(),
            typed_changed,
        });
        dialog
            .password
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.dialogs.close();
        self.dialog_closed(window, cx);
        for bookmark in &mut self.network.bookmarks {
            if bookmark.uri.same_as(&old.uri) {
                bookmark.uri = read.uri.clone();
                bookmark.title = read.name.clone();
            }
        }
        cx.notify();
        let file = self.bookmarks.path().map(Path::to_path_buf);
        let handle = (plan.password != PasswordOp::Keep || plan.delete_old)
            .then(|| self.store_handle(window, cx));
        let job = cx.background_executor().spawn({
            let (old, new, name) = (old.uri.clone(), read.uri.clone(), read.name.clone());
            let typed = read.typed.clone();
            async move {
                edit_job(
                    || {
                        file.as_deref().map(|file| {
                            bookmarks::replace_network(file, &old, &new, name.as_deref())
                        })
                    },
                    || {
                        handle.map(|handle| {
                            let store = handle.wait();
                            let input = EditInput {
                                old: &old,
                                new: &new,
                                others: &others,
                                remember,
                                touched,
                                typed: typed.is_some(),
                                typed_changed,
                            };
                            apply_edit(store.as_ref(), &input, &plan, typed.as_ref())
                        })
                    },
                )
            }
        });
        // Connect waits for the writes, so its keyring lookup never reads an
        // entry that is mid-move.
        let request = connect.then(|| ConnectRequest {
            uri: read.uri,
            title: read.name,
            shown: Shown::Here,
            typed: read.typed,
            remember: Remember::Unchanged,
            name: None,
            purpose: Purpose::Connect,
        });
        cx.spawn_in(window, async move |this, cx| {
            let (written, keyring) = job.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                if let Some(Err(error)) = written {
                    log::warn!("the GTK bookmarks were not written: {error}");
                    let text = format!("Could not save the server ({error})");
                    this.say(Severity::Error, text, window, cx);
                }
                if let Some(Err((action, error))) = keyring {
                    let text = failure_notice(action, &error);
                    this.say(Severity::Error, text, window, cx);
                }
                this.attach_bookmark_watch();
                this.reload_favorites(cx);
                if let Some(request) = request {
                    this.connect_request(request, window, cx);
                }
            }) {
                log::debug!("the explorer closed before the server was saved: {closed}");
            }
        })
        .detach();
    }

    /// Opens `uri`: its folder when it is mounted already, else mounts it
    /// (answering gio's questions in dialogs) and opens it. `title` is the
    /// bookmark's label, when it came from one.
    pub(crate) fn connect_to(
        &mut self,
        uri: &ServerUri,
        title: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connect_to_in(uri, title, Shown::Here, window, cx);
    }

    /// [`Self::connect_to`] that opens the server's folder where `shown`
    /// says (a new background tab under Shift+right-click).
    pub(crate) fn connect_to_in(
        &mut self,
        uri: &ServerUri,
        title: Option<&str>,
        shown: Shown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let request = ConnectRequest {
            uri: uri.clone(),
            title: title.map(str::to_owned),
            shown,
            typed: None,
            remember: Remember::Unchanged,
            name: None,
            purpose: Purpose::Connect,
        };
        self.connect_request(request, window, cx);
    }

    /// Starts a connect. A saved server's password is read from the keyring
    /// first, off the UI thread; the mount starts when it is read.
    pub(crate) fn connect_request(
        &mut self,
        request: ConnectRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let testing = request.purpose == Purpose::Test;
        if self.gio().is_none() {
            self.network.test = None;
            return self.say(Severity::Info, MISSING_GIO, window, cx);
        }
        if let Some(label) = self.network.connecting().map(str::to_owned) {
            self.network.test = None;
            let text = format!("Already connecting to {label}");
            return self.say(Severity::Info, text, window, cx);
        }
        if self.network.busy() {
            self.network.test = None;
            return self.say(
                Severity::Info,
                "Still unmounting the connection test",
                window,
                cx,
            );
        }
        let uri = request.uri.clone();
        if !testing {
            remember(&mut self.network.recent, &uri);
        }
        if let Some(path) = self
            .places
            .as_ref()
            .and_then(|places| mounted_path(&places.volumes, gvfs_root_from_env().as_deref(), &uri))
        {
            if testing {
                // Mounted before the test: it works, and stays mounted.
                let label = uri.label(request.title.as_deref());
                let done = test_finish(&MountOutcome::Mounted, true, &label);
                self.network.test = done.status;
                cx.notify();
                return;
            }
            // Already mounted: nothing was asked, so no password is stored,
            // but Remember password still saves the server or forgets it.
            let typed_given = request.typed.is_some();
            let saving = Saving {
                label: uri.label(request.title.as_deref()),
                name: request.name.clone(),
                failed: None,
                uri,
                remember: request.remember,
                delivered: None,
                other_user: false,
                typed_given,
                already_mounted: true,
            };
            self.save_server(saving, window, cx);
            self.show_location(Location::Directory(path), request.shown, window, cx);
            return;
        }
        if !needs_lookup(request.typed.is_some(), &self.network.bookmarks, &uri) {
            return self.start_connect(request, None, window, cx);
        }
        // A saved server: its password is read before the mount starts.
        let label = uri.label(request.title.as_deref());
        let id = self.network.begin_pending(label.clone());
        self.say(
            Severity::Info,
            format!("Connecting to {label}\u{2026}"),
            window,
            cx,
        );
        cx.notify();
        let handle = self.store_handle(window, cx);
        let lookup = cx.background_executor().spawn(async move {
            let store = handle.wait();
            stored_password(store.as_ref(), &uri)
        });
        cx.spawn_in(window, async move |this, cx| {
            let stored = lookup.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                if !this.network.finish_pending(id) {
                    return;
                }
                let stored = match stored {
                    Ok(stored) => stored,
                    Err(error) => {
                        let text = format!("Connecting without the saved password: {error}");
                        this.say(Severity::Warning, text, window, cx);
                        None
                    }
                };
                this.start_connect(request, stored, window, cx);
            }) {
                log::debug!("the explorer closed before the saved password was read: {closed}");
            }
        })
        .detach();
    }

    /// Starts `gio mount` for the request; `stored` is the saved password.
    fn start_connect(
        &mut self,
        request: ConnectRequest,
        stored: Option<SecretString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gio) = self.gio() else {
            return self.say(Severity::Info, MISSING_GIO, window, cx);
        };
        let ConnectRequest {
            uri,
            title,
            shown,
            typed,
            remember,
            name,
            purpose,
        } = request;
        let label = uri.label(title.as_deref());
        match spawn_mount(&gio, &uri) {
            Ok(session) => {
                self.network.attempt = Some(Attempt {
                    goal: match purpose {
                        Purpose::Connect => Goal::Connect(uri),
                        Purpose::Test => Goal::Test(uri),
                    },
                    name,
                    label: label.clone(),
                    typed_given: typed.is_some(),
                    policy: PasswordPolicy::new(typed, stored),
                    remember,
                    shown,
                    session,
                });
                self.say(
                    Severity::Info,
                    format!("Connecting to {label}\u{2026}"),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(error) => {
                if purpose == Purpose::Test {
                    self.network.test =
                        Some(TestStatus::Failed(format!("Could not start gio: {error}")));
                }
                self.say(
                    Severity::Error,
                    format!("Could not start gio to connect to {label}: {error}"),
                    window,
                    cx,
                );
            }
        }
    }

    /// The form changed: Remember password follows the server of the form
    /// ([`remember_step`]). A saved server whose password is in the keyring
    /// ticks it (read off the UI thread, once per newly matching server), so
    /// retyping a saved server does not forget it; editing into another
    /// server unticks what the lookup ticked.
    fn connect_form_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.current_connect() else {
            return;
        };
        if dialog.editing.is_some() {
            // An edit decides Remember password from the bookmark's keyring
            // entry, read when it opened.
            return;
        }
        let now = build_uri(&dialog.form(cx)).ok();
        let saved = now.as_ref().is_some_and(|uri| {
            self.network
                .bookmarks
                .iter()
                .any(|bookmark| bookmark.uri.same_as(uri))
        });
        let step = remember_step(
            dialog.remember,
            dialog.remember_touched,
            dialog.auto_ticked.as_deref(),
            dialog.looked_up.as_deref(),
            now.as_ref(),
            saved,
        );
        if step.untick {
            self.update_connect(|state| {
                state.remember = false;
                state.auto_ticked = None;
            });
            cx.notify();
        }
        let (Some(uri), true) = (now, step.lookup) else {
            return;
        };
        let Some(store) = self
            .network
            .keyring
            .store()
            .filter(|store| store.is_available())
        else {
            return;
        };
        let asked = uri.clone();
        self.update_connect(|state| state.looked_up = Some(Box::new(asked)));
        let lookup = cx
            .background_executor()
            .spawn(async move { stored_password(store.as_ref(), &uri).map(|found| (uri, found)) });
        cx.spawn_in(window, async move |this, cx| {
            let found = lookup.await;
            if let Err(closed) = this.update_in(cx, |this, _window, cx| {
                let Ok((uri, Some(_))) = found else {
                    return;
                };
                let Some(dialog) = this.current_connect() else {
                    return;
                };
                let still = build_uri(&dialog.form(cx)).is_ok_and(|now| now.same_as(&uri));
                if still && !dialog.remember_touched {
                    this.update_connect(|state| {
                        state.remember = true;
                        state.auto_ticked = Some(Box::new(uri));
                    });
                    cx.notify();
                }
            }) {
                log::debug!("the explorer closed before the keyring was read: {closed}");
            }
        })
        .detach();
    }

    /// Probes the keyring once, off the UI thread (the probe can take 5 s).
    pub(crate) fn probe_keyring(&mut self, window: &Window, cx: &mut Context<Self>) {
        drop(self.store_handle(window, cx));
    }

    /// The window's one keyring store, for a background job: the probed
    /// store, or the probe still running (the job waits for it on its own
    /// thread, never the UI thread). The first call starts the probe, so a
    /// store is never probed twice.
    fn store_handle(&mut self, window: &Window, cx: &mut Context<Self>) -> StoreHandle {
        match &self.network.keyring {
            Keyring::Ready(store) => return StoreHandle::Ready(Arc::clone(store)),
            Keyring::Probing(slot) => return StoreHandle::Probing(Arc::clone(slot)),
            Keyring::Unprobed => {}
        }
        let slot = Arc::new(ProbeSlot::default());
        self.network.keyring = Keyring::Probing(Arc::clone(&slot));
        let filling = Arc::clone(&slot);
        let probe = cx.background_executor().spawn(async move {
            let store = Arc::<dyn SecretStore>::from(create_secret_store());
            filling.fill(Arc::clone(&store));
            store
        });
        cx.spawn_in(window, async move |this, cx| {
            let store = probe.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                this.network.keyring = Keyring::Ready(store);
                this.connect_form_changed(window, cx);
                cx.notify();
            }) {
                log::debug!("the explorer closed before the keyring was probed: {closed}");
            }
        })
        .detach();
        StoreHandle::Probing(slot)
    }

    /// After a successful mount: saves the server and its password, or
    /// forgets the password, as `remember` says. Off the UI thread; a failure
    /// is a notice, never holding the password.
    fn save_server(&mut self, saving: Saving, window: &mut Window, cx: &mut Context<Self>) {
        let delivery = Delivery::of(&saving);
        let Saving {
            label,
            name,
            failed,
            uri,
            remember,
            delivered: password,
            typed_given,
            already_mounted,
            ..
        } = saving;
        let has_password = password.is_some();
        let plan = if failed.is_some() {
            failure_plan(remember, &self.network.bookmarks, &uri, has_password)
        } else {
            save_plan(remember, &self.network.bookmarks, &uri, has_password)
        };
        let notice = match &failed {
            Some(message) => Some((Severity::Error, failed_connect_notice(&label, message))),
            None => save_notice(
                &uri.label(None),
                remember,
                &plan,
                typed_given,
                delivery,
                already_mounted,
            )
            .map(|text| (Severity::Info, text)),
        };
        if let Some((severity, text)) = notice {
            self.say(severity, text, window, cx);
        }
        let relabel = relabel_for(&self.network.bookmarks, &uri, name.as_deref());
        if !(plan.add_bookmark || plan.set_password || plan.forget_password || relabel.is_some()) {
            return;
        }
        let file = self.bookmarks.path().map(Path::to_path_buf);
        let handle =
            (plan.set_password || plan.forget_password).then(|| self.store_handle(window, cx));
        let job = cx.background_executor().spawn(async move {
            let added = match (&file, plan.add_bookmark, &relabel) {
                (Some(file), true, _) => Some(bookmarks::add_network(file, &uri, name.as_deref())),
                (Some(file), false, Some(label)) => {
                    Some(bookmarks::rename_network(file, &uri, label))
                }
                _ => None,
            };
            let keyring = handle.map(|handle| {
                let store = handle.wait();
                let set = password.as_ref().filter(|_| plan.set_password);
                apply_to_keyring(store.as_ref(), &uri, set, plan.forget_password)
            });
            (added, keyring)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (added, keyring) = job.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                if let Some(Err(error)) = added {
                    log::warn!("the GTK bookmarks were not written: {error}");
                    let text = format!("Could not save the server as a bookmark ({error})");
                    this.say(Severity::Error, text, window, cx);
                }
                if let Some(Err((action, error))) = keyring {
                    let text = failure_notice(action, &error);
                    this.say(Severity::Error, text, window, cx);
                }
                this.attach_bookmark_watch();
                this.reload_favorites(cx);
            }) {
                log::debug!("the explorer closed before the server was saved: {closed}");
            }
        })
        .detach();
    }

    /// Takes what the running attempt reported since the last tick.
    pub(crate) fn pump_network(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        loop {
            let Some(attempt) = self.network.attempt.as_ref() else {
                return;
            };
            match attempt.session.events.try_recv() {
                Ok(MountEvent::Prompt(prompt)) => self.on_mount_prompt(prompt, window, cx),
                Ok(MountEvent::Done(outcome)) => return self.finish_mount(outcome, window, cx),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    let lost = MountOutcome::Failed("gio stopped unexpectedly".to_owned());
                    return self.finish_mount(lost, window, cx);
                }
            }
        }
    }

    /// A prompt of gio: the first Password prompt of an attempt is answered
    /// with the typed or saved password; everything else, and a password
    /// asked again, goes to the person.
    fn on_mount_prompt(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(attempt) = self.network.attempt.as_mut()
            && auto_answer(attempt, &prompt)
        {
            return;
        }
        self.open_mount_prompt(prompt, window, cx);
    }

    /// During a connection test gio's question must show over the form: the
    /// form is set aside (its fields keep their values) and comes back when
    /// the question is gone.
    fn stash_connect_dialog(&mut self) {
        let testing = matches!(
            self.network.attempt.as_ref().map(|attempt| &attempt.goal),
            Some(Goal::Test(_))
        );
        let open = matches!(
            self.dialogs.current().map(|dialog| &dialog.action),
            Some(DialogAction::Connect(_))
        );
        if testing
            && open
            && let Some(DialogState {
                action: DialogAction::Connect(dialog),
                ..
            }) = self.dialogs.close()
        {
            self.network.test_stash = Some(*dialog);
        }
    }

    /// Puts the form back after gio's question during a test.
    fn restore_connect_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.network.test_stash.take() {
            self.offer_dialog(
                DialogState::new(
                    DialogKind::Connect,
                    &[],
                    DialogAction::Connect(Box::new(dialog)),
                ),
                window,
                cx,
            );
        }
    }

    /// Shows gio's question; the answer is sent when it is given.
    fn open_mount_prompt(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        self.stash_connect_dialog();
        let Some(host) = self.network.connecting().map(str::to_owned) else {
            return;
        };
        let (label, message, secret, question) = match &prompt {
            Prompt::Text {
                label,
                message,
                kind,
                ..
            } => (
                label.clone(),
                message.clone(),
                *kind == fileflux::core::network::PromptKind::Password,
                false,
            ),
            Prompt::Question { message, .. } => {
                ("Question".to_owned(), message.clone(), false, true)
            }
        };
        let input = (!question).then(|| {
            let default = match &prompt {
                Prompt::Text { default, .. } => default.clone().unwrap_or_default(),
                Prompt::Question { .. } => String::new(),
            };
            let placeholder = label.clone();
            self.network_input(
                |action, input| {
                    matches!(action, DialogAction::MountPrompt(state)
                        if state.input.as_ref() == Some(input))
                },
                move |input, window, cx| {
                    if secret {
                        // A password is masked while typed.
                        input.set_masked(true, window, cx);
                    }
                    input.set_placeholder(placeholder, window, cx);
                    input.set_value(default, window, cx);
                },
                window,
                cx,
            )
        });
        let field = input.clone();
        let unlock = self.network.unlocking();
        let kind = DialogKind::MountPrompt {
            host,
            unlock,
            label,
            secret,
            question,
        };
        self.offer_dialog(
            DialogState::new(
                kind,
                &message,
                DialogAction::MountPrompt(PromptDialog { prompt, input }),
            ),
            window,
            cx,
        );
        if let Some(field) = field {
            cx.defer_in(window, move |_this, window, cx| {
                field.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
            });
        }
    }

    /// The open prompt's text answer (Enter or Continue): the field's text
    /// goes to gio and the field is emptied.
    pub(crate) fn confirm_mount_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(DialogAction::MountPrompt(dialog)) =
            self.dialogs.current().map(|dialog| dialog.action.clone())
        else {
            return;
        };
        // A question is answered by its own buttons.
        let Some(input) = dialog.input else {
            return;
        };
        let text = input.read(cx).value().to_string();
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.dialogs.close();
        self.dialog_closed(window, cx);
        if let Some(attempt) = self.network.attempt.as_mut() {
            // What the person gave gio for the account is what Remember
            // password keeps; a key passphrase never is.
            if attempt.remember == Remember::Yes {
                let answer = SecretString::from(text.clone());
                attempt.policy.typed_answer(&dialog.prompt, &answer);
            }
            attempt
                .session
                .control
                .answer(Answer::Line(Secret::from_string(text)));
        }
        self.restore_connect_dialog(window, cx);
    }

    /// A button of a question: the choice goes to gio.
    pub(crate) fn answer_mount_choice(
        &mut self,
        number: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(
            self.dialogs.current().map(|dialog| &dialog.action),
            Some(DialogAction::MountPrompt(_))
        ) {
            return;
        }
        self.dialogs.close();
        self.dialog_closed(window, cx);
        if let Some(attempt) = &self.network.attempt {
            attempt.session.control.answer(Answer::Choice(number));
        }
        self.restore_connect_dialog(window, cx);
    }

    /// Cancel on a prompt, or the sidebar's "Connecting…" row: kills gio.
    /// `dialog` is the prompt that was closed, when the cancel came from it:
    /// its field is emptied.
    pub(crate) fn cancel_mount(
        &mut self,
        dialog: Option<PromptDialog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(input) = dialog.and_then(|dialog| dialog.input) {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let Some(attempt) = self.network.attempt.take() else {
            // A connect still reading the saved password: forget it.
            if let Some(label) = self.network.cancel_pending() {
                self.network.test = None;
                self.say(
                    Severity::Info,
                    format!("Cancelled connecting to {label}"),
                    window,
                    cx,
                );
                cx.notify();
            }
            return;
        };
        attempt.session.control.cancel();
        self.devices.working.remove(attempt.working_key());
        if self.dialogs.discard_mount_prompts(Instant::now()) {
            self.dialog_closed(window, cx);
        }
        if matches!(attempt.goal, Goal::Test(_)) {
            self.network.test = None;
        }
        self.restore_connect_dialog(window, cx);
        let verb = match attempt.goal {
            Goal::Connect(_) => "connecting to",
            Goal::Test(_) => "testing",
            Goal::Unlock(_) => "unlocking",
        };
        self.say(
            Severity::Info,
            format!("Cancelled {verb} {}", attempt.label),
            window,
            cx,
        );
        cx.notify();
    }

    /// gio ended: report the failure, or open the mounted folder.
    fn finish_mount(&mut self, outcome: MountOutcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(attempt) = self.network.attempt.take() else {
            return;
        };
        if self.dialogs.discard_mount_prompts(Instant::now()) {
            self.dialog_closed(window, cx);
        }
        self.devices.working.remove(attempt.working_key());
        cx.notify();
        let Attempt {
            goal, label, shown, ..
        } = &attempt;
        let shown = *shown;
        // A mount that was there already is a mount all the same, except to
        // a test, which must not unmount what it did not make.
        let outcome = match (outcome, goal) {
            (MountOutcome::AlreadyMounted, Goal::Connect(_) | Goal::Unlock(_)) => {
                MountOutcome::Mounted
            }
            (outcome, _) => outcome,
        };
        match (outcome, goal) {
            (outcome, Goal::Test(uri)) => {
                let done = test_finish(&outcome, false, label);
                self.network.test = done.status;
                if done.unmount {
                    self.unmount_tested(uri, window, cx);
                }
            }
            // Turned into Mounted above for everything but a test.
            (MountOutcome::Cancelled | MountOutcome::AlreadyMounted, _) => {}
            (MountOutcome::Failed(message), Goal::Connect(uri)) => {
                // The server is saved all the same, to be edited.
                let saving = saving_failed(&attempt, uri, &message);
                self.save_server(saving, window, cx);
            }
            (MountOutcome::Failed(message), Goal::Unlock(target)) => {
                self.unlock_failed(target, label, message, window, cx);
            }
            (MountOutcome::Mounted, Goal::Connect(uri)) => {
                self.save_server(saving_of(&attempt, uri, false), window, cx);
                self.open_mounted(uri, label, shown, window, cx);
            }
            (MountOutcome::Mounted, Goal::Unlock(target)) => {
                self.open_unlocked(target, label, shown, window, cx);
            }
        }
        self.restore_connect_dialog(window, cx);
    }

    /// A test mounted the server only to see that it works: unmounts it
    /// again, off the UI thread, through `gio mount -u`.
    fn unmount_tested(&mut self, uri: &ServerUri, window: &Window, cx: &mut Context<Self>) {
        let (Some(gio), Some(root)) = (self.gio(), gvfs_root_from_env()) else {
            return;
        };
        let uri = uri.clone();
        self.network.begin_unmount(uri.label(None));
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { unmount_mounted(&gio, &root, &uri) });
        cx.spawn_in(window, async move |this, cx| {
            let done = job.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                this.network.finish_unmount();
                cx.notify();
                if let Err(message) = done {
                    let text = format!("The connection works, but unmounting it failed: {message}");
                    this.say(Severity::Warning, text, window, cx);
                }
            }) {
                log::debug!("the explorer closed before the test was unmounted: {closed}");
            }
        })
        .detach();
    }

    /// "Rename…" of a saved server: asks for the name the sidebar shows.
    pub(crate) fn rename_network_bookmark(
        &mut self,
        bookmark: NetworkBookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hint = bookmark.uri.label(None);
        let input = self.network_input(
            |action, input| matches!(action, DialogAction::RenameServer(state) if state.input == *input),
            move |input, window, cx| input.set_placeholder(hint, window, cx),
            window,
            cx,
        );
        let current = bookmark.title.clone().unwrap_or_default();
        input.update(cx, |input, cx| input.set_value(current, window, cx));
        let field = input.clone();
        self.offer_dialog(
            DialogState::new(
                DialogKind::RenameServer,
                &[],
                DialogAction::RenameServer(RenameServerDialog {
                    uri: bookmark.uri,
                    input,
                }),
            ),
            window,
            cx,
        );
        cx.defer_in(window, move |_this, window, cx| {
            field.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        });
    }

    /// Confirming "Rename…": writes the label on the server's bookmark line.
    /// An empty name clears it. The keyring entry is not touched: the label is
    /// not part of its key.
    pub(crate) fn confirm_rename_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(DialogAction::RenameServer(dialog)) =
            self.dialogs.current().map(|dialog| dialog.action.clone())
        else {
            return;
        };
        let typed = dialog.input.read(cx).value().trim().to_owned();
        self.dialogs.close();
        self.dialog_closed(window, cx);
        let uri = dialog.uri;
        for bookmark in &mut self.network.bookmarks {
            if bookmark.uri.same_as(&uri) {
                bookmark.title = (!typed.is_empty()).then(|| typed.clone());
            }
        }
        cx.notify();
        let Some(file) = self.bookmarks.path().map(Path::to_path_buf) else {
            return;
        };
        let write = cx
            .background_executor()
            .spawn(async move { bookmarks::rename_network(&file, &uri, &typed) });
        cx.spawn_in(window, async move |this, cx| {
            let written = write.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                if let Err(error) = written {
                    log::warn!("the GTK bookmarks were not written: {error}");
                    let text = format!("Could not rename the server ({error})");
                    this.say(Severity::Error, text, window, cx);
                }
                this.attach_bookmark_watch();
                this.reload_favorites(cx);
            }) {
                log::debug!("the explorer closed before the server was renamed: {closed}");
            }
        })
        .detach();
    }

    /// The form's Connect button on an edited server: saves, then connects.
    pub(crate) fn connect_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_edit(true, window, cx);
    }

    /// Cancel or Escape on the form: stops a running test too.
    pub(crate) fn cancel_connect_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let testing = self.network.test == Some(TestStatus::Running);
        self.network.test_stash = None;
        if testing {
            self.cancel_mount(None, window, cx);
        }
        self.network.test = None;
        cx.notify();
    }

    /// "Unlock and mount": validates `path` against the device listing,
    /// starts `gio mount -d` and answers its passphrase prompt in the masked
    /// dialog.
    pub(crate) fn unlock_device(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unlock_device_in(path, Shown::Here, window, cx);
    }

    /// [`Self::unlock_device`] that opens the unlocked volume where `shown`
    /// says (a new background tab under Shift+right-click).
    pub(crate) fn unlock_device_in(
        &mut self,
        path: PathBuf,
        shown: Shown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(gio) = self.gio() else {
            return self.say(Severity::Info, MISSING_GIO_UNLOCK, window, cx);
        };
        if let Some(label) = self.network.connecting() {
            let text = format!("Already working on {label}");
            return self.say(Severity::Info, text, window, cx);
        }
        let target = match unlock_target(&self.devices.nodes, &path) {
            Ok(target) => target,
            Err(error) => return self.say(Severity::Info, error.to_string(), window, cx),
        };
        if let Some(text) = self
            .devices
            .find(target.path())
            .and_then(|device| self.devices.refusal_for(device))
        {
            return self.say(Severity::Info, text, window, cx);
        }
        let label = target.label().to_owned();
        match spawn_unlock(&gio, &target) {
            Ok(session) => {
                self.devices
                    .working
                    .insert(target.path().to_path_buf(), "Unlocking\u{2026}");
                self.network.attempt = Some(Attempt {
                    goal: Goal::Unlock(target),
                    label: label.clone(),
                    name: None,
                    // A passphrase is never kept: no policy, no saving.
                    policy: PasswordPolicy::default(),
                    remember: Remember::Unchanged,
                    typed_given: false,
                    shown,
                    session,
                });
                self.say(
                    Severity::Info,
                    format!("Unlocking {label}\u{2026}"),
                    window,
                    cx,
                );
                cx.notify();
            }
            Err(error) => self.say(
                Severity::Error,
                format!("Could not start gio to unlock {label}: {error}"),
                window,
                cx,
            ),
        }
    }

    /// gio failed on an unlock. It unlocks and then mounts, so the container
    /// may be open already: a fresh listing, read off the UI thread, tells.
    /// An open container shows its mapper as an unmounted device to mount.
    fn unlock_failed(
        &mut self,
        target: &UnlockTarget,
        label: &str,
        message: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.devices.last_poll = None;
        let (container, label) = (target.path().to_path_buf(), label.to_owned());
        let Some(lsblk) = self.devices.lsblk.clone() else {
            let text = unlock_failure_notice(&label, &message, false);
            return self.say(Severity::Error, text, window, cx);
        };
        let listing = cx
            .background_executor()
            .spawn(async move { list_blocks(&lsblk) });
        cx.spawn_in(window, async move |this, cx| {
            let nodes = listing.await.ok();
            let open = nodes
                .as_deref()
                .is_some_and(|nodes| is_unlocked(nodes, &container));
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                if let Some(nodes) = nodes {
                    this.devices.list = devices(&nodes);
                    this.devices.nodes = nodes;
                }
                this.devices.last_poll = None;
                let text = unlock_failure_notice(&label, &message, open);
                this.say(Severity::Error, text, window, cx);
                cx.notify();
            }) {
                log::debug!("the explorer closed before an unlock failure was shown: {closed}");
            }
        })
        .detach();
    }

    /// Reads fresh listings off the UI thread until the unlocked volume's
    /// mount point shows, then opens it.
    fn open_unlocked(
        &mut self,
        target: &UnlockTarget,
        label: &str,
        shown: Shown,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.devices.last_poll = None;
        let Some(lsblk) = self.devices.lsblk.clone() else {
            self.tab_mut()
                .state
                .set_notice(format!("Unlocked {label}, but lsblk is missing"));
            return;
        };
        let (container, label) = (target.path().to_path_buf(), label.to_owned());
        let lookup = cx.background_executor().spawn(async move {
            wait_for_unlocked_mount(
                || list_blocks(&lsblk),
                &container,
                LOOKUP_ATTEMPTS,
                LOOKUP_DELAY,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = lookup.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| match found {
                Some((nodes, mount)) => {
                    this.devices.list = devices(&nodes);
                    this.devices.nodes = nodes;
                    this.devices.last_poll = None;
                    this.show_location(Location::Directory(mount), shown, window, cx);
                    cx.notify();
                }
                None => this.say(
                    Severity::Warning,
                    format!("Unlocked {label}, but its folder did not appear"),
                    window,
                    cx,
                ),
            }) {
                log::debug!("the explorer closed before the volume was opened: {closed}");
            }
        })
        .detach();
    }

    /// Looks for the gvfs folder of a mounted address off the UI thread and
    /// opens it.
    fn open_mounted(
        &mut self,
        uri: &ServerUri,
        label: &str,
        shown: Shown,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = gvfs_root_from_env() else {
            self.tab_mut().state.set_notice(format!(
                "Connected to {label}, but the gvfs folder is unknown"
            ));
            return;
        };
        let (uri, label) = (uri.clone(), label.to_owned());
        let lookup = cx
            .background_executor()
            .spawn(async move { wait_for_mount(&root, &uri, LOOKUP_ATTEMPTS, LOOKUP_DELAY) });
        cx.spawn_in(window, async move |this, cx| {
            let found = lookup.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| match found {
                Some(path) => {
                    this.show_location(Location::Directory(path), shown, window, cx);
                }
                None => this.say(
                    Severity::Warning,
                    format!("Connected to {label}, but its folder did not appear"),
                    window,
                    cx,
                ),
            }) {
                log::debug!("the explorer closed before the mount was opened: {closed}");
            }
        })
        .detach();
    }

    /// Opens the menu of a network bookmark row.
    pub(crate) fn open_network_menu(
        &mut self,
        position: Point<Pixels>,
        row: String,
        bookmark: NetworkBookmark,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_rename(window, cx);
        let name = bookmark.display_name();
        let rows = bookmark_menu_rows(self.gio().is_some());
        self.show_menu(
            position,
            rows,
            (MenuOn::Network { row, bookmark }, Some(name)),
            window,
            cx,
        );
    }

    /// Removes the bookmark from the GTK bookmarks file off the UI thread;
    /// the file watcher (and the reload that follows) updates the sidebar.
    pub(crate) fn remove_network_bookmark(
        &mut self,
        uri: ServerUri,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The saved password goes with the last bookmark of its account.
        let forget = forgets_on_removal(&self.network.bookmarks, &uri);
        self.network.bookmarks.retain(|known| known.uri != uri);
        cx.notify();
        let Some(file) = self.bookmarks.path().map(std::path::Path::to_path_buf) else {
            return;
        };
        let handle = forget.then(|| self.store_handle(window, cx));
        let write = cx.background_executor().spawn(async move {
            let written = bookmarks::remove_network(&file, &uri);
            let forgotten = handle.filter(|_| written.is_ok()).map(|handle| {
                let store = handle.wait();
                forget_password(store.as_ref(), &uri)
            });
            (written, forgotten)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (written, forgotten) = write.await;
            if let Err(closed) = this.update_in(cx, |this, window, cx| {
                if let Some(Err(error)) = forgotten {
                    let text = failure_notice(Action::Forget, &error);
                    this.say(Severity::Error, text, window, cx);
                }
                if let Err(error) = written {
                    log::warn!("the GTK bookmarks were not written: {error}");
                    this.say(
                        Severity::Error,
                        format!("Could not remove the bookmark ({error})"),
                        window,
                        cx,
                    );
                }
                this.attach_bookmark_watch();
                this.reload_favorites(cx);
            }) {
                log::debug!("the explorer closed before the bookmark was removed: {closed}");
            }
        })
        .detach();
    }
}

/// The toast for a failed `gio mount -d`: when the container was unlocked
/// anyway (`open`), only the mount failed.
fn unlock_failure_notice(label: &str, message: &str, open: bool) -> String {
    if open {
        format!("Unlocked {label}, but could not mount it: {message}")
    } else {
        format!("Could not unlock {label}: {message}")
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;

    use std::time::Duration;

    use fileflux::core::network::PasswordPolicy;
    use fileflux::core::places::VolumeKind;

    use super::*;

    fn uri(text: &str) -> ServerUri {
        ServerUri::parse(text).expect("the URI is valid")
    }

    fn volume(name: &str) -> Volume {
        Volume {
            label: name.to_owned(),
            path: Path::new("/run/user/1000/gvfs").join(name),
            removable: false,
            usage: None,
            kind: VolumeKind::Remote,
        }
    }

    #[test]
    fn recent_servers_are_newest_first_without_repeats_and_capped() {
        let mut list = Vec::new();
        for host in ["a", "b", "c", "a", "d", "e", "f"] {
            remember(&mut list, &uri(&format!("sftp://{host}/")));
        }
        assert_eq!(
            list,
            [
                "sftp://f/",
                "sftp://e/",
                "sftp://d/",
                "sftp://a/",
                "sftp://c/"
            ]
        );
    }

    #[test]
    fn a_disk_named_like_a_gvfs_mount_is_never_opened() {
        let mut disk = volume("sftp:host=nas");
        disk.path = Path::new("/run/media/me").join("sftp:host=nas");
        disk.kind = VolumeKind::Disk;
        let root = Path::new("/run/user/1000/gvfs");
        assert_eq!(
            mounted_path(&[disk.clone()], Some(root), &uri("sftp://nas/")),
            None
        );
        let mut elsewhere = volume("sftp:host=nas");
        elsewhere.path = Path::new("/mnt").join("sftp:host=nas");
        assert_eq!(
            mounted_path(&[elsewhere], Some(root), &uri("sftp://nas/")),
            None
        );
        assert_eq!(
            mounted_path(&[volume("sftp:host=nas")], None, &uri("sftp://nas/")),
            None,
            "without a gvfs root nothing is a gvfs mount"
        );
    }

    #[test]
    fn an_already_mounted_bookmark_opens_its_gvfs_path() {
        let volumes = [
            volume("mtp:host=Pixel"),
            volume("sftp:host=example.com,user=bob"),
        ];
        assert_eq!(
            mounted_path(
                &volumes,
                Some(Path::new("/run/user/1000/gvfs")),
                &uri("sftp://bob@example.com/srv/app")
            ),
            Some(PathBuf::from(
                "/run/user/1000/gvfs/sftp:host=example.com,user=bob/srv/app"
            ))
        );
        assert_eq!(
            mounted_path(
                &volumes,
                Some(Path::new("/run/user/1000/gvfs")),
                &uri("sftp://other.example.com/")
            ),
            None
        );
        assert_eq!(
            mounted_path(
                &[],
                Some(Path::new("/run/user/1000/gvfs")),
                &uri("sftp://example.com/")
            ),
            None
        );
    }

    #[test]
    fn the_dialogs_name_the_server_and_never_a_password() {
        use super::super::ops::dialog_text;
        let connect = dialog_text(&DialogKind::Connect, &[]);
        assert_eq!(connect.title, "Connect to Server");
        assert_eq!(connect.confirm, "Connect");
        assert!(connect.body.contains("password"));
        let kind = DialogKind::MountPrompt {
            host: "nas/media".to_owned(),
            unlock: false,
            label: "Password".to_owned(),
            secret: true,
            question: false,
        };
        let lines = ["Authentication Required".to_owned()];
        let prompt = dialog_text(&kind, &lines);
        assert_eq!(prompt.title, "Connect to nas/media");
        assert!(prompt.body.starts_with("Password is needed"));
        assert_eq!(prompt.names, lines, "gio's own lines are shown as they are");
    }

    #[test]
    fn the_unlock_dialog_names_the_volume_and_never_a_passphrase() {
        use super::super::ops::dialog_text;
        let kind = DialogKind::MountPrompt {
            host: "Vault".to_owned(),
            unlock: true,
            label: "Password".to_owned(),
            secret: true,
            question: false,
        };
        let lines = ["Enter a passphrase to unlock the volume".to_owned()];
        let prompt = dialog_text(&kind, &lines);
        assert_eq!(prompt.title, "Unlock Vault");
        assert_eq!(
            prompt.body,
            "Password is needed to unlock it. Cancel stops unlocking."
        );
        assert_eq!(prompt.confirm, "Continue");
        assert_eq!(prompt.names, lines);
    }

    #[test]
    fn the_bookmark_menu_connects_and_removes() {
        let commands = |gio| -> Vec<(MenuCommand, bool)> {
            bookmark_menu_rows(gio)
                .into_iter()
                .filter_map(|row| match row {
                    MenuRow::Item(spec) => Some((spec.command, spec.enabled)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            commands(true),
            [
                (MenuCommand::ConnectBookmark, true),
                (MenuCommand::EditBookmark, true),
                (MenuCommand::RenameBookmark, true),
                (MenuCommand::RemoveBookmark, true)
            ]
        );
        assert_eq!(
            commands(false),
            [
                (MenuCommand::ConnectBookmark, false),
                (MenuCommand::EditBookmark, true),
                (MenuCommand::RenameBookmark, true),
                (MenuCommand::RemoveBookmark, true)
            ],
            "without gio only Connect is disabled: the bookmark can still be edited, renamed or go"
        );
    }

    #[test]
    fn the_connect_row_follows_a_separator_and_needs_gio() {
        let mut rows = vec![MenuRow::Item(MenuItemSpec::new(
            MenuCommand::NewFolder,
            "New folder",
        ))];
        add_connect_row(&mut rows, false);
        assert!(matches!(rows.get(1), Some(MenuRow::Separator)));
        let Some(MenuRow::Item(spec)) = rows.get(2) else {
            panic!("the connect row is last");
        };
        assert_eq!(spec.command, MenuCommand::ConnectToServer);
        assert!(!spec.enabled);
        assert!(spec.label.contains("needs gio"));
        let mut alone = Vec::new();
        add_connect_row(&mut alone, true);
        assert_eq!(alone.len(), 1, "no separator on an empty menu");
    }

    fn saved(text: &str) -> NetworkBookmark {
        NetworkBookmark {
            uri: uri(text),
            title: None,
        }
    }

    #[test]
    fn remembering_saves_the_server_once_and_the_password_when_there_is_one() {
        let none: [NetworkBookmark; 0] = [];
        assert_eq!(
            save_plan(Remember::Yes, &none, &uri("sftp://bob@h/srv"), true),
            SavePlan {
                add_bookmark: true,
                set_password: true,
                forget_password: false
            }
        );
        let known = [saved("sftp://bob@h/srv")];
        assert_eq!(
            save_plan(Remember::Yes, &known, &uri("sftp://bob@h/srv"), false),
            SavePlan {
                add_bookmark: false,
                set_password: false,
                forget_password: false
            },
            "a saved server without a typed password changes nothing"
        );
    }

    #[test]
    fn not_remembering_forgets_only_a_saved_account() {
        let known = [saved("sftp://bob@h/srv")];
        let plan = |remember, text: &str| save_plan(remember, &known, &uri(text), true);
        assert!(plan(Remember::No, "sftp://bob@h/other").forget_password);
        assert!(!plan(Remember::No, "sftp://ann@h/srv").forget_password);
        let unchanged = plan(Remember::Unchanged, "sftp://bob@h/srv");
        assert_eq!(
            unchanged,
            SavePlan {
                add_bookmark: false,
                set_password: false,
                forget_password: false
            },
            "a click on a saved server saves and forgets nothing"
        );
        let no = plan(Remember::No, "sftp://ann@h/srv");
        assert!(!no.add_bookmark && !no.set_password);
    }

    #[test]
    fn a_shared_account_keeps_its_password_while_another_bookmark_uses_it() {
        let bookmarks = [saved("sftp://bob@h/a"), saved("smb://bob@h/a")];
        assert!(account_saved(&bookmarks, &uri("sftp://bob@h/b")));
        assert!(!account_saved(&bookmarks, &uri("ftp://bob@h/a")));
        assert!(!account_saved(&[], &uri("sftp://bob@h/a")));
    }

    #[test]
    fn removing_the_only_bookmark_of_an_account_forgets_its_password() {
        let removed = uri("sftp://bob@h/a");
        assert!(forgets_on_removal(&[saved("sftp://bob@h/a")], &removed));
        assert!(forgets_on_removal(
            &[saved("sftp://bob@h/a"), saved("ftp://bob@h/a")],
            &removed
        ));
        assert!(forgets_on_removal(&[], &removed), "already pruned");
    }

    #[test]
    fn removing_one_of_two_bookmarks_of_an_account_keeps_its_password() {
        let removed = uri("sftp://bob@h/a");
        let bookmarks = [saved("sftp://bob@h/a"), saved("sftp://bob@h/b")];
        assert!(!forgets_on_removal(&bookmarks, &removed));
        assert!(!forgets_on_removal(&bookmarks[1..], &removed));
    }

    #[test]
    fn a_default_port_spelled_in_the_bookmark_is_the_same_server() {
        let known = [saved("sftp://bob@h:22/srv")];
        let plan = save_plan(Remember::Yes, &known, &uri("sftp://bob@h/srv"), true);
        assert!(!plan.add_bookmark, "no duplicate line");
        assert!(plan.set_password);
        let other = save_plan(Remember::Yes, &known, &uri("sftp://bob@h:2222/srv"), true);
        assert!(other.add_bookmark);
        assert!(needs_lookup(false, &known, &uri("sftp://bob@h/srv")));
        assert!(!needs_lookup(true, &known, &uri("sftp://bob@h/srv")));
        assert!(!needs_lookup(false, &known, &uri("sftp://ann@h/srv")));
    }

    #[test]
    fn remember_follows_the_box_but_only_an_untick_forgets() {
        use Remember::{No, Unchanged, Yes};
        // (account, keyring usable, ticked, touched)
        assert_eq!(remember_choice(true, true, true, true), Yes);
        assert_eq!(
            remember_choice(true, true, true, false),
            Yes,
            "ticked by the lookup"
        );
        assert_eq!(
            remember_choice(true, true, false, true),
            No,
            "an explicit untick"
        );
        assert_eq!(
            remember_choice(true, true, false, false),
            Unchanged,
            "a box nobody touched forgets nothing"
        );
        assert_eq!(remember_choice(true, false, false, true), No);
        assert_eq!(remember_choice(true, false, true, true), Unchanged);
        assert_eq!(
            remember_choice(false, true, true, true),
            Unchanged,
            "guest has no password"
        );
    }

    #[test]
    fn the_notices_say_what_was_and_was_not_saved() {
        let add = SavePlan {
            add_bookmark: true,
            set_password: false,
            forget_password: false,
        };
        let none = SavePlan {
            add_bookmark: false,
            set_password: false,
            forget_password: false,
        };
        let notice = |remember, plan: &SavePlan, typed, delivery, mounted| {
            save_notice("nas", remember, plan, typed, delivery, mounted)
        };
        assert_eq!(
            notice(Remember::Yes, &add, true, Delivery::NotAsked, false).as_deref(),
            Some("Saved nas. The server did not ask for a password, so none was stored.")
        );
        assert_eq!(
            notice(Remember::Yes, &add, true, Delivery::Delivered, false),
            None
        );
        assert_eq!(
            notice(Remember::Yes, &add, false, Delivery::NotAsked, false),
            None,
            "a key login"
        );
        assert_eq!(
            notice(Remember::Yes, &add, true, Delivery::OtherUser, false).as_deref(),
            Some(
                "Saved nas. You signed in as a different user than the one in the form, \
                 so the password was not stored."
            )
        );
        assert_eq!(
            notice(Remember::Yes, &add, false, Delivery::NotAsked, true).as_deref(),
            Some("Already connected: nas was saved without its password.")
        );
        assert_eq!(
            notice(Remember::Yes, &none, false, Delivery::NotAsked, true),
            None
        );
        assert_eq!(
            notice(Remember::No, &add, true, Delivery::NotAsked, true),
            None
        );
        assert_eq!(
            notice(Remember::Unchanged, &add, true, Delivery::NotAsked, false),
            None
        );
    }

    #[test]
    fn an_already_mounted_server_still_follows_remember() {
        let known = [saved("sftp://bob@h/srv")];
        let target = uri("sftp://bob@h/srv");
        assert!(save_plan(Remember::No, &known, &target, false).forget_password);
        let yes = save_plan(Remember::Yes, &[], &target, false);
        assert!(
            yes.add_bookmark && !yes.set_password,
            "no password was checked"
        );
    }

    #[test]
    fn cancelling_a_connect_that_waits_for_the_keyring_drops_it() {
        let mut hub = NetworkHub::default();
        assert_eq!(hub.connecting(), None);
        let id = hub.begin_pending("nas".to_owned());
        assert_eq!(hub.connecting(), Some("nas"));
        assert_eq!(hub.status().as_deref(), Some("Connecting to nas\u{2026}"));
        assert_eq!(hub.cancel_pending().as_deref(), Some("nas"));
        assert_eq!(hub.connecting(), None);
        assert!(
            !hub.finish_pending(id),
            "the late keyring answer is ignored"
        );
        let id = hub.begin_pending("nas".to_owned());
        assert!(hub.finish_pending(id));
        assert_eq!(hub.connecting(), None);
    }

    fn server(text: &str) -> ServerUri {
        uri(text)
    }

    #[test]
    fn editing_to_another_server_unticks_what_the_lookup_ticked() {
        let a = server("sftp://bob@h/srv");
        let b = server("sftp://ann@h/srv");
        let step =
            |remember,
             touched,
             auto: Option<&ServerUri>,
             looked: Option<&ServerUri>,
             now: Option<&ServerUri>,
             saved| { remember_step(remember, touched, auto, looked, now, saved) };
        let none = RememberStep {
            untick: false,
            lookup: false,
        };
        // The lookup ticked it for a: the same server keeps it.
        assert_eq!(step(true, false, Some(&a), Some(&a), Some(&a), true), none);
        assert_eq!(
            step(
                true,
                false,
                Some(&a),
                Some(&a),
                Some(&server("sftp://bob@h:22/srv")),
                true
            ),
            none
        );
        // Another server unticks it and looks that one up when it is saved.
        assert_eq!(
            step(true, false, Some(&a), Some(&a), Some(&b), true),
            RememberStep {
                untick: true,
                lookup: true
            }
        );
        assert_eq!(
            step(true, false, Some(&a), Some(&a), Some(&b), false),
            RememberStep {
                untick: true,
                lookup: false
            }
        );
        assert_eq!(
            step(true, false, Some(&a), Some(&a), None, true),
            RememberStep {
                untick: true,
                lookup: false
            },
            "a form that is no address any more"
        );
        // A box the person touched is theirs.
        assert_eq!(step(true, true, Some(&a), Some(&a), Some(&b), true), none);
        assert_eq!(step(false, true, None, None, Some(&a), true), none);
    }

    #[test]
    fn every_newly_matching_saved_server_is_looked_up_even_a_return_to_an_earlier_one() {
        let a = server("sftp://bob@h/srv");
        let b = server("sftp://ann@h/srv");
        let lookup = RememberStep {
            untick: false,
            lookup: true,
        };
        let none = RememberStep {
            untick: false,
            lookup: false,
        };
        assert_eq!(
            remember_step(false, false, None, None, Some(&a), true),
            lookup
        );
        assert_eq!(
            remember_step(false, false, None, Some(&a), Some(&a), true),
            none,
            "once"
        );
        assert_eq!(
            remember_step(false, false, None, Some(&a), Some(&b), true),
            lookup
        );
        assert_eq!(
            remember_step(false, false, None, Some(&b), Some(&a), true),
            lookup,
            "back to a"
        );
        assert_eq!(
            remember_step(false, false, None, None, Some(&a), false),
            none,
            "not saved"
        );
        assert_eq!(remember_step(false, false, None, None, None, true), none);
    }

    #[test]
    fn a_probe_is_shared_by_every_job_that_waits_for_it() {
        use fileflux::core::password_store::NoopSecretStore;
        let slot = Arc::new(ProbeSlot::default());
        let waiters: Vec<_> = (0..3)
            .map(|_| {
                let slot = Arc::clone(&slot);
                std::thread::spawn(move || slot.wait())
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let store: Arc<dyn SecretStore> = Arc::new(NoopSecretStore);
        slot.fill(Arc::clone(&store));
        for waiter in waiters {
            let got = waiter.join().expect("the waiter ends");
            assert!(Arc::ptr_eq(&got, &store), "one store per window");
        }
        assert!(
            Arc::ptr_eq(&slot.wait(), &store),
            "later jobs get it at once"
        );
    }

    #[test]
    fn a_probe_that_never_answers_gives_no_keyring_instead_of_hanging() {
        let slot = ProbeSlot::default();
        let got = slot.wait_for(std::time::Duration::from_millis(20));
        assert!(!got.is_available());
    }

    /// A fake gio that asks for the given prompts (a `User: ` and a
    /// `Password: ` line, or nothing) and mounts.
    fn fake_gio(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _turn = TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = dir.join("gio");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script is written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("script is executable");
        path
    }

    fn attempt(gio: &Path, target: &ServerUri, typed: Option<&str>) -> Attempt {
        let session = (0..100)
            .find_map(|_| match spawn_mount(gio, target) {
                Ok(session) => Some(session),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(20));
                    None
                }
            })
            .expect("gio starts");
        let typed = typed.map(|text| SecretString::from(text.to_owned()));
        Attempt {
            goal: Goal::Connect(target.clone()),
            label: target.label(None),
            name: None,
            typed_given: typed.is_some(),
            policy: PasswordPolicy::new(typed, None),
            remember: Remember::Yes,
            shown: Shown::Here,
            session,
        }
    }

    /// Plays the explorer's tick: automatic answers first, then `typed`
    /// answers what the person would be asked.
    fn run(attempt: &mut Attempt, typed: &dyn Fn(&Prompt) -> &'static str) -> MountOutcome {
        loop {
            let event = attempt
                .session
                .events
                .recv_timeout(Duration::from_secs(10))
                .expect("the runner reports in time");
            match event {
                MountEvent::Prompt(prompt) => {
                    if auto_answer(attempt, &prompt) {
                        continue;
                    }
                    let answer = typed(&prompt);
                    attempt
                        .policy
                        .typed_answer(&prompt, &SecretString::from(answer.to_owned()));
                    attempt
                        .session
                        .control
                        .answer(Answer::Line(Secret::new(answer)));
                }
                MountEvent::Done(outcome) => return outcome,
            }
        }
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fileflux-explorer-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).expect("scratch directory is created");
        dir
    }

    #[test]
    fn a_typed_password_is_not_saved_when_gio_never_asks_for_one() {
        let dir = scratch_dir("never-asked");
        let gio = fake_gio(&dir, "exit 0");
        let target = server("sftp://bob@h/srv");
        let mut attempt = attempt(&gio, &target, Some("typed-pw"));
        assert_eq!(run(&mut attempt, &|_| ""), MountOutcome::Mounted);
        let saving = saving_of(&attempt, &target, false);
        assert!(saving.typed_given && saving.delivered.is_none() && !saving.other_user);
        let plan = save_plan(saving.remember, &[], &target, saving.delivered.is_some());
        assert_eq!(
            plan,
            SavePlan {
                add_bookmark: true,
                set_password: false,
                forget_password: false
            },
            "the server is saved, the password is not"
        );
        let notice = save_notice(
            "h/srv",
            saving.remember,
            &plan,
            saving.typed_given,
            Delivery::of(&saving),
            false,
        );
        assert_eq!(
            notice.as_deref(),
            Some("Saved h/srv. The server did not ask for a password, so none was stored.")
        );
        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn a_typed_password_gio_asks_for_is_saved_after_the_mount() {
        let dir = scratch_dir("asked");
        let gio = fake_gio(&dir, "printf 'Password: '\nread pass\nexit 0");
        let target = server("sftp://bob@h/srv");
        let mut attempt = attempt(&gio, &target, Some("typed-pw"));
        assert_eq!(run(&mut attempt, &|_| ""), MountOutcome::Mounted);
        let saving = saving_of(&attempt, &target, false);
        assert_eq!(
            saving
                .delivered
                .as_ref()
                .map(secrecy::ExposeSecret::expose_secret),
            Some("typed-pw")
        );
        assert!(save_plan(saving.remember, &[], &target, true).set_password);
        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn a_password_for_another_user_than_the_form_is_not_saved() {
        let dir = scratch_dir("other-user");
        let gio = fake_gio(
            &dir,
            "printf 'User: '\nread user\nprintf 'Password: '\nread pass\nexit 0",
        );
        let target = server("sftp://h/srv");
        let mut attempt = attempt(&gio, &target, None);
        let answers = |prompt: &Prompt| match prompt.kind() {
            Some(fileflux::core::network::PromptKind::User) => "ann",
            _ => "ann-pw",
        };
        assert_eq!(run(&mut attempt, &answers), MountOutcome::Mounted);
        let saving = saving_of(&attempt, &target, false);
        assert!(saving.delivered.is_none() && saving.other_user);
        assert!(!save_plan(saving.remember, &[], &target, false).set_password);
        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn a_test_unmounts_only_what_it_mounted_and_saves_nothing() {
        let works = test_finish(&MountOutcome::Mounted, false, "nas");
        assert_eq!(
            works,
            TestFinish {
                status: Some(TestStatus::Works("Connection to nas works".to_owned())),
                unmount: true
            }
        );
        let before = test_finish(&MountOutcome::Mounted, true, "nas");
        assert!(!before.unmount, "a mount that was there stays");
        assert!(matches!(before.status, Some(TestStatus::Works(_))));
        let failed = test_finish(&MountOutcome::Failed("denied".to_owned()), false, "nas");
        assert_eq!(failed.status, Some(TestStatus::Failed("denied".to_owned())));
        assert!(!failed.unmount);
        let cancelled = test_finish(&MountOutcome::Cancelled, false, "nas");
        assert_eq!((cancelled.status, cancelled.unmount), (None, false));
    }

    #[test]
    fn a_failed_connect_saves_the_server_and_with_remember_the_password() {
        let target = uri("sftp://bob@h/srv");
        let yes = failure_plan(Remember::Yes, &[], &target, true);
        assert_eq!(
            yes,
            SavePlan {
                add_bookmark: true,
                set_password: true,
                forget_password: false
            }
        );
        let no_password = failure_plan(Remember::Yes, &[], &target, false);
        assert!(no_password.add_bookmark && !no_password.set_password);
        let unticked = failure_plan(Remember::No, &[], &target, true);
        assert_eq!(
            unticked,
            SavePlan {
                add_bookmark: true,
                set_password: false,
                forget_password: false
            },
            "saved without a password"
        );
        let guest = failure_plan(Remember::Unchanged, &[], &target, true);
        assert!(guest.add_bookmark && !guest.set_password);
    }

    #[test]
    fn a_failed_connect_never_duplicates_a_saved_server_and_unticking_still_forgets() {
        let known = [saved("sftp://bob@h:22/srv")];
        let target = uri("sftp://bob@h/srv");
        assert!(!failure_plan(Remember::Yes, &known, &target, true).add_bookmark);
        assert!(failure_plan(Remember::No, &known, &target, true).forget_password);
        assert!(!failure_plan(Remember::Unchanged, &known, &target, false).forget_password);
    }

    #[test]
    fn a_failed_attempt_saves_what_was_typed_only_with_remember() {
        let dir = scratch_dir("failed-save");
        let gio = fake_gio(&dir, "echo 'gio: denied' >&2; exit 2");
        let target = server("sftp://bob@h/srv");
        let mut failing = attempt(&gio, &target, Some("typed-pw"));
        let MountOutcome::Failed(message) = run(&mut failing, &|_| "") else {
            panic!("the mount fails");
        };
        let saving = saving_failed(&failing, &target, &message);
        assert_eq!(
            saving
                .delivered
                .as_ref()
                .map(secrecy::ExposeSecret::expose_secret),
            Some("typed-pw"),
            "as typed, though gio never checked it"
        );
        let plan = failure_plan(saving.remember, &[], &target, saving.delivered.is_some());
        assert!(plan.add_bookmark && plan.set_password);
        failing.remember = Remember::No;
        let unticked = saving_failed(&failing, &target, &message);
        assert!(unticked.delivered.is_none());
        let plan = failure_plan(unticked.remember, &[], &target, false);
        assert!(plan.add_bookmark && !plan.set_password);
        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn a_failed_attempt_keeps_the_account_rules() {
        let dir = scratch_dir("failed-rules");
        let gio = fake_gio(
            &dir,
            "printf 'User: '\nread user\nprintf 'Password: '\nread pass\necho 'gio: denied' >&2\nexit 2",
        );
        let target = server("sftp://h/srv");
        let mut other = attempt(&gio, &target, Some("typed-pw"));
        let answers = |prompt: &Prompt| match prompt.kind() {
            Some(fileflux::core::network::PromptKind::User) => "ann",
            _ => "ann-pw",
        };
        let MountOutcome::Failed(message) = run(&mut other, &answers) else {
            panic!("the mount fails");
        };
        let saving = saving_failed(&other, &target, &message);
        assert!(
            saving.delivered.is_none(),
            "another user's password is not saved"
        );
        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn the_failure_notice_names_the_server_and_says_how_to_change_it() {
        assert_eq!(
            failed_connect_notice("nas", "Permission denied."),
            "Could not connect to nas: Permission denied. The server was saved; use Edit\u{2026} to change it."
        );
    }

    #[test]
    fn the_loaded_password_equals_only_itself() {
        let one = LoadedPassword(Arc::new(SecretString::from("a".to_owned())));
        assert_eq!(one, one.clone());
        assert_ne!(
            one,
            LoadedPassword(Arc::new(SecretString::from("a".to_owned())))
        );
    }

    #[test]
    fn a_failed_saved_bookmark_click_names_the_bookmark_label() {
        let dir = scratch_dir("failed-label");
        let gio = fake_gio(&dir, "echo 'gio: denied' >&2; exit 2");
        let target = server("sftp://bob@h/srv");
        let mut failing = attempt(&gio, &target, None);
        failing.label = "Work NAS".to_owned();
        failing.remember = Remember::Unchanged;
        let MountOutcome::Failed(message) = run(&mut failing, &|_| "") else {
            panic!("the mount fails");
        };
        let saving = saving_failed(&failing, &target, &message);
        assert_eq!(
            failed_connect_notice(&saving.label, &message),
            "Could not connect to Work NAS: denied. The server was saved; use Edit\u{2026} to change it."
        );
        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn a_failed_attempt_with_an_unticked_box_forgets_a_saved_password() {
        let known = [saved("sftp://bob@h/srv")];
        let target = uri("sftp://bob@h/srv");
        let plan = failure_plan(Remember::No, &known, &target, false);
        assert_eq!(
            plan,
            SavePlan {
                add_bookmark: false,
                set_password: false,
                forget_password: true
            }
        );
    }

    #[test]
    fn a_failed_attempt_that_only_asked_a_passphrase_saves_no_password() {
        let dir = scratch_dir("failed-passphrase");
        let gio = fake_gio(
            &dir,
            "printf 'Enter passphrase for secure key for h\\n'\nprintf 'Password: '\nread pass\necho 'gio: denied' >&2\nexit 2",
        );
        let target = server("sftp://bob@h/srv");
        let mut failing = attempt(&gio, &target, None);
        let outcome = run(&mut failing, &|_| "key-secret");
        assert!(matches!(outcome, MountOutcome::Failed(_)));
        let saving = saving_failed(&failing, &target, "denied");
        assert!(
            saving.delivered.is_none(),
            "a key passphrase is not a password"
        );
        drop(std::fs::remove_dir_all(&dir));
    }

    #[test]
    fn gio_saying_already_mounted_is_never_unmounted_by_a_test() {
        let done = test_finish(&MountOutcome::AlreadyMounted, false, "nas");
        assert!(matches!(done.status, Some(TestStatus::Works(_))));
        assert!(!done.unmount);
    }

    #[test]
    fn connect_and_test_wait_for_the_unmount_of_a_test() {
        let mut hub = NetworkHub::default();
        assert!(!hub.busy());
        hub.begin_unmount("nas".to_owned());
        assert!(hub.busy(), "a Connect now could be unmounted by the test");
        assert_eq!(hub.connecting(), None, "it is not a connection to cancel");
        hub.finish_unmount();
        assert!(!hub.busy());
        let id = hub.begin_pending("nas".to_owned());
        assert!(hub.busy());
        assert!(hub.finish_pending(id));
        assert!(!hub.busy());
    }

    #[test]
    fn a_name_typed_for_a_saved_server_relabels_it() {
        let known = [NetworkBookmark {
            uri: uri("sftp://bob@h:22/srv"),
            title: Some("Old".to_owned()),
        }];
        let target = uri("sftp://bob@h/srv");
        assert_eq!(
            relabel_for(&known, &target, Some("New")).as_deref(),
            Some("New")
        );
        assert_eq!(relabel_for(&known, &target, Some("Old")), None, "same name");
        assert_eq!(
            relabel_for(&known, &target, None),
            None,
            "no name keeps the label"
        );
        assert_eq!(
            relabel_for(&known, &uri("sftp://ann@h/srv"), Some("X")),
            None,
            "not saved"
        );
    }

    #[test]
    fn a_failed_bookmark_write_moves_no_password() {
        use std::cell::Cell;
        let ran = Cell::new(false);
        let (written, keyring) = edit_job(
            || Some(Err(std::io::Error::other("read-only"))),
            || {
                ran.set(true);
                Some(())
            },
        );
        assert!(matches!(written, Some(Err(_))));
        assert!(
            keyring.is_none() && !ran.get(),
            "the keyring was not touched"
        );
        let (written, keyring) = edit_job(|| Some(Ok(true)), || Some(()));
        assert!(matches!(written, Some(Ok(true))) && keyring.is_some());
        let (written, keyring) = edit_job(|| None, || Some(()));
        assert!(
            written.is_none() && keyring.is_some(),
            "no bookmarks file: the keyring still runs"
        );
    }

    #[test]
    fn a_failed_unlock_says_what_state_the_container_is_in() {
        assert_eq!(
            unlock_failure_notice("Vault", "Wrong passphrase", false),
            "Could not unlock Vault: Wrong passphrase"
        );
        assert_eq!(
            unlock_failure_notice("Vault", "mount failed", true),
            "Unlocked Vault, but could not mount it: mount failed"
        );
    }
}
