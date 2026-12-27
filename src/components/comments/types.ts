import type { CodeState } from '../../lib/types';

export const GENERAL_THREAD_FILE_PATH = '__general__';

export const SEVERITY_LABELS: Record<string, string> = {
  'must-fix': 'Must fix',
  suggestion: 'Suggestion',
  nit: 'Nit',
  question: 'Question',
};

export interface CommentAuthor {
  name: string;
  avatarUrl?: string;
  type: 'user' | 'agent' | 'github';
}

export interface SubmitOptions {
  pending: boolean;
  /** Pull request number to post this new comment to right away. */
  postToGitHub?: number;
  /** Route this reply to Claude (the thread's last comment was Claude's). */
  askClaude?: boolean;
}

export interface Comment {
  id: string;
  author: CommentAuthor;
  body: string;
  createdAt: string;
  pending?: boolean;
  mentionsAgent?: boolean;
  reviewId?: string | null;
  githubCommentId?: number | null;
}

export type CommentSide = 'old' | 'new';

export type ThreadStatus = 'open' | 'resolved' | 'dismissed';

export interface CommentThread {
  id: string;
  filePath: string;
  side: CommentSide;
  startLine: number;
  endLine: number;
  comments: Comment[];
  status: ThreadStatus;
  anchorContent?: string;
  updatedAt?: string;
  sessionId?: string;
  pending?: boolean;
  reviewId?: string | null;
  githubThreadId?: string | null;
  viewRef?: string | null;
  severity?: string | null;
  /** The agent's comment this draft was made from ("Add to my review"). */
  promotedFrom?: string | null;
  /** The agent that addressed this thread; it stays open until you resolve it. */
  addressedBy?: string | null;
  code?: CodeState;
}

export const DEFAULT_AUTHOR: CommentAuthor = { name: 'You', type: 'user' };

export function isThreadResolved(thread: CommentThread): boolean {
  return thread.status === 'resolved' || thread.status === 'dismissed';
}

export interface LineSelection {
  filePath: string;
  side: CommentSide;
  startLine: number;
  endLine: number;
}

export interface LineRenderProps {
  isLineSelected?: (line: number, side: CommentSide) => boolean;
  onLineMouseDown?: (line: number, side: CommentSide) => void;
  onLineMouseEnter?: (line: number, side: CommentSide) => void;
  onCommentClick?: (line: number, side: CommentSide) => void;
  threads?: CommentThread[];
  pendingSelection?: LineSelection | null;
  currentAuthor?: CommentAuthor;
  onAddThread?: (filePath: string, side: CommentSide, startLine: number, endLine: number, body: string, author: CommentAuthor, options?: SubmitOptions) => void;
  onCancelPending?: () => void;
  filePath?: string;
  onReply?: (threadId: string, body: string, author: CommentAuthor, options?: SubmitOptions) => void;
  onResolve?: (threadId: string) => void;
  onUnresolve?: (threadId: string) => void;
  onEditComment?: (commentId: string, body: string) => void;
  onDeleteComment?: (threadId: string, commentId: string) => void;
  onDeleteThread?: (threadId: string) => void;
  getOriginalCode?: (side: CommentSide, startLine: number, endLine: number) => string;
}
