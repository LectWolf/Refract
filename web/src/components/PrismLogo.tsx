export function PrismLogo({
  size = 28,
  className = '',
}: {
  size?: number;
  className?: string;
}) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 36 36"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      className={className}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id="refract-prism-grad" x1="4" y1="4" x2="32" y2="32" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#4F46E5" />
          <stop offset="52%" stopColor="#06B6D4" />
          <stop offset="100%" stopColor="#10B981" />
        </linearGradient>
        <linearGradient id="refract-prism-fill" x1="18" y1="5" x2="18" y2="30" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#4F46E5" stopOpacity="0.18" />
          <stop offset="100%" stopColor="#06B6D4" stopOpacity="0.06" />
        </linearGradient>
      </defs>
      {/* Incoming beam */}
      <path
        d="M2 18.5L13.5 15.5"
        stroke="currentColor"
        strokeOpacity="0.7"
        strokeWidth="2"
        strokeLinecap="round"
      />
      {/* Refracted spectrum beams */}
      <path d="M22.5 15.5L34 11" stroke="#4F46E5" strokeWidth="2" strokeLinecap="round" />
      <path d="M23.5 18.5L34 18.5" stroke="#06B6D4" strokeWidth="2" strokeLinecap="round" />
      <path d="M22.5 21.5L34 26" stroke="#10B981" strokeWidth="2" strokeLinecap="round" />
      {/* Prism triangle */}
      <polygon
        points="18,4.5 29.5,28.5 6.5,28.5"
        fill="url(#refract-prism-fill)"
        stroke="url(#refract-prism-grad)"
        strokeWidth="2.2"
        strokeLinejoin="round"
      />
    </svg>
  );
}
