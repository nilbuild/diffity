import { describe, expect, it } from 'vitest';
import { clearedSummary } from '../src/features/review/clear-review';
import type { ClearedReview, Guide, ThreadSnapshot } from '../src/lib/types';

const snapshot = { thread: { id: 't' }, githubCommentId: null } as unknown as ThreadSnapshot;
const guide = { sessionId: 's' } as Guide;

function cleared(threads: number, viewed: number, withGuide: boolean): ClearedReview {
  return {
    sessionId: 's',
    threads: Array.from({ length: threads }, () => snapshot),
    viewed: Array.from({ length: viewed }, (_, i) => ({ filePath: `f${i}`, contentHash: 'h' })),
    guide: withGuide ? guide : null,
  };
}

describe('clearedSummary', () => {
  it('lists what was cleared', () => {
    expect(clearedSummary(cleared(12, 8, true))).toBe('12 comments, 8 viewed marks and the guide');
    expect(clearedSummary(cleared(1, 1, false))).toBe('1 comment and 1 viewed mark');
    expect(clearedSummary(cleared(0, 0, true))).toBe('the guide');
    expect(clearedSummary(cleared(0, 0, false))).toBe('');
  });
});
