import { useQuery } from '@tanstack/react-query';
import { toast } from 'sonner';
import * as tauri from '../../lib/tauri';
import { queryClient } from '../../lib/query-client';
import type { SummaryDraft } from '../../lib/types';

const summaryKey = (sessionId: string | null) => ['reviews', sessionId, 'summary-draft'];

export function appendSummary(current: string, suggestion: string): string {
  const typed = current.trimEnd();
  return typed ? `${typed}\n\n${suggestion}` : suggestion;
}

export function useSummaryDraft(sessionId: string | null): SummaryDraft | null {
  const { data } = useQuery({
    queryKey: summaryKey(sessionId),
    queryFn: () => tauri.getSummaryDraft(sessionId ?? ''),
    enabled: sessionId !== null,
  });
  return data ?? null;
}

export function dropSummaryDraft(draft: SummaryDraft) {
  queryClient.setQueryData(summaryKey(draft.sessionId), null);
  tauri.deleteSummaryDraft(draft.sessionId, draft.createdAt).catch((error) => {
    void queryClient.invalidateQueries({ queryKey: summaryKey(draft.sessionId) });
    toast.error('Could not remove the suggested summary', { description: tauri.errorMessage(error) });
  });
}
