import { describe, expect, it } from 'vitest';
import { useConversations, viewKey } from '../src/features/claude/conversation';
import { setLastSent } from '../src/features/claude/composer-state';
import { messageToEdit } from '../src/features/claude/chat-send';
import { canSteer, sendQueuedNow, stopRun, takeQueuedMessage, useClaude, type ClaudeRun } from '../src/features/claude/claude-runner';

function run(patch: Partial<ClaudeRun>): ClaudeRun {
  return {
    id: 'r1',
    action: { kind: 'chat' },
    context: { repoPath: '/r', sessionId: 's', ref: 'work', text: 'hi', conversation: true },
    state: 'queued',
    threadIds: [],
    startedAt: null,
    commentsAdded: 0,
    onCheckout: true,
    chatId: null,
    sessionId: null,
    ref: 'work',
    newThreadIds: [],
    agentId: null,
    skipsPrompts: false,
    editsApproved: false,
    model: null,
    ...patch,
  };
}

describe('messageToEdit', () => {
  it('brings back the running message, then a copy of the last', () => {
    setLastSent('/r', 'work', { key: 'm1', text: 'answered', chips: [] });
    useClaude.setState({
      runs: [run({ id: 'running', state: 'running', context: { repoPath: '/r', sessionId: 's', text: 'working on it', conversation: true } }), run({ id: 'waiting', text: undefined, context: { repoPath: '/r', sessionId: 's', text: 'next', conversation: true } } as Partial<ClaudeRun>)],
      permissions: [],
    });
    expect(messageToEdit('/r', 'work')).toMatchObject({ kind: 'running', id: 'running', text: 'working on it' });

    expect(messageToEdit('/r', 'work')).toMatchObject({ kind: 'running', id: 'running', text: 'working on it' });

    useClaude.setState({ runs: [], permissions: [] });
    expect(messageToEdit('/r', 'work')).toMatchObject({ kind: 'copy', id: 'm1', text: 'answered' });
    expect(messageToEdit('/r', 'abc~1..abc')).toBeNull();
  });
});

describe('pulling back a queued message', () => {
  it('removes it from the queue and hands back its text, once', () => {
    useClaude.setState({ runs: [run({ id: 'q', context: { repoPath: '/r', sessionId: 's', text: 'later', chips: [{ filePath: 'a.ts' }], conversation: true } })], permissions: [] });
    expect(takeQueuedMessage('q')).toEqual({ text: 'later', chips: [{ filePath: 'a.ts' }] });
    expect(useClaude.getState().runs).toEqual([]);
    expect(takeQueuedMessage('q')).toBeNull();

    useClaude.setState({ runs: [run({ id: 'q', state: 'running' })], permissions: [] });
    expect(takeQueuedMessage('q')).toBeNull();
    expect(useClaude.getState().runs).toHaveLength(1);
  });
});

describe('stopping the chat', () => {
  const queuedIn = (id: string, ref: string, patch: Partial<ClaudeRun> = {}) => run({ id, ref, context: { repoPath: '/r', sessionId: 's', ref, text: id, conversation: true }, ...patch });

  it('holds the view’s queued messages, and only those', async () => {
    useClaude.setState({
      runs: [run({ id: 'turn', state: 'running' }), queuedIn('mine', 'work'), queuedIn('other', 'staged'), run({ id: 'rev', action: { kind: 'review', ref: 'work' }, context: { repoPath: '/r', sessionId: 's' } })],
      permissions: [],
    });
    await stopRun('turn');
    const held = useClaude.getState().runs.filter((item) => item.held).map((item) => item.id);
    expect(held).toEqual(['mine']);
  });

  it('leaves the chat queue alone when a review is stopped', async () => {
    useClaude.setState({
      runs: [run({ id: 'rev', state: 'running', action: { kind: 'review', ref: 'work' }, context: { repoPath: '/r', sessionId: 's' } }), queuedIn('mine', 'work')],
      permissions: [],
    });
    await stopRun('rev');
    expect(useClaude.getState().runs.some((item) => item.held)).toBe(false);
  });

  it('sends a held message ahead of the others', async () => {
    useClaude.setState({
      runs: [run({ id: 'busy', state: 'running', context: { repoPath: '/r', sessionId: 's', text: 'x' } }), queuedIn('a', 'work'), queuedIn('b', 'work', { held: true })],
      permissions: [],
    });
    await sendQueuedNow('b', false);
    const runs = useClaude.getState().runs;
    expect(runs.map((item) => item.id)).toEqual(['busy', 'b', 'a']);
    expect(runs.some((item) => item.held)).toBe(false);
  });
});

describe('canSteer', () => {
  it('steers only a running turn of the chat open in the same view', () => {
    useConversations.setState({ byView: { [viewKey('/r', 'work')]: { chatId: 'c1', agentId: 'claude', editable: true, since: 0 } } });
    useClaude.setState({ runs: [run({ state: 'running', chatId: 'c1' })], permissions: [] });
    expect(canSteer('/r', 'work')).toBe(true);
    expect(canSteer('/r', 'abc~1..abc')).toBe(false);
    expect(canSteer('/other', 'work')).toBe(false);

    useClaude.setState({ runs: [run({ state: 'running', action: { kind: 'review', ref: 'work' }, context: { repoPath: '/r', sessionId: 's' } })], permissions: [] });
    expect(canSteer('/r', 'work')).toBe(false);

    useClaude.setState({ runs: [run({ state: 'queued' })], permissions: [] });
    expect(canSteer('/r', 'work')).toBe(false);

    useConversations.setState({ byView: { [viewKey('/r', 'work')]: { chatId: null, agentId: null, editable: false, since: 0 } } });
    useClaude.setState({ runs: [run({ state: 'running', chatId: 'c1' })], permissions: [] });
    expect(canSteer('/r', 'work')).toBe(false);
  });
});

describe('sameView', () => {
  it('treats a branch’s All changes and Committed only views as one chat, and nothing else', async () => {
    const { sameView } = await import('../src/features/claude/conversation');
    expect(sameView('main', 'main...HEAD')).toBe(true);
    expect(sameView('origin/main', 'origin/main...HEAD')).toBe(true);
    expect(sameView('work', 'work')).toBe(true);
    expect(sameView('work', 'staged')).toBe(false);
    expect(sameView('main', 'dev...HEAD')).toBe(false);
    expect(sameView('abc1234~1..abc1234', 'abc1234~1..abc1234...HEAD')).toBe(false);
  });
});
