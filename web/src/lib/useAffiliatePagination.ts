import { useState } from 'react';
import { pageBounds } from './pagination';
import type { AdminAffOverview } from './types';

export function useAffiliatePagination(data: AdminAffOverview | null, tab: keyof AdminAffOverview) {
  const [pages, setPages] = useState({ invites: 1, commissions: 1, transfers: 1 });
  const [pageSize, setPageSize] = useState(10);
  const totalItems = data?.[tab].length ?? 0;
  const { safePage, totalPages, offset } = pageBounds(totalItems, pages[tab], pageSize);
  const end = offset + pageSize;
  return {
    invites: data?.invites.slice(offset, end) ?? [],
    commissions: data?.commissions.slice(offset, end) ?? [],
    transfers: data?.transfers.slice(offset, end) ?? [],
    pagination: {
      page: safePage, totalPages, totalItems, pageSize, pageSizeOptions: [10, 20, 50, 100],
      onPageChange: (page: number) => setPages((previous) => ({ ...previous, [tab]: page })),
      onPageSizeChange: (size: number) => {
        setPageSize(size);
        setPages({ invites: 1, commissions: 1, transfers: 1 });
      },
    },
  };
}
