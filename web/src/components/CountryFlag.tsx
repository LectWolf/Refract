import type { ReactNode } from 'react';

export function countryDisplayName(code: string | undefined | null): string {
  const c = (code || '').trim().toUpperCase();
  switch (c) {
    case 'HK':
      return '香港';
    case 'JP':
      return '日本';
    case 'SG':
      return '新加坡';
    case 'US':
      return '美国';
    case 'TW':
      return '台湾';
    case 'KR':
      return '韩国';
    case 'GB':
    case 'UK':
      return '英国';
    case 'DE':
      return '德国';
    case 'FR':
      return '法国';
    case 'NL':
      return '荷兰';
    case 'AU':
      return '澳大利亚';
    case 'CA':
      return '加拿大';
    case 'IN':
      return '印度';
    case 'RU':
      return '俄罗斯';
    case 'TR':
      return '土耳其';
    case 'MY':
      return '马来西亚';
    case 'VN':
      return '越南';
    case 'TH':
      return '泰国';
    case 'CH':
      return '瑞士';
    case 'SE':
      return '瑞典';
    case 'BR':
      return '巴西';
    default:
      return '其他地区';
  }
}

export function CountryFlag({
  code,
  className = '',
}: {
  code: string | undefined | null;
  className?: string;
}) {
  const c = (code || 'OTHER').trim().toUpperCase();
  const label = countryDisplayName(c);

  const svgByCode: Record<string, ReactNode> = {
    HK: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#DE2910" />
        <path
          d="M12 4.3c1 1.4 0.3 3-0.7 3.8 1.5-0.2 2.8 0.9 2.7 2.2-1.2-0.7-2.6-0.3-3.1 0.8 0.9 1.1 0.4 2.8-0.9 3.3-0.2-1.4-1.3-2.2-2.5-2.1 0.8-1.1 0.5-2.6-0.6-3.2 1.3-0.1 2.2-1.1 2.2-2.4-0.9 0.9-1.2 2.2-0.4 3.2"
          fill="#FFFFFF"
          opacity="0.92"
        />
        <circle cx="12" cy="9" r="1.4" fill="#FFFFFF" />
      </svg>
    ),
    JP: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#FFFFFF" />
        <circle cx="12" cy="9" r="4.8" fill="#BC002D" />
      </svg>
    ),
    SG: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="9" fill="#EF3340" />
        <rect y="9" width="24" height="9" fill="#FFFFFF" />
        <circle cx="6.2" cy="4.5" r="2.7" fill="#FFFFFF" />
        <circle cx="7.3" cy="4.5" r="2.4" fill="#EF3340" />
        <circle cx="8.6" cy="3.5" r="0.55" fill="#FFFFFF" />
        <circle cx="9.8" cy="4.8" r="0.55" fill="#FFFFFF" />
        <circle cx="8.1" cy="5.7" r="0.55" fill="#FFFFFF" />
      </svg>
    ),
    US: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#FFFFFF" />
        <rect y="0" width="24" height="2.4" fill="#B22234" />
        <rect y="4.8" width="24" height="2.4" fill="#B22234" />
        <rect y="9.6" width="24" height="2.4" fill="#B22234" />
        <rect y="14.4" width="24" height="3.6" fill="#B22234" />
        <rect width="10.5" height="9.6" fill="#3C3B6E" />
        <circle cx="3" cy="2.6" r="0.7" fill="#FFFFFF" />
        <circle cx="6.5" cy="2.6" r="0.7" fill="#FFFFFF" />
        <circle cx="4.8" cy="4.8" r="0.7" fill="#FFFFFF" />
        <circle cx="8.2" cy="4.8" r="0.7" fill="#FFFFFF" />
        <circle cx="3" cy="7" r="0.7" fill="#FFFFFF" />
        <circle cx="6.5" cy="7" r="0.7" fill="#FFFFFF" />
      </svg>
    ),
    TW: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#FE0000" />
        <rect width="12" height="9" fill="#000095" />
        <circle cx="6" cy="4.5" r="2.3" fill="#FFFFFF" />
      </svg>
    ),
    KR: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#FFFFFF" />
        <path d="M12 5a4 4 0 0 1 0 8 2 2 0 0 1 0-4 2 2 0 0 0 0-4z" fill="#CD2E3A" />
        <path d="M12 13a4 4 0 0 1 0-8 2 2 0 0 1 0 4 2 2 0 0 0 0 4z" fill="#0047A0" />
        <path d="M4.2 3.2l2.2 1.8M4.8 2.4l2.2 1.8M17 13.8l2.2-1.8M17.6 14.6l2.2-1.8" stroke="#111111" strokeWidth="1" />
      </svg>
    ),
    GB: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#012169" />
        <path d="M0 0l24 18M24 0L0 18" stroke="#FFFFFF" strokeWidth="3" />
        <path d="M0 0l24 18M24 0L0 18" stroke="#C8102E" strokeWidth="1.5" />
        <path d="M12 0v18M0 9h24" stroke="#FFFFFF" strokeWidth="4.6" />
        <path d="M12 0v18M0 9h24" stroke="#C8102E" strokeWidth="2.6" />
      </svg>
    ),
    DE: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="6" fill="#111111" />
        <rect y="6" width="24" height="6" fill="#DD0000" />
        <rect y="12" width="24" height="6" fill="#FFCE00" />
      </svg>
    ),
    FR: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="8" height="18" fill="#0055A4" />
        <rect x="8" width="8" height="18" fill="#FFFFFF" />
        <rect x="16" width="8" height="18" fill="#EF4135" />
      </svg>
    ),
    NL: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="6" fill="#AE1C28" />
        <rect y="6" width="24" height="6" fill="#FFFFFF" />
        <rect y="12" width="24" height="6" fill="#21468B" />
      </svg>
    ),
    AU: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#012169" />
        <path d="M0 0l10 7.5M10 0L0 7.5" stroke="#FFFFFF" strokeWidth="1.5" />
        <path d="M5 0v7.5M0 3.75h10" stroke="#C8102E" strokeWidth="1.5" />
        <circle cx="17.5" cy="5.5" r="1.1" fill="#FFFFFF" />
        <circle cx="15" cy="10.5" r="0.9" fill="#FFFFFF" />
        <circle cx="19.5" cy="11.5" r="0.9" fill="#FFFFFF" />
        <circle cx="17" cy="14" r="1.2" fill="#FFFFFF" />
      </svg>
    ),
    CA: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#FFFFFF" />
        <rect width="6" height="18" fill="#FF0000" />
        <rect x="18" width="6" height="18" fill="#FF0000" />
        <path d="M12 4l1.2 3 2.8-0.6-1.4 2.4 1.8 1.2-2.6 0.6-0.6 2.8h-2.4l-0.6-2.8-2.6-0.6 1.8-1.2-1.4-2.4 2.8 0.6z" fill="#FF0000" />
      </svg>
    ),
    IN: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="6" fill="#FF9933" />
        <rect y="6" width="24" height="6" fill="#FFFFFF" />
        <rect y="12" width="24" height="6" fill="#138808" />
        <circle cx="12" cy="9" r="2.1" fill="none" stroke="#000080" strokeWidth="0.9" />
      </svg>
    ),
    RU: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="6" fill="#FFFFFF" />
        <rect y="6" width="24" height="6" fill="#0039A6" />
        <rect y="12" width="24" height="6" fill="#D52B1E" />
      </svg>
    ),
    TR: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#E30A17" />
        <circle cx="9.8" cy="9" r="3.6" fill="#FFFFFF" />
        <circle cx="10.9" cy="9" r="2.9" fill="#E30A17" />
        <circle cx="14.2" cy="9" r="1.2" fill="#FFFFFF" />
      </svg>
    ),
    MY: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#FFFFFF" />
        <rect y="0" width="24" height="3" fill="#CC0001" />
        <rect y="6" width="24" height="3" fill="#CC0001" />
        <rect y="12" width="24" height="3" fill="#CC0001" />
        <rect width="12" height="9.5" fill="#010066" />
        <circle cx="5.2" cy="4.7" r="2.3" fill="#FFCC00" />
        <circle cx="6.2" cy="4.7" r="1.9" fill="#010066" />
      </svg>
    ),
    VN: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#DA251D" />
        <polygon points="12,3.6 13.5,8 18,8 14.3,10.6 15.7,15 12,12.3 8.3,15 9.7,10.6 6,8 10.5,8" fill="#FFFF00" />
      </svg>
    ),
    TH: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#A51931" />
        <rect y="3" width="24" height="12" fill="#F4F5F8" />
        <rect y="6" width="24" height="6" fill="#2D2A4A" />
      </svg>
    ),
    CH: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#FF0000" />
        <rect x="10.2" y="3.5" width="3.6" height="11" fill="#FFFFFF" />
        <rect x="6.5" y="7.2" width="11" height="3.6" fill="#FFFFFF" />
      </svg>
    ),
    SE: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#006AA7" />
        <rect x="7" width="3.5" height="18" fill="#FECC00" />
        <rect y="7.25" width="24" height="3.5" fill="#FECC00" />
      </svg>
    ),
    BR: (
      <svg viewBox="0 0 24 18" className="h-full w-full">
        <rect width="24" height="18" fill="#009C3B" />
        <polygon points="12,2.5 21,9 12,15.5 3,9" fill="#FFDF00" />
        <circle cx="12" cy="9" r="3.4" fill="#002776" />
      </svg>
    ),
  };

  const icon = svgByCode[c] ?? (
    <svg viewBox="0 0 24 18" className="h-full w-full">
      <rect width="24" height="18" fill="#263143" />
      <circle cx="12" cy="9" r="5.5" fill="none" stroke="#60A5FA" strokeWidth="1.4" />
      <ellipse cx="12" cy="9" rx="2.6" ry="5.5" fill="none" stroke="#60A5FA" strokeWidth="1.2" />
      <line x1="6.5" y1="9" x2="17.5" y2="9" stroke="#60A5FA" strokeWidth="1.2" />
    </svg>
  );

  return (
    <span
      aria-label={label}
      className={`inline-flex h-3.5 w-5 shrink-0 overflow-hidden rounded-[3px] ring-1 ring-black/10 dark:ring-white/15 ${className}`}
    >
      {icon}
    </span>
  );
}
