import { useMemo } from 'react';
import { cn } from '../../lib/cn';
import { blockerOf, cancelQueuedRun, queuedMessagesFor, runViewLabel, sendQueuedNow, steerTarget, useClaude, waitLabel, type ClaudeRun } from './claude-runner';
import { sameView } from './conversation';
import { queuedTitle } from './chat-stream';

const action = 'shrink-0 h-6 px-2 rounded-md text-[11.5px] font-medium text-text-secondary hover:text-text hover:bg-hover cursor-pointer';

function reasonFor(runs: ClaudeRun[], run: ClaudeRun, repoPath: string, viewRef: string): string {
  if (run.held) {
    return 'Held';
  }
  const blocker = blockerOf(runs, run);
  if (!blocker) {
    return 'Queued';
  }
  const verb = run.context.conversation ? 'Sends after' : 'Starts after';
  if (blocker.context.conversation && sameView(blocker.ref, viewRef)) {
    return `${verb} this reply`;
  }
  const where = sameView(blocker.ref, viewRef) ? '' : ` in ${runViewLabel(repoPath, blocker.ref ?? 'work')}`;
  return `${verb} ${waitLabel(blocker)}${where}`;
}

export function QueuedMessages(props: { repoPath: string; viewRef: string; onEdit: (id: string) => void }) {
  const { repoPath, viewRef, onEdit } = props;
  const runs = useClaude((state) => state.runs);
  const queued = useMemo(() => queuedMessagesFor(runs, repoPath, viewRef), [runs, repoPath, viewRef]);
  const turn = useClaude(() => steerTarget(repoPath, viewRef));

  if (queued.length === 0) {
    return null;
  }
  return (
    <div className="flex flex-col gap-1 mb-2">
      {queued.map((run) => {
        const conversation = !!run.context.conversation;
        return (
          <div key={run.id} className="flex items-center gap-2 h-7 pl-2.5 pr-1 rounded-lg border border-dashed border-control-border bg-bg-secondary text-[12px]">
            <span className="flex-1 min-w-0 truncate text-text-secondary" title={conversation ? run.context.text : undefined}>
              {conversation ? run.context.text : queuedTitle(run)}
            </span>
            <span className={cn('min-w-0 max-w-[45%] truncate text-[11px]', run.held ? 'text-claude' : 'text-text-muted')}>{reasonFor(runs, run, repoPath, viewRef)}</span>
            {conversation && (
              <button type="button" onClick={() => onEdit(run.id)} className={action}>
                Edit
              </button>
            )}
            <button type="button" onClick={() => cancelQueuedRun(run.id)} className={action}>
              Remove
            </button>
            {conversation && (run.held || turn) && (
              <button type="button" onClick={() => void sendQueuedNow(run.id, !run.held)} className={cn(action, 'text-claude hover:text-claude')}>
                {run.held ? 'Send' : 'Send now'}
              </button>
            )}
          </div>
        );
      })}
    </div>
  );
}
