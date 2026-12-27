import { useEffect, useMemo, useRef } from 'react';
import type { CommentThread } from '../components/comments/types';
import { holdPositions, linePositions, type LinePositions } from '../lib/thread-views';

export function useHeldPositions(threads: CommentThread[], isStale: boolean): CommentThread[] {
  const held = useRef<LinePositions>(new Map());

  useEffect(() => {
    if (isStale) {
      return;
    }
    held.current = linePositions(threads);
  }, [threads, isStale]);

  return useMemo(() => (isStale ? holdPositions(threads, held.current) : threads), [threads, isStale]);
}
