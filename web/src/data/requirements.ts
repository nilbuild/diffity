export interface Requirement {
  name: string;
  tag: string;
  text: string;
}

export const REQUIREMENTS: Requirement[] = [
  { name: 'A Mac or Linux', tag: 'Needed', text: 'macOS 13.3 or later on Apple Silicon or Intel. Or Linux on x86_64: Ubuntu 22.04+, Debian 12+, Fedora.' },
  { name: 'An AI agent', tag: 'For AI', text: 'Claude Code, Codex, OpenCode, Pi or Antigravity, installed and signed in. Review works without one.' },
  { name: 'Node.js', tag: 'For AI', text: 'Used to talk to Claude Code and Codex. Only the AI features need it.' },
];
