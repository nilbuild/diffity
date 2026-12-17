import { useCallback, useMemo, useState } from 'react';
import { useQuery } from '@tanstack/react-query';
import { isGuideStale, readingChapters, readingProgress, type ReadingChapter, type ReadingProgress } from '../features/guide/guide-model';
import { useGuide } from '../features/guide/use-guide';
import { openRepoAt } from '../features/welcome/recent-repos';
import { useAllTasks } from '../features/tasks/tasks';
import { groupReviews, type ReviewGroup } from '../lib/branch-reviews';
import type { ParsedDiff } from '../lib/diff-parser';
import { getFilePath } from '../lib/diff-utils';
import * as tauri from '../lib/tauri';
import type { BranchReview, Guide } from '../lib/types';
import { writeViewState } from '../lib/view-state';
import { repoRoute } from '../lib/window';
import { diffOptions } from '../queries/diff';
import { useRepoNav, useRepoPath } from './use-repo';
import { useViewedFiles } from './use-viewed-files';

/** The repository's branches with a guide or open comments, most recent first. */
export function useBranchReviews() {
  const repoPath = useRepoPath();
  return useQuery<BranchReview[]>({
    queryKey: ['branch-reviews', repoPath],
    queryFn: () => tauri.listBranchReviews(repoPath),
    enabled: !!repoPath,
    staleTime: 5_000,
    retry: false,
  });
}

/**
 * One entry per branch and base: those checked out in this folder, and the others. Tasks have their own list, so their
 * folders are left out.
 */
export function useReviewGroups(): { own: ReviewGroup[]; others: ReviewGroup[]; pending: boolean } {
  const { data, isPending } = useBranchReviews();
  const tasks = useAllTasks();
  return useMemo(() => {
    const groups = groupReviews((data ?? []).filter((review) => !tasks.some((task) => task.path === review.folder)));
    return { own: groups.filter((group) => group.main.checkedOut), others: groups.filter((group) => !group.main.checkedOut), pending: isPending };
  }, [data, isPending, tasks]);
}

/** Opens a review at its guide, or its diff when it has none. Nothing is checked out. */
export function useOpenReview() {
  const { repoPath, navigate } = useRepoNav();

  return useCallback((review: BranchReview, at: Record<string, string> = { view: review.hasGuide ? 'guide' : 'files' }) => {
    const extra = { ref: review.ref, ...at };
    if (review.folder) {
      void openRepoAt(review.folder, navigate, { extra });
      return;
    }
    navigate(repoRoute(repoPath, extra));
  }, [repoPath, navigate]);
}

export interface ReviewReading extends ReadingProgress {
  sessionId: string | null;
  guide: Guide | undefined;
  diff: ParsedDiff | undefined;
  diffPending: boolean;
  /** Everything above is loaded, or can't be. */
  ready: boolean;
  chapters: ReadingChapter[];
  reviewedFiles: Set<string>;
  /** The guide describes another version of the changes. */
  stale: boolean;
}

/** A review's guide and diff, and how far it has been read. Loads nothing without a `review`. */
export function useReviewReading(review: BranchReview | undefined): ReviewReading {
  const repoPath = useRepoPath();
  const place = review?.folder ?? repoPath;
  const { data: session, isError: sessionFailed } = useQuery({
    queryKey: ['review-session', place, review?.ref],
    queryFn: () => tauri.getSession(place, review!.ref),
    enabled: !!review,
  });
  const sessionId = session?.id ?? null;
  const { data: savedGuide, isPending: guidePending } = useGuide(sessionId);
  const guide = savedGuide ?? undefined;
  // A branch checked out in another folder can still be compared from this one.
  const { data: diff, isPending: diffPending } = useQuery({ ...diffOptions(false, review?.folder ? `${review.base}...${review.branch}` : review?.ref), enabled: !!review });
  const { reviewedFiles, loading: marksPending } = useViewedFiles(sessionId, diff, review?.ref ?? '');
  const chapters = useMemo(() => (guide && diff ? readingChapters(guide, diff.files) : []), [guide, diff]);
  const progress = useMemo(() => readingProgress(chapters, reviewedFiles), [chapters, reviewedFiles]);
  const files = diff?.files ?? [];
  return {
    ...progress,
    // Without a guide there are no chapters to count, only files.
    done: files.length > 0 && files.every((file) => reviewedFiles.has(getFilePath(file))),
    sessionId,
    guide,
    diff,
    diffPending,
    ready: sessionFailed || (!!sessionId && !guidePending && !marksPending && !diffPending),
    chapters,
    reviewedFiles,
    stale: !!guide && !review?.folder && isGuideStale(guide, diff, chapters),
  };
}

/** Opens a review's guide at a chapter, by default the one to read next. Without a guide it opens the diff. */
export function useReadReview() {
  const repoPath = useRepoPath();
  const openReview = useOpenReview();

  return (review: BranchReview, reading: ReviewReading, chapter = reading.next?.key) => {
    if (chapter !== undefined && reading.sessionId) {
      writeViewState(`diff:${reading.sessionId}:guideStep`, chapter, review.folder ?? repoPath);
    }
    openReview(review);
  };
}

/** The first `count` items, and how many more `showAll` brings. */
export function useFirstFew<T>(items: T[], count: number): { shown: T[]; hidden: number; showAll: () => void } {
  const [all, setAll] = useState(false);
  const shown = all ? items : items.slice(0, count);
  return { shown, hidden: items.length - shown.length, showAll: () => setAll(true) };
}
