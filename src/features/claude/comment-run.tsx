import { useLayoutEffect, useRef, useState } from 'react';
import { cn } from '../../lib/cn';
import { threadPlace } from '../../lib/comment-navigation';
import { useReviewThreads } from '../../hooks/use-review-threads';
import { Spinner } from '../../components/icons/spinner';
import { ChevronRightIcon } from '../../components/ui/icon';
import { agentMeta } from './agents';
import { showApprovals } from './claude-approval-modal';
import { commentOf, showRun, stopRun, useClaude, useRunningRuns, type ClaudeRun } from './claude-runner';
import { sameView } from './conversation';
import { useRunActivity, type RunActivity } from './run-activity';
import { Timeline, formatElapsed, useNow } from './run-details';
import { currentStep } from './run-step';

const quietButton = 'shrink-0 h-6 px-1.5 rounded-md text-text-secondary hover:text-text hover:bg-hover cursor-pointer';

function useAsking(runId: string | null): boolean {
  return useClaude((state) => state.permissions.some((permission) => permission.runId === runId));
}

function StepText(props: { activity: RunActivity | null; asking: boolean }) {
  const { activity, asking } = props;
  if (asking) {
    return <span className="min-w-0 truncate text-claude">Waiting for your approval</span>;
  }
  if (!activity) {
    return <span className="min-w-0 truncate">Starting…</span>;
  }
  const step = currentStep(activity);
  return (
    <span className="min-w-0 truncate" title={step.title ?? undefined}>
      {step.verb}
      {step.subject ? <span className={cn('text-text-secondary', step.code && 'font-mono text-[11.5px]')}> {step.subject}</span> : '…'}
    </span>
  );
}

function StepLog(props: { activity: RunActivity; now: number }) {
  const { activity, now } = props;
  const scrollRef = useRef<HTMLDivElement>(null);
  const follow = useRef(true);

  useLayoutEffect(() => {
    if (follow.current && scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [activity.items]);

  return (
    <div
      ref={scrollRef}
      onScroll={(event) => {
        const el = event.currentTarget;
        follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
      }}
      className="flex flex-col gap-2 max-h-64 mt-1 px-3 py-2.5 overflow-y-auto overflow-x-hidden rounded-md border border-border-muted bg-bg-secondary text-text"
    >
      <Timeline items={activity.items} running startedAt={activity.startedAt} now={now} repoPath={activity.repoPath} runRef={activity.ref} />
    </div>
  );
}

export function ThreadRun(props: { threadId: string; label: string }) {
  const { threadId, label } = props;
  const run = useClaude((state) => state.runs.find((item) => item.state === 'running' && item.threadIds.includes(threadId)) ?? null);
  const activity = useRunActivity((state) => (run ? state.byRun[run.id] ?? null : null));
  const asking = useAsking(run?.id ?? null);
  const now = useNow(!!run);
  const [open, setOpen] = useState(false);

  if (!run) {
    return null;
  }
  if (run.threadIds.length > 1) {
    return (
      <div className="flex items-center gap-2 pl-10 pr-3 pb-2 text-xs text-text-muted">
        <Spinner className="shrink-0 text-claude" />
        {label}
      </div>
    );
  }
  const hasSteps = !!activity && activity.items.length > 0;

  return (
    <div className="flex flex-col pl-10 pr-3 pb-2 text-xs text-text-muted">
      <div className="flex items-center gap-1 h-6">
        <button
          type="button"
          onClick={() => setOpen(!open)}
          disabled={!hasSteps}
          aria-expanded={open}
          title={open ? 'Hide the steps' : 'Show the steps'}
          className="flex flex-1 items-center gap-2 min-w-0 h-6 text-left enabled:hover:text-text enabled:cursor-pointer"
        >
          <Spinner className="shrink-0 text-claude" />
          <span className="shrink-0 font-medium text-text-secondary">{run.agentId ? agentMeta(run.agentId).short : 'Agent'}</span>
          <StepText activity={activity} asking={asking} />
          {hasSteps && <ChevronRightIcon size="xs" className={cn('shrink-0 transition-transform', open && 'rotate-90')} />}
        </button>
        {run.startedAt && <span className="shrink-0 tabular-nums">{formatElapsed(now - run.startedAt)}</span>}
        {asking && (
          <button type="button" onClick={() => showApprovals(run.context.repoPath)} className={cn(quietButton, 'text-claude hover:text-claude')}>
            Review
          </button>
        )}
        <button type="button" onClick={() => void stopRun(run.id)} className={quietButton}>
          Stop
        </button>
      </div>
      {open && hasSteps && <StepLog activity={activity} now={now} />}
    </div>
  );
}

export function CommentRuns(props: { repoPath: string; viewRef: string }) {
  const { repoPath, viewRef } = props;
  const runs = useRunningRuns(repoPath).filter((run) => commentOf(run.action) && sameView(run.ref, viewRef));

  if (runs.length === 0) {
    return null;
  }
  return (
    <div className="flex flex-col gap-1.5 shrink-0 max-h-48 overflow-y-auto px-3 pt-2 pb-2">
      {runs.map((run) => <CommentRunRow key={run.id} run={run} />)}
    </div>
  );
}

function CommentRunRow(props: { run: ClaudeRun }) {
  const { run } = props;
  const activity = useRunActivity((state) => state.byRun[run.id] ?? null);
  const asking = useAsking(run.id);
  const now = useNow(true);
  const { data: threads } = useReviewThreads(run.sessionId ?? run.context.sessionId);
  const threadId = commentOf(run.action);
  const thread = threads?.find((item) => item.id === threadId);
  const name = run.agentId ? agentMeta(run.agentId).short : 'Agent';

  return (
    <div className="flex items-center gap-1 pr-1.5 rounded-lg border border-border bg-bg-secondary text-xs">
      <button
        type="button"
        onClick={() => showRun(run)}
        title={`Go to the comment ${name} is working on`}
        className="group flex flex-1 items-center gap-2.5 min-w-0 pl-3 py-2 text-left cursor-pointer"
      >
        <Spinner className="shrink-0 text-claude" />
        <span className="flex flex-1 flex-col gap-0.5 min-w-0">
          <span className="flex items-baseline gap-1.5 min-w-0">
            <span className="shrink-0 font-medium text-text">{run.action.kind === 'thread' ? 'Replying to' : 'Working on'}</span>
            <span className="min-w-0 truncate font-mono text-[11.5px] text-accent group-hover:underline" title={thread?.filePath}>
              {thread ? threadPlace(thread) : 'a comment'}
            </span>
          </span>
          <span className="flex min-w-0 text-text-muted">
            <StepText activity={activity} asking={asking} />
          </span>
        </span>
      </button>
      {run.startedAt && <span className="shrink-0 tabular-nums text-text-muted">{formatElapsed(now - run.startedAt)}</span>}
      <button type="button" onClick={() => void stopRun(run.id)} className={quietButton}>
        Stop
      </button>
    </div>
  );
}
