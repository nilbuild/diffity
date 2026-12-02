import { useSuspenseQuery } from '@tanstack/react-query';
import { diffOptions } from '../queries/diff';

export function useDiff(hideWhitespace = false, ref?: string, showIgnored = false, contextLines?: number) {
  const { data, error } = useSuspenseQuery(diffOptions(hideWhitespace, ref, showIgnored, contextLines));

  return {
    data,
    error: error?.message ?? null,
  };
}
