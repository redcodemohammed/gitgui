//! Which Gitea repository a git remote points to.

use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoId {
    pub owner: String,
    pub name: String,
}

/// The address as typed, tidied up. `None` if it can't be a server.
pub fn server_address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    let url = match typed.contains("://") {
        true => Url::parse(typed),
        false => Url::parse(&format!("https://{typed}")),
    }
    .ok()?;
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    let usable = plain && is_web(&url) && url.host_str().is_some_and(|host| !host.is_empty());
    usable.then(|| url.as_str().trim_end_matches('/').to_string())
}

pub(super) fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// The repository, if the remote is on this server.
pub fn match_remote(server: &str, remote_url: &str) -> Option<RepoId> {
    let server = Url::parse(&server_address(server)?).ok()?;
    let host = server.host_str()?;
    if !remote_url.contains("://") {
        // user@host:owner/name
        let (address, path) = remote_url.split_once(':')?;
        let name = address.rsplit('@').next()?;
        return name.eq_ignore_ascii_case(host).then(|| repo(path))?;
    }
    let remote = Url::parse(remote_url).ok()?;
    if !remote.host_str()?.eq_ignore_ascii_case(host) {
        return None;
    }
    match remote.scheme() {
        "http" | "https" => {
            let default_ports = remote.port().is_none() && server.port().is_none();
            let same_port = remote.port_or_known_default() == server.port_or_known_default();
            let path = remote.path().strip_prefix(server.path())?;
            (default_ports || same_port).then(|| repo(path))?
        }
        // The SSH port has nothing to do with the web port.
        "ssh" | "git+ssh" | "ssh+git" => repo(remote.path()),
        _ => None,
    }
}

fn repo(path: &str) -> Option<RepoId> {
    let (owner, name) = path.trim_matches('/').split_once('/')?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    // Gitea allows nothing else, and these end up in addresses.
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (valid(owner) && valid(name)).then(|| RepoId {
        owner: owner.into(),
        name: name.into(),
    })
}
