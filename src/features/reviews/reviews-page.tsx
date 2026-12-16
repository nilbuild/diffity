import { useEffect, useMemo, useState } from 'react';
import { OptionsMenu } from '../../components/layout/options-menu';
import { SidebarFrame } from '../../components/layout/sidebar-frame';
import { hideStaticSplash } from '../../components/layout/skeleton';
import { StatusBar } from '../../components/layout/status-bar';
import { Breadcrumb, CurrentCrumb, TitleBar, Workspace } from '../../components/layout/title-bar';
import { useReadReview, useReviewGroups, useReviewReading } from '../../hooks/use-branch-reviews';
import { useInfo } from '../../hooks/use-info';
import { useBaseBranch, useGitHubPr, useGitStatus } from '../../hooks/use-repo-state';
import { useTheme } from '../../hooks/use-theme';
import { baseLabel, groupReviews, type ReviewGroup } from '../../lib/branch-reviews';
import { useUi } from '../../lib/ui-store';
import { useViewState } from '../../lib/view-state';
import { ClaudeStatus } from '../claude/claude-toolbar';
import { CommentsButton } from '../comments/comments-button';
import { ReviewDetail } from './review-detail';
import { ReviewList } from './review-list';

/** The checked-out branch has a row even without a guide or comments, to show where you are. */
function useOwnReviews(own: ReviewGroup[]): ReviewGroup[] {
  const { data: info } = useInfo();
  const { data: status } = useGitStatus();
  const { details } = useGitHubPr();
  const branch = status?.branch ?? info?.branch ?? null;
  const base = useBaseBranch(details?.pr ?? null, branch);
  return useMemo(() => {
    if (own.length > 0 || !branch) {
      return own;
    }
    return groupReviews([{ ref: base ?? 'work', base: base ?? '', branch, checkedOut: true, hasGuide: false, openThreads: 0, viewedFiles: 0, updatedAt: '' }]);
  }, [own, branch, base]);
}

/** The project's branches with a guide or open comments in the sidebar, and what the chosen one is about. */
export function ReviewsPage() {
  const { data: info } = useInfo();
  const { theme, toggleTheme } = useTheme();
  const read = useReadReview();
  const sidebarCollapsed = useUi((state) => state.sidebarCollapsed);
  const { own: ownReviews, others, pending } = useReviewGroups();
  const own = useOwnReviews(ownReviews);
  const all = [...own, ...others];
  const [chosen, setChosen] = useViewState<string | null>('reviews:chosen', null);
  const group = all.find((item) => item.key === chosen) ?? others[0] ?? own[0];
  const reading = useReviewReading(group?.main);
  // Asked for before it is known where to read on, like a double click on another row.
  const [opening, setOpening] = useState<string | null>(null);

  useEffect(() => {
    if (opening === null || !group || !reading.ready) {
      return;
    }
    setOpening(null);
    if (opening === group.key) {
      read(group.main, reading);
    }
  }, [opening, group, reading, read]);

  useEffect(() => {
    hideStaticSplash();
  }, []);

  const list = <ReviewList own={own} others={others} selected={group?.key} onSelect={setChosen} onOpen={(item) => setOpening(item.key)} />;

  return (
    <div className="flex flex-col h-screen bg-frame text-text">
      <TitleBar>
        <div data-tauri-drag-region className="flex items-center gap-2.5 min-w-0 shrink">
          <Breadcrumb name={info?.name}>
            <CurrentCrumb>Reviews</CurrentCrumb>
          </Breadcrumb>
        </div>
        <div data-tauri-drag-region className="flex-1 min-w-2 self-stretch" />
        <div className="flex items-center gap-2 shrink-0">
          <ClaudeStatus />
          <CommentsButton />
          <OptionsMenu theme={theme} onToggleTheme={toggleTheme} showAgentHistory />
        </div>
      </TitleBar>
      <Workspace>
        <div className="flex flex-1 min-h-0 overflow-hidden">
          <SidebarFrame view="reviews">
            <div className="flex-1 min-h-0 overflow-y-auto px-2 pb-6">{!pending && list}</div>
          </SidebarFrame>
          <main key={group?.key} className="@container/review flex-1 min-w-0 overflow-y-auto">
            {sidebarCollapsed && !pending && <div className="max-w-[480px] max-h-[40vh] overflow-y-auto mx-5 mt-4">{list}</div>}
            {!pending && group && <ReviewDetail group={group} title={group.base ? `${group.branch} vs ${baseLabel(group, all)}` : group.branch} reading={reading} onRead={() => setOpening(group.key)} />}
          </main>
        </div>
      </Workspace>
      <StatusBar />
    </div>
  );
}
