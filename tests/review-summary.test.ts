import { describe, expect, it } from 'vitest';
import { appendSummary } from '../src/features/review/review-summary';

describe('appendSummary', () => {
  it('keeps what was typed above the suggestion', () => {
    expect(appendSummary('', 'Looks good')).toBe('Looks good');
    expect(appendSummary('  \n', 'Looks good')).toBe('Looks good');
    expect(appendSummary('Mine\n', 'Looks good')).toBe('Mine\n\nLooks good');
  });
});
