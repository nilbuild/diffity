import { HistoryPage } from '../features/history/history-page';
import { useRepoPath } from '../hooks/use-repo';

export function HistoryRoute() {
  const repoPath = useRepoPath();

  return <HistoryPage key={repoPath} />;
}
