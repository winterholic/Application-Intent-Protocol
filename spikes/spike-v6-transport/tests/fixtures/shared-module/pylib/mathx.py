def sum_qty(rows):
    return sum(row["qty"] for row in rows)
