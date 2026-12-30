export function sumQty(rows) {
  return rows.reduce((total, row) => total + row.qty, 0);
}
