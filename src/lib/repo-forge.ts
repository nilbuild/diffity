import { queryClient } from './query-client';
import { forgeOfUrl, forgeWords, type ForgeKind, type ForgeWords } from './forge';
import type { RepoInfo } from './types';

/** The forge of the open repository, read from the repository details the app already holds. */
export function repoForge(): ForgeKind {
  return forgeOfUrl(queryClient.getQueryData<RepoInfo>(['repo-meta'])?.remoteUrl);
}

/**
 * "pull request" or "merge request" (and the forge's name) for the open repository. Labels that show a pull
 * request are drawn after the repository details have loaded, so this needs no subscription of its own.
 */
export function prWords(): ForgeWords {
  return forgeWords(repoForge());
}

/** A `#12` label as the open repository's forge writes it: `!12` on GitLab. The `#` form stays the internal key. */
export function prLabel(label: string): string {
  return label.replace(/^#(?=\d)/, prWords().sigil);
}
