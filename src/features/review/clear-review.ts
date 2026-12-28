import { toast } from 'sonner';
import * as tauri from '../../lib/tauri';
import { queryClient } from '../../lib/query-client';
import type { ClearedReview } from '../../lib/types';
import { plural } from './review-candidates';

const UNDO_DURATION = 10000;

function refresh(sessionId: string) {
  queryClient.invalidateQueries({ queryKey: ['threads'] });
  queryClient.invalidateQueries({ queryKey: ['repo-threads'] });
  queryClient.invalidateQueries({ queryKey: ['reviews'] });
  queryClient.invalidateQueries({ queryKey: ['viewed', sessionId] });
  queryClient.invalidateQueries({ queryKey: ['guide', sessionId] });
}

export function clearedSummary(cleared: ClearedReview): string {
  const parts: string[] = [];
  if (cleared.threads.length > 0) {
    parts.push(plural(cleared.threads.length, 'comment'));
  }
  if (cleared.viewed.length > 0) {
    parts.push(plural(cleared.viewed.length, 'viewed mark'));
  }
  if (cleared.guide) {
    parts.push('the guide');
  }
  if (cleared.summaryDraft) {
    parts.push('the suggested summary');
  }
  if (parts.length < 2) {
    return parts.join('');
  }
  return `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`;
}

function isEmpty(cleared: ClearedReview): boolean {
  return cleared.threads.length === 0 && cleared.viewed.length === 0 && !cleared.guide && !cleared.summaryDraft;
}

async function undoClear(cleared: ClearedReview) {
  try {
    await tauri.restoreReview(cleared);
  } catch (error) {
    toast.error('Could not restore everything', { description: tauri.errorMessage(error) });
  } finally {
    refresh(cleared.sessionId);
  }
}

export async function clearReview(sessionId: string): Promise<ClearedReview | null> {
  let cleared: ClearedReview;
  try {
    cleared = await tauri.clearReview(sessionId);
  } catch (error) {
    toast.error('Could not clear the review', { description: tauri.errorMessage(error) });
    return null;
  } finally {
    refresh(sessionId);
  }
  if (isEmpty(cleared)) {
    toast('Nothing to clear', { id: `cleared-${sessionId}` });
    return cleared;
  }
  const onGitHub = cleared.threads.some((snapshot) => snapshot.thread.githubThreadId);
  const summary = clearedSummary(cleared);
  toast('Review cleared', {
    id: `cleared-${sessionId}`,
    description: onGitHub ? `${summary}. GitHub comments stay on GitHub and won’t sync back.` : summary,
    duration: UNDO_DURATION,
    action: { label: 'Undo', onClick: () => void undoClear(cleared) },
  });
  return cleared;
}
