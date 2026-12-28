//! Secret storage backed by the OS Keyring (Windows Credential Manager).
//!
//! `oauth_token` must only ever be persisted through [`SecretStore`]. It is never
//! written to SQLite, config files, cache files, or logs.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use keyring::Entry;

use crate::error::{Result, StorageError};

/// Keyring service name used for all RustCloud credentials.
pub const KEYRING_SERVICE: &str = "rustcloud";

/// Keyring account name holding the SoundCloud OAuth token.
pub const OAUTH_TOKEN_ACCOUNT: &str = "oauth_token";

/// Minimal abstraction over secret persistence so UI tests can use an in-memory store.
pub trait SecretStore {
    /// Reads a secret, returning `None` when no credential is stored.
    fn get_secret(&self, account: &str) -> Result<Option<String>>;

    /// Stores or replaces a secret.
    fn set_secret(&self, account: &str, secret: &str) -> Result<()>;

    /// Deletes a secret, returning `true` if a credential existed.
    fn delete_secret(&self, account: &str) -> Result<bool>;

    /// Reads the SoundCloud OAuth token from the OS Keyring-backed store.
    fn get_oauth_token(&self) -> Result<Option<String>> {
        self.get_secret(OAUTH_TOKEN_ACCOUNT)
    }

    /// Stores the SoundCloud OAuth token in the OS Keyring-backed store.
    fn set_oauth_token(&self, token: &str) -> Result<()> {
        self.set_secret(OAUTH_TOKEN_ACCOUNT, token)
    }

    /// Removes the SoundCloud OAuth token.
    fn delete_oauth_token(&self) -> Result<bool> {
        self.delete_secret(OAUTH_TOKEN_ACCOUNT)
    }
}

/// OS Keyring implementation storing credentials per service/account pair.
#[derive(Debug, Clone)]
pub struct KeyringStore {
    service: String,
}

impl KeyringStore {
    /// Creates a store using the default `rustcloud` keyring service.
    pub fn new() -> Self {
        Self {
            service: KEYRING_SERVICE.to_owned(),
        }
    }

    /// Creates a store using a custom keyring service name.
    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// Keyring service name used by this store.
    pub fn service(&self) -> &str {
        &self.service
    }

    fn entry(&self, account: &str) -> Result<Entry> {
        if account.is_empty() {
            return Err(StorageError::InvalidSecret(
                "account name must not be empty".to_owned(),
            ));
        }
        Entry::new(&self.service, account).map_err(|err| StorageError::Keyring(err.to_string()))
    }
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStore for KeyringStore {
    fn get_secret(&self, account: &str) -> Result<Option<String>> {
        let entry = self.entry(account)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }

    fn set_secret(&self, account: &str, secret: &str) -> Result<()> {
        if secret.is_empty() {
            return Err(StorageError::InvalidSecret(
                "secret value must not be empty".to_owned(),
            ));
        }
        let entry = self.entry(account)?;
        entry
            .set_password(secret)
            .map_err(|err| StorageError::Keyring(err.to_string()))
    }

    fn delete_secret(&self, account: &str) -> Result<bool> {
        let entry = self.entry(account)?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(err) => Err(StorageError::Keyring(err.to_string())),
        }
    }
}

/// In-memory [`SecretStore`] for tests and environments without an OS Keyring.
#[derive(Default)]
pub struct MemorySecretStore {
    entries: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    /// Creates an empty in-memory secret store.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock_entries(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, String>>> {
        self.entries
            .lock()
            .map_err(|_| StorageError::Keyring("secret store mutex poisoned".to_owned()))
    }
}

impl fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.entries.lock().map(|map| map.len()).unwrap_or(0);
        f.debug_struct("MemorySecretStore")
            .field("entries", &count)
            .finish()
    }
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, account: &str) -> Result<Option<String>> {
        if account.is_empty() {
            return Err(StorageError::InvalidSecret(
                "account name must not be empty".to_owned(),
            ));
        }
        Ok(self.lock_entries()?.get(account).cloned())
    }

    fn set_secret(&self, account: &str, secret: &str) -> Result<()> {
        if account.is_empty() {
            return Err(StorageError::InvalidSecret(
                "account name must not be empty".to_owned(),
            ));
        }
        if secret.is_empty() {
            return Err(StorageError::InvalidSecret(
                "secret value must not be empty".to_owned(),
            ));
        }
        self.lock_entries()?
            .insert(account.to_owned(), secret.to_owned());
        Ok(())
    }

    fn delete_secret(&self, account: &str) -> Result<bool> {
        if account.is_empty() {
            return Err(StorageError::InvalidSecret(
                "account name must not be empty".to_owned(),
            ));
        }
        Ok(self.lock_entries()?.remove(account).is_some())
    }
}
