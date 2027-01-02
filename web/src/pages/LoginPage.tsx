import { AnimatePresence, motion } from 'framer-motion';
import { useEffect, useState, type FormEvent } from 'react';
import { ArrowLeft, Lock, Mail, Send, ShieldCheck, UserPlus } from 'lucide-react';
import { PublicNavbar } from '../components/PublicNavbar';
import { SiteLogo } from '../components/SiteLogo';
import { StarterBenefits } from '../components/StarterBenefits';
import { Checkbox } from '../components/ui/Checkbox';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import {
  clearPendingAffCode,
  getPendingAffCode,
  loginWithPassword,
  registerUser,
  resetForgotPassword,
  sendEmailVerifyCode,
  sendForgotPasswordCode,
} from '../lib/api';
import type { AuthUser, PublicCatalog, SiteSettings } from '../lib/types';
import { FormInput } from '../components/ui/FormField';

interface LoginPageProps {
  path: string;
  navigate: (to: string, replace?: boolean) => void;
  dark: boolean;
  onToggleDark: () => void;
  initialMode?: 'login' | 'register';
  site?: SiteSettings | null;
  catalog?: PublicCatalog | null;
  onLoginSuccess: (user: AuthUser) => void;
}

export function LoginPage({
  path,
  navigate,
  dark,
  onToggleDark,
  initialMode = 'login',
  site,
  catalog,
  onLoginSuccess,
}: LoginPageProps) {
  const [mode, setMode] = useState<'login' | 'register' | 'forgot'>(
    path === '/register' ? 'register' : initialMode,
  );
  const [identifier, setIdentifier] = useState('');
  const [username, setUsername] = useState('');
  const [email, setEmail] = useState('');
  const [emailCode, setEmailCode] = useState('');
  const [sendingCode, setSendingCode] = useState(false);
  const [codeCooldown, setCodeCooldown] = useState(0);
  const [password, setPassword] = useState('');
  const [confirmPassword, setConfirmPassword] = useState('');
  const [rememberMe, setRememberMe] = useState(true);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const registrationClosed = site?.registration_enabled === false;
  const siteName = site?.site_name?.trim() || 'Refract';
  const emailVerifyRequired = Boolean(site?.email_verify_enabled);
  const emailWhitelistRequired = Boolean(
    site?.email_whitelist_enabled && (site?.email_allowed_domains?.length ?? 0) > 0,
  );

  useEffect(() => {
    if (codeCooldown <= 0) return;
    const t = window.setTimeout(() => setCodeCooldown((c) => Math.max(0, c - 1)), 1000);
    return () => window.clearTimeout(t);
  }, [codeCooldown]);

  const handleSendVerifyCode = async () => {
    setError(null);
    setNotice(null);
    if (!email.trim() || !email.includes('@')) {
      setError('请先填写有效的邮箱地址');
      return;
    }
    setSendingCode(true);
    try {
      const res =
        mode === 'forgot'
          ? await sendForgotPasswordCode(email.trim())
          : await sendEmailVerifyCode(email.trim());
      setCodeCooldown(res.cooldown_seconds || 60);
      setNotice('验证码已发送至您的邮箱，15 分钟内有效');
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSendingCode(false);
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    setNotice(null);
    setLoading(true);
    try {
      if (mode === 'login') {
        if (!identifier.trim() || !password) {
          throw new Error('请输入用户名或邮箱以及密码');
        }
        const res = await loginWithPassword(identifier.trim(), password, rememberMe);
        onLoginSuccess(res.user);
      } else if (mode === 'forgot') {
        if (!email.trim() || !email.includes('@')) {
          throw new Error('请输入有效的账号邮箱');
        }
        if (!emailCode.trim()) {
          throw new Error('请输入邮箱验证码');
        }
        if (password.length < 6) {
          throw new Error('新密码长度至少为 6 位');
        }
        if (password !== confirmPassword) {
          throw new Error('两次输入的新密码不一致');
        }
        await resetForgotPassword({
          email: email.trim(),
          email_code: emailCode.trim(),
          new_password: password,
        });
        setMode('login');
        setIdentifier(email.trim());
        setPassword('');
        setConfirmPassword('');
        setEmailCode('');
        setNotice('密码重置成功，请使用新密码登录');
      } else {
        if (registrationClosed) {
          throw new Error('当前站点暂未开放新用户注册');
        }
        if (!username.trim() || password.length < 6) {
          throw new Error('请填写用户名并设置至少 6 位密码');
        }
        if ((emailVerifyRequired || emailWhitelistRequired) && (!email.trim() || !email.includes('@'))) {
          throw new Error('请填写有效的邮箱地址');
        }
        if (emailVerifyRequired && !emailCode.trim()) {
          throw new Error('请输入邮箱验证码');
        }
        const pendingAff = getPendingAffCode();
        const res = await registerUser(
          username.trim(),
          email.trim(),
          password,
          pendingAff || undefined,
          emailVerifyRequired ? emailCode.trim() : undefined,
        );
        if (pendingAff) {
          clearPendingAffCode();
        }
        onLoginSuccess(res.user);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="min-h-screen bg-[#F5F6F7] text-[#111113] dark:bg-[#09090B] dark:text-[#FAFAFA]">
      <PublicNavbar
        path={path}
        navigate={navigate}
        dark={dark}
        onToggleDark={onToggleDark}
        currentUser={null}
        hasAdminAccess={false}
        site={site}
      />

      <div className="prism-bg-subtle flex min-h-[calc(100vh-4rem)] items-center justify-center px-4 py-12">
        <motion.div
          initial={{ opacity: 0, y: 10 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
          className="w-full max-w-[440px] space-y-4"
        >
          <button
            type="button"
            onClick={() => navigate('/')}
            className="inline-flex items-center gap-1.5 text-xs font-medium text-neutral-500 transition hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-white"
          >
            <ArrowLeft className="h-3.5 w-3.5" />
            <span>返回官网首页</span>
          </button>

          <div className="surface-card rounded-3xl p-8">
            <div className="mb-6 flex items-center gap-3">
              <div className="flex h-10 w-10 items-center justify-center rounded-2xl bg-gradient-to-br from-emerald-500/20 via-sky-500/15 to-indigo-500/20 ring-1 ring-emerald-500/30">
                <SiteLogo size={23} src={site?.site_logo_data_url} />
              </div>
              <div>
                <div className="text-sm font-semibold tracking-tight text-neutral-900 dark:text-white">
                  {siteName}
                </div>
                <div className="text-[11px] text-neutral-500 dark:text-neutral-400">
                  AI API 控制台
                </div>
              </div>
            </div>

            {mode !== 'forgot' ? (
              <SegmentedControl
                layoutId="auth-mode-seg"
                fullWidth
                value={mode}
                onChange={(v) => {
                  const next = v as 'login' | 'register';
                  setMode(next);
                  setError(null);
                  setNotice(null);
                  navigate(next === 'login' ? '/login' : '/register', true);
                }}
                options={[
                  { value: 'login', label: '登录账号', icon: <ShieldCheck className="h-3.5 w-3.5" /> },
                  { value: 'register', label: '创建账号', icon: <UserPlus className="h-3.5 w-3.5" /> },
                ]}
                className="mb-6"
              />
            ) : (
              <button
                type="button"
                onClick={() => {
                  setMode('login');
                  setError(null);
                  setNotice(null);
                  setPassword('');
                  setConfirmPassword('');
                }}
                className="mb-5 inline-flex items-center gap-1.5 text-xs font-medium text-neutral-500 transition hover:text-neutral-900 dark:text-neutral-400 dark:hover:text-white"
              >
                <ArrowLeft className="h-3.5 w-3.5" />
                返回账号登录
              </button>
            )}

            <div className="mb-5">
              <h1 className="text-xl font-semibold tracking-tight text-neutral-900 dark:text-white">
                {mode === 'login'
                  ? '欢迎回来'
                  : mode === 'forgot'
                    ? '找回 / 重置密码'
                    : `创建 ${siteName} 账号`}
              </h1>
              <p className="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                {mode === 'login'
                  ? '请输入账号信息继续使用'
                  : mode === 'forgot'
                    ? '通过绑定邮箱接收一次性验证码以重设登录密码'
                    : '填写以下信息完成注册'}
              </p>
            </div>

            {mode === 'register' && !registrationClosed && <div className="mb-5"><StarterBenefits catalog={catalog} /></div>}

            {notice && (
              <div className="mb-4 rounded-xl border border-emerald-500/30 bg-emerald-500/10 px-3.5 py-2.5 text-xs text-emerald-700 dark:text-emerald-300">
                {notice}
              </div>
            )}

            {error && (
              <div className="mb-4 rounded-xl border border-rose-500/30 bg-rose-500/8 px-3.5 py-2.5 text-xs text-rose-600 dark:text-rose-300">
                {error}
              </div>
            )}

            <AnimatePresence mode="wait">
              <motion.form
                key={mode}
                autoComplete={mode === 'login' ? 'on' : 'off'}
                initial={{ opacity: 0, y: 6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, y: -6 }}
                transition={{ duration: 0.16 }}
                onSubmit={handleSubmit}
                className="space-y-3.5"
              >
                {mode === 'login' ? (
                  <>
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        用户名或邮箱
                      </label>
                      <div className="relative">
                        <Mail className="pointer-events-none absolute top-1/2 left-3.5 h-4 w-4 -translate-y-1/2 text-neutral-400" />
                        <input
                          name="username"
                          value={identifier}
                          onChange={(e) => setIdentifier(e.target.value)}
                          placeholder="请输入用户名或邮箱"
                          autoComplete="username"
                          autoFocus
                          className="input-field h-11 pr-3.5 pl-10 text-sm"
                        />
                      </div>
                    </div>

                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        密码
                      </label>
                      <div className="relative">
                        <Lock className="pointer-events-none absolute top-1/2 left-3.5 h-4 w-4 -translate-y-1/2 text-neutral-400" />
                        <input
                          name="password"
                          type="password"
                          value={password}
                          onChange={(e) => setPassword(e.target.value)}
                          placeholder="请输入密码"
                          autoComplete="current-password"
                          className="input-field h-11 pr-3.5 pl-10 text-sm"
                        />
                      </div>
                    </div>

                    <div className="flex items-center justify-between pt-0.5">
                      <Checkbox
                        checked={rememberMe}
                        onChange={setRememberMe}
                        label="保持登录状态"
                        className="text-xs text-neutral-600 dark:text-neutral-300"
                      />
                      <div className="flex items-center gap-3">
                        <button
                          type="button"
                          onClick={() => {
                            setMode('forgot');
                            setError(null);
                            setNotice(null);
                            setPassword('');
                          }}
                          className="text-xs text-neutral-500 transition hover:text-neutral-900 hover:underline dark:text-neutral-400 dark:hover:text-white"
                        >
                          忘记密码？
                        </button>
                        <button
                          type="button"
                          onClick={() => {
                            setMode('register');
                            setError(null);
                            setNotice(null);
                            navigate('/register', true);
                          }}
                          className="text-xs font-medium text-emerald-600 hover:underline dark:text-emerald-400"
                        >
                          注册新账号
                        </button>
                      </div>
                    </div>

                    <button
                      type="submit"
                      disabled={loading}
                      className="btn-primary mt-1 h-11 w-full text-sm disabled:opacity-50"
                    >
                      <ShieldCheck className="h-4 w-4" />
                      <span>{loading ? '正在登录...' : '登录'}</span>
                    </button>
                  </>
                ) : mode === 'forgot' ? (
                  <>
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        账号绑定邮箱
                      </label>
                      <FormInput
                        type="email"
                        value={email}
                        onChange={(e) => setEmail(e.target.value)}
                        placeholder="name@example.com"
                        className="input-field h-10 px-3.5 text-sm"
                      />
                    </div>
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        邮箱验证码
                      </label>
                      <div className="flex gap-2">
                        <FormInput
                          value={emailCode}
                          onChange={(e) => setEmailCode(e.target.value)}
                          placeholder="6 位数字验证码"
                          maxLength={8}
                          className="input-field font-mono-num h-10 flex-1 px-3.5 text-sm"
                        />
                        <button
                          type="button"
                          disabled={sendingCode || codeCooldown > 0}
                          onClick={() => void handleSendVerifyCode()}
                          className="btn-secondary h-10 shrink-0 px-3 text-xs disabled:opacity-50"
                        >
                          <Send className="h-3.5 w-3.5" />
                          {codeCooldown > 0
                            ? `${codeCooldown}s`
                            : sendingCode
                              ? '发送中...'
                              : '发送验证码'}
                        </button>
                      </div>
                    </div>
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        新密码
                      </label>
                      <FormInput
                        type="password"
                        value={password}
                        onChange={(e) => setPassword(e.target.value)}
                        placeholder="至少 6 位新密码"
                        className="input-field h-10 px-3.5 text-sm"
                      />
                    </div>
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        确认新密码
                      </label>
                      <FormInput
                        type="password"
                        value={confirmPassword}
                        onChange={(e) => setConfirmPassword(e.target.value)}
                        placeholder="再次输入新密码"
                        className="input-field h-10 px-3.5 text-sm"
                      />
                    </div>
                    <button
                      type="submit"
                      disabled={loading}
                      className="btn-primary mt-1 h-10 w-full text-sm disabled:opacity-50"
                    >
                      <Lock className="h-4 w-4" />
                      <span>{loading ? '正在重置...' : '确认重置密码'}</span>
                    </button>
                  </>
                ) : registrationClosed ? (
                  <div className="rounded-2xl border border-amber-500/30 bg-amber-500/8 p-4 text-xs leading-relaxed text-amber-700 dark:text-amber-300">
                    当前站点管理员已关闭公开注册通道，如需开通账号请联系站点管理员。
                  </div>
                ) : (
                  <>
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        用户名
                      </label>
                      <FormInput
                        value={username}
                        onChange={(e) => setUsername(e.target.value)}
                        placeholder="2~48 个字符"
                        className="input-field h-10 px-3.5 text-sm"
                      />
                    </div>
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        邮箱{emailVerifyRequired || emailWhitelistRequired ? '（必填）' : '（可选）'}
                      </label>
                      <FormInput
                        type="email"
                        value={email}
                        onChange={(e) => setEmail(e.target.value)}
                        placeholder="name@example.com"
                        className="input-field h-10 px-3.5 text-sm"
                      />
                      {emailWhitelistRequired && (
                        <p className="mt-1 text-[11px] text-neutral-400">
                          支持后缀：
                          {site?.email_allowed_domains
                            ?.slice(0, 6)
                            .map((d) => `@${d.replace(/^@+/, '')}`)
                            .join('、')}
                        </p>
                      )}
                    </div>
                    {emailVerifyRequired && (
                      <div>
                        <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                          邮箱验证码
                        </label>
                        <div className="flex gap-2">
                          <FormInput
                            value={emailCode}
                            onChange={(e) => setEmailCode(e.target.value)}
                            placeholder="6 位数字验证码"
                            maxLength={8}
                            className="input-field font-mono-num h-10 flex-1 px-3.5 text-sm"
                          />
                          <button
                            type="button"
                            disabled={sendingCode || codeCooldown > 0}
                            onClick={() => void handleSendVerifyCode()}
                            className="btn-secondary h-10 shrink-0 px-3 text-xs disabled:opacity-50"
                          >
                            <Send className="h-3.5 w-3.5" />
                            {codeCooldown > 0
                              ? `${codeCooldown}s`
                              : sendingCode
                                ? '发送中...'
                                : '发送验证码'}
                          </button>
                        </div>
                      </div>
                    )}
                    <div>
                      <label className="mb-1.5 block text-xs font-medium text-neutral-700 dark:text-neutral-300">
                        设置密码
                      </label>
                      <FormInput
                        type="password"
                        value={password}
                        onChange={(e) => setPassword(e.target.value)}
                        placeholder="至少 6 位密码"
                        className="input-field h-10 px-3.5 text-sm"
                      />
                    </div>

                    <button
                      type="submit"
                      disabled={loading}
                      className="btn-primary mt-1 h-10 w-full text-sm disabled:opacity-50"
                    >
                      <UserPlus className="h-4 w-4" />
                      <span>{loading ? '提交中...' : '创建账号'}</span>
                    </button>
                  </>
                )}
              </motion.form>
            </AnimatePresence>
          </div>
        </motion.div>
      </div>
    </div>
  );
}
