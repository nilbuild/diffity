import { useState } from 'react';
import { useRepoNav } from '../../hooks/use-repo';
import { useGitStatus, usePrNotOnDisk } from '../../hooks/use-repo-state';
import { lastViewLocationFor } from '../../lib/repo-locations';
import { viewedPrNumber } from '../../lib/pr-ref';
import { buttonGhost } from '../../components/ui/button-styles';
import { XIcon } from '../../components/ui/icon';
import { cn } from '../../lib/cn';
import { checkoutPullRequest } from './pr-checkout';

function lastDiffRef(repoPath: string): string | null {
  const location = lastViewLocationFor(repoPath, 'diff');
  if (!location) {
    return null;
  }
  return new URLSearchParams(location.split('?')[1] ?? '').get('ref');
}

const barClass = 'mb-3 flex items-center gap-2 h-9 px-3 rounded-lg border border-border bg-bg-secondary text-[13px] text-text-secondary';
const actionClass = cn(buttonGhost, 'h-6 px-2 text-xs text-text');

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
        <span className="min-w-0 flex-1 truncate" title="Read from the pull request’s commits, not from disk. Comments go on its diff.">
          Files of pull request #{pr}, read-only. Check it out to edit them.
        </span>
        {prRef && (
          <button onClick={() => nav.toDiff(prRef)} className={actionClass}>
            Back to #{pr}
          </button>
        )}
        <button onClick={() => onShowPr(null)} className={actionClass} title="Browse the files on disk">
          Show {branch}
        </button>
        <button
          onClick={() => void checkoutPullRequest(nav.repoPath, `#${pr}`, nav, prRef ?? undefined)}
          className={actionClass}
          title="Check out its branch to edit, run or comment on its files"
        >
          Check out
        </button>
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
      <button onClick={() => setHidden(true)} className={cn(buttonGhost, 'h-6 w-6 p-0 justify-center')} aria-label="Dismiss">
        <XIcon size="xs" />
      </button>
    </div>
  );
}
