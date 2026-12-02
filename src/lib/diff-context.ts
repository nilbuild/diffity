import { create } from 'zustand';
import { queryClient } from './query-client';

export const CONTEXT_LINE_STEPS = [3, 5, 10, 25] as const;
export const DEFAULT_CONTEXT_LINES = 3;

const KEY = 'diffity-context-lines';

interface DiffContextState {
  lines: number;
}

function read(): number {
  try {
    const value = Number(localStorage.getItem(KEY));
    return (CONTEXT_LINE_STEPS as readonly number[]).includes(value) ? value : DEFAULT_CONTEXT_LINES;
  } catch {
    return DEFAULT_CONTEXT_LINES;
  }
}

export const useDiffContext = create<DiffContextState>(() => ({ lines: read() }));

function apply(lines: number) {
  if (useDiffContext.getState().lines === lines) {
    return;
  }
  useDiffContext.setState({ lines });
  void queryClient.invalidateQueries({ queryKey: ['repo-threads'] });
}

function write(lines: number) {
  try {
    localStorage.setItem(KEY, String(lines));
  } catch {
    return;
  }
}

export function setContextLines(lines: number) {
  write(lines);
  apply(lines);
}

if (typeof window !== 'undefined') {
  window.addEventListener('storage', (event) => {
    if (event.key !== KEY) {
      return;
    }
    apply(read());
  });
}
