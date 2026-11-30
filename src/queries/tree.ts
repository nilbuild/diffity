import { queryOptions } from '@tanstack/react-query';
import { fetchTreePaths, fetchTreeEntries, fetchTreeInfo, fetchTreeFileContent } from '../lib/api';

export function treePathsOptions(pr: number | null = null) {
  return queryOptions({
    queryKey: ['tree-paths', pr],
    queryFn: () => fetchTreePaths(pr),
    staleTime: pr === null ? 60_000 : Infinity,
  });
}

export function treeEntriesOptions(dirPath?: string, pr: number | null = null) {
  return queryOptions({
    queryKey: ['tree-entries', dirPath ?? null, pr],
    queryFn: () => fetchTreeEntries(dirPath, pr),
    staleTime: pr === null ? 30_000 : Infinity,
  });
}

export function treeInfoOptions() {
  return queryOptions({
    queryKey: ['tree-info'],
    queryFn: () => fetchTreeInfo(),
    staleTime: 60_000,
  });
}

export function treeFileContentOptions(filePath: string, pr: number | null = null) {
  return queryOptions({
    queryKey: ['tree-file-content', filePath, pr],
    queryFn: () => fetchTreeFileContent(filePath, pr),
    staleTime: pr === null ? 30_000 : Infinity,
  });
}
