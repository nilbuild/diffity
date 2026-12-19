import { useState } from 'react';
import { useRepoNav } from '../../hooks/use-repo';
import { useGitStatus, usePrNotOnDisk } from '../../hooks/use-repo-state';
import { lastViewLocationFor } from '../../lib/repo-locations';
import { viewedPrNumber } from '../../lib/pr-ref';
import { buttonGhost } from '../../components/ui/button-styles';
import { XIcon } from '../../components/ui/icon';
import { cn } from '../../lib/cn';
import { CheckoutMenu } from './checkout-menu';
import { prWords } from '../../lib/repo-forge';

function lastDiffRef(repoPath: string): string | null {
  const location = lastViewLocationFor(repoPath, 'diff');
  if (!location) {
    return null;
  }
  return new URLSearchParams(location.split('?')[1] ?? '').get('ref');
}

const barClass = 'mb-3 flex items-center gap-2 h-9 px-3 rounded-lg border border-border bg-bg-secondary text-[13px] text-text-secondary';
const actionClass = cn(buttonGhost, 'px-2 text-xs text-text');

export function ViewedPrFilesNotice(props: { pr: number | null; onShowPr: (number: number | null) => void }) {
  const { pr, onShowPr } = props;
  const nav = useRepoNav();
  const ref = lastDiffRef(nav.repoPath);
  const notOnDisk = usePrNotOnDisk(ref);
  const { data: status } = useGitStatus();
  const [hidden, setHidden] = useState(false);
  const branch = status?.branch ?? 'your branch';

  if (pr !== null) {
    const prRef = viewedPrNumber(ref) === pr ? ref : null;
    return (
      <div className={barClass}>
        <span className="w-1.5 h-1.5 rounded-full shrink-0 bg-accent" aria-hidden />
        <span className="min-w-0 flex-1 truncate" title={`Read from the ${prWords().pr}’s commits, not from disk. Comments go on its diff.`}>
          Files of pull request {prWords().sigil}{pr}, read-only.
        </span>
        {prRef && (
          <button onClick={() => nav.toDiff(prRef)} className={actionClass}>
            Back to {prWords().sigil}{pr}
          </button>
        )}
        <button onClick={() => onShowPr(null)} className={actionClass} title="Browse the files on disk">
          Show {branch}
        </button>
        <CheckoutMenu repoPath={nav.repoPath} number={pr} stayOn={prRef ?? undefined} title="Edit, run or comment on its files" />
      </div>
    );
  }

  if (notOnDisk === null || !ref || hidden) {
    return null;
  }

  return (
    <div className={barClass}>
      <span className="w-1.5 h-1.5 rounded-full shrink-0 bg-accent" aria-hidden />
      <span className="min-w-0 flex-1 truncate">
        Showing {branch}, your checked-out branch.
      </span>
      <button onClick={() => onShowPr(notOnDisk)} className={actionClass}>
        Show #{notOnDisk}’s files
      </button>
      <button onClick={() => nav.toDiff(ref)} className={actionClass}>
        Back to #{notOnDisk}
      </button>
      <button onClick={() => setHidden(true)} className={cn(buttonGhost, 'w-7 p-0 justify-center')} aria-label="Dismiss">
        <XIcon size="xs" />
      </button>
    </div>
  );
}
