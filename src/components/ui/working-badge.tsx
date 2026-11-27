import { Spinner } from '../icons/spinner';

export function WorkingBadge(props: { label: string }) {
  const { label } = props;

  return (
    <span className="shrink-0 inline-flex items-center gap-1.5 h-5 px-2 rounded-full bg-claude/10 text-[11px] font-medium text-claude">
      <Spinner className="w-3 h-3" />
      {label}
    </span>
  );
}
