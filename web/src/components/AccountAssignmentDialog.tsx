import { useEffect, useState } from 'react';
import { assignSelfAccount, getAccountTransferImpact, listTenants, normalizeErrorMessage, restorePlatformAccount } from '../lib/api';
import type { AccountAdminRecord, AccountTransferImpact, AccountWithHealth, GroupConfig, TenantRecord } from '../lib/types';
import { Checkbox } from './ui/Checkbox';
import { Dialog } from './ui/Dialog';
import { Select } from './ui/Select';
import { FormInput } from './ui/FormField';

interface Props {
  row: AccountWithHealth;
  groups: GroupConfig[];
  onClose: () => void;
  onSaved: () => void;
}

export function AccountAssignmentDialog({ row, groups, onClose, onSaved }: Props) {
  const transferring = !(row.owner_tenant_id ?? row.account.owner_tenant_id);
  const [impact, setImpact] = useState<AccountTransferImpact | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const [toPlatform, setToPlatform] = useState(false);
  const [groupIds, setGroupIds] = useState<string[]>([]);
  const [role, setRole] = useState<AccountAdminRecord['role']>(row.account.role);
  const [priority, setPriority] = useState(String(row.account.priority));
  const [owner, setOwner] = useState(row.owner_tenant_id ?? row.account.owner_tenant_id ?? '');
  const [members, setMembers] = useState(row.account.member_tenant_ids ?? []);
  const [users, setUsers] = useState<TenantRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    Promise.all([listTenants(), transferring ? getAccountTransferImpact(row.account.id) : null]).then(([data, preview]) => {
      if (!active) return;
      setUsers(data);
      setImpact(preview);
    }).catch((error: Error) => {
      if (active) setError(normalizeErrorMessage(error.message));
    }).finally(() => {
      if (active) setLoading(false);
    });
    return () => { active = false; };
  }, [row.account.id, transferring]);

  const options = users.filter(user => user.active && user.allow_self_accounts)
    .map(user => ({ value: user.id, label: user.username, desc: user.email || undefined }));
  const eligible = new Set(options.map(option => option.value));
  const ownerExists = eligible.has(owner);
  const selectedMembers = members.filter(id => eligible.has(id) && id !== owner);
  const inactiveMembers = members.length - selectedMembers.length;
  const priorityValue = Number(priority);
  const validPlatform = confirmed && groupIds.length > 0 && priority.trim() !== ''
    && Number.isInteger(priorityValue) && priorityValue >= 0 && priorityValue <= 0xffffffff;
  const canSave = !saving && (toPlatform ? validPlatform : !loading && ownerExists && (!transferring || Boolean(impact && confirmed)));

  async function save() {
    if (!canSave) return;
    setSaving(true);
    setError('');
    try {
      if (toPlatform) {
        await restorePlatformAccount(row.account.id, groupIds, role, priorityValue);
      } else {
        await assignSelfAccount(row.account.id, owner, selectedMembers, impact?.revision);
      }
      onSaved();
    } catch (error) {
      setError(normalizeErrorMessage((error as Error).message));
      if (transferring && error instanceof Error && error.message.includes('请重新查看转移影响')) {
        setConfirmed(false);
        setImpact(await getAccountTransferImpact(row.account.id).catch(() => null));
      }
    } finally {
      setSaving(false);
    }
  }

  return (
    <Dialog open title={transferring ? "转为自建账号" : "账号归属与使用者"} description={row.account.name} onClose={saving ? () => {} : onClose}>
      <form className="space-y-4" onSubmit={event => { event.preventDefault(); void save(); }}>
        {!transferring && <Select ariaLabel="账号归属类型" options={[
          { value: 'self', label: '用户自建账号' }, { value: 'platform', label: '转回平台渠道' },
        ]} value={toPlatform ? 'platform' : 'self'} disabled={saving} onChange={value => {
          setToPlatform(value === 'platform'); setConfirmed(false); setError('');
        }} />}
        {toPlatform ? <>
          <div className="space-y-1.5">
            <div className="text-xs font-medium">平台分组</div>
            <Select ariaLabel="平台分组" multiple searchable options={groups.map(group => ({
              value: group.id, label: group.name, desc: group.enabled === false ? '已停用' : undefined,
            }))} value={groupIds} onChange={setGroupIds} disabled={saving} placeholder="选择要接入的分组" />
            {groupIds.length > 1 && <p className="text-[11px] text-neutral-500">主分组 {groups.find(group => group.id === groupIds[0])?.name}</p>}
          </div>
          <div className="grid grid-cols-2 gap-3 text-xs">
            <label className="space-y-1.5">调度角色
              <Select ariaLabel="调度角色" options={[{value:'primary', label:'主用'}, {value:'backup', label:'备用'}]}
                value={role} onChange={value => setRole(value as AccountAdminRecord['role'])} disabled={saving} />
            </label>
            <label className="space-y-1.5">优先级
              <FormInput type="number" min="0" max="4294967295" step="1" required value={priority}
                onChange={event => setPriority(event.target.value)} disabled={saving} />
            </label>
          </div>
          <label className="flex items-start gap-2 text-xs">
            <Checkbox ariaLabel="确认转回平台渠道" checked={confirmed} onChange={setConfirmed} />
            <span>转回后解除原所有者和共享使用者，使用所选平台分组调度。渠道 ID、凭据、代理和历史用量保留。</span>
          </label>
        </> : <>
        <div className="space-y-1.5">
          <div className="text-xs font-medium">所有者</div>
          <Select ariaLabel="所有者" searchable searchPlaceholder="搜索用户名或邮箱" options={options}
            value={ownerExists ? owner : ''} placeholder={loading ? '正在加载用户…' : '选择所有者'}
            disabled={loading || saving} onChange={id => { setOwner(id); setMembers(previous => previous.filter(member => member !== id)); }} />
          <p className="text-[11px] text-neutral-500 dark:text-neutral-400">所有者可以在「我的账号」里编辑、测试和管理此账号</p>
        </div>
        <div className="space-y-1.5">
          <div className="text-xs font-medium">其他使用者</div>
          <Select ariaLabel="其他使用者" multiple searchable searchPlaceholder="搜索用户名或邮箱"
            options={options.filter(option => option.value !== owner)} value={selectedMembers} onChange={setMembers}
            disabled={loading || saving} placeholder="选择可调用此账号的用户" />
          <p className="text-[11px] text-neutral-500 dark:text-neutral-400">使用者可通过自建路由调用账号，并查看自己的用量</p>
          {!loading && inactiveMembers > 0 && (
            <p className="text-[11px] text-amber-600 dark:text-amber-400">{inactiveMembers} 位使用者当前不可用，保存后会移出列表</p>
          )}
        </div>
        {impact && (
          <div className="space-y-2 rounded-xl border border-amber-500/25 bg-amber-500/6 p-3 text-xs">
            <p className="font-medium">转移影响</p>
            <p className="text-neutral-500 dark:text-neutral-400">渠道会移出平台调度池，渠道 ID、凭据和历史用量保留。</p>
            {impact.keeps_proxy && <p>转移后继续使用当前出站代理，由管理员维护上游地址和代理。</p>}
            {impact.groups.map(group => (
              <div key={group.id} className="wrap-anywhere border-t border-amber-500/15 pt-2">
                <p>{group.name}{group.bound ? ' · 解除绑定' : ''}</p>
                {group.pinned_models.length > 0 && <p className="text-neutral-500 dark:text-neutral-400">解除模型钉选 {group.pinned_models.join('、')}</p>}
                {group.loses_all_channels && <p className="text-amber-700 dark:text-amber-300">该分组将没有已启用的渠道</p>}
                {!group.loses_all_channels && group.loses_models.length > 0 &&
                  <p className="text-amber-700 dark:text-amber-300">无其他渠道提供 {group.loses_models.join('、')}</p>}
              </div>
            ))}
            {impact.has_monthly_cost && <p>平台包月成本会结清，并停止自动续记。</p>}
            {impact.clears_balance_probe && <p>平台余额探测配置会清除。</p>}
            <label className="flex items-center gap-2">
              <Checkbox ariaLabel="确认转移影响" checked={confirmed} onChange={setConfirmed} />
              <span>确认从平台渠道转为自建账号</span>
            </label>
          </div>
        )}
        </>}
        {error && <p role="alert" className="text-xs text-rose-500">{error}</p>}
        <div className="flex justify-end gap-2 border-t border-neutral-200 pt-3 dark:border-white/8">
          <button type="button" disabled={saving} onClick={onClose} className="btn-secondary h-8 px-3 text-xs">取消</button>
          <button type="submit" disabled={!canSave} className="btn-primary h-8 px-3 text-xs">
            {saving ? '保存中…' : toPlatform ? '确认转回' : transferring ? '确认转移' : '保存归属'}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
