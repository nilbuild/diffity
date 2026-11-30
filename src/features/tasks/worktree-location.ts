import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { toast } from 'sonner';
import * as tauri from '../../lib/tauri';
import type { Task } from '../../lib/types';

export function copyWorktreePath(task: Task) {
  void navigator.clipboard.writeText(task.path).then(() => toast.success('Copied the path'));
}

export function openWorktreeInEditor(task: Task) {
  tauri.openInEditor(task.path, '', null).catch((error) => toast.error('Could not open the editor', { description: tauri.errorMessage(error) }));
}

export function openWorktreeInTerminal(task: Task) {
  tauri.openInTerminal(task.path).catch((error) => toast.error('Could not open a terminal', { description: tauri.errorMessage(error) }));
}

export function revealWorktree(task: Task) {
  revealItemInDir(task.path).catch(() => undefined);
}
