import { useQuery } from '@tanstack/react-query';
import { useNavigate } from 'react-router';
import { repoBase } from '../../hooks/use-repo';
import { lastLocationFor } from '../../lib/repo-locations';
import * as tauri from '../../lib/tauri';
import type { Task } from '../../lib/types';
import { ArrowLeftIcon, CopyIcon, GitBranchIcon } from '../../components/ui/icon';
import { shortPath } from '../welcome/recent-repos';
import { isPrTask, prSubtitle, usePrWorktreeInfo, useTaskBase } from './tasks';
import { copyWorktreePath } from './worktree-location';

function BackToMain(props: { task: Task }) {
  const { task } = props;
  const navigate = useNavigate();
  const { data: main } = useQuery({
    queryKey: ['parent-git-status', task.repoPath],
    queryFn: () => tauri.gitStatus(task.repoPath),
    staleTime: 30_000,
    retry: false,
  });
  const branch = main?.branch ?? null;

  return (
    <button
      onClick={() => navigate(lastLocationFor(task.repoPath) ?? `${repoBase(task.repoPath)}/overview`)}
      className="flex items-center gap-1.5 h-5 px-1.5 rounded-md shrink-0 text-text-muted hover:text-text hover:bg-hover cursor-pointer"
      title="Go back to your own copy of the repository"
    >
      <ArrowLeftIcon size="xs" className="shrink-0" />
      {branch ? `Back to ${branch}` : 'Back'}
    </button>
  );
}

/** The status bar's left side inside a task: its branch and where it stands against its base. No branch switching or push here, since the task owns its branch and Ship pushes. */
export function TaskStatusLine(props: { task: Task }) {
  const { task } = props;
  const prTask = isPrTask(task);
  const { data: base } = useTaskBase(prTask ? null : task);
  const { data: pr } = usePrWorktreeInfo(task);
  const behind = base?.behind ?? 0;

  if (prTask) {
    return (
      <span className="flex items-center gap-1.5 min-w-0">
        <span className="flex items-center gap-2 h-5 px-1.5 min-w-0">
          <GitBranchIcon className="w-3 h-3 shrink-0 text-text-muted" />
          <span className="truncate font-mono text-[11px] text-text-secondary">{prSubtitle(task, pr?.headLabel)}</span>
          {pr?.localBranch && <span className="truncate font-mono text-[11px] text-text-muted" title="The branch checked out in this worktree">on {pr.localBranch}</span>}
        </span>
        <button
          onClick={() => copyWorktreePath(task)}
          className="flex items-center gap-1.5 h-5 px-1.5 min-w-0 rounded-md text-text-muted hover:text-text hover:bg-hover cursor-pointer"
          title={`${task.path}\nCopy path`}
        >
          <span className="truncate font-mono text-[11px]">{shortPath(task.path)}</span>
          <CopyIcon size="xs" className="shrink-0" />
        </button>
        <BackToMain task={task} />
      </span>
    );
  }

  return (
    <span className="flex items-center gap-2 h-5 px-1.5 min-w-0">
      <GitBranchIcon className="w-3 h-3 shrink-0 text-text-muted" />
      <span className="truncate font-mono text-[11px] text-text-secondary" title={task.branch}>{task.branch}</span>
      <span className="shrink-0 text-text-muted">
        from {task.baseRef}
        {behind > 0 && ` · ${task.baseRef} has ${behind} new commit${behind === 1 ? '' : 's'}`}
        {base?.merging && ' · merge in progress'}
      </span>
    </span>
  );
}
