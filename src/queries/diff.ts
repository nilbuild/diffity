import { queryOptions } from '@tanstack/react-query';
import type { DiffFile } from '@/lib/diff-parser';
import { fetchDiff, fetchFilePatch } from '../lib/api';
import { getFilePath } from '../lib/diff-utils';
import { DEFAULT_CONTEXT_LINES } from '../lib/diff-context';

export function diffOptions(hideWhitespace: boolean, ref?: string, showIgnored = false, contextLines = DEFAULT_CONTEXT_LINES) {
  return queryOptions({
    queryKey: ['diff', hideWhitespace, ref ?? null, showIgnored, contextLines],
    queryFn: () => fetchDiff(hideWhitespace, ref, showIgnored, contextLines),
  });
}

/** The hunks of a file the backend sent without them (`patchOmitted`). */
export function filePatchOptions(file: DiffFile, hideWhitespace: boolean, ref?: string, contextLines = DEFAULT_CONTEXT_LINES) {
  return queryOptions({
    queryKey: ['diff', 'file-patch', ref ?? 'work', hideWhitespace, contextLines, getFilePath(file), file.additions, file.deletions],
    queryFn: () => fetchFilePatch(file, hideWhitespace, ref, contextLines),
    staleTime: Infinity,
  });
}
