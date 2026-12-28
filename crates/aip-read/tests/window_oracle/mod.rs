//! Engine-independent oracle for the declared window projections (DATA-14).
//! The PostgreSQL test and the MySQL test both compare their live results with this independent Rust model,
//! computed from the policy-visible rows only. Decimal math is exact (scaled i128, half away from zero).
#![allow(dead_code)]
use serde_json::{json, Value};

pub const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
resource Trade {
  fields { id: Id; owner: Member; market: Text; symbol: Text; day: Date; volume: Int; price: Decimal(10,2)?; secret: Text }
  rows read when owner = actor
  field secret read when actor != null
  expose read {
    select id, market, symbol, day, volume, price, secret
    sort id
    window top = rank partition market order volume desc
    window dense = denseRank partition market order volume desc
    window pos = rowNumber partition market order volume desc, day
    window run = sum volume partition symbol order day rows unbounded preceding
    window avg3 = avg price partition symbol order day rows 2 preceding
    window spread = avg volume partition market order day rows 1 preceding
    budget { rows 50; depth 1; deadline 2s; cost 5000; windowRows 12 }
  }
}
";

#[derive(Clone, Debug)]
pub struct Trade {
    pub id: i64,
    pub owner: i64,
    pub market: &'static str,
    pub symbol: &'static str,
    pub day: &'static str,
    pub volume: i64,
    /// Hundredths.
    pub price: Option<i64>,
}

pub fn trades() -> Vec<Trade> {
    let t = |id, owner, market, symbol, day, volume, price| Trade { id, owner, market, symbol, day, volume, price };
    vec![
        t(1, 1, "A", "s1", "2026-01-01", 100, Some(1000)),
        t(2, 1, "A", "s1", "2026-01-02", 300, Some(2050)),
        t(3, 1, "A", "s2", "2026-01-01", 300, Some(525)),
        t(4, 1, "A", "s1", "2026-01-03", 50, None),
        t(5, 1, "B", "s3", "2026-01-01", 70, Some(700)),
        t(6, 1, "B", "s3", "2026-01-02", 70, Some(801)),
        t(7, 1, "B", "s3", "2026-01-04", 10, Some(100)),
        t(8, 1, "A", "s1", "2026-01-04", 100, Some(3033)),
        // Another owner's rows must not change any rank, running sum or average of owner 1.
        t(9, 2, "A", "s1", "2026-01-02", 1000, Some(99999)),
        t(10, 2, "B", "s3", "2026-01-03", 5000, Some(100)),
    ]
}

pub fn insert_sql(prefix: &str) -> String {
    let values = trades()
        .iter()
        .map(|t| {
            let price = t.price.map_or("NULL".to_string(), |p| format!("{}.{:02}", p / 100, p % 100));
            format!("({},{},'{}','{}','{}',{},{},'x')", t.id, t.owner, t.market, t.symbol, t.day, t.volume, price)
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "INSERT INTO {prefix}member(id) VALUES (1),(2); INSERT INTO {prefix}trade(id,owner_id,market,symbol,day,volume,price,secret) VALUES {values}"
    )
}

fn decimal(units: i128, scale: u32) -> String {
    let negative = units < 0;
    let digits = units.unsigned_abs().to_string();
    let digits = format!("{digits:0>width$}", width = scale as usize + 1);
    let (whole, fraction) = digits.split_at(digits.len() - scale as usize);
    let body = if scale == 0 { whole.to_string() } else { format!("{whole}.{fraction}") };
    if negative {
        format!("-{body}")
    } else {
        body
    }
}

/// Half away from zero, like PostgreSQL `round(numeric)` and MySQL `ROUND(decimal)`.
fn div_round(numerator: i128, denominator: i128) -> i128 {
    let (n, d) = (numerator.abs(), denominator);
    let q = (2 * n + d) / (2 * d);
    if numerator < 0 {
        -q
    } else {
        q
    }
}

struct Spec {
    partition: &'static str,
    /// (field, descending)
    order: Vec<(&'static str, bool)>,
    /// Ties break by id for everything except rank and denseRank.
    id_tiebreak: bool,
}

fn spec(name: &str) -> Spec {
    match name {
        "top" | "dense" => Spec { partition: "market", order: vec![("volume", true)], id_tiebreak: false },
        "pos" => Spec { partition: "market", order: vec![("volume", true), ("day", false)], id_tiebreak: true },
        "run" | "avg3" => Spec { partition: "symbol", order: vec![("day", false)], id_tiebreak: true },
        "spread" => Spec { partition: "market", order: vec![("day", false)], id_tiebreak: true },
        other => panic!("unknown window {other}"),
    }
}

fn field(t: &Trade, name: &str) -> Value {
    match name {
        "id" => json!(t.id),
        "market" => json!(t.market),
        "symbol" => json!(t.symbol),
        "day" => json!(t.day),
        "volume" => json!(t.volume),
        "price" => t.price.map_or(Value::Null, |p| json!(decimal(p as i128, 2))),
        other => panic!("unknown field {other}"),
    }
}

fn cmp_field(a: &Trade, b: &Trade, name: &str) -> std::cmp::Ordering {
    match name {
        "volume" => a.volume.cmp(&b.volume),
        "day" => a.day.cmp(b.day),
        "market" => a.market.cmp(b.market),
        "symbol" => a.symbol.cmp(b.symbol),
        other => panic!("unknown order field {other}"),
    }
}

fn ordered(spec: &Spec, a: &Trade, b: &Trade) -> std::cmp::Ordering {
    for (name, desc) in &spec.order {
        let o = cmp_field(a, b, name);
        let o = if *desc { o.reverse() } else { o };
        if o != std::cmp::Ordering::Equal {
            return o;
        }
    }
    if spec.id_tiebreak {
        a.id.cmp(&b.id)
    } else {
        std::cmp::Ordering::Equal
    }
}

fn window_value(name: &str, all: &[&Trade], row: &Trade) -> Value {
    let s = spec(name);
    let same = |t: &&&Trade| field(t, s.partition) == field(row, s.partition);
    let mut part: Vec<&Trade> = all.iter().filter(same).copied().collect();
    part.sort_by(|a, b| ordered(&s, a, b));
    let position = part.iter().position(|t| t.id == row.id).unwrap();
    match name {
        "top" => json!(1 + part.iter().filter(|t| ordered(&s, t, row).is_lt()).count()),
        "dense" => {
            let mut better: Vec<i64> = part.iter().filter(|t| ordered(&s, t, row).is_lt()).map(|t| t.volume).collect();
            better.sort();
            better.dedup();
            json!(1 + better.len())
        }
        "pos" => json!(position + 1),
        "run" => json!(decimal(part[..=position].iter().map(|t| t.volume as i128).sum(), 0)),
        "avg3" => {
            let frame = &part[position.saturating_sub(2)..=position];
            let prices: Vec<i128> = frame.iter().filter_map(|t| t.price.map(i128::from)).collect();
            if prices.is_empty() {
                Value::Null
            } else {
                json!(decimal(div_round(prices.iter().sum::<i128>() * 10_000, prices.len() as i128), 6))
            }
        }
        "spread" => {
            let frame = &part[position.saturating_sub(1)..=position];
            let total: i128 = frame.iter().map(|t| t.volume as i128).sum();
            json!(decimal(div_round(total * 10_000, frame.len() as i128), 4))
        }
        other => panic!("unknown window {other}"),
    }
}

/// Expected `/read` rows for a window request as the actor sees them.
pub fn expected(
    actor: Option<i64>,
    select: &[&str],
    windows: &[&str],
    partition: Option<(&str, &str)>,
    rank_at_most: Option<(&str, i64)>,
    limit: usize,
) -> Vec<Value> {
    let visible: Vec<Trade> = trades().into_iter().filter(|t| Some(t.owner) == actor).collect();
    let all: Vec<&Trade> = visible.iter().collect();
    let first = spec(windows[0]);
    let mut rows: Vec<&Trade> = all
        .iter()
        .copied()
        .filter(|t| partition.is_none_or(|(f, v)| field(t, f) == json!(v)))
        .filter(|t| rank_at_most.is_none_or(|(name, n)| window_value(name, &all, t).as_i64().unwrap() <= n))
        .collect();
    rows.sort_by(|a, b| {
        cmp_field(a, b, first.partition)
            .then_with(|| {
                for (name, desc) in &first.order {
                    let o = cmp_field(a, b, name);
                    let o = if *desc { o.reverse() } else { o };
                    if o != std::cmp::Ordering::Equal {
                        return o;
                    }
                }
                std::cmp::Ordering::Equal
            })
            .then(a.id.cmp(&b.id))
    });
    rows.truncate(limit);
    rows.iter()
        .map(|t| {
            let mut out = serde_json::Map::new();
            for f in select {
                out.insert((*f).to_string(), field(t, f));
            }
            for w in windows {
                out.insert((*w).to_string(), window_value(w, &all, t));
            }
            Value::Object(out)
        })
        .collect()
}
