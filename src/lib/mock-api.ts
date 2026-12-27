import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { invoke as tauriInvoke } from '@tauri-apps/api/core';
import { overrideInvoke } from './tauri';
import { isTauri } from './platform';
import { emit } from '@tauri-apps/api/event';
import type {
  TerminalStatus,
  AgentEvent,
  Branch,
  ClearedReview,
  Comment,
  Commit,
  DiffFileSummary,
  DiffResult,
  Guide,
  NewThread,
  Review,
  ReviewSession,
  ReviewVerdict,
  Thread,
  ThreadStatus,
  TreeEntry,
  SearchMatch,
  SearchOptions,
  SearchResult,
} from './types';
import { createTaskMockHandlers } from './mock-api-tasks';
import { FIXTURE_CONTENTS, FIXTURE_FILES, FIXTURE_PATCH, FIXTURE_VERSIONS } from './mock-fixtures';
import { createAgentMockHandlers } from './mock-api-agents';
import { createStagingMock } from './mock-api-staging';
import { createHistoryMock } from './mock-api-history';
import { mentionsAgent } from './mentions';

type Args = Record<string, unknown>;

const REPO_PATH = '/Users/demo/code/tiny-serve';

const clean = { staged: 0, unstaged: 0, untracked: 0, ahead: 0, behind: 0 };
const OTHER_STATUS: Record<string, { branch: string | null; upstream: string | null; ahead: number; behind: number; staged: number; unstaged: number; untracked: number }> = {
  diffity: { ...clean, branch: 'feat/history', upstream: 'origin/feat/history', unstaged: 12, untracked: 2, ahead: 3 },
  'api-gateway': { ...clean, branch: 'main', upstream: 'origin/main' },
  'web-dashboard': { ...clean, branch: 'redesign-nav', upstream: 'origin/redesign-nav', staged: 2, unstaged: 3 },
  'billing-service': { ...clean, branch: 'main', upstream: 'origin/main', behind: 4 },
  'auth-kit': { ...clean, branch: 'main', upstream: 'origin/main' },
  'mobile-app': { ...clean, branch: 'fix/login-crash', upstream: null, unstaged: 1 },
  'design-system': { ...clean, branch: 'tokens-v2', upstream: 'origin/tokens-v2', unstaged: 21, untracked: 6, ahead: 1, behind: 2 },
  'docs-site': { ...clean, branch: 'main', upstream: 'origin/main' },
  infra: { ...clean, branch: null, upstream: null },
  'analytics-worker': { ...clean, branch: 'main', upstream: 'origin/main', untracked: 1 },
  'cli-tools': { ...clean, branch: 'release/2.4', upstream: 'origin/release/2.4', ahead: 5 },
};
const PNG_1PX =
  'iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAPklEQVR4nGNgGAWjYBSMglEwCkbBKBgFo2AUjIJRMApGwSgYBaNgFIyCUTAKRsEoGAWjYBSMglEwCkbBKBgFAwD2yAIRwX5/8wAAAABJRU5ErkJggg==';

const now = () => new Date().toISOString();
let idCounter = 1000;
const newId = () => `${(++idCounter).toString(16)}a1b2c3d4e5f6`;

const sessions = new Map<string, ReviewSession>();
const threads = new Map<string, Thread>();
const reviews = new Map<string, Review>();
const viewed = new Map<string, Map<string, string>>();
const guides = new Map<string, Guide>();
const settings = new Map<string, string>([['theme', 'system']]);

/** `main` and `main...HEAD` share one review, like the backend's `shared_session_ref`. */
function sharedRef(ref: string): string {
  const allChanges = !ref.includes('..') && !ref.startsWith('__') && !['work', '.', 'staged', 'unstaged'].includes(ref)
    && !/^[0-9a-f]{7,40}$/i.test(ref) && !/\bHEAD\b/.test(ref);
  return allChanges ? `${ref}...HEAD` : ref;
}

function sessionFor(repoPath: string, ref: string): ReviewSession {
  const key = `${repoPath}::${sharedRef(ref)}`;
  const existing = sessions.get(key);
  if (existing) {
    return { ...existing, ref };
  }
  const session = { id: `sess-${sessions.size + 1}`, repoPath, ref: sharedRef(ref) };
  sessions.set(key, session);
  return { ...session, ref };
}

function makeComment(
  threadId: string,
  body: string,
  authorType: Comment['authorType'],
  authorName: string,
  reviewId: string | null = null,
): Comment {
  return {
    id: newId(),
    threadId,
    authorType,
    authorName,
    body,
    createdAt: now(),
    githubCommentId: null,
    pending: reviewId !== null,
    reviewId,
    mentionsAgent: authorType === 'user' && mentionsAgent(body),
  };
}

function pendingReviewFor(sessionId: string): Review | null {
  return [...reviews.values()].find((r) => r.sessionId === sessionId && r.state === 'pending') ?? null;
}

function ensurePendingReview(sessionId: string): Review {
  const existing = pendingReviewFor(sessionId);
  if (existing) {
    return existing;
  }
  const review: Review = {
    id: `rev-${newId()}`,
    sessionId,
    state: 'pending',
    body: '',
    verdict: null,
    pendingCount: 0,
    commentCount: 0,
    threadIds: [],
    mentionedThreadIds: [],
    bodyMentionsAgent: false,
    createdAt: now(),
    submittedAt: null,
  };
  reviews.set(review.id, review);
  return review;
}

function fillReview(review: Review): Review {
  const comments = [...threads.values()].flatMap((t) => t.comments).filter((c) => c.reviewId === review.id);
  const threadIds: string[] = [];
  const mentionedThreadIds: string[] = [];
  for (const c of comments) {
    if (!threadIds.includes(c.threadId)) {
      threadIds.push(c.threadId);
    }
    if (c.mentionsAgent && !mentionedThreadIds.includes(c.threadId)) {
      mentionedThreadIds.push(c.threadId);
    }
  }
  return {
    ...review,
    pendingCount: comments.filter((c) => c.pending).length,
    commentCount: comments.length,
    threadIds,
    mentionedThreadIds,
    bodyMentionsAgent: mentionsAgent(review.body),
  };
}

function insertThread(input: NewThread): Thread {
  const id = newId();
  const reviewId = input.pending ? ensurePendingReview(input.sessionId).id : null;
  const thread: Thread = {
    id,
    sessionId: input.sessionId,
    filePath: input.filePath,
    side: input.side,
    startLine: input.startLine,
    endLine: input.endLine,
    status: 'open',
    severity: input.severity ?? null,
    anchorContent: input.anchorContent ?? null,
    githubThreadId: null,
    comments: [makeComment(id, input.body, input.authorType ?? 'user', input.authorName ?? 'You', reviewId)],
    createdAt: now(),
    updatedAt: now(),
    pending: reviewId !== null,
    reviewId,
    code: 'same',
    viewRef: input.viewRef ?? [...sessions.values()].find((session) => session.id === input.sessionId)?.ref ?? null,
  };
  threads.set(id, thread);
  return thread;
}

function seedThreads() {
  const sessionId = sessionFor(REPO_PATH, 'work').id;
  insertThread({
    sessionId,
    filePath: 'src/server.ts',
    side: 'new',
    startLine: 44,
    endLine: 48,
    body: 'The cache is keyed by absolute path but never invalidated when the file changes on disk. Consider keying by `mtime` too.',
    severity: 'must-fix',
    authorType: 'agent',
    authorName: 'Claude Code',
  });
  const reply = insertThread({
    sessionId,
    filePath: 'src/utils/format.ts',
    side: 'new',
    startLine: 26,
    endLine: 27,
    body: 'This changes the return shape of `pluralize` — callers that concatenated the count will now print it twice.',
    severity: 'suggestion',
  });
  reply.anchorContent = 'export function pluralize(count: number, word: string) {\n  return count === 1 ? word : `${word}s`;';
  reply.code = 'changed';
  reply.comments.push(makeComment(reply.id, 'Good catch, I checked and there is only one caller. Updating it.', 'github', 'octocat'));
  insertThread({
    sessionId,
    filePath: 'src/server.ts',
    side: 'old',
    startLine: 48,
    endLine: 48,
    body: 'Why was the 404 log removed?',
    severity: 'question',
  });
  insertThread({
    sessionId,
    filePath: '__general__',
    side: 'new',
    startLine: 0,
    endLine: 0,
    body: 'Overall looks good. Please add a test for the LRU eviction in `cache.ts`.',
    authorType: 'agent',
    authorName: 'Claude Code',
  });
  insertThread({
    sessionId,
    filePath: 'src/server.ts',
    side: 'new',
    startLine: 120,
    endLine: 121,
    body: 'This thread points at lines that no longer exist.',
    anchorContent: '  server.close();\n  process.exit(0);',
  });
  const resolved = insertThread({
    sessionId,
    filePath: 'src/cache.ts',
    side: 'new',
    startLine: 2,
    endLine: 2,
    body: 'Make MAX_ENTRIES configurable?',
    severity: 'nit',
  });
  resolved.status = 'resolved';
}

seedThreads();

function buildTree(): TreeEntry[] {
  const files = new Set(Object.keys(FIXTURE_CONTENTS));
  files.add('docs/screenshot.png');
  for (const path of Object.keys(LARGE_FIXTURES)) {
    files.add(path);
  }
  for (let pkg = 1; pkg <= 30; pkg++) {
    for (let file = 1; file <= 8; file++) {
      files.add(`packages/pkg-${pkg}/src/module-${file}.ts`);
    }
  }
  const dirs = new Set<string>();
  for (const path of files) {
    const parts = path.split('/');
    for (let i = 1; i < parts.length; i++) {
      dirs.add(parts.slice(0, i).join('/'));
    }
  }
  return [
    ...[...dirs].map((path) => ({ path, kind: 'dir' as const })),
    ...[...files].map((path) => ({ path, kind: 'file' as const })),
  ].sort((a, b) => a.path.localeCompare(b.path));
}

/** Large files for exercising the file viewer: a 43k-line lockfile and a one-line minified bundle. */
const LARGE_FIXTURES: Record<string, () => string> = {
  'pnpm-lock.yaml': () => {
    const lines = ["lockfileVersion: '9.0'", '', 'packages:'];
    for (let i = 0; lines.length < 43393; i++) {
      lines.push('', `  /pkg-${i}@1.${i % 20}.${i % 7}:`, `    resolution: {integrity: sha512-${'x'.repeat(40)}${i}}`, '    engines: {node: \'>=18\'}', '    dev: true');
    }
    return lines.join('\n');
  },
  'dist/bundle.min.js': () => Array.from({ length: 20000 }, (_, i) => `var a${i}=function(b){return b+${i}};`).join(''),
};

function fileContents(path: string): string {
  if (LARGE_FIXTURES[path]) {
    return LARGE_FIXTURES[path]();
  }
  if (FIXTURE_CONTENTS[path] !== undefined) {
    return FIXTURE_CONTENTS[path];
  }
  return `export function ${path.split('/').pop()?.replace(/[^a-z0-9]/gi, '_')}() {\n  return '${path}';\n}\n`;
}

/** Like `core/search.rs`: JS regex instead of Rust's, same caps and shapes. */
function mockSearch(options: SearchOptions): SearchResult {
  const empty: SearchResult = { files: [], total: 0, truncated: false, cancelled: false, tooLarge: 0 };
  if (!options.query) {
    return empty;
  }
  let source = options.regex ? options.query : options.query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  if (options.wholeWord) {
    source = `\\b(?:${source})\\b`;
  }
  let re: RegExp;
  try {
    re = new RegExp(source, options.caseSensitive ? 'g' : 'gi');
  } catch (error) {
    const message = String((error as Error).message).replace(/^Invalid regular expression: \/.*\/[a-z]*: /, '');
    throw { code: 'invalid', message: message.charAt(0).toUpperCase() + message.slice(1) };
  }
  const only = options.paths ? new Set(options.paths) : null;
  const paths = buildTree().filter((entry) => entry.kind === 'file' && !entry.path.endsWith('.png') && (!only || only.has(entry.path))).map((entry) => entry.path);
  const result: SearchResult = { files: [], total: 0, truncated: false, cancelled: false, tooLarge: 0 };
  for (const path of paths) {
    const text = fileContents(path);
    if (text.length > 1024 * 1024) {
      result.tooLarge = (result.tooLarge ?? 0) + 1;
      continue;
    }
    const matches: SearchMatch[] = [];
    text.split('\n').forEach((line, index) => {
      if (result.total + matches.length >= 2000) {
        result.truncated = true;
        return;
      }
      const ranges: [number, number][] = [];
      for (const match of line.matchAll(re)) {
        if (match[0]) {
          ranges.push([match.index, match.index + match[0].length]);
        }
      }
      if (ranges.length) {
        matches.push({ line: index + 1, text: line.length > 300 ? line.slice(0, 300) + '…' : line, ranges });
      }
    });
    if (matches.length) {
      result.files.push({ path, matches });
      result.total += matches.length;
    }
  }
  return result;
}

/** The newer side's commit, like the backend: HEAD (the newest mock commit) for working-tree views. */
function mockHeadSha(ref: string): string | null {
  const commit = /^([0-9a-f]{7,40})~1\.\.\1$/i.exec(ref)?.[1];
  if (commit) {
    return commits.find((item) => item.sha.startsWith(commit))?.sha ?? commit;
  }
  return ref.includes('..') ? null : commits[0].sha;
}

const staging = createStagingMock(() => {
  void emit('repo-changed', { repoPath: REPO_PATH });
});

function diffFor(ref: string): DiffResult {
  const working = ['work', '.', 'staged', 'unstaged'].includes(ref);
  const view = staging.view(working ? ref : 'work');
  return {
    resolved: {
      ref,
      label: ref === 'work' ? 'Uncommitted changes' : ref === 'staged' ? 'Staged changes' : ref === 'unstaged' ? 'Unstaged changes' : ref,
      canRevert: ref === 'work' || ref === 'unstaged' || ref === 'staged',
      canEdit: ref === 'work' || ref === 'unstaged',
      baseSha: 'a1b2c3d',
      headSha: mockHeadSha(ref),
    },
    files: working ? view.files : FIXTURE_FILES.map((file): DiffFileSummary => ({ ...file })),
    patch: working ? view.patch : FIXTURE_PATCH,
    fingerprint: `fp-${ref}-${fingerprintBump}-${view.version}`,
  };
}

let fingerprintBump = 0;

interface LargeFixture {
  diff: DiffResult;
  patches?: Record<string, string>;
}

/** Dev only: `?mockDiff=<url>` serves a recorded `get_diff` result (e.g. a 2,000-file diff) to measure rendering. */
const largeFixtureUrl = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('mockDiff');
const largeFixture: Promise<LargeFixture> | null = largeFixtureUrl
  ? fetch(largeFixtureUrl).then((response) => response.json()).then((json) => ('diff' in json ? json : { diff: json }))
  : null;

const commits: Commit[] = Array.from({ length: 40 }, (_, i) => ({
  sha: `${(0xabcdef0 + i * 7919).toString(16)}${'0'.repeat(33)}`,
  shortSha: (0xabcdef0 + i * 7919).toString(16).slice(0, 7),
  subject: [
    'Add in-memory cache to static server',
    'Fix byte formatting for exact 1024 boundaries',
    'Refactor logger to share write()',
    'Bump dependencies',
    'Document CLI flags in README',
  ][i % 5],
  author: i % 3 === 0 ? 'Kamran Ahmed' : 'Jane Doe',
  authorEmail: i % 3 === 0 ? 'kamranahmed.se@gmail.com' : 'jane@example.com',
  date: new Date(Date.now() - i * 3600_000 * 7).toISOString(),
  parents: i < 39 ? [`${(0xabcdef0 + (i + 1) * 7919).toString(16)}${'0'.repeat(33)}`] : [],
  filesChanged: (i % 4) + 1,
  additions: (i * 13) % 90 + 2,
  deletions: (i * 7) % 40,
}));

const history = createHistoryMock(commits);

const branches: Branch[] = [
  { name: 'feat/cache', isRemote: false, isCurrent: true, upstream: 'origin/feat/cache', ahead: 2, behind: 0 },
  { name: 'main', isRemote: false, isCurrent: false, upstream: 'origin/main', ahead: 0, behind: 0 },
  { name: 'origin/main', isRemote: true, isCurrent: false, upstream: null, ahead: 0, behind: 0 },
];

function touch(thread: Thread) {
  thread.updatedAt = now();
  void emit('threads-changed', { sessionId: thread.sessionId });
  return thread;
}

function simulateAgent(args: Args) {
  const channel = args.onEvent as { onmessage?: (event: AgentEvent) => void } | undefined;
  const send = (event: AgentEvent) => channel?.onmessage?.(event);
  const text = 'This is a mocked agent response. In the desktop app, the selected agent streams here.';
  return new Promise<void>((resolve) => {
    let i = 0;
    const timer = setInterval(() => {
      if (i >= text.length) {
        clearInterval(timer);
        send({ type: 'done', stopReason: 'end_turn' });
        resolve();
        return;
      }
      send({ type: 'text', messageId: 'm1', delta: text.slice(i, i + 6) });
      i += 6;
    }, 30);
  });
}

function mockRefLabel(ref: string): string {
  if (ref === '__tree__') {
    return 'Files';
  }
  if (ref === 'work' || ref === '.') {
    return 'Uncommitted changes';
  }
  const commit = /^([0-9a-f]{7,40})~1\.\.\1$/i.exec(ref);
  if (commit) {
    return `Commit ${commit[1].slice(0, 7)}`;
  }
  return ref.includes('..') ? ref : `Changes since ${ref}`;
}

const terminalMock: TerminalStatus = {
  allowed: false,
  serverName: 'diffity',
  command: ['/Applications/Diffity.app/Contents/MacOS/diffity-mcp', '--terminal', '--socket', '/Users/demo/Library/Application Support/com.diffity.app/mcp.sock'],
  agents: [
    { agent: 'claude', found: true, connected: false, outdated: false },
    { agent: 'codex', found: false, connected: false, outdated: false },
    { agent: 'pi', found: true, connected: true, outdated: true },
    { agent: 'antigravity', found: true, connected: false, outdated: false },
  ],
  cli: { name: 'diffity', path: '/usr/local/bin/diffity', installed: false, broken: false },
};

const MOCK_HOME = '/Users/demo';
const MOCK_FOLDERS = [`${MOCK_HOME}/Desktop`, `${MOCK_HOME}/Documents`, `${MOCK_HOME}/Downloads`, `${MOCK_HOME}/code/scratch`, `${MOCK_HOME}/work/notes`];

function mockRepoPaths() {
  return (handlers.recent_repos({}) as Array<{ path: string }>).map((repo) => repo.path);
}

const handlers: Record<string, (args: Args) => unknown> = {
  open_repo: (args) => ({
    path: args.path,
    name: String(args.path).split('/').filter(Boolean).pop() ?? 'repo',
    isGit: true,
    branch: 'feat/cache',
    headSha: 'a1b2c3d4',
    remoteUrl: 'https://github.com/demo/tiny-serve.git',
  }),
  repo_remote_urls: (args) => [`https://github.com/demo/${String(args.path).split('/').pop()}.git`],
  project_icon: () => null,
  take_open_requests: () => [],
  list_worktrees: () => [],
  git_held_prs: () => [],
  list_viewed_prs: () => [],
  refresh_viewed_prs: () => [],
  quick_open_roots: () => ({ home: MOCK_HOME, roots: [`${MOCK_HOME}/code`, `${MOCK_HOME}/work`] }),
  list_dir_suggestions: (args) => {
    const input = String(args.pathPrefix ?? '').replace(/^~(?=\/|$)/, MOCK_HOME);
    const cut = input.lastIndexOf('/');
    const dir = cut <= 0 ? '/' : input.slice(0, cut);
    const segment = input.slice(cut + 1);
    const repos = mockRepoPaths();
    const names = new Set<string>();
    for (const path of [...repos, ...MOCK_FOLDERS]) {
      if (!path.startsWith(`${dir}/`)) {
        continue;
      }
      names.add(path.slice(dir.length + 1).split('/')[0]);
    }
    const entries = [...names]
      .filter((name) => name.toLowerCase().startsWith(segment.toLowerCase()))
      .map((name) => {
        const path = `${dir}/${name}`;
        const isGit = repos.includes(path);
        return { path, name, isGit, branch: !isGit ? null : name in OTHER_STATUS ? OTHER_STATUS[name].branch : 'main' };
      })
      .sort((a, b) => Number(b.isGit) - Number(a.isGit) || a.name.localeCompare(b.name));
    return { dir, segment, inRepo: repos.some((repo) => dir === repo || dir.startsWith(`${repo}/`)), entries };
  },
  resolve_repo_root: (args) => {
    const path = String(args.path ?? '').replace(/^~(?=\/|$)/, MOCK_HOME).replace(/\/$/, '');
    const repoRoot = mockRepoPaths().find((repo) => path === repo || path.startsWith(`${repo}/`)) ?? null;
    const exists = !!repoRoot || MOCK_FOLDERS.some((folder) => folder === path || folder.startsWith(`${path}/`)) || mockRepoPaths().some((repo) => repo.startsWith(`${path}/`));
    return { path, exists, repoRoot };
  },
  recent_repos: () => [
    { path: REPO_PATH, name: 'tiny-serve', lastOpenedAt: now() },
    { path: '/Users/demo/code/diffity', name: 'diffity', lastOpenedAt: new Date(Date.now() - 86400_000).toISOString() },
    { path: '/Users/demo/work/api-gateway', name: 'api-gateway', lastOpenedAt: new Date(Date.now() - 5 * 86400_000).toISOString() },
    { path: '/Users/demo/work/web-dashboard', name: 'web-dashboard', lastOpenedAt: new Date(Date.now() - 6 * 86400_000).toISOString() },
    { path: '/Users/demo/work/billing-service', name: 'billing-service', lastOpenedAt: new Date(Date.now() - 7 * 86400_000).toISOString() },
    { path: '/Users/demo/work/auth-kit', name: 'auth-kit', lastOpenedAt: new Date(Date.now() - 8 * 86400_000).toISOString() },
    { path: '/Users/demo/work/mobile-app', name: 'mobile-app', lastOpenedAt: new Date(Date.now() - 9 * 86400_000).toISOString() },
    { path: '/Users/demo/work/design-system', name: 'design-system', lastOpenedAt: new Date(Date.now() - 10 * 86400_000).toISOString() },
    { path: '/Users/demo/work/docs-site', name: 'docs-site', lastOpenedAt: new Date(Date.now() - 11 * 86400_000).toISOString() },
    { path: '/Users/demo/work/infra', name: 'infra', lastOpenedAt: new Date(Date.now() - 12 * 86400_000).toISOString() },
    { path: '/Users/demo/work/analytics-worker', name: 'analytics-worker', lastOpenedAt: new Date(Date.now() - 13 * 86400_000).toISOString() },
    { path: '/Users/demo/work/cli-tools', name: 'cli-tools', lastOpenedAt: new Date(Date.now() - 14 * 86400_000).toISOString() },
  ],
  watch_repo: () => null,
  unwatch_repo: () => null,
  resolve_ref: (args) => diffFor(String(args.ref)).resolved,
  ref_in_checkout: () => true,
  diff_is_empty: () => false,
  get_diff: (args) => (largeFixture ? largeFixture.then((fixture) => fixture.diff) : diffFor(String(args.ref))),
  get_file_patch: (args) => (largeFixture ? largeFixture.then((fixture) => fixture.patches?.[String(args.path)] ?? '') : ''),
  diff_fingerprint: (args) => (largeFixture ? largeFixture.then((fixture) => fixture.diff.fingerprint) : diffFor(String(args.ref)).fingerprint),
  get_binary_versions: (args) => ({ old: null, new: { size: 98, base64: args.withData ? PNG_1PX : null } }),
  get_file_versions: (args) => FIXTURE_VERSIONS[String(args.path)] ?? { oldContents: null, newContents: null },
  list_commits: (args) => {
    const search = typeof args.search === 'string' ? args.search.toLowerCase() : '';
    const skip = Number(args.skip ?? 0);
    const count = Number(args.count ?? 20);
    const found = /^[0-9a-f]{7,40}$/.test(search) ? history.find(search) : null;
    if (found) {
      return [found];
    }
    return commits.filter((c) => !search || c.subject.toLowerCase().includes(search) || c.sha.startsWith(search) || c.author.toLowerCase().includes(search)).slice(skip, skip + count);
  },
  list_history: (args) => history.list(args.all === true, Number(args.skip ?? 0), Number(args.count ?? 100), typeof args.search === 'string' ? args.search : '', typeof args.path === 'string' ? args.path : ''),
  refs_containing: (args) => history.containing(String(args.sha)),
  history_tips: (args) => (args.all === true ? 'mock-all' : 'mock-head'),
  commit_details: (args) => history.details(String(args.sha), FIXTURE_FILES.map((file): DiffFileSummary => ({ ...file }))),
  list_branch_commits: (args) => {
    const skip = Number(args.skip ?? 0);
    const count = Number(args.count ?? 20);
    return commits.slice(0, 3).slice(skip, skip + count);
  },
  list_branches: () => branches,
  parent_branch: () => null,
  git_status: (args) => {
    const other = OTHER_STATUS[String(args.repoPath).split('/').pop() ?? ''];
    if (other) {
      return { ...other, dirty: other.staged + other.unstaged + other.untracked > 0 };
    }
    const counts = staging.counts();
    return { branch: 'feat/cache', upstream: 'origin/feat/cache', ahead: 2, behind: 0, ...counts, dirty: counts.staged + counts.unstaged + counts.untracked > 0 };
  },
  repo_overview: () => [
    { path: 'src/cache.ts', status: 'staged' },
    { path: 'src/server.ts', status: 'modified' },
    { path: 'src/utils/format.ts', status: 'modified' },
    { path: 'docs/notes.md', status: 'added' },
  ],
  ...staging.handlers,
  open_in_editor: () => null,
  terminal_status: () => ({ ...terminalMock, agents: terminalMock.agents.map((agent) => ({ ...agent })), cli: { ...terminalMock.cli } }),
  terminal_set_allowed: (args: Args) => {
    terminalMock.allowed = !!args.allowed;
    return null;
  },
  terminal_connect: (args: Args) => {
    terminalMock.agents = terminalMock.agents.map((agent) => (agent.agent === args.agent ? { ...agent, connected: true, outdated: false } : agent));
    terminalMock.allowed = true;
    return null;
  },
  terminal_disconnect: (args: Args) => {
    terminalMock.agents = terminalMock.agents.map((agent) => (agent.agent === args.agent ? { ...agent, connected: false, outdated: false } : agent));
    return null;
  },
  terminal_install_cli: () => {
    terminalMock.cli = { ...terminalMock.cli, installed: true, broken: false };
    return 'installed';
  },
  terminal_uninstall_cli: () => {
    terminalMock.cli = { ...terminalMock.cli, installed: false };
    return null;
  },
  list_tree: () => buildTree(),
  read_file: (args) => {
    const path = String(args.path);
    if (path.endsWith('.png')) {
      return { path, contents: null, binary: true, size: 2048 };
    }
    const contents = fileContents(path);
    return { path, contents, binary: false, size: contents.length };
  },
  read_file_base64: () => PNG_1PX,
  search_code: (args) => mockSearch(args.options as SearchOptions),
  get_session: (args) => sessionFor(String(args.repoPath), String(args.ref)),
  list_threads: (args) =>
    [...threads.values()]
      .filter((t) => t.sessionId === args.sessionId)
      .map((t) => ({ ...t, comments: [...t.comments] })),
  list_repo_threads: (args) => {
    const bySession = new Map([...sessions.values()].map((session) => [session.id, session]));
    return [...threads.values()]
      .filter((t) => bySession.get(t.sessionId)?.repoPath === args.repoPath)
      .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))
      .map((t) => {
        const ref = t.viewRef ?? bySession.get(t.sessionId)?.ref ?? 'work';
        const first = t.comments[0];
        return {
          id: t.id,
          sessionId: t.sessionId,
          ref,
          refLabel: mockRefLabel(ref),
          filePath: t.filePath,
          side: t.side,
          startLine: t.startLine,
          endLine: t.endLine,
          status: t.status,
          severity: t.severity,
          anchorContent: t.anchorContent,
          authorType: first?.authorType ?? 'user',
          authorName: first?.authorName ?? 'You',
          excerpt: (first?.body ?? '').replace(/\s+/g, ' ').trim().slice(0, 160),
          replyCount: Math.max(0, t.comments.length - 1),
          createdAt: t.createdAt,
          updatedAt: t.updatedAt,
          pending: t.pending,
          anchor: 'current',
          movedTo: null,
        };
      });
  },
  create_thread: (args) => touch(insertThread(args.input as NewThread)),
  add_reply: (args) => {
    const thread = threads.get(String(args.threadId));
    if (!thread) {
      throw { code: 'not_found', message: 'thread not found' };
    }
    const authorType = (args.authorType as Comment['authorType']) ?? 'user';
    const pending = authorType === 'user' && (args.pending === true || thread.pending);
    const reviewId = pending ? ensurePendingReview(thread.sessionId).id : null;
    thread.comments.push(makeComment(thread.id, String(args.body), authorType, (args.authorName as string) ?? 'You', reviewId));
    if (!pending && authorType === 'user' && thread.status !== 'open') {
      thread.status = 'open';
    }
    return touch(thread);
  },
  edit_comment: (args) => {
    for (const thread of threads.values()) {
      const comment = thread.comments.find((c) => c.id === args.commentId);
      if (comment) {
        comment.body = String(args.body);
        touch(thread);
      }
    }
    return null;
  },
  delete_comment: (args) => {
    for (const thread of threads.values()) {
      const index = thread.comments.findIndex((c) => c.id === args.commentId);
      if (index === -1) {
        continue;
      }
      thread.comments.splice(index, 1);
      if (thread.comments.length === 0) {
        threads.delete(thread.id);
      }
      touch(thread);
    }
    return null;
  },
  delete_thread: (args) => {
    const thread = threads.get(String(args.threadId));
    if (!thread) {
      throw { code: 'not_found', message: 'thread not found' };
    }
    threads.delete(thread.id);
    touch(thread);
    return { thread: structuredClone(thread), githubCommentId: null };
  },
  restore_thread: (args) => {
    const thread = structuredClone((args.snapshot as { thread: Thread }).thread);
    threads.set(thread.id, thread);
    return touch(thread);
  },
  delete_all_threads: (args) => {
    for (const thread of [...threads.values()]) {
      if (thread.sessionId === args.sessionId) {
        threads.delete(thread.id);
      }
    }
    void emit('threads-changed', { sessionId: args.sessionId });
    return null;
  },
  set_thread_status: (args) => {
    const thread = threads.get(String(args.threadId));
    if (!thread) {
      throw { code: 'not_found', message: 'thread not found' };
    }
    thread.status = args.status as ThreadStatus;
    thread.addressedBy = null;
    if (typeof args.summary === 'string' && args.summary) {
      thread.comments.push(makeComment(thread.id, args.summary, 'agent', 'Claude Code'));
    }
    return touch(thread);
  },
  get_pending_review: (args) => {
    const review = pendingReviewFor(String(args.sessionId));
    return review ? fillReview(review) : null;
  },
  start_review: (args) => fillReview(ensurePendingReview(String(args.sessionId))),
  get_review: (args) => {
    const review = reviews.get(String(args.reviewId));
    if (!review) {
      throw { code: 'not_found', message: 'review not found' };
    }
    return fillReview(review);
  },
  list_reviews: (args) =>
    [...reviews.values()].filter((r) => r.sessionId === args.sessionId).map((r) => fillReview(r)),
  submit_review: (args) => {
    const sessionId = String(args.sessionId);
    const body = typeof args.body === 'string' ? args.body.trim() : '';
    const verdict = (args.verdict as ReviewVerdict | null) ?? 'comment';
    const pending = pendingReviewFor(sessionId);
    const pendingCount = pending ? fillReview(pending).pendingCount : 0;
    if (pendingCount === 0 && !body && verdict === 'comment') {
      throw { code: 'invalid', message: 'the review has no comments and no summary' };
    }
    const review = ensurePendingReview(sessionId);
    const ts = now();
    for (const thread of threads.values()) {
      const drafts = thread.comments.filter((c) => c.reviewId === review.id && c.pending);
      if (drafts.length === 0) {
        continue;
      }
      for (const c of drafts) {
        c.pending = false;
        c.createdAt = ts;
      }
      thread.pending = false;
      thread.status = 'open';
      thread.updatedAt = ts;
    }
    Object.assign(review, { state: 'submitted', body, verdict, submittedAt: ts });
    void emit('threads-changed', { sessionId });
    return fillReview(review);
  },
  discard_review: (args) => {
    const sessionId = String(args.sessionId);
    const review = pendingReviewFor(sessionId);
    if (!review) {
      return null;
    }
    for (const thread of [...threads.values()]) {
      if (thread.reviewId === review.id) {
        threads.delete(thread.id);
        continue;
      }
      thread.comments = thread.comments.filter((c) => !(c.reviewId === review.id && c.pending));
    }
    reviews.delete(review.id);
    void emit('threads-changed', { sessionId });
    return null;
  },
  clear_review: (args) => {
    const sessionId = String(args.sessionId);
    const removed = [...threads.values()].filter((thread) => thread.sessionId === sessionId);
    for (const thread of removed) {
      threads.delete(thread.id);
    }
    const marks = viewed.get(sessionId) ?? new Map<string, string>();
    viewed.delete(sessionId);
    const guide = guides.get(sessionId) ?? null;
    guides.delete(sessionId);
    void emit('threads-changed', { sessionId });
    return {
      sessionId,
      threads: removed.map((thread) => ({ thread: structuredClone(thread), githubCommentId: null })),
      viewed: [...marks.entries()].map(([filePath, contentHash]) => ({ filePath, contentHash })),
      guide,
    };
  },
  restore_review: (args) => {
    const cleared = args.cleared as ClearedReview;
    for (const snapshot of cleared.threads) {
      if (!threads.has(snapshot.thread.id)) {
        threads.set(snapshot.thread.id, structuredClone(snapshot.thread));
      }
    }
    const marks = viewed.get(cleared.sessionId) ?? new Map<string, string>();
    for (const file of cleared.viewed) {
      if (!marks.has(file.filePath)) {
        marks.set(file.filePath, file.contentHash);
      }
    }
    viewed.set(cleared.sessionId, marks);
    if (cleared.guide && !guides.has(cleared.sessionId)) {
      guides.set(cleared.sessionId, cleared.guide);
    }
    void emit('threads-changed', { sessionId: cleared.sessionId });
    return null;
  },
  get_guide: (args) => guides.get(String(args.sessionId)) ?? null,
  get_summary_draft: (args) => {
    const sessionId = String(args.sessionId);
    const body = localStorage.getItem('mock.summary');
    return body ? { sessionId, body, agentName: 'Pi (terminal)', createdAt: 'mock' } : null;
  },
  delete_summary_draft: () => {
    localStorage.removeItem('mock.summary');
    return null;
  },
  delete_guide: (args) => {
    guides.delete(String(args.sessionId));
    return null;
  },
  list_viewed: (args) =>
    [...(viewed.get(String(args.sessionId)) ?? new Map()).entries()].map(([filePath, contentHash]) => ({ filePath, contentHash })),
  set_viewed: (args) => {
    const sessionId = String(args.sessionId);
    const map = viewed.get(sessionId) ?? new Map<string, string>();
    if (args.viewed) {
      map.set(String(args.filePath), String(args.contentHash));
    } else {
      map.delete(String(args.filePath));
    }
    viewed.set(sessionId, map);
    return null;
  },
  viewed_changes: () => '',
  get_diff_ignore_rules: (args) => settings.get(`diffignore:${String(args.repoPath)}`) ?? '',
  set_diff_ignore_rules: (args) => {
    settings.set(`diffignore:${String(args.repoPath)}`, String(args.rules));
    return null;
  },
  get_setting: (args) => settings.get(String(args.key)) ?? null,
  set_setting: (args) => {
    settings.set(String(args.key), String(args.value));
    return null;
  },
  list_agents: () => [
    { id: 'claude', name: 'Claude Code', installed: true, binaryPath: '/usr/local/bin/claude', authenticated: true, note: null },
    { id: 'codex', name: 'Codex', installed: false, binaryPath: null, authenticated: null, note: '`codex` not found on PATH' },
    { id: 'opencode', name: 'OpenCode', installed: false, binaryPath: null, authenticated: null, note: '`opencode` not found on PATH' },
    { id: 'pi', name: 'Pi', installed: false, binaryPath: null, authenticated: null, note: '`pi` not found on PATH' },
    { id: 'antigravity', name: 'Antigravity', installed: false, binaryPath: null, authenticated: null, note: '`agy` not found on PATH' },
  ],
  list_chats: () => [],
  start_chat: (args) => {
    const input = args.input as { repoPath: string; agentId: string; mode: string; title?: string };
    return { id: newId(), repoPath: input.repoPath, agentId: input.agentId, mode: input.mode, title: input.title ?? 'New chat', createdAt: now(), updatedAt: now() };
  },
  get_chat_messages: () => [],
  send_prompt: (args) => simulateAgent(args),
  cancel_prompt: () => null,
  respond_permission: () => null,
  delete_chat: () => null,
  github_auth_status: () => ({ authenticated: false, login: null, source: null, deviceFlowAvailable: false }),
  git_fetch: () => ({ ok: true, output: 'Fetched' }),
  git_pull: () => ({ ok: true, output: 'Already up to date.' }),
  git_push: () => ({ ok: true, output: 'Pushed' }),
  github_diffity_starred: () => null,
  github_star_diffity: () => null,
  git_commit_all: () => ({ ok: true, output: 'Committed' }),
  git_commit_paths: (args) => ({ ok: true, output: `Committed ${(args.paths as string[]).length} files` }),
  find_pr: () => null,
  list_prs: () => [],
  'plugin:dialog|open': () => REPO_PATH,
  'plugin:webview|create_webview_window': (args) => {
    const options = args.options as { url?: string } | undefined;
    window.open(`${location.origin}${location.pathname}${options?.url?.replace(/^index\.html/, '') ?? ''}`, '_blank');
    return null;
  },
};

export function installMockApi() {
  Object.assign(handlers, createAgentMockHandlers({
    repoPath: REPO_PATH,
    now,
    newId,
    sessionFor,
    insertThread,
    touch,
    threads,
    guides,
    fingerprintFor: (ref) => diffFor(ref).fingerprint,
  }));
  Object.assign(handlers, createTaskMockHandlers(REPO_PATH, now, newId));
  const handle = (cmd: string, payload: unknown) => {
    const handler = handlers[cmd];
    if (!handler) {
      console.warn('[mock-api] unhandled command', cmd, payload);
      throw { code: 'not_implemented', message: `mock: ${cmd}` };
    }
    return handler((payload ?? {}) as Args);
  };
  if (isTauri) {
    overrideInvoke((async (cmd: string, payload?: unknown, options?: Parameters<typeof tauriInvoke>[2]) => {
      if (cmd.startsWith('plugin:')) {
        return tauriInvoke(cmd, payload as Parameters<typeof tauriInvoke>[1], options);
      }
      return handle(cmd, payload);
    }) as typeof tauriInvoke);
  } else {
    mockWindows('main');
    mockIPC(handle, { shouldMockEvents: true });
  }
  (window as unknown as { __diffityMock: unknown }).__diffityMock = {
    bumpFingerprint: () => {
      fingerprintBump++;
      void emit('repo-changed', { repoPath: REPO_PATH });
    },
    addAgentComment: () => {
      const sessionId = sessionFor(REPO_PATH, 'work').id;
      touch(
        insertThread({
          sessionId,
          filePath: 'src/utils/format.ts',
          side: 'new',
          startLine: 10,
          endLine: 11,
          body: 'Live agent comment: `digits` could be a const lookup.',
          authorType: 'agent',
          authorName: 'Claude Code',
          severity: 'nit',
        }),
      );
    },
  };
}

export const MOCK_REPO_PATH = REPO_PATH;
