import { useCallback, useEffect, useMemo, useState } from 'react';
import { scheduleDeletion, usePendingDeletions } from '../lib/pendingDeletion';
import type { ToastAction } from '../components/ui/Toast';
import { BellRing, Calendar, Eye, Megaphone, Pencil, Plus, Trash2 } from 'lucide-react';
import { MarkdownRenderer } from '../components/MarkdownRenderer';
import { DatePicker } from '../components/ui/DatePicker';
import { Dialog } from '../components/ui/Dialog';
import { LoadingSkeleton } from '../components/ui/LoadingSkeleton';
import { SegmentedControl } from '../components/ui/SegmentedControl';
import { Select } from '../components/ui/Select';
import {
  deleteAnnouncement,
  listAdminAnnouncements,
  normalizeErrorMessage,
  upsertAnnouncement,
} from '../lib/api';
import type { AnnouncementRecord } from '../lib/types';
import { FormInput, FormTextarea } from '../components/ui/FormField';

interface Props {
  onRefreshPublic?: () => void;
  onNotify: (msg: string, variant?: 'success' | 'error' | 'info', action?: ToastAction) => void;
}

const STATUS_BADGE: Record<string, { label: string; cls: string }> = {
  published: {
    label: '展示中',
    cls: 'bg-emerald-500/12 text-emerald-700 dark:text-emerald-300',
  },
  draft: {
    label: '草稿',
    cls: 'bg-neutral-200/80 text-neutral-700 dark:bg-white/10 dark:text-neutral-300',
  },
  archived: {
    label: '已归档',
    cls: 'bg-neutral-500/12 text-neutral-500 dark:text-neutral-400',
  },
};

export function AnnouncementsPage({ onRefreshPublic, onNotify }: Props) {
  const [items, setItems] = useState<AnnouncementRecord[]>([]);
  const pending = usePendingDeletions();
  const [loading, setLoading] = useState(true);
  const [statusFilter, setStatusFilter] = useState<'all' | 'published' | 'draft' | 'archived'>('all');
  const [pendingDeleteId, setPendingDeleteId] = useState<string | null>(null);

  const [modalOpen, setModalOpen] = useState(false);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [title, setTitle] = useState('');
  const [contentMarkdown, setContentMarkdown] = useState('');
  const [status, setStatus] = useState<'draft' | 'published' | 'archived'>('published');
  const [notifyMode, setNotifyMode] = useState<'silent' | 'popup'>('silent');
  const [startsDate, setStartsDate] = useState('');
  const [endsDate, setEndsDate] = useState('');
  const [editorMode, setEditorMode] = useState<'split' | 'edit' | 'preview'>('split');
  const [saving, setSaving] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setItems(await listAdminAnnouncements());
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setLoading(false);
    }
  }, [onNotify]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (!pendingDeleteId) return;
    const t = window.setTimeout(() => setPendingDeleteId(null), 3500);
    return () => window.clearTimeout(t);
  }, [pendingDeleteId]);

  const filtered = useMemo(
    () => items.filter((a) => !pending.has(`announcement:${a.id}`) && (statusFilter === 'all' || a.status === statusFilter)),
    [items, statusFilter, pending],
  );

  function openCreate() {
    setEditingId(null);
    setTitle('');
    setContentMarkdown('### 系统公告\n\n- 支持 **Markdown** 排版与代码块\n- 可选择静默展示或弹窗提醒');
    setStatus('published');
    setNotifyMode('silent');
    setStartsDate('');
    setEndsDate('');
    setEditorMode('split');
    setModalOpen(true);
  }

  function openEdit(a: AnnouncementRecord) {
    setEditingId(a.id);
    setTitle(a.title);
    setContentMarkdown(a.content_markdown);
    setStatus((a.status as 'draft' | 'published' | 'archived') || 'draft');
    setNotifyMode((a.notify_mode as 'silent' | 'popup') || 'silent');
    setStartsDate(a.starts_at ? a.starts_at.slice(0, 10) : '');
    setEndsDate(a.ends_at ? a.ends_at.slice(0, 10) : '');
    setEditorMode('split');
    setModalOpen(true);
  }

  async function handleSave() {
    if (!title.trim()) {
      onNotify('请填写公告标题', 'error');
      return;
    }
    if (startsDate && endsDate && startsDate > endsDate) {
      onNotify('开始日期不能晚于结束日期', 'error');
      return;
    }
    setSaving(true);
    try {
      await upsertAnnouncement({
        id: editingId ?? undefined,
        title: title.trim(),
        content_markdown: contentMarkdown,
        status,
        notify_mode: notifyMode,
        starts_at: startsDate ? `${startsDate}T00:00:00Z` : null,
        ends_at: endsDate ? `${endsDate}T23:59:59Z` : null,
      });
      setModalOpen(false);
      onNotify(editingId ? '公告已更新' : '公告已发布保存', 'success');
      await load();
      onRefreshPublic?.();
    } catch (e) {
      onNotify(normalizeErrorMessage((e as Error).message), 'error');
    } finally {
      setSaving(false);
    }
  }

  function performDelete(id: string) {
    scheduleDeletion({
      keys: [`announcement:${id}`],
      label: '该公告',
      remove: () => deleteAnnouncement(id),
      refresh: async () => {
        await load();
        onRefreshPublic?.();
      },
      notify: onNotify,
    });
  }

  return (
    <div className="space-y-5">
      <div className="surface-card flex flex-wrap items-center justify-between gap-3 rounded-2xl p-5">
        <div>
          <h2 className="text-base font-semibold text-neutral-900 dark:text-neutral-50">
            公告管理
          </h2>
          <p className="mt-0.5 text-xs text-neutral-500 dark:text-neutral-400">
            创建、编辑和调度全站公告；支持 Markdown 格式、状态流转（草稿 / 展示 / 归档）、静默或弹窗通知与起止有效期
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2.5">
          <SegmentedControl
            size="sm"
            value={statusFilter}
            onChange={(v) => setStatusFilter(v as typeof statusFilter)}
            options={[
              { value: 'all', label: `全部 (${items.length})` },
              { value: 'published', label: '展示中' },
              { value: 'draft', label: '草稿' },
              { value: 'archived', label: '已归档' },
            ]}
          />
          <button
            type="button"
            onClick={openCreate}
            className="btn-primary inline-flex h-9 items-center gap-1.5 px-4 text-xs"
          >
            <Plus className="h-3.5 w-3.5" />
            添加公告
          </button>
        </div>
      </div>

      <div className="space-y-3">
        {loading && items.length === 0 ? (
          <LoadingSkeleton label="正在加载公告列表" />
        ) : filtered.length === 0 ? (
          <div className="surface-card rounded-2xl p-12 text-center">
            <Megaphone className="mx-auto h-7 w-7 text-neutral-300 dark:text-neutral-600" />
            <div className="mt-2 text-xs text-neutral-500">当前筛选状态下暂无公告</div>
          </div>
        ) : (
          filtered.map((a) => {
            const st = STATUS_BADGE[a.status] || STATUS_BADGE.draft;
            const isPopup = a.notify_mode === 'popup';
            const isConfirmDel = pendingDeleteId === a.id;
            return (
              <div key={a.id} className="surface-card space-y-3 rounded-2xl p-5">
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <h3 className="text-sm font-semibold text-neutral-900 dark:text-neutral-50">
                        {a.title}
                      </h3>
                      <span className={`rounded-md px-2 py-0.5 text-[10px] font-medium ${st.cls}`}>
                        {st.label}
                      </span>
                      <span
                        className={`inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[10px] font-medium ${
                          isPopup
                            ? 'bg-amber-500/12 text-amber-700 dark:text-amber-300'
                            : 'bg-sky-500/12 text-sky-700 dark:text-sky-300'
                        }`}
                      >
                        {isPopup && <BellRing className="h-3 w-3" />}
                        {isPopup ? '首次弹窗提醒' : '静默展示'}
                      </span>
                    </div>
                    <div className="font-mono-num flex flex-wrap items-center gap-3 text-[11px] text-neutral-400">
                      <span className="inline-flex items-center gap-1">
                        <Calendar className="h-3 w-3" />
                        有效期：
                        {a.starts_at ? a.starts_at.slice(0, 10) : '立即生效'} ~{' '}
                        {a.ends_at ? a.ends_at.slice(0, 10) : '长期有效'}
                      </span>
                      <span>更新于 {new Date(a.updated_at).toLocaleString('zh-CN', { hour12: false })}</span>
                    </div>
                  </div>

                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      onClick={() => openEdit(a)}
                      className="btn-secondary h-8 px-3 text-xs"
                    >
                      <Pencil className="h-3.5 w-3.5" />
                      编辑
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        if (isConfirmDel) {
                          setPendingDeleteId(null);
                          void performDelete(a.id);
                        } else {
                          setPendingDeleteId(a.id);
                        }
                      }}
                      className={`inline-flex h-8 items-center gap-1 rounded-lg px-2.5 text-xs font-medium transition ${
                        isConfirmDel
                          ? 'bg-rose-600 text-white hover:bg-rose-700'
                          : 'border border-neutral-200/80 text-rose-500 hover:bg-rose-500/10 dark:border-white/10'
                      }`}
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                      {isConfirmDel ? '确认删除' : '删除'}
                    </button>
                  </div>
                </div>

                <div className="rounded-xl border border-neutral-200/70 bg-neutral-50/70 p-3.5 dark:border-white/8 dark:bg-white/[0.02]">
                  <MarkdownRenderer content={a.content_markdown} />
                </div>
              </div>
            );
          })
        )}
      </div>

      <Dialog
        open={modalOpen}
        onClose={() => setModalOpen(false)}
        title={editingId ? '编辑公告' : '添加公告'}
        description="支持 Markdown 排版、展示状态切换与静默 / 弹窗通知方式配置"
        maxWidthClass="max-w-3xl"
      >
        <div className="space-y-4">
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="sm:col-span-2">
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">公告标题</label>
              <FormInput
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                placeholder="例如：新增 GPT-6.2 上游极速线路与费率调整通知"
                className="input-field h-10 text-sm"
              />
            </div>

            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">公告状态</label>
              <Select
                size="md"
                value={status}
                onChange={(v) => setStatus(v as typeof status)}
                options={[
                  { value: 'published', label: '展示中 (Published)' },
                  { value: 'draft', label: '草稿 (Draft)' },
                  { value: 'archived', label: '已归档 (Archived)' },
                ]}
              />
            </div>

            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">通知方式</label>
              <Select
                size="md"
                value={notifyMode}
                onChange={(v) => setNotifyMode(v as typeof notifyMode)}
                options={[
                  { value: 'silent', label: '静默展示（顶部公告栏提醒）' },
                  { value: 'popup', label: '弹窗通知（用户访问时主动弹出一次）' },
                ]}
              />
            </div>

            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">
                开始日期（可选，留空立即生效）
              </label>
              <DatePicker value={startsDate} onChange={setStartsDate} placeholder="选择开始日期" />
            </div>

            <div>
              <label className="mb-1.5 block text-xs font-medium text-neutral-500">
                结束日期（可选，留空长期有效）
              </label>
              <DatePicker value={endsDate} onChange={setEndsDate} placeholder="选择结束日期" />
            </div>
          </div>

          <div className="space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <label className="text-xs font-medium text-neutral-500">
                公告内容（Markdown）
              </label>
              <SegmentedControl
                size="sm"
                value={editorMode}
                onChange={(v) => setEditorMode(v as typeof editorMode)}
                options={[
                  { value: 'split', label: '分栏对比' },
                  { value: 'edit', label: '纯编辑' },
                  { value: 'preview', label: '预览' },
                ]}
              />
            </div>

            <div className={`grid gap-3 ${editorMode === 'split' ? 'md:grid-cols-2' : 'grid-cols-1'}`}>
              {editorMode !== 'preview' && (
                <FormTextarea
                  value={contentMarkdown}
                  onChange={(e) => setContentMarkdown(e.target.value)}
                  rows={9}
                  placeholder="支持 # 标题、**加粗**、`行内代码`、```代码块```、> 引用、- 列表与 [链接](https://...)"
                  className="input-field min-h-[210px] py-2.5 font-mono text-xs leading-relaxed"
                />
              )}
              {editorMode !== 'edit' && (
                <div className="min-h-[210px] rounded-xl border border-neutral-200/80 bg-neutral-50/70 p-3.5 dark:border-white/10 dark:bg-white/[0.03]">
                  <div className="mb-2 flex items-center gap-1.5 text-[10px] font-medium text-neutral-400">
                    <Eye className="h-3 w-3" />
                    Markdown 实时预览
                  </div>
                  <MarkdownRenderer content={contentMarkdown || '*暂无内容*'} />
                </div>
              )}
            </div>
          </div>

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={() => setModalOpen(false)}
              className="btn-secondary h-9 px-4 text-xs"
            >
              取消
            </button>
            <button
              type="button"
              disabled={saving}
              onClick={() => void handleSave()}
              className="btn-primary h-9 px-5 text-xs"
            >
              {saving ? '保存中...' : '保存公告'}
            </button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
