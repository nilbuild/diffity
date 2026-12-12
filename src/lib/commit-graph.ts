export interface GraphEdge {
  from: number;
  to: number;
  lane: number;
  through?: boolean;
}

export interface GraphRow {
  column: number;
  color: number;
  top: GraphEdge[];
  bottom: GraphEdge[];
  merge: boolean;
}

export interface CommitGraph {
  rows: GraphRow[];
  width: number;
}

interface GraphCommit {
  hash: string;
  parents: string[];
}

function freeSlot(lanes: (string | null)[], from = 0) {
  for (let index = from; index < lanes.length; index++) {
    if (lanes[index] === null) {
      return index;
    }
  }
  return lanes.length;
}

function trim(lanes: (string | null)[]) {
  while (lanes.length > 0 && lanes[lanes.length - 1] === null) {
    lanes.pop();
  }
}

export function buildCommitGraph(commits: GraphCommit[]): CommitGraph {
  const rows: GraphRow[] = [];
  let lanes: (string | null)[] = [];
  const colors: number[] = [];
  let nextColor = 0;
  let width = 0;

  for (const commit of commits) {
    const before = lanes;
    let column = before.indexOf(commit.hash);
    if (column === -1) {
      column = freeSlot(before);
      colors[column] = nextColor++;
    }
    const color = colors[column];
    const after = [...before];
    for (let index = 0; index < after.length; index++) {
      if (after[index] === commit.hash) {
        after[index] = null;
      }
    }
    const [first, ...rest] = commit.parents;
    if (first !== undefined) {
      after[column] = first;
    }
    for (const parent of rest) {
      if (after.includes(parent)) {
        continue;
      }
      const slot = freeSlot(after, column + 1);
      after[slot] = parent;
      colors[slot] = nextColor++;
    }
    trim(after);

    const top: GraphEdge[] = [];
    for (let index = 0; index < before.length; index++) {
      const hash = before[index];
      if (hash === null) {
        continue;
      }
      if (hash === commit.hash) {
        top.push({ from: index, to: column, lane: colors[index] });
        continue;
      }
      const to = after[index] === hash ? index : after.indexOf(hash);
      top.push({ from: index, to: to === -1 ? index : to, lane: colors[index], through: true });
    }

    const bottom: GraphEdge[] = [];
    for (const parent of commit.parents) {
      const to = parent === first ? column : after.indexOf(parent);
      if (to === -1) {
        continue;
      }
      bottom.push({ from: column, to, lane: parent === first ? color : colors[to] });
    }

    rows.push({ column, color, top, bottom, merge: commit.parents.length > 1 });
    width = Math.max(width, before.length, after.length, column + 1);
    lanes = after;
  }

  return { rows, width };
}
