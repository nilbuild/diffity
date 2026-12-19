import { useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from 'react';
import { useQuery } from '@tanstack/react-query';
import { create } from 'zustand';
import { cn } from '../../lib/cn';
import { getRepoPath, parseCommitRef } from '../../lib/api';
import * as tauri from '../../lib/tauri';
import { diffOptions } from '../../queries/diff';
import { getFilePath } from '../../lib/diff-utils';
import { modKey } from '../../lib/platform';
import { Popover } from '../../components/ui/popover';
import { buttonClaudeSolid, buttonGhost, inputField } from '../../components/ui/button-styles';
import { ChevronDownIcon, SparkleIcon } from '../../components/ui/icon';
import { toast } from 'sonner';
import { enqueueClaude, useClaude, useRunInTheWay, waitLabel } from './claude-runner';
import { useEditTarget } from './edit-target';
import { ModelPicker } from './model-picker';
import { useRunPick, writeRepoPick, type RunPick } from './model-setting';
import { agentMeta } from './agents';
import { useDiffPr } from '../../hooks/use-repo-state';
import { prReviewRef } from '../../lib/pr-ref';
import { useRepoNav } from '../../hooks/use-repo';
import { prBaseFor, prRefFor } from '../../lib/pr-ref';
import { useCommitDetails } from '../../components/layout/diff-context-bar';
import { goToThread, viewLabel } from '../../lib/thread-location';
import { useCurrentViewRef } from '../../hooks/use-current-view';
import { askInChat } from './composer-state';
import { sameView } from './conversation';
import { FocusChips } from './review-focus-chips';
import { focusesForRepo, reviewRequest, useCustomFocuses } from './review-focuses';
import { clearDraft, draftKey, useDraft } from './agent-drafts';
import { MentionTextarea } from '../../components/comments/mention-textarea';
import { ReadableProjects } from '../groups/readable-projects';
import { KeyLabel } from '../../components/ui/key-label';
import { prWords } from '../../lib/repo-forge';

export { REVIEW_FOCUSES } from './review-focuses';

type Scope = 'all' | 'file' | 'glob';

/** Instructions that ask for edits rather than a review, e.g. "remove the debug logs": better sent as a chat message. */
export function readsAsChangeRequest(text: string): boolean {
  return /^\s*(?:please\s+|can you\s+|could you\s+)?(?:remove|delete|add|rename|fix|change|replace|refactor|update|move|rewrite|convert|implement|make|drop|clean up|extract|inline|format)\b/i.test(text);
}

const FOCUS_KEY = 'diffity-claude-focus:';

function readFocus(repoPath: string): string[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(FOCUS_KEY + repoPath) ?? '[]');
    return Array.isArray(parsed) ? parsed.filter((item): item is string => typeof item === 'string') : [];
  } catch {
    return [];
  }
}

function writeFocus(repoPath: string, focus: string[]) {
  try {
    localStorage.setItem(FOCUS_KEY + repoPath, JSON.stringify(focus));
  } catch {
    return;
  }
}

export function globToRegExp(glob: string): RegExp {
  let pattern = '';
  for (let index = 0; index < glob.length; index += 1) {
    const char = glob[index];
    if (char === '*' && glob[index + 1] === '*') {
      pattern += '.*';
      index += 1;
      if (glob[index + 1] === '/') {
        index += 1;
      }
      continue;
    }
    if (char === '*') {
      pattern += '[^/]*';
      continue;
    }
    if (char === '?') {
      pattern += '[^/]';
      continue;
    }
    pattern += char.replace(/[.+^${}()|[\]\\]/g, '\\$&');
  }
  const anchored = glob.includes('/') ? `^${pattern}$` : `(^|/)${pattern}$`;
  return new RegExp(anchored);
}

/** Lets other places (Home's row menus) open the popover on the diff toolbar for a ref. */
export const useAskClaudeRequest = create<{ ref: string | null }>(() => ({ ref: null }));

export function requestAskClaude(ref: string) {
  useAskClaudeRequest.setState({ ref });
}

/** What the agent will read, named plainly, so a commit or an old view is never mistaken for the pull request. */
function ReviewTarget(props: { diffRef: string; onClose: () => void }) {
  const { diffRef, onClose } = props;
  const nav = useRepoNav();
  const { details } = useDiffPr(diffRef);
  const commitSha = parseCommitRef(diffRef);
  const { data: commit } = useCommitDetails(commitSha);
  const pr = details?.pr ?? null;
  const prRef = pr ? prReviewRef(pr, !!details?.viewing) : null;
  const isPr = !!pr && (diffRef === prRef || diffRef === prBaseFor(pr));
  let label = viewLabel(diffRef);
  if (isPr && pr) {
    label = `${prWords().Pr} ${prWords().sigil}${pr.number} · ${pr.title}`;
  } else if (commitSha) {
    const subject = commit?.message.split('\n')[0];
    label = subject ? `Commit ${commitSha.slice(0, 7)} · ${subject}` : `Commit ${commitSha.slice(0, 7)}`;
  }
  const reviewPr = pr && !isPr ? () => {
    onClose();
    nav.toDiff(prRef ?? prRefFor(pr));
    requestAskClaude(prRef ?? prRefFor(pr));
  } : null;

  return (
    <div className="flex flex-col gap-1 text-xs">
      <div className="flex items-center gap-1.5 min-w-0">
        <span className="shrink-0 text-text-secondary">Reviews</span>
        <span className="min-w-0 truncate font-medium text-text" title={label}>{label}</span>
      </div>
      {reviewPr && pr && (
        <div className="flex items-center gap-1.5 min-w-0 text-text-muted">
          <span className="min-w-0 truncate">Only this view, not all of {prWords().pr} {prWords().sigil}{pr.number}.</span>
          <button type="button" onClick={reviewPr} className="shrink-0 text-text-secondary hover:text-text underline underline-offset-2 cursor-pointer">
            Review {prWords().sigil}{pr.number} instead
          </button>
        </div>
      )}
    </div>
  );
}

interface ReviewFormProps {
  diffRef: string;
  sessionId: string | null;
  focusedFile?: string | null;
  onStarted?: () => void;
  onClose: () => void;
  /** Shown inside the agent panel, which has its own header. */
  embedded?: boolean;
}

/** A review only leaves comments. */
export function ReviewForm(props: ReviewFormProps) {
  const { diffRef, sessionId, focusedFile, onStarted, onClose, embedded } = props;
  const repoPath = getRepoPath();
  const viewRef = useCurrentViewRef();
  const textKey = draftKey('instructions', repoPath, diffRef);
  const [text, setText] = useDraft(textKey);
  const [focus, setFocus] = useState<string[]>(() => readFocus(repoPath));
  const customFocuses = focusesForRepo(useCustomFocuses().all, repoPath);
  const [scope, setScope] = useState<Scope>('all');
  const [chosenFile, setChosenFile] = useState<string | null>(null);
  const [glob, setGlob] = useState('');
  const reviewPick = useRunPick('review', repoPath);
  const [picked, setPicked] = useState<RunPick | null>(null);
  const pick = picked ?? reviewPick;
  const agent = agentMeta(pick.agent);
  const textRef = useRef<HTMLTextAreaElement>(null);
  const { data: diff } = useQuery(diffOptions(false, diffRef));
  const files = useMemo(() => diff?.files.map((file) => getFilePath(file)) ?? [], [diff]);
  const globMatches = useMemo(() => {
    const trimmed = glob.trim();
    if (!trimmed) {
      return [];
    }
    const regex = globToRegExp(trimmed);
    return files.filter((file) => regex.test(file));
  }, [glob, files]);

  useEffect(() => {
    const frame = requestAnimationFrame(() => requestAnimationFrame(() => textRef.current?.focus()));
    return () => cancelAnimationFrame(frame);
  }, []);

  const onScreen = focusedFile && files.includes(focusedFile) ? focusedFile : null;
  const scopedFile = chosenFile ?? onScreen ?? files[0] ?? null;
  const paths = scope === 'file' && scopedFile ? [scopedFile] : scope === 'glob' ? globMatches : [];
  const alreadyReviewing = useClaude((state) =>
    state.runs.some((run) => run.action.kind === 'review' && run.context.repoPath === repoPath && sameView(run.ref, diffRef)),
  );
  const noFiles = scope === 'glob' && globMatches.length === 0;
  const blocked = noFiles || alreadyReviewing;
  const waitsFor = useRunInTheWay(repoPath, 'read', useEditTarget(repoPath, diffRef) !== 'none');

  const moveToChat = () => {
    if (!sameView(diffRef, viewRef)) {
      goToThread(repoPath, { ref: diffRef, threadId: null });
    }
    askInChat(repoPath, diffRef, text);
    clearDraft(textKey);
    onClose();
  };

  const start = async () => {
    if (blocked) {
      return;
    }
    if (picked) {
      writeRepoPick('review', repoPath, picked);
    }
    const session = sessionId ?? (await tauri.getSession(repoPath, diffRef).catch(() => null))?.id ?? null;
    writeFocus(repoPath, focus);
    const request = reviewRequest(focus, customFocuses, text);
    enqueueClaude(
      {
        kind: 'review',
        ref: diffRef,
        focus: request.focus,
        instructions: request.instructions,
        paths: paths.length > 0 ? paths : undefined,
      },
      { repoPath, sessionId: session, pick },
    );
    clearDraft(textKey);
    onClose();
    onStarted?.();
    if (waitsFor) {
      toast(`Review queued`, { description: `It starts after ${waitLabel(waitsFor)}, so it reads the finished code.` });
    }
  };

  const scopeOption = (value: Scope, label: ReactNode, disabled = false) => (
    <label className={cn('flex items-center gap-2 min-h-7 text-[13px] cursor-pointer', disabled && 'opacity-45 cursor-default')}>
      <input
        type="radio"
        name="claude-scope"
        checked={scope === value}
        disabled={disabled}
        onChange={() => setScope(value)}
        className="accent-claude"
      />
      <span className="min-w-0 truncate">{label}</span>
    </label>
  );

  return (
    <form
      className={cn('flex flex-col gap-3 p-4', embedded && 'pt-3')}
      onSubmit={(event) => {
        event.preventDefault();
        void start();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
          event.preventDefault();
          void start();
        }
      }}
    >
      {!embedded && (
        <div className="flex items-center gap-2">
          <SparkleIcon size="md" className="text-claude" />
          <h3 className="text-[13px] font-semibold text-text">Review changes with {agent.short}</h3>
        </div>
      )}
      <ReviewTarget diffRef={diffRef} onClose={onClose} />
      <div>
        <label className="block mb-1.5 text-xs font-medium text-text-secondary" htmlFor="claude-instructions">
          What should {agent.short} focus on?
        </label>
        <MentionTextarea
          id="claude-instructions"
          ref={textRef}
          value={text}
          onChange={setText}
          rows={3}
          placeholder="Optional. For example “Check error handling in the new API routes” or “This is a perf refactor, look for regressions”."
          spellCheck={false}
          growTo={200}
          className={cn(inputField, 'h-auto py-2 leading-5 resize-none min-h-[76px]')}
        />
        {readsAsChangeRequest(text) && (
          <p className="mt-1.5 text-xs leading-5 text-text-secondary">
            A review only leaves comments.{' '}
            <button type="button" onClick={moveToChat} className="text-claude hover:underline cursor-pointer">
              Chat with {agent.short} to do this instead
            </button>
          </p>
        )}
      </div>
      <FocusChips repoPath={repoPath} selected={focus} onSelectedChange={setFocus} />
      <div className="flex flex-col gap-0.5">
        <span className="text-xs font-medium text-text-secondary mb-0.5">Scope</span>
        {scopeOption('all', `All changes in this view${files.length ? ` (${files.length} file${files.length === 1 ? '' : 's'})` : ''}`)}
        {files.length > 1 && scopeOption('file', 'Only one file')}
        {scope === 'file' && scopedFile && (
          <div className="relative pl-6 pt-1">
            <select
              aria-label="File to review"
              value={scopedFile}
              onChange={(event) => setChosenFile(event.target.value)}
              title={scopedFile}
              className={cn(inputField, 'pr-7 font-mono text-xs truncate appearance-none cursor-pointer')}
            >
              {files.map((file) => (
                <option key={file} value={file}>{file === onScreen ? `${file} (on screen)` : file}</option>
              ))}
            </select>
            <ChevronDownIcon size="xs" className="pointer-events-none absolute right-2.5 top-[calc(50%+2px)] -translate-y-1/2 text-text-muted" />
          </div>
        )}
        {scopeOption('glob', 'Only files matching…')}
        {scope === 'glob' && (
          <div className="pl-6 pt-1">
            <input
              value={glob}
              onChange={(event) => setGlob(event.target.value)}
              placeholder="src/api/**/*.ts"
              autoComplete="off"
              autoCorrect="off"
              spellCheck={false}
              autoFocus
              className={cn(inputField, 'font-mono text-xs')}
            />
            <span className="block mt-1 text-[11px] text-text-muted">
              {glob.trim() ? `${globMatches.length} of ${files.length} files match` : 'Use * and ** like a .gitignore pattern'}
            </span>
          </div>
        )}
      </div>
      <ReadableProjects repoPath={repoPath} text={text} agentName={agent.short} edits={false} />
      <div className="flex items-center gap-2 pt-1">
        <ModelPicker value={pick} onChange={setPicked} className="-ml-1.5 mr-auto h-7 px-2.5 text-[13px]" />
        <button type="button" onClick={onClose} className={buttonGhost}>
          Cancel
        </button>
        <button
          type="submit"
          disabled={blocked}
          className={buttonClaudeSolid}
          title={alreadyReviewing ? `${agent.short} is already reviewing this view` : noFiles ? 'No files match the pattern' : waitsFor ? `Starts after ${waitLabel(waitsFor)}, so it reads the finished code (${modKey}↵)` : `Start (${modKey}↵)`}
        >
          <SparkleIcon size="sm" />
          {waitsFor ? 'Queue review' : 'Start review'}
          <kbd className="ml-1 font-sans text-[11px] opacity-75"><KeyLabel keys={`${modKey}↵`} /></kbd>
        </button>
      </div>
    </form>
  );
}

interface ReviewPopoverProps extends Omit<ReviewFormProps, 'onClose' | 'embedded'> {
  open: boolean;
  onClose: () => void;
  anchorRef: RefObject<HTMLElement | null>;
}

export function ReviewPopover(props: ReviewPopoverProps) {
  const { open, onClose, anchorRef, ...rest } = props;

  return (
    <Popover open={open} onClose={onClose} anchorRef={anchorRef} align="end" width={400} className="p-0 overflow-visible">
      <ReviewForm {...rest} onClose={onClose} />
    </Popover>
  );
}
