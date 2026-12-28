import { useCallback, useEffect } from 'react';
import { useNavigate, useParams } from 'react-router';
import { create } from 'zustand';
import * as tauri from '../lib/tauri';
import { queryClient } from '../lib/query-client';
import { lastViewLocationFor } from '../lib/repo-locations';
import { setSidebarCollapsed } from '../lib/ui-store';
import { viewedPrNumber } from '../lib/pr-ref';
import { markPrSynced } from '../features/pr/pr-checkout';

function prOfQuery(search: string): number | null {
  return Number(new URLSearchParams(search).get('pr')) || null;
}

function viewedPrOnScreen(): number | null {
  const [pathname, search = ''] = window.location.hash.slice(1).split('?');
  if (pathname.endsWith('/tree')) {
    return prOfQuery(search);
  }
  if (pathname.endsWith('/diff')) {
    return viewedPrNumber(new URLSearchParams(search).get('ref'));
  }
  return null;
}

export function useRepoPath(): string {
  const params = useParams();
  return params.repo ?? '';
}

export function repoBase(repoPath: string) {
  return `/r/${encodeURIComponent(repoPath)}`;
}

export function useRepoNav() {
  const navigate = useNavigate();
  const repoPath = useRepoPath();
  const base = repoBase(repoPath);

  const toDiff = useCallback((ref: string, file?: string) => {
    const target = file ? `&view=files&file=${encodeURIComponent(file)}` : '';
    navigate(`${base}/diff?ref=${encodeURIComponent(ref)}${target}`);
  }, [navigate, base]);

  /** Changes as you left it: the same ref (commit, PR, compare), falling back to uncommitted changes. `view` opens its diff or its guide. */
  const toLastDiff = useCallback((view?: 'files' | 'guide') => {
    const location = lastViewLocationFor(repoPath, 'diff') ?? `${base}/diff?ref=work`;
    navigate(view ? `${location}${location.includes('?') ? '&' : '?'}view=${view}` : location);
  }, [navigate, repoPath, base]);

  /** Without a path, Files opens where you left it, with the sidebar showing; `line` scrolls a file to that line and marks it. */
  const toTree = useCallback((path?: string, type?: 'file' | 'dir', line?: number) => {
    const pr = viewedPrOnScreen();
    if (path === undefined) {
      setSidebarCollapsed(false);
      const last = lastViewLocationFor(repoPath, 'tree');
      if (last && prOfQuery(last.split('?')[1] ?? '') === pr) {
        navigate(last);
        return;
      }
    }
    const params = new URLSearchParams();
    if (pr !== null) {
      params.set('pr', String(pr));
    }
    if (path) {
      params.set('path', path);
    }
    if (type === 'file') {
      params.set('type', 'file');
    }
    if (type === 'file' && line) {
      params.set('line', String(line));
    }
    const query = params.toString();
    navigate(`${base}/tree${query ? `?${query}` : ''}`);
  }, [navigate, repoPath, base]);

  const toOverview = useCallback(() => {
    navigate(`${base}/overview`);
  }, [navigate, base]);

  const toHistory = useCallback((hash?: string, path?: string) => {
    const params = new URLSearchParams();
    if (hash) {
      params.set('commit', hash);
    }
    if (path) {
      params.set('path', path);
    }
    const query = params.toString();
    navigate(`${base}/history${query ? `?${query}` : ''}`);
  }, [navigate, base]);

  const toWelcome = useCallback(() => {
    navigate('/');
  }, [navigate]);

  return { repoPath, navigate, toDiff, toLastDiff, toTree, toOverview, toHistory, toWelcome };
}

interface RepoChangeState {
  tick: number;
}

export const useRepoChange = create<RepoChangeState>(() => ({ tick: 0 }));

export function useRepoEvents(repoPath: string) {
  useEffect(() => {
    let disposed = false;
    const unlisteners: (() => void)[] = [];
    const keep = (fn: () => void) => {
      if (disposed) {
        fn();
        return;
      }
      unlisteners.push(fn);
    };

    tauri.watchRepo(repoPath).catch(() => undefined);
    tauri
      .onRepoChanged((payload) => {
        if (payload.repoPath !== repoPath) {
          return;
        }
        useRepoChange.setState((state) => ({ tick: state.tick + 1 }));
        queryClient.invalidateQueries({ queryKey: ['overview'] });
        queryClient.invalidateQueries({ queryKey: ['commits'] });
        queryClient.invalidateQueries({ queryKey: ['git-status'] });
        queryClient.invalidateQueries({ queryKey: ['repo-meta'] });
        queryClient.invalidateQueries({ queryKey: ['branches'] });
        queryClient.invalidateQueries({ queryKey: ['worktrees'] });
        queryClient.invalidateQueries({ queryKey: ['repo-threads'] });
        queryClient.invalidateQueries({ queryKey: ['repo-info'] });
        queryClient.invalidateQueries({ queryKey: ['code-search', repoPath] });
      })
      .then(keep, () => undefined);
    tauri
      .onPrRefreshed((payload) => {
        if (payload.repoPath !== repoPath) {
          return;
        }
        markPrSynced(payload.repoPath, payload.number);
        queryClient.invalidateQueries({ queryKey: ['viewed-pr', payload.number] });
        queryClient.invalidateQueries({ queryKey: ['github-details'] });
      })
      .then(keep, () => undefined);
    tauri
      .onThreadsChanged((payload) => {
        queryClient.invalidateQueries({ queryKey: ['threads', payload.sessionId] });
        queryClient.invalidateQueries({ queryKey: ['reviews', payload.sessionId] });
        queryClient.invalidateQueries({ queryKey: ['guide', payload.sessionId] });
        queryClient.invalidateQueries({ queryKey: ['repo-threads'] });
      })
      .then(keep, () => undefined);

    return () => {
      disposed = true;
      for (const fn of unlisteners) {
        fn();
      }
      tauri.unwatchRepo(repoPath).catch(() => undefined);
    };
  }, [repoPath]);
}
