import { BookIcon, CheckIcon, CommentIcon } from './icon';

interface ReviewMarksProps {
  guide: boolean;
  comments: number;
  /** How far the guide has been read, where that is known. */
  reading?: { viewed: number; chapters: unknown[]; done: boolean };
}

/** What a review holds: a guide and how much of it is viewed, open comments. */
export function ReviewMarks(props: ReviewMarksProps) {
  const { guide, comments, reading } = props;
  const partly = !!reading && reading.viewed > 0;

  return (
    <span className="inline-flex shrink-0 items-center gap-2.5 text-xs text-text-secondary tabular-nums">
      {reading?.done && <ViewedMark />}
      {guide && !reading?.done && (
        <span className="inline-flex items-center gap-1" title={partly ? `${reading.viewed} of ${reading.chapters.length} chapters viewed` : undefined}>
          <BookIcon size="xs" />
          {partly ? `${reading.viewed} of ${reading.chapters.length}` : 'Guide'}
        </span>
      )}
      {comments > 0 && (
        <span className="inline-flex items-center gap-1" title={`${comments} open comment${comments === 1 ? '' : 's'}`}>
          <CommentIcon size="xs" />
          {comments}
        </span>
      )}
    </span>
  );
}

/** Every changed file is marked as viewed. */
export function ViewedMark() {
  return (
    <span className="inline-flex items-center gap-1 text-added" title="Every changed file is viewed">
      <CheckIcon size="xs" />
      Viewed
    </span>
  );
}
