//! The operating system's credential store.
//!
//! [`OsStore`] keeps a [`Token`] where the system keeps secrets: the Credential
//! Manager on Windows, the Keychain on macOS and the Secret Service (GNOME
//! Keyring, `KWallet`) on Linux. It is the one place a credential may be kept
//! between runs: never a plain file, never the settings.
//!
//! The systems' own stores come from the `keyring-core` family of crates; this
//! module only picks the right one, gives each tier its own entry and turns
//! their errors into [`StoreError`]s that say what went wrong with the store
//! and never what was in it.

use std::fmt;
use std::sync::Arc;

use keyring_core::{CredentialStore as Backend, Entry, Error as BackendError};
use lumina_discord::{Access, CredentialStore, StoreError, Token};

/// The name every entry is kept under, which is what the user sees in the
/// system's own credential manager.
const SERVICE: &str = "Lumina";

/// The name of the entry of a tier, so that the two never share a credential.
fn entry_name(access: Access) -> &'static str {
    match access {
        Access::Official => "discord-official",
        Access::Session => "discord-session",
    }
}

/// A credential store of the operating system.
pub(crate) struct OsStore {
    backend: Arc<Backend>,
}

impl fmt::Debug for OsStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsStore")
            .field("vendor", &self.backend.vendor())
            .finish()
    }
}

impl OsStore {
    /// The store of this system.
    ///
    /// # Errors
    ///
    /// [`StoreError::Unavailable`] if there is none: no Secret Service is
    /// running on Linux, or the system is not one that has a store.
    pub(crate) fn open() -> Result<Self, StoreError> {
        let backend = platform().map_err(|error| failed(&error))?;
        Ok(Self { backend })
    }

    #[cfg(test)]
    fn with_backend(backend: Arc<Backend>) -> Self {
        Self { backend }
    }

    fn entry(&self, access: Access) -> Result<Entry, StoreError> {
        Entry::new_in_store(&self.backend, SERVICE, entry_name(access)).map_err(|e| failed(&e))
    }
}

#[cfg(target_os = "linux")]
fn platform() -> Result<Arc<Backend>, BackendError> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

#[cfg(windows)]
fn platform() -> Result<Arc<Backend>, BackendError> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(target_os = "macos")]
fn platform() -> Result<Arc<Backend>, BackendError> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn platform() -> Result<Arc<Backend>, BackendError> {
    Err(BackendError::NotSupportedByStore(
        "this system has no credential store Lumina can use".to_owned(),
    ))
}

/// What a store's error means for Lumina. Only its `Display` text is used: the
/// errors that carry what was read (`BadEncoding`, `BadDataFormat`) print it
/// only in `Debug`, which must never be reached.
fn failed(error: &BackendError) -> StoreError {
    let words = error.to_string();
    match error {
        BackendError::NoStorageAccess(_)
        | BackendError::NoDefaultStore
        | BackendError::PlatformFailure(_)
        | BackendError::NotSupportedByStore(_) => StoreError::Unavailable(words),
        _ => StoreError::Refused(words),
    }
}

impl CredentialStore for OsStore {
    fn load(&self, access: Access) -> Result<Option<Token>, StoreError> {
        match self.entry(access)?.get_password() {
            Ok(secret) => Ok(Some(Token::new(secret))),
            Err(BackendError::NoEntry) => Ok(None),
            Err(error) => Err(failed(&error)),
        }
    }

    fn save(&self, access: Access, token: &Token) -> Result<(), StoreError> {
        self.entry(access)?
            .set_password(token.expose())
            .map_err(|error| failed(&error))
    }

    fn forget(&self, access: Access) -> Result<(), StoreError> {
        match self.entry(access)?.delete_credential() {
            Ok(()) | Err(BackendError::NoEntry) => Ok(()),
            Err(error) => Err(failed(&error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use keyring_core::mock;

    use super::*;

    fn backend() -> Arc<Backend> {
        mock::Store::new().unwrap()
    }

    fn store() -> OsStore {
        OsStore::with_backend(backend())
    }

    fn kept(store: &OsStore, access: Access) -> Option<String> {
        store
            .load(access)
            .unwrap()
            .map(|token| token.expose().to_owned())
    }

    /// Makes the next operation on `access`'s entry of `backend` fail.
    fn break_next(backend: &Arc<Backend>, access: Access, error: BackendError) {
        let entry = Entry::new_in_store(backend, SERVICE, entry_name(access)).unwrap();
        entry
            .as_any()
            .downcast_ref::<mock::Cred>()
            .expect("a mock entry")
            .set_error(error);
    }

    #[test]
    fn a_token_is_kept_and_read_back() {
        let store = store();
        assert_eq!(kept(&store, Access::Official), None, "nothing at first");
        store
            .save(Access::Official, &Token::new("refresh-secret"))
            .unwrap();
        assert_eq!(
            kept(&store, Access::Official).as_deref(),
            Some("refresh-secret")
        );
    }

    #[test]
    fn saving_again_replaces_the_token() {
        let store = store();
        store.save(Access::Official, &Token::new("first")).unwrap();
        store.save(Access::Official, &Token::new("second")).unwrap();
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("second"));
    }

    #[test]
    fn each_tier_has_its_own_entry() {
        let store = store();
        store
            .save(Access::Official, &Token::new("official"))
            .unwrap();
        assert_eq!(kept(&store, Access::Session), None);
        store.save(Access::Session, &Token::new("session")).unwrap();
        store.forget(Access::Session).unwrap();
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("official"));
        assert_ne!(
            entry_name(Access::Official),
            entry_name(Access::Session),
            "never the same entry"
        );
    }

    #[test]
    fn forgetting_removes_the_token_and_is_not_an_error_twice() {
        let store = store();
        store.save(Access::Official, &Token::new("gone")).unwrap();
        store.forget(Access::Official).unwrap();
        assert_eq!(kept(&store, Access::Official), None);
        store.forget(Access::Official).unwrap();
    }

    #[test]
    fn a_store_that_cannot_be_reached_is_unavailable() {
        let backend = backend();
        let store = OsStore::with_backend(Arc::clone(&backend));
        break_next(
            &backend,
            Access::Official,
            BackendError::NoStorageAccess("the keyring is locked".into()),
        );
        let error = store.load(Access::Official).unwrap_err();
        assert!(
            matches!(&error, StoreError::Unavailable(words) if words.contains("locked")),
            "{error:?}"
        );
        // The failure was once; the store works again.
        assert_eq!(kept(&store, Access::Official), None);
    }

    #[test]
    fn a_store_that_says_no_to_saving_changes_nothing() {
        let backend = backend();
        let store = OsStore::with_backend(Arc::clone(&backend));
        store.save(Access::Official, &Token::new("old")).unwrap();
        break_next(
            &backend,
            Access::Official,
            BackendError::PlatformFailure("write refused".into()),
        );
        let error = store
            .save(Access::Official, &Token::new("new"))
            .unwrap_err();
        assert!(matches!(error, StoreError::Unavailable(_)), "{error:?}");
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("old"));
    }

    #[test]
    fn a_failing_delete_is_reported() {
        let backend = backend();
        let store = OsStore::with_backend(Arc::clone(&backend));
        store.save(Access::Official, &Token::new("stay")).unwrap();
        break_next(
            &backend,
            Access::Official,
            BackendError::NoStorageAccess("denied".into()),
        );
        assert!(store.forget(Access::Official).is_err());
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("stay"));
    }

    #[test]
    fn errors_say_what_failed_and_never_what_was_stored() {
        let secret = b"the-refresh-secret".to_vec();
        for error in [
            BackendError::BadEncoding(secret.clone()),
            BackendError::BadDataFormat(secret.clone(), "not a token".into()),
            BackendError::Invalid("service".to_owned(), "empty".to_owned()),
            BackendError::TooLong("user".to_owned(), 10),
        ] {
            let StoreError::Refused(words) = failed(&error) else {
                panic!("expected a refusal for {error}");
            };
            assert!(!words.contains("the-refresh-secret"), "{words}");
            // Not even in the way it prints for the log.
            let printed = failed(&error).to_string();
            assert!(!printed.contains("the-refresh-secret"), "{printed}");
        }
    }

    #[test]
    fn the_system_not_having_a_store_is_unavailable_not_a_refusal() {
        for error in [
            BackendError::NoDefaultStore,
            BackendError::NotSupportedByStore("none".to_owned()),
            BackendError::NoStorageAccess("no bus".into()),
        ] {
            assert!(matches!(failed(&error), StoreError::Unavailable(_)));
        }
    }

    #[test]
    fn the_store_prints_as_a_store_and_never_as_a_credential() {
        let store = store();
        store
            .save(Access::Official, &Token::new("the-refresh-secret"))
            .unwrap();
        let printed = format!("{store:?}");
        assert!(printed.starts_with("OsStore"));
        assert!(!printed.contains("the-refresh-secret"));
    }

    #[test]
    fn this_system_either_has_a_store_or_says_it_does_not() {
        // Whatever the machine running the tests has, opening must not panic or
        // hang, and a failure must be the "unavailable" kind.
        match OsStore::open() {
            Ok(store) => assert!(format!("{store:?}").starts_with("OsStore")),
            Err(error) => assert!(
                matches!(error, StoreError::Unavailable(_)),
                "unexpected: {error:?}"
            ),
        }
    }
}
