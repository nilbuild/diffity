import { describe, expect, it } from 'vitest';
import { applyEvents } from '../src/features/claude/run-activity';
import { currentStep } from '../src/features/claude/run-step';
import { threadPlace } from '../src/lib/comment-navigation';
import type { AgentEvent } from '../src/lib/types';

function stepAfter(...events: AgentEvent[]) {
  const log = applyEvents({ items: [], plan: [] }, events, 0);
  return currentStep({ ...log, waiting: false, preparing: false, repoPath: '/repo' });
}

function tool(title: string, kind: string): AgentEvent {
  return { type: 'toolCall', id: title, title, kind, status: 'in_progress', locations: [] };
}

describe('current step', () => {
  it('says what the agent is doing now', () => {
    expect(stepAfter().verb).toBe('Starting');
    expect(stepAfter({ type: 'thought', delta: 'hm' }).verb).toBe('Thinking');
    expect(stepAfter({ type: 'text', messageId: 'm', delta: 'So' }).verb).toBe('Writing');
    expect(stepAfter(tool('Read /repo/src/cache.ts (1 - 40)', 'read'))).toMatchObject({ verb: 'Reading', subject: 'cache.ts' });
    expect(stepAfter(tool('Edit /repo/src/cache.ts', 'edit'))).toMatchObject({ verb: 'Editing', subject: 'cache.ts' });
    expect(stepAfter(tool('git status', 'execute')).verb).toBe('Checking git status');
    expect(stepAfter(tool('mcp__diffity_app__reply', 'other'))).toMatchObject({ verb: 'Writing the reply', subject: null });
  });

  it('follows the latest step', () => {
    expect(stepAfter({ type: 'thought', delta: 'hm' }, tool('Read /repo/a.ts', 'read')).subject).toBe('a.ts');
  });
});

describe('thread place', () => {
  it('names the file and lines', () => {
    expect(threadPlace({ filePath: 'src/a.ts', startLine: 3, endLine: 3 })).toBe('a.ts:3');
    expect(threadPlace({ filePath: 'src/a.ts', startLine: 3, endLine: 5 })).toBe('a.ts:3–5');
    expect(threadPlace({ filePath: 'src/a.ts', startLine: 0, endLine: 0 })).toBe('a.ts');
    expect(threadPlace({ filePath: '__path__:src/lib', startLine: 0, endLine: 0 })).toBe('lib');
    expect(threadPlace({ filePath: '__general__', startLine: 0, endLine: 0 })).toBe('General');
  });
});
