import { prWords } from '../../lib/repo-forge';
import { useState, type ReactNode } from 'react';
import { toast } from 'sonner';
import * as tauri from '../../lib/tauri';
import { cn } from '../../lib/cn';
import { repoBase, useRepoNav } from '../../hooks/use-repo';
import { queryClient } from '../../lib/query-client';
import type { Task } from '../../lib/types';
import { buttonClaude, buttonOutline, buttonPrimary, inputField } from '../../components/ui/button-styles';
import { ChevronDownIcon, CopyIcon, SparkleIcon } from '../../components/ui/icon';
import { Spinner } from '../../components/icons/spinner';
import { GrowingTextarea } from '../../components/ui/growing-textarea';
import { Popover, useMenu } from '../../components/ui/popover';
import { Skeleton } from '../../components/ui/skeleton';
import { plural } from '../review/review-candidates';
import { RemoveWorktreeDialog } from './remove-worktree';
import { refreshPrWorktree, resolvePullConflicts, usePrWorktreeStatus } from './tasks';

const DEFAULT_MESSAGE = 'Address review comments';

async function pullLatest(task: Task): Promise<boolean> {
  const label = `${prWords().sigil}${task.prNumber}`;
  try {
    await tauri.pullPrWorktree(task.id);
    void queryClient.invalidateQueries();
    toast.success(`Pulled the latest from ${label}`);
    return true;
  } catch (error) {
    refreshPrWorktree(task);
    if (tauri.isAppError(error) && error.code === 'conflict') {
      toast.error(`Your edits conflict with ${label}`, { action: { label: 'Resolve with agent', onClick: () => void resolvePullConflicts(task) } });
      return false;
    }
    toast.error(`Could not pull from ${label}`, { description: tauri.errorMessage(error) });
    return false;
  }
}

async function pushChanges(task: Task, message: string): Promise<boolean> {
  const label = `${prWords().sigil}${task.prNumber}`;
  try {
    await tauri.pushPrWorktree(task.id, message);
    refreshPrWorktree(task);
    toast.success(`Pushed to ${label}`);
    return true;
  } catch (error) {
    refreshPrWorktree(task);
    if (tauri.isAppError(error) && error.code === 'behind') {
      toast.error(`${label} has new commits. Pull them first.`, { action: { label: 'Pull latest', onClick: () => void pullLatest(task) } });
      return false;
    }
    if (tauri.isAppError(error) && error.code === 'merging') {
      toast.error(`Resolve the conflicts with ${label} first`, { action: { label: 'Resolve with agent', onClick: () => void resolvePullConflicts(task) } });
      return false;
    }
    if (tauri.isAppError(error) && error.code === 'no_push_access') {
      toast.error(`Can’t push to ${label}`, { description: error.message });
      return false;
    }
    toast.error(`Could not push to ${label}`, { description: tauri.errorMessage(error) });
    return false;
  }
}

async function finishPull(task: Task): Promise<void> {
  const label = `${prWords().sigil}${task.prNumber}`;
  try {
    await tauri.pullPrWorktree(task.id);
    void queryClient.invalidateQueries();
    refreshPrWorktree(task);
    toast.success(`Pulled the latest from ${label}`);
  } catch (error) {
    refreshPrWorktree(task);
    if (tauri.isAppError(error) && error.code === 'conflict') {
      toast.error('Some conflicts are still unresolved', { action: { label: 'Resolve with agent', onClick: () => void resolvePullConflicts(task) } });
      return;
    }
    toast.error(`Could not pull from ${label}`, { description: tauri.errorMessage(error) });
  }
}

async function copyPatch(task: Task) {
  try {
    await navigator.clipboard.writeText(await tauri.prWorktreePatch(task.id));
    toast.success('Copied the patch');
  } catch (error) {
    toast.error('Could not copy the patch', { description: tauri.errorMessage(error) });
  }
}

async function abortPull(task: Task) {
  try {
    await tauri.abortPrPull(task.id);
    void queryClient.invalidateQueries();
    refreshPrWorktree(task);
  } catch (error) {
    refreshPrWorktree(task);
    toast.error('Could not abort the merge', { description: tauri.errorMessage(error) });
  }
}

function PushButton(props: { task: Task; localBranch: string; pushTarget: string }) {
  const { task, localBranch, pushTarget } = props;
  const menu = useMenu();
  const [message, setMessage] = useState(DEFAULT_MESSAGE);
  const [busy, setBusy] = useState(false);
  const label = `Push to ${prWords().sigil}${task.prNumber}`;

  const push = async () => {
    if (busy) {
      return;
    }
    setBusy(true);
    const done = await pushChanges(task, message.trim() || DEFAULT_MESSAGE);
    setBusy(false);
    if (done) {
      menu.close();
      setMessage(DEFAULT_MESSAGE);
    }
  };

  return (
    <>
      <button
        ref={menu.anchorRef}
        onClick={menu.toggle}
        aria-haspopup="menu"
        aria-expanded={menu.open}
        title={`Pushes ${localBranch} to ${pushTarget}`}
        className={cn(buttonPrimary, 'shrink-0')}
      >
        {label}
        <ChevronDownIcon size="xs" className="shrink-0" />
      </button>
      <Popover open={menu.open} onClose={menu.close} anchorRef={menu.anchorRef} align="end" width={340} className="p-3">
        <form
          className="flex flex-col gap-2.5"
          onSubmit={(event) => {
            event.preventDefault();
            void push();
          }}
        >
          <p className="text-xs leading-4 text-text-secondary">
            Pushes <span className="font-mono text-text">{localBranch}</span> to <span className="font-mono text-text">{pushTarget}</span>
          </p>
          <label htmlFor="pr-push-message" className="text-xs text-text-secondary">Commit message</label>
          <GrowingTextarea
            id="pr-push-message"
            value={message}
            onChange={(event) => setMessage(event.target.value)}
            rows={3}
            growTo={160}
            autoFocus
            className={cn(inputField, 'h-auto py-2 leading-5 text-xs')}
          />
          <p className="text-[11.5px] leading-4 text-text-muted">Tests and typecheck don’t run here (no dependencies installed). CI will check.</p>
          <div className="flex justify-end">
            <button type="submit" disabled={busy} className={buttonPrimary}>
              {busy && <Spinner className="w-3.5 h-3.5" />}
              Push
            </button>
          </div>
        </form>
      </Popover>
    </>
  );
}

const SHELL = 'flex flex-wrap items-center gap-x-4 gap-y-3 min-h-[62px] px-4 py-3 rounded-lg border border-border bg-bg-secondary';

function Shell(props: { label: string; title?: string; detail?: ReactNode; titleMuted?: boolean; children?: ReactNode; busy?: boolean }) {
  const { label, title, detail, titleMuted = false, children, busy } = props;

  return (
    <section aria-label={label} aria-busy={busy} className={SHELL}>
      <div className="flex-1 min-w-[240px]">
        {title ? (
          <h3 className={cn('text-[13px] font-medium leading-5', titleMuted ? 'text-text-muted' : 'text-text')}>{title}</h3>
        ) : (
          <Skeleton className="w-40 h-3.5" />
        )}
        {title && detail ? <p className="text-xs leading-4 text-text-secondary">{detail}</p> : null}
      </div>
      {children && <div className="flex flex-wrap items-center gap-2">{children}</div>}
    </section>
  );
}

/** The end of a PR worktree's diff: whether your edits are on the pull request, and how to get them there. */
export function PrPushBar(props: { task: Task }) {
  const { task } = props;
  const nav = useRepoNav();
  const { data: status, isFetching, isError, refetch } = usePrWorktreeStatus(task);
  const [pulling, setPulling] = useState(false);
  const [aborting, setAborting] = useState(false);
  const [finishing, setFinishing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const label = `${prWords().sigil}${task.prNumber}`;
  const regionLabel = `Sync with ${label}`;

  if (!status && !isError) {
    return <Shell label={regionLabel} busy />;
  }

  const retry = (
    <button onClick={() => void refetch()} disabled={isFetching} className="inline-flex items-center gap-1 text-text-secondary underline-offset-2 hover:text-text hover:underline cursor-pointer disabled:cursor-default">
      {isFetching && <Spinner className="w-3 h-3" />}
      Retry
    </button>
  );
  const offline = (
    <span className="text-text-muted">
      Couldn’t reach the remote · {retry}
    </span>
  );

  if (!status) {
    return <Shell label={regionLabel} title={`Couldn’t check ${label}`} titleMuted detail={offline} />;
  }

  const ended = task.mergedAt ? 'merged' : status.ended;
  if (ended) {
    return (
      <>
        <Shell label={regionLabel} title={`${label} was ${ended}`} detail={ended === 'merged' ? 'Nothing left to push. You can remove this worktree.' : 'You can remove this worktree when you’re done.'}>
          <button onClick={() => setRemoving(true)} className={buttonOutline}>Remove worktree</button>
        </Shell>
        {removing && (
          <RemoveWorktreeDialog
            task={task}
            onClose={() => setRemoving(false)}
            onRemoved={() => nav.navigate(`${repoBase(task.repoPath)}/overview`)}
          />
        )}
      </>
    );
  }
  if (status.merging) {
    const count = status.conflicts.length;
    return (
      <Shell label={regionLabel} title={count > 0 ? `Conflicts with ${label} in ${plural(count, 'file')}` : `Finishing the merge with ${label}`} detail="Resolve them, then finish the pull.">
        <button
          onClick={() => {
            setAborting(true);
            void abortPull(task).finally(() => setAborting(false));
          }}
          disabled={aborting}
          className={buttonOutline}
        >
          {aborting && <Spinner className="w-3.5 h-3.5" />}
          Abort
        </button>
        <button
          onClick={() => {
            setFinishing(true);
            void finishPull(task).finally(() => setFinishing(false));
          }}
          disabled={finishing}
          className={buttonOutline}
          title="Use this once the conflicts are resolved"
        >
          {finishing && <Spinner className="w-3.5 h-3.5" />}
          Finish pull
        </button>
        <button onClick={() => void resolvePullConflicts(task, status.conflicts)} className={buttonClaude}>
          <SparkleIcon size="sm" />
          Resolve with agent
        </button>
      </Shell>
    );
  }
  if (status.behind > 0) {
    const pull = async () => {
      setPulling(true);
      await pullLatest(task);
      setPulling(false);
    };
    return (
      <Shell label={regionLabel} title={`${label} has ${plural(status.behind, 'new commit')}`} detail={status.offline ? offline : 'Pull them in to stay in sync.'}>
        <button onClick={() => void pull()} disabled={pulling} className={buttonOutline}>
          {pulling && <Spinner className="w-3.5 h-3.5" />}
          Pull latest
        </button>
      </Shell>
    );
  }
  const hasChanges = status.dirty || status.unpushed > 0;
  if (!status.canPush) {
    return (
      <Shell label={regionLabel} title={status.reason ?? `You can’t push to ${label}`} titleMuted detail={hasChanges ? 'Your edits stay here. Copy them as a patch to share.' : undefined}>
        {hasChanges && (
          <button onClick={() => void copyPatch(task)} className={buttonOutline}>
            <CopyIcon size="sm" />
            Copy patch
          </button>
        )}
      </Shell>
    );
  }
  if (!hasChanges) {
    return <Shell label={regionLabel} title={`Up to date with ${label}`} titleMuted detail={status.offline ? offline : undefined} />;
  }
  return (
    <Shell
      label={regionLabel}
      title={status.unpushed > 0 ? `${plural(status.unpushed, 'change')} not pushed to ${label}` : `Changes not pushed to ${label}`}
      detail={status.offline ? offline : undefined}
    >
      <PushButton task={task} localBranch={status.localBranch} pushTarget={status.pushTarget} />
    </Shell>
  );
}
