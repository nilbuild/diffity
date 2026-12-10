import { useSearchParams } from 'react-router';
import { cn } from '../../lib/cn';
import { parseCommitRange, parseCommitRef } from '../../lib/api';
import { useRepoNav } from '../../hooks/use-repo';
import { useCommitDetails } from '../../components/layout/diff-context-bar';
import { openRuns } from './pick-bar';
import { parseRunsParam } from './commit-picks';

function runEnds(ref: string) {
  const single = parseCommitRef(ref);
  if (single) {
    return { from: single, to: single };
  }
  return parseCommitRange(ref);
}

function RunTab(props: { runRef: string; active: boolean; onPick: () => void }) {
  const { runRef, active, onPick } = props;
  const ends = runEnds(runRef);
  const { data: head } = useCommitDetails(ends?.to ?? null);

  if (!ends) {
    return null;
  }
  const shas = ends.from === ends.to ? ends.to.slice(0, 7) : `${ends.from.slice(0, 7)} → ${ends.to.slice(0, 7)}`;
  return (
    <button
      type="button"
      role="tab"
      aria-selected={active}
      onClick={onPick}
      className={cn(
        'flex flex-col items-start gap-0.5 min-w-0 max-w-[260px] px-2.5 py-1.5 rounded-md border text-left cursor-pointer transition-colors',
        active ? 'border-accent bg-accent/10 text-text' : 'border-border bg-bg-secondary text-text-secondary hover:text-text hover:bg-hover',
      )}
    >
      <span className="font-mono text-[11px]">{shas}</span>
      <span className="w-full truncate text-xs">{head?.message ?? ' '}</span>
    </button>
  );
}

export function RunTabs(props: { diffRef: string }) {
  const { diffRef } = props;
  const [searchParams] = useSearchParams();
  const nav = useRepoNav();
  const refs = parseRunsParam(searchParams.get('runs'));

  if (refs.length < 2 || !refs.includes(diffRef)) {
    return null;
  }
  return (
    <div className="flex flex-col gap-2">
      <p className="text-xs text-text-secondary">
        Picked commits, in {refs.length} groups. The commits between groups weren’t picked, so each group is its own view.
      </p>
      <div role="tablist" aria-label="Picked commit groups" className="flex flex-wrap gap-2">
        {refs.map((ref) => (
          <RunTab key={ref} runRef={ref} active={ref === diffRef} onPick={() => openRuns(nav.navigate, nav.repoPath, refs, ref)} />
        ))}
      </div>
    </div>
  );
}
