//! The access token and where it is kept.

use std::fmt;

use oo7::dbus::{Error, Item, Service, ServiceError};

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
    /// Whether there is a place to keep tokens. Never asks for a password.
    fn available(&self) -> bool;
    fn load(&self, server: &str) -> Result<Option<Token>, StoreError>;
    fn save(&self, server: &str, token: &Token) -> Result<(), StoreError>;
    fn delete(&self, server: &str) -> Result<(), StoreError>;
}

/// The keyring of the desktop.
pub struct Keyring;

fn labels(server: &str) -> [(&'static str, &str); 2] {
    [("app", "gitgui"), ("server", server)]
}

async fn service() -> Result<Service, StoreError> {
    Service::new().await.map_err(|_| StoreError::Unavailable)
}

/// The tokens saved for a server. Looking for one never sets up a keyring,
/// and only asks for its password if there is something to read.
async fn saved(server: &str) -> Result<Vec<Item>, StoreError> {
    let alias = Service::DEFAULT_COLLECTION;
    let keyring = service().await?.with_alias(alias).await.map_err(explain)?;
    let Some(keyring) = keyring else {
        return Ok(Vec::new());
    };
    let items = keyring.search_items(&labels(server)).await;
    let items = items.map_err(explain)?;
    if !items.is_empty() {
        keyring.unlock(None).await.map_err(explain)?;
    }
    Ok(items)
}

fn explain(error: Error) -> StoreError {
    match error {
        Error::Dismissed | Error::Service(ServiceError::IsLocked(_)) => StoreError::Locked,
        other => StoreError::Failed(other.to_string()),
    }
}

impl TokenStore for Keyring {
    fn available(&self) -> bool {
        async_io::block_on(service()).is_ok()
    }

    fn load(&self, server: &str) -> Result<Option<Token>, StoreError> {
        async_io::block_on(async {
            let Some(item) = saved(server).await?.into_iter().next() else {
                return Ok(None);
            };
            let secret = item.secret().await.map_err(explain)?;
            let text = String::from_utf8(secret.as_bytes().to_vec());
            Ok(text.ok().map(Token))
        })
    }

    fn save(&self, server: &str, token: &Token) -> Result<(), StoreError> {
        async_io::block_on(async {
            let keyring = service().await?.default_collection().await;
            let keyring = keyring.map_err(explain)?;
            keyring.unlock(None).await.map_err(explain)?;
            let label = format!("Gitea token for {server}");
            keyring
                .create_item(&label, &labels(server), token.reveal(), true, None)
                .await
                .map_err(explain)?;
            Ok(())
        })
    }

    fn delete(&self, server: &str) -> Result<(), StoreError> {
        async_io::block_on(async {
            for item in saved(server).await? {
                item.delete(None).await.map_err(explain)?;
            }
            Ok(())
        })
    }
}

/// Stands in when there is no keyring.
pub struct SessionOnly;

impl TokenStore for SessionOnly {
    fn available(&self) -> bool {
        false
    }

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
