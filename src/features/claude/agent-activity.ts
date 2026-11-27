import { create } from 'zustand';
import type { ClaudeAction, RunOutcome } from './claude-runner';
import { isTaskRun, onRunEnd, viewOnScreen } from './claude-runner';

export interface FinishedRun {
  id: string;
  repoPath: string;
  ref: string | null;
  action: ClaudeAction;
  conversation: boolean;
  agentId: string | null;
  outcome: RunOutcome;
  commentsAdded: number;
  threadIds: string[];
  newThreadIds: string[];
  endedAt: number;
}

const KEEP = 20;

export const useFinishedRuns = create<{ items: FinishedRun[] }>(() => ({ items: [] }));

onRunEnd((end) => {
  const run = end.run;
  const repoPath = run.context.repoPath;
  if (end.outcome === 'stopped' || run.interrupted || isTaskRun(repoPath)) {
    return;
  }
  const watching = document.hasFocus();
  if (watching && run.ref && viewOnScreen(repoPath, run.ref)) {
    return;
  }
  const item: FinishedRun = {
    id: run.id,
    repoPath,
    ref: run.ref,
    action: run.action,
    conversation: !!run.context.conversation,
    agentId: run.agentId,
    outcome: end.outcome,
    commentsAdded: run.commentsAdded,
    threadIds: run.threadIds,
    newThreadIds: run.newThreadIds,
    endedAt: Date.now(),
  };
  useFinishedRuns.setState((state) => ({
    items: [item, ...state.items.filter((other) => other.repoPath !== repoPath || other.ref !== run.ref || other.ref === null)].slice(0, KEEP),
  }));
});

export function dismissFinished(id: string) {
  useFinishedRuns.setState((state) => ({ items: state.items.filter((item) => item.id !== id) }));
}

export function clearFinished() {
  useFinishedRuns.setState({ items: [] });
}

export function dropSeenFinished() {
  const items = useFinishedRuns.getState().items;
  const left = items.filter((item) => !item.ref || !viewOnScreen(item.repoPath, item.ref));
  if (left.length !== items.length) {
    useFinishedRuns.setState({ items: left });
  }
}

export function finishedLabel(item: FinishedRun): string {
  if (item.outcome === 'failed') {
    return 'Failed';
  }
  if (item.action.kind === 'review') {
    if (item.commentsAdded === 0) {
      return 'No comments';
    }
    return `${item.commentsAdded} comment${item.commentsAdded === 1 ? '' : 's'}`;
  }
  if (item.action.kind === 'thread') {
    return 'Replied';
  }
  return 'Done';
}

export function actionTitle(action: ClaudeAction, conversation: boolean): string {
  if (conversation) {
    return 'Chat';
  }
  switch (action.kind) {
    case 'review':
      return 'Review';
    case 'guide':
      return 'Guide';
    case 'thread':
      return 'A comment';
    case 'resolve':
      return 'Comments';
    case 'reviewFeedback':
      return 'Your review';
    case 'chat':
      return 'Chat';
  }
}
