import { describe, expect, it } from 'vitest';
import { agentCommentToAnswer, isTerminalAgent, parseAutoReply, repliesByDefault, withoutTerminalSuffix } from '../src/features/claude/auto-reply-setting';

describe('auto reply setting', () => {
  it('is on until turned off', () => {
    expect(parseAutoReply(null)).toBe(true);
    expect(parseAutoReply('1')).toBe(true);
    expect(parseAutoReply('0')).toBe(false);
  });

  it('never sends replies to terminal agents by default', () => {
    expect(repliesByDefault(true, false)).toBe(true);
    expect(repliesByDefault(true, true)).toBe(false);
    expect(repliesByDefault(false, false)).toBe(false);
  });

  it('keeps follow-ups with the agent the first reply went to', () => {
    const comment = (type: 'user' | 'agent' | 'github', name: string, pending = false) => ({ id: name, author: { type, name }, body: '', createdAt: '', pending });
    const you = comment('user', 'You');
    const pi = comment('agent', 'Pi (terminal)');
    const claude = comment('agent', 'Claude Code');
    expect(agentCommentToAnswer([you, claude], true)).toBe(claude);
    expect(agentCommentToAnswer([pi, you, you], true)).toBe(pi);
    expect(agentCommentToAnswer([claude, you], false)).toBe(claude);
    expect(agentCommentToAnswer([claude, you], true)).toBe(null);
    expect(agentCommentToAnswer([pi, comment('user', 'You', true)], true)).toBe(null);
    expect(agentCommentToAnswer([pi, comment('github', 'octocat')], false)).toBe(null);
    expect(agentCommentToAnswer([you], false)).toBe(null);
  });

  it('tells terminal agents from the ones Diffity runs', () => {
    expect(isTerminalAgent('Pi (terminal)')).toBe(true);
    expect(isTerminalAgent('zed (terminal)')).toBe(true);
    expect(isTerminalAgent('Claude Code')).toBe(false);
    expect(withoutTerminalSuffix('zed (terminal)')).toBe('zed');
  });
});
