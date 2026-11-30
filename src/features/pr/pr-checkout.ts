import { useEffect } from 'react';
import { useQuery } from '@tanstack/react-query';
import { toast } from 'sonner';
import type { NavigateFunction } from 'react-router';
import { create } from 'zustand';
import * as tauri from '../../lib/tauri';
import { toGitHubDetails } from '../../lib/api';
import { queryClient } from '../../lib/query-client';
import { repoInfoOptions } from '../../queries/info';
import { openSettingsAt } from '../../lib/ui-store';
import type { GitStatus, PullRequest, PullResult, StashResult, Task, ViewedPr } from '../../lib/types';
import { prBaseFor, prRefFor, prViewRefFor, viewedPrNumber } from '../../lib/pr-ref';
import { openRepoAt } from '../welcome/recent-repos';
import { runsOnCheckout, stopRun, useClaude } from '../claude/claude-runner';
import { sendChatMessage } from '../claude/chat-send';
import type { RunPick } from '../claude/model-setting';
import { openClaudeCard, openClaudePanel, type ClaudeCard } from '../claude/panel-store';
import { laneOf } from '../claude/run-queue';
import { TASKS_KEY, isPrTask, parentPathOf, taskForPath } from '../tasks/tasks';
import { openTask } from '../tasks/task-menu';

export interface ReturnPoint {
  branch: string | null;
  sha: string | null;
  stash: StashResult | null;
  prNumber: number;
  /** The branch the PR checkout landed on; a later checkout keeps this point only while still on it. */
  prBranch?: string | null;
}

export type CheckoutGuard =
  | { kind: 'checkout'; repoPath: string; input: string; label: string; status: GitStatus; viewing: boolean }
  | { kind: 'back'; repoPath: string; point: ReturnPoint; status: GitStatus }
  | { kind: 'branch'; repoPath: string; branch: string; status: GitStatus }
  | { kind: 'review'; repoPath: string; number: number; proceed: () => void }
  | { kind: 'worktree'; repoPath: string; input: string; number: number; task: Task; stayOn?: string }
  | { kind: 'agents'; repoPath: string; target: string; count: number; queued: number; editing: boolean; proceed: () => void };

/** What opening a pull request is doing, shown in place of the diff of the repository it runs in. */
export interface CheckoutProgress {
  repoPath: string;
  title: string;
  step: string;
  target?: string;
  from?: string | null;
}

interface CheckoutState {
  guard: CheckoutGuard | null;
  busy: string | null;
  progress: CheckoutProgress | null;
}

export const useCheckoutState = create<CheckoutState>(() => ({ guard: null, busy: null, progress: null }));

function shownRef(pathname: string, search: string): string | null {
  if (!pathname.endsWith('/diff')) {
    return null;
  }
  return new URLSearchParams(search).get('ref') || 'work';
}

function openWhenShown(target: string) {
  const progress = useCheckoutState.getState().progress;
  if (!progress) {
    return;
  }
  const [pathname, search = ''] = window.location.hash.slice(1).split('?');
  const from = shownRef(pathname, search);
  if (from === target) {
    useCheckoutState.setState({ progress: null });
    return;
  }
  useCheckoutState.setState({ progress: { ...progress, target, from } });
}

function stopOpening() {
  useCheckoutState.setState((state) => ({ busy: null, progress: state.progress?.target ? state.progress : null }));
}

export function settleOpening(pathname: string, search: string) {
  const progress = useCheckoutState.getState().progress;
  if (!progress?.target) {
    return;
  }
  const ref = shownRef(pathname, search);
  if (ref !== null && ref === progress.from) {
    return;
  }
  useCheckoutState.setState({ progress: null });
}

export function dismissGuard() {
  useCheckoutState.setState({ guard: null });
}

/** Agents read the checkout's files, so switching under them puts their comments on another branch's lines: ask first. */
function forgetBranchViews() {
  for (const key of ['repo-info', 'overview', 'tree-paths', 'tree-entries', 'tree-info', 'diff', 'edit-target']) {
    queryClient.removeQueries({ queryKey: [key], predicate: (query) => query.getObserversCount() === 0 });
    void queryClient.invalidateQueries({ queryKey: [key] });
  }
}

function agentsInTheWay(repoPath: string, target: string, proceed: () => void): boolean {
  const runs = runsOnCheckout(repoPath);
  if (runs.length === 0) {
    return false;
  }
  const running = runs.filter((run) => run.state === 'running');
  const count = running.length;
  const queued = runs.length - running.length;
  const editing = running.some((run) => laneOf(run.action.kind) === 'edit');
  useCheckoutState.setState({ guard: { kind: 'agents', repoPath, target, count, queued, editing, proceed } });
  return true;
}

type ToDiff = (ref: string) => void;

/** What a branch switch needs to move you: to a diff, or Home. */
export interface SwitchNav {
  toDiff: ToDiff;
  toOverview: () => void;
}

/**
 * Where you land after switching what's checked out. Home and Files stay put and refresh. A diff of the old branch
 * means nothing on the new one, so it moves to the new branch's uncommitted changes, or Home when there are none.
 */
async function landAfterSwitch(repoPath: string, nav: SwitchNav) {
  if (!window.location.hash.includes('/diff')) {
    return;
  }
  const status = await tauri.gitStatus(repoPath).catch(() => null);
  if (status && status.staged + status.unstaged + status.untracked > 0) {
    nav.toDiff('work');
    return;
  }
  nav.toOverview();
}

export { prBaseFor, prRefFor };

export function labelFor(input: string): string {
  const match = /\/pull\/(\d+)/.exec(input) ?? /^#?(\d+)$/.exec(input.trim());
  return match ? `#${match[1]}` : input.trim();
}

/** A GitHub PR URL or a plain number (`12`, `#12`). */
export function parsePrInput(input: string): string | null {
  const value = input.trim();
  if (/^#?\d+$/.test(value)) {
    return value.replace('#', '');
  }
  if (/github\.com\/[^/]+\/[^/]+\/pull\/\d+/.test(value)) {
    return value;
  }
  return null;
}

const returnKey = (repoPath: string) => `pr.return:${repoPath}`;

export async function loadReturnPoint(repoPath: string): Promise<ReturnPoint | null> {
  const raw = await tauri.getSetting(returnKey(repoPath)).catch(() => null);
  if (!raw) {
    return null;
  }
  try {
    return JSON.parse(raw) as ReturnPoint;
  } catch {
    return null;
  }
}

async function saveReturnPoint(repoPath: string, point: ReturnPoint | null) {
  await tauri.setSetting(returnKey(repoPath), point ? JSON.stringify(point) : '');
  queryClient.setQueryData(['pr-return', repoPath], point);
}

export function useReturnPoint(repoPath: string) {
  return useQuery({ queryKey: ['pr-return', repoPath], queryFn: () => loadReturnPoint(repoPath), staleTime: Infinity });
}

function hasTrackedChanges(status: GitStatus): boolean {
  return status.staged + status.unstaged > 0;
}

function describeStash(stash: StashResult | null): string | null {
  if (!stash?.sha) {
    return null;
  }
  return `Your changes are in git stash (“${stash.message}”).`;
}

interface CommentSyncState {
  syncing: Record<string, boolean>;
  syncedAt: Record<string, number>;
  /** Why the last sync failed, until one succeeds. */
  failed: Record<string, string>;
  /** Review threads pulled in by an automatic sync that the user has not looked at yet (Comments button dot). */
  fresh: number;
}

export const useCommentSync = create<CommentSyncState>(() => ({ syncing: {}, syncedAt: {}, failed: {}, fresh: 0 }));

export const AUTO_SYNC_INTERVAL = 60_000;

export function syncKey(repoPath: string, prNumber: number): string {
  return `${repoPath}#${prNumber}`;
}

export function clearFreshComments() {
  if (useCommentSync.getState().fresh === 0) {
    return;
  }
  useCommentSync.setState({ fresh: 0 });
}

function summarize(result: PullResult): string | null {
  const total = result.pulled + result.updated;
  if (total === 0 && result.skipped === 0) {
    return null;
  }
  if (total === 0) {
    return 'Review comments are up to date';
  }
  return `Pulled ${result.pulled} review thread${result.pulled === 1 ? '' : 's'}${result.updated ? `, updated ${result.updated}` : ''}`;
}

type PrTarget = Pick<PullRequest, 'number' | 'baseRef'> & { baseRemote?: string | null };

async function pullReviewThreads(repoPath: string, pr: PrTarget, ref: string = prRefFor(pr)): Promise<PullResult> {
  const key = syncKey(repoPath, pr.number);
  useCommentSync.setState((state) => ({ syncing: { ...state.syncing, [key]: true } }));
  try {
    const session = await tauri.getSession(repoPath, ref);
    const result = await tauri.pullReview(repoPath, session.id, pr.number);
    useCommentSync.setState((state) => {
      const failed = { ...state.failed };
      delete failed[key];
      return { syncedAt: { ...state.syncedAt, [key]: Date.now() }, failed };
    });
    queryClient.invalidateQueries({ queryKey: ['threads'] });
    queryClient.invalidateQueries({ queryKey: ['repo-threads'] });
    return result;
  } catch (error) {
    useCommentSync.setState((state) => ({ failed: { ...state.failed, [key]: tauri.errorMessage(error) } }));
    throw error;
  } finally {
    useCommentSync.setState((state) => ({ syncing: { ...state.syncing, [key]: false } }));
  }
}

/** Pulls the PR's review threads into its session; returns a short summary, or null when nothing came in. */
export async function pullPrComments(repoPath: string, pr: PrTarget, ref?: string): Promise<string | null> {
  return summarize(await pullReviewThreads(repoPath, pr, ref));
}

/** Manual sync ("Sync comments now"): always runs and reports the outcome in a toast. */
export async function syncPrCommentsNow(repoPath: string, pr: PrTarget, ref?: string) {
  if (useCommentSync.getState().syncing[syncKey(repoPath, pr.number)]) {
    return;
  }
  try {
    const summary = await pullPrComments(repoPath, pr, ref);
    toast.success(summary ?? 'No review comments on this pull request yet');
  } catch (error) {
    toast.error('Could not pull review comments', { description: tauri.errorMessage(error) });
  }
}

/**
 * Quiet background sync (opening the PR view, window focus): at most once a minute, new threads light the Comments
 * button. A failure shows on the sync rows ("Sync failed · Retry") rather than in a toast.
 */
export async function autoSyncPrComments(repoPath: string, pr: PrTarget, ref?: string) {
  const key = syncKey(repoPath, pr.number);
  const { syncing, syncedAt, failed } = useCommentSync.getState();
  if (syncing[key] || (!failed[key] && Date.now() - (syncedAt[key] ?? 0) < AUTO_SYNC_INTERVAL)) {
    return;
  }
  const result = await pullReviewThreads(repoPath, pr, ref).catch(() => null);
  if (!result || result.pulled === 0) {
    return;
  }
  useCommentSync.setState((state) => ({ fresh: state.fresh + result.pulled }));
}

export const PR_WORK_SETTING = 'pr.work';
export const PR_AUTO_WORKTREE_SETTING = 'pr.autoWorktree';
export type PrWorkMode = 'worktree' | 'checkout';

const WORK_MODE_KEY = ['pr-work-mode'];
const AUTO_WORKTREE_KEY = ['pr-auto-worktree'];

async function readWorkMode(): Promise<PrWorkMode> {
  const value = await tauri.getSetting(PR_WORK_SETTING).catch(() => null);
  if (value === 'worktree' || value === 'checkout') {
    return value;
  }
  const legacy = await tauri.getSetting('pr.open').catch(() => null);
  return legacy === 'checkout' ? 'checkout' : 'worktree';
}

export function usePrWorkMode() {
  const { data, isPending } = useQuery({ queryKey: WORK_MODE_KEY, queryFn: readWorkMode, staleTime: Infinity });
  const save = (value: PrWorkMode) => {
    queryClient.setQueryData(WORK_MODE_KEY, value);
    void tauri.setSetting(PR_WORK_SETTING, value).catch(() => undefined);
  };
  return { mode: data ?? 'worktree', pending: isPending, save };
}

export function useAutoWorktree() {
  const { data, isPending } = useQuery({
    queryKey: AUTO_WORKTREE_KEY,
    queryFn: () => tauri.getSetting(PR_AUTO_WORKTREE_SETTING).then((value) => value === '1').catch(() => false),
    staleTime: Infinity,
  });
  const save = (value: boolean) => {
    queryClient.setQueryData(AUTO_WORKTREE_KEY, value);
    void tauri.setSetting(PR_AUTO_WORKTREE_SETTING, value ? '1' : '0').catch(() => undefined);
  };
  return { always: data ?? false, pending: isPending, save };
}

type PrNav = { toDiff: ToDiff; navigate: NavigateFunction };

async function liveWorktree(repoPath: string, number: number): Promise<Task | null> {
  const tasks = await queryClient.fetchQuery({ queryKey: TASKS_KEY, queryFn: () => tauri.listTasks(null), staleTime: 30_000 }).catch(() => [] as Task[]);
  const parent = parentPathOf(tasks, repoPath);
  return tasks.find((task) => isPrTask(task) && task.prNumber === number && task.repoPath === parent && !task.archivedAt) ?? null;
}

async function prWorktreeAt(path: string): Promise<Task | null> {
  const tasks = await queryClient.fetchQuery({ queryKey: TASKS_KEY, queryFn: () => tauri.listTasks(null), staleTime: 0 }).catch(() => [] as Task[]);
  const clean = (value: string) => value.replace(/\/+$/, '');
  return tasks.find((task) => isPrTask(task) && !task.archivedAt && clean(task.path) === clean(path)) ?? null;
}

async function goToWorktree(task: Task, nav: PrNav): Promise<void> {
  toast.info(`#${task.prNumber} is open in its worktree`);
  await openTask(task, nav.navigate);
}

async function openLiveWorktree(repoPath: string, input: string, nav: PrNav): Promise<boolean> {
  const number = prNumberOf(labelFor(input));
  if (number === null) {
    return false;
  }
  const task = await liveWorktree(repoPath, number);
  if (!task) {
    return false;
  }
  await goToWorktree(task, nav);
  return true;
}

export async function openPullRequestIn(repoPath: string, input: string, nav: PrNav) {
  await viewPullRequest(repoPath, input, nav);
}

async function signedIn(action: string): Promise<boolean> {
  const auth = await tauri.githubAuthStatus().catch(() => null);
  if (auth?.authenticated) {
    return true;
  }
  toast.info(`Sign in to GitHub to ${action} pull requests`, {
    action: { label: 'Sign in to GitHub', onClick: () => openSettingsAt('github') },
  });
  return false;
}

export async function viewPullRequest(repoPath: string, input: string, nav: PrNav) {
  const label = labelFor(input);
  if (await openLiveWorktree(repoPath, input, nav)) {
    return;
  }
  if (!(await signedIn('open'))) {
    return;
  }
  const title = `Opening pull request ${label}`;
  useCheckoutState.setState({ busy: label, progress: { repoPath, title, step: 'Fetching its commits…' } });
  const id = toast.loading(`Opening pull request ${label}…`);
  try {
    const pr = await tauri.viewPr(repoPath, input);
    const checkedOut = await tauri.findPr(repoPath).catch(() => null);
    const ref = checkedOut?.number === pr.number ? prRefFor(checkedOut) : prViewRefFor(pr);
    queryClient.setQueryData(['viewed-pr', pr.number], pr);
    void queryClient.invalidateQueries();
    useCheckoutState.setState({ progress: { repoPath, title: `Opening pull request #${pr.number}`, step: 'Pulling review comments…' } });
    const pulled = await pullPrComments(repoPath, pr, ref).catch((error) => `Could not pull review comments: ${tauri.errorMessage(error)}`);
    openWhenShown(ref);
    nav.toDiff(ref);
    toast.success(`Opened #${pr.number}`, { id, description: pulled ? `${pulled}.` : undefined });
  } catch (error) {
    toast.error(`Could not open ${label}`, { id, description: tauri.errorMessage(error) });
  } finally {
    stopOpening();
  }
}

export function viewedPrsKey(repoPath: string) {
  return ['viewed-prs', repoPath];
}

const statesCheckedAt = new Map<string, number>();

export function useViewedPrs(repoPath: string, enabled = true, checkStates = false) {
  const query = useQuery({
    queryKey: viewedPrsKey(repoPath),
    queryFn: () => tauri.listViewedPrs(repoPath),
    enabled,
    staleTime: 30_000,
    retry: false,
  });

  useEffect(() => {
    if (!enabled || !checkStates || Date.now() - (statesCheckedAt.get(repoPath) ?? 0) < 5 * 60_000) {
      return;
    }
    statesCheckedAt.set(repoPath, Date.now());
    tauri.refreshViewedPrs(repoPath)
      .then((prs) => queryClient.setQueryData(viewedPrsKey(repoPath), prs))
      .catch(() => {});
  }, [repoPath, enabled, checkStates]);

  return query;
}

export function reviewEnded(pr: ViewedPr): 'Merged' | 'Closed' | null {
  if (pr.state === 'MERGED') {
    return 'Merged';
  }
  if (pr.state === 'CLOSED') {
    return 'Closed';
  }
  return null;
}

export async function openViewedReview(repoPath: string, pr: ViewedPr, nav: PrNav) {
  if (await openLiveWorktree(repoPath, `#${pr.number}`, nav)) {
    return;
  }
  const checkedOut = await tauri.findPr(repoPath).catch(() => null);
  if (checkedOut?.number === pr.number) {
    nav.toDiff(prRefFor(checkedOut));
    return;
  }
  if (!pr.baseRef) {
    void viewPullRequest(repoPath, `#${pr.number}`, nav);
    return;
  }
  nav.toDiff(prViewRefFor(pr));
}

export function useMergeLeftoverReview(repoPath: string, viewed: ViewedPr[] | undefined, checkedOut: number | null) {
  const leftover = checkedOut !== null && viewed?.some((pr) => pr.number === checkedOut) ? checkedOut : null;

  useEffect(() => {
    if (leftover === null || reviewRunning(repoPath, leftover)) {
      return;
    }
    void tauri.adoptViewedPr(repoPath, leftover)
      .then((moved) => {
        if (moved) {
          void queryClient.invalidateQueries();
        }
      })
      .catch(() => undefined);
  }, [repoPath, leftover]);
}

export function reviewRunning(repoPath: string, number: number): boolean {
  return useClaude.getState().runs.some((run) => run.context.repoPath === repoPath && viewedPrNumber(run.ref) === number);
}

export async function closeReview(repoPath: string, number: number, onClosed?: () => void) {
  if (reviewRunning(repoPath, number)) {
    toast.error(`An agent is still working on #${number}`, { description: 'Stop it first, then close the review.' });
    return;
  }
  try {
    await tauri.closeViewedPr(repoPath, number);
    onClosed?.();
    await queryClient.invalidateQueries();
    toast.success(`Closed #${number}`, { description: 'Your comments are kept. Open it again any time.' });
  } catch (error) {
    toast.error(`Could not close #${number}`, { description: tauri.errorMessage(error) });
  }
}

/**
 * Checks out a PR in `repoPath`, or opens the worktree that already has its branch checked out. `stayOn` keeps the
 * diff on that view afterwards; a viewed PR's review moves onto the branch and opens there.
 */
export async function checkoutPullRequest(repoPath: string, input: string, nav: PrNav, stayOn?: string) {
  const label = labelFor(input);
  const before = await tauri.gitStatus(repoPath).catch(() => null);
  if (before && hasTrackedChanges(before)) {
    useCheckoutState.setState({ guard: { kind: 'checkout', repoPath, input, label, status: before, viewing: !!stayOn } });
    return;
  }
  if (agentsInTheWay(repoPath, `pull request ${label}`, () => void checkoutPullRequest(repoPath, input, nav, stayOn))) {
    return;
  }
  if (!(await signedIn('check out'))) {
    return;
  }
  const title = `Opening pull request ${label}`;
  useCheckoutState.setState({ guard: null, busy: label, progress: { repoPath, title, step: 'Checking out its branch…' } });
  const id = toast.loading(`Checking out pull request ${label}…`);
  try {
    const existing = await loadReturnPoint(repoPath);
    const repo = await tauri.openRepo(repoPath);
    const pr = await tauri.checkoutPr(repoPath, input);
    forgetBranchViews();
    const adopted = !reviewRunning(repoPath, pr.number) && (await tauri.adoptViewedPr(repoPath, pr.number).catch(() => false));
    const landed = await tauri.gitStatus(repoPath).catch(() => null);
    const keep = existing?.prBranch && existing.prBranch === repo.branch ? existing : null;
    const point: ReturnPoint = keep ?? { branch: repo.branch, sha: repo.headSha, stash: null, prNumber: pr.number };
    point.prNumber = pr.number;
    point.prBranch = landed?.branch ?? null;
    await saveReturnPoint(repoPath, point);
    queryClient.setQueryData(['github-details', landed?.branch ?? null], toGitHubDetails(pr));
    queryClient.invalidateQueries();
    toast.loading(`Pulling review comments for #${pr.number}…`, { id });
    useCheckoutState.setState({ progress: { repoPath, title: `Opening pull request #${pr.number}`, step: 'Pulling review comments…' } });
    const target = stayOn && !(adopted && viewedPrNumber(stayOn) === pr.number) ? stayOn : prRefFor(pr);
    const pulled = await pullPrComments(repoPath, pr, target).catch((error) => `Could not pull review comments: ${tauri.errorMessage(error)}`);
    await queryClient.fetchQuery({ ...repoInfoOptions(target), staleTime: 0 }).catch(() => null);
    openWhenShown(target);
    nav.toDiff(target);
    toast.success(`Checked out #${pr.number}`, { id, description: pulled ? `${pulled}.` : undefined });
  } catch (error) {
    if (tauri.isAppError(error) && error.code === 'dirty') {
      toast.dismiss(id);
      const fresh = await tauri.gitStatus(repoPath);
      useCheckoutState.setState({ guard: { kind: 'checkout', repoPath, input, label, status: fresh, viewing: !!stayOn } });
      return;
    }
    if (tauri.isAppError(error) && error.code === 'in_worktree') {
      const held = await prWorktreeAt(error.message);
      if (held) {
        toast.dismiss(id);
        useCheckoutState.setState({ guard: { kind: 'worktree', repoPath, input, number: held.prNumber ?? prNumberOf(label) ?? 0, task: held, stayOn } });
        return;
      }
      toast.info(`Opening the worktree of ${label}`, { id });
      void openRepoAt(error.message, nav.navigate, { extra: { pr: input } });
      return;
    }
    toast.error(`Could not check out ${label}`, { id, description: tauri.errorMessage(error) });
  } finally {
    stopOpening();
  }
}

export function prNumberOf(label: string): number | null {
  const match = /\d+/.exec(label);
  return match ? Number(match[0]) : null;
}

function reviewRunsOf(repoPath: string, number: number) {
  return useClaude.getState().runs.filter((run) => run.context.repoPath === repoPath && viewedPrNumber(run.ref) === number);
}

async function stopReviewRuns(repoPath: string, number: number) {
  await Promise.all(reviewRunsOf(repoPath, number).map((run) => stopRun(run.id)));
  await new Promise<void>((resolve) => {
    let unsubscribe = () => {};
    const finish = () => {
      clearTimeout(timer);
      unsubscribe();
      resolve();
    };
    const timer = setTimeout(finish, 10_000);
    unsubscribe = useClaude.subscribe(() => {
      if (reviewRunsOf(repoPath, number).length === 0) {
        finish();
      }
    });
    if (reviewRunsOf(repoPath, number).length === 0) {
      finish();
    }
  });
}

export interface OpenWorktreeOptions {
  stopped?: boolean;
  auto?: boolean;
  draft?: { text: string; pick: RunPick; clear: () => void };
  card?: ClaudeCard;
}

export async function openPrWorktree(repoPath: string, number: number, nav: PrNav, options: OpenWorktreeOptions = {}): Promise<boolean> {
  const { stopped = false, auto = false, draft, card } = options;
  const label = `#${number}`;
  if (!stopped && reviewRunning(repoPath, number)) {
    const proceed = () => {
      useCheckoutState.setState({ guard: null });
      void stopReviewRuns(repoPath, number).then(() => openPrWorktree(repoPath, number, nav, { ...options, stopped: true }));
    };
    useCheckoutState.setState({ guard: { kind: 'review', repoPath, number, proceed } });
    return false;
  }
  if (!(await signedIn('open'))) {
    return false;
  }
  useCheckoutState.setState({
    guard: null,
    busy: label,
    progress: { repoPath, title: `Opening ${label} in a worktree`, step: 'Setting up the worktree…' },
  });
  const id = toast.loading(`Opening ${label} in a worktree…`);
  try {
    const viewed = await tauri.listViewedPrs(repoPath).then((list) => list.find((item) => item.number === number) ?? null).catch(() => null);
    const opened = await tauri.openPrWorktree(repoPath, number);
    const task = opened.task;
    queryClient.setQueryData<Task[]>(TASKS_KEY, (tasks) => [task, ...(tasks ?? []).filter((item) => item.id !== task.id)]);
    void queryClient.invalidateQueries();
    const stayed = viewed?.baseRef && !opened.reviewMoved ? viewed : null;
    if (auto) {
      toast.success(`Opened ${label} in a worktree so the agent can edit`, { id });
    } else {
      toast.success(opened.created ? `Opened ${label} in a worktree` : `Opened the worktree for ${label}`, {
        id,
        description: opened.created ? 'Your branch and changes are untouched.' : undefined,
      });
    }
    if (stayed) {
      toast.info('Your review stayed in the read-only view', {
        description: 'Its comments are still there.',
        action: {
          label: 'Open it',
          onClick: () => void openRepoAt(repoPath, nav.navigate, { extra: { ref: prViewRefFor(stayed) } }),
        },
      });
    }
    await openRepoAt(task.path, nav.navigate, { extra: { ref: task.baseRef } });
    if (draft) {
      openClaudePanel();
      await sendChatMessage({ repoPath: task.path, ref: task.baseRef, text: draft.text, chips: [], pick: draft.pick, queue: false, editing: null });
      draft.clear();
    }
    if (card) {
      openClaudeCard(card);
    }
    return true;
  } catch (error) {
    if (tauri.isAppError(error) && error.code === 'in_worktree') {
      toast.info(`${label} is already in a worktree`, { id });
      const existing = taskForPath(queryClient.getQueryData<Task[]>(TASKS_KEY) ?? [], error.message);
      await openRepoAt(error.message, nav.navigate, existing ? { extra: { ref: existing.baseRef } } : undefined);
      return false;
    }
    if (tauri.isAppError(error) && error.code === 'checked_out_here') {
      toast.info(`${label} is already checked out here`, { id });
      const pr = await tauri.findPr(repoPath).catch(() => null);
      if (pr) {
        const ref = prRefFor(pr);
        openWhenShown(ref);
        nav.toDiff(ref);
      }
      return false;
    }
    toast.error(`Could not open ${label} in a worktree`, { id, description: tauri.errorMessage(error) });
    return false;
  } finally {
    stopOpening();
  }
}

export function returnLabel(point: ReturnPoint): string {
  if (point.branch) {
    return point.branch;
  }
  return point.sha ? point.sha.slice(0, 7) : 'previous branch';
}

/** Local, or on a remote (git checks that out as a new tracking branch). Assumes it exists when branches can't be read. */
async function branchExists(repoPath: string, branch: string): Promise<boolean> {
  const branches = await tauri.listBranches(repoPath).catch(() => null);
  if (!branches) {
    return true;
  }
  return branches.some((item) => localNameFor(item.name, item.isRemote) === branch);
}

export async function returnFromPullRequest(repoPath: string, nav: SwitchNav) {
  const point = await loadReturnPoint(repoPath);
  if (!point) {
    return;
  }
  const target = point.branch ?? point.sha;
  if (!target) {
    await saveReturnPoint(repoPath, null);
    return;
  }
  const label = returnLabel(point);
  if (point.branch && !(await branchExists(repoPath, point.branch))) {
    await saveReturnPoint(repoPath, null);
    const stashNote = describeStash(point.stash);
    toast.error(`${label} no longer exists`, { description: stashNote ?? undefined });
    return;
  }
  const status = await tauri.gitStatus(repoPath);
  if (hasTrackedChanges(status)) {
    useCheckoutState.setState({ guard: { kind: 'back', repoPath, point, status } });
    return;
  }
  if (agentsInTheWay(repoPath, label, () => void returnFromPullRequest(repoPath, nav))) {
    return;
  }
  useCheckoutState.setState({ guard: null, busy: label });
  const id = toast.loading(`Switching back to ${label}…`);
  try {
    await tauri.gitCheckout(repoPath, target);
    forgetBranchViews();
    await saveReturnPoint(repoPath, null);
    // Diffity no longer stashes, but a checkout made by an older version may have; put those changes back.
    const restored = point.stash?.sha
      ? await tauri
        .gitStashRestore(repoPath, point.stash.sha)
        .then(() => 'Restored the changes you had before the checkout.')
        .catch((error) => `Could not restore your earlier changes: ${tauri.errorMessage(error)}`)
      : undefined;
    queryClient.invalidateQueries();
    await landAfterSwitch(repoPath, nav);
    toast.success(`Back on ${label}`, { id, description: restored });
  } catch (error) {
    toast.error(`Could not switch back to ${label}`, { id, description: tauri.errorMessage(error) });
  } finally {
    useCheckoutState.setState({ busy: null, progress: null });
  }
}

/** `origin/feature` → `feature`, so git creates (or reuses) a local tracking branch instead of a detached HEAD. */
export function localNameFor(branch: string, isRemote: boolean): string {
  if (!isRemote) {
    return branch;
  }
  const slash = branch.indexOf('/');
  return slash > 0 ? branch.slice(slash + 1) : branch;
}

export async function switchBranch(repoPath: string, branch: string, nav: SwitchNav) {
  const status = await tauri.gitStatus(repoPath);
  if (status.branch === branch) {
    return;
  }
  if (hasTrackedChanges(status)) {
    useCheckoutState.setState({ guard: { kind: 'branch', repoPath, branch, status } });
    return;
  }
  if (agentsInTheWay(repoPath, branch, () => void switchBranch(repoPath, branch, nav))) {
    return;
  }
  useCheckoutState.setState({ guard: null, busy: branch });
  const id = toast.loading(`Switching to ${branch}…`);
  try {
    await tauri.gitCheckout(repoPath, branch);
    forgetBranchViews();
    queryClient.invalidateQueries();
    await landAfterSwitch(repoPath, nav);
    toast.success(`Switched to ${branch}`, { id });
  } catch (error) {
    if (tauri.isAppError(error) && error.code === 'dirty') {
      toast.dismiss(id);
      const fresh = await tauri.gitStatus(repoPath);
      useCheckoutState.setState({ guard: { kind: 'branch', repoPath, branch, status: fresh } });
      return;
    }
    toast.error(`Could not switch to ${branch}`, { id, description: tauri.errorMessage(error) });
  } finally {
    useCheckoutState.setState({ busy: null, progress: null });
  }
}
