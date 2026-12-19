import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { UncommittedRing } from './diff-context-bar';
import { useInfo } from '../../hooks/use-info';
import { expectsPullRequest, useBaseBranchState, useBranches, useForgeName, useGitHubAuth, useGitHubPr, useGitStatus, useRecentCommits, useRepoMeta, useWorktrees } from '../../hooks/use-repo-state';
import { forgeName } from '../../lib/forge';
import { openRepoAt, shortPath } from '../../features/welcome/recent-repos';
import { useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { toast } from 'sonner';
import { gitHeldPrs, openUrl } from '../../lib/tauri';
import { diffOptions } from '../../queries/diff';
import { ReviewPopover, requestAskClaude } from '../../features/claude/review-form';
import { agentMeta } from '../../features/claude/agents';
import { usePullRequests } from '../../features/pr/pull-requests-dialog';
import { checkoutPullRequest, clearFailedOpen, openPrWorktree, openPullRequestIn, openViewedReview, reviewEnded, useCheckoutState, useMergeLeftoverReview, usePrWorkMode, folderName, uncommittedFileCount, useViewedPrs } from '../../features/pr/pr-checkout';
import { prViewRefFor, viewedPrNumber } from '../../lib/pr-ref';
import { WorkingBadge } from '../ui/working-badge';
import { BranchSwitcher } from '../../features/pr/branch-switcher';
import { useEditorNameState } from '../../hooks/use-editor-name';
import { TREE_REF } from '../../lib/types';
import { CommitList, commitListOptions } from './commit-list';
import { DiffStatBar } from '../ui/diff-stat-bar';
import { ListRow, ListRowSkeleton, StatCell } from '../ui/list-row';
import { NewTaskButton, TaskSections } from '../../features/tasks/task-list';
import { RemoveWorktreeDialog } from '../../features/tasks/remove-worktree';
import { isBusy, isPrTask, prTitleOf, statusLabel, useRepoTasks, useTaskStatuses, useUnsavedWorktrees } from '../../features/tasks/tasks';
import { openTask } from '../../features/tasks/task-menu';
import type { Task } from '../../lib/types';
import { Skeleton, useElapsed, useLatch, useRevealClass } from '../ui/skeleton';
import { HomeSkeletonBody } from './home-skeleton';
import { relative } from '../../features/pr/pr-meta';
import { Spinner } from '../icons/spinner';
import { hideStaticSplash } from './skeleton';
import { Workspace } from './title-bar';
import { HomeTitleBar } from './home-title-bar';
import { StatusBar } from './status-bar';
import { commitRef, errorMessage, openInEditor } from '../../lib/api';
import { prDiffRef } from './ref-menu';
import { useRepoNav } from '../../hooks/use-repo';
import { isOpenThread, useRepoThreads } from '../../hooks/use-repo-threads';
import { openSettingsAt } from '../../lib/ui-store';
import { cn } from '../../lib/cn';
import { buttonClaude, buttonGhost, buttonOutline, buttonPrimary } from '../ui/button-styles';
import { AlertCircleIcon, ArrowLeftIcon, ChangesIcon, CheckCircleIcon, ChevronDownIcon, CommentIcon, GitCommitIcon, EditorIcon, FilesIcon, FolderSimpleIcon, GitCompareIcon, RepoForgeIcon, GitPullRequestIcon, HistoryIcon, RefreshIcon, SparkleIcon, TrashIcon } from '../ui/icon';
import { shortcutHint } from '../../lib/shortcuts';
import { Popover } from '../ui/popover';
import { Panel } from '../ui/panel';
import { CompareForm } from './compare-form';
import { useRestoredScroll, useViewState } from '../../lib/view-state';
import { useNavigate } from 'react-router';
import { clearSkippedView, diffRefOf, useSkippedView } from '../../features/welcome/resume';
import { commentOf, runLabel, runVerb, runViewLabel, showRun, useRunningRuns } from '../../features/claude/claude-runner';
import { sameView } from '../../features/claude/conversation';
import { prWords } from '../../lib/repo-forge';

interface DashboardProps {
  onNavigate: (ref: string) => void;
}

function HeldWorktreeTag(props: { path: string }) {
  const { data } = useQuery({ queryKey: ['uncommitted-at', props.path], queryFn: () => uncommittedFileCount(props.path), staleTime: 15_000, retry: false });
  const changes = data ?? 0;
  const title = `Checked out in ${shortPath(props.path)}${changes > 0 ? `, with ${changes} uncommitted file${changes === 1 ? '' : 's'}` : ''}`;

  return (
    <span className="shrink-0 min-w-0 max-w-[45%] inline-flex items-center gap-1 px-1.5 rounded-full bg-fill text-[10px] font-medium text-text-secondary" title={title}>
      <span className="truncate">In {folderName(props.path)}</span>
      {changes > 0 && (
        <span className="shrink-0 inline-flex items-center gap-1 text-modified">
          · <UncommittedRing /> {changes} uncommitted
        </span>
      )}
    </span>
  );
}

function ComparePopover(props: { onNavigate: (ref: string) => void; defaultBase: string | null; label?: string; className?: string }) {
  const { onNavigate, defaultBase, label, className } = props;
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const close = useCallback(() => setOpen(false), []);

  return (
    <div className="relative shrink-0" ref={ref}>
      <button
        onClick={() => setOpen(!open)}
        className={cn(buttonOutline, className, open && 'bg-fill-hover')}
        title="Compare two branches, tags or commits"
      >
        <GitCompareIcon className="w-3.5 h-3.5 text-text-secondary" />
        {label ?? 'Compare'}
        {!label && (
          <ChevronDownIcon className="w-3 h-3 text-text-secondary" />
        )}
      </button>
      <Popover open={open} onClose={close} anchorRef={ref} align="end" width={340} className="p-3 overflow-visible">
        <CompareForm
          defaultBase={defaultBase}
          onCompare={(base, head) => {
            close();
            onNavigate(`${base}...${head}`);
          }}
        />
      </Popover>
    </div>
  );
}

type DiffSummary = { files: number; additions: number; deletions: number };

function useDiffSummary(ref: string | null): { summary: DiffSummary | null; loading: boolean } {
  const query = useQuery({ ...diffOptions(false, ref ?? undefined), enabled: !!ref });
  if (!ref) {
    return { summary: null, loading: false };
  }
  if (!query.data) {
    return { summary: null, loading: query.isPending && !query.isError };
  }
  return {
    summary: { files: query.data.files.length, additions: query.data.stats.totalAdditions, deletions: query.data.stats.totalDeletions },
    loading: false,
  };
}

function StatLine(props: { summary: DiffSummary }) {
  const { summary } = props;

  return (
    <span className="inline-flex shrink-0 items-center gap-2.5 whitespace-nowrap text-xs tabular-nums">
      <span className="text-text-secondary">{summary.files} file{summary.files === 1 ? '' : 's'}</span>
      {summary.additions > 0 && <span className="font-mono text-diff-added">+{summary.additions}</span>}
      {summary.deletions > 0 && <span className="font-mono text-diff-deleted">−{summary.deletions}</span>}
      <DiffStatBar additions={summary.additions} deletions={summary.deletions} />
    </span>
  );
}

function OpenComments(props: { count: number }) {
  const { count } = props;

  return (
    <span className="shrink-0 inline-flex items-center gap-1 tabular-nums" title={`${count} open comment${count === 1 ? '' : 's'}`}>
      <CommentIcon size="xs" />
      {count}
    </span>
  );
}

interface Candidate {
  key: string;
  ref: string;
  icon: ReactNode;
  eyebrow: string;
  title: string;
  explain: string;
  summary: DiffSummary | null;
  summaryLoading?: boolean;
  /** What the primary button does, e.g. "View changes", "Compare with main". */
  action: string;
  run?: () => void;
}

/** What to look at first, as one bar: what it is and its size on the left, the actions on the right. */
function Hero(props: { item: Candidate; working: { label: string; open: () => void } | null; onReview: (ref: string) => void; className?: string }) {
  const { item, working, onReview, className } = props;
  const [asking, setAsking] = useState(false);
  const askRef = useRef<HTMLButtonElement>(null);

  return (
    <section className={cn('mt-6 flex flex-wrap items-center gap-x-4 gap-y-3 rounded-xl border border-border bg-bg-secondary px-4 py-3.5', className)}>
      <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-fill text-text-secondary">{item.icon}</span>
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-baseline gap-2">
          <h2 className="truncate text-[14px] font-semibold text-text" title={item.title}>{item.title}</h2>
          <span className="shrink-0 text-[11px] font-medium text-text-muted">Up next · {item.eyebrow}</span>
        </div>
        <div className="mt-0.5 flex min-w-0 items-center gap-3">
          {item.summary && <StatLine summary={item.summary} />}
          {!item.summary && item.summaryLoading && <Skeleton className="w-36 h-3" />}
          {item.explain && <span className="truncate text-xs text-text-muted">{item.explain}</span>}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-2">
        {working ? (
          <button onClick={working.open} className={buttonClaude} title="See what it's doing">
            <Spinner className="w-3.5 h-3.5" />
            {working.label}
          </button>
        ) : (
          <button ref={askRef} onClick={() => setAsking(!asking)} className={buttonClaude} aria-expanded={asking}>
            <SparkleIcon size="sm" />
            Review changes
          </button>
        )}
        <button onClick={() => (item.run ? item.run() : onReview(item.ref))} className={buttonPrimary}>
          {item.action}
        </button>
        <ReviewPopover
          open={asking}
          onClose={() => setAsking(false)}
          anchorRef={askRef}
          diffRef={item.ref}
          sessionId={null}
          onStarted={() => onReview(item.ref)}
        />
      </div>
    </section>
  );
}

const PR_ROWS_KEY = 'diffity-open-pr-rows';

/** How many "Open pull requests" rows this repository showed last time, so their placeholder takes the same space. */
function readPrRows(repoPath: string): number {
  try {
    const stored = JSON.parse(localStorage.getItem(PR_ROWS_KEY) ?? '{}') as Record<string, number>;
    return stored[repoPath] ?? 2;
  } catch {
    return 2;
  }
}

function writePrRows(repoPath: string, rows: number) {
  try {
    const stored = JSON.parse(localStorage.getItem(PR_ROWS_KEY) ?? '{}') as Record<string, number>;
    if (stored[repoPath] === rows) {
      return;
    }
    stored[repoPath] = rows;
    localStorage.setItem(PR_ROWS_KEY, JSON.stringify(stored));
  } catch {
    return;
  }
}

/** Looking at the code itself, beside reviewing its changes: in the file browser or the editor. */
function HomeActions(props: { editorName: string }) {
  const { editorName } = props;
  const nav = useRepoNav();

  return (
    <>
      <button onClick={() => nav.toTree()} className={cn(buttonOutline, 'h-7')} title="Browse and comment on any file">
        <FilesIcon size="sm" className="text-text-secondary" />
        Browse files
      </button>
      <button
        onClick={() => openInEditor('').catch((error) => toast.error('Could not open the editor', { description: errorMessage(error) }))}
        className={cn(buttonOutline, 'h-7')}
      >
        <EditorIcon size="sm" className="text-text-secondary" />
        Open in {editorName}
      </button>
    </>
  );
}

/** When switching here skipped the view you had open (stale and nothing unfinished), a way back to it. */
function ContinueView(props: { repoPath: string }) {
  const { repoPath } = props;
  const navigate = useNavigate();
  const location = useSkippedView((state) => state.byRepo[repoPath] ?? null);

  const ref = location ? diffRefOf(repoPath, location) : null;
  if (!location || !ref) {
    return null;
  }
  return (
    <button
      type="button"
      onClick={() => {
        clearSkippedView(repoPath);
        navigate(location);
      }}
      className="mt-2 inline-flex items-center gap-1.5 h-6 px-2 -ml-2 rounded-md text-xs text-text-secondary hover:text-text hover:bg-hover cursor-pointer"
    >
      <ArrowLeftIcon size="xs" />
      Continue where you left off: <span className="text-text">{runViewLabel(repoPath, ref)}</span>
    </button>
  );
}

function OpeningMeta(props: { number: number; text: string; failed?: boolean }) {
  const { number, text, failed = false } = props;

  return (
    <>
      <span className="tabular-nums">{prWords().sigil}{number}</span>
      <span aria-hidden>·</span>
      <span className={cn('truncate', failed ? 'text-deleted' : 'text-text-secondary')} title={failed ? text : undefined}>{text}</span>
    </>
  );
}

function RetryButton(props: { onRetry: () => void }) {
  const { onRetry } = props;

  return (
    <button
      onClick={(event) => {
        event.stopPropagation();
        onRetry();
      }}
      onKeyDown={(event) => event.stopPropagation()}
      className={cn(buttonOutline, 'h-6 px-2 text-xs')}
    >
      <RefreshIcon size="xs" className="text-text-secondary" />
      Retry
    </button>
  );
}

interface PrRowLook {
  icon: ReactNode;
  meta: ReactNode;
  stats?: ReactNode;
}

function usePrRowOpening(repoPath: string) {
  const busy = useCheckoutState((state) => state.busy !== null);
  const openingLabel = useCheckoutState((state) => (state.progress?.repoPath === repoPath ? state.busy : null));
  const openingStep = useCheckoutState((state) => state.progress?.step ?? null);
  const failed = useCheckoutState((state) => (state.failed?.repoPath === repoPath ? state.failed : null));

  useEffect(() => () => clearFailedOpen(), []);

  return (number: number, look: PrRowLook, open: () => void) => {
    const label = `#${number}`;
    const onClick = () => {
      if (busy) {
        return;
      }
      open();
    };
    if (openingLabel === label) {
      return {
        icon: <Spinner className="w-3.5 h-3.5 text-text-secondary" label="Opening" />,
        meta: <OpeningMeta number={number} text={openingStep ?? 'Opening…'} />,
        stats: look.stats,
        tone: 'busy' as const,
        onClick,
      };
    }
    if (failed?.label === label) {
      return {
        icon: <AlertCircleIcon size="sm" className="text-deleted" />,
        meta: <OpeningMeta number={number} text={`Could not open: ${failed.message}`} failed />,
        stats: <RetryButton onRetry={onClick} />,
        tone: 'failed' as const,
        onClick,
      };
    }
    return { ...look, tone: undefined, onClick };
  };
}

export function Dashboard(props: DashboardProps) {
  const { onNavigate } = props;
  const nav = useRepoNav();
  const prRow = usePrRowOpening(nav.repoPath);
  const { data: info } = useInfo();
  const statusQuery = useGitStatus();
  const status = statusQuery.data;
  const metaQuery = useRepoMeta();
  const branchesQuery = useBranches();
  const { details, hasRemote, loading: prLoading } = useGitHubPr();
  const authQuery = useGitHubAuth();
  const forge = useForgeName();
  const auth = authQuery.data;
  const threadsQuery = useRepoThreads();
  const repoThreads = threadsQuery.data;
  const branch = status?.branch ?? info?.branch ?? null;
  const { base, pending: basePending } = useBaseBranchState(details?.pr ?? null, branch);
  const mainRef = useRef<HTMLElement>(null);
  useRestoredScroll(mainRef, 'home:scroll');
  const recentQuery = useRecentCommits(1);
  const recent = recentQuery.data;
  const historyQuery = useInfiniteQuery(commitListOptions(''));
  const editor = useEditorNameState();
  const branchPrKey = `${nav.repoPath}\n${status?.branch ?? info?.branch ?? ''}`;
  const expectPr = hasRemote && auth?.authenticated !== false && expectsPullRequest(branchPrKey, status?.branch ?? null, status?.upstream);
  const prBudgetSpent = useElapsed(expectPr ? 1500 : 600);
  const listBudgetSpent = useElapsed(600);
  const localBudgetSpent = useElapsed(3000);
  const repoTasks = useRepoTasks(nav.repoPath);
  const hasTasks = repoTasks.some((task) => !isPrTask(task));
  const worktrees = repoTasks.filter(isPrTask);
  const worktreeNumbers = new Set(worktrees.map((task) => task.prNumber));
  const worktreeStatuses = useTaskStatuses(worktrees);
  const unsavedWorktrees = useUnsavedWorktrees(worktrees, worktreeStatuses);
  const { mode: workMode } = usePrWorkMode();
  const { data: gitTrees } = useWorktrees();
  const heldBy = (number: number) => heldPrs?.find((item) => item.number === number)?.path ?? null;
  const heldActions = (path: string, number: number, stayOn?: string) => [
    { label: `Open ${folderName(path)}`, title: shortPath(path), icon: <FolderSimpleIcon size="sm" />, separated: true, onSelect: () => void openRepoAt(path, nav.navigate) },
    { label: 'Check out here…', title: `Move the ${prWords().short}’s branch to this folder`, icon: <GitPullRequestIcon size="sm" />, onSelect: () => void checkoutPullRequest(nav.repoPath, `${prWords().sigil}${number}`, nav, stayOn) },
  ];
  const workActions = (number: number, stayOn?: string) => {
    const worktree = { label: 'Open in worktree', title: 'Edit in a separate folder; your branch stays as it is', icon: <FolderSimpleIcon size="sm" />, onSelect: () => void openPrWorktree(nav.repoPath, number, nav) };
    const checkout = { label: 'Check out', title: `Switch this folder to the ${prWords().short}’s branch to edit it`, icon: <GitPullRequestIcon size="sm" />, onSelect: () => void checkoutPullRequest(nav.repoPath, `${prWords().sigil}${number}`, nav, stayOn) };
    return workMode === 'checkout' ? [{ ...checkout, separated: true }, worktree] : [{ ...worktree, separated: true }, checkout];
  };
  const githubAction = (url: string) => ({ label: `Open on ${forgeName(url)}`, icon: <RepoForgeIcon size="sm" />, separated: true, onSelect: () => void openUrl(url) });
  const [removing, setRemoving] = useState<Task | null>(null);
  const runs = useRunningRuns(nav.repoPath);
  const runOn = (ref: string) => runs.find((item) => sameView(item.ref, ref) && !commentOf(item.action)) ?? null;
  const workingOn = (ref: string) => {
    const run = runOn(ref);
    return run ? runLabel(run.action, agentMeta(run.agentId ?? 'claude').short, !!run.context.conversation) : null;
  };
  const verbOn = (ref: string) => {
    const run = runOn(ref);
    return run ? runVerb(run.action, !!run.context.conversation) : null;
  };
  const heroWorking = (ref: string) => {
    const run = runOn(ref);
    return run ? { label: workingOn(ref)!, open: () => showRun(run) } : null;
  };
  const [historyOpen, setHistoryOpen] = useViewState<boolean | null>('home:history-open', null);
  const showHistory = historyOpen ?? !hasTasks;

  useEffect(() => {
    hideStaticSplash();
  }, []);

  const uncommitted = status ? status.staged + status.unstaged + status.untracked : 0;
  const branchBase = !details && base && branch && branch !== base && base.replace(/^(origin|upstream)\//, '') !== branch ? base : null;
  const branchRef = branchBase ? `${branchBase}...HEAD` : null;
  const prRef = details?.pr.state === 'OPEN' ? prDiffRef(details) : null;
  const last = recent?.commits[0] ?? null;

  const work = useDiffSummary(uncommitted > 0 ? 'work' : null);
  const prDiff = useDiffSummary(prRef);
  const branchDiff = useDiffSummary(branchRef);
  const prs = usePullRequests(hasRemote && !!auth?.authenticated);
  const prsLoading = hasRemote && !!auth?.authenticated && prs.isPending && !prs.isError;
  const prHeads = (prs.data ?? []).map((pr) => ({ number: pr.number, headRef: pr.headRef, headRepo: pr.headRepo }));
  const otherTrees = (gitTrees ?? []).filter((tree) => !tree.isCurrent && tree.branch);
  const { data: heldPrs } = useQuery({
    queryKey: ['held-prs', nav.repoPath, otherTrees.map((tree) => `${tree.path}:${tree.branch}`).join('|'), prHeads.map((head) => `${head.number}:${head.headRepo}:${head.headRef}`).join('|')],
    queryFn: () => gitHeldPrs(nav.repoPath, prHeads),
    enabled: otherTrees.length > 0 && prHeads.length > 0,
    staleTime: 30_000,
    retry: false,
  });
  const viewedQuery = useViewedPrs(nav.repoPath, hasRemote, true);
  useMergeLeftoverReview(nav.repoPath, viewedQuery.data, details?.prNumber ?? null);
  const viewedReviews = (viewedQuery.data ?? []).filter((pr) => pr.number !== details?.prNumber);
  const openReviews = viewedReviews.filter((pr) => !reviewEnded(pr) && !worktreeNumbers.has(pr.number));
  const reviewRef = (pr: { number: number; baseRef: string; baseRemote: string | null }) => (pr.baseRef ? prViewRefFor(pr) : null);
  const reviewRefs = new Set(viewedReviews.map(reviewRef).filter((ref): ref is string => !!ref));
  const reviewNumbers = new Set(viewedReviews.map((pr) => pr.number));

  const settled = (query: { isPending: boolean; isError: boolean; fetchStatus: string }) => !query.isPending || query.isError || query.fetchStatus === 'idle';
  const localSettled = settled(statusQuery) && settled(metaQuery) && settled(branchesQuery) && settled(threadsQuery) && settled(recentQuery) && settled(historyQuery) && settled(viewedQuery)
    && (localBudgetSpent || (!basePending && !work.loading && !branchDiff.loading));
  const prSettled = settled(metaQuery) && (!hasRemote || (settled(authQuery) && !prLoading));
  const ready = useLatch(localSettled && (prSettled || prBudgetSpent) && (!prsLoading || listBudgetSpent));
  const reveal = useRevealClass(!ready);

  const candidates: Candidate[] = [];
  if (uncommitted > 0) {
    const files = work.summary?.files ?? uncommitted;
    candidates.push({
      key: 'work', ref: 'work', icon: <ChangesIcon size="sm" />, eyebrow: 'Uncommitted changes',
      title: `${files} file${files === 1 ? '' : 's'} changed since your last commit`,
      explain: [status?.staged ? `${status.staged} staged` : null, status?.unstaged ? `${status.unstaged} unstaged` : null, status?.untracked ? `${status.untracked} new` : null].filter(Boolean).join(' · '),
      summary: work.summary,
      summaryLoading: work.loading,
      action: 'View changes',
    });
  }
  if (branchRef && base && branchDiff.summary && branchDiff.summary.files > 0) {
    candidates.push({
      key: 'branch', ref: base, icon: <GitCompareIcon size="sm" />, eyebrow: 'This branch',
      title: `${branch} vs ${base.replace(/^origin\//, '')}`,
      explain: `Everything on this branch since it split from ${base.replace(/^origin\//, '')}`,
      summary: branchDiff.summary,
      action: 'View diff',
    });
  }
  const askClaudeFor = (ref: string) => {
    onNavigate(ref);
    requestAskClaude(ref);
  };

  const signedOutEarly = hasRemote && !!auth && !auth.authenticated;
  const openThreads = (repoThreads ?? []).filter((thread) => isOpenThread(thread) && !thread.otherBranch && !thread.unassigned);
  const threadGroups = new Map<string, { label: string; count: number; claude: number }>();
  for (const thread of openThreads) {
    const group = threadGroups.get(thread.ref) ?? { label: runViewLabel(nav.repoPath, thread.ref), count: 0, claude: 0 };
    group.count += 1;
    if (thread.authorType === 'agent') {
      group.claude += 1;
    }
    threadGroups.set(thread.ref, group);
  }
  const goToComments = (ref: string) => {
    if (ref === TREE_REF) {
      nav.toTree();
      return;
    }
    onNavigate(ref);
  };
  const ownCommentGroups = [...threadGroups.entries()].filter(([ref]) => !reviewRefs.has(ref) && viewedPrNumber(ref) === null);
  const ownCommentCount = ownCommentGroups.reduce((sum, [, group]) => sum + group.count, 0);
  const firstCommentGroup = ownCommentGroups.find(([ref]) => ref !== prRef);
  if (candidates.length === 0 && firstCommentGroup) {
    const [ref, group] = firstCommentGroup;
    candidates.push({
      key: 'comments', ref, icon: <CommentIcon size="sm" className={group.claude > 0 ? 'text-claude' : undefined} />, eyebrow: 'Open comments',
      title: `${ownCommentCount} open comment${ownCommentCount === 1 ? '' : 's'} to address`,
      explain: `${group.count} in ${group.label}${ownCommentGroups.length > 1 ? ` and more in ${ownCommentGroups.length - 1} other view${ownCommentGroups.length === 2 ? '' : 's'}` : ''}`,
      summary: null,
      action: 'Go to comments',
      run: () => goToComments(ref),
    });
  }
  // A view's open comments show on its own card or row, so they don't get a second row in "To review".
  for (const candidate of candidates) {
    const group = threadGroups.get(candidate.ref);
    if (group && candidate.key !== 'comments') {
      candidate.explain = [candidate.explain, `${group.count} open comment${group.count === 1 ? '' : 's'}`].filter(Boolean).join(' · ');
    }
  }
  const candidateRefs = new Set(candidates.map((candidate) => candidate.ref));
  const otherCommentGroups = [...threadGroups.entries()].filter(([ref]) => !candidateRefs.has(ref) && !reviewRefs.has(ref) && ref !== prRef);
  const [hero, ...queue] = candidates;
  const firstHeroKey = useRef<string | null | undefined>(undefined);
  if (ready && firstHeroKey.current === undefined) {
    firstHeroKey.current = hero?.key ?? null;
  }
  const heroUpgraded = ready && firstHeroKey.current !== (hero?.key ?? null);
  const otherPrs = signedOutEarly ? [] : (prs.data ?? []).filter((pr) => pr.number !== details?.prNumber && !reviewNumbers.has(pr.number) && !worktreeNumbers.has(pr.number)).slice(0, 5);
  const prPlaceholderRows = prsLoading ? readPrRows(nav.repoPath) : 0;

  useEffect(() => {
    if (!prs.data || prLoading) {
      return;
    }
    writePrRows(nav.repoPath, otherPrs.length);
  }, [prs.data, prLoading, otherPrs.length, nav.repoPath]);

  const statusParts: ReactNode[] = [];
  const uncommittedFiles = work.summary?.files ?? uncommitted;
  statusParts.push(uncommitted > 0 ? `${uncommittedFiles} uncommitted file${uncommittedFiles === 1 ? '' : 's'}` : <span key="clean" className="inline-flex items-center gap-1 text-added"><CheckCircleIcon size="xs" />Working tree clean</span>);
  statusParts.push(ownCommentCount > 0 ? `${ownCommentCount} open comment${ownCommentCount === 1 ? '' : 's'}` : 'No open comments');
  if (status?.upstream && (status.ahead > 0 || status.behind > 0)) {
    const sync = [
      status.ahead > 0 ? `${status.ahead} commit${status.ahead === 1 ? '' : 's'} to push` : null,
      status.behind > 0 ? `${status.behind} to pull` : null,
    ].filter(Boolean).join(' · ');
    statusParts.push(<span key="sync" className="tabular-nums" title={`Compared with ${status.upstream}`}>{sync}</span>);
  }

  const signedOut = signedOutEarly;
  const checkedOutPr = details && prRef ? details : null;
  const checkedOutComments = prRef ? threadGroups.get(prRef)?.count ?? 0 : 0;
  const prCount = (checkedOutPr ? 1 : 0) + worktrees.length + openReviews.length + otherPrs.length;
  const heroComments = hero ? threadGroups.get(hero.ref)?.count ?? 0 : 0;
  const checkoutRow = hasTasks && hero ? (
    <ListRow
      key="checkout"
      icon={hero.icon}
      title={hero.title}
      meta={<span className="truncate">{['Your copy', hero.key === 'comments' ? null : hero.eyebrow, heroComments > 0 && hero.key !== 'comments' ? `${heroComments} open comment${heroComments === 1 ? '' : 's'}` : null].filter(Boolean).join(' · ')}</span>}
      stats={
        <span className="flex items-center gap-3">
          {hero.summary && <StatCell additions={hero.summary.additions} deletions={hero.summary.deletions} bar={<DiffStatBar additions={hero.summary.additions} deletions={hero.summary.deletions} />} />}
          <button
            onClick={(event) => {
              event.stopPropagation();
              if (hero.run) {
                hero.run();
                return;
              }
              onNavigate(hero.ref);
            }}
            className={cn(buttonOutline, 'h-7 px-2.5 text-xs')}
          >
            Review
          </button>
        </span>
      }
      onClick={() => (hero.run ? hero.run() : onNavigate(hero.ref))}
      tooltip={hero.action}
      actions={[{ label: 'Review changes', icon: <SparkleIcon size="sm" className="text-claude" />, onSelect: () => askClaudeFor(hero.ref) }]}
    />
  ) : null;

  return (
    <div className="flex flex-col h-screen bg-frame text-text font-sans">
      <HomeTitleBar name={info?.name} />

      <Workspace>
        <main ref={mainRef} className="flex-1 min-h-0 overflow-y-auto">
          <div className="max-w-[1000px] mx-auto px-8 pt-7 pb-12">
            <header className="flex items-center gap-3">
              <h1 className="text-[18px] leading-6 font-semibold text-text truncate">{info?.name ?? 'Repository'}</h1>
              {branch && (
                <BranchSwitcher branch={branch} className="inline-flex items-center gap-1.5 h-7 px-2 rounded-md text-xs text-text-secondary" />
              )}
              <span className="flex-1" />
              <HomeActions editorName={editor.loading ? 'editor' : editor.name} />
              <NewTaskButton repoPath={nav.repoPath} />
            </header>
            <ContinueView repoPath={nav.repoPath} />
            {!ready && (
              <HomeSkeletonBody />
            )}
            {ready && (
              <div className={reveal}>
                <p className="mt-1 text-xs text-text-muted flex flex-wrap items-center gap-x-2">
                  {statusParts.map((part, index) => (
                    <span key={index} className="inline-flex items-center gap-2">
                      {index > 0 && <span aria-hidden>·</span>}
                      {part}
                    </span>
                  ))}
                </p>

                <TaskSections repoPath={nav.repoPath} checkoutRow={checkoutRow} />

                {hasTasks ? null : hero ? (
                  <Hero key={hero.key} item={hero} working={heroWorking(hero.ref)} onReview={onNavigate} className={heroUpgraded ? 'reveal' : undefined} />
                ) : (
                  <div className="mt-6 flex items-center gap-3 px-4 py-3 rounded-lg border border-added/25 bg-added/[0.06]">
                    <span className="flex items-center justify-center w-7 h-7 rounded-full bg-added/15 text-added shrink-0">
                      <CheckCircleIcon size="sm" />
                    </span>
                    <span className="min-w-0 flex-1">
                      <span className="block text-[13px] font-semibold text-text">You're all caught up</span>
                      <span className="block truncate text-xs text-text-secondary">Nothing to review on {branch ?? 'this branch'}</span>
                    </span>
                    {last && (
                      <button onClick={() => onNavigate(commitRef(last.hash))} className={cn(buttonGhost, 'h-7 px-2.5 text-xs shrink-0')} title={last.message}>
                        Latest commit <code className="font-mono text-[11px]">{last.shortHash}</code>
                      </button>
                    )}
                    <ComparePopover onNavigate={onNavigate} defaultBase={base} label="Compare branches" className="h-7 px-2.5 text-xs" />
                  </div>
                )}

                {(queue.length > 0 || otherCommentGroups.length > 0) && (
                  <Panel title="To review" icon={<ChangesIcon size="sm" />}>
                    <ul>
                      {queue.map((item) => (
                        <ListRow
                          key={item.key}
                          icon={item.icon}
                          title={item.title}
                          meta={
                            threadGroups.has(item.ref) ? (
                              `${item.eyebrow} · ${threadGroups.get(item.ref)?.count} open comment${threadGroups.get(item.ref)?.count === 1 ? '' : 's'}`
                            ) : (
                              item.eyebrow
                            )
                          }
                          stats={
                            <span className="flex items-center gap-3">
                              {verbOn(item.ref) && <WorkingBadge label={verbOn(item.ref)!} />}
                              {item.summary ? <StatCell additions={item.summary.additions} deletions={item.summary.deletions} bar={<DiffStatBar additions={item.summary.additions} deletions={item.summary.deletions} />} /> : item.summaryLoading && <Skeleton className="w-24 h-3" />}
                            </span>
                          }
                          onClick={() => onNavigate(item.ref)}
                          tooltip={item.action}
                          actions={[
                            { label: item.action, icon: item.icon, onSelect: () => (item.run ? item.run() : onNavigate(item.ref)) },
                            { label: 'Review changes', icon: <SparkleIcon size="sm" className="text-claude" />, onSelect: () => askClaudeFor(item.ref) },
                          ]}
                        />
                      ))}
                      {otherCommentGroups.map(([ref, group]) => (
                        <ListRow
                          key={`comments-${ref}`}
                          icon={<CommentIcon size="sm" className={group.claude > 0 ? 'text-claude' : undefined} />}
                          title={`${group.count} open comment${group.count === 1 ? '' : 's'} in ${group.label}`}
                          meta={group.claude > 0 ? `${group.claude} from agents` : 'From you'}
                          onClick={() => goToComments(ref)}
                        />
                      ))}
                    </ul>
                  </Panel>
                )}

                {(checkedOutPr || worktrees.length > 0 || openReviews.length > 0 || otherPrs.length > 0 || signedOut || prPlaceholderRows > 0) && (
                  <Panel title={prWords().Prs} icon={<GitPullRequestIcon size="sm" />} count={prCount > 0 ? `${prCount} open` : undefined}>
                    <ul>
                      {checkedOutPr && prRef && (
                        <ListRow
                          key="checked-out-pr"
                          icon={<GitPullRequestIcon size="sm" className="text-added" />}
                          title={checkedOutPr.prTitle}
                          meta={
                            <>
                              <span className="tabular-nums">{prWords().sigil}{checkedOutPr.prNumber}</span>
                              {checkedOutPr.pr.author && <><span aria-hidden>·</span><span className="truncate">{checkedOutPr.pr.author}</span></>}
                              {checkedOutComments > 0 && <OpenComments count={checkedOutComments} />}
                              <span className="shrink-0 px-1.5 rounded-full bg-accent/12 text-[10px] font-medium text-accent" title={`On ${branch ?? 'its branch'}, so agents can edit it`}>Checked out</span>
                            </>
                          }
                          stats={
                            <span className="flex items-center gap-2">
                              {verbOn(prRef) && <WorkingBadge label={verbOn(prRef)!} />}
                              {prDiff.summary ? <StatCell additions={prDiff.summary.additions} deletions={prDiff.summary.deletions} bar={<DiffStatBar additions={prDiff.summary.additions} deletions={prDiff.summary.deletions} />} /> : prDiff.loading && <Skeleton className="w-24 h-3" />}
                            </span>
                          }
                          tooltip={`View ${prWords().short} diff`}
                          onClick={() => onNavigate(prRef)}
                          actions={[
                            { label: 'Review changes', icon: <SparkleIcon size="sm" className="text-claude" />, onSelect: () => askClaudeFor(prRef) },
                            { label: `Open on ${forgeName(checkedOutPr.pr.url)}`, icon: <RepoForgeIcon size="sm" />, onSelect: () => void openUrl(checkedOutPr.pr.url) },
                          ]}
                        />
                      )}
                      {worktrees.map((task) => {
                        const live = prs.data?.find((item) => item.number === task.prNumber);
                        const url = task.prUrl ?? live?.url ?? null;
                        const status = worktreeStatuses.get(task.id);
                        const ended = status === 'merged' || status === 'closed';
                        const unsaved = ended && unsavedWorktrees.has(task.id);
                        const tag = status === 'missing' ? 'Folder missing' : ended ? `${statusLabel(task, status)}${unsaved ? ' · unpushed edits' : ''}` : 'In worktree';
                        const tagClass = status === 'missing' ? 'bg-deleted/12 text-deleted' : unsaved ? 'bg-modified/12 text-modified' : ended ? 'bg-fill text-text-secondary' : 'bg-accent/12 text-accent';
                        const tagTitle = status === 'missing'
                          ? 'Its folder was deleted. Opening it restores the worktree'
                          : unsaved
                            ? `${prWords().sigil}${task.prNumber} is ${status}. This worktree has edits that weren’t pushed`
                            : ended
                              ? `${prWords().sigil}${task.prNumber} is ${status}. You can remove the worktree`
                              : `${prWords().sigil}${task.prNumber} is open in a worktree, so your branch stays as it is`;
                        const remove = isBusy(status) ? [] : [{ label: 'Remove worktree', icon: <TrashIcon size="sm" />, onSelect: () => setRemoving(task) }];
                        const open = { label: status === 'missing' ? 'Restore worktree' : 'Open worktree', icon: <GitPullRequestIcon size="sm" />, onSelect: () => void openTask(task, nav.navigate) };
                        const github = url ? [{ label: `Open on ${forgeName(url)}`, icon: <RepoForgeIcon size="sm" />, onSelect: () => void openUrl(url) }] : [];
                        return (
                          <ListRow
                            key={`worktree-${task.id}`}
                            icon={<GitPullRequestIcon size="sm" className={live?.isDraft || ended ? 'text-text-muted' : 'text-added'} />}
                            title={prTitleOf(task)}
                            meta={
                              <>
                                <span className="tabular-nums">{prWords().sigil}{task.prNumber}</span>
                                {live?.author && <><span aria-hidden>·</span><span className="truncate">{live.author}</span></>}
                                <span className={cn('shrink-0 px-1.5 rounded-full text-[10px] font-medium', tagClass)} title={tagTitle}>{tag}</span>
                              </>
                            }
                            stats={status === 'working' ? <WorkingBadge label="Working" /> : undefined}
                            tooltip={status === 'missing' ? 'Restore the worktree' : 'Open the worktree'}
                            onClick={() => void openTask(task, nav.navigate)}
                            actions={ended ? [...remove, open, ...github] : [open, ...github, ...remove]}
                          />
                        );
                      })}
                      {openReviews.map((pr) => {
                        const ref = reviewRef(pr);
                        const held = heldBy(pr.number);
                        const comments = ref ? threadGroups.get(ref)?.count ?? 0 : 0;
                        const working = ref ? verbOn(ref) : null;
                        const live = prs.data?.find((item) => item.number === pr.number);
                        return (
                          <ListRow
                            key={`review-${pr.number}`}
                            title={pr.title}
                            {...prRow(pr.number, {
                              icon: <GitPullRequestIcon size="sm" className={live?.isDraft ? 'text-text-muted' : 'text-added'} />,
                              meta: (
                                <>
                                  <span className="tabular-nums">{prWords().sigil}{pr.number}</span>
                                  {pr.author && <><span aria-hidden>·</span><span className="truncate">{pr.author}</span></>}
                                  {comments > 0 && <OpenComments count={comments} />}
                                  {comments === 0 && live?.updatedAt && <><span aria-hidden>·</span><span className="shrink-0">updated {relative(live.updatedAt)}</span></>}
                                  {held && <HeldWorktreeTag path={held} />}
                                  {live?.isDraft && <span className="shrink-0 px-1.5 rounded-full bg-fill text-[10px] font-medium text-text-secondary">Draft</span>}
                                  {live?.reviewDecision === 'REVIEW_REQUIRED' && <span className="shrink-0 px-1.5 rounded-full bg-modified/12 text-[10px] font-medium text-modified">Review required</span>}
                                  {live?.checks && <span className={cn('shrink-0 w-1.5 h-1.5 rounded-full', live.checks === 'SUCCESS' ? 'bg-added' : live.checks === 'FAILURE' || live.checks === 'ERROR' ? 'bg-deleted' : 'bg-modified')} title={`Checks: ${live.checks.toLowerCase()}`} />}
                                </>
                              ),
                              stats: (
                                <span className="flex items-center gap-2">
                                  {working && <WorkingBadge label={working} />}
                                  {(pr.additions > 0 || pr.deletions > 0) && <StatCell additions={pr.additions} deletions={pr.deletions} bar={<DiffStatBar additions={pr.additions} deletions={pr.deletions} />} />}
                                </span>
                              ),
                            }, () => void openViewedReview(nav.repoPath, pr, nav, { inline: true }))}
                            tooltip="Open read-only"
                            actions={[
                              ...(ref ? [{ label: 'Review changes', icon: <SparkleIcon size="sm" className="text-claude" />, onSelect: () => askClaudeFor(ref) }] : []),
                              ...(held ? heldActions(held, pr.number, ref ?? undefined) : workActions(pr.number, ref ?? undefined)),
                              ...(pr.url ? [githubAction(pr.url)] : []),
                            ]}
                          />
                        );
                      })}
                      {signedOut && (
                        <ListRow
                          icon={<RepoForgeIcon size="sm" />}
                          title={`Sign in to ${forge} to see open ${prWords().prs}`}
                          meta={forge === 'GitLab' ? 'Run glab auth login in a terminal' : 'Import your gh login or paste a token in Settings'}
                          onClick={() => openSettingsAt('github')}
                        />
                      )}
                      {Array.from({ length: prPlaceholderRows }, (_, index) => <ListRowSkeleton key={`pr-skeleton-${index}`} index={index} />)}
                      {otherPrs.map((pr) => {
                        const held = heldBy(pr.number);
                        return (
                          <ListRow
                            key={`pr-${pr.number}`}
                            title={pr.title}
                            {...prRow(pr.number, {
                              icon: <GitPullRequestIcon size="sm" className={pr.isDraft ? 'text-text-muted' : 'text-added'} />,
                              meta: (
                                <>
                                  <span className="tabular-nums">{prWords().sigil}{pr.number}</span>
                                  <span aria-hidden>·</span>
                                  <span className="truncate">{pr.author}</span>
                                  {pr.updatedAt && <><span aria-hidden>·</span><span className="shrink-0">updated {relative(pr.updatedAt)}</span></>}
                                  {held && <HeldWorktreeTag path={held} />}
                                  {pr.isDraft && <span className="shrink-0 px-1.5 rounded-full bg-fill text-[10px] font-medium text-text-secondary">Draft</span>}
                                  {pr.reviewDecision === 'REVIEW_REQUIRED' && <span className="shrink-0 px-1.5 rounded-full bg-modified/12 text-[10px] font-medium text-modified">Review required</span>}
                                  {pr.checks && <span className={cn('shrink-0 w-1.5 h-1.5 rounded-full', pr.checks === 'SUCCESS' ? 'bg-added' : pr.checks === 'FAILURE' || pr.checks === 'ERROR' ? 'bg-deleted' : 'bg-modified')} title={`Checks: ${pr.checks.toLowerCase()}`} />}
                                </>
                              ),
                              stats: <StatCell additions={pr.additions} deletions={pr.deletions} bar={<DiffStatBar additions={pr.additions} deletions={pr.deletions} />} />,
                            }, () => void openPullRequestIn(nav.repoPath, `#${pr.number}`, nav, { inline: true }))}
                            tooltip="Open read-only"
                            actions={[
                              ...(held ? heldActions(held, pr.number) : workActions(pr.number)),
                              githubAction(pr.url),
                            ]}
                          />
                        );
                      })}
                    </ul>
                  </Panel>
                )}

                <Panel
                  title="Recent commits"
                  icon={<GitCommitIcon size="sm" />}
                  detail={branch ?? undefined}
                  collapsible={{ open: showHistory, onToggle: () => setHistoryOpen(!showHistory) }}
                  right={
                    <>
                      <button onClick={() => nav.toHistory()} className={buttonOutline} title={['Every commit, with the branch graph and search', shortcutHint('go-history')].filter(Boolean).join(' · ')}>
                        <HistoryIcon className="w-3.5 h-3.5 text-text-secondary" />
                        Full history
                      </button>
                      <ComparePopover onNavigate={onNavigate} defaultBase={base} />
                    </>
                  }
                >
                  <CommitList
                    limit={10}
                    onOpen={(commit) => onNavigate(commitRef(commit.hash))}
                    onCompareFrom={(hash) => onNavigate(`${hash}..HEAD`)}
                  />
                </Panel>
              </div>
            )}
          </div>
        </main>
      </Workspace>
      <StatusBar />
      {removing && <RemoveWorktreeDialog task={removing} onClose={() => setRemoving(null)} />}
    </div>
  );
}
