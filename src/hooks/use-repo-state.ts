import { useEffect, useMemo } from 'react';
import { useQuery } from '@tanstack/react-query';
import * as tauri from '../lib/tauri';
import { fetchCommits, fetchGitHubDetails, getRepoPath, getRepoPathOrNull, parseGitHubRemote, toGitHubDetails, type GitHubDetails } from '../lib/api';
import { forgeName, setGitlabHosts } from '../lib/forge';
import type { Branch, PullRequest } from '../lib/types';
import { prBaseFor, viewedPrNumber } from '../lib/pr-ref';
import { useCurrentViewRef } from './use-current-view';

export function gitStatusOptions() {
  return {
    queryKey: ['git-status'],
    queryFn: () => tauri.gitStatus(getRepoPath()),
    staleTime: 10_000,
    retry: false,
  } as const;
}

export function useGitStatus() {
  return useQuery(gitStatusOptions());
}

export function useRepoMeta() {
  return useQuery({
    queryKey: ['repo-meta'],
    queryFn: () => tauri.openRepo(getRepoPath()),
    staleTime: 30_000,
  });
}

export function useHasGitHubRemote(): boolean {
  return useGitHubRemote().hasRemote;
}

/** Whether origin is on GitHub; `pending` while the repository metadata that tells is still loading. */
export function useGitHubRemote(): { hasRemote: boolean; pending: boolean } {
  const { data, isPending } = useRepoMeta();
  // Subscribed so a self-hosted GitLab remote is recognised once glab has listed its hosts.
  useGitlabHosts();
  return { hasRemote: parseGitHubRemote(data?.remoteUrl ?? null) !== null, pending: isPending };
}

/** "GitHub" or "GitLab": where the open repository's pull requests live. */
export function useForgeName(): 'GitHub' | 'GitLab' {
  const { data } = useRepoMeta();
  useGitlabHosts();
  return forgeName(data?.remoteUrl ?? null);
}

/** GitLab instances the `glab` CLI is set up for; also teaches the remote parser about them. */
export function useGitlabHosts() {
  return useQuery({
    queryKey: ['gitlab-hosts'],
    queryFn: async () => {
      const hosts = await tauri.gitlabHosts().catch(() => []);
      setGitlabHosts(hosts.map((host) => host.host));
      return hosts;
    },
    staleTime: 5 * 60_000,
    retry: false,
  });
}

/** GitHub sign-in state; `signedOut` only once the check has answered, so a slow check never shows a sign-in prompt. */
export function useGitHubSignIn(): { signedIn: boolean; signedOut: boolean; pending: boolean } {
  const { data, isPending, isError } = useGitHubAuth();
  return { signedIn: !!data?.authenticated, signedOut: isError || (!!data && !data.authenticated), pending: isPending };
}

/** The sign-in pull requests of the open repository use (GitHub, or glab for a GitLab remote). */
export function useGitHubAuth() {
  const repoPath = getRepoPathOrNull();
  return useQuery({
    queryKey: ['forge-auth', repoPath],
    queryFn: () => tauri.forgeAuthStatus(repoPath),
    staleTime: 60_000,
    retry: false,
  });
}

/** The open pull request for the current branch (null when signed out, no GitHub remote or no PR). */
export function usePrNotOnDisk(ref: string | null | undefined): number | null {
  const number = viewedPrNumber(ref);
  const { details, loading } = useGitHubPr();
  if (number === null || loading || details?.prNumber === number) {
    return null;
  }
  return number;
}

export function useGitHubPr() {
  const { hasRemote, pending: remotePending } = useGitHubRemote();
  const status = useGitStatus();
  const branch = status.data?.branch ?? null;
  // Keyed by branch so a checkout (in the app or a terminal) never shows the previous branch's PR.
  const query = useQuery({
    queryKey: ['github-details', branch],
    queryFn: fetchGitHubDetails,
    enabled: hasRemote && !status.isPending,
    staleTime: 60_000,
    retry: false,
  });
  return { details: query.data ?? null, loading: remotePending || (hasRemote && (status.isPending || query.isLoading)), hasRemote };
}

export function useViewedPr(number: number | null) {
  return useQuery({
    queryKey: ['viewed-pr', number],
    queryFn: () => tauri.getPr(getRepoPath(), number ?? 0),
    enabled: number !== null,
    staleTime: 60_000,
    retry: false,
  });
}

export function useDiffPr(diffRef?: string | null): { details: GitHubDetails | null; loading: boolean; viewing: boolean } {
  const routeRef = useCurrentViewRef();
  const number = viewedPrNumber(diffRef === undefined ? routeRef : diffRef);
  const branchPr = useGitHubPr();
  const viewed = useViewedPr(number);
  const viewedDetails = useMemo(() => (viewed.data ? { ...toGitHubDetails(viewed.data), viewing: true } : null), [viewed.data]);
  if (number === null) {
    return { details: branchPr.details, loading: branchPr.loading, viewing: false };
  }
  return { details: viewedDetails, loading: viewed.isLoading, viewing: true };
}

const BRANCH_PR_KEY = 'diffity-branch-pr';
const DEFAULT_BRANCHES = new Set(['main', 'master', 'develop', 'trunk']);

function readBranchPrs(): Record<string, number> {
  try {
    return JSON.parse(localStorage.getItem(BRANCH_PR_KEY) ?? '{}') as Record<string, number>;
  } catch {
    return {};
  }
}

/**
 * Whether the checked-out branch probably has a pull request: it had one last time, or (never seen) it is a pushed
 * feature branch. Views then wait a little longer for GitHub before deciding what to show.
 */
export function expectsPullRequest(key: string, branch: string | null, upstream: string | null | undefined): boolean {
  const known = readBranchPrs()[key];
  if (known !== undefined) {
    return known > 0;
  }
  return !!branch && !!upstream && !DEFAULT_BRANCHES.has(branch);
}

export function rememberBranchPr(key: string, prNumber: number) {
  try {
    const stored = readBranchPrs();
    if (stored[key] === prNumber) {
      return;
    }
    stored[key] = prNumber;
    localStorage.setItem(BRANCH_PR_KEY, JSON.stringify(stored));
  } catch {
    return;
  }
}

/** Records whether the checked-out branch has a pull request once GitHub has answered, for `expectsPullRequest`. */
export function useRememberBranchPr() {
  const { details, loading, hasRemote } = useGitHubPr();
  const { data: auth } = useGitHubAuth();
  const { data: status } = useGitStatus();
  const key = status ? `${getRepoPath()}\n${status.branch ?? ''}` : null;
  const prNumber = details?.prNumber ?? 0;
  const known = !!key && hasRemote && !!auth?.authenticated && !loading;

  useEffect(() => {
    if (!known || !key) {
      return;
    }
    rememberBranchPr(key, prNumber);
  }, [known, key, prNumber]);
}

/** The PR lookup is still running for a branch that probably has one (see `expectsPullRequest`). */
export function usePrLookupExpected(): boolean {
  const { loading, hasRemote } = useGitHubPr();
  const { data: auth } = useGitHubAuth();
  const { data: status } = useGitStatus();
  const { pending: remotePending } = useGitHubRemote();
  if (!loading) {
    return false;
  }
  if (remotePending || !status) {
    return true;
  }
  return hasRemote && auth?.authenticated !== false && expectsPullRequest(`${getRepoPath()}\n${status.branch ?? ''}`, status.branch, status.upstream);
}

/** The checked-out PR is yours (you authored it), so review comments are notes for Claude rather than a GitHub review. */
export function useOwnPr(of?: GitHubDetails | null): boolean {
  const branchPr = useGitHubPr();
  const { data: auth } = useGitHubAuth();
  const details = of === undefined ? branchPr.details : of;
  const author = details?.pr?.author?.toLowerCase();
  const login = auth?.login?.toLowerCase();
  return !!author && !!login && author === login;
}

export function useBranches() {
  return useQuery({
    queryKey: ['branches'],
    queryFn: () => tauri.listBranches(getRepoPath()),
    staleTime: 30_000,
    retry: false,
  });
}

export function useWorktrees() {
  return useQuery({
    queryKey: ['worktrees'],
    queryFn: () => tauri.listWorktrees(getRepoPath()),
    staleTime: 30_000,
    retry: false,
  });
}

/** In a fork, `upstream` holds the real base; your fork's `origin` copy can be stale. */
const BASE_CANDIDATES = [
  'upstream/main', 'upstream/master', 'origin/main', 'origin/master', 'main', 'master',
  'upstream/develop', 'origin/develop', 'develop', 'upstream/trunk', 'origin/trunk', 'trunk',
];

export function guessBaseBranch(branches: Branch[], current: string | null): string | null {
  const names = new Set(branches.map((branch) => branch.name));
  for (const candidate of BASE_CANDIDATES) {
    if (!names.has(candidate)) {
      continue;
    }
    if (candidate === current || candidate === `origin/${current}` || candidate === `upstream/${current}`) {
      continue;
    }
    return candidate;
  }
  return null;
}

/** The trunk the current branch builds on: the PR base, else main/master (prefers `upstream`, then `origin`). */
export function useTrunkBranch(pr: Pick<PullRequest, 'baseRef' | 'baseRemote'> | null, current: string | null): string | null {
  const { data: branches } = useBranches();
  if (pr) {
    return prBaseFor(pr);
  }
  if (!branches) {
    return null;
  }
  return guessBaseBranch(branches, current);
}

/**
 * Base branch to compare the current branch against: the PR base, else the local branch it was built on (the one
 * below it in a stack), else the trunk. `pending` while the branch below is still being looked up.
 */
export function useBaseBranchState(pr: Pick<PullRequest, 'baseRef' | 'baseRemote'> | null, current: string | null): { base: string | null; trunk: string | null; pending: boolean } {
  const trunk = useTrunkBranch(pr, current);
  const lookup = !pr && !!trunk;
  const parent = useQuery({
    queryKey: ['branches', 'parent', trunk, current],
    queryFn: () => tauri.parentBranch(getRepoPath(), trunk ?? ''),
    enabled: lookup,
    staleTime: 30_000,
    retry: false,
  });
  if (!lookup) {
    return { base: trunk, trunk, pending: false };
  }
  if (parent.isPending) {
    return { base: null, trunk, pending: true };
  }
  return { base: parent.data ?? trunk, trunk, pending: false };
}

export function useBaseBranch(pr: Pick<PullRequest, 'baseRef' | 'baseRemote'> | null, current: string | null): string | null {
  return useBaseBranchState(pr, current).base;
}

export function useRecentCommits(count: number) {
  return useQuery({
    queryKey: ['commits', 'recent', count],
    queryFn: () => fetchCommits(0, count),
    staleTime: 10_000,
  });
}
