import type { BranchReview } from './types';

/** A branch's review against one base. It can exist in several folders (worktrees) of the repository. */
export interface ReviewGroup {
  key: string;
  base: string;
  branch: string;
  /** The one to open: this folder's, else the most recent. */
  main: BranchReview;
  /** The same review in other folders. */
  elsewhere: BranchReview[];
  hasGuide: boolean;
  openThreads: number;
  updatedAt: string;
}

/** One entry per branch and base, in the order of `reviews` (most recent first). */
export function groupReviews(reviews: BranchReview[]): ReviewGroup[] {
  const byKey = new Map<string, BranchReview[]>();
  for (const review of reviews) {
    const key = `${review.base}...${review.branch}`;
    byKey.set(key, [...(byKey.get(key) ?? []), review]);
  }
  return [...byKey].map(([key, places]) => {
    const main = places.find((review) => !review.folder) ?? places[0];
    return {
      key,
      base: main.base,
      branch: main.branch,
      main,
      elsewhere: places.filter((review) => review !== main),
      hasGuide: places.some((review) => review.hasGuide),
      openThreads: places.reduce((sum, review) => sum + review.openThreads, 0),
      updatedAt: places[0].updatedAt,
    };
  });
}

/** `main`, or the base in full when the branch also has a review against another one. */
export function baseLabel(group: ReviewGroup, all: ReviewGroup[]): string {
  const ambiguous = all.some((other) => other.branch === group.branch && other.base !== group.base);
  return ambiguous ? group.base : group.base.replace(/^(origin|upstream)\//, '');
}
