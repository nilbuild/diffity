import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { useInfiniteQuery } from '@tanstack/react-query';
import dayjs from 'dayjs';
import { useRepoNav, useRepoPath } from '../../hooks/use-repo';
import { useBaseBranchState, useBranches, useDiffPr, useGitHubPr, useGitStatus, useHasGitHubRemote, usePrLookupExpected } from '../../hooks/use-repo-state';
import { openPullRequests } from '../../lib/ui-store';
import { commitRef, descriptionForRef, fetchBranchCommits, fetchCommits, isWorkingTreeRef, parseCommitRef, type Commit, type CommitsPage, type GitHubDetails } from '../../lib/api';
import { cn } from '../../lib/cn';
import { buttonOutline } from '../ui/button-styles';
import { PopoverSearch } from '../ui/popover-search';
import { Spinner } from '../icons/spinner';
import { useCommitDetails } from './diff-context-bar';
import { CheckIcon, ChevronDownIcon, FolderSimpleIcon, HistoryIcon, GitBranchIcon, GitCommitIcon, GitCompareIcon, GitPullRequestIcon, HomeIcon, PencilIcon, XIcon } from '../ui/icon';
import { Popover } from '../ui/popover';
import { Skeleton, useElapsed, useRevealClass } from '../ui/skeleton';
import { PrRefChip } from '../../features/pr/pr-chip';
import { useCurrentPr } from '../../features/pr/pr-session';
import { prReviewRef, prViewRefFor } from '../../lib/pr-ref';
import type { BranchReview } from '../../lib/types';
import { useViewedPrs } from '../../features/pr/pr-checkout';
import { useTaskForPath } from '../../features/tasks/tasks';
import { useFirstFew, useOpenReview, useReviewGroups } from '../../hooks/use-branch-reviews';
import { baseLabel } from '../../lib/branch-reviews';
import { ReviewMarks } from '../ui/review-marks';

interface RefMenuProps {
  diffRef: string;
  branch: string | null;
  /** Only a chevron button, for when the current view is already shown next to it. */
  compact?: boolean;
}

export const HOME_REF = '__home__';

/** How long a PR-shaped view waits for a slow GitHub before settling for what it knows. */
export const PR_LOOKUP_BUDGET = 5000;

export function prDiffRef(details: GitHubDetails): string {
  return prReviewRef(details.pr, !!details.viewing);
}

/** A remote-base range such as `origin/main...HEAD` (or `upstream/…` in a fork): the ref a checked-out pull request is reviewed with. */
export function isPrShapedRef(diffRef: string): boolean {
  return /^(origin|upstream)\/.+\.\.\.HEAD$/.test(diffRef);
}

/**
 * A bare branch or tag (`main`): everything on HEAD since it split from it, plus uncommitted changes. Its
 * committed-only twin is `main...HEAD`; the two views share one review (comments and Viewed marks).
 */
export function isAllChangesRef(diffRef: string): boolean {
  return diffRef !== HOME_REF && !diffRef.includes('..') && !isWorkingTreeRef(diffRef) && !parseCommitRef(diffRef);
}

/** `main...HEAD` for `main`, and `main` for `main...HEAD`; null for refs without a twin. */
export function uncommittedTwin(diffRef: string): string | null {
  if (isAllChangesRef(diffRef)) {
    return `${diffRef}...HEAD`;
  }
  const base = diffRef.endsWith('...HEAD') ? diffRef.slice(0, -'...HEAD'.length) : null;
  return base && isAllChangesRef(base) ? base : null;
}

export function shortBase(base: string): string {
  return base.replace(/^(origin|upstream)\//, '');
}

function shortRef(ref: string): string {
  const name = shortBase(ref);
  return /^[0-9a-f]{8,40}$/i.test(name) ? name.slice(0, 7) : name;
}

export function rangeParts(diffRef: string): { base: string; head: string } {
  const [base, head] = diffRef.split(/\.{2,3}/);
  return { base: shortRef(base.replace(/~1$/, '')), head: shortRef(head || 'HEAD') };
}

/**
 * Short, human label for what is being reviewed. `pending` means the label is still waiting for data that would
 * change it (the PR lookup, the base branch, a commit's message), so callers show a placeholder instead.
 */
export function useTargetLabel(diffRef: string, branch: string | null): { label: string; icon: ReactNode; pending: boolean } {
  const { details, loading: prLoading } = useGitHubPr();
  const viewed = useDiffPr(diffRef);
  const { data: branches, isPending: branchesPending, isError: branchesFailed } = useBranches();
  // A PR range on a branch that probably has a PR waits for GitHub, so the label doesn't go "branch vs main" → PR.
  const prExpected = usePrLookupExpected();
  const waitForPr = isPrShapedRef(diffRef) && prExpected;
  const githubBudgetSpent = useElapsed(waitForPr ? PR_LOOKUP_BUDGET : 600);
  const { base, trunk, pending: basePending } = useBaseBranchState(details?.pr ?? null, branch);
  const commitSha = parseCommitRef(diffRef);
  const { data: commit, isPending: commitPending, isError: commitFailed } = useCommitDetails(commitSha);
  const task = useTaskForPath(useRepoPath());
  if (diffRef === HOME_REF) {
    return { label: 'Home', icon: <HomeIcon className="w-3.5 h-3.5" />, pending: false };
  }
  if (task?.reviewedSha && diffRef === task.reviewedSha) {
    return { label: `Since round ${task.reviewedRound}`, icon: <GitCompareIcon className="w-3.5 h-3.5" />, pending: false };
  }
  if (task && diffRef === task.baseRef) {
    return { label: `All changes vs ${shortBase(task.baseRef)}`, icon: <GitCompareIcon className="w-3.5 h-3.5" />, pending: false };
  }
  if (viewed.viewing) {
    const pr = viewed.details;
    return { label: pr ? `PR #${pr.prNumber} · ${pr.prTitle}` : '', icon: <GitPullRequestIcon className="w-3.5 h-3.5" />, pending: !pr && viewed.loading };
  }
  if (details && diffRef === prDiffRef(details)) {
    return { label: `PR #${details.prNumber} · ${details.prTitle}`, icon: <GitPullRequestIcon className="w-3.5 h-3.5" />, pending: false };
  }
  const againstHead = diffRef.endsWith('...HEAD') || isAllChangesRef(diffRef);
  if (againstHead && ((prLoading && !githubBudgetSpent) || (branchesPending && !branchesFailed) || basePending)) {
    return { label: '', icon: <GitCompareIcon className="w-3.5 h-3.5" />, pending: true };
  }
  const against = [base, trunk].find((ref) => ref && (diffRef === ref || diffRef === `${ref}...HEAD`));
  if (against && branch) {
    return { label: `${branch} vs ${shortBase(against)}`, icon: <GitCompareIcon className="w-3.5 h-3.5" />, pending: false };
  }
  if (commitSha) {
    const short = commitSha.slice(0, 7);
    const label = commit ? `Commit ${short} · ${commit.message}` : `Commit ${short}`;
    return { label, icon: <GitCommitIcon className="w-3.5 h-3.5" />, pending: !commit && commitPending && !commitFailed };
  }
  if (diffRef.includes('..')) {
    const { base: from, head: to } = rangeParts(diffRef);
    if (diffRef.includes('...') && branches?.some((item) => !item.isRemote && item.name === to)) {
      return { label: `${to} vs ${from}`, icon: <GitCompareIcon className="w-3.5 h-3.5" />, pending: false };
    }
    return { label: `${from} → ${to}`, icon: <GitCompareIcon className="w-3.5 h-3.5" />, pending: false };
  }
  return { label: descriptionForRef(diffRef), icon: <PencilIcon className="w-3.5 h-3.5" />, pending: false };
}

const sectionClass = 'px-2.5 pt-2.5 pb-1 text-[11px] font-medium text-text-secondary';

interface ItemProps {
  selected: boolean;
  icon: ReactNode;
  title: ReactNode;
  hint?: ReactNode;
  meta?: ReactNode;
  tooltip?: string;
  onClick: () => void;
}

function Item(props: ItemProps) {
  const { selected, icon, title, hint, meta, tooltip, onClick } = props;

  return (
    <button
      onClick={onClick}
      title={tooltip}
      className={cn(
        'flex items-center gap-2.5 w-full min-h-8 px-2.5 py-1 rounded-md text-left transition-colors cursor-pointer',
        selected ? 'bg-selected' : 'hover:bg-hover',
      )}
    >
      <span className={cn('flex items-center shrink-0', selected ? 'text-text' : 'text-text-secondary')}>{icon}</span>
      <span className="min-w-0 flex-1">
        <span className="block text-[13px] leading-5 truncate text-text">{title}</span>
        {hint && <span className="block text-xs leading-4 text-text-secondary truncate">{hint}</span>}
      </span>
      {meta && <span className="shrink-0 text-xs text-text-secondary tabular-nums">{meta}</span>}
      <span className="w-3.5 shrink-0 flex items-center">{selected && <CheckIcon className="w-3.5 h-3.5 text-text-secondary" />}</span>
    </button>
  );
}

function CommitItem(props: { commit: Commit; selected: boolean; onClick: () => void }) {
  const { commit, selected, onClick } = props;

  return (
    <button
      onClick={onClick}
      title={`${commit.message}\n${commit.author} · ${commit.relativeDate}`}
      className={cn(
        'flex items-center gap-2.5 w-full h-8 px-2.5 rounded-md text-left transition-colors cursor-pointer',
        selected ? 'bg-selected' : 'hover:bg-hover',
      )}
    >
      <code className={cn('shrink-0 font-mono text-[11px] w-[52px]', selected ? 'text-text-secondary' : 'text-text-muted')}>{commit.shortHash}</code>
      <span className="min-w-0 flex-1 truncate text-[13px] text-text">{commit.message}</span>
      <span className="shrink-0 text-xs text-text-muted whitespace-nowrap">{shortRelative(commit.date)}</span>
      <span className="w-3.5 shrink-0 flex items-center">{selected && <CheckIcon className="w-3.5 h-3.5 text-text-secondary" />}</span>
    </button>
  );
}

export function shortRelative(date: string): string {
  const minutes = Math.max(0, dayjs().diff(dayjs(date), 'minute'));
  if (minutes < 1) {
    return 'now';
  }
  if (minutes < 60) {
    return `${minutes}m`;
  }
  const hours = Math.floor(minutes / 60);
  if (hours < 24) {
    return `${hours}h`;
  }
  const days = Math.floor(hours / 24);
  if (days < 30) {
    return `${days}d`;
  }
  return dayjs(date).format('MMM D');
}

const WORK_SEGMENTS: { value: string; label: string; tooltip: string }[] = [
  { value: 'work', label: 'All', tooltip: 'Staged, unstaged and new files together' },
  { value: 'staged', label: 'Staged', tooltip: 'What the next commit will contain' },
  { value: 'unstaged', label: 'Unstaged', tooltip: 'Edits not added to the index yet, plus new files' },
];

type CommitScope = 'branch' | 'recent';

function commitsHeading(search: string, scope: CommitScope | undefined, branch: string | null): string {
  if (search) {
    return 'Matching commits';
  }
  if (scope === 'branch' && branch) {
    return `Commits on ${branch}`;
  }
  return 'Recent commits';
}

function looksLikeRef(text: string) {
  return /\.\./.test(text) || /^[0-9a-f]{7,40}$/i.test(text) || /^(HEAD|origin\/)/.test(text);
}

export function RefMenu(props: RefMenuProps) {
  const { diffRef, branch, compact = false } = props;
  const nav = useRepoNav();
  const openReview = useOpenReview();
  const task = useTaskForPath(nav.repoPath);
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const close = useCallback(() => setOpen(false), []);
  const target = useTargetLabel(diffRef, branch);
  const reveal = useRevealClass(target.pending);

  const currentPr = useCurrentPr(diffRef);
  const home = task ? task.baseRef : 'work';
  const isDefault = diffRef === home || diffRef === HOME_REF;
  const homeLabel = task ? `Back to all changes vs ${task.baseRef}` : 'Back to uncommitted changes';

  return (
    <div className="relative min-w-0 flex items-center" ref={ref}>
      {currentPr && <PrRefChip pr={currentPr} pickerOpen={open} onTogglePicker={() => setOpen(!open)} />}
      {!currentPr && compact && (
        <button
          onClick={() => setOpen(!open)}
          className={cn(buttonOutline, 'shrink-0 w-7 px-0 justify-center', open && 'bg-control-hover')}
          title="Other views: commits, branches, ranges"
          aria-label="Other views"
          aria-haspopup="menu"
          aria-expanded={open}
        >
          <ChevronDownIcon size="xs" className="text-text-secondary" />
        </button>
      )}
      {!currentPr && !compact && (
        <div
          role="button"
          tabIndex={0}
          onClick={() => setOpen(!open)}
          onKeyDown={(event) => {
            if (event.key === 'Enter' || event.key === ' ') {
              event.preventDefault();
              setOpen(!open);
            }
          }}
          className={cn(buttonOutline, 'shrink max-w-[460px] min-w-0 pl-2.5 gap-1.5', isDefault ? 'pr-2' : 'pr-1', open && 'bg-control-hover')}
          title="Choose what to review"
        >
          <span className="shrink-0 text-text-secondary">{target.icon}</span>
          {target.label && <span className={cn('truncate font-medium', reveal)}>{target.label}</span>}
          {target.pending && <Skeleton className={cn('h-3', target.label ? 'w-32' : 'w-44')} />}
          <ChevronDownIcon size="xs" className="shrink-0 text-text-secondary" />
          {!isDefault && (
            <button
              onClick={(event) => {
                event.stopPropagation();
                nav.toDiff(home);
              }}
              className="ml-0.5 flex items-center justify-center w-5 h-5 rounded-full text-text-muted hover:text-text hover:bg-fill-hover transition-colors cursor-pointer"
              title={homeLabel}
              aria-label={homeLabel}
            >
              <XIcon size={10} />
            </button>
          )}
        </div>
      )}
      <Popover open={open} onClose={close} anchorRef={ref} width={440} className="p-0 overflow-hidden flex flex-col">
        <RefMenuPanel
          diffRef={diffRef}
          branch={branch}
          onPick={(next) => {
            close();
            nav.toDiff(next);
          }}
          onReview={(review) => {
            close();
            openReview(review);
          }}
          onHistory={() => {
            close();
            nav.toHistory(parseCommitRef(diffRef) ?? undefined);
          }}
          onPullRequests={() => {
            close();
            openPullRequests();
          }}
        />
      </Popover>
    </div>
  );
}

function RefMenuPanel(props: { diffRef: string; branch: string | null; onPick: (ref: string) => void; onReview: (review: BranchReview) => void; onHistory: () => void; onPullRequests: () => void }) {
  const { diffRef, branch, onPick, onReview, onHistory, onPullRequests } = props;
  const hasGitHubRemote = useHasGitHubRemote();
  const repoPath = useRepoPath();
  const { data: status } = useGitStatus();
  const { details, loading: prLoading } = useGitHubPr();
  const viewedQuery = useViewedPrs(repoPath, hasGitHubRemote);
  const openReviews = (viewedQuery.data ?? []).filter((pr) => pr.baseRef && pr.number !== details?.prNumber);
  const { others: branchReviews } = useReviewGroups();
  const { shown: shownReviews, hidden: hiddenReviews, showAll: showAllReviews } = useFirstFew(branchReviews, 5);
  const { base, trunk } = useBaseBranchState(details?.pr ?? null, branch);
  const [search, setSearch] = useState('');
  const [term, setTerm] = useState('');
  const sentinel = useRef<HTMLDivElement>(null);
  const branchRef = base;
  const trimmed = search.trim();

  useEffect(() => {
    const timer = setTimeout(() => setTerm(trimmed), 200);
    return () => clearTimeout(timer);
  }, [trimmed]);

  // Wait for the PR lookup so the list doesn't flash commits against a guessed base before switching to the PR's.
  const prBudgetSpent = useElapsed(PR_LOOKUP_BUDGET);
  const prSettled = !prLoading || !!details || prBudgetSpent;
  const branchBase = !term && branch && base ? base : null;
  const commitsQuery = useInfiniteQuery({
    queryKey: ['commits', 'list', term, branchBase],
    enabled: !!term || prSettled,
    queryFn: async ({ pageParam }): Promise<CommitsPage & { scope: CommitScope }> => {
      if (pageParam.scope === 'branch' && branchBase) {
        const page = await fetchBranchCommits(branchBase, pageParam.skip, 30);
        if (page.commits.length > 0 || pageParam.skip > 0) {
          return { ...page, scope: 'branch' };
        }
      }
      const page = await fetchCommits(pageParam.skip, 30, term || undefined);
      return { ...page, scope: 'recent' };
    },
    initialPageParam: { skip: 0, scope: (branchBase ? 'branch' : 'recent') as CommitScope },
    getNextPageParam: (last, pages) => {
      if (!last.hasMore) {
        return undefined;
      }
      return { skip: pages.reduce((sum, page) => sum + page.commits.length, 0), scope: last.scope };
    },
  });
  const commitScope = commitsQuery.data?.pages[0]?.scope ?? (branchBase ? 'branch' : 'recent');
  const commitsLoading = commitsQuery.isLoading || (!term && !prSettled);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = commitsQuery;
  const commits = commitsQuery.data?.pages.flatMap((page) => page.commits) ?? [];

  useEffect(() => {
    const node = sentinel.current;
    if (!node || !hasNextPage) {
      return;
    }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting) && !isFetchingNextPage) {
        void fetchNextPage();
      }
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);

  const counts: Record<string, number | undefined> = {
    work: status ? status.staged + status.unstaged + status.untracked : undefined,
    staged: status?.staged,
    unstaged: status ? status.unstaged + status.untracked : undefined,
  };
  const workSelected = diffRef === 'work' || diffRef === 'staged' || diffRef === 'unstaged';
  const showWork = !trimmed;

  return (
    <div className="max-h-[min(560px,75vh)] flex flex-col font-sans overflow-hidden">
      <PopoverSearch
        value={search}
        onChange={setSearch}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && trimmed && looksLikeRef(trimmed)) {
            onPick(trimmed);
          }
        }}
        placeholder="Search commits, or type a sha or range"
      />
      <div className="flex-1 min-h-0 overflow-y-auto p-1">
        {trimmed && looksLikeRef(trimmed) && (
          <Item
            selected={false}
            icon={<GitCompareIcon className="w-3.5 h-3.5" />}
            title={<>Open <span className="font-mono text-xs">{trimmed}</span></>}
            hint={trimmed.includes('..') ? 'Compare this range' : 'View this commit or ref'}
            onClick={() => onPick(trimmed)}
          />
        )}
        {showWork && (
          <div
            className={cn(
              'flex items-center gap-2.5 w-full h-8 pl-2.5 pr-1 rounded-md transition-colors',
              workSelected ? 'bg-selected' : 'hover:bg-hover',
            )}
          >
            <button
              onClick={() => onPick('work')}
              className="flex items-center gap-2.5 min-w-0 flex-1 h-full text-left cursor-pointer"
              title="Staged, unstaged and new files together"
            >
              <PencilIcon className={cn('w-3.5 h-3.5 shrink-0', workSelected ? 'text-text' : 'text-text-secondary')} />
              <span className={cn('text-[13px] truncate', counts.work === 0 ? 'text-text-secondary' : 'text-text')}>
                {counts.work === 0 ? 'No uncommitted changes' : 'Uncommitted changes'}
              </span>
              {!!counts.work && <span className="text-xs text-text-muted shrink-0 tabular-nums">{counts.work}</span>}
            </button>
            {!!counts.work && (
              <div className="flex items-center gap-0.5 shrink-0">
                {WORK_SEGMENTS.map((segment) => {
                  const count = counts[segment.value];
                  const empty = segment.value !== 'work' && count === 0;
                  const active = diffRef === segment.value;
                  return (
                    <button
                      key={segment.value}
                      disabled={empty}
                      title={empty ? `${segment.tooltip} (nothing right now)` : segment.tooltip}
                      onClick={() => onPick(segment.value)}
                      className={cn(
                        'h-6 px-1.5 rounded text-xs transition-colors',
                        active ? 'bg-active text-text font-medium' : 'text-text-secondary hover:text-text hover:bg-hover cursor-pointer',
                        empty && 'text-text-muted/60 hover:text-text-muted/60 hover:bg-transparent cursor-default',
                      )}
                    >
                      {segment.label}
                    </button>
                  );
                })}
              </div>
            )}
            <span className="w-3.5 shrink-0 flex items-center">{diffRef === 'work' && <CheckIcon className="w-3.5 h-3.5 text-text-secondary" />}</span>
          </div>
        )}

        {showWork && (details || prLoading || hasGitHubRemote || (branchRef && branch)) && <div className={sectionClass}>Branch</div>}
        {showWork && prLoading && !details && (
          <div className="flex items-center gap-2 px-2.5 h-8 text-xs text-text-secondary">
            <Spinner className="w-3 h-3" />
            Looking for a pull request…
          </div>
        )}
        {showWork && details && (
          <Item
            selected={diffRef === prDiffRef(details)}
            icon={<GitPullRequestIcon className="w-3.5 h-3.5" />}
            title={`#${details.prNumber} ${details.prTitle}`}
            meta={`into ${details.baseRef}`}
            onClick={() => onPick(prDiffRef(details))}
          />
        )}
        {showWork && !details && branchRef && branch && (
          <Item
            selected={diffRef === branchRef || diffRef === `${branchRef}...HEAD`}
            icon={<GitCompareIcon className="w-3.5 h-3.5" />}
            title={`${branch} vs ${shortBase(base ?? '')}`}
            tooltip={`Everything on ${branch} since it split from ${shortBase(base ?? '')}, uncommitted changes included`}
            onClick={() => onPick(branchRef)}
          />
        )}
        {showWork && !details && branch && trunk && base && trunk !== base && (
          <Item
            selected={diffRef === trunk || diffRef === `${trunk}...HEAD`}
            icon={<GitCompareIcon className="w-3.5 h-3.5" />}
            title={`${branch} vs ${shortBase(trunk)}`}
            hint={`The whole stack, ${shortBase(base)} included`}
            tooltip={`Everything on ${branch} since it split from ${shortBase(trunk)}, uncommitted changes included`}
            onClick={() => onPick(trunk)}
          />
        )}
        {showWork && (openReviews.length > 0 || shownReviews.length > 0) && <div className={sectionClass}>Open reviews</div>}
        {showWork && openReviews.map((pr) => (
          <Item
            key={pr.number}
            selected={diffRef === prViewRefFor(pr)}
            icon={<GitPullRequestIcon className="w-3.5 h-3.5" />}
            title={`#${pr.number} ${pr.title}`}
            meta={`into ${pr.baseRef}`}
            tooltip="Viewed, not checked out"
            onClick={() => onPick(prViewRefFor(pr))}
          />
        ))}
        {showWork && shownReviews.map((review) => (
          <Item
            key={review.key}
            selected={!review.main.folder && diffRef === review.main.ref}
            icon={review.main.folder ? <FolderSimpleIcon className="w-3.5 h-3.5" /> : <GitBranchIcon className="w-3.5 h-3.5" />}
            title={`${review.branch} vs ${baseLabel(review, branchReviews)}`}
            meta={
              <span className="inline-flex items-center gap-2.5">
                <ReviewMarks guide={review.hasGuide} comments={review.openThreads} />
                <span className="min-w-6 text-right text-text-muted">{shortRelative(review.updatedAt)}</span>
              </span>
            }
            tooltip={review.main.folder ? `Checked out in another folder; opens ${review.main.folder}` : 'Viewed, not checked out'}
            onClick={() => onReview(review.main)}
          />
        ))}
        {showWork && hiddenReviews > 0 && (
          <button onClick={showAllReviews} className="w-full h-7 px-2.5 rounded-md text-left text-xs text-text-secondary hover:text-text hover:bg-hover transition-colors cursor-pointer">
            Show {hiddenReviews} more
          </button>
        )}
        {showWork && hasGitHubRemote && (
          <Item
            selected={false}
            icon={<GitPullRequestIcon className="w-3.5 h-3.5" />}
            title="Pull requests…"
            tooltip="Check out an open pull request, or paste a URL or number"
            onClick={onPullRequests}
          />
        )}

        <div className={sectionClass}>{commitsHeading(trimmed, commitScope, branch)}</div>
        {commitsLoading && (
          <div className="flex items-center gap-2 px-2.5 h-8 text-xs text-text-secondary">
            <Spinner className="w-3 h-3" />
            Loading commits…
          </div>
        )}
        {!commitsLoading && commits.length === 0 && (
          <div className="px-2.5 h-8 flex items-center text-xs text-text-secondary">{trimmed ? `No commits match “${trimmed}”` : 'No commits yet'}</div>
        )}
        {commits.map((commit) => (
          <CommitItem
            key={commit.hash}
            commit={commit}
            selected={parseCommitRef(diffRef) === commit.hash}
            onClick={() => onPick(commitRef(commit.hash))}
          />
        ))}
        <div ref={sentinel} />
        {isFetchingNextPage && (
          <div className="flex items-center justify-center gap-2 h-8 text-xs text-text-secondary">
            <Spinner className="w-3 h-3" />
          </div>
        )}
      </div>
      <div className="shrink-0 p-1 border-t border-overlay-border">
        <button className="flex items-center gap-2.5 w-full h-8 px-2.5 rounded-md text-[13px] text-text hover:bg-hover transition-colors cursor-pointer" onClick={onHistory}>
          <HistoryIcon className="w-3.5 h-3.5 text-text-secondary" />
          Browse full history…
        </button>
      </div>
    </div>
  );
}
