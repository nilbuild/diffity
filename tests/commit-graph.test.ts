import { describe, expect, it } from 'vitest';
import { buildCommitGraph } from '../src/lib/commit-graph';

describe('buildCommitGraph', () => {
  it('keeps a linear history in one lane', () => {
    const graph = buildCommitGraph([
      { hash: 'c', parents: ['b'] },
      { hash: 'b', parents: ['a'] },
      { hash: 'a', parents: [] },
    ]);
    expect(graph.width).toBe(1);
    expect(graph.rows.map((row) => row.column)).toEqual([0, 0, 0]);
    expect(graph.rows[0].top).toEqual([]);
    expect(graph.rows[1].top).toEqual([{ from: 0, to: 0, lane: 0 }]);
    expect(graph.rows[2].bottom).toEqual([]);
  });

  it('opens a lane for a merged branch and closes it at the fork point', () => {
    const graph = buildCommitGraph([
      { hash: 'm', parents: ['a', 's'] },
      { hash: 's', parents: ['b'] },
      { hash: 'a', parents: ['b'] },
      { hash: 'b', parents: [] },
    ]);
    expect(graph.width).toBe(2);
    expect(graph.rows[0].merge).toBe(true);
    expect(graph.rows[0].bottom.map((edge) => edge.to)).toEqual([0, 1]);
    expect(graph.rows[1].column).toBe(1);
    expect(graph.rows[2].column).toBe(0);
    expect(graph.rows[2].top).toContainEqual({ from: 1, to: 1, lane: graph.rows[1].color, through: true });
    expect(graph.rows[1].bottom).toEqual([{ from: 1, to: 1, lane: graph.rows[1].color }]);
    expect(graph.rows[2].bottom).toEqual([{ from: 0, to: 0, lane: graph.rows[2].color }]);
    expect(graph.rows[3].top.map((edge) => [edge.from, edge.to])).toEqual([[0, 0], [1, 0]]);
  });

  it('gives unrelated branch tips their own lanes and reuses freed ones', () => {
    const graph = buildCommitGraph([
      { hash: 'x', parents: ['b'] },
      { hash: 'y', parents: ['a'] },
      { hash: 'b', parents: ['a'] },
      { hash: 'a', parents: [] },
      { hash: 'z', parents: [] },
    ]);
    expect(graph.rows.map((row) => row.column)).toEqual([0, 1, 0, 0, 0]);
    expect(graph.rows[4].top).toEqual([]);
  });
});
