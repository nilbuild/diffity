import { useMemo, useRef, useState, useCallback, useImperativeHandle, useEffect, useLayoutEffect, type ReactNode } from 'react';
import { useVirtualizer, type VirtualItem } from '@tanstack/react-virtual';
import { useViewStateSlot } from '../../lib/view-state';
import type { ParsedDiff } from '@/lib/diff-parser';
import { FileBlock } from './file-block';
import type { SinceViewedInfo } from './since-viewed';
import { ConfirmDialog } from '../ui/confirm-dialog';
import { buttonGhost } from '../ui/button-styles';
import { cn } from '../../lib/cn';
import { deferReason, getRowCount, sliceRowCount } from '../../lib/diff-utils';
import { loadAllHeldBackFiles, useLargeDiff } from '../../lib/large-diff';
import { DiffContextHeader } from '../layout/diff-context-bar';
import { RunTabs } from '../../features/commit-picks/run-tabs';
import { GeneralComments } from '../comments/general-comments';
import { OtherViewThreads, OutsideThreads, threadsOutside } from '../comments/outside-threads';
import { useHighlighter, type CodeHighlighter } from '../../hooks/use-highlighter';
import { type ViewMode, getFilePath } from '../../lib/diff-utils';
import type { DiffFile } from '@/lib/diff-parser';
import type { CommentThread, LineSelection } from '../comments/types';
import type { CommentActions } from '../../hooks/use-comment-actions';
import { codeLineHeight } from '../../lib/typography';

function flashThreadElement(element: Element) {
  element.dispatchEvent(new CustomEvent('diffity:focus-thread', { bubbles: false }));
  element.classList.remove('flash-thread');
  void (element as HTMLElement).offsetWidth;
  element.classList.add('flash-thread');
}

export interface DiffViewHandle {
  scrollToFile: (path: string) => void;
  /** Brings a file's card into the virtualised list (no flash); a no-op when it is already mounted. */
  revealFile: (path: string) => void;
  scrollToThread: (threadId: string, filePath: string) => void;
  /** Moves to the next (1) or previous (-1) hunk, crossing into the neighbouring file when this one has no more. */
  scrollToHunk: (direction: 1 | -1) => void;
}

/** Where a hunk lands: just under the sticky file header. */
const HUNK_SCROLL_OFFSET = 40;

const VIRTUALIZER_OVERSCAN = 3;
const FILE_HEADER_HEIGHT = 56;
const EMPTY_CONTENT_HEIGHT = 100;
const HUNK_HEADER_HEIGHT = 32;
const FILE_BLOCK_PADDING = 16;
const LIST_TOP_PADDING = 16;
const HELD_BACK_HEIGHT = FILE_HEADER_HEIGHT + 56;

interface DiffViewProps {
  diff: ParsedDiff;
  viewMode: ViewMode;
  theme: 'light' | 'dark';
  collapsedFiles: Set<string>;
  onToggleCollapse: (path: string) => void;
  reviewedFiles: Set<string>;
  onReviewedChange: (path: string, reviewed: boolean) => void;
  /** Files that changed after being marked viewed. */
  sinceViewedFiles?: Map<string, SinceViewedInfo>;
  onActiveFileChange?: (path: string) => void;
  scrollRef?: React.RefCallback<HTMLElement>;
  handle?: React.Ref<DiffViewHandle>;
  baseRef?: string;
  canRevert?: boolean;
  onRevert?: () => void;
  threads: CommentThread[];
  /** Threads left in the other mode of a branch view (`twin`) that can't be placed in this one. */
  otherViewThreads?: CommentThread[];
  twin?: string | null;
  commentsEnabled: boolean;
  commentActions: CommentActions;
  onAddThread: CommentActions['addThread'];
  pendingSelection: LineSelection | null;
  onPendingSelectionChange: (selection: LineSelection | null) => void;
  /** Restored before the first paint so coming back to a view does not jump. */
  initialScrollTop?: number;
  onScrollTopChange?: (top: number) => void;
  hideWhitespace?: boolean;
  /** Where the measured file heights are kept, so the restored scroll offset lands on the same line. */
  memoryKey?: string;
  /** Shown after the last file, inside the scrolling area. */
  footer?: ReactNode;
}

function estimateFileHeight(file: DiffFile, collapsed: boolean, heldBack: boolean, split: boolean): number {
  if (collapsed) {
    return FILE_HEADER_HEIGHT;
  }
  if (heldBack) {
    return HELD_BACK_HEIGHT;
  }
  if (file.isBinary || file.hunks.length === 0) {
    return EMPTY_CONTENT_HEIGHT;
  }
  const rows = split && !file.patchOmitted ? file.hunks.reduce((sum, hunk) => sum + sliceRowCount(hunk.lines, true), 0) : getRowCount(file);
  return FILE_HEADER_HEIGHT + rows * codeLineHeight() + file.hunks.length * HUNK_HEADER_HEIGHT + FILE_BLOCK_PADDING;
}

function LargeDiffNotice(props: { files: DiffFile[] }) {
  const { files } = props;
  const [confirming, setConfirming] = useState(false);
  const rows = files.reduce((sum, file) => sum + getRowCount(file), 0);

  return (
    <div className="flex items-center gap-2 h-9 px-3 rounded-lg border border-border bg-bg-secondary text-[13px] text-text-secondary">
      <span className="w-1.5 h-1.5 rounded-full bg-modified shrink-0" aria-hidden />
      <span className="min-w-0 flex-1 truncate">
        Large diff: {files.length} file{files.length === 1 ? ' is' : 's are'} collapsed (lock, generated, minified or very large)
      </span>
      <button onClick={() => setConfirming(true)} className={cn(buttonGhost, 'h-6 px-2 text-xs text-text')}>
        Expand all
      </button>
      {confirming && (
        <ConfirmDialog
          title={`Load ${files.length} collapsed file${files.length === 1 ? '' : 's'}?`}
          message={`That renders about ${rows.toLocaleString()} more changed lines. Diffity may get slow while they load.`}
          confirmLabel="Load all"
          onConfirm={() => {
            setConfirming(false);
            loadAllHeldBackFiles();
          }}
          onCancel={() => setConfirming(false)}
        />
      )}
    </div>
  );
}

export function DiffView(props: DiffViewProps) {
  const {
    diff, viewMode, theme, collapsedFiles, onToggleCollapse,
    reviewedFiles, onReviewedChange, sinceViewedFiles, onActiveFileChange, scrollRef,
    handle, baseRef, canRevert, onRevert,
    threads, otherViewThreads, twin, commentsEnabled, commentActions, onAddThread,
    pendingSelection, onPendingSelectionChange, initialScrollTop = 0, onScrollTopChange, hideWhitespace = false,
    memoryKey = 'diff', footer,
  } = props;
  const measurements = useViewStateSlot<VirtualItem[]>(`${memoryKey}:measurements`);
  const [initialMeasurements] = useState(() => measurements.read([]));
  const { tokenize, languageReady } = useHighlighter();
  const scrollElementRef = useRef<HTMLElement>(null);

  const outsideThreads = useMemo(() => {
    return threadsOutside(threads, new Set(diff.files.map((file) => getFilePath(file))));
  }, [diff.files, threads]);

  const highlighters = useMemo(() => {
    const map = new Map<string, CodeHighlighter>();
    for (const file of diff.files) {
      const filePath = getFilePath(file);
      if (!languageReady(filePath)) {
        continue;
      }
      map.set(filePath, (code, state) => tokenize(code, filePath, theme, state));
    }
    return map;
  }, [diff, tokenize, theme, languageReady]);

  const heldBackPaths = useMemo(() => {
    const threadPaths = new Set(threads.map((thread) => thread.filePath));
    const paths = new Set<string>();
    for (const file of diff.files) {
      const path = getFilePath(file);
      if (deferReason(file) && !threadPaths.has(path)) {
        paths.add(path);
      }
    }
    return paths;
  }, [diff.files, threads]);
  const loadedAll = useLargeDiff((state) => state.all);
  const loadedPaths = useLargeDiff((state) => state.loaded);
  const stillHeldBack = useMemo(
    () => (loadedAll ? [] : diff.files.filter((file) => heldBackPaths.has(getFilePath(file)) && !loadedPaths.has(getFilePath(file)))),
    [diff.files, heldBackPaths, loadedAll, loadedPaths],
  );

  const headerRef = useRef<HTMLDivElement>(null);
  const [scrollMargin, setScrollMargin] = useState(0);
  useLayoutEffect(() => {
    const header = headerRef.current;
    if (!header) {
      return;
    }
    const update = () => setScrollMargin(header.offsetHeight + LIST_TOP_PADDING);
    update();
    const observer = new ResizeObserver(update);
    observer.observe(header);
    return () => observer.disconnect();
  }, []);

  const virtualizer = useVirtualizer({
    initialOffset: initialScrollTop,
    initialMeasurementsCache: initialMeasurements,
    getItemKey: (index) => getFilePath(diff.files[index]),
    scrollMargin,
    count: diff.files.length,
    getScrollElement: () => scrollElementRef.current,
    estimateSize: (index) => {
      const path = getFilePath(diff.files[index]);
      return estimateFileHeight(diff.files[index], collapsedFiles.has(path), heldBackPaths.has(path) && !loadedAll && !loadedPaths.has(path), viewMode === 'split');
    },
    overscan: VIRTUALIZER_OVERSCAN,
  });

  const virtualizerRef = useRef(virtualizer);
  virtualizerRef.current = virtualizer;
  useEffect(() => () => measurements.write(virtualizerRef.current.takeSnapshot()), [measurements]);

  const scrollTargetRef = useRef<string | null>(null);
  const [highlightedFile, setHighlightedFile] = useState<string | null>(null);
  const handleHighlightEnd = useCallback((path: string) => {
    setHighlightedFile((current) => (current === path ? null : current));
  }, []);

  const [pendingThreadScroll, setPendingThreadScroll] = useState<string | null>(null);

  const settleScrollToElement = useCallback((selector: string, align: ScrollLogicalPosition, onFound?: (el: Element) => void) => {
    let disposed = false;
    const scrollEl = scrollElementRef.current;

    const doScroll = () => {
      const element = document.querySelector(selector);
      if (!element) {
        return false;
      }
      requestAnimationFrame(() => {
        if (!disposed) {
          element.scrollIntoView({ behavior: 'instant', block: align });
          onFound?.(element);
        }
      });
      return true;
    };

    if (doScroll()) {
      return () => { disposed = true; };
    }

    let observer: MutationObserver | null = null;
    if (scrollEl) {
      observer = new MutationObserver(() => {
        if (doScroll()) {
          observer?.disconnect();
        }
      });
    }

    observer?.observe(scrollEl!, { childList: true, subtree: true });

    const retryTimers = [50, 150, 300, 500].map((delay) =>
      setTimeout(() => {
        if (!disposed && doScroll()) {
          observer?.disconnect();
        }
      }, delay)
    );

    const timeout = setTimeout(() => {
      disposed = true;
      observer?.disconnect();
    }, 2000);

    return () => {
      disposed = true;
      observer?.disconnect();
      clearTimeout(timeout);
      for (const timer of retryTimers) {
        clearTimeout(timer);
      }
    };
  }, []);

  useImperativeHandle(handle, () => ({
    scrollToHunk: (direction: 1 | -1) => {
      const container = scrollElementRef.current;
      if (!container) {
        return;
      }
      const top = container.getBoundingClientRect().top + HUNK_SCROLL_OFFSET;
      const hunks = Array.from(container.querySelectorAll<HTMLElement>('[data-hunk]'));
      const offsets = hunks.map((hunk) => hunk.getBoundingClientRect().top - top);
      const index = direction > 0
        ? offsets.findIndex((offset) => offset > 2)
        : offsets.findLastIndex((offset) => offset < -2);
      if (index >= 0) {
        container.scrollTop += offsets[index];
        return;
      }
      const edge = direction > 0 ? hunks[hunks.length - 1] : hunks[0];
      const path = edge?.closest<HTMLElement>('[id^="file-"]')?.id.slice('file-'.length);
      const current = path ? diff.files.findIndex((f) => getFilePath(f) === decodeURIComponent(path)) : -1;
      const next = diff.files[current + direction];
      if (next) {
        scrollTargetRef.current = getFilePath(next);
        virtualizer.scrollToIndex(current + direction, { align: 'start' });
        settleScrollToElement(`#file-${CSS.escape(encodeURIComponent(getFilePath(next)))}`, 'start');
      }
    },
    scrollToFile: (path: string) => {
      const index = diff.files.findIndex((f) => getFilePath(f) === path);
      if (index >= 0) {
        scrollTargetRef.current = path;
        setHighlightedFile(path);
        virtualizer.scrollToIndex(index, { align: 'start' });
        settleScrollToElement(`#file-${CSS.escape(encodeURIComponent(path))}`, 'start');
      }
    },
    revealFile: (path: string) => {
      if (document.getElementById(`file-${encodeURIComponent(path)}`)) {
        return;
      }
      const index = diff.files.findIndex((f) => getFilePath(f) === path);
      if (index >= 0) {
        scrollTargetRef.current = path;
        virtualizer.scrollToIndex(index, { align: 'start' });
      }
    },
    scrollToThread: (threadId: string, filePath: string) => {
      const element = document.querySelector(`[data-thread-id="${threadId}"]`);
      if (element) {
        requestAnimationFrame(() => {
          element.scrollIntoView({ behavior: 'instant', block: 'center' });
          flashThreadElement(element);
        });
        return;
      }

      const index = diff.files.findIndex((f) => getFilePath(f) === filePath);
      if (index >= 0) {
        scrollTargetRef.current = filePath;
        virtualizer.scrollToIndex(index, { align: 'start' });
      }
      setPendingThreadScroll(threadId);
    },
  }), [diff.files, virtualizer, settleScrollToElement]);

  useEffect(() => {
    if (!pendingThreadScroll) {
      return;
    }

    const threadId = pendingThreadScroll;

    return settleScrollToElement(
      `[data-thread-id="${threadId}"]`,
      'center',
      (element) => {
        setPendingThreadScroll(null);
        flashThreadElement(element);
      },
    );
  }, [pendingThreadScroll, settleScrollToElement]);

  /** The file card filling most of the viewport: what you're reading, whatever crossed the top last. */
  const getCurrentFile = useCallback((): string | null => {
    const visibleItems = virtualizer.getVirtualItems();
    const scrollEl = scrollElementRef.current;
    if (visibleItems.length === 0 || !scrollEl) {
      return null;
    }
    const top = scrollEl.scrollTop;
    const bottom = top + scrollEl.clientHeight;
    let best: VirtualItem | null = null;
    let bestShown = 0;
    for (const item of visibleItems) {
      const shown = Math.min(item.end - FILE_BLOCK_PADDING, bottom) - Math.max(item.start, top);
      if (shown > bestShown + 1) {
        best = item;
        bestShown = shown;
      }
    }
    return getFilePath(diff.files[(best ?? visibleItems[0]).index]);
  }, [virtualizer, diff.files]);

  const handleScroll = useCallback(() => {
    if (scrollElementRef.current) {
      onScrollTopChange?.(scrollElementRef.current.scrollTop);
    }
    // A file scrolled to on purpose (tree click, J/K, a comment) stays current until you scroll yourself.
    if (!onActiveFileChange || scrollTargetRef.current) {
      return;
    }
    const current = getCurrentFile();
    if (current) {
      onActiveFileChange(current);
    }
  }, [getCurrentFile, onActiveFileChange, onScrollTopChange]);

  useEffect(() => {
    const el = scrollElementRef.current;
    if (!el) {
      return;
    }
    const release = () => {
      scrollTargetRef.current = null;
    };
    const onKey = (event: KeyboardEvent) => {
      if (['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '].includes(event.key)) {
        release();
      }
    };
    el.addEventListener('wheel', release, { passive: true });
    el.addEventListener('touchmove', release, { passive: true });
    el.addEventListener('pointerdown', release);
    window.addEventListener('keydown', onKey);
    return () => {
      el.removeEventListener('wheel', release);
      el.removeEventListener('touchmove', release);
      el.removeEventListener('pointerdown', release);
      window.removeEventListener('keydown', onKey);
    };
  }, []);

  const collapsedBefore = useRef(collapsedFiles);
  useLayoutEffect(() => {
    const before = collapsedBefore.current;
    collapsedBefore.current = collapsedFiles;
    if (before === collapsedFiles) {
      return;
    }
    const top = virtualizer.scrollOffset ?? 0;
    const spanning = virtualizer.getVirtualItems().find((entry) => {
      const path = getFilePath(diff.files[entry.index]);
      return entry.start < top && entry.end > top && collapsedFiles.has(path) && !before.has(path);
    });
    if (!spanning) {
      return;
    }
    virtualizer.scrollToIndex(spanning.index, { align: 'start' });
  }, [collapsedFiles]);

  // Unified ⇄ split, expanding or collapsing files and resizing move the cards without a scroll event.
  const totalSize = virtualizer.getTotalSize();
  useEffect(() => {
    const frame = requestAnimationFrame(handleScroll);
    return () => cancelAnimationFrame(frame);
  }, [viewMode, totalSize, handleScroll]);

  const items = virtualizer.getVirtualItems();
  const scrollRestored = useRef(initialScrollTop <= 0);
  useLayoutEffect(() => {
    const el = scrollElementRef.current;
    if (scrollRestored.current || !el || items.length === 0) {
      return;
    }
    scrollRestored.current = true;
    if (Math.abs(el.scrollTop - initialScrollTop) >= 1) {
      el.scrollTop = initialScrollTop;
    }
  });
  const [paddingTop, paddingBottom] = items.length > 0
    ? [
        items[0].start - scrollMargin,
        virtualizer.getTotalSize() - (items[items.length - 1].end - scrollMargin),
      ]
    : [0, 0];

  return (
    <main
      ref={(node) => {
        scrollElementRef.current = node;
        if (scrollRef) {
          scrollRef(node);
        }
      }}
      onScroll={handleScroll}
      className="flex-1 overflow-y-auto pb-12"
    >
      <div ref={headerRef} className="flex flex-col gap-4 px-5 pt-4 empty:hidden">
        {baseRef && <RunTabs diffRef={baseRef} />}
        {baseRef && <DiffContextHeader diffRef={baseRef} />}
        {stillHeldBack.length > 0 && <LargeDiffNotice files={stillHeldBack} />}
      {commentsEnabled && (
        <>
          <GeneralComments
            threads={threads}
            commentActions={commentActions}
          />
          <OutsideThreads threads={outsideThreads} className="py-1" />
          {twin && otherViewThreads && <OtherViewThreads threads={otherViewThreads} twin={twin} className="py-1" />}
        </>
      )}
      </div>
      <div className="pt-4">
      <div style={{ paddingTop, paddingBottom }}>
        {items.map((virtualItem) => {
          const file = diff.files[virtualItem.index];
          const filePath = getFilePath(file);
          return (
            <div
              key={filePath}
              data-index={virtualItem.index}
              ref={virtualizer.measureElement}
              className="px-5 pb-4"
            >
              <FileBlock
                highlighted={highlightedFile === filePath}
                onHighlightEnd={handleHighlightEnd}
                hideWhitespace={hideWhitespace}
                file={file}
                viewMode={viewMode}
                collapsed={collapsedFiles.has(filePath)}
                onToggleCollapse={onToggleCollapse}
                reviewed={reviewedFiles.has(filePath)}
                onReviewedChange={onReviewedChange}
                sinceViewed={sinceViewedFiles?.get(filePath) ?? null}
                highlightCode={highlighters.get(filePath)}
                baseRef={baseRef}
                canRevert={canRevert}
                onRevert={onRevert}
                threads={threads}
                commentsEnabled={commentsEnabled}
                commentActions={commentActions}
                onAddThread={onAddThread}
                pendingSelection={pendingSelection}
                onPendingSelectionChange={onPendingSelectionChange}
              />
            </div>
          );
        })}
      </div>
      {footer && <div className="px-5">{footer}</div>}
      </div>
    </main>
  );
}
