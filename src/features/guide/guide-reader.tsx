import { useEffect, useLayoutEffect, useMemo, useRef, type ReactNode } from 'react';
import { getFilePath } from '../../lib/diff-utils';
import type { Guide } from '../../lib/types';
import { useHighlighter } from '../../hooks/use-highlighter';
import { useThemeStore } from '../../hooks/use-theme';
import { FileBlock, type FileBlockProps } from '../../components/diff/file-block';
import type { SinceViewedInfo } from '../../components/diff/since-viewed';
import { GeneralComments } from '../../components/comments/general-comments';
import { buttonPrimary } from '../../components/ui/button-styles';
import { ChevronRightIcon } from '../../components/ui/icon';
import { chapterViewed, readingProgress, type ReadingChapter } from './guide-model';
import { ChapterCards, GuideIntro } from './guide-overview';
import { ChapterNav, ChapterStory, Eyebrow, stepNav } from './guide-story';
import { useUi } from '../../lib/ui-store';
import { GuideNoteCard, GuideNotesContext, notesByFile } from './guide-notes';
import { OVERVIEW_STEP, type GuideStep } from './use-guide';

type SharedFileProps = Omit<FileBlockProps, 'file' | 'collapsed' | 'reviewed' | 'sinceViewed' | 'highlightCode' | 'highlighted' | 'onHighlightEnd'>;

export interface GuideReaderProps extends SharedFileProps {
  guide: Guide;
  chapters: ReadingChapter[];
  step: GuideStep;
  onStep: (step: GuideStep) => void;
  collapsedFiles: Set<string>;
  reviewedFiles: Set<string>;
  sinceViewedFiles: Map<string, SinceViewedInfo>;
  scrollRef?: React.RefCallback<HTMLElement>;
  /** Scrolls to a file of the open chapter and opens it. */
  onFileClick: (path: string) => void;
}

/** The guide's pages: the overview, then one chapter at a time with its files. */
export function GuideReader(props: GuideReaderProps) {
  const { guide, chapters, step, onStep, scrollRef, reviewedFiles } = props;
  const scroller = useRef<HTMLElement | null>(null);
  const { index, chapter, go } = stepNav(chapters, step, onStep);

  // Before paint, so a file or comment revealed in the new page is scrolled to after this.
  useLayoutEffect(() => {
    scroller.current?.scrollTo({ top: 0 });
  }, [step]);

  const goRef = useRef(go);
  goRef.current = go;
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || (event.key !== '[' && event.key !== ']') || isTyping(event.target)) {
        return;
      }
      event.preventDefault();
      goRef.current(event.key === ']' ? 1 : -1);
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, []);

  return (
    <main
      ref={(node) => {
        scroller.current = node;
        scrollRef?.(node);
      }}
      className="flex-1 overflow-y-auto pb-16"
    >
      {chapter ? (
        <ChapterPage {...props} chapter={chapter} index={index} />
      ) : (
        <OverviewPage
          guide={guide}
          chapters={chapters}
          reviewedFiles={reviewedFiles}
          onStep={onStep}
          generalComments={props.commentsEnabled ? <GeneralComments threads={props.threads} commentActions={props.commentActions} /> : null}
        />
      )}
    </main>
  );
}

function isTyping(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  return !!element && (element.tagName === 'INPUT' || element.tagName === 'TEXTAREA' || element.tagName === 'SELECT' || element.isContentEditable);
}

interface OverviewPageProps {
  guide: Guide;
  chapters: ReadingChapter[];
  reviewedFiles: Set<string>;
  onStep: (step: GuideStep) => void;
  generalComments: ReactNode;
}

function OverviewPage(props: OverviewPageProps) {
  const { guide, chapters, reviewedFiles, onStep, generalComments } = props;
  const { next, label } = readingProgress(chapters, reviewedFiles);

  return (
    <article className="max-w-[760px] mx-auto px-8 pt-8">
      <Eyebrow>Overview</Eyebrow>
      <h1 className="mt-1 text-xl font-semibold text-text">What this change does</h1>
      <GuideIntro guide={guide} className="mt-3" />

      <section className="mt-8">
        <ChapterCards chapters={chapters} reviewedFiles={reviewedFiles} onOpen={onStep} />
        {next && (
          <div className="mt-4 flex items-center gap-3">
            <button onClick={() => onStep(next.key)} className={buttonPrimary}>
              {label}
              <ChevronRightIcon size="xs" />
            </button>
            <span className="text-xs text-text-muted">
              <Key>]</Key> next chapter · <Key>[</Key> previous
            </span>
          </div>
        )}
      </section>

      {generalComments && <section className="mt-10">{generalComments}</section>}
    </article>
  );
}

function Key(props: { children: ReactNode }) {
  const { children } = props;

  return <kbd className="inline-flex items-center justify-center min-w-4 h-4 px-1 rounded border border-border font-sans text-[10px] text-text-secondary">{children}</kbd>;
}

interface ChapterPageProps extends GuideReaderProps {
  chapter: ReadingChapter;
  index: number;
}

/** A chapter's files at full width. Its story is in the sidebar, or on top here while the sidebar is collapsed. */
function ChapterPage(props: ChapterPageProps) {
  const { chapter, chapters, index, onStep, onFileClick, collapsedFiles, reviewedFiles, sinceViewedFiles, onReviewedChange } = props;
  const theme = useThemeStore((state) => state.theme);
  const { tokenize, languageReady } = useHighlighter();
  const sidebarCollapsed = useUi((state) => state.sidebarCollapsed);
  const lineNotes = useMemo(() => notesByFile(chapter.notes.filter((note) => note.line !== undefined)), [chapter.notes]);
  const story = { chapter, chapters, index, reviewedFiles, onStep, onReviewedChange, onFileClick };

  return (
    <>
      {sidebarCollapsed && (
        <header className="max-w-[760px] mx-auto px-8 pt-8">
          <ChapterStory {...story} />
        </header>
      )}
      <GuideNotesContext.Provider value={lineNotes}>
        <div className="flex flex-col gap-4 px-5 pt-5">
          {chapter.files.map((file) => (
            <div key={getFilePath(file)} className="flex flex-col gap-1.5">
              {chapter.notes.filter((note) => note.path === getFilePath(file) && note.line === undefined).map((note, noteIndex) => (
                <GuideNoteCard key={noteIndex} note={note} />
              ))}
              <FileBlock
                file={file}
                viewMode={props.viewMode}
                onToggleCollapse={props.onToggleCollapse}
                onReviewedChange={onReviewedChange}
                baseRef={props.baseRef}
                canRevert={props.canRevert}
                onRevert={props.onRevert}
                threads={props.threads}
                commentsEnabled={props.commentsEnabled}
                commentActions={props.commentActions}
                onAddThread={props.onAddThread}
                pendingSelection={props.pendingSelection}
                onPendingSelectionChange={props.onPendingSelectionChange}
                hideWhitespace={props.hideWhitespace}
                collapsed={collapsedFiles.has(getFilePath(file))}
                reviewed={reviewedFiles.has(getFilePath(file))}
                sinceViewed={sinceViewedFiles.get(getFilePath(file)) ?? null}
                highlightCode={languageReady(getFilePath(file)) ? (code, state) => tokenize(code, getFilePath(file), theme, state) : undefined}
              />
            </div>
          ))}
        </div>
      </GuideNotesContext.Provider>
      {!sidebarCollapsed && <ChapterFooter {...story} />}
    </>
  );
}

/** Below the last file: the way on, so a reader who scrolled through does not have to look back up. */
function ChapterFooter(props: { chapter: ReadingChapter; chapters: ReadingChapter[]; index: number; reviewedFiles: Set<string>; onStep: (step: GuideStep) => void; onReviewedChange: (path: string, reviewed: boolean) => void }) {
  const { chapter, chapters, index, reviewedFiles, onStep, onReviewedChange } = props;
  const { go } = stepNav(chapters, chapter.key, onStep);
  const next = chapters[index + 1] ?? null;
  const complete = chapterViewed(chapter, reviewedFiles) === chapter.files.length;
  const markViewed = () => {
    for (const file of chapter.files) {
      if (!reviewedFiles.has(getFilePath(file))) {
        onReviewedChange(getFilePath(file), true);
      }
    }
    if (next) {
      go(1);
    }
  };

  return (
    <footer className="px-5 mt-6">
      <ChapterNav index={index} complete={complete} next={next} onPrev={() => go(-1)} onNext={() => go(1)} onDone={() => onStep(OVERVIEW_STEP)} onMarkViewed={markViewed} />
    </footer>
  );
}
