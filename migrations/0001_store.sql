CREATE TABLE orders (
    id uuid PRIMARY KEY,
    idempotency_hash bytea NOT NULL UNIQUE,
    request_hash bytea NOT NULL,
    receipt_hash bytea NOT NULL UNIQUE,
    return_hash bytea NOT NULL UNIQUE,
    category text NOT NULL CHECK (category IN ('airtime', 'utility', 'giftcard', 'esim')),
    destination bytea NOT NULL,
    offer jsonb NOT NULL,
    target_mask text NOT NULL,
    price_snapshot jsonb NOT NULL,
    markup_bps integer NOT NULL CHECK (markup_bps >= 0),
    price_atoms bigint NOT NULL CHECK (price_atoms > 0),
    payment_address text NOT NULL UNIQUE,
    refund_address text NOT NULL,
    chain_profile text NOT NULL,
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    settle_by timestamptz NOT NULL,
    disposition text NOT NULL DEFAULT 'open' CHECK (disposition IN ('open','fulfill','refund')),
    state text NOT NULL DEFAULT 'awaiting_payment' CHECK (state IN (
        'awaiting_payment','partial','confirming','expired','processing',
        'pending_code','delivered','refund_pending','refunded','reconciling')),
    confirmed_atoms bigint NOT NULL DEFAULT 0,
    seen_atoms bigint NOT NULL DEFAULT 0,
    refunded_atoms bigint NOT NULL DEFAULT 0,
    encrypted_delivery bytea,
    next_scan_at timestamptz NOT NULL DEFAULT clock_timestamp(),

    incident boolean NOT NULL DEFAULT false
);
CREATE TABLE chain_outputs (
    chain_profile text NOT NULL,
    txid text NOT NULL,
    vout integer NOT NULL,
    order_id uuid NOT NULL REFERENCES orders(id),
    atoms bigint NOT NULL CHECK (atoms > 0),
    first_seen_at timestamptz NOT NULL,
    canonical boolean NOT NULL,
    confirmations integer NOT NULL CHECK (confirmations >= 0),
    principal_atoms bigint NOT NULL DEFAULT 0,
    refund_atoms bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (chain_profile, txid, vout),
    CHECK (principal_atoms >= 0 AND refund_atoms >= 0 AND principal_atoms + refund_atoms <= atoms)
);
CREATE INDEX chain_outputs_order ON chain_outputs(order_id, first_seen_at, txid, vout);
CREATE TABLE fulfillment_jobs (
    order_id uuid PRIMARY KEY REFERENCES orders(id),
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','started','accepted','delivered','failed','reconcile')),
    provider_reference text,
    lease uuid,
    lease_until timestamptz,
    due_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE refund_jobs (
    id uuid PRIMARY KEY,
    order_id uuid NOT NULL REFERENCES orders(id),
    atoms bigint NOT NULL CHECK (atoms > 0),
    payload bytea,
    broadcast_id text,
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','prepared','broadcast','refunded','reconcile')),
    lease uuid,
    lease_until timestamptz,
    due_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE refund_inputs (
    chain_profile text NOT NULL,
    txid text NOT NULL,
    vout integer NOT NULL,
    job_id uuid NOT NULL REFERENCES refund_jobs(id),
    principal_atoms bigint NOT NULL CHECK (principal_atoms >= 0),
    refund_atoms bigint NOT NULL CHECK (refund_atoms >= 0),
    PRIMARY KEY (chain_profile, txid, vout),
    FOREIGN KEY (chain_profile, txid, vout) REFERENCES chain_outputs(chain_profile, txid, vout)
);
CREATE TABLE mock_chain (
    address text NOT NULL,
    txid text NOT NULL,
    vout integer NOT NULL,
    atoms bigint NOT NULL CHECK (atoms > 0),
    confirmations integer NOT NULL CHECK (confirmations >= 0),
    canonical boolean NOT NULL,
    PRIMARY KEY (txid, vout)
);
CREATE TABLE mock_broadcasts (
    txid text PRIMARY KEY,
    address text NOT NULL,
    atoms bigint NOT NULL CHECK (atoms > 0)
);
CREATE TABLE mock_vendor_orders (
    id uuid PRIMARY KEY,
    category text NOT NULL,
    refused boolean NOT NULL
);
CREATE TABLE refund_fee_reservations (
    job_id uuid PRIMARY KEY REFERENCES refund_jobs(id),
    txid text NOT NULL,
    vout integer NOT NULL,
    UNIQUE (txid,vout)
);
