//! The access token and where it is kept.

use std::fmt;

use oo7::dbus;

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(text: impl Into<String>) -> Token {
        Token(text.into())
    }

    pub(super) fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Token(hidden)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// No keyring is running.
    Unavailable,
    /// The keyring is locked, and it wasn't unlocked when it asked.
    Locked,
    Failed(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            StoreError::Unavailable => f.write_str("No keyring is running."),
            StoreError::Locked => f.write_str("The keyring is locked."),
            StoreError::Failed(why) => write!(f, "The keyring can't be used: {why}"),
        }
    }
}

/// These wait, for as long as the keyring asks for its password.
pub trait TokenStore: Send + Sync {
    fn load(&self, server: &str) -> Result<Option<Token>, StoreError>;
    fn save(&self, server: &str, token: &Token) -> Result<(), StoreError>;
    fn delete(&self, server: &str) -> Result<(), StoreError>;
}

/// The keyring of the desktop.
pub struct Keyring;

fn labels(server: &str) -> [(&'static str, &str); 2] {
    [("app", "gitgui"), ("server", server)]
}

async fn unlocked() -> Result<oo7::Keyring, StoreError> {
    let keyring = oo7::Keyring::host()
        .await
        .map_err(|_| StoreError::Unavailable)?;
    keyring.unlock().await.map_err(explain)?;
    Ok(keyring)
}

fn explain(error: oo7::Error) -> StoreError {
    use dbus::{Error, ServiceError};
    match error {
        oo7::Error::DBus(Error::Dismissed | Error::Service(ServiceError::IsLocked(_))) => {
            StoreError::Locked
        }
        other => StoreError::Failed(other.to_string()),
    }
}

impl TokenStore for Keyring {
    fn load(&self, server: &str) -> Result<Option<Token>, StoreError> {
        async_io::block_on(async {
            let keyring = unlocked().await?;
            let items = keyring.search_items(&labels(server)).await;
            let Some(item) = items.map_err(explain)?.into_iter().next() else {
                return Ok(None);
            };
            let secret = item.secret().await.map_err(explain)?;
            Ok(String::from_utf8(secret.as_bytes().to_vec())
                .ok()
                .map(Token))
        })
    }

    fn save(&self, server: &str, token: &Token) -> Result<(), StoreError> {
        async_io::block_on(async {
            let label = format!("Gitea token for {server}");
            unlocked()
                .await?
                .create_item(&label, &labels(server), token.reveal(), true)
                .await
                .map_err(explain)
        })
    }

    fn delete(&self, server: &str) -> Result<(), StoreError> {
        async_io::block_on(async {
            let keyring = unlocked().await?;
            keyring.delete(&labels(server)).await.map_err(explain)
        })
    }
}

/// Stands in when there is no keyring.
pub struct SessionOnly;

impl TokenStore for SessionOnly {
    fn load(&self, _: &str) -> Result<Option<Token>, StoreError> {
        Err(StoreError::Unavailable)
    }

    fn save(&self, _: &str, _: &Token) -> Result<(), StoreError> {
        Err(StoreError::Unavailable)
    }

    fn delete(&self, _: &str) -> Result<(), StoreError> {
        Err(StoreError::Unavailable)
    }
}
