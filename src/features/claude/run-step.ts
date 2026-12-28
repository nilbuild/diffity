import type { ActivityItem, RunActivity } from './run-activity';
import { describeTool } from './tool-label';

export interface RunStep {
  verb: string;
  subject: string | null;
  code: boolean;
  title: string | null;
}

const NOW: Record<string, string> = {
  Read: 'Reading',
  'Read the diff': 'Reading the diff',
  View: 'Reading',
  List: 'Listing files in',
  Edit: 'Editing',
  Write: 'Writing',
  Create: 'Creating',
  Delete: 'Deleting',
  Deleted: 'Deleting',
  Move: 'Moving',
  Ran: 'Running',
  'Ran git': 'Running git',
  'Ran tests': 'Running tests',
  'Ran a tool script': 'Running a tool script',
  Searched: 'Searching for',
  'Searched for': 'Searching for',
  'Searched the web': 'Searching the web',
  'Fetched a page': 'Reading a web page',
  'Listed files': 'Listing files',
  'Looked for files': 'Looking for files',
  'Checked GitHub': 'Checking GitHub',
  'Checked the build': 'Checking the build',
  'Checked git status': 'Checking git status',
  'Checked git history': 'Checking git history',
  'Looked at the diff': 'Looking at the diff',
  'Looked at a commit': 'Looking at a commit',
  'Listed branches': 'Listing branches',
  'Listed tracked files': 'Listing files',
  'Checked comments': 'Reading comments',
  'Checked who changed': 'Checking who changed',
  'Type-checked': 'Type-checking',
  Linted: 'Linting',
  Built: 'Building',
  'Counted lines': 'Counting lines',
  'Made a folder': 'Making a folder',
  'Added a comment': 'Adding a comment',
  'Added a general comment': 'Adding a comment',
  'Replied to a comment': 'Writing the reply',
  'Resolved a comment': 'Resolving the comment',
  'Dismissed a comment': 'Dismissing the comment',
  'Wrote the guide': 'Writing the guide',
  'Loaded tools': 'Loading tools',
  'Updated the plan': 'Planning',
  'Started a subagent': 'Running a subagent',
};

function plain(verb: string): RunStep {
  return { verb, subject: null, code: false, title: null };
}

function fileName(path: string): string {
  return path.replace(/\s+\(.*\)$/, '').split('/').filter(Boolean).pop() ?? path;
}

export function currentStep(activity: Pick<RunActivity, 'items' | 'waiting' | 'preparing' | 'repoPath'>): RunStep {
  const last: ActivityItem | undefined = activity.items[activity.items.length - 1];
  if (!last) {
    if (activity.preparing) {
      return plain('Getting the code ready');
    }
    return plain(activity.waiting ? 'Waiting for another window' : 'Starting');
  }
  if (last.kind === 'thought') {
    return plain('Thinking');
  }
  if (last.kind === 'text') {
    return plain('Writing');
  }
  if (last.kind === 'comment') {
    return plain('Adding a comment');
  }
  const label = describeTool(last, activity.repoPath);
  const subject = label.subject?.trim().split('\n')[0] || null;
  if (label.verb === 'Searched' && !subject) {
    return plain('Searching');
  }
  return {
    verb: NOW[label.verb] ?? label.verb,
    subject: subject && label.subjectKind === 'path' ? fileName(subject) : subject,
    code: label.subjectKind !== 'text',
    title: label.command ?? subject,
  };
}
