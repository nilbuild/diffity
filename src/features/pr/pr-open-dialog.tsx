import type { KeyboardEvent } from 'react';
import { useRepoNav } from '../../hooks/use-repo';
import { EyeIcon } from '../../components/ui/icon';
import { dismissChoice, viewPullRequest, type PrChoice } from './pr-checkout';
import { OptionRow, useEditOptions, type PrOption } from './pr-edit-menu';

function moveFocus(event: KeyboardEvent<HTMLDivElement>) {
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') {
    return;
  }
  event.preventDefault();
  const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[data-option]:not(:disabled)'));
  const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
  const step = event.key === 'ArrowDown' ? 1 : -1;
  buttons[(index + step + buttons.length) % buttons.length]?.focus();
}

export function PrOpenDialog(props: { choice: PrChoice }) {
  const { choice } = props;
  const nav = useRepoNav();
  const edit = useEditOptions({ repoPath: choice.repoPath, number: choice.number, held: choice.held });
  const review: PrOption = {
    key: 'review',
    icon: <EyeIcon size="sm" />,
    label: 'Review',
    detail: 'Read the diff and comment. Your files don’t change',
    run: () => void viewPullRequest(choice.repoPath, choice.input, nav, { inline: choice.inline }),
  };
  const title = `Open #${choice.number}`;

  return (
    <div className="fixed inset-0 z-[60] flex items-center justify-center bg-black/40 font-sans" onMouseDown={dismissChoice}>
      <div
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onMouseDown={(event) => event.stopPropagation()}
        onKeyDown={moveFocus}
        className="mx-4 w-full max-w-[400px] rounded-xl bg-overlay p-2 ring-1 ring-overlay-border"
      >
        <div className="px-2.5 pt-1.5 pb-2.5">
          <h3 className="text-sm font-semibold text-text">{title}</h3>
          {choice.title && <p className="mt-0.5 truncate text-xs text-text-secondary" title={choice.title}>{choice.title}</p>}
        </div>
        <div role="menu" aria-label={title} className="flex flex-col gap-0.5">
          {[review, ...edit].map((option, index) => (
            <OptionRow
              key={option.key}
              option={option}
              autoFocus={index === 0}
              onPick={() => {
                dismissChoice();
                option.run();
              }}
            />
          ))}
        </div>
      </div>
    </div>
  );
}
