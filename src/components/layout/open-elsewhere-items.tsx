import { clickModKey, hasNativeTabs } from '../../lib/platform';
import type { OpenIn } from '../../lib/window';
import { ExternalLinkIcon, PlusIcon } from '../ui/icon';
import { MenuItem } from '../ui/popover';

export function OpenElsewhereItems(props: { onOpen: (openIn: OpenIn) => void }) {
  const { onOpen } = props;

  if (!hasNativeTabs) {
    return <MenuItem icon={<ExternalLinkIcon size="sm" />} label="Open in new window" hint={`${clickModKey}-click`} onSelect={() => onOpen('window')} />;
  }

  return (
    <>
      <MenuItem icon={<PlusIcon size="sm" />} label="Open in new tab" hint={`${clickModKey}-click`} onSelect={() => onOpen('tab')} />
      <MenuItem icon={<ExternalLinkIcon size="sm" />} label="Open in new window" hint={`⌥${clickModKey}-click`} onSelect={() => onOpen('window')} />
    </>
  );
}
