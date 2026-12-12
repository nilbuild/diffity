import type { Commit, CommitDetails, DiffFileSummary, GitRef } from './types';

function sha(seed: number) {
  return `${(0x5eed000 + seed * 104729).toString(16).padStart(7, '0')}${'f'.repeat(33)}`;
}

function extra(seed: number, subject: string, author: string, parents: string[], date: string, refs: GitRef[] = []): Commit {
  const hash = sha(seed);
  return {
    sha: hash,
    shortSha: hash.slice(0, 7),
    subject,
    author,
    authorEmail: author === 'Jane Doe' ? 'jane@example.com' : 'sam@example.com',
    date,
    parents,
    filesChanged: (seed % 3) + 1,
    additions: (seed * 11) % 60 + 3,
    deletions: (seed * 5) % 20,
    refs,
  };
}

function between(a: Commit, b: Commit, t: number) {
  const start = new Date(a.date).getTime();
  const end = new Date(b.date).getTime();
  return new Date(start + (end - start) * t).toISOString();
}

export function createHistoryMock(line: Commit[]) {
  const head = line.map((commit) => ({ ...commit, parents: [...(commit.parents ?? [])], refs: [] as GitRef[] }));
  const side1 = extra(1, 'Handle exact 1 KB boundary in formatBytes', 'Sam Lee', [head[5].sha], between(head[5], head[4], 0.5));
  const side0 = extra(2, 'Cover formatBytes edge cases with tests', 'Sam Lee', [side1.sha], between(head[3], head[2], 0.5), [
    { kind: 'remote', name: 'origin/fix/bytes' },
  ]);
  head[1] = { ...head[1], subject: 'Merge branch fix/bytes into feat/cache', parents: [head[2].sha, side0.sha], filesChanged: 0, additions: 0, deletions: 0 };
  const main1 = extra(3, 'Pin Node to 22 in CI', 'Jane Doe', [head[8].sha], between(head[8], head[7], 0.4));
  const main0 = extra(4, 'Release v0.4.0', 'Jane Doe', [main1.sha], between(head[1], head[0], 0.5), [
    { kind: 'branch', name: 'main' },
    { kind: 'remote', name: 'origin/main' },
    { kind: 'tag', name: 'v0.4.0' },
  ]);
  head[0].refs = [{ kind: 'branch', name: 'feat/cache', current: true }];
  head[2].refs = [{ kind: 'remote', name: 'origin/feat/cache' }];
  head[12].refs = [{ kind: 'tag', name: 'v0.3.0' }];
  head[30].refs = [{ kind: 'tag', name: 'v0.2.0' }];

  const everything = [...head, side0, side1, main0, main1].sort((a, b) => b.date.localeCompare(a.date));
  const reachable = new Set<string>();
  const stack = [head[0].sha];
  const bySha = new Map(everything.map((commit) => [commit.sha, commit]));
  while (stack.length > 0) {
    const next = stack.pop()!;
    if (reachable.has(next)) {
      continue;
    }
    reachable.add(next);
    stack.push(...(bySha.get(next)?.parents ?? []));
  }
  const onHead = everything.filter((commit) => reachable.has(commit.sha));

  return {
    find(prefix: string) {
      return everything.find((commit) => commit.sha.startsWith(prefix.toLowerCase())) ?? null;
    },
    list(all: boolean, skip: number, count: number, search: string, path: string) {
      const source = all ? everything : onHead;
      const term = search.trim().toLowerCase();
      const matches = term
        ? source.filter((commit) => commit.subject.toLowerCase().includes(term) || commit.author.toLowerCase().includes(term) || commit.sha.startsWith(term))
        : source;
      const touched = path ? matches.filter((commit) => (commit.parents?.length ?? 0) < 2 && (commit.additions + path.length) % 3 === 0) : matches;
      return touched.slice(skip, skip + count);
    },
    containing(target: string): GitRef[] {
      const found: GitRef[] = [];
      for (const tip of everything.filter((commit) => (commit.refs?.length ?? 0) > 0)) {
        const seen = new Set<string>();
        const stack = [tip.sha];
        while (stack.length > 0) {
          const next = stack.pop()!;
          if (seen.has(next)) {
            continue;
          }
          seen.add(next);
          stack.push(...(bySha.get(next)?.parents ?? []));
        }
        if (seen.has(target)) {
          found.push(...(tip.refs ?? []));
        }
      }
      return found;
    },
    details(prefix: string, files: DiffFileSummary[]): CommitDetails {
      const commit = this.find(prefix);
      if (!commit) {
        throw { code: 'invalid_ref', message: `no commit ${prefix}` };
      }
      const merge = (commit.parents?.length ?? 0) > 1;
      return {
        sha: commit.sha,
        body: merge
          ? commit.subject
          : `${commit.subject}\n\nKeeps the cache honest when a file changes on disk: entries now carry the mtime they were read at,\nand a stale entry is dropped on the next request instead of being served.\n\n- Adds a size cap so a large asset never evicts everything else\n- Logs evictions at debug level`,
        committer: commit.author,
        committerEmail: commit.authorEmail,
        committerDate: commit.date,
        files: merge ? files.slice(0, 2) : files.slice(0, (commit.filesChanged % files.length) + 1),
        hiddenFiles: 0,
      };
    },
  };
}
