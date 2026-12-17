import { useMemo, type ReactNode } from 'react';
import { DiffStats } from '../../components/diff/diff-stats';
import { buttonOutline, buttonPrimary, buttonSmall } from '../../components/ui/button-styles';
import { CheckIcon } from '../../components/ui/icon';
import { Panel } from '../../components/ui/panel';
import { ReviewMarks, ViewedMark } from '../../components/ui/review-marks';
import { Skeleton } from '../../components/ui/skeleton';
import { useFirstFew, useOpenReview, useReadReview, type ReviewReading } from '../../hooks/use-branch-reviews';
import { useReviewThreads } from '../../hooks/use-review-threads';
import type { ReviewGroup } from '../../lib/branch-reviews';
import { cn } from '../../lib/cn';
import { threadLocation } from '../../lib/comment-navigation';
import { getFilePath } from '../../lib/diff-utils';
import { GENERAL_FILE_PATH, type BranchReview } from '../../lib/types';
import { ChapterCards, GuideIntro, plainText } from '../guide/guide-overview';
import { GuideRefContext, type GuideRefs } from '../guide/guide-refs';
import { relative } from '../pr/pr-meta';
import { shortPath } from '../welcome/recent-repos';

const row = 'flex items-start gap-3 w-full px-3.5 py-2 text-left hover:bg-hover transition-colors cursor-pointer';

/** One column, then the summary beside the lists, then the lists beside each other. */
const layout = cn(
  'mt-6 grid gap-x-8 gap-y-5 items-start',
  '@5xl/review:grid-cols-[minmax(0,1fr)_minmax(0,1fr)] @5xl/review:grid-rows-[auto_1fr]',
  '@[112rem]/review:grid-cols-[minmax(0,760px)_minmax(0,1fr)_minmax(0,1fr)]',
);

/** Without a guide the files are all there is, so they get the width. */
const wideFiles = '@5xl/review:grid @5xl/review:grid-cols-2 @[112rem]/review:grid-cols-3';

/** What a review is about and what is left in it, to decide whether to open it. */
export function ReviewDetail(props: { group: ReviewGroup; title: string; reading: ReviewReading; onRead: () => void }) {
  const { group, title, reading, onRead } = props;
  const review = group.main;
  const { sessionId, guide, diff, diffPending, chapters, reviewedFiles, stale } = reading;
  const openReview = useOpenReview();
  const read = useReadReview();
  const { data: threads } = useReviewThreads(sessionId);
  const open = (threads ?? []).filter((thread) => thread.status === 'open');
  const files = diff?.files ?? [];
  const { shown: shownFiles, hidden: hiddenFiles, showAll: showAllFiles } = useFirstFew(files, guide ? 12 : 60);

  const refs = useMemo<GuideRefs>(() => ({
    open: (ref) => openReview(review, { view: 'files', file: ref.path }),
    has: (path) => !!diff?.files.some((file) => getFilePath(file) === path),
  }), [openReview, review, diff]);

  return (
    <article className="max-w-[2400px] px-8 pt-6 pb-12">
      <header className="flex flex-wrap items-start gap-x-6 gap-y-3">
        <div className="min-w-0 flex-1 basis-80">
          <h1 className="text-xl font-semibold text-text break-words">{title}</h1>
          <div className="mt-1 flex flex-wrap items-center gap-x-2 text-[13px] leading-6 text-text-secondary">
            <span title={review.folder ?? undefined}>{placeOf(review)}</span>
            {diff && (
              <>
                <span aria-hidden>·</span>
                <span>{files.length} file{files.length === 1 ? '' : 's'}</span>
                <DiffStats additions={diff.stats.totalAdditions} deletions={diff.stats.totalDeletions} />
              </>
            )}
            {(reading.done || reading.viewed > 0) && (
              <>
                <span aria-hidden>·</span>
                {reading.done ? <ViewedMark /> : <span>{reading.viewed} of {chapters.length} chapters viewed</span>}
              </>
            )}
            {group.updatedAt && (
              <>
                <span aria-hidden>·</span>
                <span>{relative(group.updatedAt)}</span>
              </>
            )}
            {stale && (
              <>
                <span aria-hidden>·</span>
                <span className="text-modified">Guide out of date</span>
              </>
            )}
          </div>
        </div>
        <div className="flex items-center gap-2 shrink-0">
          {review.folder ? (
            <button onClick={onRead} className={buttonPrimary} title={review.folder}>Open in {folderName(review.folder)}</button>
          ) : (
            <>
              {review.hasGuide && <button onClick={onRead} className={reading.done ? buttonOutline : buttonPrimary}>{reading.label}</button>}
              <button onClick={() => openReview(review, { view: 'files' })} className={review.hasGuide ? buttonOutline : buttonPrimary}>Open diff</button>
            </>
          )}
        </div>
      </header>

      <div className={layout}>
        {guide && (
          <div className="min-w-0 max-w-[760px] @5xl/review:row-span-2">
            <GuideRefContext.Provider value={refs}>
              <GuideIntro guide={guide} />
            </GuideRefContext.Provider>
          </div>
        )}

        {chapters.length > 0 && (
          <section className="min-w-0">
            <ChapterCards chapters={chapters} reviewedFiles={reviewedFiles} onOpen={(chapter) => read(review, reading, chapter)} />
          </section>
        )}

        <div className={cn('min-w-0 flex flex-col gap-5', guide ? '@5xl/review:col-start-2 @[112rem]/review:col-start-3' : 'col-span-full')}>
          {open.length > 0 && (
            <Panel title="Open comments" detail={open.length} className="mt-0">
              <Rows>
                {open.map((thread) => (
                  <button key={thread.id} onClick={() => openReview(review, { thread: thread.id })} className={cn(row, 'flex-col gap-0')}>
                    <span className="block w-full truncate text-[13px] leading-5 text-text">{plainText(thread.comments[0]?.body ?? '')}</span>
                    <span className="block w-full truncate text-xs leading-5 text-text-muted">
                      {thread.comments[0]?.author.name} · {thread.filePath === GENERAL_FILE_PATH ? 'General comment' : `${thread.filePath}, ${threadLocation(thread)}`}
                    </span>
                  </button>
                ))}
              </Rows>
            </Panel>
          )}

          {group.elsewhere.length > 0 && (
            <Panel title="Also reviewed in another folder" className="mt-0">
              <Rows>
                {group.elsewhere.map((other) => (
                  <div key={other.folder} className="flex items-center gap-3 px-3.5 py-2">
                    <span className="min-w-0 flex-1 truncate text-[13px] leading-5 text-text" title={other.folder ?? undefined}>{shortPath(other.folder ?? '')}</span>
                    <ReviewMarks guide={other.hasGuide} comments={other.openThreads} />
                    <button onClick={() => openReview(other)} className={cn(buttonSmall, 'border border-control-border bg-raised hover:bg-control-hover')}>Open folder</button>
                  </div>
                ))}
              </Rows>
            </Panel>
          )}

          <Panel title="Changed files" detail={diff ? files.length : undefined} className="mt-0">
            <Rows className={guide ? undefined : wideFiles}>
              {diffPending && <Skeleton className="m-3.5 h-3 w-1/2" />}
              {diff && files.length === 0 && <div className="px-3.5 py-2 text-[13px] text-text-muted">No changes</div>}
              {shownFiles.map((file) => {
                const path = getFilePath(file);
                return (
                  <button key={path} onClick={() => openReview(review, { view: 'files', file: path })} className={cn(row, 'items-center py-1.5')}>
                    <span className={cn('min-w-0 flex-1 truncate font-mono text-xs leading-5', reviewedFiles.has(path) ? 'text-text-muted' : 'text-text')} title={path}>{path}</span>
                    {reviewedFiles.has(path) && <CheckIcon size={11} className="shrink-0 text-added" />}
                    <DiffStats additions={file.additions} deletions={file.deletions} />
                  </button>
                );
              })}
              {hiddenFiles > 0 && (
                <button onClick={showAllFiles} className={cn(row, 'text-xs text-text-secondary hover:text-text')}>Show {hiddenFiles} more</button>
              )}
            </Rows>
          </Panel>
        </div>
      </div>
    </article>
  );
}

function Rows(props: { children: ReactNode; className?: string }) {
  const { children, className } = props;

  return <div className={cn('divide-y divide-border-muted', className)}>{children}</div>;
}

function folderName(path: string): string {
  return path.split('/').filter(Boolean).pop() ?? path;
}

function placeOf(review: BranchReview): string {
  if (review.checkedOut) {
    return 'This branch';
  }
  return review.folder ? `Checked out in ${shortPath(review.folder)}` : 'Not checked out';
}
