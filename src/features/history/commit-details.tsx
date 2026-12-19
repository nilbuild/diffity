import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import dayjs from 'dayjs';
import type { DiffFile } from '@/lib/diff-parser';
import { type Commit, commitRef, fetchCommitDetails, fetchDiff, fetchRefsContaining } from '../../lib/api';
import type { DiffFileSummary } from '../../lib/types';
import { getFilePath } from '../../lib/diff-utils';
import { orderLikeSidebar } from '../../lib/file-tree';
import { modKey } from '../../lib/platform';
import { cn } from '../../lib/cn';
import { FileTree } from '../../components/tree/file-tree';
import { FileBlock } from '../../components/diff/file-block';
import { AuthorAvatar } from '../../components/layout/commit-list';
import { Skeleton } from '../../components/ui/skeleton';
import { buttonGhost, buttonOutline, buttonPrimary } from '../../components/ui/button-styles';
import { ChangesIcon, CheckIcon, ChevronLeftIcon, CopyIcon, GitCommitIcon, GitCompareIcon, HistoryIcon } from '../../components/ui/icon';
import { useCopy } from '../../hooks/use-copy';
import { useDebounced } from '../../hooks/use-debounced';
import { useHighlighter } from '../../hooks/use-highlighter';
import { useThemeStore } from '../../hooks/use-theme';
import { useCommentActions } from '../../hooks/use-comment-actions';
import { useRepoNav } from '../../hooks/use-repo';
import { useGitHubRemote } from '../../hooks/use-repo-state';
import { openPullRequestIn } from '../pr/pr-checkout';
import { commitRuns } from '../commit-picks/commit-picks';
import { RefBadges } from './ref-badges';
import { prWords } from '../../lib/repo-forge';

export type PaneTarget =
  | { kind: 'commit'; commit: Commit }
  | { kind: 'range'; commits: Commit[] }
  | { kind: 'work'; files: number };

const EMPTY_SET = new Set<string>();
const EMPTY_COUNTS = new Map<string, number>();
const NO_THREADS: never[] = [];
const PR_PATTERN = /(#\d+)\b/g;
const FILES_WIDTH_KEY = 'diffity-history-files-width';
const MIN_FILES = 180;
const MIN_INFO = 320;

function readFilesWidth() {
  const stored = Number(localStorage.getItem(FILES_WIDTH_KEY));
  return Number.isFinite(stored) && stored >= MIN_FILES ? stored : 300;
}

function toDiffFile(file: DiffFileSummary): DiffFile {
  return {
    oldPath: file.oldPath ?? file.path,
    newPath: file.path,
    status: file.status === 'untracked' ? 'added' : file.status,
    hunks: [],
    additions: file.additions,
    deletions: file.deletions,
    isBinary: file.binary,
  };
}

function diffOptions(ref: string) {
  return {
    queryKey: ref === 'work' ? ['commits', 'diff', ref] : ['commit-static', 'diff', ref],
    queryFn: () => fetchDiff(false, ref),
    staleTime: ref === 'work' ? 0 : Infinity,
  };
}

function isTyping(target: EventTarget | null) {
  const el = target as HTMLElement | null;
  if (!el) {
    return false;
  }
  return el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable;
}

function plural(count: number, word: string) {
  return `${count} ${word}${count === 1 ? '' : 's'}`;
}

function shortDate(date: string) {
  const day = dayjs(date);
  return day.isSame(dayjs(), 'year') ? day.format('MMM D, HH:mm') : day.format('MMM D, YYYY');
}

function targetKey(target: PaneTarget) {
  if (target.kind === 'commit') {
    return target.commit.hash;
  }
  if (target.kind === 'range') {
    return target.commits.map((commit) => commit.hash).join(',');
  }
  return 'work';
}

function MetaRow(props: { label: string; children: ReactNode }) {
  const { label, children } = props;

  return (
    <>
      <dt className="text-text-muted">{label}</dt>
      <dd className="min-w-0 flex items-center gap-1.5 flex-wrap text-text">{children}</dd>
    </>
  );
}

function FilesSkeleton() {
  return (
    <div className="px-3 py-2 space-y-2.5" aria-busy>
      {[46, 62, 38, 54].map((width) => <Skeleton key={width} className="h-3" style={{ width: `${width}%` }} />)}
    </div>
  );
}

function Linked(props: { text: string }) {
  const { text } = props;
  const nav = useRepoNav();
  const { hasRemote } = useGitHubRemote();
  if (!hasRemote) {
    return <>{text}</>;
  }
  const parts = text.split(PR_PATTERN);

  return (
    <>
      {parts.map((part, index) => {
        if (index % 2 === 0) {
          return part;
        }
        return (
          <button
            key={index}
            onClick={() => void openPullRequestIn(nav.repoPath, part, nav)}
            className="text-accent hover:underline cursor-pointer"
            title={`Open ${prWords().pr} ${part} in Diffity`}
          >
            {part}
          </button>
        );
      })}
    </>
  );
}

function ContainedIn(props: { hash: string }) {
  const { hash } = props;
  const [asked, setAsked] = useState<string | null>(null);
  const query = useQuery({
    queryKey: ['commit-static', 'containing', hash],
    queryFn: () => fetchRefsContaining(hash),
    staleTime: 60_000,
    enabled: asked === hash,
  });
  if (asked !== hash && !query.data) {
    return (
      <button onClick={() => setAsked(hash)} className="text-text-secondary hover:text-text underline decoration-text-muted/50 underline-offset-2 cursor-pointer">
        Show branches and tags
      </button>
    );
  }
  if (query.isPending) {
    return <Skeleton className="h-3 w-40" />;
  }
  if (query.isError) {
    return <span className="text-text-muted">Could not tell</span>;
  }
  if (query.data.length === 0) {
    return <span className="text-text-muted">No branch or tag</span>;
  }
  return <RefBadges refs={query.data} max={6} className="flex-wrap" />;
}

interface FilesPreviewProps {
  diffRef: string;
  paths: string[];
  onBack: () => void;
  onOpenFile: (path: string) => void;
  onShowPath: (path: string) => void;
}

function FilesPreview(props: FilesPreviewProps) {
  const { diffRef, paths, onBack, onOpenFile, onShowPath } = props;
  const query = useQuery(diffOptions(diffRef));
  const theme = useThemeStore((state) => state.theme);
  const { tokenize, languageReady } = useHighlighter();
  const commentActions = useCommentActions(null, false, diffRef);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());
  const files = useMemo(() => {
    if (!query.data) {
      return [];
    }
    const byPath = new Map(query.data.files.map((file) => [getFilePath(file), file]));
    return paths.flatMap((path) => byPath.get(path) ?? []);
  }, [query.data, paths]);

  const toggleCollapse = useCallback((path: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(path)) {
        next.delete(path);
        return next;
      }
      next.add(path);
      return next;
    });
  }, []);

  const renderBody = () => {
    if (query.isPending) {
      return (
        <div aria-busy className="p-3 space-y-2.5">
          <Skeleton className="h-9 w-full" />
          {[72, 58, 64, 40].map((width) => <Skeleton key={width} className="h-3" style={{ width: `${width}%` }} />)}
        </div>
      );
    }
    if (query.isError) {
      return (
        <div className="px-4 py-3 text-[13px] text-deleted flex items-center gap-3">
          Could not load the changes.
          <button onClick={() => void query.refetch()} className="text-text underline decoration-text-muted/50 underline-offset-2 cursor-pointer">Try again</button>
        </div>
      );
    }
    return (
      <div className="flex flex-col gap-3 p-3">
        {files.map((file) => {
          const path = getFilePath(file);
          return (
            <FileBlock
              key={path}
              file={file}
              viewMode="unified"
              collapsed={collapsed.has(path)}
              onToggleCollapse={toggleCollapse}
              reviewed={false}
              reviewable={false}
              onReviewedChange={() => {}}
              baseRef={diffRef}
              canRevert={false}
              threads={NO_THREADS}
              commentsEnabled={false}
              commentActions={commentActions}
              onAddThread={commentActions.addThread}
              pendingSelection={null}
              onPendingSelectionChange={() => {}}
              highlightCode={languageReady(path) ? (code, state) => tokenize(code, path, theme, state) : undefined}
            />
          );
        })}
      </div>
    );
  };

  return (
    <div className="flex flex-col h-full min-h-0">
      <header className="flex items-center gap-2 h-9 shrink-0 pl-2 pr-3 border-b border-border-muted text-xs">
        <button onClick={onBack} className={cn(buttonGhost, 'h-6 px-1.5 gap-1 text-xs shrink-0')} title="Back to the details (Esc)">
          <ChevronLeftIcon size="sm" />
          Details
        </button>
        <span className="min-w-0 truncate text-text-muted" dir="rtl"><bdi>{paths.length === 1 ? paths[0] : plural(paths.length, 'file')}</bdi></span>
        <div className="ml-auto flex items-center gap-1 shrink-0">
          {paths.length === 1 && (
            <button onClick={() => onShowPath(paths[0])} className={cn(buttonGhost, 'h-6 px-2 gap-1 text-xs')} title="List only the commits that changed this file">
              <HistoryIcon className="w-3 h-3" />
              File history
            </button>
          )}
          <button onClick={() => onOpenFile(paths[0])} className={cn(buttonGhost, 'h-6 px-2 text-xs')} title={paths.length === 1 ? 'Open the full diff at this file' : 'Open the full diff at the first of these files'}>
            Open in diff view
          </button>
        </div>
      </header>
      <div className="flex-1 min-h-0 overflow-y-auto">{renderBody()}</div>
    </div>
  );
}

interface CommitInfoProps {
  commit: Commit;
  body: string;
  pending: boolean;
  committer: { name: string; date: string } | null;
  onSelect: (hash: string) => void;
  onOpen: () => void;
  onCompareFrom: () => void;
  onSearchAuthor: (author: string) => void;
}

function CommitInfo(props: CommitInfoProps) {
  const { commit, body, pending, committer, onSelect, onOpen, onCompareFrom, onSearchAuthor } = props;
  const { copied, copy } = useCopy();

  return (
    <section className="h-full min-h-0 overflow-y-auto px-5 py-3.5" aria-label="Commit details">
      <div className="flex items-start gap-3">
        <h2 className="flex-1 min-w-0 text-[15px] font-semibold text-text leading-snug break-words select-text"><Linked text={commit.message} /></h2>
        <div className="flex items-center gap-1.5 shrink-0">
          <button onClick={onCompareFrom} className={buttonOutline} title="Everything that changed after this commit, up to HEAD">
            <GitCompareIcon size="sm" />
            Changes since
          </button>
          <button onClick={onOpen} className={buttonPrimary} title="Open this commit's diff (Enter)">
            <GitCommitIcon size="sm" />
            View commit
          </button>
        </div>
      </div>
      {pending && <Skeleton className="mt-3 h-3 w-2/3" />}
      {body && <p className="mt-3 text-[13px] leading-relaxed text-text-secondary whitespace-pre-wrap break-words select-text"><Linked text={body} /></p>}
      <dl className="mt-4 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-5 gap-y-2 text-[13px]">
        <MetaRow label="Author">
          <AuthorAvatar name={commit.author} email={commit.authorEmail} />
          <button onClick={() => onSearchAuthor(commit.author)} className="truncate hover:underline cursor-pointer" title={`Show commits by ${commit.author}`}>{commit.author}</button>
          {commit.authorEmail && <span className="truncate text-text-muted select-text">{commit.authorEmail}</span>}
        </MetaRow>
        <MetaRow label="Date">
          <span>{dayjs(commit.date).format('MMM D, YYYY HH:mm')}</span>
          <span className="text-text-muted">{commit.relativeDate}</span>
        </MetaRow>
        {committer && (
          <MetaRow label="Committer">
            <span className="truncate">{committer.name}</span>
            <span className="text-text-muted">{dayjs(committer.date).fromNow()}</span>
          </MetaRow>
        )}
        <MetaRow label="Commit">
          <code className="font-mono text-xs text-text select-text break-all">{commit.hash}</code>
          <button
            onClick={() => copy(commit.hash)}
            className="inline-flex items-center justify-center w-5 h-5 rounded text-text-muted hover:text-text hover:bg-hover cursor-pointer"
            title="Copy full commit hash"
            aria-label="Copy full commit hash"
          >
            {copied ? <CheckIcon className="w-3 h-3 text-added" /> : <CopyIcon className="w-3 h-3" />}
          </button>
        </MetaRow>
        {commit.parents.length > 0 && (
          <MetaRow label={commit.parents.length > 1 ? 'Parents' : 'Parent'}>
            {commit.parents.map((parent) => (
              <button
                key={parent}
                onClick={() => onSelect(parent)}
                className="font-mono text-xs text-accent hover:underline cursor-pointer"
                title="Select this commit"
              >
                {parent.slice(0, 7)}
              </button>
            ))}
          </MetaRow>
        )}
        <MetaRow label="Contained in">
          <ContainedIn hash={commit.hash} />
        </MetaRow>
      </dl>
    </section>
  );
}

function RangeInfo(props: { commits: Commit[]; runs: number; onSelect: (hash: string) => void; onOpen: () => void }) {
  const { commits, runs, onSelect, onOpen } = props;
  const authors = new Set(commits.map((commit) => commit.author));
  const totals = commits.reduce((sum, commit) => ({ additions: sum.additions + commit.additions, deletions: sum.deletions + commit.deletions }), { additions: 0, deletions: 0 });

  return (
    <section className="h-full min-h-0 overflow-y-auto px-5 py-3.5" aria-label="Selected commits">
      <div className="flex items-start gap-3">
        <div className="flex-1 min-w-0">
          <h2 className="text-[15px] font-semibold text-text leading-snug">{plural(commits.length, 'commit')} selected</h2>
          <p className="mt-0.5 text-xs text-text-muted">
            {plural(authors.size, 'author')}
            {' · '}
            <span className="font-mono tabular-nums"><span className="text-diff-added">+{totals.additions}</span> <span className="text-diff-deleted">−{totals.deletions}</span></span>
          </p>
        </div>
        <button onClick={onOpen} className={cn(buttonPrimary, 'shrink-0')} title={runs > 1 ? 'Each unbroken run of commits opens as its own tab (Enter)' : 'Open the combined changes (Enter)'}>
          <ChangesIcon size="sm" />
          {runs > 1 ? `View changes in ${runs} groups` : 'View changes'}
        </button>
      </div>
      {runs > 1 && (
        <p className="mt-3 text-[13px] text-text-secondary">
          Some of these commits sit on a different line of history than the others (a merged branch, for example), so their changes can’t be shown as one diff. View changes opens each unbroken line as its own tab.
        </p>
      )}
      <ul className="mt-3 -mx-2">
        {commits.map((commit) => (
          <li key={commit.hash}>
            <button
              onClick={() => onSelect(commit.hash)}
              className="grid grid-cols-[56px_minmax(0,1fr)_auto] items-center gap-3 w-full h-7 px-2 rounded-md text-left hover:bg-hover cursor-pointer"
              title="Select only this commit"
            >
              <code className="font-mono text-[11px] text-text-muted">{commit.shortHash}</code>
              <span className="truncate text-[13px] text-text">{commit.message}</span>
              <span className="text-xs text-text-muted whitespace-nowrap">{commit.author} · {shortDate(commit.date)}</span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

function WorkInfo(props: { files: number; onOpen: () => void }) {
  const { files, onOpen } = props;

  return (
    <section className="h-full min-h-0 overflow-y-auto px-5 py-3.5" aria-label="Uncommitted changes">
      <div className="flex items-start gap-3">
        <div className="flex-1 min-w-0">
          <h2 className="text-[15px] font-semibold text-text leading-snug">Uncommitted changes</h2>
          <p className="mt-0.5 text-xs text-text-muted">{plural(files, 'file')} changed in your working tree, staged or not</p>
        </div>
        <button onClick={onOpen} className={cn(buttonPrimary, 'shrink-0')} title="Open the uncommitted changes (Enter)">
          <ChangesIcon size="sm" />
          Review changes
        </button>
      </div>
    </section>
  );
}

interface HistoryPaneProps {
  target: PaneTarget;
  onSelect: (hash: string) => void;
  onOpen: () => void;
  onOpenFile: (ref: string, path: string) => void;
  onCompareFrom: (commit: Commit) => void;
  onShowPath: (path: string) => void;
  onSearchAuthor: (author: string) => void;
}

export function HistoryPane(props: HistoryPaneProps) {
  const { target, onSelect, onOpen, onOpenFile, onCompareFrom, onShowPath, onSearchAuthor } = props;
  const key = targetKey(target);
  const settledKey = useDebounced(key, 120);
  const ready = settledKey === key;
  const runs = useMemo(() => (target.kind === 'range' ? commitRuns(target.commits) : []), [target]);
  const diffRef = target.kind === 'commit' ? commitRef(target.commit.hash) : target.kind === 'work' ? 'work' : runs.length === 1 ? runs[0].ref : null;
  const detailsQuery = useQuery({
    queryKey: ['commit-static', 'details', target.kind === 'commit' ? target.commit.hash : ''],
    queryFn: () => fetchCommitDetails(target.kind === 'commit' ? target.commit.hash : ''),
    staleTime: Infinity,
    enabled: ready && target.kind === 'commit',
  });
  const diffQuery = useQuery({ ...diffOptions(diffRef ?? ''), enabled: ready && target.kind !== 'commit' && !!diffRef });
  const details = ready && target.kind === 'commit' ? detailsQuery.data : undefined;
  const files = useMemo(() => {
    if (!ready) {
      return null;
    }
    if (target.kind === 'commit') {
      return details ? details.files.map(toDiffFile) : null;
    }
    return diffQuery.data ? diffQuery.data.files : null;
  }, [ready, target.kind, details, diffQuery.data]);
  const failed = target.kind === 'commit' ? detailsQuery.isError : diffQuery.isError;
  const ordered = useMemo(() => (files ? orderLikeSidebar(files, false).map(getFilePath) : []), [files]);
  const [chosen, setChosen] = useState<{ paths: string[]; anchor: string | null }>({ paths: [], anchor: null });
  const [filesWidth, setFilesWidth] = useState(readFilesWidth);
  const splitRef = useRef<HTMLDivElement>(null);
  const selectedPaths = useMemo(() => {
    if (!files) {
      return chosen.paths;
    }
    const set = new Set(chosen.paths);
    return ordered.filter((path) => set.has(path));
  }, [files, chosen.paths, ordered]);

  useEffect(() => {
    if (!files || chosen.paths.length === 0 || selectedPaths.length > 0) {
      return;
    }
    setChosen({ paths: [], anchor: null });
  }, [files, chosen.paths.length, selectedPaths.length]);
  const selectedSet = useMemo(() => new Set(selectedPaths), [selectedPaths]);
  const totals = useMemo(() => (files ?? []).reduce((sum, file) => ({ additions: sum.additions + file.additions, deletions: sum.deletions + file.deletions }), { additions: 0, deletions: 0 }), [files]);
  const hiddenFiles = details?.hiddenFiles ?? 0;

  const startResize = (event: React.PointerEvent) => {
    event.preventDefault();
    const container = splitRef.current;
    if (!container) {
      return;
    }
    const left = container.getBoundingClientRect().left;
    const max = container.clientWidth - MIN_INFO;
    let latest = filesWidth;
    const move = (moveEvent: PointerEvent) => {
      latest = Math.round(Math.max(MIN_FILES, Math.min(max, moveEvent.clientX - left)));
      setFilesWidth(latest);
    };
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      document.body.style.cursor = '';
      localStorage.setItem(FILES_WIDTH_KEY, String(latest));
    };
    document.body.style.cursor = 'col-resize';
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  const nudgeWidth = (event: React.KeyboardEvent) => {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    const max = (splitRef.current?.clientWidth ?? Infinity) - MIN_INFO;
    const next = Math.round(Math.max(MIN_FILES, Math.min(max, filesWidth + (event.key === 'ArrowRight' ? 24 : -24))));
    setFilesWidth(next);
    localStorage.setItem(FILES_WIDTH_KEY, String(next));
  };

  const clearChosen = useCallback(() => {
    setChosen({ paths: [], anchor: null });
  }, []);

  const clickFile = (path: string, event?: React.MouseEvent) => {
    if (event && (event.metaKey || event.ctrlKey)) {
      const base = selectedPaths;
      const next = base.includes(path) ? base.filter((item) => item !== path) : [...base, path];
      setChosen({ paths: next, anchor: path });
      return;
    }
    if (event?.shiftKey && chosen.anchor) {
      const from = ordered.indexOf(chosen.anchor);
      const to = ordered.indexOf(path);
      if (from !== -1 && to !== -1) {
        const span = ordered.slice(Math.min(from, to), Math.max(from, to) + 1);
        setChosen({ paths: Array.from(new Set([...selectedPaths, ...span])), anchor: chosen.anchor });
        return;
      }
    }
    setChosen({ paths: [path], anchor: path });
  };

  useEffect(() => {
    if (selectedPaths.length === 0) {
      return;
    }
    const handler = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || isTyping(event.target) || document.querySelector('dialog[open]')) {
        return;
      }
      clearChosen();
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [selectedPaths.length, clearChosen]);

  const renderFiles = () => {
    if (target.kind === 'range' && runs.length > 1) {
      return <p className="px-3.5 py-1 text-[13px] text-text-secondary">These commits aren’t one unbroken line of history, so there is no combined file list.</p>;
    }
    if (failed) {
      return (
        <div className="px-3 py-3 text-[13px] text-deleted flex items-center gap-3">
          Could not load files.
          <button onClick={() => void (target.kind === 'commit' ? detailsQuery.refetch() : diffQuery.refetch())} className="text-text underline decoration-text-muted/50 underline-offset-2 cursor-pointer">Try again</button>
        </div>
      );
    }
    if (!files) {
      return <FilesSkeleton />;
    }
    if (files.length === 0) {
      return <p className="px-3.5 py-1 text-[13px] text-text-secondary">{hiddenFiles > 0 ? 'Every changed file is hidden from diffs' : 'No file changes'}</p>;
    }
    return (
      <FileTree
        files={files}
        search=""
        activeFile={null}
        selectedFiles={selectedSet}
        reviewedFiles={EMPTY_SET}
        commentCountsByFile={EMPTY_COUNTS}
        commentedFilesOnly={false}
        stateKey={`history:${key}:files`}
        onFileClick={clickFile}
        onFileDoubleClick={(path) => onOpenFile(diffRef ?? 'work', path)}
        menuRef={diffRef ?? undefined}
      />
    );
  };

  const renderInfo = () => {
    if (target.kind === 'work') {
      return <WorkInfo files={target.files} onOpen={onOpen} />;
    }
    if (target.kind === 'range') {
      return <RangeInfo commits={target.commits} runs={runs.length} onSelect={onSelect} onOpen={onOpen} />;
    }
    const commit = target.commit;
    return (
      <CommitInfo
        commit={commit}
        body={details ? details.body.split('\n').slice(1).join('\n').trim() : ''}
        pending={!details && !detailsQuery.isError}
        committer={details && details.committer !== commit.author ? { name: details.committer, date: details.committerDate } : null}
        onSelect={onSelect}
        onOpen={onOpen}
        onCompareFrom={() => onCompareFrom(commit)}
        onSearchAuthor={onSearchAuthor}
      />
    );
  };

  return (
    <div ref={splitRef} className="flex h-full min-h-0">
      <section className="flex flex-col min-h-0 shrink-0" style={{ width: filesWidth, maxWidth: `calc(100% - ${MIN_INFO}px)` }} aria-label="Changed files">
        <header className="flex items-center gap-2 h-9 shrink-0 px-3.5 text-xs text-text-muted">
          <span className="font-medium text-text-secondary">Changed files</span>
          {files && <span className="tabular-nums">{files.length}</span>}
          {files && (
            <span className="ml-auto inline-flex gap-1.5 font-mono text-[11px] tabular-nums">
              {totals.additions > 0 && <span className="text-diff-added">+{totals.additions}</span>}
              {totals.deletions > 0 && <span className="text-diff-deleted">−{totals.deletions}</span>}
            </span>
          )}
        </header>
        {renderFiles()}
        {files && files.length > 0 && (
          <p className="shrink-0 px-3.5 py-2 border-t border-border-muted text-[11px] text-text-muted truncate">
            Click to preview · {modKey}click to add · Double-click to open
          </p>
        )}
        {hiddenFiles > 0 && files && files.length > 0 && (
          <p className="shrink-0 px-3.5 py-2 border-t border-border-muted text-xs text-text-muted">
            {hiddenFiles === 1 ? '1 more file is' : `${hiddenFiles} more files are`} hidden from diffs
          </p>
        )}
      </section>
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize changed files"
        aria-valuenow={filesWidth}
        tabIndex={0}
        onPointerDown={startResize}
        onKeyDown={nudgeWidth}
        onDoubleClick={() => {
          setFilesWidth(300);
          localStorage.removeItem(FILES_WIDTH_KEY);
        }}
        title="Drag to resize · Double-click to reset"
        className="relative w-px shrink-0 bg-border-muted cursor-col-resize outline-none before:absolute before:inset-y-0 before:-left-1 before:-right-1 before:content-[''] hover:bg-accent/60 focus-visible:bg-accent transition-colors"
      />
      <div className="flex-1 min-h-0 min-w-0">
        {selectedPaths.length > 0 && diffRef
          ? <FilesPreview diffRef={diffRef} paths={selectedPaths} onBack={clearChosen} onOpenFile={(path) => onOpenFile(diffRef, path)} onShowPath={onShowPath} />
          : renderInfo()}
      </div>
    </div>
  );
}
