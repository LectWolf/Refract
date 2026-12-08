import { ImageOff } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Tooltip } from './Tooltip';

interface SafeImageProps {
  src: string;
  alt: string;
  className?: string;
  fallbackClassName?: string;
  fallbackSize?: 'xs' | 'sm' | 'md';
  errorLabel?: string;
  onClick?: () => void;
}

export function SafeImage({
  src,
  alt,
  className = '',
  fallbackClassName,
  fallbackSize = 'md',
  errorLabel = '图片加载失败',
  onClick,
}: SafeImageProps) {
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    setFailed(false);
  }, [src]);

  if (!failed && src) {
    return (
      <img
        src={src}
        alt={alt}
        onClick={onClick}
        onError={() => setFailed(true)}
        className={className}
      />
    );
  }

  const baseFallback =
    'flex flex-col items-center justify-center bg-gradient-to-br from-rose-500/8 via-neutral-100 to-neutral-200/70 text-neutral-500 dark:from-rose-500/12 dark:via-[#1a1a21] dark:to-[#121217] dark:text-neutral-400';

  if (fallbackSize === 'xs') {
    return (
      <Tooltip content={errorLabel}>
        <div
          onClick={onClick}
          className={`${baseFallback} ${fallbackClassName || className}`}
        >
          <ImageOff className="h-3.5 w-3.5 text-rose-400" />
        </div>
      </Tooltip>
    );
  }

  if (fallbackSize === 'sm') {
    return (
      <Tooltip content={errorLabel}>
        <div
          onClick={onClick}
          className={`${baseFallback} ${fallbackClassName || className}`}
        >
          <ImageOff className="h-4 w-4 text-rose-400" />
        </div>
      </Tooltip>
    );
  }

  return (
    <div
      onClick={onClick}
      className={`${baseFallback} p-3 text-center ${fallbackClassName || className}`}
    >
      <div className="flex h-9 w-9 items-center justify-center rounded-xl bg-rose-500/12 text-rose-500 dark:text-rose-400">
        <ImageOff className="h-4 w-4" />
      </div>
      <span className="mt-2 text-xs font-medium text-neutral-700 dark:text-neutral-200">
        {errorLabel}
      </span>
      <span className="mt-0.5 text-[10px] text-neutral-400">链接不可访问或格式不受支持</span>
    </div>
  );
}
