import { useEffect, useMemo } from 'react';
import { repoBase, useRepoNav } from '../../hooks/use-repo';
import { buttonGhost, buttonPrimary } from '../../components/ui/button-styles';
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
    <div className="flex items-center gap-3 h-11 pl-3.5 pr-2 border-t border-border bg-bg-secondary text-[13px]">
      <span className="font-medium text-text tabular-nums">{plural(picked.length, 'commit')} picked</span>
      {runs.length > 1 && (
        <span className="text-xs text-text-muted" title="Commits in between weren’t picked, so each run of back-to-back commits opens as its own tab">
          in {runs.length} groups
        </span>
      )}
      <span className="text-xs text-text-muted">⇧-click picks every commit in between</span>
      <div className="ml-auto flex items-center gap-1.5">
        <button type="button" onClick={() => clearPicks(nav.repoPath)} className={buttonGhost}>
          Clear
        </button>
        <button type="button" onClick={() => openRuns(nav.navigate, nav.repoPath, refs, refs[0])} className={buttonPrimary}>
          View changes
        </button>
      </div>
    </div>
  );
}
