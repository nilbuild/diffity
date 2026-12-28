import { useCurrentViewRef } from '../../hooks/use-current-view';
import { UncommittedRing, useShownUncommittedState } from '../layout/diff-context-bar';

const TITLE = 'Has uncommitted changes';

export function UncommittedMark(props: { path: string }) {
  const shown = useShownUncommittedState(useCurrentViewRef());

  if (shown.all || !shown.paths.has(props.path)) {
    return null;
  }
  return (
    <span className="shrink-0 flex items-center" title={TITLE} aria-label={TITLE}>
      <UncommittedRing />
    </span>
  );
}
