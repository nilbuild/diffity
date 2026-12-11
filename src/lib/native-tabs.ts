import { useSyncExternalStore } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { isMac, isTauri } from './platform';

const nativeTabs = isTauri && isMac;

let showing = false;
const listeners = new Set<() => void>();

function set(value: boolean) {
  if (showing === value) {
    return;
  }
  showing = value;
  listeners.forEach((listener) => listener());
}

function switchTab(event: KeyboardEvent) {
  if (!showing || event.key !== 'Tab' || !event.ctrlKey || event.metaKey || event.altKey) {
    return;
  }
  event.preventDefault();
  event.stopPropagation();
  invoke('select_tab', { previous: event.shiftKey }).catch(() => undefined);
}

export function installNativeTabs() {
  if (!nativeTabs) {
    return;
  }
  invoke<boolean>('native_tabs_showing').then(set, () => undefined);
  getCurrentWebviewWindow()
    .listen<boolean>('native-tabs', (event) => set(event.payload))
    .catch(() => undefined);
  window.addEventListener('keydown', switchTab, true);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useNativeTabBar() {
  return useSyncExternalStore(subscribe, () => showing, () => false);
}
