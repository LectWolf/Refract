import { ArrowRight, Moon, Sun } from 'lucide-react';
import { PrismLogo } from './PrismLogo';
import { Tooltip } from './ui/Tooltip';
import type { AuthUser, SiteSettings } from '../lib/types';

interface PublicNavbarProps {
  path: string;
  navigate: (to: string, replace?: boolean) => void;
  dark: boolean;
  onToggleDark: () => void;
  currentUser: AuthUser | null;
  hasAdminAccess: boolean;
  site?: SiteSettings | null;
}

export function PublicNavbar({
  path,
  navigate,
  dark,
  onToggleDark,
  currentUser,
  hasAdminAccess,
  site,
}: PublicNavbarProps) {
  const navItems = [
    { path: '/', label: '概览' },
    { path: '/models', label: '模型广场' },
    { path: '/docs', label: '接入文档' },
  ];

  const brandName = site?.site_name?.trim() || 'Refract';

  return (
    <header className="sticky top-0 z-40 border-b border-neutral-200/80 bg-white/85 backdrop-blur-xl dark:border-white/8 dark:bg-[#09090B]/85">
      <div className="mx-auto flex h-14 max-w-[1680px] items-center justify-between px-3.5 sm:h-16 sm:px-6">
        <div className="flex items-center gap-4 sm:gap-8">
          <button
            type="button"
            onClick={() => navigate('/')}
            className="flex items-center gap-2 text-left focus:outline-none sm:gap-2.5"
          >
            {site?.site_logo_data_url ? (
              <img
                src={site.site_logo_data_url}
                alt={brandName}
                className="h-6 w-6 rounded-lg object-cover"
              />
            ) : (
              <PrismLogo size={24} />
            )}
            <div className="flex items-center gap-1.5 sm:gap-2">
              <span className="text-sm font-semibold tracking-tight text-neutral-900 sm:text-base dark:text-white">
                {brandName}
              </span>
              <span className="hidden rounded-md border border-neutral-200/80 bg-neutral-100 px-1.5 py-0.5 text-[10px] font-medium text-neutral-600 sm:inline-flex dark:border-white/10 dark:bg-white/6 dark:text-neutral-300">
                {site?.site_subtitle?.trim() || '折射网关'}
              </span>
            </div>
          </button>

          <nav className="hidden items-center gap-1 md:flex">
            {navItems.map((item) => {
              const active = path === item.path;
              return (
                <button
                  key={item.path}
                  type="button"
                  onClick={() => navigate(item.path)}
                  className={`rounded-lg px-3 py-1.5 text-sm font-medium transition-colors ${
                    active
                      ? 'bg-neutral-100 text-neutral-900 dark:bg-white/10 dark:text-white'
                      : 'text-neutral-600 hover:bg-neutral-100/70 hover:text-neutral-900 dark:text-neutral-400 dark:hover:bg-white/6 dark:hover:text-neutral-100'
                  }`}
                >
                  {item.label}
                </button>
              );
            })}
          </nav>
        </div>

        <div className="flex items-center gap-1.5 sm:gap-2.5">
          <Tooltip content={dark ? '切换浅色模式' : '切换暗色模式'}>
            <button
              type="button"
              onClick={onToggleDark}
              className="btn-secondary h-9 w-9 p-0"
            >
              {dark ? <Sun className="h-4 w-4" /> : <Moon className="h-4 w-4" />}
            </button>
          </Tooltip>

          {currentUser || hasAdminAccess ? (
            <button
              type="button"
              onClick={() => navigate(hasAdminAccess ? '/console' : '/portal/keys')}
              className="btn-primary h-9 px-2.5 text-xs sm:px-3.5"
            >
              <span>{hasAdminAccess ? '进入控制台' : '控制台'}</span>
              <ArrowRight className="h-3.5 w-3.5" />
            </button>
          ) : (
            <>
              <button
                type="button"
                onClick={() => navigate('/login')}
                className="btn-secondary h-9 px-2.5 text-xs sm:px-3.5"
              >
                登录
              </button>
              <button
                type="button"
                onClick={() => navigate('/register')}
                className="btn-primary h-9 px-2.5 text-xs sm:px-3.5"
              >
                <span>立即接入</span>
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            </>
          )}
        </div>
      </div>

      {/* Mobile bottom tab row for public showcase pages (no horizontal scrolling) */}
      <nav className="grid grid-cols-3 border-t border-neutral-200/70 bg-white/75 md:hidden dark:border-white/8 dark:bg-[#09090B]/75">
        {navItems.map((item) => {
          const active = path === item.path;
          return (
            <button
              key={item.path}
              type="button"
              onClick={() => navigate(item.path)}
              className={`py-2 text-center text-xs font-medium transition-colors ${
                active
                  ? 'border-b-2 border-emerald-500 text-neutral-900 dark:text-white'
                  : 'text-neutral-500 dark:text-neutral-400'
              }`}
            >
              {item.label}
            </button>
          );
        })}
      </nav>
    </header>
  );
}
