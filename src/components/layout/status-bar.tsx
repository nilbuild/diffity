import { useGitHubPr, useGitStatus, useRepoMeta } from '../../hooks/use-repo-state';
import { BranchSwitcher } from '../../features/pr/branch-switcher';
import { GitSyncActions } from './git-sync-actions';
import { prDiffRef } from './ref-menu';
import { isPrRef } from '../../lib/pr-ref';
import { useRepoNav } from '../../hooks/use-repo';
import { StaleNotice } from './stale-notice';
import { shortPath } from '../../features/welcome/recent-repos';
import { useState } from 'react';
import { cn } from '../../lib/cn';
import { toast } from 'sonner';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { openInTerminal } from '../../lib/tauri';
import { CopyIcon, EditorIcon, GitPullRequestIcon, RevealIcon, TerminalIcon } from '../ui/icon';
import { ContextMenu, MenuItem, MenuSeparator } from '../ui/popover';
import { useEditorName } from '../../hooks/use-editor-name';
import { errorMessage, openInEditor } from '../../lib/api';
import { Skeleton, useRevealClass } from '../ui/skeleton';
import { useTaskForPath } from '../../features/tasks/tasks';
import { TaskStatusLine } from '../../features/tasks/task-status-line';
import { fileManagerName } from '../../lib/platform';
import { GroupPill } from '../../features/groups/group-pill';
import { prWords } from '../../lib/repo-forge';

interface StatusBarProps {
  diffRef?: string;
  stale?: { onRefresh: () => void; message?: string } | null;
}

const itemClass = 'inline-flex items-center gap-1.5 h-5 px-1.5 rounded min-w-0';

function Tracking() {
  const { data: status } = useGitStatus();
  const { data: meta } = useRepoMeta();

  if (!status || !meta) {
    return null;
  }
  if (!status.branch) {
    return <span className="text-modified">Detached HEAD</span>;
  }
  if (!meta?.remoteUrl) {
    return <span>Local only</span>;
  }
  if (!status.upstream || status.upstream === `origin/${status.branch}`) {
    return null;
  }
  return (
    <span className="truncate font-mono text-[11px] text-text-muted" title={`Pull and Push use ${status.upstream}`}>
      tracks {status.upstream}
    </span>
  );
}

function RepoPathButton(props: { label: string; path: string }) {
  const { label, path } = props;
  const editor = useEditorName();
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);

  const reveal = () => {
    revealItemInDir(path).catch((error) => toast.error('Could not reveal the folder', { description: String(error) }));
  };
  const run = (action: () => void) => () => {
    setMenu(null);
    action();
  };

  return (
    <>
      <button
        onClick={reveal}
        onContextMenu={(event) => {
          event.preventDefault();
          setMenu({ x: event.clientX, y: event.clientY });
        }}
        className={`hidden lg:inline-flex items-center h-5 min-w-0 px-1.5 rounded font-mono text-[11px] hover:text-text hover:bg-hover transition-colors cursor-pointer ${menu ? 'bg-hover text-text' : 'text-text-muted'}`}
        title={`${path}\nReveal in ${fileManagerName} (right-click for more)`}
      >
        <span className="truncate">{label}</span>
      </button>
      <ContextMenu position={menu} onClose={() => setMenu(null)}>
        <MenuItem icon={<RevealIcon size="sm" />} label={`Reveal in ${fileManagerName}`} onSelect={run(reveal)} />
        <MenuItem
          icon={<TerminalIcon size="sm" />}
          label="Open in Terminal"
          onSelect={run(() => {
            openInTerminal(path).catch((error) => toast.error('Could not open Terminal', { description: errorMessage(error) }));
          })}
        />
        <MenuItem
          icon={<EditorIcon size="sm" />}
          label={`Open in ${editor}`}
          onSelect={run(() => {
            openInEditor('').catch((error) => toast.error('Could not open the editor', { description: errorMessage(error) }));
          })}
        />
        <MenuSeparator />
        <MenuItem
          icon={<CopyIcon size="sm" />}
          label="Copy path"
          onSelect={run(() => {
            void navigator.clipboard.writeText(path);
            toast.success('Path copied');
          })}
        />
      </ContextMenu>
    </>
  );
}

export function StatusBar(props: StatusBarProps) {
  const { diffRef, stale } = props;
  const nav = useRepoNav();
  const { data: status } = useGitStatus();
  const { data: meta } = useRepoMeta();
  const { details, loading: prLoading } = useGitHubPr();
  const prReveal = useRevealClass(prLoading);
  const branch = status?.branch ?? meta?.branch ?? null;
  const fullPath = meta?.path ?? nav.repoPath;
  const path = shortPath(fullPath);
  const loading = !status || !meta;
  const reveal = useRevealClass(loading);
  const task = useTaskForPath(nav.repoPath);

  return (
    <div data-tauri-drag-region className="group/status flex items-center gap-1.5 h-8 shrink-0 pl-1.5 pr-2.5 bg-frame text-xs text-text-secondary font-sans select-none">
      {task ? (
        <TaskStatusLine task={task} />
      ) : loading ? (
        <span aria-busy className="flex items-center gap-1.5">
          <span className={itemClass}><Skeleton className="w-24 h-2.5" /></span>
          <span className={itemClass}><Skeleton className="w-28 h-2.5" /></span>
          <Skeleton className="w-[168px] h-6 rounded-md" />
        </span>
      ) : (
        <span className={cn('flex items-center gap-1.5 min-w-0', reveal)}>
          <BranchSwitcher branch={branch} className={`${itemClass} text-text-secondary`} />
          {details && !isPrRef(diffRef, details.pr) && (
            <button
              onClick={() => nav.toDiff(prDiffRef(details))}
              className={`${itemClass} shrink-0 hover:bg-hover hover:text-text cursor-pointer ${prReveal}`}
              title={`This branch’s ${prWords().pr}: ${details.prTitle}`}
            >
              <GitPullRequestIcon className="w-3 h-3 shrink-0" />
              <span className="tabular-nums">{prWords().short} {prWords().sigil}{details.prNumber}</span>
            </button>
          )}
          <span className={itemClass}>
            <Tracking />
          </span>
          <GitSyncActions />
        </span>
      )}
      {stale && <StaleNotice onRefresh={stale.onRefresh} message={stale.message} />}
      <span className="flex-1" />
      <GroupPill repoPath={nav.repoPath} />
      <RepoPathButton label={path} path={fullPath} />
    </div>
  );
}
