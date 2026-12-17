import { useEffect, useRef, type KeyboardEvent } from 'react';
import { shortRelative } from '../../components/layout/ref-menu';
import { ReviewMarks } from '../../components/ui/review-marks';
import { sectionLabel } from '../../components/ui/button-styles';
import { useReviewReading } from '../../hooks/use-branch-reviews';
import { baseLabel, type ReviewGroup } from '../../lib/branch-reviews';
import { cn } from '../../lib/cn';

interface ReviewListProps {
  own: ReviewGroup[];
  others: ReviewGroup[];
  selected: string | undefined;
  onSelect: (key: string) => void;
  onOpen: (group: ReviewGroup) => void;
}

/** The branches to pick from. A click shows a review beside the list; Enter or a double click opens it. */
export function ReviewList(props: ReviewListProps) {
  const { own, others, selected, onSelect, onOpen } = props;
  const all = [...own, ...others];
  const ref = useRef<HTMLElement>(null);
  // Where the row is, which changes when a review is added above it.
  const position = all.findIndex((group) => group.key === selected);

  useEffect(() => {
    ref.current?.querySelector<HTMLElement>('[aria-current]')?.focus({ preventScroll: true });
  }, [selected]);

  useEffect(() => {
    ref.current?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' });
  }, [position]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      const next = all[position + (event.key === 'ArrowDown' ? 1 : -1)];
      if (next) {
        onSelect(next.key);
      }
      return;
    }
    if (event.key === 'Enter' && all[position]) {
      event.preventDefault();
      onOpen(all[position]);
    }
  };

  const rows = (label: string, groups: ReviewGroup[]) => groups.length > 0 && (
    <section>
      <h2 className={sectionLabel}>{label}</h2>
      <ul className="flex flex-col gap-0.5">
        {groups.map((group) => (
          <ReviewRow key={group.key} group={group} base={baseLabel(group, all)} selected={group.key === selected} onSelect={onSelect} onOpen={onOpen} />
        ))}
      </ul>
    </section>
  );

  return (
    <nav ref={ref} onKeyDown={onKeyDown} aria-label="Reviews" className="flex flex-col gap-2">
      {rows('This branch', own)}
      {rows('Other branches', others)}
    </nav>
  );
}

interface ReviewRowProps {
  group: ReviewGroup;
  base: string;
  selected: boolean;
  onSelect: (key: string) => void;
  onOpen: (group: ReviewGroup) => void;
}

function ReviewRow(props: ReviewRowProps) {
  const { group, base, selected, onSelect, onOpen } = props;
  // Comparing the branch is only needed to tell whether its marks still hold.
  const reading = useReviewReading(group.main.viewedFiles > 0 ? group.main : undefined);
  const about = [group.base && `vs ${base}`, group.updatedAt && shortRelative(group.updatedAt)].filter(Boolean).join(' · ');

  return (
    <li>
      <button
        onClick={() => onSelect(group.key)}
        onDoubleClick={() => onOpen(group)}
        aria-current={selected ? 'true' : undefined}
        title={group.branch}
        className={cn('block w-full px-2.5 py-1.5 rounded-md text-left outline-none transition-colors cursor-pointer', selected ? 'bg-selected' : 'hover:bg-hover')}
      >
        <span className={cn('block truncate text-[13px] leading-5', reading.done ? 'text-text-secondary' : 'text-text')}>{group.branch}</span>
        <span className="flex items-center gap-2 text-xs leading-5 text-text-muted">
          <span className="truncate flex-1">{about}</span>
          <ReviewMarks guide={group.hasGuide} comments={group.openThreads} reading={reading} />
        </span>
      </button>
    </li>
  );
}
