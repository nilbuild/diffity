import type { GitRef } from '../../lib/types';
import { cn } from '../../lib/cn';
import { GitBranchIcon, TagIcon } from '../../components/ui/icon';

interface Badge {
  key: string;
  label: string;
  remotes: string[];
  kind: GitRef['kind'];
  current: boolean;
}

function toBadges(refs: GitRef[]): Badge[] {
  const badges: Badge[] = [];
  const locals = new Map<string, Badge>();
  for (const ref of refs) {
    if (ref.kind !== 'branch') {
      continue;
    }
    const badge: Badge = { key: `b:${ref.name}`, label: ref.name, remotes: [], kind: 'branch', current: !!ref.current };
    locals.set(ref.name, badge);
    badges.push(badge);
  }
  for (const ref of refs) {
    if (ref.kind === 'remote') {
      const slash = ref.name.indexOf('/');
      const local = slash === -1 ? undefined : locals.get(ref.name.slice(slash + 1));
      if (local) {
        local.remotes.push(ref.name.slice(0, slash));
        continue;
      }
      badges.push({ key: `r:${ref.name}`, label: ref.name, remotes: [], kind: 'remote', current: false });
      continue;
    }
    if (ref.kind === 'tag') {
      badges.push({ key: `t:${ref.name}`, label: ref.name, remotes: [], kind: 'tag', current: false });
      continue;
    }
    if (ref.kind === 'head') {
      badges.unshift({ key: 'head', label: 'HEAD', remotes: [], kind: 'head', current: true });
    }
  }
  return badges.sort((a, b) => Number(b.current) - Number(a.current));
}

function badgeTitle(badge: Badge) {
  if (badge.kind === 'head') {
    return 'HEAD is detached here';
  }
  if (badge.kind === 'tag') {
    return `Tag ${badge.label}`;
  }
  if (badge.kind === 'remote') {
    return `Remote branch ${badge.label}`;
  }
  const where = badge.remotes.length > 0 ? `, also on ${badge.remotes.map((remote) => `${remote}/${badge.label}`).join(', ')}` : '';
  return `${badge.current ? 'Current branch' : 'Branch'} ${badge.label}${where}`;
}

function RefBadge(props: { badge: Badge }) {
  const { badge } = props;

  return (
    <span
      title={badgeTitle(badge)}
      className={cn(
        'inline-flex items-center gap-1 h-[18px] max-w-[180px] px-1.5 rounded-[5px] text-[11px] leading-4 font-medium shrink-0 border',
        badge.current && 'bg-accent/20 border-accent/50 text-accent font-semibold',
        !badge.current && badge.kind === 'branch' && 'bg-accent/8 border-accent/20 text-accent',
        badge.kind === 'remote' && 'bg-fill border-border text-text-secondary',
        badge.kind === 'tag' && 'bg-modified/10 border-modified/30 text-modified',
      )}
    >
      {badge.kind === 'tag' ? <TagIcon className="w-2.5 h-2.5 shrink-0 opacity-70" /> : <GitBranchIcon className="w-2.5 h-2.5 shrink-0 opacity-70" />}
      <span className="truncate">{badge.label}</span>
      {badge.remotes.length > 0 && <span className="font-normal opacity-70 shrink-0">{badge.remotes.join(' ')}</span>}
    </span>
  );
}

export function RefBadges(props: { refs: GitRef[]; max?: number; className?: string }) {
  const { refs, max = 3, className } = props;
  if (refs.length === 0) {
    return null;
  }
  const badges = toBadges(refs);
  const shown = badges.slice(0, max);
  const hidden = badges.slice(max);

  return (
    <span className={cn('inline-flex items-center gap-1 min-w-0', className)}>
      {shown.map((badge) => <RefBadge key={badge.key} badge={badge} />)}
      {hidden.length > 0 && (
        <span title={hidden.map(badgeTitle).join('\n')} className="shrink-0 text-[11px] text-text-muted">+{hidden.length}</span>
      )}
    </span>
  );
}
