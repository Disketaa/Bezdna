export function virtualQueueRange(
  count: number,
  columns: number,
  scrollTop: number,
  viewportHeight: number,
  rowHeight: number,
  gap: number,
) {
  const width = Math.max(1, columns);
  const pitch = Math.max(1, rowHeight + gap);
  const totalRows = Math.ceil(count / width);
  const visibleRows = Math.max(1, Math.ceil(Math.max(0, viewportHeight) / pitch));
  const maxFirstRow = Math.max(0, totalRows - visibleRows - 1);
  const firstRow = Math.max(
    0,
    Math.min(maxFirstRow, Math.floor(Math.max(0, scrollTop) / pitch) - 1),
  );
  const lastRow = Math.max(
    firstRow,
    Math.min(
      totalRows,
      Math.ceil((Math.max(0, scrollTop) + Math.max(0, viewportHeight)) / pitch) + 1,
    ),
  );
  return {
    start: Math.min(count, firstRow * width),
    end: Math.min(count, lastRow * width),
    top: firstRow > 0 ? Math.max(0, firstRow * pitch - gap) : 0,
    bottom: lastRow < totalRows ? Math.max(0, (totalRows - lastRow) * pitch - gap) : 0,
  };
}
