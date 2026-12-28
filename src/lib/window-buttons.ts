export type WindowButton = 'minimize' | 'maximize' | 'close';

export interface ButtonLayout {
  start: WindowButton[];
  end: WindowButton[];
}

export const BUTTON_LAYOUT_EVENT = 'window-button-layout';

const DEFAULT_LAYOUT = ':minimize,maximize,close';
const BUTTONS: WindowButton[] = ['minimize', 'maximize', 'close'];

function isButton(name: string): name is WindowButton {
  return (BUTTONS as string[]).includes(name);
}

function buttonsIn(side: string, taken: Set<WindowButton>) {
  const buttons: WindowButton[] = [];
  for (const name of side.split(',').map((part) => part.trim())) {
    if (!isButton(name) || taken.has(name)) {
      continue;
    }
    taken.add(name);
    buttons.push(name);
  }
  return buttons;
}

export function parseButtonLayout(layout: string | null | undefined): ButtonLayout {
  const source = layout?.trim() ? layout.trim() : DEFAULT_LAYOUT;
  const [start, end = ''] = source.split(':');
  const taken = new Set<WindowButton>();
  return { start: buttonsIn(start, taken), end: buttonsIn(end, taken) };
}
