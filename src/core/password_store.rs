//! Saved passwords of network servers, kept in the OS keyring.
//!
//! Modelled on DBFlux's store: a [`SecretStore`] trait, a
//! [`KeyringSecretStore`] over the Secret Service, a [`NoopSecretStore`] for
//! sessions without one, and a bound on every keyring call, because the
//! `keyring` crate is synchronous and an unresponsive service would otherwise
//! block the caller (the UI thread) forever.
//!
//! None of it may run on the UI thread: [`create_secret_store`] probes the
//! keyring and every `get`, `set` and `delete` waits for it, each for up to
//! 5 s, so a caller calls them from a background task.
//!
//! A password is a [`SecretString`] from end to end: it is never formatted,
//! and logs and error messages name only the key.

use std::fmt;

use secrecy::SecretString;

use super::network::{Scheme, ServerUri};

/// What a keyring call was doing, to word a locked keyring for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// Why a keyring call failed. The messages go into notices: none carries a
/// password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretError {
    /// There is no system keyring to talk to.
    Unavailable,
    /// The keyring is there but refused access, typically because it is locked.
    Locked(Access),
    /// The keyring did not answer within the bound, or calls of that kind are
    /// paused after one that did not. The outcome of a write is indeterminate:
    /// the abandoned call may still complete later, so the password may or may
    /// not have been saved or removed.
    Timeout,
    /// Any other failure the platform reported.
    Platform(String),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("No system keyring is available"),
            Self::Locked(Access::Read) => f.write_str(
                "Could not read the password from the system keyring (it may be locked)",
            ),
            Self::Locked(Access::Write) => {
                f.write_str("Could not save the password to the system keyring (it may be locked)")
            }
            Self::Timeout => f.write_str("The system keyring did not answer in time"),
            Self::Platform(message) => write!(f, "System keyring error: {message}"),
        }
    }
}

impl std::error::Error for SecretError {}

/// A place that keeps passwords by key.
pub trait SecretStore: Send + Sync {
    /// Whether passwords can be kept at all.
    fn is_available(&self) -> bool;

    /// The password under `key`, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// A locked, silent or failing keyring.
    fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError>;

    /// Stores `secret` under `key`, replacing any earlier one.
    ///
    /// # Errors
    ///
    /// No keyring, or a locked, silent or failing one. After
    /// [`SecretError::Timeout`] the write may still complete later, even after
    /// a newer write to the same key; a caller that needs the final state
    /// reads it back.
    fn set(&self, key: &str, secret: &SecretString) -> Result<(), SecretError>;

    /// Removes the password under `key`; a missing one is not an error.
    ///
    /// # Errors
    ///
    /// [`SecretError::Unavailable`] without a keyring, so the caller never
    /// believes a password is gone that is still stored; otherwise a locked,
    /// silent or failing keyring. After [`SecretError::Timeout`] the removal
    /// may still complete later.
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

/// The store for a session without a keyring: nothing is kept.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopSecretStore;

impl SecretStore for NoopSecretStore {
    fn is_available(&self) -> bool {
        false
    }

    fn get(&self, _key: &str) -> Result<Option<SecretString>, SecretError> {
        Ok(None)
    }

    fn set(&self, _key: &str, _secret: &SecretString) -> Result<(), SecretError> {
        Err(SecretError::Unavailable)
    }

    fn delete(&self, _key: &str) -> Result<(), SecretError> {
        Err(SecretError::Unavailable)
    }
}

/// The key under which a server's password is kept:
/// `fileflux:server:<scheme>://[user@]host[:port][/share]`.
///
/// One password per account on a server, so the path is not part of it, except
/// the share of an smb address, which names what the account opens. A port the
/// scheme uses by default is left out, so `sftp://h` and `sftp://h:22` share a
/// key.
#[must_use]
pub fn server_secret_key(uri: &ServerUri) -> String {
    let mut key = format!("fileflux:server:{}://", uri.scheme.as_str());
    if let Some(user) = &uri.user {
        key.push_str(user);
        key.push('@');
    }
    if uri.host.contains(':') {
        key.push_str(&format!("[{}]", uri.host));
    } else {
        key.push_str(&uri.host);
    }
    if let Some(port) = uri
        .port
        .filter(|port| Some(*port) != uri.scheme.default_port())
    {
        key.push_str(&format!(":{port}"));
    }
    if uri.scheme == Scheme::Smb
        && let Some(share) = uri.path.split('/').find(|segment| !segment.is_empty())
    {
        key.push('/');
        key.push_str(share);
    }
    key
}

/// What a keyring call was for, to word a notice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Save,
    Forget,
}

/// The saved password of `uri`'s account, if any.
///
/// # Errors
///
/// A locked, silent or failing keyring.
pub fn stored_password(
    store: &dyn SecretStore,
    uri: &ServerUri,
) -> Result<Option<SecretString>, SecretError> {
    store.get(&server_secret_key(uri))
}

/// Saves `password` as the one of `uri`'s account.
///
/// # Errors
///
/// No keyring, or a locked, silent or failing one.
pub fn remember_password(
    store: &dyn SecretStore,
    uri: &ServerUri,
    password: &SecretString,
) -> Result<(), SecretError> {
    store.set(&server_secret_key(uri), password)
}

/// Removes the saved password of `uri`'s account. Without a keyring there is
/// nothing saved, so [`SecretError::Unavailable`] is not a failure here.
///
/// # Errors
///
/// A locked, silent or failing keyring.
pub fn forget_password(store: &dyn SecretStore, uri: &ServerUri) -> Result<(), SecretError> {
    match store.delete(&server_secret_key(uri)) {
        Err(SecretError::Unavailable) => Ok(()),
        other => other,
    }
}

/// The keyring half of saving a server: saves `set` when there is one, then
/// forgets the account's password when `forget` is set. Blocking: run it off
/// the UI thread. Forgetting without a keyring is not a failure.
///
/// # Errors
///
/// The step that failed and why; a failed save skips the forget.
pub fn apply_to_keyring(
    store: &dyn SecretStore,
    uri: &ServerUri,
    set: Option<&SecretString>,
    forget: bool,
) -> Result<(), (Action, SecretError)> {
    if let Some(password) = set {
        remember_password(store, uri, password).map_err(|error| (Action::Save, error))?;
    }
    if forget {
        forget_password(store, uri).map_err(|error| (Action::Forget, error))?;
    }
    Ok(())
}

/// What an edit does to the saved password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordOp {
    /// Leave the keyring alone.
    Keep,
    /// Save the typed password under the (new) key.
    Set,
    /// Carry the old key's password over to the new key.
    Move,
    /// Delete the account's password.
    Forget,
}

/// What an edit of a saved server does in the keyring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditPlan {
    pub password: PasswordOp,
    /// Delete the old key's entry: the account changed and no other saved
    /// server still uses it.
    pub delete_old: bool,
}

/// How a saved server was edited.
#[derive(Debug)]
pub struct EditInput<'a> {
    pub old: &'a ServerUri,
    pub new: &'a ServerUri,
    /// The other saved servers (without the one being edited).
    pub others: &'a [ServerUri],
    /// Remember password is ticked.
    pub remember: bool,
    /// The person ticked or unticked it themselves; an untouched, unticked
    /// box (the keyring read failed or has not answered) forgets nothing.
    pub touched: bool,
    /// The password field holds a password.
    pub typed: bool,
    /// What the field holds is not what the keyring had when the edit opened.
    pub typed_changed: bool,
}

/// Decides the keyring half of an edit. The account is the key
/// ([`server_secret_key`]): when it changed, the password moves to the new
/// key, and the old entry goes only when no other saved server uses it; an
/// edit that changes neither the account nor the password touches nothing.
#[must_use]
pub fn edit_plan(input: &EditInput<'_>) -> EditPlan {
    // A box nobody touched that is not ticked says nothing about the saved
    // password (the keyring read failed or has not answered): leave it be.
    if !input.remember && !input.touched {
        return EditPlan {
            password: PasswordOp::Keep,
            delete_old: false,
        };
    }
    let old_key = server_secret_key(input.old);
    let key_changed = old_key != server_secret_key(input.new);
    let shared = input
        .others
        .iter()
        .any(|other| server_secret_key(other) == old_key);
    let delete_old = key_changed && !shared;
    let password = match (input.remember, input.typed, key_changed) {
        (false, _, true) => PasswordOp::Keep,
        (false, _, false) => PasswordOp::Forget,
        (true, true, changed) if input.typed_changed || changed => PasswordOp::Set,
        (true, true, _) => PasswordOp::Keep,
        (true, false, true) => PasswordOp::Move,
        (true, false, false) => PasswordOp::Keep,
    };
    EditPlan {
        password,
        delete_old,
    }
}

/// Runs the keyring half of an edit; blocking, so off the UI thread. The new
/// entry is written before the old one is deleted, and a failed write leaves
/// the old entry in place.
///
/// # Errors
///
/// The step that failed and why.
pub fn apply_edit(
    store: &dyn SecretStore,
    input: &EditInput<'_>,
    plan: &EditPlan,
    typed: Option<&SecretString>,
) -> Result<(), (Action, SecretError)> {
    match plan.password {
        PasswordOp::Keep => {}
        PasswordOp::Set => {
            if let Some(password) = typed {
                remember_password(store, input.new, password)
                    .map_err(|error| (Action::Save, error))?;
            }
        }
        PasswordOp::Move => {
            let found = stored_password(store, input.old).map_err(|error| (Action::Save, error))?;
            if let Some(password) = found {
                remember_password(store, input.new, &password)
                    .map_err(|error| (Action::Save, error))?;
            }
        }
        PasswordOp::Forget => {
            forget_password(store, input.old).map_err(|error| (Action::Forget, error))?;
        }
    }
    if plan.delete_old {
        forget_password(store, input.old).map_err(|error| (Action::Forget, error))?;
    }
    Ok(())
}

/// The notice for a failed keyring call. A timeout is indeterminate (the call
/// may still complete later), so it says so instead of claiming nothing
/// changed. Never holds a password.
#[must_use]
pub fn failure_notice(action: Action, error: &SecretError) -> String {
    match (action, error) {
        (Action::Save, SecretError::Timeout) => {
            format!("{error}. The password may or may not have been saved")
        }
        (Action::Forget, SecretError::Timeout) => {
            format!("{error}. The saved password may or may not have been removed")
        }
        _ => error.to_string(),
    }
}

/// The keyring-backed store, over the Secret Service through the `keyring`
/// crate's async (zbus) backend, so there is no libdbus to link. That backend
/// brings zbus 4.4, a second D-Bus stack next to the zbus 5 the app uses for
/// its own D-Bus service: the two share the `async-io` runtime but no code.
/// Linux only, like the `keyring` dependency itself.
#[cfg(target_os = "linux")]
mod keyring_store {
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::time::{Duration, Instant};

    use secrecy::{ExposeSecret, SecretString};

    use super::{Access, SecretError, SecretStore};

    /// The service name every entry is stored under.
    const SERVICE_NAME: &str = "fileflux";

    /// The entry the availability probe reads; it is never written.
    const PROBE_KEY: &str = "__fileflux_probe__";

    /// How long one keyring call may take before it is abandoned. A healthy
    /// service answers in milliseconds; the bound exists for a locked keyring
    /// with no prompter or a stuck session bus.
    pub(super) const OP_TIMEOUT: Duration = Duration::from_secs(5);

    /// How long calls of a kind are refused after one of that kind timed out.
    /// Long enough to swallow a burst of clicks or lookups, short enough that
    /// trying again right after unlocking the keyring works.
    const COOLDOWN: Duration = Duration::from_secs(5);

    /// Runs `call` on a named thread and waits at most `timeout` for it. A call
    /// that does not answer is abandoned: the thread cannot be killed and ends
    /// on its own if the call ever returns.
    pub(super) fn run_with_timeout<T, Call>(
        label: &str,
        timeout: Duration,
        call: Call,
    ) -> Result<T, SecretError>
    where
        T: Send + 'static,
        Call: FnOnce() -> Result<T, SecretError> + Send + 'static,
    {
        let (sender, receiver) = mpsc::channel();

        std::thread::Builder::new()
            .name("fileflux-keyring".to_owned())
            .spawn(move || {
                // The caller may have given up already; the result then has
                // nowhere to go, and the caller reported the timeout.
                if sender.send(call()).is_err() {
                    log::debug!("A keyring call finished after its caller gave up");
                }
            })
            .map_err(|error| SecretError::Platform(format!("could not start a worker: {error}")))?;

        match receiver.recv_timeout(timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                log::warn!(
                    "Keyring call '{label}' did not answer within {timeout:?}; giving up on it"
                );
                Err(SecretError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(SecretError::Platform(
                "the keyring call ended without a result".to_owned(),
            )),
        }
    }

    /// A keyring error as a [`SecretError`]. `BadEncoding` is worded here
    /// because its payload is the stored value, which must never reach a
    /// message.
    pub(super) fn from_keyring(error: &keyring::Error, access: Access) -> SecretError {
        match error {
            keyring::Error::NoStorageAccess(_) => SecretError::Locked(access),
            keyring::Error::BadEncoding(_) => {
                SecretError::Platform("the stored password is not valid text".to_owned())
            }
            other => SecretError::Platform(other.to_string()),
        }
    }

    /// The moment until which calls of one kind are refused. Only the caller
    /// of a call touches it, never the abandoned worker, so a late finish of a
    /// timed-out call cannot lift it.
    #[derive(Debug, Default)]
    pub(super) struct Hold(Mutex<Option<Instant>>);

    impl Hold {
        fn lock(&self) -> MutexGuard<'_, Option<Instant>> {
            self.0.lock().unwrap_or_else(PoisonError::into_inner)
        }

        pub(super) fn is_active(&self) -> bool {
            matches!(*self.lock(), Some(deadline) if Instant::now() < deadline)
        }

        fn engage(&self) {
            *self.lock() = Some(Instant::now() + COOLDOWN);
        }

        fn release(&self) {
            *self.lock() = None;
        }

        #[cfg(test)]
        pub(super) fn engage_until(&self, deadline: Instant) {
            *self.lock() = Some(deadline);
        }
    }

    /// The store over the Secret Service (GNOME Keyring, KWallet).
    #[derive(Debug)]
    pub struct KeyringSecretStore {
        pub(super) available: bool,
        pub(super) op_timeout: Duration,
        pub(super) read_hold: Hold,
        pub(super) write_hold: Hold,
    }

    impl KeyringSecretStore {
        /// Probes the keyring; see [`Self::probe`] for how the outcome is
        /// read. The probe can take up to the call bound (5 s), so this must
        /// not run on the UI thread.
        #[must_use]
        pub fn new() -> Self {
            Self::with_timeout(OP_TIMEOUT)
        }

        /// The store with an explicit bound on one keyring call.
        #[must_use]
        pub fn with_timeout(op_timeout: Duration) -> Self {
            let mut store = Self {
                available: false,
                op_timeout,
                read_hold: Hold::default(),
                write_hold: Hold::default(),
            };
            store.available = store.check_availability_with(Self::probe);
            store
        }

        pub(super) fn bounded<T, Call>(&self, label: &str, call: Call) -> Result<T, SecretError>
        where
            T: Send + 'static,
            Call: FnOnce() -> Result<T, SecretError> + Send + 'static,
        {
            run_with_timeout(label, self.op_timeout, call)
        }

        /// [`Self::bounded`] with a hold: after a call of this kind timed out,
        /// further ones wait out the cooldown and answer `Timeout` at once,
        /// because each would cost the caller another timeout and leave
        /// another abandoned worker behind.
        ///
        /// A call that answers releases the hold, including one that started
        /// before the call that timed out and answers after it: the hold is
        /// then lifted early and at most one more call pays the timeout. A
        /// late finish of the timed-out call itself never lifts it.
        fn bounded_held<T, Call>(
            &self,
            hold: &Hold,
            label: &str,
            call: Call,
        ) -> Result<T, SecretError>
        where
            T: Send + 'static,
            Call: FnOnce() -> Result<T, SecretError> + Send + 'static,
        {
            if hold.is_active() {
                log::debug!("Skipping keyring call '{label}': a recent one timed out");
                return Err(SecretError::Timeout);
            }
            let result = self.bounded(label, call);
            if matches!(result, Err(SecretError::Timeout)) {
                hold.engage();
                log::warn!(
                    "The keyring did not answer '{label}'; such calls pause for {COOLDOWN:?}"
                );
            } else {
                hold.release();
            }
            result
        }

        /// A bounded read. Reads and writes are held separately: a stuck
        /// write does not stop reads of passwords already stored.
        pub(super) fn bounded_read<T, Call>(
            &self,
            label: &str,
            call: Call,
        ) -> Result<T, SecretError>
        where
            T: Send + 'static,
            Call: FnOnce() -> Result<T, SecretError> + Send + 'static,
        {
            self.bounded_held(&self.read_hold, label, call)
        }

        /// A bounded call that changes the keyring.
        pub(super) fn bounded_write<T, Call>(
            &self,
            label: &str,
            call: Call,
        ) -> Result<T, SecretError>
        where
            T: Send + 'static,
            Call: FnOnce() -> Result<T, SecretError> + Send + 'static,
        {
            self.bounded_held(&self.write_hold, label, call)
        }

        /// Runs `probe` under the bound and reads the outcome like DBFlux: a
        /// reachable or locked keyring is available (a locked one reports its
        /// own error per call instead of silently dropping passwords), and so
        /// is one that does not answer in time, which also holds reads back
        /// for the cooldown. Only a probe that reports a failure disables the
        /// store.
        pub(super) fn check_availability_with<Call>(&self, probe: Call) -> bool
        where
            Call: FnOnce() -> Result<bool, SecretError> + Send + 'static,
        {
            match self.bounded("availability probe", probe) {
                Ok(available) => available,
                Err(SecretError::Timeout) => {
                    // The probe is a read: a service that is silent now would
                    // make the first lookups wait out the bound again.
                    self.read_hold.engage();
                    log::warn!(
                        "The keyring did not answer the availability probe; treating it as present but locked"
                    );
                    true
                }
                Err(error) => {
                    log::warn!("Keyring probe failed; saved passwords disabled: {error}");
                    false
                }
            }
        }

        fn probe() -> Result<bool, SecretError> {
            let entry = match keyring::Entry::new(SERVICE_NAME, PROBE_KEY) {
                Ok(entry) => entry,
                Err(error) => {
                    log::warn!(
                        "Keyring backend not constructible; saved passwords disabled: {error}"
                    );
                    return Ok(false);
                }
            };
            Ok(match entry.get_password() {
                Ok(_) | Err(keyring::Error::NoEntry) => true,
                Err(keyring::Error::NoStorageAccess(error)) => {
                    log::warn!("Keyring present but locked or access-denied: {error}");
                    true
                }
                Err(error) => {
                    log::warn!("Keyring unavailable; saved passwords disabled: {error}");
                    false
                }
            })
        }
    }

    impl Default for KeyringSecretStore {
        fn default() -> Self {
            Self::new()
        }
    }

    impl SecretStore for KeyringSecretStore {
        fn is_available(&self) -> bool {
            self.available
        }

        fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
            if !self.available {
                return Ok(None);
            }
            let owned = key.to_owned();
            self.bounded_read(&format!("get {key}"), move || {
                let entry = keyring::Entry::new(SERVICE_NAME, &owned)
                    .map_err(|error| from_keyring(&error, Access::Read))?;
                match entry.get_password() {
                    Ok(password) => Ok(Some(SecretString::from(password))),
                    Err(keyring::Error::NoEntry) => Ok(None),
                    Err(error) => Err(from_keyring(&error, Access::Read)),
                }
            })
        }

        fn set(&self, key: &str, secret: &SecretString) -> Result<(), SecretError> {
            if !self.available {
                return Err(SecretError::Unavailable);
            }
            let owned = key.to_owned();
            let secret = secret.clone();
            self.bounded_write(&format!("set {key}"), move || {
                let entry = keyring::Entry::new(SERVICE_NAME, &owned)
                    .map_err(|error| from_keyring(&error, Access::Write))?;
                entry
                    .set_password(secret.expose_secret())
                    .map_err(|error| from_keyring(&error, Access::Write))
            })
        }

        fn delete(&self, key: &str) -> Result<(), SecretError> {
            if !self.available {
                return Err(SecretError::Unavailable);
            }
            let owned = key.to_owned();
            self.bounded_write(&format!("delete {key}"), move || {
                let entry = keyring::Entry::new(SERVICE_NAME, &owned)
                    .map_err(|error| from_keyring(&error, Access::Write))?;
                match entry.delete_credential() {
                    Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                    Err(error) => Err(from_keyring(&error, Access::Write)),
                }
            })
        }
    }

    #[cfg(test)]
    #[allow(clippy::expect_used, clippy::panic)]
    mod tests {
        use super::*;

        fn silent_store() -> KeyringSecretStore {
            KeyringSecretStore {
                available: true,
                op_timeout: Duration::from_millis(50),
                read_hold: Hold::default(),
                write_hold: Hold::default(),
            }
        }

        fn hung_call() -> Result<(), SecretError> {
            std::thread::sleep(Duration::from_secs(30));
            Ok(())
        }

        #[test]
        fn an_unavailable_keyring_store_refuses_to_delete() {
            let mut store = silent_store();
            store.available = false;
            assert_eq!(store.delete("k"), Err(SecretError::Unavailable));
        }

        #[test]
        fn bad_encoding_never_reaches_the_message() {
            let error = keyring::Error::BadEncoding(b"hunter2-stored-bytes".to_vec());
            let mapped = from_keyring(&error, Access::Read);
            assert_eq!(
                mapped,
                SecretError::Platform("the stored password is not valid text".to_owned())
            );
            assert!(!mapped.to_string().contains("hunter2"));
            assert!(!format!("{mapped:?}").contains("hunter2"));
        }

        #[test]
        fn locked_keyring_maps_to_locked() {
            let denied = || keyring::Error::NoStorageAccess("denied".into());
            assert_eq!(
                from_keyring(&denied(), Access::Read),
                SecretError::Locked(Access::Read)
            );
            assert_eq!(
                from_keyring(&denied(), Access::Write),
                SecretError::Locked(Access::Write)
            );
        }

        #[test]
        fn a_call_that_answers_returns_its_result() {
            let store = silent_store();
            assert_eq!(store.bounded("get", || Ok(7_u32)), Ok(7));
            assert_eq!(
                store.bounded("get", || Err::<u32, _>(SecretError::Locked(Access::Read))),
                Err(SecretError::Locked(Access::Read))
            );
        }

        #[test]
        fn a_hung_call_times_out_without_hanging_the_caller() {
            let store = silent_store();
            let started = Instant::now();
            let result = store.bounded("get", hung_call);
            assert_eq!(result, Err(SecretError::Timeout));
            assert!(started.elapsed() < Duration::from_secs(5));
        }

        #[test]
        fn a_timed_out_write_holds_later_writes_back() {
            let store = silent_store();
            assert_eq!(
                store.bounded_write("set", hung_call),
                Err(SecretError::Timeout)
            );
            assert!(store.write_hold.is_active());

            let started = Instant::now();
            let second: Result<(), SecretError> =
                store.bounded_write("set", || panic!("a silent service must not be asked again"));
            assert_eq!(second, Err(SecretError::Timeout));
            assert!(started.elapsed() < Duration::from_millis(20));
        }

        #[test]
        fn a_timed_out_read_holds_later_reads_back() {
            let store = silent_store();
            assert_eq!(
                store.bounded_read("get", hung_call),
                Err(SecretError::Timeout)
            );
            assert!(store.read_hold.is_active());

            let started = Instant::now();
            let second: Result<(), SecretError> =
                store.bounded_read("get", || panic!("a silent service must not be asked again"));
            assert_eq!(second, Err(SecretError::Timeout));
            assert!(started.elapsed() < Duration::from_millis(20));
        }

        #[test]
        fn writes_resume_after_the_cooldown() {
            let store = silent_store();
            assert_eq!(
                store.bounded_write("set", hung_call),
                Err(SecretError::Timeout)
            );
            store
                .write_hold
                .engage_until(Instant::now() - Duration::from_millis(1));
            assert_eq!(store.bounded_write("set", || Ok(())), Ok(()));
            assert!(!store.write_hold.is_active());
        }

        #[test]
        fn reads_resume_after_the_cooldown() {
            let store = silent_store();
            assert_eq!(
                store.bounded_read("get", hung_call),
                Err(SecretError::Timeout)
            );
            store
                .read_hold
                .engage_until(Instant::now() - Duration::from_millis(1));
            assert_eq!(store.bounded_read("get", || Ok(())), Ok(()));
            assert!(!store.read_hold.is_active());
        }

        #[test]
        fn reads_and_writes_are_held_separately() {
            let store = silent_store();
            assert_eq!(
                store.bounded_write("set", hung_call),
                Err(SecretError::Timeout)
            );
            assert_eq!(store.bounded_read("get", || Ok(1_u8)), Ok(1));

            let other = silent_store();
            assert_eq!(
                other.bounded_read("get", hung_call),
                Err(SecretError::Timeout)
            );
            assert_eq!(other.bounded_write("set", || Ok(2_u8)), Ok(2));
        }

        #[test]
        fn a_late_abandoned_write_does_not_lift_the_hold() {
            let store = silent_store();
            assert_eq!(
                store.bounded_write("set", || {
                    std::thread::sleep(Duration::from_millis(150));
                    Ok(())
                }),
                Err(SecretError::Timeout)
            );
            std::thread::sleep(Duration::from_millis(250));
            assert!(
                store.write_hold.is_active(),
                "the late write finished, the hold stays"
            );
        }

        #[test]
        fn a_silent_probe_holds_later_reads_back() {
            let store = silent_store();
            assert!(store.check_availability_with(|| {
                std::thread::sleep(Duration::from_secs(30));
                Ok(true)
            }));
            assert!(
                store.read_hold.is_active(),
                "a keyring that did not answer the probe must not stall every lookup"
            );
            let started = Instant::now();
            let read: Result<(), SecretError> =
                store.bounded_read("get", || panic!("a silent service must not be asked again"));
            assert_eq!(read, Err(SecretError::Timeout));
            assert!(started.elapsed() < Duration::from_millis(20));
            assert!(!store.write_hold.is_active(), "writes are not held");
        }

        #[test]
        fn a_silent_probe_keeps_the_store_available_and_a_failed_one_disables_it() {
            let store = silent_store();
            assert!(store.check_availability_with(|| {
                std::thread::sleep(Duration::from_secs(30));
                Ok(false)
            }));
            assert!(
                !store.check_availability_with(|| Err(SecretError::Platform("none".to_owned())))
            );
            assert!(store.check_availability_with(|| Ok(true)));
            assert!(!store.check_availability_with(|| Ok(false)));
        }
    }
}

#[cfg(target_os = "linux")]
pub use keyring_store::KeyringSecretStore;

/// The keyring store when the platform has one, else [`NoopSecretStore`].
/// Only Linux has a keyring store; elsewhere this is always the no-op store.
/// On Linux it probes the keyring, which can take up to 5 s: call it off the
/// UI thread.
#[must_use]
pub fn create_secret_store() -> Box<dyn SecretStore> {
    #[cfg(target_os = "linux")]
    {
        let store = KeyringSecretStore::new();
        if store.is_available() {
            return Box::new(store);
        }
    }
    Box::new(NoopSecretStore)
}

#[cfg(test)]
pub(crate) use fake::FakeSecretStore;

#[cfg(test)]
mod fake {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use secrecy::{ExposeSecret, SecretString};

    use super::{Access, SecretError, SecretStore};

    /// An in-memory store for tests, so none of them touches the real keyring.
    #[derive(Debug)]
    pub(crate) struct FakeSecretStore {
        entries: Mutex<HashMap<String, String>>,
        available: AtomicBool,
        fail_get: AtomicBool,
        fail_set: AtomicBool,
    }

    impl FakeSecretStore {
        pub(crate) fn new() -> Self {
            Self {
                entries: Mutex::new(HashMap::new()),
                available: AtomicBool::new(true),
                fail_get: AtomicBool::new(false),
                fail_set: AtomicBool::new(false),
            }
        }

        pub(crate) fn set_available(&self, available: bool) {
            self.available.store(available, Ordering::SeqCst);
        }

        pub(crate) fn set_fail_get(&self, fail: bool) {
            self.fail_get.store(fail, Ordering::SeqCst);
        }

        pub(crate) fn set_fail_set(&self, fail: bool) {
            self.fail_set.store(fail, Ordering::SeqCst);
        }

        /// How many passwords are stored.
        pub(crate) fn len(&self) -> usize {
            self.entries.lock().map_or(0, |entries| entries.len())
        }
    }

    impl SecretStore for FakeSecretStore {
        fn is_available(&self) -> bool {
            self.available.load(Ordering::SeqCst)
        }

        fn get(&self, key: &str) -> Result<Option<SecretString>, SecretError> {
            if self.fail_get.load(Ordering::SeqCst) {
                return Err(SecretError::Locked(Access::Read));
            }
            let entries = self.entries.lock().map_err(|_| SecretError::Timeout)?;
            Ok(entries
                .get(key)
                .map(|value| SecretString::from(value.clone())))
        }

        fn set(&self, key: &str, secret: &SecretString) -> Result<(), SecretError> {
            if !self.is_available() {
                return Err(SecretError::Unavailable);
            }
            if self.fail_set.load(Ordering::SeqCst) {
                return Err(SecretError::Locked(Access::Write));
            }
            let mut entries = self.entries.lock().map_err(|_| SecretError::Timeout)?;
            entries.insert(key.to_owned(), secret.expose_secret().to_owned());
            Ok(())
        }

        fn delete(&self, key: &str) -> Result<(), SecretError> {
            if !self.is_available() {
                return Err(SecretError::Unavailable);
            }
            let mut entries = self.entries.lock().map_err(|_| SecretError::Timeout)?;
            entries.remove(key);
            Ok(())
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use secrecy::ExposeSecret;

    use super::*;

    fn key(address: &str) -> String {
        server_secret_key(&ServerUri::parse(address).expect("a valid test address"))
    }

    fn password(text: &str) -> SecretString {
        SecretString::from(text.to_owned())
    }

    #[test]
    fn key_omits_the_default_port() {
        assert_eq!(
            key("sftp://bob@example.com/home/bob"),
            "fileflux:server:sftp://bob@example.com"
        );
        assert_eq!(
            key("sftp://bob@example.com:22"),
            key("sftp://bob@example.com")
        );
        assert_eq!(key("davs://h:443"), key("davs://h"),);
    }

    #[test]
    fn key_keeps_a_non_default_port() {
        assert_eq!(
            key("sftp://bob@example.com:2222/x"),
            "fileflux:server:sftp://bob@example.com:2222"
        );
    }

    #[test]
    fn key_of_smb_includes_the_share_but_not_the_path_below_it() {
        assert_eq!(
            key("smb://DOM;bob@nas/media/films/2024"),
            "fileflux:server:smb://DOM;bob@nas/media"
        );
        assert_eq!(key("smb://nas"), "fileflux:server:smb://nas");
    }

    #[test]
    fn key_without_user_has_no_at_sign() {
        assert_eq!(
            key("ftp://Files.Example.com/pub"),
            "fileflux:server:ftp://files.example.com"
        );
    }

    #[test]
    fn key_brackets_an_ipv6_host() {
        assert_eq!(
            key("sftp://bob@[fe80::1]:2222/"),
            "fileflux:server:sftp://bob@[fe80::1]:2222"
        );
        assert_eq!(key("davs://[::1]"), "fileflux:server:davs://[::1]");
    }

    #[test]
    fn noop_store_keeps_nothing() {
        let store = NoopSecretStore;
        assert!(!store.is_available());
        assert!(matches!(store.get("k"), Ok(None)));
        assert_eq!(
            store.set("k", &password("pw")),
            Err(SecretError::Unavailable)
        );
        assert_eq!(
            store.delete("k"),
            Err(SecretError::Unavailable),
            "a password that cannot be removed must not look removed"
        );
        assert!(matches!(store.get("k"), Ok(None)));
    }

    #[test]
    fn key_edges() {
        assert_eq!(key("dav://h:80"), "fileflux:server:dav://h");
        assert_eq!(key("dav://h"), key("dav://h:80"));
        assert_eq!(key("davs://h:8443"), "fileflux:server:davs://h:8443");
        assert_eq!(key("smb://nas/"), "fileflux:server:smb://nas");
        assert_eq!(
            key("smb://nas/media/a/b"),
            "fileflux:server:smb://nas/media"
        );
        assert_eq!(key("ftps://h:21"), "fileflux:server:ftps://h");
        assert_ne!(key("smb://nas:445"), key("smb://nas"));
    }

    #[test]
    fn fake_store_round_trips_and_deletes() {
        let store = FakeSecretStore::new();
        assert!(matches!(store.get("k"), Ok(None)));
        store.set("k", &password("pw")).expect("set");
        assert!(matches!(store.get("k"), Ok(Some(s)) if s.expose_secret() == "pw"));
        store.set("k", &password("pw2")).expect("replace");
        assert!(matches!(store.get("k"), Ok(Some(s)) if s.expose_secret() == "pw2"));
        store.delete("k").expect("delete");
        assert!(matches!(store.get("k"), Ok(None)));
        assert_eq!(
            store.delete("k"),
            Ok(()),
            "deleting a missing entry is fine"
        );
    }

    #[test]
    fn fake_store_failures_leave_the_entries_alone() {
        let store = FakeSecretStore::new();
        store.set("k", &password("pw")).expect("set");
        store.set_fail_set(true);
        assert_eq!(
            store.set("k", &password("new")),
            Err(SecretError::Locked(Access::Write))
        );
        store.set_fail_get(true);
        assert_eq!(
            store.get("k").err(),
            Some(SecretError::Locked(Access::Read))
        );
        store.set_fail_get(false);
        assert!(matches!(store.get("k"), Ok(Some(s)) if s.expose_secret() == "pw"));
        assert_eq!(store.len(), 1);
        store.set_available(false);
        assert!(!store.is_available());
    }

    #[test]
    fn error_messages_are_notices_without_passwords() {
        assert_eq!(
            SecretError::Locked(Access::Read).to_string(),
            "Could not read the password from the system keyring (it may be locked)"
        );
        assert_eq!(
            SecretError::Locked(Access::Write).to_string(),
            "Could not save the password to the system keyring (it may be locked)"
        );
        assert_eq!(
            SecretError::Timeout.to_string(),
            "The system keyring did not answer in time"
        );
        assert_eq!(
            SecretError::Unavailable.to_string(),
            "No system keyring is available"
        );
        assert_eq!(
            SecretError::Platform("boom".to_owned()).to_string(),
            "System keyring error: boom"
        );
    }

    #[test]
    fn a_password_is_saved_read_and_forgotten_by_account() {
        let store = FakeSecretStore::new();
        let uri = ServerUri::parse("sftp://bob@example.com/srv").expect("valid");
        let other_path = ServerUri::parse("sftp://bob@example.com/home").expect("valid");
        assert!(matches!(stored_password(&store, &uri), Ok(None)));
        remember_password(&store, &uri, &password("pw")).expect("saved");
        assert!(
            matches!(stored_password(&store, &other_path), Ok(Some(s)) if s.expose_secret() == "pw"),
            "one password per account, whatever the folder"
        );
        assert_eq!(forget_password(&store, &uri), Ok(()));
        assert!(matches!(stored_password(&store, &uri), Ok(None)));
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn forgetting_without_a_keyring_is_silent_and_other_failures_are_not() {
        let uri = ServerUri::parse("sftp://bob@example.com/").expect("valid");
        assert_eq!(forget_password(&NoopSecretStore, &uri), Ok(()));
        let store = FakeSecretStore::new();
        store.set_available(false);
        assert_eq!(forget_password(&store, &uri), Ok(()));

        struct Silent;
        impl SecretStore for Silent {
            fn is_available(&self) -> bool {
                true
            }
            fn get(&self, _: &str) -> Result<Option<SecretString>, SecretError> {
                Err(SecretError::Timeout)
            }
            fn set(&self, _: &str, _: &SecretString) -> Result<(), SecretError> {
                Err(SecretError::Timeout)
            }
            fn delete(&self, _: &str) -> Result<(), SecretError> {
                Err(SecretError::Timeout)
            }
        }
        assert_eq!(forget_password(&Silent, &uri), Err(SecretError::Timeout));
        assert_eq!(
            remember_password(&NoopSecretStore, &uri, &password("pw")),
            Err(SecretError::Unavailable)
        );
    }

    #[test]
    fn saving_and_forgetting_apply_in_order_and_report_the_step_that_failed() {
        let uri = ServerUri::parse("sftp://bob@example.com/srv").expect("valid");
        let store = FakeSecretStore::new();
        assert_eq!(
            apply_to_keyring(&store, &uri, Some(&password("pw")), false),
            Ok(())
        );
        assert!(matches!(stored_password(&store, &uri), Ok(Some(s)) if s.expose_secret() == "pw"));
        assert_eq!(apply_to_keyring(&store, &uri, None, true), Ok(()));
        assert_eq!(store.len(), 0);
        assert_eq!(apply_to_keyring(&NoopSecretStore, &uri, None, true), Ok(()));
        assert_eq!(
            apply_to_keyring(&NoopSecretStore, &uri, Some(&password("pw")), false),
            Err((Action::Save, SecretError::Unavailable))
        );
        store.set_fail_set(true);
        assert_eq!(
            apply_to_keyring(&store, &uri, Some(&password("pw")), true),
            Err((Action::Save, SecretError::Locked(Access::Write)))
        );
    }

    fn su(text: &str) -> ServerUri {
        ServerUri::parse(text).expect("valid")
    }

    fn edit<'a>(
        old: &'a ServerUri,
        new: &'a ServerUri,
        others: &'a [ServerUri],
        remember: bool,
        typed: Option<bool>,
    ) -> EditInput<'a> {
        EditInput {
            old,
            new,
            others,
            remember,
            touched: true,
            typed: typed.is_some(),
            typed_changed: typed == Some(true),
        }
    }

    #[test]
    fn an_edit_that_keeps_the_account_and_the_password_touches_nothing() {
        let (old, new) = (su("sftp://bob@h/a"), su("sftp://bob@h/b"));
        let plan = edit_plan(&edit(&old, &new, &[], true, Some(false)));
        assert_eq!(
            plan,
            EditPlan {
                password: PasswordOp::Keep,
                delete_old: false
            }
        );
        let plan = edit_plan(&edit(&old, &new, &[], true, None));
        assert_eq!(plan.password, PasswordOp::Keep);
    }

    #[test]
    fn a_changed_account_moves_the_password_and_drops_the_old_entry() {
        let (old, new) = (su("sftp://bob@h/a"), su("sftp://ann@h/a"));
        let store = FakeSecretStore::new();
        remember_password(&store, &old, &password("pw")).expect("saved");
        let input = edit(&old, &new, &[], true, None);
        let plan = edit_plan(&input);
        assert_eq!(
            plan,
            EditPlan {
                password: PasswordOp::Move,
                delete_old: true
            }
        );
        apply_edit(&store, &input, &plan, None).expect("moved");
        assert!(matches!(stored_password(&store, &new), Ok(Some(s)) if s.expose_secret() == "pw"));
        assert!(matches!(stored_password(&store, &old), Ok(None)));
    }

    #[test]
    fn the_old_entry_stays_while_another_saved_server_uses_the_account() {
        let (old, new) = (su("sftp://bob@h/a"), su("sftp://bob@other/a"));
        let others = [su("sftp://bob@h/b")];
        let store = FakeSecretStore::new();
        remember_password(&store, &old, &password("pw")).expect("saved");
        let input = edit(&old, &new, &others, true, None);
        let plan = edit_plan(&input);
        assert_eq!(
            plan,
            EditPlan {
                password: PasswordOp::Move,
                delete_old: false
            }
        );
        apply_edit(&store, &input, &plan, None).expect("copied");
        assert!(matches!(stored_password(&store, &new), Ok(Some(_))));
        assert!(
            matches!(stored_password(&store, &old), Ok(Some(_))),
            "still shared"
        );
    }

    #[test]
    fn a_typed_password_replaces_the_one_under_the_new_key() {
        let (old, new) = (su("sftp://bob@h/a"), su("smb://bob@h/a"));
        let store = FakeSecretStore::new();
        remember_password(&store, &old, &password("old")).expect("saved");
        let input = edit(&old, &new, &[], true, Some(true));
        let plan = edit_plan(&input);
        assert_eq!(plan.password, PasswordOp::Set);
        apply_edit(&store, &input, &plan, Some(&password("new"))).expect("saved");
        assert!(matches!(stored_password(&store, &new), Ok(Some(s)) if s.expose_secret() == "new"));
        assert!(matches!(stored_password(&store, &old), Ok(None)));
        let same_key = edit_plan(&edit(&old, &old, &[], true, Some(true)));
        assert_eq!(
            same_key.password,
            PasswordOp::Set,
            "a new password for the same account"
        );
        assert!(!same_key.delete_old);
    }

    #[test]
    fn unticking_remember_forgets_the_account_or_drops_the_old_entry() {
        let old = su("sftp://bob@h/a");
        let same = edit_plan(&edit(&old, &su("sftp://bob@h/b"), &[], false, None));
        assert_eq!(
            same,
            EditPlan {
                password: PasswordOp::Forget,
                delete_old: false
            }
        );
        let moved = edit_plan(&edit(&old, &su("sftp://ann@h/a"), &[], false, None));
        assert_eq!(
            moved,
            EditPlan {
                password: PasswordOp::Keep,
                delete_old: true
            }
        );
        let shared = [su("sftp://bob@h/z")];
        let kept = edit_plan(&edit(&old, &su("sftp://ann@h/a"), &shared, false, None));
        assert!(!kept.delete_old);
    }

    fn untouched<'a>(old: &'a ServerUri, new: &'a ServerUri) -> EditInput<'a> {
        EditInput {
            old,
            new,
            others: &[],
            remember: false,
            touched: false,
            typed: false,
            typed_changed: false,
        }
    }

    #[test]
    fn an_untouched_unticked_box_forgets_and_moves_nothing() {
        let old = su("sftp://bob@h/a");
        for new in ["sftp://bob@h/b", "sftp://ann@h/a"] {
            let new = su(new);
            let input = untouched(&old, &new);
            let plan = edit_plan(&input);
            assert_eq!(
                plan,
                EditPlan {
                    password: PasswordOp::Keep,
                    delete_old: false
                }
            );
            let store = FakeSecretStore::new();
            remember_password(&store, &old, &password("pw")).expect("saved");
            apply_edit(&store, &input, &plan, None).expect("nothing to do");
            assert!(
                matches!(stored_password(&store, &old), Ok(Some(_))),
                "{new}"
            );
            assert_eq!(store.len(), 1);
        }
    }

    #[test]
    fn an_edit_of_a_passwordless_server_deletes_nothing() {
        let (old, new) = (su("sftp://bob@h/a"), su("sftp://bob@h/b"));
        let plan = edit_plan(&untouched(&old, &new));
        assert_eq!(plan.password, PasswordOp::Keep);
        assert!(!plan.delete_old);
    }

    #[test]
    fn an_explicit_untick_still_forgets() {
        let (old, new) = (su("sftp://bob@h/a"), su("sftp://bob@h/b"));
        let input = EditInput {
            touched: true,
            ..untouched(&old, &new)
        };
        assert_eq!(edit_plan(&input).password, PasswordOp::Forget);
    }

    #[test]
    fn a_failed_read_during_a_move_changes_nothing() {
        let (old, new) = (su("sftp://bob@h/a"), su("sftp://ann@h/a"));
        let store = FakeSecretStore::new();
        remember_password(&store, &old, &password("pw")).expect("saved");
        store.set_fail_get(true);
        let input = edit(&old, &new, &[], true, None);
        let plan = edit_plan(&input);
        assert_eq!(
            apply_edit(&store, &input, &plan, None),
            Err((Action::Save, SecretError::Locked(Access::Read)))
        );
        store.set_fail_get(false);
        assert!(
            matches!(stored_password(&store, &old), Ok(Some(_))),
            "old entry kept"
        );
        assert!(matches!(stored_password(&store, &new), Ok(None)));
    }

    #[test]
    fn a_noop_store_forgets_without_an_error() {
        let old = su("sftp://bob@h/a");
        assert_eq!(forget_password(&NoopSecretStore, &old), Ok(()));
    }

    #[test]
    fn a_failed_write_leaves_the_old_entry_in_place() {
        let (old, new) = (su("sftp://bob@h/a"), su("sftp://ann@h/a"));
        let store = FakeSecretStore::new();
        remember_password(&store, &old, &password("pw")).expect("saved");
        store.set_fail_set(true);
        let input = edit(&old, &new, &[], true, None);
        let plan = edit_plan(&input);
        assert_eq!(
            apply_edit(&store, &input, &plan, None),
            Err((Action::Save, SecretError::Locked(Access::Write)))
        );
        store.set_fail_set(false);
        assert!(matches!(stored_password(&store, &old), Ok(Some(_))));
    }

    #[test]
    fn a_timeout_notice_does_not_claim_nothing_was_written() {
        let timeout = SecretError::Timeout;
        let save = failure_notice(Action::Save, &timeout);
        let forget = failure_notice(Action::Forget, &timeout);
        assert!(save.starts_with("The system keyring did not answer in time"));
        assert!(save.ends_with("may or may not have been saved"), "{save}");
        assert!(
            forget.ends_with("may or may not have been removed"),
            "{forget}"
        );
        let locked = SecretError::Locked(Access::Write);
        assert_eq!(failure_notice(Action::Save, &locked), locked.to_string());
    }

    #[test]
    fn a_password_is_not_shown_by_debug() {
        assert!(!format!("{:?}", password("hunter2")).contains("hunter2"));
    }
}
