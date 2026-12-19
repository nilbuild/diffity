import { useEffect } from 'react';
import { useQueries, useQuery } from '@tanstack/react-query';
import { toast } from 'sonner';
import { create } from 'zustand';
import * as tauri from '../../lib/tauri';
import { getRepoPathOrNull } from '../../lib/api';
import { queryClient } from '../../lib/query-client';
import type { Task } from '../../lib/types';
import {
  enqueueClaude,
  onRunEnd,
  onRunStart,
  setParentPathResolver,
  setTaskLimit,
  setTaskPathCheck,
  useClaude,
  type ClaudePermission,
  type ClaudeRun,
  type RunStart,
} from '../claude/claude-runner';
import { getRunPick, type RunPick } from '../claude/model-setting';
import { plural } from '../review/review-candidates';
import { prWords } from '../../lib/repo-forge';

export const TASKS_KEY = ['tasks'];
export const LIMIT_SETTING = 'tasks.parallel';
export const NOTIFY_SETTING = 'tasks.notify';
export const DEFAULT_LIMIT = 4;

/** What a task row shows: the stored state, overridden by what its agent run is doing right now. */
export type TaskStatus = 'settingUp' | 'queued' | 'working' | 'needsYou' | 'ready' | 'idle' | 'failed' | 'missing' | 'shipped' | 'merged' | 'closed';

/** Most urgent first: the order a task list is sorted in. */
export const STATUS_ORDER: TaskStatus[] = ['needsYou', 'ready', 'failed', 'missing', 'working', 'settingUp', 'queued', 'idle', 'shipped', 'merged', 'closed'];

export const STATUS_LABEL: Record<TaskStatus, string> = {
  needsYou: 'Needs you',
  ready: 'Ready for review',
  failed: 'Stopped',
  missing: 'Folder missing',
  working: 'Working',
  settingUp: 'Setting up',
  queued: 'Queued',
  idle: 'Reviewed',
  shipped: 'PR open',
  merged: 'Merged',
  closed: 'Closed',
};

export function statusLabel(task: Task, status: TaskStatus): string {
  if (status === 'shipped' && task.prNumber) {
    return `${prWords().short} ${prWords().sigil}${task.prNumber}`;
  }
  return status === 'shipped' ? `${prWords().short} open` : STATUS_LABEL[status];
}

export function isBusy(status: TaskStatus | null | undefined): boolean {
  return status === 'working' || status === 'queued' || status === 'needsYou' || status === 'settingUp';
}

interface SetupLogState {
  /** The last output line of each task's running setup command. */
  lines: Record<string, string>;
}

export const useSetupLog = create<SetupLogState>(() => ({ lines: {} }));

export function isPrTask(task: Task): boolean {
  return task.kind === 'pr' && !!task.prNumber;
}

export function prTitleOf(task: Task): string {
  return task.title.replace(/^#\d+\s*/, '');
}

export function taskTitle(task: Task): string {
  if (!isPrTask(task)) {
    return task.title;
  }
  return `${prWords().sigil}${task.prNumber} ${prTitleOf(task)}`;
}

export function removeWorktreeMessage(task: Task, archiveCommand: string | null = null): string {
  if (!task.owned) {
    return "Stops tracking this worktree. Diffity didn't create it, so its folder stays as it is.";
  }
  const command = archiveCommand ? ` First runs \`${archiveCommand}\` in the folder, as this repository's .diffity/workspace.json asks.` : '';
  return `Removes this worktree. Your comments are kept, and opening ${prWords().sigil}${task.prNumber} in a worktree again brings it back.${command}`;
}

export function prSubtitle(task: Task, headLabel: string | null | undefined): string {
  return headLabel ? `${prWords().sigil}${task.prNumber} · ${headLabel}` : `${prWords().sigil}${task.prNumber}`;
}

export function useAllTasks(): Task[] {
  const { data } = useQuery({ queryKey: TASKS_KEY, queryFn: () => tauri.listTasks(null), staleTime: 30_000 });
  return data ?? [];
}

function cachedTasks(): Task[] {
  return queryClient.getQueryData<Task[]>(TASKS_KEY) ?? [];
}

export function taskForPath(tasks: Task[], path: string): Task | null {
  return tasks.find((task) => task.path === path) ?? null;
}

export function useTaskForPath(path: string): Task | null {
  return taskForPath(useAllTasks(), path);
}

/** The main checkout a path belongs to: the task's repository inside a task folder, the path itself otherwise. */
export function useParentPath(path: string): string {
  return useTaskForPath(path)?.repoPath ?? path;
}

export function parentPathOf(tasks: Task[], path: string): string {
  return taskForPath(tasks, path)?.repoPath ?? path;
}

export function useRepoTasks(repoPath: string): Task[] {
  const tasks = useAllTasks();
  const parent = parentPathOf(tasks, repoPath);
  return tasks.filter((task) => task.repoPath === parent);
}

export type PrEnd = 'merged' | 'closed' | null;

export function statusOf(task: Task, runs: ClaudeRun[], permissions: ClaudePermission[], ended: PrEnd = null): TaskStatus {
  if (task.missing) {
    return 'missing';
  }
  if (permissions.some((permission) => permission.repoPath === task.path)) {
    return 'needsYou';
  }
  const own = runs.filter((run) => run.context.repoPath === task.path);
  if (own.some((run) => run.state === 'running')) {
    return 'working';
  }
  if (own.length > 0) {
    return 'queued';
  }
  if (isPrTask(task)) {
    if (task.mergedAt || ended === 'merged') {
      return 'merged';
    }
    if (ended === 'closed') {
      return 'closed';
    }
  }
  if (task.state === 'settingUp' || task.state === 'failed' || task.state === 'ready') {
    return task.state;
  }
  if (isPrTask(task)) {
    return task.rounds > task.reviewedRound ? 'ready' : 'idle';
  }
  if (task.mergedAt) {
    return 'merged';
  }
  if (task.prNumber) {
    return 'shipped';
  }
  if (task.rounds > task.reviewedRound) {
    return 'ready';
  }
  return 'idle';
}

/** Every round is reviewed and nothing is shipped yet: what's left is a pull request or a merge. */
export function isReadyToShip(task: Task, status: TaskStatus): boolean {
  return status === 'idle' && task.rounds > 0 && !task.prNumber && !task.mergedAt;
}

const STATUS_STALE = 60_000;

function checksEnd(task: Task): boolean {
  return isPrTask(task) && !task.mergedAt && !task.missing;
}

export function useTaskStatuses(tasks: Task[]): Map<string, TaskStatus> {
  const runs = useClaude((state) => state.runs);
  const permissions = useClaude((state) => state.permissions);
  const checked = tasks.filter(checksEnd);
  const results = useQueries({
    queries: checked.map((task) => ({
      queryKey: prWorktreeStatusKey(task.id),
      queryFn: () => tauri.prWorktreeStatus(task.id),
      staleTime: STATUS_STALE,
      retry: false,
    })),
  });
  const ends = new Map(checked.map((task, index) => [task.id, results[index]?.data?.ended ?? null]));
  return new Map(tasks.map((task) => [task.id, statusOf(task, runs, permissions, ends.get(task.id) ?? null)]));
}

export function useTaskStatus(task: Task | null): TaskStatus | null {
  const runs = useClaude((state) => state.runs);
  const permissions = useClaude((state) => state.permissions);
  const { data } = usePrWorktreeInfo(task);
  return task ? statusOf(task, runs, permissions, data?.ended ?? null) : null;
}

export function sortTasks(tasks: Task[], statuses: Map<string, TaskStatus>): Task[] {
  const rank = (task: Task) => STATUS_ORDER.indexOf(statuses.get(task.id) ?? 'idle');
  return [...tasks].sort((left, right) => rank(left) - rank(right) || right.createdAt.localeCompare(left.createdAt));
}

/** The first line of a prompt, cut at a word near 60 characters. */
export function titleFromPrompt(prompt: string): string {
  const line = prompt.trim().split('\n')[0]?.trim() ?? '';
  if (line.length <= 60) {
    return line.replace(/[.:]$/, '');
  }
  const cut = line.slice(0, 60);
  const space = cut.lastIndexOf(' ');
  return `${cut.slice(0, space > 30 ? space : 60).trim()}…`;
}

export function branchFromTitle(title: string): string {
  const slug = title.toLowerCase().split(/[^a-z0-9]+/).filter(Boolean).slice(0, 6).join('-');
  return `diffity/${slug || 'task'}`;
}

function taskPrompt(task: Task): string {
  return `${task.prompt.trim()}\n\nYou are working in a git worktree created for this task, on branch \`${task.branch}\` (from \`${task.baseRef}\`). Make the changes here. Diffity commits your work when you finish, so don't commit, push or switch branches yourself.`;
}

function conflictPrompt(task: Task, files: string[]): string {
  const list = files.map((file) => `- \`${file}\``).join('\n');
  return `Diffity merged \`${task.baseRef}\` into this task's branch and these files have conflicts:\n\n${list}\n\nResolve every conflict marker, keeping both the task's changes and what \`${task.baseRef}\` added, and make sure the code still builds. Don't run \`git merge --continue\` or commit; Diffity concludes the merge when you finish.`;
}

function pullConflictPrompt(task: Task, files: string[]): string {
  const list = files.map((file) => `- \`${file}\``).join('\n');
  return `Pulling the latest commits from ${prWords().sigil}${task.prNumber} into this worktree stopped on merge conflicts in these files:\n\n${list}\n\nResolve every conflict marker, keeping the intent of both sides, and make sure the code still builds. Don't run \`git merge --continue\` or commit; Diffity concludes the merge when you finish.`;
}

/** Starts (or continues) the task's agent in its folder; the run shows in that folder's activity like any other. */
export async function runTask(task: Task, pick?: RunPick, text?: string) {
  const session = await tauri.getSession(task.path, task.baseRef);
  const chosen = pick ?? (await getRunPick('fix', task.repoPath));
  enqueueClaude({ kind: 'chat' }, { repoPath: task.path, sessionId: session.id, ref: task.baseRef, pick: chosen, text: text ?? taskPrompt(task) });
}

function invalidateTasks() {
  void queryClient.invalidateQueries({ queryKey: TASKS_KEY });
}

/** Runs the setup command, then the agent. A failed setup leaves the task Stopped with the log in a toast. */
export async function setUpAndRun(task: Task, setup: string | null, pick?: RunPick) {
  if (setup?.trim()) {
    try {
      await tauri.runTaskSetup(task.id, setup, (line) => {
        useSetupLog.setState((state) => ({ lines: { ...state.lines, [task.id]: line } }));
      });
    } catch (error) {
      toast.error(`Setup failed for ${taskTitle(task)}`, {
        description: tauri.errorMessage(error).split('\n').slice(-4).join('\n'),
        duration: 20_000,
        action: { label: 'Retry', onClick: () => void setUpAndRun(task, setup, pick) },
      });
      return;
    } finally {
      useSetupLog.setState((state) => {
        const lines = { ...state.lines };
        delete lines[task.id];
        return { lines };
      });
      invalidateTasks();
    }
  }
  await runTask(task, pick);
}

export async function startTask(input: { repoPath: string; prompt: string; title: string; baseRef: string; branch: string; pick: RunPick; setup: string | null }): Promise<Task> {
  const task = await tauri.createTask({
    repoPath: input.repoPath,
    title: input.title,
    prompt: input.prompt,
    agentId: input.pick.agent,
    baseRef: input.baseRef,
    branch: input.branch,
  });
  queryClient.setQueryData<Task[]>(TASKS_KEY, (tasks) => [task, ...(tasks ?? []).filter((item) => item.id !== task.id)]);
  void setUpAndRun(task, input.setup, input.pick).catch((error) => {
    toast.error(`Could not start ${taskTitle(task)}`, { description: tauri.errorMessage(error) });
  });
  return task;
}

/** A ready round you've now looked at. Stopped tasks stay put: they still need Run again or Archive. */
export function markTaskSeen(task: Task) {
  if (task.state !== 'ready') {
    return;
  }
  tauri.setTaskState(task.id, 'idle').catch(() => undefined);
}

/** The views that show a task's rounds: everything since its base, or what changed since your last review. */
export function isRoundView(task: Task, diffRef: string): boolean {
  return diffRef === task.baseRef || (!!task.reviewedSha && diffRef === task.reviewedSha);
}

/** What the round footer offers: approve the round, or send comments for the next one; once reviewed, ship it. */
export function roundFooterCopy(task: Task, comments: number, agent: string): { title: string; detail: string } {
  const next = task.rounds + 1;
  if (task.reviewedRound >= task.rounds) {
    return {
      title: `Round ${task.rounds} reviewed`,
      detail: task.prNumber ? `Push it to ${prWords().pr} ${prWords().sigil}${task.prNumber}, or add comments for round ${next}.` : `Ship it as a ${prWords().pr} or merge it into ${task.baseRef}.`,
    };
  }
  if (comments > 0) {
    return {
      title: `Done with round ${task.rounds}?`,
      detail: `Send your ${plural(comments, 'comment')} to ${agent} to start round ${next}, or mark this round reviewed.`,
    };
  }
  return {
    title: `Done with round ${task.rounds}?`,
    detail: `Mark it reviewed, or add comments on lines and send them to ${agent} to start round ${next}.`,
  };
}

/** "Looks good" at the end of a round: every round so far is reviewed, and the task waits to be shipped. */
export async function approveRound(task: Task) {
  try {
    await tauri.markTaskReviewed(task.id);
    if (task.state === 'ready') {
      await tauri.setTaskState(task.id, 'idle');
    }
  } catch (error) {
    toast.error('Could not mark the round reviewed', { description: tauri.errorMessage(error) });
  }
  invalidateTasks();
}

/** The repository's archive command from .diffity/workspace.json, which archiving runs in the task folder first. */
export function useArchiveCommand(repoPath: string | null): string | null {
  const { data } = useQuery({
    queryKey: ['task-config', repoPath],
    queryFn: () => tauri.taskConfig(repoPath!),
    enabled: !!repoPath,
    staleTime: 60_000,
  });
  return data?.fromFile && data.archive?.trim() ? data.archive.trim() : null;
}

/** What archiving does to this task, for its confirm dialog. */
export function archiveMessage(task: Task, folder: string, archiveCommand: string | null = null): string {
  if (!task.owned) {
    return `Stops tracking ${folder} as a task. Diffity didn't create this worktree, so the folder and the branch ${task.branch} stay as they are.`;
  }
  const command = archiveCommand ? ` First runs \`${archiveCommand}\` in the folder, as this repository's .diffity/workspace.json asks.` : '';
  return `Removes the folder ${folder}. Anything not yet in a round is saved as one first, and the branch ${task.branch}, its rounds and comments are kept.${command}`;
}

export type ArchiveResult = { status: 'done' } | { status: 'unsaved'; count: string } | { status: 'failed' };

export async function tryArchive(task: Task, options: { force?: boolean; quiet?: boolean } = {}): Promise<ArchiveResult> {
  const { force = false, quiet = false } = options;
  const worktree = isPrTask(task);
  try {
    await tauri.archiveTask(task.id, force);
    queryClient.setQueryData<Task[]>(TASKS_KEY, (tasks) => (tasks ?? []).filter((item) => item.id !== task.id));
    void queryClient.invalidateQueries({ queryKey: ['archived-tasks'] });
    if (worktree && !quiet) {
      toast.success(`Removed the worktree for ${prWords().sigil}${task.prNumber}`, {
        description: force
          ? `Opening ${prWords().sigil}${task.prNumber} in a worktree again brings back your comments and unpushed edits.`
          : `Opening ${prWords().sigil}${task.prNumber} in a worktree again brings back your comments.`,
      });
    }
    return { status: 'done' };
  } catch (error) {
    if (worktree) {
      if (tauri.isAppError(error) && error.code === 'unsaved') {
        return { status: 'unsaved', count: error.message };
      }
      const busy = tauri.isAppError(error) && error.code === 'busy';
      toast.error('Could not remove the worktree', { description: busy ? 'An agent is still working in it. Stop it first.' : tauri.errorMessage(error) });
      return { status: 'failed' };
    }
    toast.error(`Could not archive ${taskTitle(task)}`, { description: tauri.errorMessage(error) });
    return { status: 'failed' };
  }
}

export async function archiveTask(task: Task): Promise<boolean> {
  const result = await tryArchive(task);
  if (result.status === 'unsaved') {
    toast.error(`${prWords().sigil}${task.prNumber} has unsaved work`, { description: result.count });
    return false;
  }
  return result.status === 'done';
}

export function unsavedMessage(count: string, localBranch: string): string {
  return `${count}. They stay on branch ${localBranch} locally, and reopening the worktree brings them back.`;
}

export async function restoreTask(task: Task): Promise<boolean> {
  try {
    await tauri.restoreTask(task.id);
    invalidateTasks();
    void queryClient.invalidateQueries({ queryKey: ['archived-tasks'] });
    toast.success(isPrTask(task) ? `Restored the worktree for ${prWords().sigil}${task.prNumber}` : `Restored ${taskTitle(task)}`);
    return true;
  } catch (error) {
    toast.error(isPrTask(task) ? 'Could not restore the worktree' : `Could not restore ${taskTitle(task)}`, { description: tauri.errorMessage(error) });
    return false;
  }
}

export async function cleanUpMerged(tasks: Task[]) {
  const merged = tasks.filter((task) => task.mergedAt);
  let done = 0;
  let kept = 0;
  for (const task of merged) {
    const result = await tryArchive(task, { quiet: true });
    if (result.status === 'done') {
      done += 1;
    }
    if (result.status === 'unsaved') {
      kept += 1;
    }
  }
  if (done > 0) {
    const worktrees = merged.every(isPrTask);
    toast.success(`${worktrees ? 'Removed' : 'Archived'} ${done} merged ${worktrees ? 'worktree' : 'task'}${done === 1 ? '' : 's'}`, {
      description: kept > 0 ? `Kept ${kept} with unpushed edits.` : undefined,
    });
    return;
  }
  if (kept > 0) {
    toast.info(`Kept ${kept} with unpushed edits`);
  }
}

export function useUnsavedWorktrees(tasks: Task[], statuses: Map<string, TaskStatus>): Set<string> {
  const ended = tasks.filter((task) => {
    const status = statuses.get(task.id);
    return isPrTask(task) && !task.missing && (status === 'merged' || status === 'closed');
  });
  const results = useQueries({
    queries: ended.map((task) => ({
      queryKey: prWorktreeStatusKey(task.id),
      queryFn: () => tauri.prWorktreeStatus(task.id),
      staleTime: STATUS_STALE,
      retry: false,
    })),
  });
  const unsaved = new Set<string>();
  ended.forEach((task, index) => {
    const data = results[index]?.data;
    if (data && (data.dirty || data.unpushed > 0)) {
      unsaved.add(task.id);
    }
  });
  return unsaved;
}

/** Merges the base into the task; conflicts go to the agent, and its round concludes the merge. */
export async function updateFromBase(task: Task) {
  try {
    const update = await tauri.updateTaskFromBase(task.id);
    void queryClient.invalidateQueries({ queryKey: ['task-base', task.id] });
    if (update.conflicts.length === 0) {
      toast.success(`Updated ${taskTitle(task)} from ${task.baseRef}`);
      return;
    }
    toast.info(`${update.conflicts.length} conflict${update.conflicts.length === 1 ? '' : 's'} sent to the agent`, {
      description: update.conflicts.slice(0, 3).join(', '),
    });
    await runTask(task, undefined, conflictPrompt(task, update.conflicts));
  } catch (error) {
    toast.error(`Could not update ${taskTitle(task)}`, { description: tauri.errorMessage(error) });
  }
}

export function prWorktreeStatusKey(taskId: string) {
  return ['pr-worktree-status', taskId];
}

export function refreshPrWorktree(task: Task) {
  void queryClient.invalidateQueries({ queryKey: prWorktreeStatusKey(task.id) });
  void queryClient.invalidateQueries({ queryKey: ['commits'] });
  void queryClient.invalidateQueries({ queryKey: ['task-base', task.id] });
}

export async function resolvePullConflicts(task: Task, known?: string[]) {
  try {
    const files = known && known.length > 0 ? known : (await tauri.prWorktreeStatus(task.id)).conflicts;
    if (files.length === 0) {
      refreshPrWorktree(task);
      return;
    }
    await runTask(task, undefined, pullConflictPrompt(task, files));
  } catch (error) {
    toast.error('Could not start the agent', { description: tauri.errorMessage(error) });
  }
}

export function usePrWorktreeInfo(task: Task | null) {
  return useQuery({
    queryKey: prWorktreeStatusKey(task?.id ?? ''),
    queryFn: () => tauri.prWorktreeStatus(task!.id),
    enabled: !!task && checksEnd(task),
    staleTime: STATUS_STALE,
    retry: false,
  });
}

export function usePrWorktreeStatus(task: Task) {
  const taskId = task.id;
  const query = useQuery({
    queryKey: prWorktreeStatusKey(taskId),
    queryFn: () => tauri.prWorktreeStatus(taskId),
    staleTime: 10_000,
    refetchInterval: 30_000,
    retry: false,
  });
  const { refetch } = query;

  useEffect(() => {
    const onFocus = () => {
      void refetch();
    };
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [refetch]);

  return query;
}

export function useTaskBase(task: Task | null) {
  return useQuery({
    queryKey: ['task-base', task?.id],
    queryFn: () => tauri.taskBaseStatus(task!.id),
    enabled: !!task,
    staleTime: 30_000,
    retry: false,
  });
}

async function readLimit(): Promise<number> {
  const value = await tauri.getSetting(LIMIT_SETTING).catch(() => null);
  const parsed = Number(value);
  return Number.isFinite(parsed) && parsed >= 1 ? parsed : DEFAULT_LIMIT;
}

async function notificationsOn(): Promise<boolean> {
  const value = await tauri.getSetting(NOTIFY_SETTING).catch(() => null);
  return value !== '0';
}

/** Runs that edit the task and so make a round; a review or a guide inside a task leaves its rounds alone. */
const EDITING_RUNS = new Set<RunStart['actionKind']>(['chat', 'resolve', 'thread', 'reviewFeedback']);

/** Whether you're looking at this task right now: the app has focus and shows its folder. */
function onScreen(task: Task): boolean {
  return document.hasFocus() && getRepoPathOrNull() === task.path;
}

/** In-app toast when the app has focus but shows something else; a macOS notification when it's in the background. */
async function announce(task: Task, title: string, body: string, action?: { label: string; onClick: () => void }, inApp = true) {
  if (onScreen(task)) {
    return;
  }
  if (document.hasFocus()) {
    if (!inApp) {
      return;
    }
    toast.info(title, { description: body, action, duration: 10_000 });
    return;
  }
  if (await notificationsOn()) {
    tauri.notifyTask(title, body).catch(() => undefined);
  }
}

let openTask: (task: Task) => void = () => undefined;

/** How announcements open a task: set by the router-aware host. */
export function setTaskOpener(open: (task: Task) => void) {
  openTask = open;
}

/** Keeps the task list fresh, ties agent runs in task folders to rounds, and announces what needs you. Mounted once. */
export function useTaskEvents() {
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    setTaskPathCheck((path) => !!taskForPath(cachedTasks(), path));
    setParentPathResolver((path) => parentPathOf(cachedTasks(), path));
    void readLimit().then(setTaskLimit);
    tauri
      .onTasksChanged(() => {
        invalidateTasks();
      })
      .then((fn) => {
        if (disposed) {
          fn();
          return;
        }
        unlisten = fn;
      }, () => undefined);
    const stopRunStart = onRunStart((start) => {
      const task = taskForPath(cachedTasks(), start.repoPath);
      if (!task || !EDITING_RUNS.has(start.actionKind)) {
        return;
      }
      tauri.markTaskReviewed(task.id).catch(() => undefined);
      tauri.setTaskState(task.id, 'working').then(invalidateTasks, () => undefined);
    });
    const stopRunEnd = onRunEnd((end) => {
      const task = taskForPath(cachedTasks(), end.repoPath);
      if (!task || !EDITING_RUNS.has(end.actionKind)) {
        return;
      }
      const open = () => openTask(taskForPath(cachedTasks(), task.path) ?? task);
      tauri
        .finishTaskRun(task.id, end.outcome !== 'done')
        .then((round) => {
          invalidateTasks();
          void queryClient.invalidateQueries({ queryKey: ['commits'] });
          void queryClient.invalidateQueries({ queryKey: ['task-base', task.id] });
          void queryClient.invalidateQueries({ queryKey: prWorktreeStatusKey(task.id) });
          if (end.outcome === 'failed') {
            void announce(task, `${taskTitle(task)} stopped`, 'The agent stopped with an error.', { label: 'Open', onClick: open });
            return;
          }
          if (end.outcome === 'done') {
            const [title, detail] = round ? [`${taskTitle(task)} is ready`, `Round ${round.round} is ready for review`] : [`${taskTitle(task)} finished`, 'The agent made no changes'];
            void announce(task, title, detail, { label: round ? 'Review' : 'Open', onClick: open });
          }
        })
        .catch((error) => {
          invalidateTasks();
          void announce(task, `Could not save the round for ${taskTitle(task)}`, tauri.errorMessage(error), { label: 'Open', onClick: open });
        });
    });
    let known = new Set<string>();
    let badge = 0;
    const recount = () => {
      const tasks = cachedTasks();
      const waiting = useClaude.getState().permissions.filter((permission) => taskForPath(tasks, permission.repoPath));
      const fresh = waiting.filter((permission) => !known.has(permission.requestId));
      known = new Set(waiting.map((permission) => permission.requestId));
      const count = new Set(waiting.map((permission) => permission.repoPath)).size;
      if (count !== badge) {
        badge = count;
        tauri.setTaskBadge(count).catch(() => undefined);
      }
      for (const permission of fresh) {
        const task = taskForPath(tasks, permission.repoPath);
        if (task) {
          void announce(task, `${taskTitle(task)} needs approval`, permission.title, undefined, false);
        }
      }
    };
    const stopPermissions = useClaude.subscribe((state, previous) => {
      if (state.permissions !== previous.permissions) {
        recount();
      }
    });
    // A request that came in before the task list loaded is counted once the list arrives.
    const stopTaskCache = queryClient.getQueryCache().subscribe((event) => {
      if (event.type === 'updated' && event.query.queryKey[0] === TASKS_KEY[0] && event.query.queryKey.length === 1) {
        recount();
      }
    });
    void queryClient.prefetchQuery({ queryKey: TASKS_KEY, queryFn: () => tauri.listTasks(null) });
    return () => {
      disposed = true;
      unlisten?.();
      stopRunStart();
      stopRunEnd();
      stopPermissions();
      stopTaskCache();
    };
  }, []);
}
