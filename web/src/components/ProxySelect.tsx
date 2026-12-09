import { CountryFlag, countryDisplayName } from './CountryFlag';
import { Select } from './ui/Select';
import type { ManagedProxyRecord } from '../lib/types';

export function ProxySelect({ nodes, value, onChange }: { nodes: ManagedProxyRecord[]; value: string; onChange: (id: string) => void }) {
  const available = nodes.filter((node) => node.enabled || node.id === value);
  const country = (node: ManagedProxyRecord) => node.exit_country || node.country || 'OTHER';
  const groups = [...new Set(available.map(country))].map((code) => ({ value: code, label: countryDisplayName(code) }));
  return <Select searchable searchPlaceholder="搜索节点名称、国家或协议…" menuMinWidth={310} size="sm"
    value={value} onChange={onChange} filterGroups={groups}
    options={[
      { value: '', label: '直连出站（不使用代理）' },
      ...available.map((node) => ({
        value: node.id, label: node.name, filterGroup: country(node), icon: <CountryFlag code={country(node)} />,
        desc: `${countryDisplayName(country(node))} · ${node.protocol.toUpperCase()} · ${!node.enabled ? '已停用' : node.last_ok === false ? '连接失败' : node.latency_ms != null ? `${node.latency_ms} ms` : '未测速'}`,
      })),
    ]} />;
}
