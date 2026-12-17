import { describe, expect, it } from 'vitest';
import { baseLabel, groupReviews } from '../src/lib/branch-reviews';
import type { BranchReview } from '../src/lib/types';

const review = (branch: string, base: string, more: Partial<BranchReview> = {}): BranchReview => ({
  ref: `${base}...${branch}`, base, branch, folder: null, checkedOut: false, hasGuide: false, openThreads: 0, viewedFiles: 0, updatedAt: '', ...more,
});

describe('groupReviews', () => {
  it('shows a branch once and opens the review of this folder', () => {
    const groups = groupReviews([
      review('feat', 'main', { folder: '/src/app-feat', openThreads: 2, hasGuide: true, updatedAt: '2' }),
      review('feat', 'main', { openThreads: 1, updatedAt: '1' }),
    ]);
    expect(groups).toHaveLength(1);
    expect(groups[0].main.folder).toBeNull();
    expect(groups[0].elsewhere.map((item) => item.folder)).toEqual(['/src/app-feat']);
    expect(groups[0]).toMatchObject({ openThreads: 3, hasGuide: true, updatedAt: '2' });
  });

  it('opens the other folder when the review is only there', () => {
    const [group] = groupReviews([review('feat', 'main', { folder: '/src/app-feat' })]);
    expect(group.main.folder).toBe('/src/app-feat');
    expect(group.elsewhere).toEqual([]);
  });

  it('keeps reviews against different bases apart, in order', () => {
    const groups = groupReviews([review('feat', 'upstream/main'), review('fix', 'main'), review('feat', 'main')]);
    expect(groups.map((group) => group.key)).toEqual(['upstream/main...feat', 'main...fix', 'main...feat']);
  });
});

describe('baseLabel', () => {
  it('names the remote only when a branch has several bases', () => {
    const groups = groupReviews([review('feat', 'upstream/main'), review('feat', 'main'), review('fix', 'upstream/main')]);
    expect(groups.map((group) => baseLabel(group, groups))).toEqual(['upstream/main', 'main', 'main']);
  });
});
