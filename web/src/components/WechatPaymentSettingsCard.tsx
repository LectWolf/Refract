import { useEffect, useRef, useState } from 'react';
import { Plus, RefreshCw, Trash2, Upload } from 'lucide-react';
import { createWechatPaymentAccount, getWechatPaymentLogin, getWechatPaymentSettings, installWechatPaymentRuntime, saveWechatPaymentSettings, startWechatPaymentLogin } from '../lib/api';
import type { WechatPaymentSettings, WechatPaymentStatus } from '../lib/types';
import { Dialog } from './ui/Dialog';
import { FormInput } from './ui/FormField';
import { Select } from './ui/Select';
import { Switch } from './ui/Switch';

async function decodeQr(file: File) {
  if (file.size > 8 * 1024 * 1024 || !['image/png', 'image/jpeg', 'image/webp'].includes(file.type)) {
    throw new Error('请选择 8 MB 以内的 PNG、JPEG 或 WebP 图片');
  }
  const image = await createImageBitmap(file);
  try {
    const scale = Math.min(1, 1600 / Math.max(image.width, image.height));
    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, Math.round(image.width * scale));
    canvas.height = Math.max(1, Math.round(image.height * scale));
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    if (!ctx) throw new Error('当前浏览器无法读取二维码');
    ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
    const { default: jsQR } = await import('jsqr');
    const code = jsQR(ctx.getImageData(0, 0, canvas.width, canvas.height).data, canvas.width, canvas.height)?.data;
    if (!code) throw new Error('图片中未识别到二维码');
    let url: URL;
    try { url = new URL(code); } catch { throw new Error('图片中没有有效的微信收款链接'); }
    if (!((url.protocol === 'wxp:' && url.hostname.startsWith('f2f'))
      || (url.protocol === 'weixin:' && url.hostname === 'wxpay')
      || (url.protocol === 'https:' && ['pay.weixin.qq.com', 'wx.tenpay.com'].includes(url.hostname)))) {
      throw new Error('请上传微信收款二维码');
    }
    return code;
  } finally { image.close(); }
}

type Notify = (message: string, kind: 'success' | 'error') => void;

function QrUpload({ onRead, onNotify, label }: { onRead: (code: string) => void; onNotify: Notify; label: string }) {
  const input = useRef<HTMLInputElement>(null);
  const [reading, setReading] = useState(false);
  return <>
    <button type="button" className="btn-secondary h-9 shrink-0 px-3 text-xs" onClick={() => input.current?.click()} disabled={reading}>
      <Upload className="h-3.5 w-3.5" />{reading ? '识别中…' : label}
    </button>
    <input ref={input} type="file" accept="image/png,image/jpeg,image/webp" hidden onChange={async (event) => {
      const file = event.target.files?.[0];
      event.target.value = '';
      if (!file) return;
      setReading(true);
      try { onRead(await decodeQr(file)); } catch (error) { onNotify(error instanceof Error ? error.message : '二维码读取失败', 'error'); }
      finally { setReading(false); }
    }} />
  </>;
}

export function WechatPaymentSettingsCard({ onNotify }: { onNotify: Notify }) {
  const [status, setStatus] = useState<WechatPaymentStatus>();
  const [draft, setDraft] = useState<WechatPaymentSettings>();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState('');
  const [amount, setAmount] = useState('');
  const [fixedCode, setFixedCode] = useState('');
  const [login, setLogin] = useState<{ account: string; attempt: string }>();
  const [loginView, setLoginView] = useState<{ state: string; image: string | null; pending: boolean }>();
  const [loginError, setLoginError] = useState('');

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const next = await getWechatPaymentSettings();
        if (alive) {
          setStatus(next);
          setDraft((current) => current ?? next.settings);
          setFailure('');
        }
      } catch (error) {
        if (alive) setFailure(error instanceof Error ? error.message : '无法获取微信支付状态');
      }
      if (alive) timer = setTimeout(refresh, 8000);
    }
    void refresh();
    return () => { alive = false; clearTimeout(timer); };
  }, []);

  useEffect(() => {
    if (!login) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll(account: string, attempt: string) {
      try {
        const result = await getWechatPaymentLogin(account, attempt, controller.signal);
        if (controller.signal.aborted) return;
        setLoginView(result);
        setLoginError('');
        if (!result.pending) return;
      } catch {
        if (controller.signal.aborted) return;
        setLoginError('暂时无法读取登录状态，正在重试');
      }
      timer = setTimeout(() => void poll(account, attempt), 2000);
    }
    void poll(login.account, login.attempt);
    return () => { controller.abort(); clearTimeout(timer); };
  }, [login]);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    try {
      await action();
      const next = await getWechatPaymentSettings();
      setStatus(next);
      setDraft((current) => current ?? next.settings);
      setFailure('');
    } catch (error) {
      onNotify(error instanceof Error ? error.message : '微信支付操作失败', 'error');
    } finally { setBusy(false); }
  }

  function update(changes: Partial<WechatPaymentSettings>) {
    setDraft((current) => current && { ...current, ...changes });
  }

  function addFixedQr() {
    if (!draft || !fixedCode || !/^\d+(\.\d{1,2})?$/.test(amount.trim()) || Number(amount) < 0.01 || Number(amount) > 1_000_000) {
      onNotify('请填写有效金额并上传该金额的微信收款码', 'error');
      return;
    }
    const cents = String(Math.round(Number(amount) * 100));
    update({ fixed_qrs: { ...draft.fixed_qrs, [cents]: fixedCode } });
    setAmount('');
    setFixedCode('');
  }

  const selectedAccount = status?.accounts.find((account) => account.id === draft?.account_id);
  const accountOptions = status?.accounts.map((account) => ({ value: account.id, label: account.alias || '微信收款账号', desc: account.online ? '在线' : '离线' })) ?? [];
  if (draft?.account_id && !selectedAccount) accountOptions.push({ value: draft.account_id, label: '已绑定的微信账号', desc: '当前无法连接' });

  return <section className="surface-card space-y-4 rounded-2xl p-4 sm:p-6">
    <header className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-1">
      <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">微信收款监听</h3>
      <div className="flex shrink-0 items-center gap-2 sm:row-span-2">
        <span className={status?.available ? 'text-xs text-emerald-600' : 'text-xs text-neutral-500'}>
          {status?.available ? '监听在线' : !status ? '正在检查' : !status.installed ? '待安装' : status.settings.enabled ? '当前不可用' : '未启用'}
        </span>
        <button type="button" className="btn-secondary h-8 w-8 p-0" aria-label="刷新微信收款状态" disabled={busy} onClick={() => void run(async () => {})}>
          <RefreshCw className={busy ? 'h-3.5 w-3.5 animate-spin' : 'h-3.5 w-3.5'} />
        </button>
      </div>
      <p className="col-span-2 text-xs text-neutral-500 sm:col-span-1">扫微信收款码付款，匹配收款通知后自动充值</p>
    </header>
    {failure && <p className="text-xs text-amber-600">{failure}</p>}
    {status && draft && <>
      {!status.installed ? <button type="button" className="btn-secondary h-9 px-3 text-xs" disabled={busy} onClick={() => void run(async () => { await installWechatPaymentRuntime(); })}>
        {busy ? '正在安装…' : '安装微信运行服务'}
      </button> : <div className="flex flex-wrap items-center gap-2">
        <div className="min-w-0 basis-full sm:max-w-72 sm:flex-1">
          <Select size="sm" options={accountOptions} value={draft.account_id} onChange={(account_id) => update({ account_id })} ariaLabel="微信收款账号" placeholder="选择微信收款账号" disabled={busy} />
        </div>
        <button type="button" className="btn-secondary h-9 px-3 text-xs" disabled={busy} onClick={() => void run(async () => {
          const account = await createWechatPaymentAccount();
          update({ account_id: account.id });
        })}><Plus className="h-3.5 w-3.5" />添加账号</button>
        <button type="button" className="btn-secondary h-9 px-3 text-xs" disabled={busy || !draft.account_id} onClick={() => void run(async () => {
          const attempt = await startWechatPaymentLogin(draft.account_id);
          setLoginView(undefined);
          setLoginError('');
          setLogin({ account: draft.account_id, attempt: attempt.id });
        })}>扫码登录</button>
      </div>}

      <div className="flex flex-wrap items-center justify-between gap-2 border-t border-neutral-200/70 pt-4 dark:border-white/10">
        <span className="text-xs font-medium">收款监听</span>
        <Switch size="sm" label="启用微信支付" checked={draft.enabled} onChange={(enabled) => update({ enabled })} disabled={busy} />
      </div>
      <div className="grid gap-4 min-[380px]:grid-cols-[minmax(0,1fr)_minmax(max-content,1fr)]">
        <label className="flex min-w-0 flex-col gap-1.5 text-xs leading-4">
          <span>付款超时（分钟）</span>
          <FormInput type="number" min={1} max={60} step={1} value={draft.timeout_minutes || ''} onChange={(event) => update({ timeout_minutes: Number(event.target.value) })} className="input-field h-9 w-full text-xs" />
        </label>
        <div className="flex min-w-0 flex-col gap-1.5 text-xs leading-4">
          <p>通用收款码</p>
          <div className="flex min-h-9 flex-wrap items-center gap-2">
            <QrUpload label={draft.generic_qr ? '更换二维码' : '上传二维码'} onRead={(generic_qr) => update({ generic_qr })} onNotify={onNotify} />
            {draft.generic_qr && <><span className="text-emerald-600">已识别</span><button className="btn-secondary h-9 w-9 p-0" type="button" aria-label="移除通用收款码" onClick={() => update({ generic_qr: '' })}><Trash2 className="h-3.5 w-3.5" /></button></>}
          </div>
        </div>
      </div>
      <div className="space-y-2 text-xs">
        <p className="font-medium">固定金额收款码</p>
        <p className="text-neutral-500">实际付款金额匹配时优先用固定码。请填写二维码本身设置的金额</p>
        <div className="flex flex-wrap items-center gap-2">
          <div className="min-w-24 flex-1 sm:max-w-28">
            <FormInput type="number" min={0.01} step={0.01} aria-label="固定收款金额" placeholder="金额（元）" value={amount} onChange={(event) => setAmount(event.target.value)} className="input-field h-9 w-full text-xs" />
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <QrUpload label={fixedCode ? '重新识别' : '上传金额码'} onRead={setFixedCode} onNotify={onNotify} />
            <button type="button" className="btn-secondary h-9 px-3 text-xs disabled:opacity-50" disabled={!fixedCode} onClick={addFixedQr}><Plus className="h-3.5 w-3.5" />添加</button>
          </div>
        </div>
        {Object.keys(draft.fixed_qrs).length > 0 && <div className="flex flex-wrap gap-2">
          {Object.keys(draft.fixed_qrs).sort((a, b) => Number(a) - Number(b)).map((cents) => <span key={cents} className="inline-flex items-center gap-2 rounded-lg border border-neutral-200 px-2.5 py-1 dark:border-white/10">
            ¥{(Number(cents) / 100).toFixed(2)}
            <button type="button" aria-label={'移除 ' + (Number(cents) / 100).toFixed(2) + ' 元二维码'} className="text-neutral-500 hover:text-red-500" onClick={() => {
              const next = { ...draft.fixed_qrs }; delete next[cents]; update({ fixed_qrs: next });
            }}><Trash2 className="h-3.5 w-3.5" /></button>
          </span>)}
        </div>}
      </div>
      <div className="space-y-2 border-t border-neutral-200/70 pt-4 dark:border-white/10">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-medium">离线邮件提醒</span>
          <Switch size="sm" label="启用提醒" checked={draft.offline_alert_enabled} onChange={(offline_alert_enabled) => update({ offline_alert_enabled })} disabled={busy} />
        </div>
        <p className="text-xs text-neutral-500">收件人统一在「注册与邮件 → 管理员通知」设置</p>
      </div>
      <button type="button" className="btn-primary h-9 px-3 text-xs" disabled={busy} onClick={() => void run(async () => {
        const saved = await saveWechatPaymentSettings(draft);
        setDraft(saved);
        onNotify('微信收款设置已保存', 'success');
      })}>保存微信收款设置</button>
      {status.unmatched.length > 0 && <details className="border-t border-neutral-200/70 pt-3 text-xs dark:border-white/10">
        <summary className="cursor-pointer font-medium">最近未匹配收款（{status.unmatched.length}）</summary>
        <ul className="mt-2 divide-y divide-neutral-200/70 dark:divide-white/8">
          {status.unmatched.map((receipt) => <li key={receipt.id} className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 py-2 text-neutral-500">
            <span className="font-mono-num text-neutral-800 dark:text-neutral-200">¥{(receipt.cents / 100).toFixed(2)}</span>
            <time className="font-mono-num" dateTime={receipt.at}>{new Date(receipt.at).toLocaleString('zh-CN')}</time>
          </li>)}
        </ul>
      </details>}
    </>}
    <Dialog open={Boolean(login)} onClose={() => setLogin(undefined)} title="扫码登录微信" description="用微信扫描二维码，并在手机上确认登录" maxWidthClass="max-w-sm">
      <div className="flex min-h-32 flex-col items-center justify-center gap-3 py-2 text-sm text-neutral-500">
        {loginView?.image && <img className="size-52 max-w-full rounded-xl bg-white p-2" src={loginView.image} alt="微信登录二维码" />}
        <p>{loginError || (loginView?.state === 'succeeded' ? '微信已登录，可以保存收款账号' : loginView && !loginView.pending ? '登录未完成，请关闭后重新获取二维码' : loginView?.state === 'awaiting_approval' ? '请在手机上确认登录' : loginView?.image ? '等待扫码' : '正在获取二维码…')}</p>
      </div>
    </Dialog>
  </section>;
}
