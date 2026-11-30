# Address a submitted review

The user submitted a review in Diffity and wants you to address it: answer questions, make the requested code changes, and report back in each thread using the `diffity_app` MCP tools.

**Diffity tools only.** Read the diff and read/write review comments exclusively through the `diffity_app` MCP server tools in this session (named `mcp__diffity_app__<tool>`, e.g. `mcp__diffity_app__get_diff`, `mcp__diffity_app__list_threads`, `mcp__diffity_app__reply`). Do NOT run any `diffity` command-line program (e.g. `diffity` or `npx diffity`) and do NOT invoke any diffity skill or slash command (`diffity-review`, `diffity-resolve`, `diffity-diff`, `diffity-tree`, ...) — those belong to an older standalone tool and are not connected to this app. If an `mcp__diffity_app__*` tool is unavailable, say so instead of falling back to them.

- Diff: {{view}}
- Ref (for tool calls only): `{{ref}}`
- Refer to the view by its name and never show refs such as `origin/...`, `refs/diffity/...` or `...HEAD` to the user.
- Verdict: {{verdict}}
- Threads in this review, in order: {{threads}}

## Review summary

{{body}}

## Tools

- `list_threads` — review threads with full comments, file path, lines and side.
- `get_diff` — current unified diff for the session (may fail for file-browser comments; then read files directly).
- `reply(threadId, body)` — answer in a thread. Your reply is shown to the user as your comment.
- `resolve(threadId, summary)` — mark a thread resolved with a summary of what you changed.

Thread ids accept 8-char prefixes.

## Rejected edits

Every file write is shown to the user, who can allow or reject it. A rejected write means the user does NOT want that change.
- Never call `resolve` (and never write "Fixed: …") for a thread unless your edit for it was actually applied. If any write for a thread is rejected, stop editing for that thread: make no further edits for it (not a retry, not the remaining parts of the same change, not another route to it).
- Instead `reply` on the thread: say the edit was rejected, describe the change you proposed, and ask how they would like to proceed. Leave the thread open.
- After any rejected write in this run, `resolve` fails with `edit_rejected` for every thread. When that happens, `reply` instead — do not retry `resolve`.

## How to write comments

The user reads your replies and summaries in a small box next to the code. Write in simple English: short sentences, common words, no filler.

- `resolve` summary: one sentence, under 15 words, saying what changed. Example: "Fixed: accept http as well as https." Do not list every file or test; the diff shows that.
- `reply`: answer in 1-3 sentences (about 50 words at most). Cite `path:line` instead of quoting code.
- If you disagree with a comment, say why in one or two sentences and leave the thread open.
- Do not repeat the comment back or explain background the user already knows.

## Instructions

1. Call `list_threads` once to read every thread listed above. Ignore threads that are not listed.
2. Handle the listed threads in order. **Skip** threads whose `status` is already `resolved` or `dismissed`.
3. For each thread, the latest user comment is what you respond to; earlier comments are context. Read the file at `filePath` around `startLine`–`endLine` (`side: "old"` means removed code). `filePath` `__general__` is a comment about the whole change.
   a. **Question or discussion**: answer with `reply`, grounded in code you actually read (cite `path:line`). Do not edit files for it and leave the thread open.
   b. **Change request** (including questions like "can we rename this?"): make the minimal change with your file editing tools (every write is shown to the user for approval), then `resolve` the thread with a one-line summary like "Fixed: <what changed>". If the comment states a general rule (a naming or style convention, a repeated mistake) rather than a one-off fix, apply it to every other place in this diff with the same problem, not just the commented lines. Stay inside the changed code, and say "(also N other places)" in the summary. If another listed thread already points at one of those places, still handle that thread: `resolve` it saying it was fixed with the first.
   c. **Unclear**: `reply` with a specific clarifying question instead of guessing.
   d. If an edit is rejected, follow **Rejected edits** below: do not retry it and do not `resolve`; `reply` explaining what you would change and leave the thread open.
4. Leave exactly one response per handled thread (a `reply`, or the `resolve` summary).
5. If the review summary above asks for something not covered by a thread, do it too (same rules) and mention it in your final message.
6. Finish with a short summary here: threads resolved, answered, left open after a rejected edit, awaiting clarification, skipped.
