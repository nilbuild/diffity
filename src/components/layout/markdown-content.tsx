import { memo, useMemo } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import rehypeRaw from 'rehype-raw';
import rehypeSanitize from 'rehype-sanitize';
import type { Components } from 'react-markdown';
import { useHighlighter } from '../../hooks/use-highlighter';
import { useThemeStore } from '../../hooks/use-theme';
import { MermaidDiagram } from '../mermaid-diagram';
import { rehypeMentions } from '../../lib/mentions';
import { knownProjects, rehypeProjectMentions, useProjectDirectory } from '../../features/groups/project-directory';
import { tokensToHtml } from '../../lib/syntax-token';
import { SuggestionBlock } from '../../features/suggestions/suggestion-block';
import { GuideRefLink } from '../../features/guide/guide-ref-link';
import { refFromHref } from '../../features/guide/guide-refs';
import { CopyPathButton } from '../ui/copy-path-button';

interface MarkdownContentProps {
  content: string;
}

export const MarkdownContent = memo(function MarkdownContent(props: MarkdownContentProps) {
  const { content } = props;
  const { highlight } = useHighlighter();
  const theme = useThemeStore((state) => state.theme);

  const components = useMemo<Components>(() => ({
    p({ children }) {
      return <p className="mb-1.5 last:mb-0">{children}</p>;
    },
    strong({ children }) {
      return <strong className="font-semibold text-text">{children}</strong>;
    },
    em({ children }) {
      return <em>{children}</em>;
    },
    a({ href, children }) {
      const guideRef = refFromHref(href);
      if (guideRef) {
        return <GuideRefLink guideRef={guideRef} />;
      }
      return (
        <a href={href} className="text-text underline decoration-text-muted/50 underline-offset-2 hover:decoration-text" target="_blank" rel="noopener noreferrer">
          {children}
        </a>
      );
    },
    img({ src, alt, width, height }) {
      return <img src={typeof src === 'string' ? src : undefined} alt={alt} width={width} height={height} className="inline max-w-full h-auto rounded" />;
    },
    ul({ children }) {
      return <ul className="list-disc pl-4 mb-1.5 last:mb-0">{children}</ul>;
    },
    ol({ children }) {
      return <ol className="list-decimal pl-4 mb-1.5 last:mb-0">{children}</ol>;
    },
    li({ children }) {
      return <li className="mb-0.5">{children}</li>;
    },
    blockquote({ children }) {
      return (
        <blockquote className="border-l-2 border-border pl-3 text-text-muted mb-1.5 last:mb-0">
          {children}
        </blockquote>
      );
    },
    pre({ children, node }: any) {
      const codeEl = node?.children?.find((c: any) => c.tagName === 'code');
      const isMermaid = codeEl?.properties?.className?.includes('language-mermaid');
      if (isMermaid) {
        return <>{children}</>;
      }
      return <div className="mb-1.5 last:mb-0">{children}</div>;
    },
    code({ className, children }) {
      const match = /language-(\w+)/.exec(className || '');
      const lang = match ? match[1] : null;
      const codeString = String(children).replace(/\n$/, '');

      if (lang === 'mermaid') {
        return <MermaidDiagram chart={codeString} />;
      }

      if (lang === 'suggestion') {
        return <SuggestionBlock code={codeString} />;
      }

      if (!lang) {
        return (
          <code className="px-1 py-0.5 rounded bg-bg-tertiary text-[0.9em] font-mono">
            {children}
          </code>
        );
      }

      const highlighted = highlight(codeString, `file.${lang}`, theme);

      return (
        <div className="rounded-md border border-border overflow-hidden">
          <div className="flex items-center justify-between bg-bg-secondary pl-3 pr-1 py-0.5 border-b border-border">
            <span className="text-[10px] text-text-muted font-mono">{lang}</span>
            <CopyPathButton path={codeString} label="code" className="w-5 h-5" />
          </div>
          {highlighted ? (
            <pre
              className="px-3 py-2 overflow-x-auto bg-bg text-xs leading-5 font-mono"
              style={{ color: highlighted.fg }}
              dangerouslySetInnerHTML={{ __html: highlighted.lines.map((line) => `<div>${tokensToHtml(line.tokens) || ' '}</div>`).join('') }}
            />
          ) : (
            <pre className="px-3 py-2 overflow-x-auto bg-bg text-xs leading-5 font-mono">
              <code>{codeString}</code>
            </pre>
          )}
        </div>
      );
    },
    hr() {
      return <hr className="border-border my-2" />;
    },
    h1({ children }) {
      return <p className="font-semibold text-text mb-1">{children}</p>;
    },
    h2({ children }) {
      return <p className="font-semibold text-text mb-1">{children}</p>;
    },
    h3({ children }) {
      return <p className="font-semibold text-text mb-1">{children}</p>;
    },
    del({ children }) {
      return <del className="text-text-muted">{children}</del>;
    },
    table({ children }) {
      return (
        <table className="border-collapse border border-border text-xs my-1.5">
          {children}
        </table>
      );
    },
    th({ children }) {
      return (
        <th className="border border-border px-2 py-1 bg-bg-secondary text-left font-medium">
          {children}
        </th>
      );
    },
    td({ children }) {
      return (
        <td className="border border-border px-2 py-1">{children}</td>
      );
    },
  }), [highlight, theme]);

  const rail = useProjectDirectory((state) => state.rail);
  const folders = useProjectDirectory((state) => state.folders);
  const rehypePlugins = useMemo(
    () => [rehypeRaw, rehypeSanitize, rehypeMentions, rehypeProjectMentions(knownProjects({ rail, folders }))],
    [rail, folders],
  );

  return (
    <div className="markdown-body">
      <ReactMarkdown remarkPlugins={[remarkGfm]} rehypePlugins={rehypePlugins} components={components}>
        {content}
      </ReactMarkdown>
    </div>
  );
});
