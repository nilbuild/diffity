import type { GraphRow } from '../../lib/commit-graph';

const GRAPH_PAD = 10;
const MAX_LANES = 20;

const LANE_COLORS = ['#4c8fd6', '#d8892f', '#4fa66a', '#a77bd6', '#d0608f', '#3ea3a8', '#c9a227', '#d46a5c'];

export interface GraphLayout {
  lane: number;
  lanes: number;
  width: number;
}

export function graphLayout(width: number): GraphLayout {
  const lanes = Math.min(Math.max(width, 1), MAX_LANES);
  const lane = 12;
  return { lane, lanes, width: GRAPH_PAD * 2 + (lanes - 1) * lane };
}

function laneColor(lane: number) {
  return LANE_COLORS[lane % LANE_COLORS.length];
}

function edgePath(fromX: number, fromY: number, toX: number, toY: number) {
  if (fromX === toX) {
    return `M${fromX} ${fromY}L${toX} ${toY}`;
  }
  const midY = (fromY + toY) / 2;
  return `M${fromX} ${fromY}C${fromX} ${midY} ${toX} ${midY} ${toX} ${toY}`;
}

export function GraphCell(props: { row: GraphRow; layout: GraphLayout; height: number; head: boolean; work?: boolean }) {
  const { row, layout, height, head, work = false } = props;
  const last = layout.lanes - 1;
  const laneX = (index: number) => GRAPH_PAD + Math.min(index, last) * layout.lane;
  const hidden = (from: number, to: number) => from > last && to > last;
  const mid = height / 2;
  const x = laneX(row.column);
  const color = laneColor(row.color);
  const overflow = row.column > last;

  return (
    <svg width={layout.width} height={height} className="shrink-0 block overflow-hidden" aria-hidden>
      <g fill="none" strokeWidth={1.75} strokeLinecap="round">
        {row.top.map((edge, index) => {
          if (hidden(edge.from, edge.to)) {
            return null;
          }
          return <path key={`t${index}`} d={edgePath(laneX(edge.from), 0, laneX(edge.to), edge.through ? height : mid)} stroke={laneColor(edge.lane)} />;
        })}
        {row.bottom.map((edge, index) => {
          if (hidden(edge.from, edge.to)) {
            return null;
          }
          return <path key={`b${index}`} d={edgePath(laneX(edge.from), mid, laneX(edge.to), height)} stroke={laneColor(edge.lane)} strokeDasharray={work ? '2 3' : undefined} />;
        })}
      </g>
      <g opacity={overflow ? 0.55 : 1}>
        {head && <circle cx={x} cy={mid} r={6.5} fill="none" stroke={color} strokeWidth={1.5} />}
        {work && <circle cx={x} cy={mid} r={4} fill="var(--color-bg)" stroke={color} strokeWidth={1.5} strokeDasharray="2 2" />}
        {!work && row.merge && <circle cx={x} cy={mid} r={3.5} fill="var(--color-bg)" stroke={color} strokeWidth={1.75} />}
        {!work && !row.merge && <circle cx={x} cy={mid} r={4} fill={color} />}
      </g>
    </svg>
  );
}
