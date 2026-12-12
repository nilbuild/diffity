import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useSearchParams } from 'react-router';
import { keepPreviousData, useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { useVirtualizer } from '@tanstack/react-virtual';
import dayjs from 'dayjs';
import { type Commit, commitRef, fetchCommit, fetchHistory, fetchHistoryTips } from '../../lib/api';
import { buildCommitGraph } from '../../lib/commit-graph';
import { cn } from '../../lib/cn';
import { readViewMemory, writeViewMemory } from '../../lib/view-memory';
import { repoBase, useRepoNav } from '../../hooks/use-repo';
import { useInfo } from '../../hooks/use-info';
import { useGitStatus } from '../../hooks/use-repo-state';
import { useTheme } from '../../hooks/use-theme';
import { useCopy } from '../../hooks/use-copy';
import { useDebounced } from '../../hooks/use-debounced';
import { Breadcrumb, CurrentCrumb, TitleBar, Workspace } from '../../components/layout/title-bar';
import { OptionsMenu } from '../../components/layout/options-menu';
import { StatusBar } from '../../components/layout/status-bar';
import { CommentsButton } from '../comments/comments-button';
import { ClaudeStatus } from '../claude/claude-toolbar';
import { AuthorAvatar } from '../../components/layout/commit-list';
import { SegmentedToggle } from '../../components/ui/segmented-toggle';
import { inputField } from '../../components/ui/button-styles';
import { Skeleton } from '../../components/ui/skeleton';
import { hideStaticSplash } from '../../components/layout/skeleton';
import { ContextMenu, MenuItem, MenuSeparator } from '../../components/ui/popover';
import { CopyIcon, GitCommitIcon, GitCompareIcon, HistoryIcon, SearchIcon, XIcon } from '../../components/ui/icon';
import { Spinner } from '../../components/icons/spinner';
import { commitRuns, openRuns } from '../commit-picks/commit-picks';
import { GraphCell, graphLayout } from './graph-cell';
import { RefBadges } from './ref-badges';
import { HistoryPane, type PaneTarget } from './commit-details';

type Scope = 'head' | 'all';

const WORK = 'work';
const PAGE_SIZE = 100;
const ROW_HEIGHT = 30;
const DETAILS_KEY = 'diffity-history-details-height';
const MIN_PANE = 140;
const MAX_SEEK_PAGES = 20;

function isTyping(target: EventTarget | null) {
  const el = target as HTMLElement | null;
  if (!el) {
    return false;
  }
  return el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable;
}

function shortDate(date: string) {
  const day = dayjs(date);
  if (day.isSame(dayjs(), 'day')) {
    return day.format('HH:mm');
  }
  if (day.isSame(dayjs(), 'year')) {
    return day.format('MMM D');
  }
  return day.format('MMM D, YYYY');
}

function readDetailsHeight() {
  const stored = Number(localStorage.getItem(DETAILS_KEY));
  return Number.isFinite(stored) && stored >= MIN_PANE ? stored : 380;
}

function isHead(commit: Commit) {
  return commit.refs.some((ref) => ref.current || ref.kind === 'head');
}

function plural(count: number, word: string) {
  return `${count} ${word}${count === 1 ? '' : 's'}`;
}

function DetailsPlaceholder() {
  return (
    <div aria-busy className="px-5 py-4 space-y-3">
      <Skeleton className="h-3.5 w-1/3" />
      <Skeleton className="h-3 w-1/2" />
      <Skeleton className="h-3 w-2/5" />
    </div>
  );
}

interface RowMenu {
  commit: Commit;
  at: { x: number; y: number };
}

export function HistoryPage() {
  const nav = useRepoNav();
  const { data: info } = useInfo();
  const { data: status } = useGitStatus();
  const { theme, toggleTheme } = useTheme();
  const [params, setParams] = useSearchParams();
  const selected = params.get('commit');
  const path = params.get('path') ?? '';
  const scopeParam = params.get('scope');
  const scope: Scope = scopeParam === 'all' || scopeParam === 'head' ? scopeParam : readViewMemory<Scope>('history', 'scope', 'head');
  const [search, setSearch] = useState(() => params.get('q') ?? '');
  const term = useDebounced(search.trim(), 250);
  const [detailsHeight, setDetailsHeight] = useState(readDetailsHeight);
  const [menu, setMenu] = useState<RowMenu | null>(null);
  const [multi, setMulti] = useState<string[] | null>(null);
  const anchor = useRef<string | null>(null);
  const menuOpen = useRef(false);
  menuOpen.current = !!menu;
  const scrollRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const splitRef = useRef<HTMLDivElement>(null);
  const { copy } = useCopy();
  const branch = status?.branch ?? info?.branch ?? null;
  const uncommitted = status ? status.staged + status.unstaged + status.untracked : 0;

  const tips = useQuery({
    queryKey: ['commits', 'history-tips', scope],
    queryFn: () => fetchHistoryTips(scope === 'all'),
    placeholderData: keepPreviousData,
  });
  const query = useInfiniteQuery({
    queryKey: ['history', scope, term, path, tips.data ?? ''],
    enabled: tips.data !== undefined || tips.isError,
    queryFn: ({ pageParam }) => fetchHistory(scope === 'all', pageParam, PAGE_SIZE, term || undefined, path || undefined),
    initialPageParam: 0,
    getNextPageParam: (last, pages) => (last.hasMore ? pages.reduce((sum, page) => sum + page.commits.length, 0) : undefined),
    placeholderData: keepPreviousData,
  });
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = query;
  const commits = useMemo(() => {
    const seen = new Set<string>();
    return (query.data?.pages.flatMap((page) => page.commits) ?? []).filter((commit) => {
      if (seen.has(commit.hash)) {
        return false;
      }
      seen.add(commit.hash);
      return true;
    });
  }, [query.data]);
  const filtered = !!term || !!path;
  const showWork = uncommitted > 0 && !filtered && !query.isPending;
  const headHash = useMemo(() => {
    const marked = commits.find(isHead);
    if (marked) {
      return marked.hash;
    }
    return scope === 'head' ? commits[0]?.hash ?? null : null;
  }, [commits, scope]);
  const graph = useMemo(() => {
    if (filtered) {
      return null;
    }
    const input = showWork ? [{ hash: WORK, parents: headHash ? [headHash] : [] }, ...commits] : commits;
    return buildCommitGraph(input);
  }, [commits, filtered, showWork, headHash]);
  const onBranch = useMemo(() => {
    if (scope !== 'all' || filtered || !headHash) {
      return null;
    }
    const byHash = new Map(commits.map((commit) => [commit.hash, commit]));
    const reached = new Set<string>();
    const stack = [headHash];
    while (stack.length > 0) {
      const next = stack.pop() ?? '';
      if (reached.has(next)) {
        continue;
      }
      reached.add(next);
      stack.push(...(byHash.get(next)?.parents ?? []));
    }
    return reached;
  }, [commits, scope, filtered, headHash]);
  const widest = useRef({ key: '', width: 1 });
  const graphKey = `${scope}\n${term}\n${path}`;
  if (!query.isPlaceholderData && widest.current.key !== graphKey) {
    widest.current = { key: graphKey, width: 1 };
  }
  if (!query.isPlaceholderData) {
    widest.current.width = Math.max(widest.current.width, graph?.width ?? 1);
  }
  const layout = graphLayout(widest.current.width);
  const offset = showWork ? 1 : 0;
  const rowCount = commits.length + offset;
  const hashAt = useCallback((index: number) => (index < offset ? WORK : commits[index - offset]?.hash ?? null), [offset, commits]);
  const indexByHash = useMemo(() => new Map(commits.map((commit, index) => [commit.hash, index + offset])), [commits, offset]);
  const selectedIndex = selected === WORK ? (showWork ? 0 : -1) : selected ? indexByHash.get(selected) ?? -1 : -1;
  const loadedSelection = selected && selected !== WORK && selectedIndex !== -1 ? commits[selectedIndex - offset] : null;
  const cursor = useRef(selectedIndex);
  cursor.current = selectedIndex;
  const pageCount = query.data?.pages.length ?? 0;
  const seeking = !!selected && selected !== WORK && !loadedSelection && !filtered && !!hasNextPage && pageCount < MAX_SEEK_PAGES;
  const fallback = useQuery({
    queryKey: ['commits', 'one', selected],
    queryFn: () => fetchCommit(selected ?? ''),
    enabled: !!selected && selected !== WORK && !loadedSelection && !query.isPending && !seeking,
    staleTime: Infinity,
  });
  const current = loadedSelection ?? (selected !== WORK ? fallback.data ?? null : null);
  const searching = query.isFetching && query.isPlaceholderData;
  const multiSet = useMemo(() => new Set(multi ?? []), [multi]);
  const multiCommits = useMemo(() => (multi ? commits.filter((commit) => multiSet.has(commit.hash)) : []), [multi, multiSet, commits]);

  const target: PaneTarget | null = useMemo(() => {
    if (selected === WORK && showWork) {
      return { kind: 'work', files: uncommitted };
    }
    if (multiCommits.length > 1) {
      return { kind: 'range', commits: multiCommits };
    }
    return current ? { kind: 'commit', commit: current } : null;
  }, [selected, showWork, uncommitted, multiCommits, current]);

  const select = useCallback((hash: string) => {
    setParams((prev) => {
      const next = new URLSearchParams(prev);
      next.set('commit', hash);
      return next;
    }, { replace: true });
  }, [setParams]);

  const setScope = (value: Scope) => {
    writeViewMemory('history', 'scope', value === 'head' ? null : value);
    const offBranchSelection = value === 'head' && !!selected && selected !== WORK && !!onBranch && !onBranch.has(selected);
    setParams((prev) => {
      const next = new URLSearchParams(prev);
      next.set('scope', value);
      if (offBranchSelection) {
        next.delete('commit');
      }
      return next;
    }, { replace: true });
  };

  const clearPath = () => {
    setParams((prev) => {
      const next = new URLSearchParams(prev);
      next.delete('path');
      return next;
    }, { replace: true });
  };

  useEffect(() => {
    hideStaticSplash();
  }, []);

  useEffect(() => {
    setMulti(null);
  }, [graphKey]);

  useEffect(() => {
    if (!path) {
      return;
    }
    setSearch('');
  }, [path]);

  useEffect(() => {
    setParams((prev) => {
      if ((prev.get('q') ?? '') === term) {
        return prev;
      }
      const next = new URLSearchParams(prev);
      if (term) {
        next.set('q', term);
      } else {
        next.delete('q');
      }
      return next;
    }, { replace: true });
  }, [term, setParams]);

  useEffect(() => {
    if (!seeking || isFetchingNextPage) {
      return;
    }
    void fetchNextPage();
  }, [seeking, isFetchingNextPage, fetchNextPage]);

  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 16,
  });
  const items = virtualizer.getVirtualItems();
  const lastIndex = items.length > 0 ? items[items.length - 1].index : -1;

  useEffect(() => {
    if (lastIndex < rowCount - 30 || !hasNextPage || isFetchingNextPage) {
      return;
    }
    void fetchNextPage();
  }, [lastIndex, rowCount, hasNextPage, isFetchingNextPage, fetchNextPage]);

  const lostWork = selected === WORK && !showWork && !!status && !query.isPending;
  const settled = search.trim() === term && !query.isPlaceholderData;
  const lostCommit = !!selected && selected !== WORK && !loadedSelection && settled && ((fallback.isSuccess && fallback.data === null) || filtered);
  useEffect(() => {
    if ((selected && !lostWork && !lostCommit) || commits.length === 0) {
      return;
    }
    select(commits[0].hash);
  }, [selected, lostWork, lostCommit, commits, select]);

  const scrolledTo = useRef<string | null>(null);
  useEffect(() => {
    if (selectedIndex === -1 || scrolledTo.current === selected) {
      return;
    }
    scrolledTo.current = selected;
    virtualizer.scrollToIndex(selectedIndex, { align: 'auto' });
  }, [selectedIndex, selected, virtualizer]);

  const openCommit = useCallback((commit: Commit) => {
    nav.toDiff(commitRef(commit.hash));
  }, [nav]);

  const openCommits = useCallback((list: Commit[]) => {
    const refs = commitRuns(list).map((run) => run.ref);
    if (refs.length === 0) {
      return;
    }
    openRuns(nav.navigate, nav.repoPath, refs, refs[0]);
  }, [nav]);

  const openTarget = useCallback(() => {
    if (!target) {
      return;
    }
    if (target.kind === 'work') {
      nav.toDiff('work');
      return;
    }
    if (target.kind === 'range') {
      openCommits(target.commits);
      return;
    }
    openCommit(target.commit);
  }, [target, nav, openCommits, openCommit]);

  const openFile = useCallback((ref: string, filePath: string) => {
    nav.navigate(`${repoBase(nav.repoPath)}/diff?ref=${encodeURIComponent(ref)}&file=${encodeURIComponent(filePath)}`);
  }, [nav]);

  const compareFrom = useCallback((commit: Commit) => {
    nav.toDiff(`${commit.hash}..HEAD`);
  }, [nav]);

  const showPath = useCallback((filePath: string) => {
    setParams((prev) => {
      const next = new URLSearchParams(prev);
      next.set('path', filePath);
      return next;
    });
  }, [setParams]);

  const selectRange = useCallback((from: string, to: number) => {
    const start = indexByHash.get(from);
    if (start === undefined) {
      return false;
    }
    const low = Math.max(offset, Math.min(start, to));
    const high = Math.max(start, to);
    const span = commits.slice(low - offset, high - offset + 1).map((commit) => commit.hash);
    setMulti(span.length > 1 ? span : null);
    return true;
  }, [indexByHash, offset, commits]);

  const clickRow = (index: number, event: React.MouseEvent) => {
    const hash = hashAt(index);
    if (!hash) {
      return;
    }
    if (hash !== WORK && (event.metaKey || event.ctrlKey)) {
      const base = multi ?? (selected && selected !== WORK ? [selected] : []);
      const next = base.includes(hash) ? base.filter((item) => item !== hash) : [...base, hash];
      if (next.length === 0) {
        return;
      }
      setMulti(next.length > 1 ? next : null);
      anchor.current = hash;
      select(next.includes(hash) ? hash : next[next.length - 1]);
      return;
    }
    const from = anchor.current ?? selected;
    if (hash !== WORK && event.shiftKey && from && from !== WORK && selectRange(from, index)) {
      select(hash);
      return;
    }
    setMulti(null);
    anchor.current = hash;
    select(hash);
  };

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'f') {
        event.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
        return;
      }
      if (event.metaKey || event.ctrlKey || event.altKey || menuOpen.current || document.querySelector('dialog[open]')) {
        return;
      }
      const inSearch = event.target === searchRef.current;
      if (isTyping(event.target) && !inSearch) {
        return;
      }
      if (event.key === '/' && !inSearch) {
        event.preventDefault();
        searchRef.current?.focus();
        return;
      }
      const down = event.key === 'ArrowDown' || (!inSearch && event.key === 'j');
      const up = event.key === 'ArrowUp' || (!inSearch && event.key === 'k');
      if (down || up) {
        if (rowCount === 0) {
          return;
        }
        event.preventDefault();
        const from = cursor.current === -1 ? (down ? -1 : rowCount) : cursor.current;
        const next = Math.min(rowCount - 1, Math.max(0, from + (down ? 1 : -1)));
        const hash = hashAt(next);
        if (!hash) {
          return;
        }
        cursor.current = next;
        scrolledTo.current = null;
        const rangeFrom = anchor.current ?? selected;
        const extend = event.shiftKey && hash !== WORK && !!rangeFrom && rangeFrom !== WORK;
        if (!extend || !selectRange(rangeFrom ?? '', next)) {
          setMulti(null);
          anchor.current = hash;
        }
        select(hash);
        return;
      }
      if (event.key === 'Enter' && inSearch) {
        event.preventDefault();
        searchRef.current?.blur();
        return;
      }
      const control = (event.target as HTMLElement | null)?.closest?.('button, a, [role=menuitem], [role=separator]');
      if (event.key === 'Enter' && target && !control) {
        event.preventDefault();
        openTarget();
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, [rowCount, hashAt, target, selected, select, selectRange, openTarget]);

  const startResize = (event: React.PointerEvent) => {
    event.preventDefault();
    const container = splitRef.current;
    if (!container) {
      return;
    }
    const bottom = container.getBoundingClientRect().bottom;
    const max = container.clientHeight - MIN_PANE;
    let latest = detailsHeight;
    const move = (moveEvent: PointerEvent) => {
      latest = Math.round(Math.min(max, Math.max(MIN_PANE, bottom - moveEvent.clientY)));
      setDetailsHeight(latest);
    };
    const up = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      document.body.style.cursor = '';
      localStorage.setItem(DETAILS_KEY, String(latest));
    };
    document.body.style.cursor = 'row-resize';
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };

  const rowClass = (active: boolean, extra?: string | false) => cn(
    'grid grid-cols-[auto_minmax(0,1fr)_auto_auto_auto] @[720px]/history:grid-cols-[auto_minmax(0,1fr)_auto_minmax(0,160px)_auto_auto] items-center gap-3 h-full pr-4 cursor-default select-none',
    active ? 'bg-accent/12' : 'hover:bg-hover',
    graph ? 'pl-1.5' : 'pl-4',
    extra,
  );

  const renderWorkRow = () => {
    const row = graph?.rows[0];
    const active = selected === WORK;
    return (
      <div
        role="option"
        aria-selected={active}
        onClick={(event) => clickRow(0, event)}
        onDoubleClick={() => nav.toDiff('work')}
        onContextMenu={(event) => event.preventDefault()}
        title="Changes in your working tree that are not committed yet"
        className={rowClass(active)}
      >
        {row
          ? <GraphCell row={row} layout={layout} height={ROW_HEIGHT} head={false} work />
          : <span aria-hidden className="w-1.5 h-1.5 rounded-full border border-text-muted" />}
        <span className="flex items-baseline gap-2 min-w-0">
          <span className="truncate text-[13px] font-medium text-text">Uncommitted changes</span>
          <span className="shrink-0 text-xs text-text-muted">{plural(uncommitted, 'file')}</span>
        </span>
        <span />
        <span className="hidden @[720px]/history:block" />
        <span />
        <span className="w-[84px]" />
      </div>
    );
  };

  const renderRow = (index: number) => {
    if (index < offset) {
      return renderWorkRow();
    }
    const commit = commits[index - offset];
    const row = graph?.rows[index];
    const active = multi ? multiSet.has(commit.hash) : commit.hash === selected;
    const offBranch = !!onBranch && !onBranch.has(commit.hash);
    return (
      <div
        role="option"
        aria-selected={active}
        onClick={(event) => clickRow(index, event)}
        onDoubleClick={(event) => {
          if (event.metaKey || event.ctrlKey || event.shiftKey) {
            return;
          }
          openCommit(commit);
        }}
        onContextMenu={(event) => {
          event.preventDefault();
          if (!multiSet.has(commit.hash)) {
            setMulti(null);
            anchor.current = commit.hash;
            select(commit.hash);
          }
          setMenu({ commit, at: { x: event.clientX, y: event.clientY } });
        }}
        title={`${commit.message}\n${commit.author} · ${dayjs(commit.date).format('YYYY-MM-DD HH:mm')}${offBranch ? `\nNot on ${branch ?? 'the checked-out commit'}` : ''}`}
        className={rowClass(active, menu?.commit.hash === commit.hash && !active && 'bg-hover')}
      >
        {row
          ? <GraphCell row={row} layout={layout} height={ROW_HEIGHT} head={isHead(commit)} />
          : <span aria-hidden className="w-1.5 h-1.5 rounded-full bg-text-muted/60" />}
        <span className={cn('truncate text-[13px]', commit.parents.length > 1 || offBranch ? 'text-text-muted' : 'text-text')}>{commit.message}</span>
        <span className={cn('flex justify-end min-w-0 max-w-[280px]', offBranch && 'opacity-70')}>
          <RefBadges refs={commit.refs} max={2} />
        </span>
        <span className="hidden @[720px]/history:flex items-center gap-1.5 min-w-0 text-xs text-text-secondary">
          <AuthorAvatar name={commit.author} email={commit.authorEmail} />
          <span className="truncate">{commit.author}</span>
        </span>
        <code className="font-mono text-[11px] text-text-muted">{commit.shortHash}</code>
        <span className="w-[84px] text-right text-xs text-text-muted tabular-nums whitespace-nowrap">{shortDate(commit.date)}</span>
      </div>
    );
  };

  const renderList = () => {
    if (query.isPending) {
      return (
        <div aria-busy className="pt-1">
          {Array.from({ length: 12 }, (_, index) => (
            <div key={index} className="flex items-center gap-3 h-[30px] px-4">
              <Skeleton className="w-2.5 h-2.5 rounded-full" />
              <Skeleton className="h-3" style={{ width: `${[52, 38, 60, 44, 56, 34, 48, 40, 58, 36, 50, 42][index]}%` }} />
            </div>
          ))}
        </div>
      );
    }
    if (query.isError) {
      return (
        <div className="px-4 py-4 text-[13px] text-deleted flex items-center gap-3">
          Could not load the history.
          <button onClick={() => void query.refetch()} className="text-text underline decoration-text-muted/50 underline-offset-2 cursor-pointer">Try again</button>
        </div>
      );
    }
    if (rowCount === 0) {
      const empty = term ? `No commits match “${term}”` : path ? `No commits change ${path}` : 'No commits yet';
      return <p className="px-4 py-6 text-[13px] text-text-secondary">{empty}</p>;
    }
    return (
      <div role="listbox" aria-label="Commits" aria-multiselectable className="relative w-full" style={{ height: virtualizer.getTotalSize() }}>
        {items.map((item) => (
          <div key={item.key} className="absolute left-0 top-0 w-full" style={{ height: ROW_HEIGHT, transform: `translateY(${item.start}px)` }}>
            {renderRow(item.index)}
          </div>
        ))}
      </div>
    );
  };

  const menuCommits = menu && multiSet.has(menu.commit.hash) && multiCommits.length > 1 ? multiCommits : null;

  return (
    <div className="flex flex-col h-screen bg-frame text-text">
      <TitleBar sidebarToggle={false}>
        <div data-tauri-drag-region className="flex items-center gap-2.5 min-w-0 shrink">
          <Breadcrumb name={info?.name}>
            <CurrentCrumb>History</CurrentCrumb>
          </Breadcrumb>
        </div>
        <div data-tauri-drag-region className="flex-1 min-w-2 self-stretch" />
        <div className="flex items-center gap-2 shrink-0">
          <ClaudeStatus />
          <CommentsButton />
          <OptionsMenu theme={theme} onToggleTheme={toggleTheme} showAgentHistory />
        </div>
      </TitleBar>
      <Workspace>
        <div className="flex items-center gap-3 h-11 shrink-0 px-4 border-b border-border-muted">
          <SegmentedToggle
            value={scope}
            onChange={setScope}
            labelClassName="text-xs"
            options={[
              { value: 'head', label: branch ?? 'Detached HEAD', title: 'Commits reachable from what you have checked out' },
              { value: 'all', label: 'All branches', title: 'Every local branch, remote branch and tag' },
            ]}
          />
          {path && (
            <span className="inline-flex items-center gap-1.5 min-w-0 h-7 pl-2.5 pr-1 rounded-md border border-border bg-fill text-xs text-text-secondary">
              <HistoryIcon className="w-3 h-3 shrink-0" />
              <span className="shrink-0">Changes to</span>
              <span className="truncate font-mono text-[11px] text-text" dir="rtl" title={path}><bdi>{path}</bdi></span>
              <button
                onClick={clearPath}
                className="inline-flex items-center justify-center w-5 h-5 shrink-0 rounded text-text-muted hover:text-text hover:bg-hover cursor-pointer"
                title="Show every commit"
                aria-label="Show every commit"
              >
                <XIcon size="xs" />
              </button>
            </span>
          )}
          <div className="relative w-[260px] shrink-0 ml-auto">
            <SearchIcon size="sm" className="absolute left-2.5 top-1/2 -translate-y-1/2 text-text-muted pointer-events-none" />
            <input
              ref={searchRef}
              autoComplete="off"
              autoCorrect="off"
              spellCheck={false}
              type="text"
              value={search}
              onChange={(event) => setSearch(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Escape') {
                  if (search) {
                    setSearch('');
                    return;
                  }
                  event.currentTarget.blur();
                }
              }}
              placeholder="Search message, author or hash"
              className={cn(inputField, 'h-7 pl-8 pr-8 text-xs')}
            />
            {searching && <Spinner className="absolute right-2.5 top-1/2 -translate-y-1/2 w-3 h-3" />}
            {!searching && search && (
              <button
                className="absolute right-1.5 top-1/2 -translate-y-1/2 w-5 h-5 inline-flex items-center justify-center rounded text-text-muted hover:text-text hover:bg-hover cursor-pointer"
                onClick={() => setSearch('')}
                title="Clear search"
                aria-label="Clear search"
              >
                <XIcon size="xs" />
              </button>
            )}
          </div>
        </div>
        <div ref={splitRef} className="flex flex-col flex-1 min-h-0">
          <div ref={scrollRef} className="@container/history flex-1 min-h-0 overflow-y-auto">
            {renderList()}
            {isFetchingNextPage && (
              <div className="flex items-center justify-center gap-2 h-9 text-xs text-text-secondary">
                <Spinner className="w-3 h-3" />
                Loading more commits…
              </div>
            )}
          </div>
          {(query.isPending || rowCount > 0) && (
            <>
              <div
                role="separator"
                aria-orientation="horizontal"
                aria-label="Resize commit details"
                onPointerDown={startResize}
                className="relative h-px shrink-0 bg-border-muted cursor-row-resize before:absolute before:inset-x-0 before:-top-1 before:-bottom-1 before:content-[''] hover:bg-accent/60 transition-colors"
              />
              <div className="shrink-0 min-h-0 bg-bg" style={{ height: detailsHeight, maxHeight: `calc(100% - ${MIN_PANE}px)` }}>
                {target ? (
                  <HistoryPane
                    target={target}
                    onSelect={(hash) => {
                      scrolledTo.current = null;
                      setMulti(null);
                      anchor.current = hash;
                      if (filtered && !indexByHash.has(hash)) {
                        setSearch('');
                        setParams((prev) => {
                          const next = new URLSearchParams(prev);
                          next.delete('path');
                          next.delete('q');
                          next.set('commit', hash);
                          return next;
                        }, { replace: true });
                        return;
                      }
                      select(hash);
                    }}
                    onOpen={openTarget}
                    onOpenFile={openFile}
                    onCompareFrom={compareFrom}
                    onShowPath={showPath}
                    onSearchAuthor={setSearch}
                  />
                ) : <DetailsPlaceholder />}
              </div>
            </>
          )}
        </div>
      </Workspace>
      <StatusBar />
      <ContextMenu position={menu?.at ?? null} onClose={() => setMenu(null)}>
        {menu && (
          <>
            {menuCommits && (
              <>
                <MenuItem icon={<GitCommitIcon size="sm" />} label={`View changes in ${plural(menuCommits.length, 'commit')}`} onSelect={() => {
                  setMenu(null);
                  openCommits(menuCommits);
                }} />
                <MenuSeparator />
              </>
            )}
            <MenuItem icon={<GitCommitIcon size="sm" />} label="View commit" onSelect={() => {
              setMenu(null);
              openCommit(menu.commit);
            }} />
            <MenuItem icon={<GitCompareIcon size="sm" />} label="View changes since this commit" onSelect={() => {
              setMenu(null);
              compareFrom(menu.commit);
            }} />
            <MenuSeparator />
            <MenuItem icon={<SearchIcon size="sm" />} label={`Show commits by ${menu.commit.author}`} onSelect={() => {
              setMenu(null);
              setSearch(menu.commit.author);
            }} />
            <MenuSeparator />
            <MenuItem icon={<CopyIcon size="sm" />} label="Copy hash" onSelect={() => {
              setMenu(null);
              copy(menu.commit.hash);
            }} />
            <MenuItem icon={<CopyIcon size="sm" />} label="Copy message" onSelect={() => {
              setMenu(null);
              copy(menu.commit.message);
            }} />
          </>
        )}
      </ContextMenu>
    </div>
  );
}
