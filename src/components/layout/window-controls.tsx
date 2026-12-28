import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { cn } from '../../lib/cn';
import { isLinux, isTauri } from '../../lib/platform';
import { BUTTON_LAYOUT_EVENT, parseButtonLayout, type WindowButton } from '../../lib/window-buttons';

export const drawsWindowControls = isTauri && isLinux;

type Side = 'start' | 'end';

function useWindowState() {
  const [focused, setFocused] = useState(true);
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const current = getCurrentWindow();
    const unlisteners = [
      current.onFocusChanged((event) => setFocused(event.payload)),
      current.onResized(() => {
        current.isMaximized().then(setMaximized).catch(() => undefined);
      }),
    ];
    current.isFocused().then(setFocused).catch(() => undefined);
    current.isMaximized().then(setMaximized).catch(() => undefined);
    return () => {
      for (const unlisten of unlisteners) {
        void unlisten.then((fn) => fn());
      }
    };
  }, []);

  return { focused, maximized };
}

function useButtonLayout() {
  const [layout, setLayout] = useState(() => parseButtonLayout(null));

  useEffect(() => {
    invoke<string>('window_button_layout')
      .then((value) => setLayout(parseButtonLayout(value)))
      .catch(() => undefined);
    const unlisten = listen<string>(BUTTON_LAYOUT_EVENT, (event) => setLayout(parseButtonLayout(event.payload)));
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  return layout;
}

function useQuitShortcut() {
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (!event.ctrlKey || event.shiftKey || event.altKey || event.metaKey || event.key.toLowerCase() !== 'q') {
        return;
      }
      event.preventDefault();
      invoke('quit_app').catch(() => undefined);
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, []);
}

function useReservedWidth(side: Side, count: number) {
  const ref = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) {
      return;
    }
    const root = document.documentElement;
    const property = `--window-controls-${side}`;
    const attribute = `data-window-controls-${side}`;
    root.style.setProperty(property, `${el.offsetWidth}px`);
    root.setAttribute(attribute, '');
    return () => {
      root.style.removeProperty(property);
      root.removeAttribute(attribute);
    };
  }, [side, count]);

  return ref;
}

function ButtonIcon(props: { button: WindowButton; maximized: boolean }) {
  const { button, maximized } = props;

  if (button === 'close') {
    return (
      <svg viewBox="0 0 16 16" aria-hidden>
        <path d="M4.75 4.75l6.5 6.5M11.25 4.75l-6.5 6.5" />
      </svg>
    );
  }
  if (button === 'minimize') {
    return (
      <svg viewBox="0 0 16 16" aria-hidden>
        <path d="M4.5 10.75h7" />
      </svg>
    );
  }
  if (maximized) {
    return (
      <svg viewBox="0 0 16 16" aria-hidden>
        <rect x="4.25" y="6.25" width="5.5" height="5.5" rx="1" />
        <path d="M6.25 4.25h4.5a1 1 0 0 1 1 1v4.5" />
      </svg>
    );
  }
  return (
    <svg viewBox="0 0 16 16" aria-hidden>
      <rect x="4.25" y="4.25" width="7.5" height="7.5" rx="1.25" />
    </svg>
  );
}

function ButtonCluster(props: { side: Side; buttons: WindowButton[]; focused: boolean; maximized: boolean }) {
  const { side, buttons, focused, maximized } = props;
  const ref = useReservedWidth(side, buttons.length);
  const current = getCurrentWindow();
  const labels: Record<WindowButton, string> = { minimize: 'Minimise', maximize: maximized ? 'Restore' : 'Maximise', close: 'Close' };
  const actions: Record<WindowButton, () => void> = {
    minimize: () => void current.minimize(),
    maximize: () => void current.toggleMaximize(),
    close: () => void current.close(),
  };

  return (
    <div
      ref={ref}
      className={cn(
        'window-buttons fixed top-0 z-[200] flex items-center gap-2.5 h-11 px-2.5',
        side === 'start' ? 'left-0' : 'right-0',
        !focused && 'window-buttons-blurred',
      )}
    >
      {buttons.map((button) => (
        <button key={button} type="button" aria-label={labels[button]} title={labels[button]} className="window-button" onClick={actions[button]}>
          <ButtonIcon button={button} maximized={maximized} />
        </button>
      ))}
    </div>
  );
}

function useDrawnMarker() {
  useLayoutEffect(() => {
    const root = document.documentElement;
    root.setAttribute('data-window-controls', '');
    return () => root.removeAttribute('data-window-controls');
  }, []);
}

function WindowButtons() {
  const { focused, maximized } = useWindowState();
  const layout = useButtonLayout();
  useQuitShortcut();
  useDrawnMarker();

  return (
    <>
      {layout.start.length > 0 && <ButtonCluster side="start" buttons={layout.start} focused={focused} maximized={maximized} />}
      {layout.end.length > 0 && <ButtonCluster side="end" buttons={layout.end} focused={focused} maximized={maximized} />}
    </>
  );
}

export function WindowControls() {
  if (!drawsWindowControls) {
    return null;
  }
  return <WindowButtons />;
}
