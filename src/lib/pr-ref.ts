import type { PullRequest } from './types';

type PrBase = Pick<PullRequest, 'baseRef'> & { baseRemote?: string | null };

/** The PR's base branch on the remote its pull requests live on, e.g. `upstream/main` in a fork setup. */
export function prBaseFor(pr: PrBase): string {
  return `${pr.baseRemote ?? 'origin'}/${pr.baseRef}`;
}

/** The view a checked-out pull request is reviewed in: its commits on top of the base. */
export function prRefFor(pr: PrBase): string {
  return `${prBaseFor(pr)}...HEAD`;
}

export const PR_VIEW_REF_PREFIX = 'refs/diffity/pr/';

export function prViewRefFor(pr: PrBase & Pick<PullRequest, 'number'>): string {
  return `${prBaseFor(pr)}...${PR_VIEW_REF_PREFIX}${pr.number}`;
}

export function viewedPrNumber(ref: string | null | undefined): number | null {
  if (!ref) {
    return null;
  }
  const match = /\.\.\.refs\/diffity\/pr\/(\d+)$/.exec(ref);
  return match ? Number(match[1]) : null;
}

export function prReviewRef(pr: PrBase & Pick<PullRequest, 'number'>, viewing: boolean): string {
  return viewing ? prViewRefFor(pr) : prRefFor(pr);
}

export function isPrRef(ref: string | null | undefined, pr: PrBase & Pick<PullRequest, 'number'>): boolean {
  return !!ref && (ref === prRefFor(pr) || ref === prViewRefFor(pr));
}
