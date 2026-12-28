import type { TreeNode } from '../../lib/file-tree';
import { cn } from '../../lib/cn';
import { useState } from 'react';
import { toast } from 'sonner';
import { ChangesIcon, ChevronIcon, CollapseAllIcon, CopyIcon, EditorIcon, FileIcon, FilesIcon, FileTextIcon, FolderIcon, HistoryIcon, RevealIcon } from '../ui/icon';
import { useLocation, useSearchParams } from 'react-router';
import { contentsLabel, copyAbsolutePath, copyFileContents, copyRelativePath } from '../../lib/file-copy';
import { ContextMenu, MenuItem, MenuSeparator } from '../ui/popover';
import { errorMessage, openInEditor, revealInFileManager } from '../../lib/api';
import { fileManagerName } from '../../lib/platform';
import { usePrNotOnDisk } from '../../hooks/use-repo-state';
import { useTreePr } from './tree-source';
import { useEditorName } from '../../hooks/use-editor-name';
import { AgentReadingDot } from '../../features/claude/run-details';
import { UncommittedMark } from '../diff/uncommitted-mark';
import { chord } from '../../lib/shortcuts';
import { useRepoNav } from '../../hooks/use-repo';

interface FileTreeItemProps {
  node: TreeNode;
  depth: number;
  activeFile: string | null;
  reviewedFiles: Set<string>;
  /** Files hidden from diffs by `.diffityignore`. */
  dimmedFiles?: Set<string>;
  /** The parent folder is already marked ignored. */
  parentIgnored?: boolean;
  commentCountsByFile: Map<string, number>;
  /** Uncommitted status by path, for trees of plain paths (the Files tab), so changed files carry their letter. */
  statuses?: Map<string, string>;
  expandedDirs: Set<string>;
  onToggleDir: (path: string) => void;
  onCollapseDir?: (path: string) => void;
  onExpandOnly?: (path: string) => void;
  onFileClick: (path: string) => void;
}

const INDENT = 12;
const BASE_PADDING = 8;
const CHEVRON = 16;

const rowClass = 'relative flex items-center gap-1.5 w-full h-7 pr-2 rounded-md text-left text-[13px] cursor-pointer';

export function statusLetter(status: string): { letter: string; className: string; label: string } {
  switch (status) {
    case 'added':
      return { letter: 'A', className: 'text-diff-added', label: 'Added' };
    case 'deleted':
      return { letter: 'D', className: 'text-diff-deleted', label: 'Deleted' };
    case 'renamed':
      return { letter: 'R', className: 'text-diff-renamed', label: 'Renamed' };
    case 'copied':
      return { letter: 'C', className: 'text-diff-renamed', label: 'Copied' };
    default:
      return { letter: 'M', className: 'text-modified', label: 'Modified' };
  }
}

export function CommentCount(props: { count: number }) {
  const { count } = props;

  if (count <= 0) {
    return null;
  }
  return (
    <span
      className="shrink-0 min-w-4 h-4 px-1 rounded-full bg-fill text-text-secondary text-[10px] font-semibold leading-4 text-center tabular-nums"
      title={`${count} open comment thread${count === 1 ? '' : 's'}`}
    >
      {count}
    </span>
  );
}

export function ChangedSinceViewedDot() {
  return <span className="shrink-0 w-1.5 h-1.5 rounded-full bg-modified" title="Changed since you viewed it" aria-label="Changed since you viewed it" />;
}

export function StatusLetter(props: { status: string }) {
  const { status } = props;
  const info = statusLetter(status);

  return (
    <span className={cn('shrink-0 w-3 text-center font-mono text-[11px] font-semibold', info.className)} title={info.label}>
      {info.letter}
    </span>
  );
}

function IndentGuides(props: { depth: number }) {
  const { depth } = props;

  if (depth === 0) {
    return null;
  }
  return (
    <>
      {Array.from({ length: depth }, (_, level) => (
        <span
          key={level}
          aria-hidden
          className="absolute top-0 bottom-0 w-px bg-border"
          style={{ left: BASE_PADDING + level * INDENT + CHEVRON / 2 - 0.5 }}
        />
      ))}
    </>
  );
}

interface TreeItemMenuProps {
  path: string;
  position: { x: number; y: number } | null;
  onClose: () => void;
  onFocusFolder?: () => void;
  isFile?: boolean;
  binary?: boolean;
  deleted?: boolean;
  uncommitted?: boolean;
  viewRef?: string;
}

export function TreeItemMenu(props: TreeItemMenuProps) {
  const { path, position, onClose, onFocusFolder, isFile = false, binary = false, deleted = false, uncommitted = false } = props;
  const location = useLocation();
  const editor = useEditorName();
  const [params] = useSearchParams();
  const viewRef = props.viewRef ?? (location.pathname.endsWith('/diff') ? params.get('ref') ?? 'work' : 'work');
  const nav = useRepoNav();
  const treePr = useTreePr();
  const prNotOnDisk = usePrNotOnDisk(viewRef);
  const onDisk = !deleted && treePr === null && prNotOnDisk === null;
  const showInFiles = isFile && !deleted && location.pathname.endsWith('/diff');
  const showInDiff = isFile && uncommitted && location.pathname.endsWith('/tree');

  const run = (action: () => void) => () => {
    onClose();
    action();
  };

  return (
    <ContextMenu position={position} onClose={onClose}>
      <MenuItem
        icon={<EditorIcon size="sm" />}
        label={`Open in ${editor}`}
        onSelect={run(() => {
          openInEditor(path).catch((error) => toast.error('Could not open the editor', { description: errorMessage(error) }));
        })}
      />
      {onDisk && (
        <MenuItem
          icon={<RevealIcon size="sm" />}
          label={`Reveal in ${fileManagerName}`}
          onSelect={run(() => {
            revealInFileManager(path).catch(() => toast.error(`Could not reveal it in ${fileManagerName}`, { description: `${path} may not be on disk.` }));
          })}
        />
      )}
      {showInFiles && <MenuItem icon={<FilesIcon size="sm" />} label="Open in Files" onSelect={run(() => nav.toTree(path, 'file'))} />}
      {showInDiff && <MenuItem icon={<ChangesIcon size="sm" />} label="Open in Diff" onSelect={run(() => nav.toDiff('work', path))} />}
      <MenuSeparator />
      <MenuItem icon={<CopyIcon size="sm" />} label="Copy relative path" hint={chord('C', { alt: true })} onSelect={run(() => copyRelativePath(path))} />
      <MenuItem icon={<CopyIcon size="sm" />} label="Copy absolute path" onSelect={run(() => copyAbsolutePath(path))} />
      {isFile && (
        <MenuItem
          icon={<FileTextIcon size="sm" />}
          label={binary ? 'Copy file contents (binary file)' : contentsLabel(viewRef)}
          hint={binary ? undefined : chord('C', { alt: true, shift: true })}
          disabled={binary}
          onSelect={run(() => void copyFileContents(path, viewRef))}
        />
      )}
      <MenuSeparator />
      <MenuItem icon={<HistoryIcon size="sm" />} label={isFile ? 'Show file history' : 'Show folder history'} onSelect={run(() => nav.toHistory(undefined, path))} />
      {onFocusFolder && (
        <>
          <MenuSeparator />
          <MenuItem icon={<CollapseAllIcon size="sm" />} label="Collapse other folders" onSelect={run(onFocusFolder)} />
        </>
      )}
    </ContextMenu>
  );
}

interface FileTreeRowProps {
  node: TreeNode;
  depth: number;
  active: boolean;
  reviewed: boolean;
  /** Changed after it was marked viewed. */
  changedSinceViewed?: boolean;
  /** Hidden from diffs by `.diffityignore`. */
  diffIgnored?: boolean;
  /** Spells out "ignored in diffs"; off under a folder that already says so. */
  diffIgnoredHint?: boolean;
  threadCount: number;
  /** A status letter for rows without diff data (`node.file`). */
  status?: string;
  expanded: boolean;
  onToggleDir: (path: string) => void;
  onCollapseDir?: (path: string) => void;
  onExpandOnly?: (path: string) => void;
  onFileClick: (path: string, event?: React.MouseEvent) => void;
  onFileDoubleClick?: (path: string) => void;
  menuRef?: string;
}

/** One row of the tree (a folder or a file), without its children; the context menu mounts only while open. */
export function FileTreeRow(props: FileTreeRowProps) {
  const { node, depth, active, reviewed, changedSinceViewed = false, diffIgnored = false, diffIgnoredHint = true, threadCount, status, expanded, onToggleDir, onCollapseDir, onExpandOnly, onFileClick, onFileDoubleClick, menuRef } = props;
  const fileStatus = (node.type === 'file' ? node.file?.status : undefined) ?? status;
  const paddingLeft = BASE_PADDING + depth * INDENT;
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  const openMenu = (event: React.MouseEvent) => {
    event.preventDefault();
    setMenu({ x: event.clientX, y: event.clientY });
  };

  if (node.type === 'dir') {
    const handleChevronClick = (event: React.MouseEvent) => {
      event.stopPropagation();
      if (onCollapseDir && expanded) {
        onCollapseDir(node.path);
        return;
      }
      onToggleDir(node.path);
    };

    return (
      <>
        <button
          className={cn(rowClass, menu ? 'bg-hover' : 'hover:bg-hover')}
          style={{ paddingLeft }}
          onClick={() => onToggleDir(node.path)}
          onContextMenu={openMenu}
          title={diffIgnored ? `${node.path} (ignored in diffs by .diffityignore)` : node.path}
        >
          <IndentGuides depth={depth} />
          <span onClick={handleChevronClick} className="flex items-center justify-center w-4 h-4 shrink-0 rounded hover:bg-hover">
            <ChevronIcon expanded={expanded} />
          </span>
          <span className={cn('contents', diffIgnored && '[&>*]:opacity-50')}>
            <FolderIcon open={expanded} />
            <span className="truncate text-text">{node.name}</span>
          </span>
          {diffIgnored && diffIgnoredHint && <span className="ml-auto shrink-0 text-[11px] text-text-muted">ignored in diffs</span>}
        </button>
        {menu && (
          <TreeItemMenu
            path={node.path}
            position={menu}
            onClose={() => setMenu(null)}
            onFocusFolder={onExpandOnly ? () => onExpandOnly(node.path) : undefined}
          />
        )}
      </>
    );
  }

  return (
    <>
      <button
        className={cn(rowClass, active ? 'bg-selected' : menu ? 'bg-hover' : 'hover:bg-hover')}
        style={{ paddingLeft: paddingLeft + CHEVRON + 6 }}
        onClick={(event) => onFileClick(node.path, event)}
        onDoubleClick={onFileDoubleClick ? () => onFileDoubleClick(node.path) : undefined}
        title={diffIgnored ? `${node.path} (ignored in diffs by .diffityignore)` : node.path}
        onContextMenu={openMenu}
      >
        <IndentGuides depth={depth} />
        <FileIcon className={cn('w-3.5 h-3.5 shrink-0', active ? 'text-text-secondary' : 'text-text-muted', diffIgnored && 'opacity-50')} />
        <span className={cn('flex-1 min-w-0 truncate', active ? 'text-text font-medium' : 'text-text', reviewed && 'text-text-muted line-through decoration-text-muted/60', diffIgnored && 'opacity-50')}>
          {node.name}
        </span>
        {diffIgnored && diffIgnoredHint && <span className="shrink-0 text-[11px] text-text-muted">ignored in diffs</span>}
        <AgentReadingDot path={node.path} />
        <CommentCount count={threadCount} />
        {changedSinceViewed && <ChangedSinceViewedDot />}
        {node.file && <UncommittedMark path={node.path} />}
        {reviewed && <span className="text-added text-[11px] shrink-0" title="Viewed">&#10003;</span>}
        {fileStatus && <StatusLetter status={fileStatus} />}
      </button>
      {menu && (
        <TreeItemMenu
          path={node.path}
          isFile
          binary={!!node.file?.isBinary}
          deleted={fileStatus === 'deleted'}
          uncommitted={!!status}
          viewRef={menuRef}
          position={menu}
          onClose={() => setMenu(null)}
          onFocusFolder={onExpandOnly ? () => {
            const parts = node.path.split('/');
            onExpandOnly(parts.length > 1 ? parts.slice(0, -1).join('/') : '');
          } : undefined}
        />
      )}
    </>
  );
}

export function FileTreeItem(props: FileTreeItemProps) {
  const {
    node,
    depth,
    activeFile,
    reviewedFiles,
    dimmedFiles,
    parentIgnored = false,
    commentCountsByFile,
    statuses,
    expandedDirs,
    onToggleDir,
    onCollapseDir,
    onExpandOnly,
    onFileClick,
  } = props;
  const expanded = node.type === 'dir' && expandedDirs.has(node.path);
  const ignored = !!dimmedFiles?.has(node.path);

  return (
    <>
      <FileTreeRow
        node={node}
        depth={depth}
        active={activeFile === node.path}
        reviewed={reviewedFiles.has(node.path)}
        diffIgnored={ignored}
        diffIgnoredHint={!parentIgnored}
        threadCount={commentCountsByFile.get(node.path) ?? 0}
        status={statuses?.get(node.path)}
        expanded={expanded}
        onToggleDir={onToggleDir}
        onCollapseDir={onCollapseDir}
        onExpandOnly={onExpandOnly}
        onFileClick={onFileClick}
      />
      {expanded && node.children.map((child) => (
        <FileTreeItem
          key={child.path}
          node={child}
          depth={depth + 1}
          activeFile={activeFile}
          reviewedFiles={reviewedFiles}
          dimmedFiles={dimmedFiles}
          parentIgnored={ignored}
          commentCountsByFile={commentCountsByFile}
          statuses={statuses}
          expandedDirs={expandedDirs}
          onToggleDir={onToggleDir}
          onCollapseDir={onCollapseDir}
          onExpandOnly={onExpandOnly}
          onFileClick={onFileClick}
        />
      ))}
    </>
  );
}
