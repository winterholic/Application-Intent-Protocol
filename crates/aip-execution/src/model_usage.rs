//! Usage accounting and budget of model calls, per principal, model and fixed time window.
//!
//! Before the provider is contacted, a call *reserves* its worst-case cost (every input byte plus the output cap) in one atomic
//! statement that refuses when the window's budget would be exceeded. When the call ends cleanly the reservation is replaced by the
//! provider's reported usage, which refunds the difference. A call that ends any other way (cancelled, revoked, broken, a provider
//! that reported no usage, a crash) keeps its whole reservation: the provider may have billed it, and the budget fails closed.

use tokio_postgres::Client;

pub fn ddl(infra: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS {infra}; \
         CREATE TABLE IF NOT EXISTS {infra}.aip_model_usage(owner text NOT NULL, model text NOT NULL, window_start timestamptz NOT NULL, \
           charged_tokens bigint NOT NULL DEFAULT 0 CHECK(charged_tokens >= 0), input_tokens bigint NOT NULL DEFAULT 0, \
           output_tokens bigint NOT NULL DEFAULT 0, calls bigint NOT NULL DEFAULT 0, PRIMARY KEY(owner, model, window_start))"
    )
}

pub fn install_sql(infra: &str) -> String {
    format!("BEGIN; SELECT pg_advisory_xact_lock(hashtext('{infra}.aip_model_usage')); {}; COMMIT", ddl(infra))
}

#[derive(Debug)]
pub enum Error {
    InvalidSchema,
    Database,
}

/// A reservation inside one window.
#[derive(Clone, Debug)]
pub struct Reservation {
    pub window_start: String,
    pub tokens: u64,
}

/// What a clean call is charged: the total and its input/output split.
#[derive(Clone, Copy)]
pub struct Usage {
    pub charged: u64,
    pub input: u64,
    pub output: u64,
}

pub struct Ledger {
    table: String,
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl Ledger {
    pub fn new(infra: &str) -> Result<Self, Error> {
        if infra.is_empty() || !infra.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_') {
            return Err(Error::InvalidSchema);
        }
        Ok(Self { table: format!("{infra}.aip_model_usage") })
    }

    /// Reserves `tokens` in the current window. `Ok(None)` means the budget (`limit` tokens per window) would be exceeded.
    pub async fn reserve(
        &self,
        db: &Client,
        owner: &str,
        model: &str,
        window_secs: u64,
        tokens: u64,
        limit: u64,
    ) -> Result<Option<Reservation>, Error> {
        if tokens > limit {
            return Ok(None);
        }
        let table = &self.table;
        let row = db
            .query_opt(
                &format!(
                    "WITH w AS (SELECT to_timestamp(floor(extract(epoch FROM clock_timestamp())/$3::bigint::float8)*$3::bigint::float8) AS ws) \
                     INSERT INTO {table} AS u(owner,model,window_start,charged_tokens,calls) SELECT $1,$2,ws,$4::bigint,1 FROM w \
                     ON CONFLICT (owner,model,window_start) DO UPDATE SET charged_tokens=u.charged_tokens+$4::bigint, calls=u.calls+1 \
                       WHERE u.charged_tokens+$4::bigint <= $5::bigint \
                     RETURNING window_start::text"
                ),
                &[&owner, &model, &signed(window_secs), &signed(tokens), &signed(limit)],
            )
            .await
            .map_err(|_| Error::Database)?;
        Ok(row.map(|row| Reservation { window_start: row.get(0), tokens }))
    }

    /// Replaces the reservation with the reported usage (`charged` tokens, split into input and output).
    pub async fn settle(&self, db: &Client, owner: &str, model: &str, reservation: &Reservation, usage: Usage) -> Result<(), Error> {
        let Usage { charged, input, output } = usage;
        let table = &self.table;
        let delta = signed(charged) - signed(reservation.tokens);
        db.execute(
            &format!(
                "UPDATE {table} SET charged_tokens=GREATEST(charged_tokens+$4::bigint,0), input_tokens=input_tokens+$5::bigint, output_tokens=output_tokens+$6::bigint \
                 WHERE owner=$1 AND model=$2 AND window_start=$3::text::timestamptz"
            ),
            &[&owner, &model, &reservation.window_start, &delta, &signed(input), &signed(output)],
        )
        .await
        .map_err(|_| Error::Database)?;
        Ok(())
    }

    /// Gives the whole reservation back: the request certainly never reached the provider.
    pub async fn refund(&self, db: &Client, owner: &str, model: &str, reservation: &Reservation) -> Result<(), Error> {
        let table = &self.table;
        db.execute(
            &format!(
                "UPDATE {table} SET charged_tokens=GREATEST(charged_tokens-$4::bigint,0), calls=GREATEST(calls-1,0) \
                 WHERE owner=$1 AND model=$2 AND window_start=$3::text::timestamptz"
            ),
            &[&owner, &model, &reservation.window_start, &signed(reservation.tokens)],
        )
        .await
        .map_err(|_| Error::Database)?;
        Ok(())
    }
}
