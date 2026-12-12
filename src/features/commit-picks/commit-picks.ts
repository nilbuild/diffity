import { repoBase } from '../../hooks/use-repo';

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

export function parseRunsParam(value: string | null): string[] {
  if (!value) {
    return [];
  }
  return value.split(',').filter((ref) => /^[0-9a-f]{7,40}~1\.\.[0-9a-f]{7,40}$/i.test(ref));
}

export function openRuns(navigate: (to: string) => void, repoPath: string, refs: string[], ref: string) {
  const runs = refs.length > 1 ? `&runs=${encodeURIComponent(refs.join(','))}` : '';
  navigate(`${repoBase(repoPath)}/diff?ref=${encodeURIComponent(ref)}${runs}`);
}
