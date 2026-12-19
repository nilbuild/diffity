use crate::core::AppError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoSlug {
    pub owner: String,
    pub name: String,
}

impl RepoSlug {
    pub fn matches(&self, other: &RepoSlug) -> bool {
        self.owner.eq_ignore_ascii_case(&other.owner) && self.name.eq_ignore_ascii_case(&other.name)
    }

    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

const GITHUB_HOSTS: [&str; 3] = ["github.com", "www.github.com", "ssh.github.com"];

/// Splits a remote URL (`https://host/path`, `ssh://git@host:22/path`, `git@host:path`) into host and path.
pub fn split_remote_url(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let (host, path) = if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let authority = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
        let host = authority.split(':').next().unwrap_or(authority);
        (host.to_string(), path.to_string())
    } else {
        let rest = url.rsplit_once('@').map(|(_, r)| r).unwrap_or(url);
        let (host, path) = rest.split_once(':')?;
        (host.to_string(), path.to_string())
    };
    if host.is_empty() || host.contains('/') {
        return None;
    }
    Some((host.to_ascii_lowercase(), path))
}

pub fn parse_remote_url(url: &str) -> Option<RepoSlug> {
    let (host, path) = split_remote_url(url)?;
    if !GITHUB_HOSTS.contains(&host.as_str()) {
        return None;
    }
    slug_from_path(&path)
}

/// Where a repository's pull requests (or merge requests) live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Forge {
    Github,
    /// A GitLab instance, reached through `glab api --hostname <host>`.
    Gitlab { host: String },
}

impl Forge {
    pub fn gitlab_host(&self) -> Option<&str> {
        match self {
            Forge::Github => None,
            Forge::Gitlab { host } => Some(host),
        }
    }

    /// The ref a forge publishes for a pull request's head: `refs/pull/<n>/head` or `refs/merge-requests/<n>/head`.
    pub fn head_ref(&self, number: u64) -> String {
        match self {
            Forge::Github => format!("refs/pull/{number}/head"),
            Forge::Gitlab { .. } => format!("refs/merge-requests/{number}/head"),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Forge::Github => "GitHub",
            Forge::Gitlab { .. } => "GitLab",
        }
    }
}

/// Whether `host` is a GitLab instance: gitlab.com, a host glab is set up for, or one named like GitLab.
pub fn is_gitlab_host(host: &str, known: &[String]) -> bool {
    let host = host.to_ascii_lowercase();
    host == "gitlab.com" || known.iter().any(|k| k.eq_ignore_ascii_case(&host)) || host.split('.').next().is_some_and(|label| label.contains("gitlab"))
}

/// A GitLab project path (`group/sub/project`): the namespace is the slug's owner, the project its name.
pub fn gitlab_slug_from_path(path: &str) -> Option<RepoSlug> {
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.rsplit_once('/')?;
    if owner.is_empty() || name.is_empty() || path.split('/').any(|part| part.is_empty() || part == "-") {
        return None;
    }
    Some(RepoSlug { owner: owner.to_string(), name: name.to_string() })
}

/// The forge and repository behind a remote URL; `gitlab_hosts` are the hosts glab is set up for.
pub fn parse_forge_remote(url: &str, gitlab_hosts: &[String]) -> Option<(Forge, RepoSlug)> {
    if let Some(slug) = parse_remote_url(url) {
        return Some((Forge::Github, slug));
    }
    let (host, path) = split_remote_url(url)?;
    if !is_gitlab_host(&host, gitlab_hosts) {
        return None;
    }
    Some((Forge::Gitlab { host }, gitlab_slug_from_path(&path)?))
}

/// The repository path of any remote URL, whatever its host (for matching remotes against each other).
pub fn any_slug(url: &str) -> Option<RepoSlug> {
    let (_, path) = split_remote_url(url)?;
    gitlab_slug_from_path(&path)
}

/// `https://<host>/<group>/<project>/-/merge_requests/<n>` (scheme optional, trailing path allowed).
pub fn parse_mr_url(input: &str) -> Option<(String, PrRef)> {
    let input = input.trim();
    let rest = input.strip_prefix("https://").or_else(|| input.strip_prefix("http://")).unwrap_or(input);
    let (before, after) = rest.split_once("/-/merge_requests/")?;
    let (host, path) = before.split_once('/')?;
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    let number = digits.parse().ok()?;
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    Some((host.to_ascii_lowercase(), PrRef { slug: gitlab_slug_from_path(path)?, number }))
}

fn slug_from_path(path: &str) -> Option<RepoSlug> {
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(RepoSlug {
        owner: owner.to_string(),
        name: name.to_string(),
    })
}

pub fn not_github(remote: &str) -> AppError {
    AppError::new("not_github", format!("The `{remote}` remote is not a GitHub or GitLab repository"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrRef {
    pub slug: RepoSlug,
    pub number: u64,
}

pub fn parse_pr_url(input: &str) -> Option<PrRef> {
    let input = input.trim();
    let rest = input
        .strip_prefix("https://")
        .or_else(|| input.strip_prefix("http://"))
        .unwrap_or(input);
    let rest = rest
        .strip_prefix("www.github.com/")
        .or_else(|| rest.strip_prefix("github.com/"))?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if parts.next()? != "pull" {
        return None;
    }
    let number_part = parts.next()?;
    let digits: String = number_part.chars().take_while(|c| c.is_ascii_digit()).collect();
    let number = digits.parse().ok()?;
    if owner.is_empty() || name.is_empty() {
        return None;
    }
    Some(PrRef {
        slug: RepoSlug {
            owner: owner.to_string(),
            name: name.strip_suffix(".git").unwrap_or(name).to_string(),
        },
        number,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slug(o: &str, n: &str) -> Option<RepoSlug> {
        Some(RepoSlug {
            owner: o.into(),
            name: n.into(),
        })
    }

    #[test]
    fn parses_remote_forms() {
        assert_eq!(parse_remote_url("https://github.com/a/b.git"), slug("a", "b"));
        assert_eq!(parse_remote_url("https://github.com/a/b"), slug("a", "b"));
        assert_eq!(parse_remote_url("https://github.com/a/b/"), slug("a", "b"));
        assert_eq!(parse_remote_url("https://user:tok@github.com/a/b.git"), slug("a", "b"));
        assert_eq!(parse_remote_url("git@github.com:a/b.git"), slug("a", "b"));
        assert_eq!(parse_remote_url("ssh://git@github.com/a/b.git"), slug("a", "b"));
        assert_eq!(parse_remote_url("ssh://git@ssh.github.com:443/a/b.git"), slug("a", "b"));
        assert_eq!(parse_remote_url("git://github.com/a/b"), slug("a", "b"));
        assert_eq!(parse_remote_url("git@github.com:a/my.repo.git"), slug("a", "my.repo"));
    }

    #[test]
    fn rejects_non_github() {
        assert_eq!(parse_remote_url("git@gitlab.com:a/b.git"), None);
        assert_eq!(parse_remote_url("https://example.com/a/b"), None);
        assert_eq!(parse_remote_url("https://github.com/a"), None);
        assert_eq!(parse_remote_url("/local/path/repo"), None);
        assert_eq!(parse_remote_url(""), None);
    }

    #[test]
    fn parses_pr_urls() {
        let pr = parse_pr_url("https://github.com/o/r/pull/42").unwrap();
        assert_eq!(pr.number, 42);
        assert_eq!(pr.slug.full_name(), "o/r");
        assert_eq!(parse_pr_url("github.com/o/r/pull/7/files").unwrap().number, 7);
        assert_eq!(parse_pr_url("https://github.com/o/r/pull/9#discussion_r1").unwrap().number, 9);
        assert!(parse_pr_url("https://github.com/o/r/issues/9").is_none());
        assert!(parse_pr_url("42").is_none());
    }

    #[test]
    fn parses_gitlab_remotes_and_mr_urls() {
        let known = vec!["code.example.org".to_string()];
        let gitlab = |host: &str| Forge::Gitlab { host: host.into() };
        assert_eq!(parse_forge_remote("git@gitlab.com:group/sub/proj.git", &[]), Some((gitlab("gitlab.com"), RepoSlug { owner: "group/sub".into(), name: "proj".into() })));
        assert_eq!(parse_forge_remote("https://code.example.org/a/b", &known), Some((gitlab("code.example.org"), RepoSlug { owner: "a".into(), name: "b".into() })));
        assert_eq!(parse_forge_remote("ssh://git@gitlab-main.corp.example:2222/a/b.git", &[]).map(|(forge, _)| forge), Some(gitlab("gitlab-main.corp.example")));
        assert_eq!(parse_forge_remote("https://code.example.org/a/b", &[]), None);
        assert_eq!(parse_forge_remote("git@github.com:a/b.git", &known).map(|(forge, _)| forge), Some(Forge::Github));
        assert_eq!(parse_forge_remote("https://gitlab.com/onlyone", &[]), None);

        let (host, mr) = parse_mr_url("https://gitlab.com/group/sub/proj/-/merge_requests/12/diffs").unwrap();
        assert_eq!((host.as_str(), mr.slug.full_name().as_str(), mr.number), ("gitlab.com", "group/sub/proj", 12));
        assert!(parse_mr_url("https://gitlab.com/group/proj/-/issues/3").is_none());
        assert!(parse_mr_url("https://github.com/o/r/pull/42").is_none());
        assert_eq!(gitlab("gitlab.com").head_ref(7), "refs/merge-requests/7/head");
        assert_eq!(Forge::Github.head_ref(7), "refs/pull/7/head");
    }
}
