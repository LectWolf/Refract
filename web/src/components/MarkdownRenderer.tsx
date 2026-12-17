import { Fragment, type ReactNode } from 'react';

interface Props {
  content: string;
  className?: string;
}

const announcementImage = /^!\[([^\]]*)\]\((\/announcements\/[a-z0-9][a-z0-9_-]*\.(?:png|webp|jpe?g))\)$/i;

function isSafeUrl(raw: string): boolean {
  const trimmed = raw.trim().toLowerCase();
  return (
    trimmed.startsWith('https://') ||
    trimmed.startsWith('http://') ||
    trimmed.startsWith('mailto:')
  );
}

function renderInline(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let i = 0;
  let keyIdx = 0;
  let buffer = '';

  const flushBuffer = () => {
    if (buffer) {
      nodes.push(<Fragment key={`t-${keyIdx++}`}>{buffer}</Fragment>);
      buffer = '';
    }
  };

  while (i < text.length) {
    // Inline code `...`
    if (text[i] === '`') {
      const end = text.indexOf('`', i + 1);
      if (end !== -1) {
        flushBuffer();
        nodes.push(
          <code
            key={`c-${keyIdx++}`}
            className="rounded bg-neutral-200/75 px-1.5 py-0.5 font-mono text-[11px] text-neutral-800 dark:bg-white/10 dark:text-neutral-100"
          >
            {text.slice(i + 1, end)}
          </code>,
        );
        i = end + 1;
        continue;
      }
    }

    // Markdown link [label](url)
    if (text[i] === '[') {
      const closeBracket = text.indexOf(']', i + 1);
      if (closeBracket !== -1 && text[closeBracket + 1] === '(') {
        const closeParen = text.indexOf(')', closeBracket + 2);
        if (closeParen !== -1) {
          const label = text.slice(i + 1, closeBracket);
          const url = text.slice(closeBracket + 2, closeParen).trim();
          if (isSafeUrl(url)) {
            flushBuffer();
            nodes.push(
              <a
                key={`a-${keyIdx++}`}
                href={url}
                target="_blank"
                rel="noreferrer"
                className="font-medium text-emerald-600 underline decoration-emerald-500/40 underline-offset-2 hover:text-emerald-500 dark:text-emerald-400"
              >
                {label}
              </a>,
            );
            i = closeParen + 1;
            continue;
          }
        }
      }
    }

    // Bold **...**
    if (text.startsWith('**', i)) {
      const end = text.indexOf('**', i + 2);
      if (end !== -1 && end > i + 2) {
        flushBuffer();
        nodes.push(
          <strong
            key={`b-${keyIdx++}`}
            className="font-semibold text-neutral-900 dark:text-white"
          >
            {renderInline(text.slice(i + 2, end))}
          </strong>,
        );
        i = end + 2;
        continue;
      }
    }

    // Strikethrough ~~...~~
    if (text.startsWith('~~', i)) {
      const end = text.indexOf('~~', i + 2);
      if (end !== -1 && end > i + 2) {
        flushBuffer();
        nodes.push(
          <del key={`d-${keyIdx++}`} className="text-neutral-400">
            {renderInline(text.slice(i + 2, end))}
          </del>,
        );
        i = end + 2;
        continue;
      }
    }

    // Italic *...* (not followed/preceded by another *)
    if (text[i] === '*' && text[i + 1] !== '*') {
      const end = text.indexOf('*', i + 1);
      if (end !== -1 && end > i + 1 && text[end - 1] !== ' ') {
        flushBuffer();
        nodes.push(
          <em key={`i-${keyIdx++}`} className="italic">
            {renderInline(text.slice(i + 1, end))}
          </em>,
        );
        i = end + 1;
        continue;
      }
    }

    // Bare URL https://... or http://...
    if (text.startsWith('https://', i) || text.startsWith('http://', i)) {
      const rest = text.slice(i);
      const match = /^https?:\/\/[^\s)<>]+/.exec(rest);
      if (match) {
        const url = match[0].replace(/[.,;:!?]+$/, '');
        if (isSafeUrl(url)) {
          flushBuffer();
          nodes.push(
            <a
              key={`u-${keyIdx++}`}
              href={url}
              target="_blank"
              rel="noreferrer"
              className="break-all text-emerald-600 underline decoration-emerald-500/40 underline-offset-2 hover:text-emerald-500 dark:text-emerald-400"
            >
              {url}
            </a>,
          );
          i += url.length;
          continue;
        }
      }
    }

    buffer += text[i];
    i += 1;
  }

  flushBuffer();
  return nodes;
}

export function MarkdownRenderer({ content, className = '' }: Props) {
  const lines = content.replace(/\r\n/g, '\n').split('\n');
  const blocks: ReactNode[] = [];
  let idx = 0;
  let blockKey = 0;

  while (idx < lines.length) {
    const line = lines[idx];
    const trimmed = line.trim();

    if (!trimmed) {
      idx += 1;
      continue;
    }

    const image = announcementImage.exec(trimmed);
    if (image) {
      const [, alt, src] = image;
      blocks.push(
        <img
          key={`img-${blockKey++}`}
          src={src}
          alt={alt}
          decoding="async"
          className="my-2 block h-auto w-full max-w-[520px] rounded-lg"
        />,
      );
      idx += 1;
      continue;
    }

    // Fenced code block ```
    if (trimmed.startsWith('```')) {
      const lang = trimmed.slice(3).trim();
      const codeLines: string[] = [];
      idx += 1;
      while (idx < lines.length && !lines[idx].trim().startsWith('```')) {
        codeLines.push(lines[idx]);
        idx += 1;
      }
      if (idx < lines.length) idx += 1;
      blocks.push(
        <pre
          key={`pre-${blockKey++}`}
          className="overflow-x-auto rounded-lg border border-neutral-200/80 bg-neutral-900 px-3 py-2.5 font-mono text-[11.5px] leading-relaxed text-neutral-100 dark:border-white/10 dark:bg-black/45"
        >
          {lang && (
            <div className="mb-1 text-[10px] uppercase tracking-wider text-neutral-400">
              {lang}
            </div>
          )}
          <code>{codeLines.join('\n')}</code>
        </pre>,
      );
      continue;
    }

    // Horizontal rule
    if (/^(-{3,}|\*{3,}|_{3,})$/.test(trimmed)) {
      blocks.push(
        <hr
          key={`hr-${blockKey++}`}
          className="border-neutral-200/80 dark:border-white/10"
        />,
      );
      idx += 1;
      continue;
    }

    // Headings # .. ####
    const headingMatch = /^(#{1,4})\s+(.+)$/.exec(trimmed);
    if (headingMatch) {
      const level = headingMatch[1].length;
      const body = headingMatch[2].trim();
      const cls =
        level === 1
          ? 'text-sm font-bold text-neutral-900 dark:text-white'
          : level === 2
            ? 'text-[13px] font-bold text-neutral-900 dark:text-white'
            : 'text-xs font-semibold text-neutral-800 dark:text-neutral-100';
      blocks.push(
        <div key={`h-${blockKey++}`} className={`pt-1 ${cls}`}>
          {renderInline(body)}
        </div>,
      );
      idx += 1;
      continue;
    }

    // Blockquote >
    if (trimmed.startsWith('>')) {
      const quoteLines: string[] = [];
      while (idx < lines.length && lines[idx].trim().startsWith('>')) {
        quoteLines.push(lines[idx].trim().replace(/^>\s?/, ''));
        idx += 1;
      }
      blocks.push(
        <blockquote
          key={`q-${blockKey++}`}
          className="border-l-2 border-emerald-500/50 pl-3 text-xs leading-relaxed text-neutral-600 dark:text-neutral-300"
        >
          {renderInline(quoteLines.join(' '))}
        </blockquote>,
      );
      continue;
    }

    // Unordered list - / * / +
    if (/^[-*+]\s+/.test(trimmed)) {
      const items: string[] = [];
      while (idx < lines.length && /^[-*+]\s+/.test(lines[idx].trim())) {
        items.push(lines[idx].trim().replace(/^[-*+]\s+/, ''));
        idx += 1;
      }
      blocks.push(
        <ul
          key={`ul-${blockKey++}`}
          className="list-disc space-y-1 pl-4 text-xs leading-relaxed text-neutral-600 marker:text-neutral-400 dark:text-neutral-300"
        >
          {items.map((item, j) => (
            <li key={j}>{renderInline(item)}</li>
          ))}
        </ul>,
      );
      continue;
    }

    // Ordered list 1.
    if (/^\d+\.\s+/.test(trimmed)) {
      const items: string[] = [];
      while (idx < lines.length && /^\d+\.\s+/.test(lines[idx].trim())) {
        items.push(lines[idx].trim().replace(/^\d+\.\s+/, ''));
        idx += 1;
      }
      blocks.push(
        <ol
          key={`ol-${blockKey++}`}
          className="list-decimal space-y-1 pl-4 text-xs leading-relaxed text-neutral-600 marker:text-neutral-400 dark:text-neutral-300"
        >
          {items.map((item, j) => (
            <li key={j}>{renderInline(item)}</li>
          ))}
        </ol>,
      );
      continue;
    }

    // Paragraph (consecutive non-special lines)
    const paraLines: string[] = [];
    while (idx < lines.length) {
      const cur = lines[idx].trim();
      if (
        !cur ||
        announcementImage.test(cur) ||
        cur.startsWith('```') ||
        cur.startsWith('>') ||
        /^(#{1,4})\s+/.test(cur) ||
        /^[-*+]\s+/.test(cur) ||
        /^\d+\.\s+/.test(cur) ||
        /^(-{3,}|\*{3,}|_{3,})$/.test(cur)
      ) {
        break;
      }
      paraLines.push(cur);
      idx += 1;
    }
    if (paraLines.length > 0) {
      blocks.push(
        <p
          key={`p-${blockKey++}`}
          className="text-xs leading-relaxed text-neutral-600 dark:text-neutral-300"
        >
          {paraLines.map((pl, j) => (
            <Fragment key={j}>
              {j > 0 && <br />}
              {renderInline(pl)}
            </Fragment>
          ))}
        </p>,
      );
    }
  }

  return <div className={`space-y-2 ${className}`}>{blocks}</div>;
}
