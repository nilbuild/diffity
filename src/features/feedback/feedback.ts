export type FeedbackKind = 'idea' | 'bug';

export const REPO_URL = 'https://github.com/nilbuild/diffity';
const NEW_ISSUE_URL = `${REPO_URL}/issues/new`;

export function feedbackUrl(kind: FeedbackKind): string {
  const template = kind === 'idea' ? 'feature_request.yml' : 'bug_report.yml';
  return `${NEW_ISSUE_URL}?template=${template}`;
}
