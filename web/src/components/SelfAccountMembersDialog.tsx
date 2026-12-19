import { useEffect, useState } from 'react';
import { manageSelfAccountMembers, normalizeErrorMessage, type SelfAccountMember } from '../lib/api';
import { Dialog } from './ui/Dialog';
import { FormInput } from './ui/FormField';

export function SelfAccountMembersDialog({ id, name, onClose }: { id: string; name: string; onClose: () => void }) {
  const [members, setMembers] = useState<SelfAccountMember[]>([]);
  const [identifier, setIdentifier] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [pendingRemove, setPendingRemove] = useState<string | null>(null);
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    manageSelfAccountMembers(id).then(({ items }) => {
      if (active) setMembers(items);
    }).catch((reason: Error) => {
      if (active) setError(normalizeErrorMessage(reason.message));
    }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [id]);

  async function update(action: { add: string } | { remove: string }) {
    if (loading || saving || ('add' in action && !action.add)) return;
    setSaving(true);
    setError('');
    try {
      const result = await manageSelfAccountMembers(id, action);
      setMembers(result.items);
      if ('add' in action) setIdentifier('');
      setPendingRemove(null);
    } catch (reason) {
      setError(normalizeErrorMessage((reason as Error).message));
    } finally {
      setSaving(false);
    }
  }

  return <Dialog open title="管理使用者" description={name} onClose={saving ? () => {} : onClose} maxWidthClass="max-w-md">
    <div className="space-y-3 text-xs">
      <form className="flex gap-2" onSubmit={event => { event.preventDefault(); void update({ add: identifier.trim() }); }}>
        <FormInput aria-label="用户名或邮箱" className="input-field h-9 min-w-0 flex-1" value={identifier} maxLength={254}
          onChange={event => setIdentifier(event.target.value)} placeholder="完整用户名或邮箱" required disabled={loading || saving} />
        <button className="btn-primary h-9 shrink-0 px-3" disabled={loading || saving || !identifier.trim()}>添加</button>
      </form>
      <p className="text-neutral-500">使用者需已开通自建账号权限，可调用此账号并查看自己的用量。</p>
      {error && <p role="alert" className="text-rose-600">{error}</p>}
      {loading ? <p className="text-neutral-500">正在加载…</p> : !members.length ? <p className="text-neutral-500">暂无其他使用者</p> : (
        <ul className="divide-y divide-neutral-200 dark:divide-white/10">
          {members.map(member => <li key={member.id} className="flex items-center justify-between gap-2 py-2">
            <span className="min-w-0 wrap-anywhere">{member.username}{!member.available && <span className="ml-2 text-neutral-500">已停用或无权限</span>}</span>
            <button type="button" disabled={saving} className="btn-secondary h-7 shrink-0 px-2 text-rose-600" onClick={() => {
              if (pendingRemove === member.id) void update({ remove: member.id });
              else setPendingRemove(member.id);
            }}>{pendingRemove === member.id ? '确认移除' : '移除'}</button>
          </li>)}
        </ul>
      )}
    </div>
  </Dialog>;
}
