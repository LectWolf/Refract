import { type ReactNode } from 'react';

function renderInlineMarkdown(text: string): ReactNode[] {
  const tokens: ReactNode[] = [];
  const pattern = /(\*\*[^*]+\*\*|`[^`]+`|\*[^*]+\*|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\))/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  let key = 0;

  while ((match = pattern.exec(text)) !== null) {
    if (match.index > lastIndex) {
      tokens.push(text.slice(lastIndex, match.index));
    }
    const raw = match[0];
    if (raw.startsWith('**') && raw.endsWith('**')) {
      tokens.push(
        <strong key={key++} className="font-semibold text-neutral-900 dark:text-white">
          {raw.slice(2, -2)}
        </strong>,
      );
    } else if (raw.startsWith('`') && raw.endsWith('`')) {
      tokens.push(
        <code
          key={key++}
          className="font-mono-num rounded bg-neutral-100 px-1.5 py-0.5 text-[11px] text-emerald-700 dark:bg-white/10 dark:text-emerald-300"
        >
          {raw.slice(1, -1)}
        </code>,
      );
    } else if (raw.startsWith('*') && raw.endsWith('*')) {
      tokens.push(
        <em key={key++} className="italic">
          {raw.slice(1, -1)}
        </em>,
      );
    } else if (match[2] && match[3]) {
      tokens.push(
        <a
          key={key++}
          href={match[3]}
          target="_blank"
          rel="noopener noreferrer"
          className="font-medium text-emerald-600 underline decoration-emerald-500/40 underline-offset-2 hover:text-emerald-500 dark:text-emerald-400"
        >
          {match[2]}
        </a>,
      );
    } else {
      tokens.push(raw);
    }
    lastIndex = pattern.lastIndex;
  }

  if (lastIndex < text.length) {
    tokens.push(text.slice(lastIndex));
  }
  return tokens;
}

export function MarkdownView({ content, className = '' }: { content: string; className?: string }) {
  const lines = (content || '').replace(/\r\n/g, '\n').split('\n');
  const blocks: ReactNode[] = [];
  let i = 0;
  let k = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed) {
      i += 1;
      continue;
    }

    if (trimmed.startsWith('```')) {
      const codeLines: string[] = [];
      i += 1;
      while (i < lines.length && !lines[i].trim().startsWith('```')) {
        codeLines.push(lines[i]);
        i += 1;
      }
      i += 1;
      blocks.push(
        <pre
          key={k++}
          className="overflow-x-auto rounded-xl border border-neutral-200/80 bg-neutral-950 p-3 font-mono text-[11px] text-neutral-100 dark:border-white/10"
        >
          <code>{codeLines.join('\n')}</code>
        </pre>,
      );
      continue;
    }

    if (trimmed.startsWith('### ')) {
      blocks.push(
        <h4 key={k++} className="text-xs font-bold text-neutral-900 dark:text-white">
          {renderInlineMarkdown(trimmed.slice(4))}
        </h4>,
      );
      i += 1;
      continue;
    }
    if (trimmed.startsWith('## ')) {
      blocks.push(
        <h3 key={k++} className="text-sm font-bold text-neutral-900 dark:text-white">
          {renderInlineMarkdown(trimmed.slice(3))}
        </h3>,
      );
      i += 1;
      continue;
    }
    if (trimmed.startsWith('# ')) {
      blocks.push(
        <h2 key={k++} className="text-base font-bold text-neutral-900 dark:text-white">
          {renderInlineMarkdown(trimmed.slice(2))}
        </h2>,
      );
      i += 1;
      continue;
    }

    if (trimmed.startsWith('> ')) {
      blocks.push(
        <blockquote
          key={k++}
          className="border-l-2 border-emerald-500/60 bg-emerald-500/[0.05] py-1.5 pl-3 text-xs text-neutral-600 dark:text-neutral-300"
        >
          {renderInlineMarkdown(trimmed.slice(2))}
        </blockquote>,
      );
      i += 1;
      continue;
    }

    if (trimmed.startsWith('- ') || trimmed.startsWith('* ')) {
      const items: string[] = [];
      while (i < lines.length && (lines[i].trim().startsWith('- ') || lines[i].trim().startsWith('* '))) {
        items.push(lines[i].trim().slice(2));
        i += 1;
      }
      blocks.push(
        <ul key={k++} className="list-disc space-y-1 pl-5 text-xs text-neutral-600 dark:text-neutral-300">
          {items.map((it, idx) => (
            <li key={idx}>{renderInlineMarkdown(it)}</li>
          ))}
        </ul>,
      );
      continue;
    }

    if (/^\d+\.\s+/.test(trimmed)) {
      const items: string[] = [];
      while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
        items.push(lines[i].trim().replace(/^\d+\.\s+/, ''));
        i += 1;
      }
      blocks.push(
        <ol key={k++} className="list-decimal space-y-1 pl-5 text-xs text-neutral-600 dark:text-neutral-300">
          {items.map((it, idx) => (
            <li key={idx}>{renderInlineMarkdown(it)}</li>
          ))}
        </ol>,
      );
      continue;
    }

    blocks.push(
      <p key={k++} className="text-xs leading-relaxed text-neutral-600 dark:text-neutral-300">
        {renderInlineMarkdown(trimmed)}
      </p>,
    );
    i += 1;
  }

  return <div className={`space-y-2 ${className}`}>{blocks}</div>;
}
