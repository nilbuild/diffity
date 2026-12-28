import { useEffect, type ReactNode } from 'react';
import { useNavigate } from 'react-router';
import { toast } from 'sonner';
import { useRepoNav } from '../../hooks/use-repo';
import { cn } from '../../lib/cn';
import type { GitStatus } from '../../lib/types';
import { dismissChoice, dismissGuard, folderName, returnLabel, useCheckoutState, type CheckoutGuard } from './pr-checkout';
import { PrOpenDialog } from './pr-open-dialog';
import { openRepoAt, shortPath } from '../welcome/recent-repos';
import { stopRunsOnCheckout } from '../claude/claude-runner';
import { buttonOutline, buttonPrimary } from '../../components/ui/button-styles';
import { ConfirmDialog } from '../../components/ui/confirm-dialog';
import { AlertCircleIcon, CopyIcon } from '../../components/ui/icon';
import { openTask } from '../tasks/task-menu';

function plural(count: number, word: string) {
  return `${count} ${word}${count === 1 ? '' : 's'}`;
}

function summary(status: GitStatus): string {
  const parts: string[] = [];
  if (status.staged > 0) {
    parts.push(`${plural(status.staged, 'staged file')}`);
  }
  if (status.unstaged > 0) {
    parts.push(`${plural(status.unstaged, 'modified file')}`);
  }
  if (status.untracked > 0) {
    parts.push(`${plural(status.untracked, 'new file')}`);
  }
  return parts.join(', ');
}

function AgentsGuard(props: { guard: Extract<CheckoutGuard, { kind: 'agents' }> }) {
  const { guard } = props;
  const many = guard.count > 1;
  const title = guard.count === 0
    ? `${guard.queued} message${guard.queued === 1 ? ' is' : 's are'} waiting for an agent here`
    : many ? `${guard.count} agents are still working here` : 'An agent is still working here';
  const they = many ? 'they' : 'it';
  const why = guard.count === 0
    ? `They were meant for this branch, so switching to ${guard.target} drops them.`
    : guard.editing
      ? `${many ? 'They are' : 'It is'} changing files here. Switching to ${guard.target} now would mix ${many ? 'their' : 'its'} edits into the other branch. Stop ${many ? 'them' : 'it'} first, or wait until ${they} finish${many ? '' : 'es'}.`
      : `Switching to ${guard.target} changes the files ${many ? 'they are' : 'it is'} reading, so ${many ? 'their' : 'its'} comments would land on the wrong lines. Stop ${many ? 'them' : 'it'} first, or wait until ${they} finish${many ? '' : 'es'}.`;
  const dropped = guard.count > 0 && guard.queued > 0 ? ` Stopping also drops ${guard.queued} queued message${guard.queued === 1 ? '' : 's'}.` : '';
  const stopAndSwitch = () => {
    dismissGuard();
    void stopRunsOnCheckout(guard.repoPath).then(guard.proceed);
  };

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/40 font-sans" onMouseDown={dismissGuard}>
      <div
        role="alertdialog"
        aria-modal="true"
        aria-label={title}
        onMouseDown={(event) => event.stopPropagation()}
        className="mx-4 w-full max-w-[440px] rounded-xl bg-overlay p-5 ring-1 ring-overlay-border"
      >
        <div className="flex items-start gap-3">
          <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-full bg-modified/10 text-modified">
            <AlertCircleIcon className="h-4 w-4" />
          </span>
          <div className="min-w-0">
            <h3 className="text-sm font-semibold text-text">{title}</h3>
            <p className="mt-1 text-xs leading-relaxed text-text-secondary">
              {why}{dropped}
            </p>
          </div>
        </div>
        <div className="mt-5 flex justify-end gap-2">
          <button onClick={dismissGuard} className={buttonOutline}>
            Cancel
          </button>
          <button onClick={stopAndSwitch} className={buttonPrimary} autoFocus>
            {guard.count === 0 ? 'Drop and switch' : 'Stop and switch'}
          </button>
        </div>
      </div>
    </div>
  );
}

function GuardShell(props: { title: string; width?: string; children: ReactNode; actions: ReactNode }) {
  const { title, width = 'max-w-[440px]', children, actions } = props;

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/40 font-sans" onMouseDown={dismissGuard}>
      <div
        role="alertdialog"
        aria-modal="true"
        aria-label={title}
        onMouseDown={(event) => event.stopPropagation()}
        className={cn('mx-4 w-full rounded-xl bg-overlay p-5 ring-1 ring-overlay-border', width)}
      >
        <div className="flex items-start gap-3">
          <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-full bg-modified/10 text-modified">
            <AlertCircleIcon className="h-4 w-4" />
          </span>
          <div className="min-w-0 flex-1">
            <h3 className="text-sm font-semibold text-text">{title}</h3>
            {children}
          </div>
        </div>
        <div className="mt-5 flex justify-end gap-2">{actions}</div>
      </div>
    </div>
  );
}

function WorktreeGuard(props: { guard: Extract<CheckoutGuard, { kind: 'worktree' }> }) {
  const { guard } = props;
  const navigate = useNavigate();

  const copyPath = () => {
    void navigator.clipboard.writeText(guard.task.path).then(() => toast.success('Copied the path'));
  };
  const openWorktree = () => {
    dismissGuard();
    void openTask(guard.task, navigate);
  };

  return (
    <GuardShell
      title={`#${guard.number} is open in a worktree`}
      width="max-w-[480px]"
      actions={
        <>
          <button onClick={dismissGuard} className={buttonOutline}>Cancel</button>
          <button onClick={openWorktree} className={buttonPrimary} autoFocus>Open worktree</button>
        </>
      }
    >
      <p className="mt-1 text-xs leading-relaxed text-text-secondary">A branch can be checked out in only one place, so keep working on it there.</p>
      <div className="mt-2.5 flex items-center gap-1.5 h-7 pl-2.5 pr-1 rounded-md border border-control-border bg-bg-secondary">
        <span className="min-w-0 flex-1 truncate font-mono text-[11px] text-text-secondary" title={guard.task.path}>{guard.task.path}</span>
        <button type="button" onClick={copyPath} aria-label="Copy path" title="Copy path" className="flex size-5 shrink-0 items-center justify-center rounded text-text-muted hover:text-text hover:bg-hover cursor-pointer">
          <CopyIcon size="xs" />
        </button>
      </div>
    </GuardShell>
  );
}

function ElsewhereGuard(props: { guard: Extract<CheckoutGuard, { kind: 'elsewhere' }> }) {
  const { guard } = props;
  const navigate = useNavigate();
  const folder = folderName(guard.path);
  const changes = guard.changes > 0 ? plural(guard.changes, 'uncommitted file') : 'uncommitted changes';

  const openFolder = () => {
    dismissGuard();
    void openRepoAt(guard.path, navigate);
  };

  return (
    <GuardShell
      title={`#${guard.number}’s branch is checked out in ${folder}`}
      width="max-w-[480px]"
      actions={
        <>
          <button onClick={dismissGuard} className={buttonOutline}>Cancel</button>
          <button onClick={openFolder} className={cn(buttonPrimary, 'max-w-[220px]')} title={guard.path} autoFocus>
            <span className="truncate">Open {folder}</span>
          </button>
        </>
      }
    >
      <p className="mt-1 text-xs leading-relaxed text-text-secondary">
        {guard.dirty
          ? <>{folder} has <span className="text-modified">{changes}</span>{guard.agents ? ' and an agent working there' : ''}. A branch can be checked out in only one place, so commit or discard them there first.</>
          : <>An agent is working in {folder}. A branch can be checked out in only one place, so let it finish first.</>}
      </p>
      <p className="mt-1.5 truncate font-mono text-[11px] text-text-muted" title={guard.path}>{shortPath(guard.path)}</p>
    </GuardShell>
  );
}

export function CheckoutGuardDialog() {
  const guard = useCheckoutState((state) => state.guard);
  const choice = useCheckoutState((state) => state.choice);
  const nav = useRepoNav();

  useEffect(() => {
    if (!guard && !choice) {
      return;
    }
    const handleKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.stopPropagation();
        dismissGuard();
        dismissChoice();
      }
    };
    window.addEventListener('keydown', handleKey, true);
    return () => window.removeEventListener('keydown', handleKey, true);
  }, [guard, choice]);

  if (!guard) {
    return choice && choice.repoPath === nav.repoPath ? <PrOpenDialog choice={choice} /> : null;
  }
  if (guard.kind === 'agents') {
    return <AgentsGuard guard={guard} />;
  }
  if (guard.kind === 'worktree') {
    return <WorktreeGuard guard={guard} />;
  }
  if (guard.kind === 'elsewhere') {
    return <ElsewhereGuard guard={guard} />;
  }
  if (guard.kind === 'review') {
    return (
      <ConfirmDialog
        title={`Open #${guard.number} in a worktree?`}
        message={`An agent is reviewing #${guard.number}. Stop it and move the review into the worktree?`}
        confirmLabel="Stop and open"
        tone="primary"
        onCancel={dismissGuard}
        onConfirm={guard.proceed}
      />
    );
  }

  const branch = guard.status.branch ?? 'this commit';
  const target = guard.kind === 'back' ? returnLabel(guard.point) : guard.kind === 'branch' ? guard.branch : `pull request ${guard.label}`;
  const viewChanges = () => {
    dismissGuard();
    nav.toDiff('work');
  };

  return (
    <GuardShell
      title="Commit or discard your changes first"
      actions={
        <>
          <button onClick={dismissGuard} className={buttonOutline}>OK</button>
          <button onClick={viewChanges} className={buttonPrimary} autoFocus>View changes</button>
        </>
      }
    >
      <p className="mt-1 text-xs leading-relaxed text-text-secondary">
        {branch} has {summary(guard.status)} that aren’t committed. Diffity won’t switch to {target} until they’re committed or discarded, so nothing gets mixed up or lost.
      </p>
    </GuardShell>
  );
}
