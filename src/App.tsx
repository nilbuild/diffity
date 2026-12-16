import { useTerminalSettingsMenu } from './features/settings/terminal-pane';
import { useEffect } from 'react';
import { QueryClientProvider } from '@tanstack/react-query';
import { HashRouter, Navigate, Route, Routes } from 'react-router';
import { Toaster } from 'sonner';
import { openUrl } from './lib/tauri';
import { queryClient } from './lib/query-client';
import { isMac, isTauri } from './lib/platform';
import { DEFAULT_UI_SIZE, setUiSize, stepUiSize, useTypography } from './lib/typography';
import { WelcomePage } from './routes/welcome';
import { RepoLayout } from './routes/repo-layout';
import { DiffRoute } from './routes/diff';
import { TreeRoute } from './routes/tree';
import { OverviewRoute } from './routes/overview';
import { HistoryRoute } from './routes/history';
import { SettingsDialog } from './features/settings/settings-dialog';
import { QuickOpen, useQuickOpenShortcut } from './features/palette/quick-open';
import { ShortcutsSheet } from './components/layout/shortcuts-sheet';
import { TopProgress, hideStaticSplash } from './components/layout/skeleton';
import { WindowControls } from './components/layout/window-controls';
import { closeShortcuts, openSettings, openShortcuts, useUi } from './lib/ui-store';
import { useCheckForUpdatesMenu, useUpdateChecks } from './features/updates/use-update-checks';
import { FindHost } from './features/find/find-bar';
import { WhatsNewDialog } from './features/whats-new/whats-new-dialog';
import { useWhatsNew } from './features/whats-new/use-whats-new';
import { useOpenLinks } from './features/open-links/use-open-links';
import { useTaskEvents } from './features/tasks/tasks';
import { usePanel } from './features/claude/panel-store';
import { usePanelWidths } from './hooks/use-resizable-width';
import { SIDE_PANEL_WIDTH } from './components/layout/side-panel';

function isTyping(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el) {
    return false;
  }
  return el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT' || el.isContentEditable;
}

function useGlobalShortcuts() {
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && event.key === ',') {
        event.preventDefault();
        openSettings();
        return;
      }
      if ((isMac ? event.metaKey : event.ctrlKey) && !event.altKey) {
        const { uiSize } = useTypography.getState();
        if (event.key === '+' || event.key === '=') {
          event.preventDefault();
          setUiSize(stepUiSize(uiSize, 1));
          return;
        }
        if (event.key === '-' && !event.shiftKey) {
          event.preventDefault();
          setUiSize(stepUiSize(uiSize, -1));
          return;
        }
        if (event.key === '0' && !event.shiftKey) {
          event.preventDefault();
          setUiSize(DEFAULT_UI_SIZE);
          return;
        }
      }
      if (event.key === '?' && !isTyping(event.target)) {
        event.preventDefault();
        openShortcuts();
      }
    };
    window.addEventListener('keydown', handler);
    return () => window.removeEventListener('keydown', handler);
  }, []);
}

function GlobalShortcutModal() {
  const open = useUi((state) => state.shortcutsOpen);
  if (!open) {
    return null;
  }
  return <ShortcutsSheet onClose={closeShortcuts} />;
}

function useExternalLinks() {
  useEffect(() => {
    if (!isTauri) {
      return;
    }
    const handler = (event: MouseEvent) => {
      const anchor = (event.target as HTMLElement | null)?.closest?.('a');
      const href = anchor?.getAttribute('href');
      if (!href || !/^https?:\/\//.test(href)) {
        return;
      }
      event.preventDefault();
      void openUrl(href);
    };
    document.addEventListener('click', handler);
    return () => document.removeEventListener('click', handler);
  }, []);
}

function OpenLinksHost() {
  useOpenLinks();

  return null;
}

function QuickOpenHost() {
  useQuickOpenShortcut();

  return <QuickOpen />;
}


export function App() {
  const panelOpen = usePanel((state) => state.open);
  const commentsOpen = useUi((state) => state.commentsOpen);
  // Toasts sit beside the chat or comments panel, not over it, at whatever width it's dragged to.
  const sidePanelWidth = usePanelWidths((state) => state[SIDE_PANEL_WIDTH.storageKey]) ?? SIDE_PANEL_WIDTH.defaultWidth;
  useExternalLinks();
  useTaskEvents();
  useGlobalShortcuts();
  useUpdateChecks();
  useCheckForUpdatesMenu();
  useWhatsNew();
  useTerminalSettingsMenu();

  useEffect(() => {
    const timer = setTimeout(hideStaticSplash, 10_000);
    return () => clearTimeout(timer);
  }, []);

  return (
    <QueryClientProvider client={queryClient}>
      <HashRouter>
        <Routes>
          <Route path="/" element={<WelcomePage />} />
          <Route path="/r/:repo" element={<RepoLayout />}>
            <Route index element={<Navigate to="diff" replace />} />
            <Route path="diff" element={<DiffRoute />} />
            <Route path="tree" element={<TreeRoute />} />
            <Route path="overview" element={<OverviewRoute />} />
            <Route path="history" element={<HistoryRoute />} />
          </Route>
          <Route path="*" element={<Navigate to="/" replace />} />
        </Routes>
        <SettingsDialog />
        <WhatsNewDialog />
        <GlobalShortcutModal />
        <QuickOpenHost />
        <FindHost />
        <OpenLinksHost />
      </HashRouter>
      <TopProgress />
      <WindowControls />
      <Toaster
        position="bottom-right"
        offset={{ bottom: 40, right: panelOpen || commentsOpen ? sidePanelWidth + 16 : 16 }}
        gap={8}
        swipeDirections={['right']}
        toastOptions={{
          style: {
            background: 'var(--color-overlay)',
            color: 'var(--color-text)',
            border: '1px solid var(--color-overlay-border)',
            borderRadius: '10px',
            boxShadow: 'none',
            fontSize: '13px',
            fontFamily: 'var(--font-sans)',
            padding: '10px 12px',
          },
          classNames: {
            description: '!text-text-secondary !text-xs whitespace-pre-line break-words max-h-32 overflow-y-auto',
            actionButton: '!bg-raised !text-text !border !border-control-border hover:!bg-control-hover !h-6 !px-2 !rounded-md !text-xs !font-medium',
            cancelButton: '!bg-transparent !text-text-secondary !border !border-transparent hover:!bg-control-hover !h-6 !px-2 !rounded-md !text-xs !font-medium',
          },
        }}
      />
    </QueryClientProvider>
  );
}
