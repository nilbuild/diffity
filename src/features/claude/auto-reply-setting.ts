import { useQuery } from '@tanstack/react-query';
import * as tauri from '../../lib/tauri';
import { queryClient } from '../../lib/query-client';
import type { Comment } from '../../components/comments/types';

export const AUTO_REPLY_KEY = 'agent.autoReply';
const QUERY_KEY = ['setting', AUTO_REPLY_KEY];
const TERMINAL_ALLOWED_KEY = 'terminal.allowed';
const TERMINAL_SUFFIX = / \(terminal\)$/;

export function parseAutoReply(value: string | null | undefined): boolean {
  return value !== '0';
}

export function isTerminalAgent(name: string): boolean {
  return TERMINAL_SUFFIX.test(name);
}

export function withoutTerminalSuffix(name: string): string {
  return name.replace(TERMINAL_SUFFIX, '');
}

export function repliesByDefault(autoReply: boolean, fromTerminal: boolean): boolean {
  return autoReply && !fromTerminal;
}

export function agentCommentToAnswer(comments: Comment[], autoReply: boolean): Comment | null {
  const last = comments[comments.length - 1];
  if (last?.author.type === 'agent') {
    return last;
  }
  const previous = [...comments].reverse().find((comment) => comment.author.type !== 'user' || comment.pending);
  if (previous?.author.type !== 'agent') {
    return null;
  }
  return isTerminalAgent(previous.author.name) || !autoReply ? previous : null;
}

async function loadSetting(): Promise<boolean> {
  return parseAutoReply(await tauri.getSetting(AUTO_REPLY_KEY));
}

export function useAutoReply(): boolean | undefined {
  const { data } = useQuery({ queryKey: QUERY_KEY, queryFn: loadSetting, staleTime: Infinity });
  return data;
}

export function useTerminalAgentsOff(enabled: boolean): boolean {
  const { data } = useQuery({
    queryKey: ['setting', TERMINAL_ALLOWED_KEY],
    queryFn: () => tauri.getSetting(TERMINAL_ALLOWED_KEY),
    enabled,
    staleTime: 0,
  });
  return data !== undefined && data !== '1';
}

export async function saveAutoReply(value: boolean) {
  await queryClient.cancelQueries({ queryKey: QUERY_KEY });
  await tauri.setSetting(AUTO_REPLY_KEY, value ? '1' : '0');
  queryClient.setQueryData(QUERY_KEY, value);
}

if (typeof window !== 'undefined') {
  window.addEventListener('focus', () => void queryClient.invalidateQueries({ queryKey: QUERY_KEY }));
}
