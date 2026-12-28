export function SiteLogo({
  src,
  size = 28,
  className = '',
}: {
  src?: string;
  size?: number;
  className?: string;
}) {
  return (
    <img
      src={src || '/MCII-White-Icon.svg'}
      width={size}
      height={size}
      alt=""
      className={`shrink-0 rounded-lg object-cover ${className}`}
    />
  );
}
