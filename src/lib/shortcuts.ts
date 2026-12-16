import { hasNativeTabs, isMac } from './platform';

export interface Shortcut {
  /** Set when another surface (the ⌘K palette) prints this key beside its own row. */
  id?: string;
  label: string;
  /** Each entry is one cap: alternatives, or the caps of one gesture. */
  keys: string[];
  /** "J or K" between alternatives; nothing between the caps of one gesture. */
  join?: 'or' | 'none';
}

export interface ShortcutSection {
  title: string;
  shortcuts: Shortcut[];
}

/** ⌘-chords in macOS modifier order (⌃⌥⇧⌘), or Ctrl+… elsewhere. */
export function chord(key: string, modifiers: { shift?: boolean; alt?: boolean } = {}): string {
  if (isMac) {
    return `${modifiers.alt ? '⌥' : ''}${modifiers.shift ? '⇧' : ''}⌘${key}`;
  }
  return ['Ctrl', modifiers.alt && 'Alt', modifiers.shift && 'Shift', key].filter(Boolean).join('+');
}

/**
 * Every key the app answers. The shortcuts sheet (`?`), Settings → Keyboard shortcuts and the ⌘K palette's hints
 * all read this list, so a key added to a handler is added here too.
 */
export const SHORTCUT_SECTIONS: ShortcutSection[] = [
  {
    title: 'General',
    shortcuts: [
      { id: 'palette', label: 'Command palette', keys: [chord('K')] },
      { id: 'go-to-file', label: 'Go to file', keys: [chord('P')] },
      { id: 'palette-actions', label: 'Actions only', keys: [chord('P', { shift: true })] },
      { id: 'shortcuts', label: 'Keyboard shortcuts', keys: ['?'] },
      { id: 'settings', label: 'Settings', keys: [chord(',')] },
      { id: 'toggle-sidebar', label: 'Show or hide the sidebar', keys: [chord('\\')] },
      { label: 'Larger or smaller interface', keys: [chord('+'), chord('-')] },
      { label: 'Interface back to 100%', keys: [chord('0')] },
      { id: 'refresh', label: 'Refresh, keeping your place and unsent comments', keys: [chord('R')] },
      { label: 'Close, or cancel', keys: ['Esc'] },
    ],
  },
  {
    title: 'Projects',
    shortcuts: [
      { id: 'open', label: 'Open a project, a path or a GitHub URL', keys: [chord('O')] },
      { id: 'browse', label: 'Browse for a folder', keys: [chord('O', { shift: true })] },
      { id: 'go-home', label: 'Home: history and what to review', keys: [chord('H', { shift: true })] },
      { id: 'go-history', label: 'Commit history', keys: [chord('Y')] },
      { id: 'toggle-project-names', label: 'Show or hide project names', keys: [chord('\\', { shift: true })] },
      { label: 'Switch to project 1 to 9', keys: [chord('1–9')] },
      { label: 'Previous or next project', keys: [chord('[', { shift: true }), chord(']', { shift: true })] },
      ...(hasNativeTabs ? [{ label: 'Open a project in a new tab', keys: ['⌘Click'] }] : []),
      { label: 'Open a project in a new window', keys: [hasNativeTabs ? '⌥⌘Click' : `${isMac ? '⌘' : 'Ctrl+'}Click`] },
    ],
  },
  {
    title: 'Diff',
    shortcuts: [
      { id: 'file-next', label: 'Next file', keys: ['J'] },
      { id: 'file-prev', label: 'Previous file', keys: ['K'] },
      { label: 'Next or previous changed hunk', keys: ['N', 'P'] },
      { id: 'view-unified', label: 'Unified view', keys: ['U'] },
      { id: 'view-split', label: 'Split view', keys: ['S'] },
      { label: 'Collapse or expand the file', keys: ['X'] },
      { id: 'view-collapse', label: 'Collapse or expand all files', keys: ['⇧X'] },
      { label: 'Mark the file as viewed and go to the next file', keys: ['R'] },
      { label: 'Filter files', keys: ['/'] },
      { id: 'search-code', label: 'Search code in every file', keys: [chord('F', { shift: true })] },
      { id: 'find', label: 'Find in all changed files', keys: [chord('F')] },
      { label: 'Next or previous match', keys: [chord('G'), chord('G', { shift: true })] },
      { id: 'copy-path', label: 'Copy the focused file’s path', keys: [chord('C', { alt: true })] },
      { id: 'copy-contents', label: 'Copy the focused file’s contents', keys: [chord('C', { alt: true, shift: true })] },
    ],
  },
  {
    title: 'Guide',
    shortcuts: [
      { id: 'guide', label: 'Switch between the diff and the guide', keys: ['G'] },
      { label: 'Next or previous chapter', keys: [']', '['] },
      { label: 'Next or previous file, in reading order', keys: ['J', 'K'] },
      { label: 'Next or previous open comment', keys: ['⇧]', '⇧['] },
    ],
  },
  {
    title: 'History',
    shortcuts: [
      { label: 'Next or previous commit', keys: ['J', 'K'] },
      { label: 'Select a range of commits', keys: ['⇧↓', '⇧↑'] },
      { label: 'Add a commit, or a file, to the selection', keys: [`${isMac ? '⌘' : 'Ctrl+'}Click`] },
      { label: 'Select everything up to the clicked commit or file', keys: ['⇧Click'] },
      { label: 'Open the selection’s diff', keys: ['↵'] },
      { label: 'Search commits', keys: ['/', chord('F')] },
      { label: 'Back from the file preview to the details', keys: ['Esc'] },
    ],
  },
  {
    title: 'Files',
    shortcuts: [
      { label: 'Filter files', keys: ['/'] },
      { label: 'Search code in every file', keys: [chord('F', { shift: true })] },
      { label: 'Find in the file', keys: [chord('F')] },
      { label: 'Open the file in your editor', keys: [chord('E', { shift: true })] },
    ],
  },
  {
    title: 'Comments',
    shortcuts: [
      { id: 'comments', label: 'All comments in every view', keys: ['C'] },
      { label: 'Next or previous open comment', keys: [']', '['] },
      { label: 'Next or previous open comment, also in the guide', keys: ['⇧]', '⇧['] },
      { label: 'Comment on a line, drag for a range', keys: ['Click'] },
      { label: 'Submit the comment', keys: [chord('↵')] },
      { label: 'Cancel the comment', keys: ['Esc'] },
      { label: 'Reply to the current comment', keys: ['⇧R'] },
      { label: 'Resolve the current comment', keys: ['E'] },
      { label: 'Send the current comment to {agent}', keys: ['A'] },
      { label: 'Send a comment to {agent} by mentioning it', keys: ['@{handle}'] },
      { label: 'Submit your review, or send comments to {agent}', keys: [chord('↵', { shift: true })] },
    ],
  },
  {
    title: 'Chat',
    shortcuts: [
      { id: 'agent-activity', label: 'Chat with {agent} about this view, bringing the selected lines', keys: [chord('L')] },
      { label: 'Send the message; while {agent} works on the chat, it stops and reads it', keys: ['↵'] },
      { label: 'Queue the message for after the current run', keys: [chord('↵')] },
      { label: 'New line in the message', keys: ['⇧↵'] },
      { label: 'Edit your last message (in an empty box)', keys: ['↑'] },
      { label: 'Cancel editing', keys: ['Esc'] },
    ],
  },
  {
    title: 'In the palette',
    shortcuts: [
      { label: 'Move between rows', keys: ['↑', '↓'], join: 'none' },
      { label: 'Run the row', keys: ['↵'] },
      { label: 'Open a file in your editor', keys: [chord('↵')] },
    ],
  },
  {
    title: 'In the find bar',
    shortcuts: [
      { label: 'Next match', keys: ['↵', chord('G')] },
      { label: 'Previous match', keys: ['⇧↵', chord('G', { shift: true })] },
      { label: 'Close', keys: ['Esc'] },
    ],
  },
];

/** Fills in `{agent}` and `{handle}` with the agent picked for fixes, so the rows name the one that will answer. */
export function withAgent(sections: ShortcutSection[], agent: { short: string; handle: string }): ShortcutSection[] {
  const fill = (text: string) => text.replaceAll('{agent}', agent.short).replaceAll('{handle}', agent.handle);
  return sections.map((section) => ({
    ...section,
    shortcuts: section.shortcuts.map((shortcut) => ({ ...shortcut, label: fill(shortcut.label), keys: shortcut.keys.map(fill) })),
  }));
}

function fold(text: string): string {
  return text.toLowerCase().normalize('NFD').replace(/[̀-ͯ]/g, '');
}

/** Rows whose section title or label carry every word typed; empty sections are dropped. */
export function matchShortcuts(sections: ShortcutSection[], query: string): ShortcutSection[] {
  const words = query.split(/\s+/).map(fold).filter(Boolean);
  if (!words.length) {
    return sections;
  }
  return sections
    .map((section) => ({
      ...section,
      shortcuts: section.shortcuts.filter((shortcut) => {
        const text = fold(`${section.title} ${shortcut.label} ${shortcut.keys.join(' ')}`);
        return words.every((word) => text.includes(word));
      }),
    }))
    .filter((section) => section.shortcuts.length);
}

const BY_ID = new Map(
  SHORTCUT_SECTIONS.flatMap((section) => section.shortcuts)
    .filter((shortcut) => shortcut.id)
    .map((shortcut) => [shortcut.id, shortcut]),
);

/** The first key of a shortcut, as the palette prints it beside a row. */
export function shortcutHint(id: string): string | undefined {
  return BY_ID.get(id)?.keys[0];
}
