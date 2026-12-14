export function pageBounds(total: number, page: number, pageSize: number) {
  const totalPages = Math.max(1, Math.ceil(total / pageSize));
  const safePage = Math.max(1, Math.min(page, totalPages));
  const offset = (safePage - 1) * pageSize;
  return { totalPages, safePage, offset };
}

export function paginate<T>(items: readonly T[], page: number, pageSize: number) {
  const bounds = pageBounds(items.length, page, pageSize);
  return { ...bounds, items: items.slice(bounds.offset, bounds.offset + pageSize) };
}
