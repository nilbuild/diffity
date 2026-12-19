import { Suspense, useEffect, useLayoutEffect, useRef } from 'react';
import { Outlet, useLocation, useSearchParams } from 'react-router';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useQueryClient } from '@tanstack/react-query';
import { getRepoPathOrNull, setRepoPath } from '../lib/api';
import * as tauri from '../lib/tauri';
import { isTauri } from '../lib/platform';
import { NavigationProgress, OpeningSkeleton, openingViewFor } from '../components/layout/skeleton';
import { endOpening } from '../lib/opening';
import { openQuickOpen } from '../features/palette/quick-open';
import { useRepoChange, useRepoEvents, useRepoNav, useRepoPath } from '../hooks/use-repo';
import { toast } from 'sonner';
import { useTheme } from '../hooks/use-theme';
import { ClaudeApprovalModal } from '../features/claude/claude-approval-modal';
import { RouteErrorBoundary } from './route-error-boundary';
import { CommentsPanel } from '../features/comments/comments-panel';
import { ClaudePanel } from '../features/claude/claude-panel';
import { NewTaskDialog } from '../features/tasks/new-task-dialog';
import { markTaskSeen, setTaskOpener, useTaskForPath } from '../features/tasks/tasks';
import { taskLocation } from '../features/tasks/task-menu';
import { toggleComments } from '../lib/ui-store';
import { PullRequestsDialog } from '../features/pr/pull-requests-dialog';
import { CheckoutGuardDialog } from '../features/pr/checkout-guard-dialog';
import { FeedbackDialog } from '../features/feedback/feedback-dialog';
import { StarPrompt } from '../features/feedback/star-prompt';
import { CommitDialog } from '../features/pr/commit-dialog';
import { CommandPalette } from '../features/palette/command-palette';
import { openPalette } from '../features/palette/palette-store';
import { openPullRequestIn, settleOpening } from '../features/pr/pr-checkout';
import { RailFrame } from '../components/layout/activity-rail';
import { activateRepoCache, rememberLocation, rememberTaskLocation } from '../lib/repo-locations';
import { useBranches, useGitHubPr, useGitStatus, useRememberBranchPr } from '../hooks/use-repo-state';
import { useUncommittedPaths } from '../components/layout/diff-context-bar';
import { useRepoThreads } from '../hooks/use-repo-threads';
import { useEditorNameState } from '../hooks/use-editor-name';

function repoName(repoPath: string) {
  return repoPath.split('/').filter(Boolean).pop() ?? 'repository';
}

function useWindowTitle(repoPath: string) {
  useEffect(() => {
    const name = repoPath.split('/').filter(Boolean).pop() ?? 'Diffity';
    document.title = name;
    if (!isTauri) {
      return;
    }
    getCurrentWindow().setTitle(name).catch(() => undefined);
  }, [repoPath]);
}

/** Checks out the PR a link opened (`?pr=`), once per navigation: the layout stays mounted across links and repos. */
function usePrCheckout() {
  const [params, setParams] = useSearchParams();
  const location = useLocation();
  const nav = useRepoNav();
  const pr = params.get('pr');
  const handled = useRef<string | null>(null);

  const files = location.pathname.endsWith('/tree');

  useEffect(() => {
    if (!pr || files || handled.current === location.key) {
      return;
    }
    handled.current = location.key;
    const next = new URLSearchParams(params);
    next.delete('pr');
    setParams(next, { replace: true });
    void openPullRequestIn(nav.repoPath, pr, nav);
  }, [pr, files, params, setParams, nav, location.key]);
}

function isTyping(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el) {
    return false;
  }
  return el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable;
}

/** ⌘R refreshes the repository's data in place; it never reloads the page or changes the view. */
function useRefreshShortcut() {
  const client = useQueryClient();

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.key.toLowerCase() !== 'r') {
        return;
      }
      event.preventDefault();
      useRepoChange.setState((state) => ({ tick: state.tick + 1 }));
      void client.invalidateQueries();
      toast('Refreshed', { duration: 1200 });
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [client]);
}

function usePaletteShortcuts() {
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.altKey) {
        return;
      }
      const key = event.key.toLowerCase();
      if (key === 'k' && !event.shiftKey) {
        event.preventDefault();
        openPalette('all');
        return;
      }
      if (key === 'p') {
        event.preventDefault();
        openPalette(event.shiftKey ? 'actions' : 'files');
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, []);
}

function useCommentsShortcut() {
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.key.toLowerCase() !== 'c' || event.metaKey || event.ctrlKey || event.altKey || isTyping(event.target)) {
        return;
      }
      if (document.querySelector('dialog[open]')) {
        return;
      }
      event.preventDefault();
      toggleComments();
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, []);
}

/**
 * Starts the queries every view reads (git status, branches, comments, the checked-out PR, uncommitted paths) while
 * the route itself is still suspended, so the page can decide what to show from complete data instead of filling in
 * piece by piece.
 */
function RepoPrefetch() {
  useGitStatus();
  useBranches();
  useRepoThreads();
  useGitHubPr();
  useUncommittedPaths();
  useRememberBranchPr();
  useEditorNameState();
  return null;
}

export function RepoLayout() {
  const repoPath = useRepoPath();
  const client = useQueryClient();
  const location = useLocation();
  const nav = useRepoNav();

  if (getRepoPathOrNull() !== repoPath) {
    setRepoPath(repoPath);
  }
  activateRepoCache(client, repoPath);

  useEffect(() => {
    rememberLocation(repoPath, location.pathname + location.search);
  }, [repoPath, location.pathname, location.search]);

  useLayoutEffect(() => {
    settleOpening(location.pathname, location.search);
  }, [location.pathname, location.search]);

  useTheme();
  useWindowTitle(repoPath);
  useRepoEvents(repoPath);
  usePrCheckout();
  useCommentsShortcut();
  useRefreshShortcut();
  usePaletteShortcuts();

  useEffect(() => {
    tauri.openRepo(repoPath).catch(() => undefined);
  }, [repoPath]);

  const task = useTaskForPath(repoPath);
  useEffect(() => {
    if (!task || task.state !== 'ready') {
      return;
    }
    // Only once you can actually see it: a round that lands while Diffity is in the background stays in "Needs you".
    const seen = () => document.hasFocus() && document.visibilityState === 'visible';
    if (seen()) {
      markTaskSeen(task);
      return;
    }
    const onFocus = () => {
      if (seen()) {
        markTaskSeen(task);
      }
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [task]);
  const navigateTo = nav.navigate;
  useEffect(() => {
    setTaskOpener((target) => navigateTo(taskLocation(target)));
  }, [navigateTo]);
  const taskParent = task?.repoPath ?? null;
  useEffect(() => {
    if (taskParent) {
      rememberTaskLocation(taskParent, location.pathname + location.search);
    }
  }, [taskParent, location.pathname, location.search]);

  return (
    <>
      <RepoPrefetch />
      <RailFrame>
        <div className="window-columns flex h-screen">
        <div className="flex-1 min-w-0 relative">
        <RouteErrorBoundary
          resetKey={location.pathname + location.search}
          actions={(reset, error) => {
            const code = tauri.isAppError(error) ? error.code : null;
            if (code === 'not_a_repo' || code === 'not_found') {
              return [{ label: 'Open another repository', primary: true, onClick: () => { reset(); openQuickOpen(); } }];
            }
            return [
              { label: 'Retry', primary: true, onClick: () => { void client.resetQueries(); reset(); } },
              { label: 'Uncommitted changes', onClick: () => { reset(); nav.toDiff('work'); } },
              { label: 'Browse files', onClick: () => { reset(); nav.toTree(); } },
              { label: 'Open another repository', onClick: () => { reset(); openQuickOpen(); } },
            ];
          }}
        >
          <Suspense
            fallback={
              <OpeningSkeleton
                repoName={repoName(repoPath)}
                view={openingViewFor(location.pathname)}
                diffRef={new URLSearchParams(location.search).get('ref') || 'work'}
                onCancel={() => {
                  endOpening();
                  const idx = (window.history.state as { idx?: number } | null)?.idx ?? 0;
                  if (idx > 0) {
                    window.history.back();
                    return;
                  }
                  nav.toWelcome();
                }}
              />
            }
          >
            <Outlet />
          </Suspense>
        </RouteErrorBoundary>
        <NavigationProgress />
        </div>
        <ClaudePanel />
        <CommentsPanel />
        </div>
      </RailFrame>
      <ClaudeApprovalModal />
      <PullRequestsDialog />
      <CheckoutGuardDialog />
      <CommitDialog />
      <FeedbackDialog />
      <StarPrompt />
      <CommandPalette />
      <NewTaskDialog />
    </>
  );
}
