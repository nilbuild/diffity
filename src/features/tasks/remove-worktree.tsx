import { prWords } from '../../lib/repo-forge';
import { useState } from 'react';
import type { Task } from '../../lib/types';
import { ConfirmDialog } from '../../components/ui/confirm-dialog';
import { removeWorktreeMessage, tryArchive, unsavedMessage, useArchiveCommand, usePrWorktreeInfo } from './tasks';

export function UnsavedWorktreeDialog(props: { task: Task; count: string; confirmLabel?: string; onCancel: () => void; onConfirm: () => void }) {
  const { task, count, confirmLabel = 'Remove anyway', onCancel, onConfirm } = props;
  const { data: status } = usePrWorktreeInfo(task);

  return (
    <ConfirmDialog
      title={`${prWords().sigil}${task.prNumber} has unpushed edits`}
      message={unsavedMessage(count, status?.localBranch ?? task.branch)}
      confirmLabel={confirmLabel}
      onCancel={onCancel}
      onConfirm={onConfirm}
    />
  );
}

export function RemoveWorktreeDialog(props: { task: Task; onClose: () => void; onRemoved?: () => void }) {
  const { task, onClose, onRemoved } = props;
  const archiveCommand = useArchiveCommand(task.repoPath);
  const [unsaved, setUnsaved] = useState<string | null>(null);

  const remove = async (force: boolean) => {
    const result = await tryArchive(task, { force });
    if (result.status === 'unsaved') {
      setUnsaved(result.count);
      return;
    }
    onClose();
    if (result.status === 'done') {
      onRemoved?.();
    }
  };

  if (unsaved !== null) {
    return <UnsavedWorktreeDialog task={task} count={unsaved} onCancel={onClose} onConfirm={() => void remove(true)} />;
  }

  return (
    <ConfirmDialog
      title={`Remove the worktree for ${prWords().sigil}${task.prNumber}?`}
      message={removeWorktreeMessage(task, archiveCommand)}
      confirmLabel="Remove"
      onCancel={onClose}
      onConfirm={() => void remove(false)}
    />
  );
}
