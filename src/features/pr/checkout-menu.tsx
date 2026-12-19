import { useRef, type ReactNode } from 'react';
import { useNavigate } from 'react-router';
import { cn } from '../../lib/cn';
import { useRepoNav } from '../../hooks/use-repo';
import { buttonGroup, buttonGroupDivider, buttonGroupItem, buttonOutline } from '../../components/ui/button-styles';
import { ChevronDownIcon, FolderSimpleIcon, GitPullRequestIcon } from '../../components/ui/icon';
import { Popover, useMenu } from '../../components/ui/popover';
import { openTask } from '../tasks/task-menu';
import { isPrTask, useRepoTasks } from '../tasks/tasks';
import { checkoutPullRequest, openPrWorktree, usePrWorkMode } from './pr-checkout';
import { prWords } from '../../lib/repo-forge';

function Choice(props: { icon: ReactNode; label: string; detail: string; onSelect: () => void }) {
  const { icon, label, detail, onSelect } = props;

  return (
    <button
      role="menuitem"
      onClick={onSelect}
      className="flex items-start gap-2.5 w-full px-2.5 py-1.5 rounded-md text-left hover:bg-hover transition-colors cursor-pointer"
    >
      <span className="flex w-4 justify-center shrink-0 pt-0.5 text-text-secondary">{icon}</span>
      <span className="flex flex-col min-w-0 flex-1">
        <span className="text-[13px] leading-[18px] text-text">{label}</span>
        <span className="text-xs leading-4 text-text-muted">{detail}</span>
      </span>
    </button>
  );
}

export function CheckoutMenu(props: { repoPath: string; number: number; stayOn?: string; title?: string }) {
  const { repoPath, number, stayOn, title } = props;
  const nav = useRepoNav();
  const menu = useMenu();
  const anchorRef = useRef<HTMLDivElement>(null);
  const navigate = useNavigate();
  const { mode } = usePrWorkMode();
  const worktree = useRepoTasks(repoPath).find((task) => isPrTask(task) && task.prNumber === number && !task.archivedAt) ?? null;

  const openWorktree = () => void openPrWorktree(repoPath, number, nav);
  const checkOut = () => void checkoutPullRequest(repoPath, `#${number}`, nav, stayOn);
  const run = (action: () => void) => () => {
    menu.close();
    action();
  };

  if (worktree) {
    return (
      <button type="button" onClick={() => void openTask(worktree, navigate)} title={`${prWords().sigil}${number} is open in a worktree`} className={buttonOutline}>
        Open worktree
      </button>
    );
  }

  const worktreeChoice = (
    <Choice
      key="worktree"
      icon={<FolderSimpleIcon size="sm" />}
      label="Open in worktree"
      detail="Editable · keeps your branch"
      onSelect={run(openWorktree)}
    />
  );
  const checkoutChoice = (
    <Choice
      key="checkout"
      icon={<GitPullRequestIcon size="sm" />}
      label="Check out"
      detail="Editable · switches your branch"
      onSelect={run(checkOut)}
    />
  );

  return (
    <>
      <div ref={anchorRef} className={buttonGroup}>
        <button type="button" onClick={mode === 'checkout' ? checkOut : openWorktree} title={title} className={cn(buttonGroupItem, 'whitespace-nowrap')}>
          {mode === 'checkout' ? 'Check out' : 'Open in worktree'}
        </button>
        <button
          type="button"
          onClick={menu.toggle}
          aria-haspopup="menu"
          aria-expanded={menu.open}
          aria-label={`More ways to work on this ${prWords().pr}`}
          className={cn(buttonGroupItem, buttonGroupDivider, 'px-1.5')}
        >
          <ChevronDownIcon size="xs" className="shrink-0" />
        </button>
      </div>
      <Popover open={menu.open} onClose={menu.close} anchorRef={anchorRef} align="end" width={320}>
        {mode === 'checkout' ? [checkoutChoice, worktreeChoice] : [worktreeChoice, checkoutChoice]}
      </Popover>
    </>
  );
}
