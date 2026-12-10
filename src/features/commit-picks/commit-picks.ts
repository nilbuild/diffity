import { create } from 'zustand';

export interface PickedCommit {
  hash: string;
  shortHash: string;
  message: string;
  parents: string[];
  date: string;
  additions: number;
  deletions: number;
}

export interface CommitRun {
  ref: string;
  commits: PickedCommit[];
}

interface PicksState {
  byRepo: Record<string, PickedCommit[]>;
  anchorByRepo: Record<string, string | null>;
}

export const useCommitPicks = create<PicksState>(() => ({ byRepo: {}, anchorByRepo: {} }));

const EMPTY: PickedCommit[] = [];

export function usePicked(repoPath: string): PickedCommit[] {
  return useCommitPicks((state) => state.byRepo[repoPath] ?? EMPTY);
}

function setPicks(repoPath: string, picks: PickedCommit[], anchor: string | null) {
  useCommitPicks.setState((state) => ({
    byRepo: { ...state.byRepo, [repoPath]: picks },
    anchorByRepo: { ...state.anchorByRepo, [repoPath]: anchor },
  }));
}

export function togglePick(repoPath: string, commit: PickedCommit) {
  const current = useCommitPicks.getState().byRepo[repoPath] ?? EMPTY;
  const picked = current.some((item) => item.hash === commit.hash);
  const next = picked ? current.filter((item) => item.hash !== commit.hash) : [...current, commit];
  setPicks(repoPath, next, commit.hash);
}

export function pickRange(repoPath: string, shown: PickedCommit[], commit: PickedCommit) {
  const state = useCommitPicks.getState();
  const current = state.byRepo[repoPath] ?? EMPTY;
  const anchor = state.anchorByRepo[repoPath] ?? null;
  const from = anchor ? shown.findIndex((item) => item.hash === anchor) : -1;
  const to = shown.findIndex((item) => item.hash === commit.hash);
  if (from === -1 || to === -1) {
    togglePick(repoPath, commit);
    return;
  }
  const span = shown.slice(Math.min(from, to), Math.max(from, to) + 1);
  const known = new Set(current.map((item) => item.hash));
  setPicks(repoPath, [...current, ...span.filter((item) => !known.has(item.hash))], commit.hash);
}

export function clearPicks(repoPath: string) {
  setPicks(repoPath, EMPTY, null);
}

export function commitRuns(picked: PickedCommit[]): CommitRun[] {
  const byHash = new Map(picked.map((commit) => [commit.hash, commit]));
  const childOf = new Set(picked.map((commit) => commit.parents[0]).filter((hash) => hash && byHash.has(hash)));
  const heads = picked.filter((commit) => !childOf.has(commit.hash)).sort((left, right) => Date.parse(right.date) - Date.parse(left.date));
  const used = new Set<string>();
  const runs: CommitRun[] = [];
  for (const head of heads) {
    const commits: PickedCommit[] = [];
    let current: PickedCommit | undefined = head;
    while (current && !used.has(current.hash)) {
      used.add(current.hash);
      commits.push(current);
      current = byHash.get(current.parents[0] ?? '');
    }
    const oldest = commits[commits.length - 1];
    runs.push({ ref: `${oldest.hash}~1..${head.hash}`, commits });
  }
  return runs;
}

export function runsParam(runs: CommitRun[]): string {
  return runs.map((run) => run.ref).join(',');
}

export function parseRunsParam(value: string | null): string[] {
  if (!value) {
    return [];
  }
  return value.split(',').filter((ref) => /^[0-9a-f]{7,40}~1\.\.[0-9a-f]{7,40}$/i.test(ref));
}
