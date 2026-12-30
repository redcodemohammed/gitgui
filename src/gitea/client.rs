//! Talks to the server. Every call waits, for ten seconds at most.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};
use url::Url;

use super::{RepoId, Token, remote};

const TIMEOUT: Duration = Duration::from_secs(10);
/// Servers may give fewer, and most give 50 at most.
const PAGE: usize = 50;
const PAGES: usize = 40;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    /// The branch, unless it is in a fork.
    pub branch: Option<String>,
    pub base: String,
    pub sha: String,
    /// Empty if it isn't a web address.
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checks {
    Passed,
    Failed,
    Running,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GiteaError {
    Unreachable(String),
    TokenRefused,
    NotFound,
    /// The server understood, and said no.
    Rejected(String),
    Unexpected(String),
}

impl fmt::Display for GiteaError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            GiteaError::Unreachable(why) => write!(f, "The server can't be reached: {why}"),
            GiteaError::TokenRefused => f.write_str(
                "Gitea refused the token. It may be wrong, expired or missing a permission.",
            ),
            GiteaError::NotFound => {
                f.write_str("Gitea can't find this repository, or the token can't read it.")
            }
            GiteaError::Rejected(why) | GiteaError::Unexpected(why) => f.write_str(why),
        }
    }
}

#[derive(Clone)]
pub struct Client {
    agent: Agent,
    server: String,
    token: Token,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Client({})", self.server)
    }
}

#[derive(Deserialize)]
struct Side {
    #[serde(rename = "ref", default)]
    name: String,
    #[serde(default)]
    sha: String,
    repo: Option<Repo>,
}

#[derive(Deserialize)]
struct Repo {
    id: u64,
}

#[derive(Deserialize)]
struct PullJson {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    html_url: String,
    head: Side,
    base: Side,
}

#[derive(Deserialize)]
struct Status {
    #[serde(default)]
    state: String,
    #[serde(default)]
    total_count: u64,
}

#[derive(Deserialize)]
struct Message {
    message: String,
}

impl From<PullJson> for Pull {
    fn from(it: PullJson) -> Pull {
        let id = |side: &Side| side.repo.as_ref().map(|repo| repo.id);
        let local = id(&it.head).is_some() && id(&it.head) == id(&it.base);
        let web = Url::parse(&it.html_url).is_ok_and(|url| remote::is_web(&url));
        Pull {
            number: it.number,
            title: it.title,
            branch: local.then_some(it.head.name),
            base: it.base.name,
            sha: it.head.sha,
            url: if web { it.html_url } else { String::new() },
        }
    }
}

impl Client {
    pub fn new(server: &str, token: Token) -> Client {
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .http_status_as_error(false)
            // A redirect could take the token to another server.
            .max_redirects(0)
            .user_agent("gitgui")
            .tls_config(tls)
            .build();
        Client {
            agent: config.into(),
            server: server.trim_end_matches('/').into(),
            token,
        }
    }

    /// Whether the server accepts the token, and shows this repository.
    pub fn check(&self, repo: Option<&RepoId>) -> Result<(), GiteaError> {
        let path = match repo {
            Some(repo) => repo_path(repo),
            None => "repos/search?limit=1".into(),
        };
        self.get::<serde_json::Map<_, _>>(&path).map(|_| ())
    }

    pub fn open_pulls(&self, repo: &RepoId) -> Result<Vec<Pull>, GiteaError> {
        let mut pulls = Vec::new();
        let mut seen = HashSet::new();
        for page in 1..=PAGES {
            let path = format!(
                "{}/pulls?state=open&limit={PAGE}&page={page}",
                repo_path(repo)
            );
            let found: Vec<PullJson> = self.get(&path)?;
            let before = pulls.len();
            pulls.extend(
                found
                    .into_iter()
                    .filter(|it| seen.insert(it.number))
                    .map(Pull::from),
            );
            if pulls.len() == before {
                break;
            }
        }
        Ok(pulls)
    }

    pub fn create_pull(
        &self,
        repo: &RepoId,
        head: &str,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<Pull, GiteaError> {
        let form = json!({"head": head, "base": base, "title": title, "body": body});
        let made: PullJson = self.send(&format!("{}/pulls", repo_path(repo)), Some(form))?;
        Ok(made.into())
    }

    /// `None` if nothing checks this commit, or the server doesn't have it.
    pub fn checks(&self, repo: &RepoId, sha: &str) -> Result<Option<Checks>, GiteaError> {
        let status: Status = match self.get(&format!("{}/commits/{sha}/status", repo_path(repo))) {
            Err(GiteaError::NotFound) => return Ok(None),
            other => other?,
        };
        if status.total_count == 0 {
            return Ok(None);
        }
        Ok(match status.state.as_str() {
            "success" | "warning" | "skipped" => Some(Checks::Passed),
            "failure" | "error" => Some(Checks::Failed),
            "pending" | "running" => Some(Checks::Running),
            _ => None,
        })
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, GiteaError> {
        self.send(path, None)
    }

    fn send<T: DeserializeOwned>(
        &self,
        path: &str,
        form: Option<serde_json::Value>,
    ) -> Result<T, GiteaError> {
        let token = self.token.reveal();
        if token.is_empty() || !token.chars().all(|c| c.is_ascii_graphic()) {
            return Err(GiteaError::TokenRefused);
        }
        let url = format!("{}/api/v1/{path}", self.server);
        let access = format!("token {token}");
        let sent = match form {
            Some(form) => self
                .agent
                .post(url)
                .header("Authorization", access)
                .header("Content-Type", "application/json")
                .send(form.to_string()),
            None => self.agent.get(url).header("Authorization", access).call(),
        };
        let unreachable = |error: ureq::Error| GiteaError::Unreachable(self.clean(error));
        let mut answer = sent.map_err(unreachable)?;
        let status = answer.status();
        if status.is_redirection() {
            let target = answer.headers().get("Location");
            let target = target
                .and_then(|it| Url::parse(it.to_str().ok()?).ok())
                .map(|it| format!(" to {}", it.origin().ascii_serialization()));
            return Err(GiteaError::Unexpected(self.clean(format!(
                "The server redirects{}. Connect to the address it uses.",
                target.unwrap_or_default()
            ))));
        }
        let body = answer.body_mut().read_to_vec().map_err(unreachable)?;
        let message = || {
            let said = serde_json::from_slice::<Message>(&body).ok();
            said.map(|it| self.clean(it.message))
                .filter(|it| !it.is_empty())
        };
        match status.as_u16() {
            200..=299 => serde_json::from_slice(&body).map_err(|_| {
                let text = "The server didn't answer the way Gitea does. Check the address.";
                GiteaError::Unexpected(text.into())
            }),
            401 | 403 => Err(GiteaError::TokenRefused),
            404 => Err(GiteaError::NotFound),
            409 | 422 => {
                Err(GiteaError::Rejected(message().unwrap_or_else(|| {
                    "Gitea said no without a reason.".into()
                })))
            }
            code => Err(GiteaError::Unexpected(match message() {
                Some(message) => format!("Gitea answered with error {code}: {message}"),
                None => format!("Gitea answered with error {code}."),
            })),
        }
    }

    /// Text from outside, short and without the token.
    fn clean(&self, text: impl fmt::Display) -> String {
        let text = text.to_string().replace(self.token.reveal(), "(hidden)");
        text.chars().take(300).collect()
    }
}

fn repo_path(repo: &RepoId) -> String {
    format!("repos/{}/{}", repo.owner, repo.name)
}
