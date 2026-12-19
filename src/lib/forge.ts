// Which forge (GitHub or GitLab) a remote or a pull request link belongs to.

export type ForgeKind = 'github' | 'gitlab';

export interface ForgeRemote {
  forge: ForgeKind;
  host: string;
  /** GitHub owner, or the GitLab namespace (`group/subgroup`). */
  owner: string;
  repo: string;
}

export interface PullRequestLink extends ForgeRemote {
  number: number;
  /** HTTPS URL of the repository, for cloning. */
  repoUrl: string;
}

const GITHUB_HOSTS = new Set(['github.com', 'www.github.com', 'ssh.github.com']);

/** Self-hosted GitLab instances the `glab` CLI is set up for, filled in once the app has asked. */
let gitlabHosts: string[] = [];

export function setGitlabHosts(hosts: string[]) {
  gitlabHosts = hosts.map((host) => host.toLowerCase());
}

/** gitlab.com, a host glab knows, or a host named like GitLab (`gitlab.example.org`, `gitlab-main.corp`). */
export function isGitlabHost(host: string): boolean {
  const lower = host.toLowerCase();
  return lower === 'gitlab.com' || gitlabHosts.includes(lower) || lower.split('.')[0].includes('gitlab');
}

function splitRemote(url: string): { host: string; path: string } | null {
  const trimmed = url.trim();
  const scheme = /^[a-z][a-z0-9+.-]*:\/\/(?:[^@/]+@)?([^/:]+)(?::\d+)?\/(.+)$/i.exec(trimmed);
  if (scheme) {
    return { host: scheme[1].toLowerCase(), path: scheme[2] };
  }
  const scp = /^(?:[^@/]+@)?([^/:]+):(.+)$/.exec(trimmed);
  return scp ? { host: scp[1].toLowerCase(), path: scp[2] } : null;
}

function splitPath(path: string): { owner: string; repo: string } | null {
  const parts = path.replace(/\/+$/, '').replace(/\.git$/, '').split('/');
  if (parts.length < 2 || parts.some((part) => !part)) {
    return null;
  }
  return { owner: parts.slice(0, -1).join('/'), repo: parts[parts.length - 1] };
}

export function parseForgeRemote(url: string | null): ForgeRemote | null {
  const remote = url ? splitRemote(url) : null;
  if (!remote) {
    return null;
  }
  const names = splitPath(remote.path);
  if (!names) {
    return null;
  }
  if (GITHUB_HOSTS.has(remote.host)) {
    return names.owner.includes('/') ? null : { forge: 'github', host: 'github.com', ...names };
  }
  return isGitlabHost(remote.host) ? { forge: 'gitlab', host: remote.host, ...names } : null;
}

/** A GitHub pull request or GitLab merge request link, with or without the scheme or a trailing `/files`. */
export function parsePullRequestUrl(input: string): PullRequestLink | null {
  const trimmed = input.trim();
  const github = /github\.com\/([^/\s]+)\/([^/\s]+)\/pull\/(\d+)/.exec(trimmed);
  if (github) {
    const repo = github[2].replace(/\.git$/, '');
    return { forge: 'github', host: 'github.com', owner: github[1], repo, number: Number(github[3]), repoUrl: `https://github.com/${github[1]}/${repo}` };
  }
  const gitlab = /^(?:https?:\/\/)?([^/\s]+\.[^/\s]+)\/([^\s]+?)\/-\/merge_requests\/(\d+)/.exec(trimmed);
  const names = gitlab ? splitPath(gitlab[2]) : null;
  if (!gitlab || !names) {
    return null;
  }
  const host = gitlab[1].toLowerCase();
  return { forge: 'gitlab', host, ...names, number: Number(gitlab[3]), repoUrl: `https://${host}/${gitlab[2]}` };
}

export function forgeOfUrl(url: string | null | undefined): ForgeKind {
  return url && (url.includes('/-/merge_requests/') || parseForgeRemote(url)?.forge === 'gitlab') ? 'gitlab' : 'github';
}

/** "GitHub" or "GitLab", for a pull request link or a remote URL. */
export function forgeName(url: string | null | undefined): 'GitHub' | 'GitLab' {
  return forgeOfUrl(url) === 'gitlab' ? 'GitLab' : 'GitHub';
}

/** A repository link that can be cloned: GitHub or GitLab, HTTPS or SSH, not a link to something inside it. */
export function cloneableUrl(input: string): string | null {
  const trimmed = input.trim();
  if (/\s/.test(trimmed) || trimmed.includes('/-/') || !/^(https?:\/\/|git@)/.test(trimmed)) {
    return null;
  }
  const remote = parseForgeRemote(trimmed);
  if (!remote) {
    return null;
  }
  return trimmed;
}

/** What a forge calls things: GitHub has pull requests, GitLab has merge requests. */
export interface ForgeWords {
  forge: ForgeKind;
  name: 'GitHub' | 'GitLab';
  /** "pull request" or "merge request". */
  pr: string;
  prs: string;
  /** Capitalised, for the start of a label. */
  Pr: string;
  Prs: string;
  /** "PR" or "MR". */
  short: string;
  shorts: string;
  /** What goes before a number: `#12` on GitHub, `!12` on GitLab. */
  sigil: '#' | '!';
}

const GITHUB_WORDS: ForgeWords = { forge: 'github', name: 'GitHub', pr: 'pull request', prs: 'pull requests', Pr: 'Pull request', Prs: 'Pull requests', short: 'PR', shorts: 'PRs', sigil: '#' };
const GITLAB_WORDS: ForgeWords = { forge: 'gitlab', name: 'GitLab', pr: 'merge request', prs: 'merge requests', Pr: 'Merge request', Prs: 'Merge requests', short: 'MR', shorts: 'MRs', sigil: '!' };

export function forgeWords(forge: ForgeKind): ForgeWords {
  return forge === 'gitlab' ? GITLAB_WORDS : GITHUB_WORDS;
}

/** The words for a pull request link or a remote URL. */
export function wordsForUrl(url: string | null | undefined): ForgeWords {
  return forgeWords(forgeOfUrl(url));
}
