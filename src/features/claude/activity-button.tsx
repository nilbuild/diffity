import { useEffect, type ReactNode } from 'react';
import { useLocation } from 'react-router';
import { useQueries } from '@tanstack/react-query';
import { cn } from '../../lib/cn';
import * as tauri from '../../lib/tauri';
import { getRepoPathOrNull } from '../../lib/api';
import { viewedPrNumber } from '../../lib/pr-ref';
import { goToGuide, goToThread } from '../../lib/thread-location';
import { repoBase } from '../../hooks/use-repo';
import { Popover, useMenu } from '../../components/ui/popover';
import { SparkleIcon } from '../../components/ui/icon';
import { Spinner } from '../../components/icons/spinner';
import { RepoBadge } from '../welcome/repo-badge';
import { parentPathOf, taskForPath, useAllTasks } from '../tasks/tasks';
import { viewedPrsKey } from '../pr/pr-checkout';
import { agentMeta } from './agents';
import { commentOf, openRunResult, runVerb, runViewLabel, showRun, useClaude, type ClaudeAction, type ClaudeRun } from './claude-runner';
import { showApproval } from './claude-approval-modal';
import { openClaudePanel } from './panel-store';
import { ago, formatElapsed, useNow } from './run-details';
import { actionTitle, clearFinished, dismissFinished, dropSeenFinished, finishedLabel, useFinishedRuns, type FinishedRun } from './agent-activity';

interface Props {
  tooltip: (title: string, detail: string) => ReactNode;
}

function baseName(path: string) {
  return path.split('/').filter(Boolean).pop() ?? path;
}

function goToProject(repoPath: string) {
  window.location.hash = `${repoBase(repoPath)}/overview`;
}

function openRun(run: ClaudeRun) {
  if (run.ref) {
    showRun(run);
    return;
  }
  goToProject(run.context.repoPath);
  if (!commentOf(run.action)) {
    openClaudePanel();
  }
}

function openFinished(item: FinishedRun) {
  dismissFinished(item.id);
  if (!item.ref) {
    goToProject(item.repoPath);
    openClaudePanel();
    return;
  }
  const threadId = commentOf(item.action);
  if (threadId) {
    goToThread(item.repoPath, { ref: item.ref, threadId });
    return;
  }
  if (item.action.kind === 'resolve' && item.threadIds.length > 0) {
    openRunResult(item.repoPath, item.ref, item.threadIds);
    return;
  }
  if (item.newThreadIds.length > 0) {
    openRunResult(item.repoPath, item.ref, item.newThreadIds);
    return;
  }
  if (item.action.kind === 'guide' && item.outcome === 'done') {
    goToGuide(item.repoPath, item.ref);
    return;
  }
  goToThread(item.repoPath, { ref: item.ref });
  if (item.conversation || item.outcome === 'failed' || item.action.kind === 'chat') {
    openClaudePanel();
  }
}

export function ActivityButton(props: Props) {
  const { tooltip } = props;
  const menu = useMenu();
  const location = useLocation();
  const tasks = useAllTasks();
  const runs = useClaude((state) => state.runs);
  const permissions = useClaude((state) => state.permissions);
  const finished = useFinishedRuns((state) => state.items);
  const now = useNow(menu.open);

  const prRepos = [...new Set(
    [...runs.map((run) => ({ path: run.context.repoPath, ref: run.ref })), ...finished.map((item) => ({ path: item.repoPath, ref: item.ref }))]
      .filter((item) => viewedPrNumber(item.ref) !== null)
      .map((item) => item.path),
  )];
  const prQueries = useQueries({
    queries: prRepos.map((path) => ({
      queryKey: viewedPrsKey(path),
      queryFn: () => tauri.listViewedPrs(path),
      staleTime: 30_000,
      retry: false,
    })),
  });

  const asking = new Set(permissions.map((permission) => permission.runId));
  const working = runs.filter((run) => !asking.has(run.id));
  const running = working.filter((run) => run.state === 'running');
  const queued = working.length - running.length;
  const current = getRepoPathOrNull();
  const currentProject = current ? parentPathOf(tasks, current) : null;
  const onlyHere = working.every((run) => parentPathOf(tasks, run.context.repoPath) === currentProject);
  const visible = permissions.length > 0 || finished.length > 0 || (working.length > 0 && !onlyHere);

  useEffect(() => {
    dropSeenFinished();
  }, [location]);

  useEffect(() => {
    const onFocus = () => dropSeenFinished();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, []);

  useEffect(() => {
    if (!visible && menu.open) {
      menu.close();
    }
  }, [visible, menu]);

  if (!visible) {
    return null;
  }

  const title = (repoPath: string, ref: string | null, action: ClaudeAction, conversation: boolean): string => {
    const task = taskForPath(tasks, repoPath);
    if (task) {
      return task.title;
    }
    if (!ref) {
      return actionTitle(action, conversation);
    }
    const number = viewedPrNumber(ref);
    if (number !== null) {
      const pr = prQueries[prRepos.indexOf(repoPath)]?.data?.find((item) => item.number === number);
      return pr ? `#${number} ${pr.title}` : `Pull request #${number}`;
    }
    return runViewLabel(repoPath, ref);
  };
  const close = (then: () => void) => () => {
    menu.close();
    then();
  };

  const parts = [
    permissions.length > 0 && `${permissions.length} waiting for approval`,
    running.length > 0 && `${running.length} working`,
    queued > 0 && `${queued} queued`,
    finished.length > 0 && `${finished.length} new result${finished.length === 1 ? '' : 's'}`,
  ].filter(Boolean).join(' · ');
  const count = permissions.length + finished.length;

  return (
    <div className="group relative w-full flex justify-center mb-1">
      <button
        ref={menu.anchorRef}
        onClick={menu.toggle}
        aria-label={`Agent activity: ${parts}`}
        aria-haspopup="menu"
        aria-expanded={menu.open}
        className={cn(
          'relative w-9 h-9 rounded-[10px] flex items-center justify-center hover:bg-hover transition-colors cursor-pointer',
          running.length > 0 ? 'text-claude' : 'text-text-secondary hover:text-text',
          menu.open && 'bg-hover',
        )}
      >
        {running.length > 0 ? <Spinner className="w-5 h-5" /> : <SparkleIcon size="xl" />}
        {count > 0 && (
          <span
            className={cn(
              'absolute -top-0.5 -right-0.5 min-w-4 h-4 px-1 rounded-full flex items-center justify-center text-[10px] font-semibold tabular-nums ring-2 ring-frame text-bg',
              permissions.length > 0 ? 'bg-modified' : 'bg-claude',
            )}
          >
            {count}
          </span>
        )}
      </button>
      {!menu.open && tooltip('Agent activity', parts)}
      <Popover open={menu.open} onClose={menu.close} anchorRef={menu.anchorRef} width={400}>
        <div className="px-2.5 pt-1.5 pb-1 text-[13px] font-medium text-text">Agent activity</div>
        {permissions.length > 0 && (
          <Section title="Waiting for approval">
            {permissions.map((permission) => {
              const run = runs.find((item) => item.id === permission.runId);
              const project = parentPathOf(tasks, permission.repoPath);
              return (
                <Row
                  key={permission.requestId}
                  path={project}
                  title={run ? title(permission.repoPath, run.ref, run.action, !!run.context.conversation) : baseName(project)}
                  meta={`${baseName(project)} · ${permission.title}`}
                  status={<span className="text-modified">Approve</span>}
                  onOpen={close(() => {
                    if (run) {
                      openRun(run);
                    } else {
                      goToProject(permission.repoPath);
                    }
                    showApproval(permission.requestId);
                  })}
                />
              );
            })}
          </Section>
        )}
        {working.length > 0 && (
          <Section title="Working">
            {working.map((run) => {
              const project = parentPathOf(tasks, run.context.repoPath);
              const name = agentMeta(run.agentId ?? 'claude').short;
              const elapsed = run.startedAt ? ` · ${formatElapsed(now - run.startedAt)}` : '';
              return (
                <Row
                  key={run.id}
                  path={project}
                  title={title(run.context.repoPath, run.ref, run.action, !!run.context.conversation)}
                  meta={`${baseName(project)} · ${name}${elapsed}`}
                  status={
                    run.state === 'queued' ? (
                      <span className="text-text-muted">Queued</span>
                    ) : (
                      <span className="inline-flex items-center gap-1.5 text-claude">
                        <Spinner className="w-3 h-3" />
                        {runVerb(run.action, !!run.context.conversation)}
                      </span>
                    )
                  }
                  onOpen={close(() => openRun(run))}
                />
              );
            })}
          </Section>
        )}
        {finished.length > 0 && (
          <Section
            title="New results"
            action={
              <button type="button" onClick={clearFinished} className="text-[11px] text-text-muted hover:text-text cursor-pointer">
                Clear
              </button>
            }
          >
            {finished.map((item) => {
              const project = parentPathOf(tasks, item.repoPath);
              const name = agentMeta(item.agentId ?? 'claude').short;
              return (
                <Row
                  key={item.id}
                  path={project}
                  title={title(item.repoPath, item.ref, item.action, item.conversation)}
                  meta={`${baseName(project)} · ${name} · ${ago(item.endedAt)}`}
                  status={<span className={item.outcome === 'failed' ? 'text-deleted' : 'text-text-secondary'}>{finishedLabel(item)}</span>}
                  onOpen={close(() => openFinished(item))}
                />
              );
            })}
          </Section>
        )}
      </Popover>
    </div>
  );
}

function Section(props: { title: string; action?: ReactNode; children: ReactNode }) {
  const { title, action, children } = props;

  return (
    <div className="pt-1">
      <div className="flex items-center justify-between px-2.5 pt-1.5 pb-1 text-[11px] font-medium text-text-muted">
        <span>{title}</span>
        {action}
      </div>
      {children}
    </div>
  );
}

function Row(props: { path: string; title: string; meta: string; status: ReactNode; onOpen: () => void }) {
  const { path, title, meta, status, onOpen } = props;

  return (
    <button
      type="button"
      role="menuitem"
      onClick={onOpen}
      className="flex items-center gap-2.5 w-full px-2.5 py-1.5 rounded-md text-left hover:bg-hover transition-colors cursor-pointer"
    >
      <RepoBadge name={baseName(path)} path={path} className="w-5 h-5 shrink-0 rounded-[5px] text-[9px]" />
      <span className="flex-1 min-w-0 flex flex-col">
        <span className="truncate text-[13px] text-text">{title}</span>
        <span className="truncate text-[11px] text-text-muted">{meta}</span>
      </span>
      <span className="shrink-0 max-w-[140px] truncate text-[11.5px] font-medium">{status}</span>
    </button>
  );
}
