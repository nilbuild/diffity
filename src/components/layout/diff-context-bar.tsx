import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { create } from 'zustand';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import dayjs from 'dayjs';
import { Skeleton, useLatch } from '../ui/skeleton';
import { SegmentedToggle } from '../ui/segmented-toggle';
import { buttonGhost } from '../ui/button-styles';
import { fetchCommit, fetchDiff, parseCommitRange, parseCommitRef } from '../../lib/api';
import * as tauri from '../../lib/tauri';
import { queryClient } from '../../lib/query-client';
import type { PullRequest } from '../../lib/types';
import { ConfirmDialog } from '../ui/confirm-dialog';
import { Spinner } from '../icons/spinner';
import { cn } from '../../lib/cn';
import { getFilePath } from '../../lib/diff-utils';
import { useCopy } from '../../hooks/use-copy';
import { repoBase, useRepoNav } from '../../hooks/use-repo';
import { gitStatusOptions, useDiffPr, useGitHubPr, useGitStatus, useRepoMeta } from '../../hooks/use-repo-state';
import { closeReview, pullPrComments } from '../../features/pr/pr-checkout';
import { CheckoutMenu } from '../../features/pr/checkout-menu';
import { AuthorAvatar } from './commit-list';
import { isAllChangesRef, isPrShapedRef, prDiffRef, rangeParts, shortBase, uncommittedTwin } from './ref-menu';
import { CheckIcon, ChevronDownIcon, CopyIcon, EyeIcon, GitCompareIcon, HistoryIcon, XIcon } from '../ui/icon';
import { Popover } from '../ui/popover';
import { CompareForm } from './compare-form';
import { TaskRoundBar, useShowsRoundBar } from '../../features/tasks/round-bar';
import { prWords } from '../../lib/repo-forge';

export function useCommitDetails(sha: string | null) {
  return useQuery({
    queryKey: ['commit', sha],
    queryFn: () => fetchCommit(sha ?? ''),
    enabled: !!sha,
    staleTime: Infinity,
  });
}

function CommitHeader(props: { sha: string }) {
  const { sha } = props;
  const nav = useRepoNav();
  const { copied, copy } = useCopy();
  const { data: commit, isLoading } = useCommitDetails(sha);

  if (isLoading) {
    return (
      <div aria-busy className="min-w-0">
        <div className="flex items-center h-6">
          <Skeleton className="h-3.5 w-2/3" />
        </div>
        <div className="mt-0.5 flex items-center gap-2 h-5">
          <Skeleton circle className="w-5 h-5" />
          <Skeleton className="h-2.5 w-48" />
        </div>
      </div>
    );
  }
  return (
    <div className="min-w-0">
      <h2 className="text-[15px] font-semibold leading-6 text-text break-words">{commit?.message ?? `Commit ${sha.slice(0, 7)}`}</h2>
      <div className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-text-secondary">
        {commit && (
          <>
            <AuthorAvatar name={commit.author} email={commit.authorEmail} />
            <span>{commit.author}</span>
            <span className="text-text-muted">·</span>
            <span title={dayjs(commit.date).format('YYYY-MM-DD HH:mm')}>{commit.relativeDate}</span>
            <span className="text-text-muted">·</span>
          </>
        )}
        <button
          onClick={() => copy(sha)}
          className="inline-flex items-center gap-1 font-mono text-[11px] text-text-secondary hover:text-text cursor-pointer"
          title="Copy full commit hash"
        >
          {sha.slice(0, 7)}
          {copied ? <CheckIcon className="w-3 h-3 text-added" /> : <CopyIcon className="w-3 h-3" />}
        </button>
        <span className="text-text-muted">·</span>
        <button
          onClick={() => nav.toHistory(commit?.hash ?? sha)}
          className="inline-flex items-center gap-1 text-text-secondary hover:text-text cursor-pointer"
          title="See this commit in the history graph"
        >
          <HistoryIcon className="w-3 h-3" />
          Show in history
        </button>
      </div>
    </div>
  );
}

function plural(count: number, word: string) {
  return `${count} ${word}${count === 1 ? '' : 's'}`;
}

const NO_PATHS = new Set<string>();

export function UncommittedRing() {
  return <span className="shrink-0 size-[7px] rounded-full border-[1.5px] border-modified" aria-hidden />;
}

function uncommittedFilesOptions(signature: string) {
  return {
    queryKey: ['diff', 'uncommitted-files', signature],
    queryFn: () => fetchDiff(false, 'work', false),
  };
}

function useUncommittedState(): { paths: Set<string> | null; settled: boolean; signature: string | null } {
  const statusQuery = useGitStatus();
  const status = statusQuery.data;
  const dirty = !!status && status.staged + status.unstaged + status.untracked > 0;
  const signature = status ? `${status.staged}/${status.unstaged}/${status.untracked}` : null;
  const filesQuery = useQuery({
    ...uncommittedFilesOptions(signature ?? ''),
    enabled: dirty,
    placeholderData: (previous) => previous,
  });
  const { data } = filesQuery;
  const paths = useMemo(() => (data ? new Set([...data.files.map(getFilePath), ...(data.hiddenFiles ?? [])]) : null), [data]);
  if (!status) {
    return { paths: null, settled: statusQuery.isError, signature };
  }
  if (!dirty) {
    return { paths: NO_PATHS, settled: true, signature };
  }
  return { paths, settled: !!paths || filesQuery.isError, signature };
}

const NO_STATUSES = new Map<string, string>();

/** Uncommitted files by path with their status (added, modified…), from the same query as the paths; empty when clean. */
export function useUncommittedStatuses(): Map<string, string> {
  const { data: status } = useGitStatus();
  const dirty = !!status && status.staged + status.unstaged + status.untracked > 0;
  const signature = status ? `${status.staged}/${status.unstaged}/${status.untracked}` : '';
  const { data } = useQuery({
    ...uncommittedFilesOptions(signature),
    enabled: dirty,
    placeholderData: (previous) => previous,
  });
  return useMemo(() => {
    if (!dirty || !data) {
      return NO_STATUSES;
    }
    return new Map(data.files.map((file) => [getFilePath(file), file.status]));
  }, [dirty, data]);
}

/** Paths with uncommitted changes: empty when the tree is clean, null while still unknown. */
export function useUncommittedPaths(): Set<string> | null {
  return useUncommittedState().paths;
}

/**
 * Suspends until the uncommitted paths are known, so a paired view (`main` / `main...HEAD`) places its comments and
 * counts its uncommitted files from final data instead of moving them once the list arrives.
 */
export function useUncommittedPathsReady(enabled: boolean) {
  const client = useQueryClient();
  const { settled, signature } = useUncommittedState();
  // Only the first render waits: a tree that turns dirty later must not drop a mounted page back to a skeleton.
  const ready = useLatch(settled);
  if (!enabled || ready) {
    return;
  }
  const pending = signature === null
    ? client.fetchQuery(gitStatusOptions())
    : client.fetchQuery(uncommittedFilesOptions(signature));
  throw pending.catch(() => undefined);
}

interface ShownUncommitted {
  ref: string | null;
  paths: Set<string>;
  all: boolean;
}

const NONE = new Set<string>();
const useShownUncommitted = create<ShownUncommitted>(() => ({ ref: null, paths: NONE, all: false }));

/** Records which files of the diff shown at `ref` have uncommitted changes, so file rows and the note read one set. */
export function useTrackShownUncommitted(ref: string, diffPaths: Set<string>, uncommitted: Set<string> | null) {
  useEffect(() => {
    if (!isAllChangesRef(ref) || !uncommitted) {
      useShownUncommitted.setState({ ref, paths: NONE, all: false });
      return;
    }
    const paths = new Set([...diffPaths].filter((path) => uncommitted.has(path)));
    useShownUncommitted.setState({ ref, paths, all: paths.size > 0 && paths.size === diffPaths.size });
  }, [ref, diffPaths, uncommitted]);
}

export function useShownUncommittedState(ref: string | null): { paths: Set<string>; all: boolean } {
  const state = useShownUncommitted();
  if (!ref || state.ref !== ref) {
    return { paths: NONE, all: false };
  }
  return state;
}

/** Files with uncommitted changes (a file both staged and edited counts once); 0 when the tree is clean. */
function useUncommittedFiles(): number {
  const { data: status } = useGitStatus();
  const paths = useUncommittedPaths();
  if (!status) {
    return 0;
  }
  return paths?.size ?? status.staged + status.unstaged + status.untracked;
}

/** The PR view shows commits only, since its comments must sit on lines GitHub has. */
/** The checked-out copy of the PR isn't at its latest commit (new pushes, or a rebase), so the diff is old. */
function PrBehindNotice(props: { pr: PullRequest }) {
  const { pr } = props;
  const nav = useRepoNav();
  const { data: meta } = useRepoMeta();
  const { data: status } = useGitStatus();
  const [busy, setBusy] = useState(false);
  const [confirmReset, setConfirmReset] = useState(false);
  const local = meta?.headSha ?? null;

  if (!local || !pr.headSha || local === pr.headSha) {
    return null;
  }
  // Unpushed commits of your own: the Push button covers it.
  if (status?.upstream && status.ahead > 0 && status.behind === 0) {
    return null;
  }
  const update = async (reset: boolean) => {
    setConfirmReset(false);
    setBusy(true);
    try {
      await tauri.updatePrBranch(nav.repoPath, pr.number, reset);
      queryClient.invalidateQueries();
      toast.success(`Updated to the latest commit of ${prWords().sigil}${pr.number}`);
    } catch (error) {
      if (tauri.isAppError(error) && error.code === 'diverged') {
        setConfirmReset(true);
        return;
      }
      toast.error(`Could not update ${prWords().sigil}${pr.number}`, { description: tauri.errorMessage(error) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex items-center gap-2 shrink-0 h-9 px-5 border-b border-border bg-modified/8 text-[13px] text-text-secondary">
      <span className="w-1.5 h-1.5 rounded-full bg-modified shrink-0" aria-hidden />
      <span className="min-w-0 flex-1 truncate" title={`Reviews and comments use your local copy, and ${prWords().name} only takes comments on the ${prWords().short}'s latest commit`}>
        Your copy is at <code className="font-mono text-xs text-text">{local.slice(0, 7)}</code>, but {prWords().sigil}{pr.number} is at <code className="font-mono text-xs text-text">{pr.headSha.slice(0, 7)}</code>. This diff may be out of date.
      </span>
      <button onClick={() => void update(false)} disabled={busy} className={cn(buttonGhost, 'h-6 px-2 text-xs text-text')}>
        {busy && <Spinner />}
        Update
      </button>
      {confirmReset && (
        <ConfirmDialog
          title={`Reset to the latest ${prWords().sigil}${pr.number}?`}
          message={`${prWords().short} ${prWords().sigil}${pr.number} was rebased or force-pushed, so your copy can't simply move forward. Reset this branch to the ${prWords().short}'s latest commit? Your old commits stay in git's reflog.`}
          confirmLabel="Reset"
          onConfirm={() => void update(true)}
          onCancel={() => setConfirmReset(false)}
        />
      )}
    </div>
  );
}

function PrViewNotice(props: { pr: PullRequest; diffRef: string }) {
  const { pr, diffRef } = props;
  const nav = useRepoNav();
  const { details: branchPr } = useGitHubPr();
  const [busy, setBusy] = useState(false);
  const { data: viewed } = useQuery({
    queryKey: ['resolve-ref', diffRef],
    queryFn: () => tauri.resolveRef(nav.repoPath, diffRef),
    staleTime: 10_000,
  });
  const checkedOut = branchPr?.prNumber === pr.number;
  const shown = viewed?.headSha ?? null;
  const behind = !!shown && !!pr.headSha && shown !== pr.headSha;

  const update = async () => {
    setBusy(true);
    try {
      const fresh = await tauri.viewPr(nav.repoPath, `#${pr.number}`);
      queryClient.setQueryData(['viewed-pr', pr.number], fresh);
      await pullPrComments(nav.repoPath, fresh, diffRef).catch(() => null);
      queryClient.invalidateQueries();
      toast.success(`Showing the latest commit of ${prWords().sigil}${pr.number}`);
    } catch (error) {
      toast.error(`Could not update ${prWords().sigil}${pr.number}`, { description: tauri.errorMessage(error) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={cn('flex items-center gap-2 shrink-0 h-9 px-5 border-b border-border text-[13px] text-text-secondary', behind ? 'bg-modified/8' : 'bg-accent/8')}>
      {behind
        ? <span className="w-1.5 h-1.5 rounded-full bg-modified shrink-0" aria-hidden />
        : <EyeIcon size="xs" className="shrink-0 text-accent" />}
      <span className="min-w-0 flex-1 truncate" title={`Diffity fetched this ${prWords().pr}'s commits without switching your branch. Your uncommitted changes and running agents are untouched.`}>
        {behind
          ? <>{prWords().sigil}{pr.number} has new commits since you opened it. This diff shows <code className="font-mono text-xs text-text">{shown?.slice(0, 7)}</code>.</>
          : checkedOut
            ? <>Also checked out here, on {branchPr?.headRef ?? 'its branch'}.</>
            : <>Read-only. Your branch stays as it is.</>}
      </span>
      {behind && (
        <button onClick={() => void update()} disabled={busy} className={cn(buttonGhost, 'h-6 px-2 text-xs text-text')}>
          {busy && <Spinner />}
          Update
        </button>
      )}
      {!checkedOut && (
        <CheckoutMenu repoPath={nav.repoPath} number={pr.number} stayOn={diffRef} title="Run the code, edit it or let an agent fix comments" />
      )}
      {!checkedOut && (
        <button
          onClick={() => void closeReview(nav.repoPath, pr.number, () => nav.navigate(`${repoBase(nav.repoPath)}/overview`))}
          className={cn(buttonGhost, 'h-6 w-6 p-0 justify-center')}
          title="Close this review. Your comments are kept; open it again any time."
          aria-label={`Close review of ${prWords().sigil}${pr.number}`}
        >
          <XIcon size="xs" />
        </button>
      )}
    </div>
  );
}

/**
 * Switches a branch view between all changes (`main`) and commits only (`main...HEAD`) while the tree is dirty.
 * Both modes share one review, so comments and Viewed marks carry over.
 */
export function ChangesModeSwitch(props: { diffRef: string }) {
  const { diffRef } = props;
  const nav = useRepoNav();
  const files = useUncommittedFiles();
  const { details } = useGitHubPr();
  const twin = uncommittedTwin(diffRef);
  const including = isAllChangesRef(diffRef);
  const forPr = !!details && (diffRef === prDiffRef(details) || twin === prDiffRef(details));

  if (!twin || files === 0) {
    return null;
  }
  const count = plural(files, 'uncommitted file');
  return (
    <SegmentedToggle
      value={including ? 'all' : 'committed'}
      onChange={(value) => {
        if ((value === 'all') !== including) {
          nav.toDiff(twin);
        }
      }}
      labelClassName="text-xs"
      options={[
        {
          value: 'all',
          label: 'All changes',
          icon: <UncommittedRing />,
          title: `Commits on this branch plus ${count}`,
        },
        {
          value: 'committed',
          label: 'Committed only',
          title: forPr
            ? `What the ${prWords().pr} has: ${count} ${files === 1 ? 'isn’t' : 'aren’t'} in it yet. Comments and Viewed marks are shared with All changes`
            : `Only what is committed, like the ${prWords().pr} will see it. Comments and Viewed marks are shared with All changes`,
        },
      ]}
    />
  );
}

function UncommittedNote(props: { diffRef: string }) {
  const nav = useRepoNav();
  const files = useUncommittedFiles();
  const shown = useShownUncommittedState(props.diffRef);
  const twin = uncommittedTwin(props.diffRef);

  if (files === 0 || !twin) {
    return null;
  }
  if (!isAllChangesRef(props.diffRef)) {
    return (
      <span className="shrink-0 text-text-muted">
        ·{' '}
        <button onClick={() => nav.toDiff(twin)} className="cursor-pointer underline decoration-dotted underline-offset-2 hover:text-text" title="Show All changes">
          Uncommitted changes in {plural(files, 'file')} not shown
        </button>
      </span>
    );
  }
  if (shown.paths.size === 0) {
    return null;
  }
  if (shown.all) {
    return <span className="shrink-0 inline-flex items-center gap-1.5">· <UncommittedRing /> Every file has uncommitted changes</span>;
  }
  return (
    <span className="shrink-0 inline-flex items-center gap-1.5" title="Marked with a ring in the file list">
      · <UncommittedRing /> {plural(shown.paths.size, 'uncommitted file')} included
    </span>
  );
}

/** The base in "since it split from <base>": opens Compare to pick another base for the same branch. */
function BasePicker(props: { diffRef: string; base: string }) {
  const { diffRef, base } = props;
  const nav = useRepoNav();
  const [open, setOpen] = useState(false);
  const anchor = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => setOpen(false), []);
  const allChanges = isAllChangesRef(diffRef);
  const baseRef = allChanges ? diffRef : diffRef.split('...')[0];
  const headRef = allChanges ? 'HEAD' : diffRef.split('...')[1] || 'HEAD';

  return (
    <>
      <button
        ref={anchor}
        onClick={() => setOpen(!open)}
        title="Compare against another branch"
        className={cn(
          'inline-flex items-center gap-0.5 -mx-1 px-1 h-5 rounded font-mono text-text align-middle transition-colors cursor-pointer hover:bg-hover',
          open && 'bg-hover',
        )}
      >
        {base}
        <ChevronDownIcon className="w-3 h-3 text-text-secondary" />
      </button>
      <Popover open={open} onClose={close} anchorRef={anchor} width={340} className="p-3 overflow-visible">
        <CompareForm
          defaultBase={baseRef}
          defaultHead={headRef}
          onCompare={(nextBase, nextHead) => {
            close();
            nav.toDiff(allChanges && nextHead === 'HEAD' ? nextBase : `${nextBase}...${nextHead}`);
          }}
        />
      </Popover>
    </>
  );
}

/** A light header at the top of the diff for a commit or a compared range (not a sticky bar). */
export function DiffBanner(props: { diffRef: string }) {
  const { diffRef } = props;
  const { details, viewing } = useDiffPr(diffRef);
  const showsRoundBar = useShowsRoundBar(diffRef);

  if (showsRoundBar || !details || diffRef !== prDiffRef(details)) {
    return null;
  }
  if (viewing) {
    return <PrViewNotice pr={details.pr} diffRef={diffRef} />;
  }
  return <PrBehindNotice pr={details.pr} />;
}

export function DiffContextHeader(props: { diffRef: string }) {
  const { diffRef } = props;
  const { details, loading: prLoading, viewing } = useDiffPr(diffRef);
  const { data: status } = useGitStatus();
  const commitSha = parseCommitRef(diffRef);
  const commitRange = parseCommitRange(diffRef);
  const isPr = details !== null && diffRef === prDiffRef(details);
  const mayBePr = prLoading && isPrShapedRef(diffRef);
  const showsRoundBar = useShowsRoundBar(diffRef);

  if (commitSha) {
    return <CommitHeader sha={commitSha} />;
  }
  if (commitRange) {
    return (
      <div className="flex items-center gap-2 min-w-0 min-h-7 text-xs text-text-secondary">
        <GitCompareIcon size="sm" className="text-text-muted" />
        <span className="truncate">
          Commits <code className="font-mono text-text">{commitRange.from.slice(0, 7)}</code> to <code className="font-mono text-text">{commitRange.to.slice(0, 7)}</code>, both included
        </span>
      </div>
    );
  }
  if (showsRoundBar) {
    return <TaskRoundBar diffRef={diffRef} />;
  }
  if (viewing || isPr) {
    return null;
  }
  if (mayBePr || (!diffRef.includes('..') && !isAllChangesRef(diffRef))) {
    return null;
  }
  const parts = isAllChangesRef(diffRef) ? { base: shortBase(diffRef), head: 'HEAD' } : rangeParts(diffRef);
  const base = parts.base;
  const head = parts.head === 'HEAD' ? status?.branch ?? 'HEAD' : parts.head;
  return (
    <div className="flex items-center gap-x-2 gap-y-1 flex-wrap min-w-0 min-h-7 text-xs text-text-secondary">
      <GitCompareIcon size="sm" className="text-text-muted" />
      <span className="truncate">
        {diffRef.includes('..') && !diffRef.includes('...')
          ? <>Every change after <code className="font-mono text-text">{base}</code>, up to <code className="font-mono text-text">{head}</code></>
          : <>Changes on <code className="font-mono text-text">{head}</code> since it split from <BasePicker diffRef={diffRef} base={base} /></>}
      </span>
      <UncommittedNote diffRef={diffRef} />
    </div>
  );
}
