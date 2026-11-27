import { describe, it, expect } from 'vitest';
import { labelFor, parsePrInput, prRefFor } from '../src/features/pr/pr-checkout';
import { isPrRef, prReviewRef, prViewRefFor, viewedPrNumber } from '../src/lib/pr-ref';
import { guessBaseBranch } from '../src/hooks/use-repo-state';

describe('parsePrInput', () => {
  it('accepts numbers and PR urls', () => {
    expect(parsePrInput('12')).toBe('12');
    expect(parsePrInput(' #12 ')).toBe('12');
    expect(parsePrInput('https://github.com/o/r/pull/7/files')).toBe('https://github.com/o/r/pull/7/files');
  });

  it('rejects search text', () => {
    expect(parsePrInput('fix cache')).toBeNull();
    expect(parsePrInput('12a')).toBeNull();
    expect(parsePrInput('https://github.com/o/r/issues/7')).toBeNull();
  });
});

describe('labels and refs', () => {
  it('labels inputs by number', () => {
    expect(labelFor('12')).toBe('#12');
    expect(labelFor('https://github.com/o/r/pull/7')).toBe('#7');
  });

  it('diffs the PR against its base like GitHub', () => {
    expect(prRefFor({ baseRef: 'main' })).toBe('origin/main...HEAD');
    expect(prRefFor({ baseRef: 'main', baseRemote: 'upstream' })).toBe('upstream/main...HEAD');
  });
});

describe('guessBaseBranch', () => {
  const branch = (name: string, isRemote = name.includes('/')) => ({ name, isRemote, isCurrent: false, upstream: null, ahead: 0, behind: 0 });

  it('prefers upstream in a fork, then origin, then a local branch', () => {
    expect(guessBaseBranch([branch('main'), branch('origin/main'), branch('upstream/main')], 'feat')).toBe('upstream/main');
    expect(guessBaseBranch([branch('main'), branch('origin/main')], 'feat')).toBe('origin/main');
    expect(guessBaseBranch([branch('main')], 'feat')).toBe('main');
  });

  it('skips the current branch and its remote copies', () => {
    expect(guessBaseBranch([branch('main'), branch('upstream/main'), branch('master')], 'main')).toBe('master');
  });
});

describe('viewed pull requests', () => {
  it('views a PR from its fetched commits, on top of its base', () => {
    expect(prViewRefFor({ number: 12, baseRef: 'main' })).toBe('origin/main...refs/diffity/pr/12');
    expect(prViewRefFor({ number: 3, baseRef: 'dev', baseRemote: 'upstream' })).toBe('upstream/dev...refs/diffity/pr/3');
  });

  it('reads the PR number back from a view only', () => {
    expect(viewedPrNumber('origin/main...refs/diffity/pr/12')).toBe(12);
    expect(viewedPrNumber('origin/main...HEAD')).toBeNull();
    expect(viewedPrNumber('refs/diffity/pr/12')).toBeNull();
    expect(viewedPrNumber(null)).toBeNull();
  });

  it('knows both views of one PR', () => {
    const pr = { number: 12, baseRef: 'main' };
    expect(isPrRef('origin/main...HEAD', pr)).toBe(true);
    expect(isPrRef('origin/main...refs/diffity/pr/12', pr)).toBe(true);
    expect(isPrRef('origin/main...refs/diffity/pr/13', pr)).toBe(false);
    expect(prReviewRef(pr, true)).toBe('origin/main...refs/diffity/pr/12');
    expect(prReviewRef(pr, false)).toBe('origin/main...HEAD');
  });
});
