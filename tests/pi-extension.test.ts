import { describe, expect, it, vi } from 'vitest';
import registerPiExtension from '../src-tauri/src/agents/pi_extension.ts';

type ToolCallEvent = {
  toolCallId: string;
  toolName: string;
  input: Record<string, unknown>;
};

type ToolCallHandler = (
  event: ToolCallEvent,
  ctx: {
    cwd: string;
    signal?: AbortSignal;
    ui: {
      confirm: (title: string, message: string, options?: { signal?: AbortSignal }) => Promise<boolean>;
    };
  },
) => Promise<{ block: true; reason: string } | undefined>;

function loadToolCallHandler(): ToolCallHandler {
  let handler: ToolCallHandler | undefined;
  registerPiExtension({
    registerMcpServer: vi.fn(),
    on(event: string, fn: ToolCallHandler) {
      if (event === 'tool_call') {
        handler = fn;
      }
    },
  });
  if (!handler) {
    throw new Error('pi extension did not register a tool_call handler');
  }
  return handler;
}

describe('pi extension tool_call hook', () => {
  it('skips permission prompts for read-only, orchestrator, and tool-discovery tools', async () => {
    const handler = loadToolCallHandler();
    const confirm = vi.fn().mockResolvedValue(false);
    const ctx = { cwd: '/repo', ui: { confirm } };

    for (const toolName of [
      'read',
      'grep',
      'find',
      'ls',
      'codemode',
      'tool_search',
      'search_tools',
      'promote_tools',
      'list_capabilities',
    ]) {
      const result = await handler({ toolCallId: `call-${toolName}`, toolName, input: {} }, ctx);
      expect(result, toolName).toBeUndefined();
    }
    expect(confirm).not.toHaveBeenCalled();
  });

  it('requires diffity:permission confirmation for mutating, mcp, and third-party extension tools', async () => {
    const handler = loadToolCallHandler();

    for (const toolName of ['bash', 'edit', 'write', 'mcp', 'custom_extension_tool', 'mcp__other__mutate']) {
      const confirm = vi.fn().mockResolvedValue(true);
      const input: Record<string, unknown> =
        toolName === 'edit' || toolName === 'write' ? { path: 'src/app.ts' } : { query: 'x' };
      const allowed = await handler(
        { toolCallId: `allow-${toolName}`, toolName, input },
        { cwd: '/repo', ui: { confirm } },
      );
      expect(allowed, `${toolName} allowed`).toBeUndefined();
      expect(confirm, `${toolName} confirm`).toHaveBeenCalledTimes(1);
      expect(confirm.mock.calls[0]?.[0]).toBe('diffity:permission');

      const denyConfirm = vi.fn().mockResolvedValue(false);
      const denied = await handler(
        { toolCallId: `deny-${toolName}`, toolName, input: { ...input } },
        { cwd: '/repo', ui: { confirm: denyConfirm } },
      );
      expect(denied, `${toolName} denied`).toMatchObject({ block: true });
    }
  });
});
