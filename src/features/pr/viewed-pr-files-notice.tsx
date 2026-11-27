import { useState } from 'react';
import { useRepoNav } from '../../hooks/use-repo';
import { useGitStatus, usePrNotOnDisk } from '../../hooks/use-repo-state';
import { lastViewLocationFor } from '../../lib/repo-locations';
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

export function ViewedPrFilesNotice() {
  const nav = useRepoNav();
  const ref = lastDiffRef(nav.repoPath);
  const number = usePrNotOnDisk(ref);
  const { data: status } = useGitStatus();
  const [hidden, setHidden] = useState(false);

  if (number === null || !ref || hidden) {
    return null;
  }

  const branch = status?.branch ?? 'your branch';

  return (
    <div className="mb-3 flex items-center gap-2 h-9 px-3 rounded-lg border border-border bg-bg-secondary text-[13px] text-text-secondary">
      <span className="w-1.5 h-1.5 rounded-full shrink-0 bg-accent" aria-hidden />
      <span className="min-w-0 flex-1 truncate">
        These are the files on {branch}. Pull request #{number} isn’t checked out, so its files aren’t here.
      </span>
      <button onClick={() => nav.toDiff(ref)} className={cn(buttonGhost, 'h-6 px-2 text-xs text-text')}>
        Back to #{number}
      </button>
      <button
        onClick={() => void checkoutPullRequest(nav.repoPath, `#${number}`, nav, ref)}
        className={cn(buttonGhost, 'h-6 px-2 text-xs text-text')}
        title="Check out its branch to browse its files, run the code or edit it"
      >
        Check out
      </button>
      <button onClick={() => setHidden(true)} className={cn(buttonGhost, 'h-6 w-6 p-0 justify-center')} aria-label="Dismiss">
        <XIcon size="xs" />
      </button>
    </div>
  );
}
