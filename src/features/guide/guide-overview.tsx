import { cn } from '../../lib/cn';
import type { Guide } from '../../lib/types';
import { DiffStats } from '../../components/diff/diff-stats';
import { CheckIcon, ChevronRightIcon } from '../../components/ui/icon';
import { GuideDiagram } from './guide-diagram';
import { chapterViewed, phaseGroups, type ReadingChapter } from './guide-model';
import { AttentionTag, CriticalTag, Prose } from './guide-story';

/** What the change does: the summary, before and after, and the diagram. */
export function GuideIntro(props: { guide: Guide; className?: string }) {
  const { guide, className } = props;

  return (
    <div className={cn('@container/intro', className)}>
      <Prose content={guide.summary} className="max-w-[760px] text-[15px] leading-7" />
      {(guide.before || guide.after) && (
        <div className={cn('mt-6 grid gap-3', guide.before && guide.after && '@lg/intro:grid-cols-2')}>
          {guide.before && <BeforeAfter label="Before" text={guide.before} />}
          {guide.after && <BeforeAfter label="After" text={guide.after} after />}
        </div>
      )}
      {guide.diagram && <GuideDiagram guide={guide} />}
    </div>
  );
}

function BeforeAfter(props: { label: string; text: string; after?: boolean }) {
  const { label, text, after = false } = props;

  return (
    <div className={cn('rounded-lg border px-3.5 py-3', after ? 'border-added/30 bg-diff-add-bg/40' : 'border-border bg-bg-secondary')}>
      <div className={cn('text-[11px] font-semibold uppercase tracking-wide', after ? 'text-added' : 'text-text-muted')}>{label}</div>
      <Prose content={text} className="mt-1 text-[13px] leading-5" />
    </div>
  );
}

interface ChapterCardsProps {
  chapters: ReadingChapter[];
  reviewedFiles: Set<string>;
  onOpen: (key: string) => void;
}

/** The chapters in reading order, with the viewed ones ticked. */
export function ChapterCards(props: ChapterCardsProps) {
  const { chapters, reviewedFiles, onOpen } = props;
  const groups = phaseGroups(chapters);

  return (
    <>
      <div className="flex items-baseline gap-2">
        <h2 className="text-[15px] font-semibold text-text">Read it in {chapters.length} chapter{chapters.length === 1 ? '' : 's'}</h2>
        <span className="text-xs text-text-muted">the core change first, what to skim last</span>
      </div>
      <div className={cn('mt-3 flex flex-col', groups.some((group) => group.phase) ? 'gap-5' : 'gap-2')}>
        {groups.map((group) => (
          <div key={group.chapters[0].key}>
            {group.phase && <h3 className="mb-2 text-[11px] font-semibold uppercase tracking-wide text-text-muted">{group.phase}</h3>}
            <ol className="flex flex-col gap-2">
              {group.chapters.map((chapter) => {
                const index = chapters.indexOf(chapter);
                const viewed = chapterViewed(chapter, reviewedFiles);
                const complete = viewed === chapter.files.length;
                return (
                  <li key={chapter.key}>
                    <button
                      onClick={() => onOpen(chapter.key)}
                      className="group flex items-start gap-3 w-full px-3.5 py-3 rounded-lg border border-border bg-bg text-left hover:bg-bg-secondary hover:border-control-border transition-colors cursor-pointer"
                    >
                      <span className={cn('mt-0.5 flex items-center justify-center w-6 h-6 rounded-full shrink-0 font-mono text-[11px] tabular-nums', complete ? 'bg-added/15 text-added' : 'bg-fill text-text-secondary')}>
                        {complete ? <CheckIcon size={11} /> : chapter.extra ? '+' : index + 1}
                      </span>
                      <span className="flex-1 min-w-0">
                        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
                          <span className="min-w-0 text-[14px] font-medium text-text truncate">{chapter.title}</span>
                          <AttentionTag attention={chapter.attention} />
                          <CriticalTag chapter={chapter} />
                        </span>
                        <span className="mt-0.5 block text-[13px] leading-5 text-text-secondary line-clamp-2">{plainText(chapter.summary)}</span>
                      </span>
                      <span className="flex flex-col items-end gap-0.5 shrink-0 text-xs text-text-muted tabular-nums">
                        <DiffStats additions={chapter.additions} deletions={chapter.deletions} />
                        <span>{viewed > 0 && !complete ? `${viewed} of ${chapter.files.length}` : chapter.files.length} file{chapter.files.length === 1 ? '' : 's'}</span>
                      </span>
                      <ChevronRightIcon size="xs" className="mt-1.5 text-text-muted opacity-0 group-hover:opacity-100 shrink-0" />
                    </button>
                  </li>
                );
              })}
            </ol>
          </div>
        ))}
      </div>
    </>
  );
}

/** The summary as one line of text for a preview: markdown marks dropped. */
export function plainText(markdown: string): string {
  return markdown.replace(/`([^`]*)`/g, '$1').replace(/[*_~]+/g, '').replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/\s+/g, ' ').trim();
}
