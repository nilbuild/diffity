import { beforeEach, describe, expect, it } from 'vitest';
import { clearPicks, commitRuns, parseRunsParam, pickRange, runsParam, togglePick, useCommitPicks, type PickedCommit } from '../src/features/commit-picks/commit-picks';

const hash = (name: string) => name.repeat(40).slice(0, 40);

function commit(name: string, parent: string | null, hour: number, extraParent?: string): PickedCommit {
  const parents = parent ? [hash(parent)] : [];
  if (extraParent) {
    parents.push(hash(extraParent));
  }
  return { hash: hash(name), shortHash: hash(name).slice(0, 7), message: name, parents, date: `2026-12-10T${String(hour).padStart(2, '0')}:00:00Z`, additions: 1, deletions: 0 };
}

const a = commit('a', null, 1);
const b = commit('b', 'a', 2);
const c = commit('c', 'b', 3);
const d = commit('d', 'c', 4);
const e = commit('e', 'd', 5);

describe('commitRuns', () => {
  it('keeps back-to-back commits in one range', () => {
    const runs = commitRuns([e, d]);
    expect(runs).toHaveLength(1);
    expect(runs[0].ref).toBe(`${hash('d')}~1..${hash('e')}`);
    expect(runs[0].commits.map((item) => item.message)).toEqual(['e', 'd']);
  });

  it('splits at a gap, newest run first', () => {
    const runs = commitRuns([b, e, d]);
    expect(runs.map((run) => run.ref)).toEqual([`${hash('d')}~1..${hash('e')}`, `${hash('b')}~1..${hash('b')}`]);
  });

  it('uses the commit ref for a single pick', () => {
    expect(commitRuns([c])[0].ref).toBe(`${hash('c')}~1..${hash('c')}`);
  });

  it('handles the root commit', () => {
    expect(commitRuns([b, a])[0].ref).toBe(`${hash('a')}~1..${hash('b')}`);
  });

  it('follows first parents through a merge', () => {
    const side = commit('s', 'b', 3);
    const merge = commit('m', 'c', 6, 's');
    const runs = commitRuns([merge, c, side]);
    expect(runs.map((run) => run.commits.map((item) => item.message))).toEqual([['m', 'c'], ['s']]);
  });

  it('gives siblings of one parent their own runs', () => {
    const left = commit('l', 'b', 3);
    const right = commit('r', 'b', 4);
    const runs = commitRuns([left, right, b]);
    expect(runs.flatMap((run) => run.commits.map((item) => item.message)).sort()).toEqual(['b', 'l', 'r']);
    expect(runs).toHaveLength(2);
  });
});

describe('picking', () => {
  const repo = '/repo';
  const shown = [e, d, c, b, a];

  beforeEach(() => {
    clearPicks(repo);
  });

  it('toggles a commit', () => {
    togglePick(repo, c);
    expect(useCommitPicks.getState().byRepo[repo].map((item) => item.message)).toEqual(['c']);
    togglePick(repo, c);
    expect(useCommitPicks.getState().byRepo[repo]).toEqual([]);
  });

  it('picks a range from the last clicked commit', () => {
    togglePick(repo, e);
    pickRange(repo, shown, c);
    expect(useCommitPicks.getState().byRepo[repo].map((item) => item.message)).toEqual(['e', 'd', 'c']);
  });

  it('picks one commit when nothing was clicked before', () => {
    pickRange(repo, shown, b);
    expect(useCommitPicks.getState().byRepo[repo].map((item) => item.message)).toEqual(['b']);
  });
});

describe('runs param', () => {
  it('round-trips and drops anything that is not a commit range', () => {
    const runs = commitRuns([b, e, d]);
    expect(parseRunsParam(runsParam(runs))).toEqual(runs.map((run) => run.ref));
    expect(parseRunsParam('main..HEAD,work')).toEqual([]);
    expect(parseRunsParam(null)).toEqual([]);
  });
});
