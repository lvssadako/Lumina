//! What becomes of the token that lets Lumina sign in again.
//!
//! When Discord grants a sign-in it gives a refresh token. If the user asked to
//! stay signed in it goes to the credential store ([`Vault`]), and the next run
//! trades it for a new one; if not, any token an earlier run kept is removed. A
//! refresh token is good once: the one Discord gives back replaces it, so every
//! grant is kept (or not) the moment it arrives, before anything else is asked
//! with it.
//!
//! Every function here talks to the store, which can be slow (the system may ask
//! the user to unlock it), so they run on threads of their own and never on the
//! interface's. Their errors are words for the user, with no credential in them.

use std::fmt;
use std::future::Future;
use std::sync::Arc;

use lumina_discord::{Access, CredentialStore, Token};

use crate::blocking::in_thread;
use crate::os_store::OsStore;

/// A credential store that can be used from any thread.
pub(crate) type Vault = Arc<dyn CredentialStore + Send + Sync>;

/// What opening the credential store came to: the store, or words for the user
/// about why there is none. Printable, for it is carried by messages.
#[derive(Clone)]
pub(crate) struct Opened(pub Result<Vault, String>);

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Ok(_) => f.write_str("Opened(a credential store)"),
            Err(words) => write!(f, "Opened(no store: {words})"),
        }
    }
}

/// Opens the credential store of the system, off the interface thread: that can
/// mean waiting for the system's secret service to start.
pub(crate) fn open() -> impl Future<Output = Opened> {
    let work = in_thread("lumina-credential-store", || {
        OsStore::open()
            .map(|store| Arc::new(store) as Vault)
            .map_err(|error| {
                tracing::warn!(%error, "no credential store");
                format!("{error}")
            })
    });
    async move {
        Opened(
            work.await
                .unwrap_or_else(|| Err("the credential store could not be started".to_owned())),
        )
    }
}

/// The tier whose token a [`Keeper`] keeps unless told otherwise.
const ACCESS: Access = Access::Official;

/// What to do with the tokens a sign-in grants.
#[derive(Clone)]
pub(crate) struct Keeper {
    /// Where to keep them. `None` if the system has no store; the window says
    /// so and the sign-in lasts until Lumina closes.
    vault: Option<Vault>,
    /// Whether the user wants to stay signed in.
    keep: bool,
    /// Whose token it is: each tier has an entry of its own.
    access: Access,
}

impl Keeper {
    /// For the official tier.
    pub(crate) fn new(vault: Option<Vault>, keep: bool) -> Self {
        Self {
            vault,
            keep,
            access: ACCESS,
        }
    }

    /// For the session tier.
    pub(crate) fn session(vault: Option<Vault>, keep: bool) -> Self {
        Self {
            vault,
            keep,
            access: Access::Session,
        }
    }

    /// Whether a token is kept when one is granted: the user wants it and there
    /// is somewhere to put it.
    pub(crate) fn keeps(&self) -> bool {
        self.keep && self.vault.is_some()
    }

    /// A refresh token has just been granted: keeps it, or, if the user does
    /// not want to stay signed in, makes sure none is kept. `Some(words)` if the
    /// store failed.
    pub(crate) fn granted(&self, token: &Token) -> Option<String> {
        let vault = self.vault.as_deref()?;
        if self.keep {
            vault.save(self.access, token).err().map(|error| {
                tracing::warn!(%error, "could not keep the sign-in");
                format!(
                    "You are signed in, but Lumina could not keep the sign-in for next \
                     time: {error}."
                )
            })
        } else {
            vault.forget(self.access).err().map(|error| {
                tracing::warn!(%error, "could not forget an earlier sign-in");
                format!("Lumina could not remove the earlier saved sign-in: {error}.")
            })
        }
    }

    /// The token kept by an earlier run, if there is one. `Err` has words for
    /// the user.
    pub(crate) fn saved(&self) -> Result<Option<Token>, String> {
        let Some(vault) = self.vault.as_deref() else {
            return Ok(None);
        };
        vault.load(self.access).map_err(|error| {
            tracing::warn!(%error, "could not read the saved sign-in");
            format!("Lumina could not read the saved sign-in: {error}.")
        })
    }

    /// Removes the kept token, if there is one. `Err` has words for the user.
    pub(crate) fn forget(&self) -> Result<(), String> {
        let Some(vault) = self.vault.as_deref() else {
            return Ok(());
        };
        vault.forget(self.access).map_err(|error| {
            tracing::warn!(%error, "could not forget the saved sign-in");
            format!("Lumina could not remove the saved sign-in from the credential store: {error}.")
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use lumina_discord::{MemoryStore, StoreError};

    use super::*;

    /// A store that works like [`MemoryStore`] until told to fail, and says what
    /// it was asked.
    #[derive(Default)]
    pub(crate) struct Flaky {
        inner: MemoryStore,
        fail_with: Mutex<Option<StoreError>>,
        pub(crate) log: Mutex<Vec<&'static str>>,
    }

    impl Flaky {
        pub(crate) fn failing(error: StoreError) -> Self {
            let store = Self::default();
            *store.fail_with.lock().unwrap() = Some(error);
            store
        }

        fn check(&self, what: &'static str) -> Result<(), StoreError> {
            self.log.lock().unwrap().push(what);
            match self.fail_with.lock().unwrap().as_ref() {
                Some(StoreError::Unavailable(words)) => Err(StoreError::Unavailable(words.clone())),
                Some(StoreError::Refused(words)) => Err(StoreError::Refused(words.clone())),
                None => Ok(()),
            }
        }
    }

    impl CredentialStore for Flaky {
        fn load(&self, access: Access) -> Result<Option<Token>, StoreError> {
            self.check("load")?;
            self.inner.load(access)
        }

        fn save(&self, access: Access, token: &Token) -> Result<(), StoreError> {
            self.check("save")?;
            self.inner.save(access, token)
        }

        fn forget(&self, access: Access) -> Result<(), StoreError> {
            self.check("forget")?;
            self.inner.forget(access)
        }
    }

    fn keeper(store: &Arc<Flaky>, keep: bool) -> Keeper {
        let vault: Vault = Arc::clone(store) as Vault;
        Keeper::new(Some(vault), keep)
    }

    fn kept(store: &Flaky) -> Option<String> {
        store
            .inner
            .load(ACCESS)
            .unwrap()
            .map(|token| token.expose().to_owned())
    }

    #[test]
    fn a_granted_token_is_kept_when_the_user_wants_to_stay_signed_in() {
        let store = Arc::new(Flaky::default());
        assert_eq!(keeper(&store, true).granted(&Token::new("refresh-1")), None);
        assert_eq!(kept(&store).as_deref(), Some("refresh-1"));
        // The next grant replaces it: a refresh token is good once.
        assert_eq!(keeper(&store, true).granted(&Token::new("refresh-2")), None);
        assert_eq!(kept(&store).as_deref(), Some("refresh-2"));
    }

    #[test]
    fn a_user_who_does_not_want_to_stay_signed_in_keeps_nothing_and_loses_the_old_token() {
        let store = Arc::new(Flaky::default());
        store
            .inner
            .save(ACCESS, &Token::new("from-an-earlier-run"))
            .unwrap();
        assert_eq!(keeper(&store, false).granted(&Token::new("new")), None);
        assert_eq!(kept(&store), None);
    }

    #[test]
    fn without_a_store_nothing_is_kept_and_nothing_fails() {
        let keeper = Keeper::new(None, true);
        assert!(!keeper.keeps());
        assert_eq!(keeper.granted(&Token::new("refresh")), None);
        assert!(keeper.saved().unwrap().is_none());
        assert_eq!(keeper.forget(), Ok(()));
    }

    #[test]
    fn keeping_needs_both_the_wish_and_a_store() {
        let store = Arc::new(Flaky::default());
        assert!(keeper(&store, true).keeps());
        assert!(!keeper(&store, false).keeps());
        assert!(!Keeper::new(None, true).keeps());
    }

    #[test]
    fn a_store_that_fails_to_keep_says_so_without_the_token() {
        let store = Arc::new(Flaky::failing(StoreError::Unavailable(
            "the keyring is locked".to_owned(),
        )));
        let words = keeper(&store, true)
            .granted(&Token::new("the-refresh-secret"))
            .expect("a failure");
        assert!(words.contains("could not keep the sign-in"), "{words}");
        assert!(words.contains("locked"), "{words}");
        assert!(!words.contains("the-refresh-secret"), "{words}");
    }

    #[test]
    fn a_store_that_fails_to_forget_says_so() {
        let store = Arc::new(Flaky::failing(StoreError::Refused("denied".to_owned())));
        let words = keeper(&store, false)
            .granted(&Token::new("new"))
            .expect("a failure");
        assert!(words.contains("earlier saved sign-in"), "{words}");
        let words = keeper(&store, true).forget().unwrap_err();
        assert!(words.contains("denied"), "{words}");
    }

    #[test]
    fn the_saved_token_is_read_and_a_failure_to_read_it_is_words_not_a_panic() {
        let store = Arc::new(Flaky::default());
        assert!(keeper(&store, true).saved().unwrap().is_none());
        store.inner.save(ACCESS, &Token::new("saved")).unwrap();
        let token = keeper(&store, true).saved().unwrap().unwrap();
        assert_eq!(token.expose(), "saved");

        let broken = Arc::new(Flaky::failing(StoreError::Unavailable("no bus".to_owned())));
        let words = keeper(&broken, true).saved().unwrap_err();
        assert!(words.contains("no bus"), "{words}");
    }

    #[test]
    fn forgetting_removes_the_kept_token() {
        let store = Arc::new(Flaky::default());
        store.inner.save(ACCESS, &Token::new("saved")).unwrap();
        keeper(&store, true).forget().unwrap();
        assert_eq!(kept(&store), None);
        assert_eq!(keeper(&store, true).forget(), Ok(()), "twice is fine");
    }

    #[test]
    fn each_tier_keeps_and_forgets_only_its_own_token() {
        let store = Arc::new(Flaky::default());
        store
            .inner
            .save(Access::Official, &Token::new("official"))
            .unwrap();
        let vault: Vault = Arc::clone(&store) as Vault;
        let session = Keeper::session(Some(vault), true);

        assert!(session.saved().unwrap().is_none(), "not the official one");
        assert_eq!(session.granted(&Token::new("session")), None);
        assert_eq!(
            session.saved().unwrap().unwrap().expose(),
            "session",
            "kept under the session tier"
        );
        session.forget().unwrap();
        assert!(session.saved().unwrap().is_none());
        assert_eq!(
            store
                .inner
                .load(Access::Official)
                .unwrap()
                .unwrap()
                .expose(),
            "official",
            "the official token is untouched"
        );
    }
}
