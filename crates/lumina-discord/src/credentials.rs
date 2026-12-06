//! Where a credential is kept between runs.
//!
//! Credentials go to the operating system's credential store and nowhere else:
//! never a plain file, never the settings. This module only describes what a
//! store has to do ([`CredentialStore`]) and provides the one that keeps
//! nothing on disk ([`MemoryStore`]), for "do not remember me" and for tests.
//! The store backed by the operating system lives in the application, which is
//! the part that knows the platform.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use thiserror::Error;

use crate::{Access, Token};

/// Why a store could not do what was asked.
///
/// The text says what went wrong with the store, never what was in it.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum StoreError {
    /// There is no credential store to talk to, for example because no secret
    /// service is running.
    #[error("the credential store is not available: {0}")]
    Unavailable(String),
    /// The store refused, for example because the user denied access to it.
    #[error("the credential store refused the request: {0}")]
    Refused(String),
}

/// A place to keep one credential per [`Access`] tier.
///
/// Implementations must keep the credential in the operating system's
/// credential store (or, for [`MemoryStore`], in memory only), must not log it
/// and must not put it in a [`StoreError`].
pub trait CredentialStore {
    /// The credential kept for `access`, if any.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be read. Having no credential is
    /// `Ok(None)`, not an error.
    fn load(&self, access: Access) -> Result<Option<Token>, StoreError>;

    /// Keeps `token` for `access`, replacing any earlier one.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be written; nothing is kept then.
    fn save(&self, access: Access, token: &Token) -> Result<(), StoreError>;

    /// Forgets the credential for `access`. Forgetting one that is not there is
    /// not an error.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the store cannot be written.
    fn forget(&self, access: Access) -> Result<(), StoreError>;
}

/// A store that keeps credentials in memory until the program ends.
///
/// ```
/// use lumina_discord::{Access, CredentialStore, MemoryStore, Token};
///
/// let store = MemoryStore::default();
/// assert!(store.load(Access::Official).unwrap().is_none());
/// store.save(Access::Official, &Token::new("secret")).unwrap();
/// assert_eq!(store.load(Access::Official).unwrap().unwrap().expose(), "secret");
/// store.forget(Access::Official).unwrap();
/// assert!(store.load(Access::Official).unwrap().is_none());
/// ```
#[derive(Debug, Default)]
pub struct MemoryStore {
    tokens: Mutex<HashMap<Access, Token>>,
}

impl MemoryStore {
    /// Runs `action` on the map. A thread that panicked while holding the lock
    /// cannot leave the map half-updated (each change is one call), so a
    /// poisoned lock is still safe to use.
    fn with<R>(&self, action: impl FnOnce(&mut HashMap<Access, Token>) -> R) -> R {
        let mut tokens = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        action(&mut tokens)
    }
}

impl CredentialStore for MemoryStore {
    fn load(&self, access: Access) -> Result<Option<Token>, StoreError> {
        Ok(self.with(|tokens| tokens.get(&access).cloned()))
    }

    fn save(&self, access: Access, token: &Token) -> Result<(), StoreError> {
        self.with(|tokens| tokens.insert(access, token.clone()));
        Ok(())
    }

    fn forget(&self, access: Access) -> Result<(), StoreError> {
        self.with(|tokens| tokens.remove(&access));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(store: &impl CredentialStore, access: Access) -> Option<String> {
        store
            .load(access)
            .unwrap()
            .map(|token| token.expose().to_owned())
    }

    #[test]
    fn a_new_store_has_nothing() {
        let store = MemoryStore::default();
        assert_eq!(kept(&store, Access::Official), None);
        assert_eq!(kept(&store, Access::Session), None);
    }

    #[test]
    fn what_is_saved_comes_back() {
        let store = MemoryStore::default();
        store.save(Access::Official, &Token::new("one")).unwrap();
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("one"));
    }

    #[test]
    fn each_tier_has_its_own_slot() {
        let store = MemoryStore::default();
        store.save(Access::Official, &Token::new("bot")).unwrap();
        assert_eq!(kept(&store, Access::Session), None);
        store.save(Access::Session, &Token::new("me")).unwrap();
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("bot"));
        assert_eq!(kept(&store, Access::Session).as_deref(), Some("me"));
    }

    #[test]
    fn saving_again_replaces() {
        let store = MemoryStore::default();
        store.save(Access::Official, &Token::new("old")).unwrap();
        store.save(Access::Official, &Token::new("new")).unwrap();
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("new"));
    }

    #[test]
    fn forgetting_removes_only_that_tier_and_is_not_an_error_twice() {
        let store = MemoryStore::default();
        store.save(Access::Official, &Token::new("bot")).unwrap();
        store.save(Access::Session, &Token::new("me")).unwrap();
        store.forget(Access::Session).unwrap();
        store.forget(Access::Session).unwrap();
        assert_eq!(kept(&store, Access::Session), None);
        assert_eq!(kept(&store, Access::Official).as_deref(), Some("bot"));
    }

    #[test]
    fn debug_output_of_a_store_never_shows_a_credential() {
        let store = MemoryStore::default();
        store
            .save(Access::Official, &Token::new("hunter2-secret"))
            .unwrap();
        assert!(!format!("{store:?} {store:#?}").contains("hunter2-secret"));
    }

    #[test]
    fn a_store_survives_a_thread_that_panicked_while_using_it() {
        let store = std::sync::Arc::new(MemoryStore::default());
        store.save(Access::Official, &Token::new("kept")).unwrap();
        let other = std::sync::Arc::clone(&store);
        let result = std::thread::spawn(move || {
            other.with(|_| panic!("on purpose"));
        })
        .join();
        assert!(result.is_err());
        assert_eq!(kept(&*store, Access::Official).as_deref(), Some("kept"));
    }

    #[test]
    fn errors_describe_the_store_not_the_credential() {
        let error = StoreError::Unavailable("no secret service is running".to_owned());
        assert_eq!(
            error.to_string(),
            "the credential store is not available: no secret service is running"
        );
    }
}
