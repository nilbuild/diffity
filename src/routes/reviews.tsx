import { ReviewsPage } from '../features/reviews/reviews-page';
import { useRepoPath } from '../hooks/use-repo';

export function ReviewsRoute() {
  const repoPath = useRepoPath();

  return <ReviewsPage key={repoPath} />;
}
