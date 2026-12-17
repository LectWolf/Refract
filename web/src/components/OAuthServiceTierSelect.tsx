import { Select } from './ui/Select';

export function OAuthServiceTierSelect({ value, onChange }: {
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <div className="space-y-1.5">
      <label className="block text-[11px] font-medium text-neutral-500">OAuth 服务档位</label>
      <Select
        ariaLabel="OAuth 服务档位"
        value={value}
        onChange={onChange}
        options={[
          { value: '', label: '跟随请求' },
          { value: 'priority', label: 'Fast' },
          { value: 'ultrafast', label: 'Ultra Fast' },
        ]}
      />
      <p className="text-[11px] leading-relaxed text-neutral-500 dark:text-neutral-400">
        自动以所选档位调用此账号。用户费用按请求档位及模型定价计算
      </p>
    </div>
  );
}
