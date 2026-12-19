import { afterEach, describe, expect, it } from 'vitest';
import { cloneableUrl, forgeName, parseForgeRemote, parsePullRequestUrl, setGitlabHosts, wordsForUrl } from '../src/lib/forge';

afterEach(() => setGitlabHosts([]));

describe('parseForgeRemote', () => {
  it('reads GitHub remotes in every form', () => {
    expect(parseForgeRemote('git@github.com:a/b.git')).toEqual({ forge: 'github', host: 'github.com', owner: 'a', repo: 'b' });
    expect(parseForgeRemote('https://github.com/a/my.repo/')).toMatchObject({ owner: 'a', repo: 'my.repo' });
    expect(parseForgeRemote('ssh://git@ssh.github.com:443/a/b.git')).toMatchObject({ forge: 'github', owner: 'a', repo: 'b' });
    expect(parseForgeRemote('https://github.com/a')).toBeNull();
  });

  it('reads GitLab remotes with nested groups', () => {
    expect(parseForgeRemote('git@gitlab.com:group/sub/proj.git')).toEqual({ forge: 'gitlab', host: 'gitlab.com', owner: 'group/sub', repo: 'proj' });
    expect(parseForgeRemote('ssh://git@gitlab-main.corp.example:2222/a/b.git')).toMatchObject({ forge: 'gitlab', host: 'gitlab-main.corp.example' });
  });

  it('knows a self-hosted GitLab only once glab has listed it', () => {
    expect(parseForgeRemote('https://code.example.org/a/b')).toBeNull();
    setGitlabHosts(['Code.Example.org']);
    expect(parseForgeRemote('https://code.example.org/a/b')).toMatchObject({ forge: 'gitlab', owner: 'a', repo: 'b' });
    expect(parseForgeRemote(null)).toBeNull();
    expect(parseForgeRemote('/local/path')).toBeNull();
  });
});

describe('parsePullRequestUrl', () => {
  it('reads pull request and merge request links', () => {
    expect(parsePullRequestUrl('https://github.com/o/r/pull/42/files')).toEqual({ forge: 'github', host: 'github.com', owner: 'o', repo: 'r', number: 42, repoUrl: 'https://github.com/o/r' });
    expect(parsePullRequestUrl(' https://gitlab.example.org/g/sub/p/-/merge_requests/7/diffs ')).toEqual({
      forge: 'gitlab',
      host: 'gitlab.example.org',
      owner: 'g/sub',
      repo: 'p',
      number: 7,
      repoUrl: 'https://gitlab.example.org/g/sub/p',
    });
    expect(parsePullRequestUrl('https://gitlab.com/g/p/-/issues/7')).toBeNull();
    expect(parsePullRequestUrl('https://github.com/o/r')).toBeNull();
  });
});

describe('forgeName and cloneableUrl', () => {
  it('names the forge of a link or remote', () => {
    expect(forgeName('https://x.example/g/p/-/merge_requests/1')).toBe('GitLab');
    expect(forgeName('git@gitlab.com:g/p.git')).toBe('GitLab');
    expect(forgeName('https://github.com/o/r/pull/1')).toBe('GitHub');
    expect(forgeName(null)).toBe('GitHub');
  });

  it('offers to clone repository links only', () => {
    expect(cloneableUrl('https://gitlab.com/g/sub/p')).toBe('https://gitlab.com/g/sub/p');
    expect(cloneableUrl('git@gitlab.com:g/p.git')).toBe('git@gitlab.com:g/p.git');
    expect(cloneableUrl('https://gitlab.com/g/p/-/merge_requests/1')).toBeNull();
    expect(cloneableUrl('g/p')).toBeNull();
    expect(cloneableUrl('https://example.com/a/b')).toBeNull();
  });
});

describe('forge wording', () => {
  it('calls them merge requests on GitLab and pull requests on GitHub', () => {
    expect(wordsForUrl('git@gitlab.example.org:group/sub/project.git')).toMatchObject({ name: 'GitLab', pr: 'merge request', Prs: 'Merge requests', short: 'MR', sigil: '!' });
    expect(wordsForUrl('https://gitlab.com/group/project/-/merge_requests/4').short).toBe('MR');
    expect(wordsForUrl('https://github.com/owner/repo.git')).toMatchObject({ name: 'GitHub', pr: 'pull request', Prs: 'Pull requests', short: 'PR' });
    expect(wordsForUrl(null).pr).toBe('pull request');
  });
});
