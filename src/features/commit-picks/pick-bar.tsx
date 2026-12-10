import { useEffect, useMemo } from 'react';
import { repoBase, useRepoNav } from '../../hooks/use-repo';
import { buttonGhost, buttonPrimary } from '../../components/ui/button-styles';
import { cn } from '../../lib/cn';
import { clearPicks, commitRuns, usePicked } from './commit-picks';

function plural(count: number, word: string) {
  return `${count} ${word}${count === 1 ? '' : 's'}`;
}

function isTyping(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  return target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName);
}

export function openRuns(navigate: (to: string) => void, repoPath: string, refs: string[], ref: string) {
  const runs = refs.length > 1 ? `&runs=${encodeURIComponent(refs.join(','))}` : '';
  navigate(`${repoBase(repoPath)}/diff?ref=${encodeURIComponent(ref)}${runs}`);
}

export function PickBar() {
  const nav = useRepoNav();
  const picked = usePicked(nav.repoPath);
  const runs = useMemo(() => commitRuns(picked), [picked]);

  useEffect(() => {
    if (picked.length === 0) {
      return;
    }
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || isTyping(event.target)) {
        return;
      }
      clearPicks(nav.repoPath);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [picked.length, nav.repoPath]);

  if (picked.length === 0) {
    return null;
  }
  const refs = runs.map((run) => run.ref);

  return (
    <div className="flex items-center gap-2 shrink-0">
      <span className="text-xs text-text-secondary tabular-nums whitespace-nowrap" title={runs.length > 1 ? 'Commits between groups weren’t picked, so each group opens as its own tab' : undefined}>
        <span className="font-medium text-text">{plural(picked.length, 'commit')}</span> picked{runs.length > 1 ? ` · ${runs.length} groups` : ''}
      </span>
      <button type="button" onClick={() => clearPicks(nav.repoPath)} className={cn(buttonGhost, 'h-7 px-2 text-xs')}>
        Clear
      </button>
      <button type="button" onClick={() => {
          openRuns(nav.navigate, nav.repoPath, refs, refs[0]);
          clearPicks(nav.repoPath);
        }} className={cn(buttonPrimary, 'text-xs')}>
        View changes
      </button>
    </div>
  );
}
