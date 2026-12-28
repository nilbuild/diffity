import { describe, expect, it } from 'vitest';
import { feedbackUrl } from '../src/features/feedback/feedback';

describe('feedbackUrl', () => {
  it('opens the matching issue template', () => {
    expect(feedbackUrl('idea')).toBe('https://github.com/nilbuild/diffity/issues/new?template=feature_request.yml');
    expect(feedbackUrl('bug')).toBe('https://github.com/nilbuild/diffity/issues/new?template=bug_report.yml');
  });
});
