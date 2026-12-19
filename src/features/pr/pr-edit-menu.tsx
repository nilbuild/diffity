import type { ReactNode } from 'react';
import { useNavigate } from 'react-router';
import { cn } from '../../lib/cn';
import { useRepoNav } from '../../hooks/use-repo';
import { useGitStatus } from '../../hooks/use-repo-state';
import { buttonOutline } from '../../components/ui/button-styles';
import { ChevronDownIcon, FolderSimpleIcon, GitPullRequestIcon } from '../../components/ui/icon';
import { Popover, useMenu } from '../../components/ui/popover';
import { openTask } from '../tasks/task-menu';
import { isPrTask, useRepoTasks } from '../tasks/tasks';
import { openRepoAt } from '../welcome/recent-repos';
import { checkoutPullRequest, folderName, openPrWorktree } from './pr-checkout';

export interface PrOption {
  key: string;
  icon: ReactNode;
  label: string;
  detail: string;
  disabled?: boolean;
  run: () => void;
}

export function OptionRow(props: { option: PrOption; onPick: () => void; autoFocus?: boolean }) {
  const { option, onPick, autoFocus } = props;

  return (
    <button
      type="button"
      role="menuitem"
      onClick={onPick}
      disabled={option.disabled}
      autoFocus={autoFocus}
      data-option
      className="flex items-start gap-2.5 w-full px-2.5 py-1.5 rounded-md text-left hover:bg-hover focus-visible:bg-hover outline-none transition-colors cursor-pointer disabled:cursor-default disabled:hover:bg-transparent"
    >
      <span className={cn('flex w-4 justify-center shrink-0 pt-0.5', option.disabled ? 'text-text-muted' : 'text-text-secondary')}>{option.icon}</span>
      <span className="flex flex-col min-w-0 flex-1">
        <span className={cn('text-[13px] leading-[18px]', option.disabled ? 'text-text-muted' : 'text-text')}>{option.label}</span>
        <span className="text-xs leading-4 text-text-muted">{option.detail}</span>
      </span>
    </button>
  );
}

export function useEditOptions(props: { repoPath: string; number: number; stayOn?: string; held?: string | null }): PrOption[] {
  const { repoPath, number, stayOn, held = null } = props;
  const nav = useRepoNav();
  const navigate = useNavigate();
  const { data: status } = useGitStatus();
  const dirty = !!status && status.staged + status.unstaged > 0;
  const here = folderName(repoPath);

  const elsewhere: PrOption = held
    ? {
      key: 'folder',
      icon: <FolderSimpleIcon size="sm" />,
      label: `Open ${folderName(held)}`,
      detail: 'Its branch is already checked out there',
      run: () => void openRepoAt(held, navigate),
    }
    : {
      key: 'worktree',
      icon: <FolderSimpleIcon size="sm" />,
      label: 'Edit in a worktree',
      detail: 'Your branch and changes stay as they are',
      run: () => void openPrWorktree(repoPath, number, nav),
    };
  const checkout: PrOption = {
    key: 'checkout',
    icon: <GitPullRequestIcon size="sm" />,
    label: 'Check out here',
    detail: dirty
      ? `${status?.branch ?? here} has uncommitted changes. Commit or discard them first`
      : held ? `Moves its branch to ${here}` : `Switches ${here} to its branch`,
    disabled: dirty,
    run: () => void checkoutPullRequest(repoPath, `#${number}`, nav, stayOn),
  };
  return [elsewhere, checkout];
}

export function PrEditMenu(props: { repoPath: string; number: number; stayOn?: string }) {
  const { repoPath, number, stayOn } = props;
  const menu = useMenu();
  const navigate = useNavigate();
  const options = useEditOptions({ repoPath, number, stayOn });
  const worktree = useRepoTasks(repoPath).find((task) => isPrTask(task) && task.prNumber === number && !task.archivedAt) ?? null;

  if (worktree) {
    return (
      <button type="button" onClick={() => void openTask(worktree, navigate)} title={`#${number} is open in a worktree`} className={buttonOutline}>
        Open worktree
      </button>
    );
  }

  return (
    <>
      <button
        ref={menu.anchorRef}
        type="button"
        onClick={menu.toggle}
        aria-haspopup="menu"
        aria-expanded={menu.open}
        title="Edit it yourself or let an agent change it"
        className={cn(buttonOutline, 'whitespace-nowrap')}
      >
        Edit
        <ChevronDownIcon size="xs" className="shrink-0" />
      </button>
      <Popover open={menu.open} onClose={menu.close} anchorRef={menu.anchorRef} align="end" width={320}>
        {options.map((option) => (
          <OptionRow
            key={option.key}
            option={option}
            onPick={() => {
              menu.close();
              option.run();
            }}
          />
        ))}
      </Popover>
    </>
  );
}
