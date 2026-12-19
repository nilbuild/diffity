import { useState } from 'react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import * as tauri from '../../lib/tauri';
import { setGitlabHosts } from '../../lib/forge';
import { useGitlabHosts } from '../../hooks/use-repo-state';
import type { GithubAuthStatus } from '../../lib/types';
import {
  InlineConfirm,
  PreferencesGroup,
  PreferencesPane,
  PreferencesRow,
  SettingsButton,
  StatusBadge,
  Switch,
  settingsInputClass,
} from './preferences';
import { CheckIcon, GitHubIcon, KeyIcon } from '../../components/ui/icon';
import { Skeleton } from '../../components/ui/skeleton';
import { keychainName } from '../../lib/platform';
import { SegmentedToggle } from '../../components/ui/segmented-toggle';
import { useAutoWorktree, usePrWorkMode } from '../pr/pr-checkout';

function useAuthChanged() {
  const queryClient = useQueryClient();

  return (status: GithubAuthStatus | null) => {
    if (status) {
      queryClient.setQueryData(['github-auth'], status);
    } else {
      queryClient.invalidateQueries({ queryKey: ['github-auth'] });
    }
    queryClient.invalidateQueries({ queryKey: ['forge-auth'] });
    queryClient.invalidateQueries({ queryKey: ['pr-inbox'] });
    queryClient.invalidateQueries({ queryKey: ['github-details'] });
    queryClient.invalidateQueries({ queryKey: ['pull-requests'] });
  };
}

function SignInRows(props: { onSignedIn: () => void }) {
  const { onSignedIn } = props;
  const changed = useAuthChanged();
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState<'gh' | 'token' | null>(null);

  const importFromGh = async () => {
    setBusy('gh');
    try {
      const status = await tauri.githubImportGhToken();
      changed(status);
      onSignedIn();
      toast.success(`Signed in as ${status.login ?? 'GitHub user'}`);
    } catch (error) {
      toast.error('Could not import the GitHub CLI token', { description: tauri.errorMessage(error) });
    } finally {
      setBusy(null);
    }
  };

  const saveToken = async () => {
    const value = token.trim();
    if (!value) {
      return;
    }
    setBusy('token');
    try {
      const status = await tauri.githubSetToken(value);
      setToken('');
      changed(status);
      onSignedIn();
      toast.success(`Signed in as ${status.login ?? 'GitHub user'}`);
    } catch (error) {
      toast.error('Token was rejected', { description: tauri.errorMessage(error) });
    } finally {
      setBusy(null);
    }
  };

  return (
    <>
      <PreferencesRow label="GitHub CLI" hint={<>Reuses the account from <code className="font-mono">gh auth login</code>.</>}>
        <SettingsButton variant="primary" busy={busy === 'gh'} disabled={busy !== null} onClick={() => void importFromGh()}>
          {busy !== 'gh' && <GitHubIcon className="h-3 w-3" />}
          Import from gh
        </SettingsButton>
      </PreferencesRow>
      <PreferencesRow stacked label="Personal access token" hint={`Needs the repo scope. Stored in the ${keychainName}.`}>
        <form
          className="flex items-center gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            void saveToken();
          }}
        >
          <input
            autoComplete="off"
            autoCorrect="off"
            spellCheck={false}
            type="password"
            value={token}
            onChange={(event) => setToken(event.target.value)}
            placeholder="ghp_… or github_pat_…"
            className={settingsInputClass}
          />
          <SettingsButton type="submit" busy={busy === 'token'} disabled={busy !== null || !token.trim()}>
            {busy !== 'token' && <KeyIcon className="h-3 w-3" />}
            Save token
          </SettingsButton>
        </form>
      </PreferencesRow>
    </>
  );
}

function AccountCard(props: { status: GithubAuthStatus; onSwitch: () => void }) {
  const { status, onSwitch } = props;
  const changed = useAuthChanged();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);

  const signOut = async () => {
    setBusy(true);
    try {
      await tauri.githubLogout();
      changed(null);
      toast.success('Signed out of GitHub');
    } catch (error) {
      toast.error('Could not sign out', { description: tauri.errorMessage(error) });
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  return (
    <div className="pt-1.5">
      <div className="flex items-center gap-3 rounded-lg border border-border bg-bg-secondary px-3.5 py-3">
        {status.login ? (
          <img
            src={`https://github.com/${status.login}.png?size=64`}
            alt=""
            className="size-8 shrink-0 rounded-full bg-bg-tertiary"
          />
        ) : (
          <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-bg-tertiary text-text">
            <GitHubIcon className="h-4 w-4" />
          </span>
        )}
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="truncate text-[13px] font-semibold text-text">{status.login ?? 'Signed in'}</span>
            <StatusBadge tone="success">
              <CheckIcon className="h-3 w-3" />
              Connected
            </StatusBadge>
          </div>
          <div className="mt-0.5 text-[11px] text-text-muted">
            {status.source === 'gh' ? 'Using the GitHub CLI login (gh auth token)' : `Token stored in the ${keychainName}`}
          </div>
        </div>
        <SettingsButton onClick={onSwitch}>Switch</SettingsButton>
        <SettingsButton variant="danger" onClick={() => setConfirming(true)}>
          Sign out
        </SettingsButton>
      </div>
      {confirming && (
        <InlineConfirm
          message={
            status.source === 'gh'
              ? 'Sign out of Diffity? Your GitHub CLI login is not touched.'
              : 'Sign out and remove the token from the keychain?'
          }
          confirmLabel="Sign out"
          busy={busy}
          onConfirm={() => void signOut()}
          onCancel={() => setConfirming(false)}
        />
      )}
    </div>
  );
}

function PrWorkRow() {
  const { mode, pending, save } = usePrWorkMode();

  return (
    <PreferencesRow
      label="When I work on a pull request"
      hint={mode === 'worktree'
        ? 'Opens it in a worktree, so your branch and changes stay as they are. Pull requests always open read-only first.'
        : 'Checks out its branch in this folder, as git would. Asks first if you have uncommitted changes. Pull requests always open read-only first.'}
    >
      {pending ? <Skeleton className="w-[190px] h-7 rounded-md" /> : (
        <SegmentedToggle
          value={mode}
          onChange={save}
          labelClassName="text-xs"
          options={[
            { value: 'worktree', label: 'Open in worktree' },
            { value: 'checkout', label: 'Check out' },
          ]}
        />
      )}
    </PreferencesRow>
  );
}

function AutoWorktreeRow() {
  const { always, pending, save } = useAutoWorktree();

  return (
    <PreferencesRow label="Worktree for agent edits" hint="When the agent needs to edit a read-only pull request, open it in a worktree without asking.">
      {pending ? <Skeleton className="w-[30px] h-[18px] rounded-full" /> : <Switch checked={always} label="Worktree for agent edits" onChange={save} />}
    </PreferencesRow>
  );
}

/** GitLab sign-ins come from the `glab` CLI: Diffity lists its hosts and never sees their tokens. */
function GitLabGroup() {
  const queryClient = useQueryClient();
  const [checking, setChecking] = useState(false);
  const { data: hosts, isLoading } = useGitlabHosts();

  const recheck = async () => {
    setChecking(true);
    try {
      const fresh = await tauri.gitlabHosts(true);
      queryClient.setQueryData(['gitlab-hosts'], fresh);
      setGitlabHosts(fresh.map((host) => host.host));
      queryClient.invalidateQueries({ queryKey: ['forge-auth'] });
      queryClient.invalidateQueries({ queryKey: ['pr-inbox'] });
      queryClient.invalidateQueries({ queryKey: ['github-details'] });
      queryClient.invalidateQueries({ queryKey: ['pull-requests'] });
    } catch (error) {
      toast.error('Could not ask glab', { description: tauri.errorMessage(error) });
    } finally {
      setChecking(false);
    }
  };

  return (
    <PreferencesGroup
      label="GitLab"
      action={
        <button onClick={() => void recheck()} disabled={checking} className="cursor-pointer text-[11px] text-text-muted hover:text-text disabled:opacity-50">
          {checking ? 'Checking…' : 'Check again'}
        </button>
      }
    >
      {isLoading && <Skeleton className="mt-2 h-3 w-48" />}
      {!isLoading && (hosts ?? []).length === 0 && (
        <p className="pt-1.5 text-[12px] text-text-secondary">
          Merge requests use the GitLab CLI. Install <code className="font-mono">glab</code> and run <code className="font-mono">glab auth login</code>, then check again.
        </p>
      )}
      {(hosts ?? []).map((host) => (
        <PreferencesRow
          key={host.host}
          label={host.host}
          hint={host.authenticated ? <>Signed in as {host.user} through <code className="font-mono">glab</code></> : <>Not signed in. Run <code className="font-mono">glab auth login --hostname {host.host}</code></>}
        >
          <StatusBadge tone={host.authenticated ? 'success' : 'neutral'}>{host.authenticated ? 'Connected' : 'Signed out'}</StatusBadge>
        </PreferencesRow>
      ))}
    </PreferencesGroup>
  );
}

export function GitHubPane() {
  const { data: status, isLoading } = useQuery({ queryKey: ['github-auth'], queryFn: tauri.githubAuthStatus, retry: false });
  const [switching, setSwitching] = useState(false);

  if (isLoading) {
    return (
      <PreferencesPane>
        <PreferencesGroup label="Account">
          <div aria-busy className="pt-1.5">
            <div className="flex items-center gap-3 rounded-lg border border-border bg-bg-secondary px-3.5 py-3">
              <Skeleton circle className="size-8" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-2 h-5">
                  <Skeleton className="h-3 w-28" />
                  <Skeleton className="h-5 w-20 rounded-full" />
                </div>
                <div className="mt-0.5 flex items-center h-4">
                  <Skeleton className="h-2.5 w-48" />
                </div>
              </div>
              <Skeleton className="h-7 w-16 rounded-md" />
              <Skeleton className="h-7 w-20 rounded-md" />
            </div>
          </div>
        </PreferencesGroup>
      </PreferencesPane>
    );
  }

  const signedIn = !!status?.authenticated;

  return (
    <PreferencesPane>
      <PreferencesGroup
        label="Account"
        action={
          switching && (
            <button onClick={() => setSwitching(false)} className="cursor-pointer text-[11px] text-text-muted hover:text-text">
              Cancel
            </button>
          )
        }
      >
        {signedIn && !switching && status && <AccountCard status={status} onSwitch={() => setSwitching(true)} />}
        {(!signedIn || switching) && <SignInRows onSignedIn={() => setSwitching(false)} />}
      </PreferencesGroup>
      <GitLabGroup />
      <PreferencesGroup label="Pull requests">
        <PrWorkRow />
        <AutoWorktreeRow />
      </PreferencesGroup>
      <PreferencesGroup label="What it is used for">
        <ul className="flex flex-col gap-1.5 pt-1.5 text-[12px] text-text-secondary">
          <li>Listing and opening pull requests of the open repository.</li>
          <li>Pulling review comments from a pull request into the diff.</li>
          <li>Posting your review to a pull request, only when you choose to.</li>
        </ul>
      </PreferencesGroup>
    </PreferencesPane>
  );
}
